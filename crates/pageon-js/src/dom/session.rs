//! The History API (HTML "session history"). The tab's history is the one source of truth:
//! a page's `pushState`/`replaceState`/`back`/`forward`/`go` (and fragment navigations) are
//! queued as [`HistoryOp`]s, which the tab applies after the task; it moves through entries of
//! the same document by [`restore`] (`popstate`, `hashchange`), and loads other documents.
//! State is serialized with V8's serializer (`structuredClone`'s), at most [`MAX_STATE`].

use std::cell::RefCell;
use std::rc::Rc;

use v8::{ValueDeserializerHelper as _, ValueSerializerHelper as _};

use crate::cv::{Cx, Error, Obj, R, Value};
use crate::generated::{HashChangeEventInit, Iface, PopStateEventInit};
use crate::realm::{EventData, Slot, Target};

/// The largest serialized state (Firefox's figure).
pub const MAX_STATE: usize = 16 << 20;
/// The most entries a tab keeps (Chrome's figure).
pub const MAX_ENTRIES: u32 = 50;
/// How long a user activation lasts (page time, ms; Chrome's transient activation).
pub const ACTIVATION_MS: f64 = 5000.0;

/// Serialized state, shared between the tab's entry and the document.
pub type State = Rc<Vec<u8>>;

/// An entry of the tab's history, as its documents know it.
#[derive(Debug, Clone, Default)]
pub struct Place {
    /// Its URL.
    pub url: String,
    /// Names the entry, also after its document was loaded again or replaced
    /// (`NavigationHistoryEntry.key`).
    pub key: String,
    /// Names what the entry holds (`NavigationHistoryEntry.id`).
    pub id: String,
    /// The number of its document in the tab.
    pub doc: u64,
    /// `history.state`.
    pub state: Option<State>,
    /// `NavigationHistoryEntry.getState()`.
    pub shared: Option<State>,
}

impl Place {
    /// Entry `n` of document `doc`. The names are counted, so that a replay gives the same.
    pub fn new(url: String, doc: u64, n: u64) -> Self {
        let name = |k: u64| {
            format!(
                "{:08x}-{:04x}-4000-8000-{k:012x}",
                doc >> 16 & 0xffff_ffff,
                doc & 0xffff
            )
        };
        Self {
            url,
            key: name(2 * n),
            id: name(2 * n + 1),
            doc,
            ..Self::default()
        }
    }
}

/// Where a document is in the history of its tab.
#[derive(Debug, Clone)]
pub struct HistoryAt {
    /// The entries of its own window (the tab's, or its frame's); never empty.
    pub places: Vec<Rc<Place>>,
    /// Which of them it is at.
    pub index: usize,
    /// The tab's step, which moves of any of its frames make.
    pub step: usize,
    /// How many steps the tab has (`history.length`).
    pub steps: usize,
}

/// How a document came to be shown (`navigation.activation`).
#[derive(Debug, Clone)]
pub struct Arrival {
    /// The entry the tab showed before.
    pub from: Rc<Place>,
    /// `push`, `replace`, `reload` or `traverse`.
    pub kind: &'static str,
}

/// What a page asked of the tab's history during a task.
#[derive(Debug, Clone)]
pub enum HistoryOp {
    /// A new entry of this document (`pushState`, a fragment navigation).
    Push {
        /// The entry.
        place: Rc<Place>,
        /// Where the page was scrolled at the entry it left.
        scroll: (f64, f64),
        /// Whether the page had a user activation (otherwise the entry it left is skippable
        /// for the agent's back and forward).
        activated: bool,
    },
    /// The current entry changed (`replaceState`, `location.replace` of a fragment).
    Replace(Rc<Place>),
    /// `history.go(delta)` (`back`: -1, `forward`: 1).
    Traverse {
        /// How many entries, from the current one.
        delta: i32,
        /// The `id` of the entry, instead: nothing happens once it is gone.
        to: Option<String>,
        /// The page heard `navigate` for it already.
        asked: bool,
    },
}

/// A document's view of the session history.
#[derive(Debug)]
pub struct HistoryState {
    /// The entries of its window (set by the tab, updated by this document's pushes); never
    /// empty.
    pub places: Vec<Rc<Place>>,
    /// The current entry's index (likewise).
    pub index: usize,
    /// The tab's step, and how many it has (likewise).
    pub steps: (usize, usize),
    /// How the document came to be shown, if the tab showed another before.
    pub arrival: Option<Arrival>,
    /// `history.state` for a call the page was asked about, if it takes it over.
    pub asked: Option<State>,
    /// Entries this document made.
    made: u64,
    /// Where the page was scrolled at the entry it moved to, until it is restored.
    pub scroll: Option<(f64, f64)>,
    /// `history.state` per world, deserialized once per state.
    pub cache: Vec<(u32, usize, Value)>,
    /// `scrollRestoration` is `manual`.
    pub manual_scroll: bool,
    /// Requests for the tab, each with its place among those of all documents of the engine.
    pub ops: Vec<(u64, HistoryOp)>,
    /// Page time of the last user activation (trusted click, key or selection).
    pub activated_at: Option<f64>,
    /// The activation opened a window: it opens no second one.
    pub opened_window: bool,
}

impl HistoryState {
    /// The history of a document that is in no tab yet; `realm` names its one entry.
    pub fn new(realm: usize, url: String) -> Self {
        Self {
            places: vec![Rc::new(Place::new(url, 1 << 40 | realm as u64, 0))],
            index: 0,
            steps: (0, 1),
            arrival: None,
            asked: None,
            made: 0,
            scroll: None,
            cache: Vec::new(),
            manual_scroll: false,
            ops: Vec::new(),
            activated_at: None,
            opened_window: false,
        }
    }
}

impl HistoryState {
    /// The current entry.
    pub fn current(&self) -> &Rc<Place> {
        &self.places[self.index.min(self.places.len() - 1)]
    }

    /// Puts the document at an entry of its window's history.
    pub fn set(&mut self, at: HistoryAt) {
        debug_assert!(
            at.index < at.places.len(),
            "a document is at one of the entries"
        );
        self.places = at.places;
        self.index = at.index;
        self.steps = (at.step, at.steps);
        self.cache.clear();
    }

    /// Whether the page has a user activation now.
    pub fn activated(&self, now: f64) -> bool {
        self.activated_at.is_some_and(|t| now - t <= ACTIVATION_MS)
    }
}

/// The serializer's delegate: records why a value cannot be cloned.
struct Delegate {
    /// The ports that move with the value: each is written as its place in the list.
    ports: Vec<Value>,
    error: Rc<RefCell<Option<String>>>,
}

impl v8::ValueSerializerImpl for Delegate {
    fn throw_data_clone_error<'s>(
        &self,
        scope: &mut v8::PinScope<'s, '_>,
        message: v8::Local<'s, v8::String>,
    ) {
        *self.error.borrow_mut() = Some(message.to_rust_string_lossy(scope));
        let e = v8::Exception::error(scope, message);
        scope.throw_exception(e);
    }

    fn get_shared_array_buffer_id<'s>(
        &self,
        _scope: &mut v8::PinScope<'s, '_>,
        _buffer: v8::Local<'s, v8::SharedArrayBuffer>,
    ) -> Option<u32> {
        *self.error.borrow_mut() = Some("#<SharedArrayBuffer> could not be cloned".into());
        None
    }

    // Of the DOM objects (wrappers with internal fields), blobs, files, exceptions, keys,
    // rectangles, image data and bitmaps are cloneable here.
    fn write_host_object<'s>(
        &self,
        scope: &mut v8::PinScope<'s, '_>,
        object: v8::Local<'s, v8::Object>,
        out: &dyn v8::ValueSerializerHelper,
    ) -> Option<bool> {
        let moves = |p: &Value| v8::Local::new(scope, p).strict_equals(object.into());
        if let Some(i) = self.ports.iter().position(moves) {
            out.write_uint32(PORT);
            out.write_uint32(u32::try_from(i).ok()?);
            return Some(true);
        }
        let slot = crate::realm::current(scope).and_then(|(realm, world)| {
            let mut cx = Cx {
                scope,
                realm,
                world,
            };
            let (obj, _) = crate::cv::unwrap_any(&mut cx, object.into())?;
            let id = obj.slab().ok()?;
            let (slot, iface) = {
                let st = cx.st();
                let entry = st.slab.get(id as usize)?;
                (entry.slot.clone(), entry.iface)
            };
            let pixels = match slot {
                Slot::ImageData(..) => {
                    let object = cx.keep(object.into());
                    Some(crate::dom::canvas::image_data_bytes(&mut cx, &object)?)
                }
                _ => None,
            };
            Some((slot, iface, pixels))
        });
        let bytes = |b: &[u8]| {
            out.write_uint64(b.len() as u64);
            out.write_raw_bytes(b);
        };
        let (slot, iface, pixels) = match slot {
            Some((slot, iface, pixels)) => (Some(slot), Some(iface), pixels),
            None => (None, None, None),
        };
        match slot {
            Some(Slot::ImageData(w, h)) => {
                out.write_uint32(IMAGE_DATA);
                out.write_uint32(w);
                out.write_uint32(h);
                bytes(&pixels.unwrap_or_default());
                return Some(true);
            }
            Some(Slot::CryptoKey(k)) => {
                if let Some((about, material)) = crate::dom::subtle::keys::to_clone(&k) {
                    out.write_uint32(CRYPTO_KEY);
                    bytes(about.as_bytes());
                    bytes(&material);
                    return Some(true);
                }
            }
            Some(Slot::Rect(sides)) => {
                let fixed = iface == Some(Iface::DOMRectReadOnly);
                out.write_uint32(if fixed { FIXED_RECT } else { RECT });
                for n in sides {
                    out.write_double(n);
                }
                return Some(true);
            }
            Some(Slot::Blob(b)) => {
                out.write_uint32(if b.file.is_some() { FILE } else { BLOB });
                bytes(b.content_type.as_bytes());
                bytes(&b.bytes);
                if let Some((name, modified)) = &b.file {
                    bytes(name.as_bytes());
                    #[allow(clippy::cast_precision_loss)]
                    out.write_double(*modified as f64);
                }
                return Some(true);
            }
            Some(Slot::ImageBitmap(Some(b))) => {
                let (w, h, pixels) = crate::dom::canvas::cloned(&b);
                out.write_uint32(IMAGE_BITMAP);
                out.write_uint32(w);
                out.write_uint32(h);
                bytes(pixels);
                return Some(true);
            }
            Some(Slot::Exception { name, message }) => {
                out.write_uint32(EXCEPTION);
                bytes(name.as_bytes());
                bytes(message.as_bytes());
                return Some(true);
            }
            Some(Slot::Quota(message, numbers)) => {
                out.write_uint32(QUOTA);
                bytes(message.as_bytes());
                for n in numbers {
                    out.write_double(n.unwrap_or(f64::NAN));
                }
                return Some(true);
            }
            _ => {}
        }
        let message = match iface {
            Some(Iface::MessagePort) => {
                "a MessagePort could not be cloned because it was not transferred"
            }
            _ => "a platform object could not be cloned",
        };
        *self.error.borrow_mut() = Some(message.into());
        let m = v8::String::new(scope, message)?;
        let e = v8::Exception::error(scope, m);
        scope.throw_exception(e);
        None
    }
}

/// What a cloned platform object is.
const BLOB: u32 = 1;
const FILE: u32 = 2;
const EXCEPTION: u32 = 3;
const QUOTA: u32 = 5;
const IMAGE_BITMAP: u32 = 4;
const IMAGE_DATA: u32 = 6;
const RECT: u32 = 7;
const FIXED_RECT: u32 = 8;
const CRYPTO_KEY: u32 = 9;
const PORT: u32 = 10;

/// The deserializer's delegate, with the ports that came with the value.
#[derive(Default)]
struct Reader {
    ports: Vec<v8::Global<v8::Object>>,
}

impl v8::ValueDeserializerImpl for Reader {
    fn read_host_object<'s>(
        &self,
        scope: &mut v8::PinScope<'s, '_>,
        from: &dyn v8::ValueDeserializerHelper,
    ) -> Option<v8::Local<'s, v8::Object>> {
        let (realm, world) = crate::realm::current(scope)?;
        let mut cx = Cx {
            scope,
            realm,
            world,
        };
        let bytes = || {
            let mut len = 0;
            from.read_uint64(&mut len)
                .then(|| from.read_raw_bytes(usize::try_from(len).ok()?))
                .flatten()
        };
        let text = || bytes().map(|b| String::from_utf8_lossy(b).into_owned());
        let mut kind = 0;
        let slot = match (from.read_uint32(&mut kind), kind) {
            (true, PORT) => {
                let mut i = 0;
                from.read_uint32(&mut i);
                let port = self.ports.get(i as usize)?;
                return Some(v8::Local::new(cx.scope, port));
            }
            (true, BLOB | FILE) => {
                let content_type = text()?;
                let content = bytes()?;
                let file = if kind == FILE {
                    let (name, mut modified) = (text()?, 0.0);
                    from.read_double(&mut modified);
                    #[allow(clippy::cast_possible_truncation)]
                    Some((name, modified as i64))
                } else {
                    None
                };
                Slot::Blob(Rc::new(crate::dom::blobs::BlobData {
                    bytes: content.into(),
                    content_type,
                    file,
                }))
            }
            (true, EXCEPTION) => Slot::Exception {
                name: text()?,
                message: text()?,
            },
            (true, QUOTA) => {
                let message = text()?;
                let mut numbers = [f64::NAN; 2];
                for n in &mut numbers {
                    from.read_double(n);
                }
                Slot::Quota(message, numbers.map(|n| (!n.is_nan()).then_some(n)))
            }
            (true, IMAGE_BITMAP) => {
                let (mut w, mut h) = (0, 0);
                if !(from.read_uint32(&mut w) && from.read_uint32(&mut h)) {
                    return None;
                }
                crate::dom::canvas::from_clone(&cx, w, h, bytes()?)?
            }
            (true, IMAGE_DATA) => {
                let (mut w, mut h) = (0, 0);
                if !(from.read_uint32(&mut w) && from.read_uint32(&mut h)) {
                    return None;
                }
                let made = crate::dom::canvas::image_data_clone(&mut cx, w, h, bytes()?)?;
                return cx.local(&made).try_into().ok();
            }
            (true, CRYPTO_KEY) => {
                let about = text()?;
                let key = crate::dom::subtle::keys::from_clone(&about, bytes()?)?;
                Slot::CryptoKey(Box::new(key))
            }
            (true, RECT | FIXED_RECT) => {
                let mut sides = [0.0; 4];
                for n in &mut sides {
                    from.read_double(n);
                }
                Slot::Rect(sides)
            }
            _ => return None,
        };
        let iface = match kind {
            CRYPTO_KEY => Iface::CryptoKey,
            RECT => Iface::DOMRect,
            FIXED_RECT => Iface::DOMRectReadOnly,
            BLOB => Iface::Blob,
            FILE => Iface::File,
            IMAGE_BITMAP => Iface::ImageBitmap,
            QUOTA => Iface::QuotaExceededError,
            _ => Iface::DOMException,
        };
        let obj = cx.alloc(iface, slot);
        Some(cx.wrap(obj))
    }
}

/// Serializes a value as `structuredClone` does (`DataCloneError` for functions, symbols, DOM
/// objects; exceptions of getters are rethrown).
pub(crate) fn serialize(cx: &mut Cx<'_, '_, '_>, v: &Value) -> R<Vec<u8>> {
    let local = cx.local(v);
    serialize_in(cx.scope, local, Vec::new())
}

/// The same for a value of the current context; `ports` move with it.
pub(crate) fn serialize_in(
    scope: &mut v8::PinScope<'_, '_>,
    local: v8::Local<'_, v8::Value>,
    ports: Vec<Value>,
) -> R<Vec<u8>> {
    let error = Rc::new(RefCell::new(None));
    v8::tc_scope!(let tc, scope);
    let context = tc.get_current_context();
    let ser = v8::ValueSerializer::new(
        tc,
        Box::new(Delegate {
            error: error.clone(),
            ports,
        }),
    );
    ser.write_header();
    let ok = ser.write_value(context, local) == Some(true);
    let bytes = ser.release();
    drop(ser);
    if ok {
        return Ok(bytes);
    }
    if tc.is_execution_terminating() {
        return Err(Error::Terminated);
    }
    let why = error.borrow_mut().take();
    match (why, tc.exception()) {
        (Some(why), _) => Err(Error::dom(
            "DataCloneError",
            format!("Failed to execute 'structuredClone': {why}."),
        )),
        (None, Some(ex)) => Err(Error::Thrown(v8::Global::new(tc, ex))),
        (None, None) => Err(Error::dom(
            "DataCloneError",
            "the value could not be cloned",
        )),
    }
}

/// Deserializes a value in the current context.
pub(crate) fn deserialize(cx: &mut Cx<'_, '_, '_>, bytes: &[u8]) -> R<Value> {
    deserialize_in(cx.scope, bytes, Vec::new())
}

/// The same for a value that came with `ports`.
pub(crate) fn deserialize_with(
    cx: &mut Cx<'_, '_, '_>,
    bytes: &[u8],
    ports: Vec<v8::Global<v8::Object>>,
) -> R<Value> {
    deserialize_in(cx.scope, bytes, ports)
}

/// The same for any context.
pub(crate) fn deserialize_in(
    scope: &mut v8::PinScope<'_, '_>,
    bytes: &[u8],
    ports: Vec<v8::Global<v8::Object>>,
) -> R<Value> {
    v8::tc_scope!(let tc, scope);
    let context = tc.get_current_context();
    let de = v8::ValueDeserializer::new(tc, Box::new(Reader { ports }), bytes);
    let v = de
        .read_header(context)
        .filter(|ok| *ok)
        .and_then(|_| de.read_value(context));
    match v {
        Some(v) => Ok(v8::Global::new(tc, v)),
        None if tc.is_execution_terminating() => Err(Error::Terminated),
        None => Err(Error::dom("DataCloneError", "the value could not be read")),
    }
}

/// `history.state` for this world: the current state, deserialized once per state and world.
fn current_state(cx: &mut Cx<'_, '_, '_>) -> R<Value> {
    let (state, world) = (cx.st().history.current().state.clone(), cx.world);
    let Some(state) = state else {
        let n = v8::null(cx.scope);
        return Ok(cx.keep(n.into()));
    };
    let key = Rc::as_ptr(&state) as usize;
    let hit = cx
        .st()
        .history
        .cache
        .iter()
        .find(|(w, k, _)| *w == world && *k == key)
        .map(|(_, _, v)| v.clone());
    if let Some(v) = hit {
        return Ok(v);
    }
    let v = deserialize(cx, &state)?;
    let mut st = cx.st();
    st.history
        .cache
        .retain(|(w, k, _)| *w != world && *k == key);
    st.history.cache.push((world, key, v.clone()));
    Ok(v)
}

/// Whether the document's URL may be rewritten to `target` (HTML: same origin, credentials and
/// port; for `file:` the same path; for other schemes only the query and fragment may change).
pub(crate) fn rewritable(current: &url::Url, target: &url::Url) -> bool {
    if current.scheme() != target.scheme()
        || current.username() != target.username()
        || current.password() != target.password()
        || current.host_str() != target.host_str()
        || current.port_or_known_default() != target.port_or_known_default()
    {
        return false;
    }
    match target.scheme() {
        "http" | "https" => true,
        "file" => current.path() == target.path(),
        _ => current[..url::Position::AfterPath] == target[..url::Position::AfterPath],
    }
}

fn now(cx: &Cx<'_, '_, '_>) -> f64 {
    let sh = cx.realm.shared.borrow();
    sh.now - sh.origin
}

/// `pushState`/`replaceState`.
fn change(cx: &mut Cx<'_, '_, '_>, data: &Value, url: Option<String>, push: bool) -> R<()> {
    let method = if push { "pushState" } else { "replaceState" };
    let current = cx.st().url.clone();
    let base = url::Url::parse(&current)
        .map_err(|_| Error::dom("SecurityError", "the document has no URL"))?;
    let target = match url {
        None => base.clone(),
        Some(u) => base.join(&u).map_err(|_| {
            Error::dom(
                "SecurityError",
                format!("Failed to execute '{method}' on 'History': '{u}' is not a valid URL."),
            )
        })?,
    };
    if !rewritable(&base, &target) {
        return Err(Error::dom(
            "SecurityError",
            format!(
                "Failed to execute '{method}' on 'History': A history state object with URL '{target}' cannot be created in a document with origin '{}' and URL '{current}'.",
                base.origin().ascii_serialization()
            ),
        ));
    }
    let state = state_of(cx, data).map_err(|e| match e {
        Some(e) => e,
        None => Error::dom(
            "DataCloneError",
            format!("Failed to execute '{method}' on 'History': the state is larger than 16 MiB."),
        ),
    })?;
    let kind = if push { "push" } else { "replace" };
    cx.st().history.asked = Some(state.clone());
    if super::navigation::ask(cx, super::navigation::Ask::within(kind, target.as_str())) {
        commit(cx, target.as_str(), Some(state), None, !push);
    }
    Ok(())
}

/// A page's value as the state of an entry; `Err(None)` if it is too large.
pub(crate) fn state_of(cx: &mut Cx<'_, '_, '_>, data: &Value) -> Result<State, Option<Error>> {
    let bytes = serialize(cx, data).map_err(Some)?;
    if bytes.len() > MAX_STATE {
        return Err(None);
    }
    Ok(Rc::new(bytes))
}

/// The number of the next request for the tab.
pub(crate) fn op_number(cx: &Cx<'_, '_, '_>) -> u64 {
    let mut sh = cx.realm.shared.borrow_mut();
    sh.history_ops += 1;
    sh.history_ops
}

/// The document's address becomes `url` in place, as a new entry or in the current one.
/// `state` is `history.state`, `shared` the state for `navigation`.
pub(crate) fn commit(
    cx: &mut Cx<'_, '_, '_>,
    url: &str,
    state: Option<State>,
    shared: Option<State>,
    replace: bool,
) {
    let t = now(cx);
    let n = op_number(cx);
    let scroll = crate::dom::scroll::offset(cx, crate::Scroller::Viewport);
    {
        let mut st = cx.st();
        st.url = url.to_string();
        let h = &mut st.history;
        h.cache.clear();
        h.made += 1;
        let before = h.current().clone();
        let mut place = Place::new(url.to_string(), before.doc, h.made);
        place.state = state;
        place.shared = shared;
        if replace {
            place.key.clone_from(&before.key);
            let (place, i) = (Rc::new(place), h.index);
            h.places[i] = place.clone();
            h.ops.push((n, HistoryOp::Replace(place)));
        } else {
            let (place, activated) = (Rc::new(place), h.activated(t));
            h.places.truncate(h.index + 1);
            h.places.push(place.clone());
            if h.places.len() > MAX_ENTRIES as usize {
                h.places.remove(0);
            }
            h.index = h.places.len() - 1;
            let step = (h.steps.0 + 1).min(MAX_ENTRIES as usize - 1);
            h.steps = (step, step + 1);
            h.ops.push((
                n,
                HistoryOp::Push {
                    place,
                    scroll,
                    activated,
                },
            ));
        }
    }
    crate::frames::history_changed(cx);
    super::navigation::moved(cx, if replace { "replace" } else { "push" });
}

/// Moves this document to one of its entries (the tab's same-document traversal): its URL and
/// state, then `popstate` with the state, and `hashchange` if only the fragment changed.
pub(crate) fn restore(cx: &mut Cx<'_, '_, '_>, at: HistoryAt) -> R<()> {
    let url = at.places[at.index].url.clone();
    let old = std::mem::replace(&mut cx.st().url, url.clone());
    cx.st().history.set(at);
    super::navigation::moved(cx, "traverse");
    moved(cx, &old, &url)
}

/// The document moved to another of its entries: `popstate` now, and `hashchange` in a task
/// if the fragment changed.
pub(crate) fn moved(cx: &mut Cx<'_, '_, '_>, old: &str, new: &str) -> R<()> {
    let data = EventData {
        ty: "popstate".into(),
        initialized: true,
        trusted: true,
        time: now(cx),
        ..EventData::default()
    };
    let e = cx.alloc(Iface::PopStateEvent, Slot::Event(Box::new(data)));
    crate::dom::event_target::dispatch(cx, Target::Window, e)?;
    let fragment = |u: &str| {
        url::Url::parse(u)
            .ok()
            .map(|u| u.fragment().map(str::to_string))
    };
    if fragment(old) != fragment(new) {
        let args = [old, new]
            .map(|u| {
                let u: v8::Local<'_, v8::Value> = cx.str(u).into();
                cx.keep(u)
            })
            .to_vec();
        cx.task(hash_changed, args)?;
    }
    Ok(())
}

/// The task that fires `hashchange` (arguments: the old and the new URL).
fn hash_changed(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    crate::cv::call(scope, &args, &mut rv, |cx, args| {
        let urls = [args.get(0), args.get(1)].map(|u| u.to_rust_string_lossy(cx.scope));
        let data = EventData {
            ty: "hashchange".into(),
            initialized: true,
            trusted: true,
            time: now(cx),
            urls: Some(Box::new(urls)),
            ..EventData::default()
        };
        let e = cx.alloc(Iface::HashChangeEvent, Slot::Event(Box::new(data)));
        crate::dom::event_target::dispatch(cx, Target::Window, e)?;
        cx.ret(())
    });
}

/// `HashChangeEvent`.
pub mod hash_change_event {
    use super::*;

    pub fn constructor(cx: &mut Cx<'_, '_, '_>, ty: String, init: HashChangeEventInit) -> R<Obj> {
        let data = EventData {
            ty,
            bubbles: init.bubbles,
            cancelable: init.cancelable,
            composed: init.composed,
            initialized: true,
            time: now(cx),
            urls: Some(Box::new([init.old_url, init.new_url])),
            ..EventData::default()
        };
        Ok(cx.alloc(Iface::HashChangeEvent, Slot::Event(Box::new(data))))
    }

    fn url(cx: &Cx<'_, '_, '_>, this: Obj, i: usize) -> R<String> {
        match cx.st().slot(this.slab()?) {
            Some(Slot::Event(e)) => Ok(e.urls.as_ref().map(|u| u[i].clone()).unwrap_or_default()),
            _ => Err(Error::Type("Illegal invocation".into())),
        }
    }

    pub fn get_old_url(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        url(cx, this, 0)
    }

    pub fn get_new_url(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        url(cx, this, 1)
    }
}

pub mod history {
    use super::*;

    pub fn get_length(cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<u32> {
        Ok(u32::try_from(cx.st().history.steps.1).unwrap_or(MAX_ENTRIES))
    }

    pub fn get_scroll_restoration(cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<String> {
        Ok(if cx.st().history.manual_scroll {
            "manual"
        } else {
            "auto"
        }
        .into())
    }

    pub fn set_scroll_restoration(cx: &mut Cx<'_, '_, '_>, _this: Obj, v: String) -> R<()> {
        match v.as_str() {
            "auto" => cx.st().history.manual_scroll = false,
            "manual" => cx.st().history.manual_scroll = true,
            _ => {} // an invalid enum value is ignored
        }
        Ok(())
    }

    pub fn get_state(cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<Value> {
        current_state(cx)
    }

    /// `go(delta)`: `0` reloads; otherwise the tab traverses after this task.
    pub fn go(cx: &mut Cx<'_, '_, '_>, _this: Obj, delta: i32) -> R<()> {
        if delta == 0 {
            let url = cx.st().url.clone();
            crate::dom::navigation::reload(cx, url);
        } else {
            let n = op_number(cx);
            cx.st().history.ops.push((
                n,
                HistoryOp::Traverse {
                    delta,
                    to: None,
                    asked: false,
                },
            ));
            crate::frames::wanted(cx);
        }
        Ok(())
    }

    pub fn back(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<()> {
        go(cx, this, -1)
    }

    pub fn forward(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<()> {
        go(cx, this, 1)
    }

    pub fn push_state(
        cx: &mut Cx<'_, '_, '_>,
        _this: Obj,
        data: Value,
        _unused: String,
        url: Option<String>,
    ) -> R<()> {
        change(cx, &data, url, true)
    }

    pub fn replace_state(
        cx: &mut Cx<'_, '_, '_>,
        _this: Obj,
        data: Value,
        _unused: String,
        url: Option<String>,
    ) -> R<()> {
        change(cx, &data, url, false)
    }
}

pub mod pop_state_event {
    use super::*;

    pub fn constructor(cx: &mut Cx<'_, '_, '_>, ty: String, init: PopStateEventInit) -> R<Obj> {
        let data = EventData {
            ty,
            bubbles: init.bubbles,
            cancelable: init.cancelable,
            composed: init.composed,
            initialized: true,
            time: now(cx),
            detail: init.state,
            ..EventData::default()
        };
        Ok(cx.alloc(Iface::PopStateEvent, Slot::Event(Box::new(data))))
    }

    /// A constructed event's `state`; a fired one's is `history.state` (in this world).
    pub fn get_state(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Value> {
        let detail = match cx.realm.st.borrow().slot(this.slab()?) {
            Some(Slot::Event(e)) => e.detail.clone(),
            _ => return Err(Error::Type("Illegal invocation".into())),
        };
        match detail {
            Some(d) => Ok(d),
            None => current_state(cx),
        }
    }

    pub fn get_has_ua_visual_transition(_cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<bool> {
        Ok(false)
    }
}

/// `structuredClone(value, {transfer})`.
pub(crate) fn structured_clone(
    cx: &mut Cx<'_, '_, '_>,
    value: &Value,
    transfer: Vec<Value>,
) -> R<Value> {
    let (data, ports) = crate::dom::basics::send(cx, value, transfer, None)?;
    crate::dom::basics::receive(cx, &data, &ports).map(|(v, _)| v)
}

/// Serializes `value` for another context, moving the `ArrayBuffer`s and `ImageBitmap`s in
/// `transfer`: their bytes travel with the message and the sender's objects are left empty.
/// Anything else in the list is a `DataCloneError`. `ports` move with the value too; the
/// caller sees to that.
pub(crate) fn serialize_transfer(
    cx: &mut Cx<'_, '_, '_>,
    value: &Value,
    transfer: &[Value],
    ports: Vec<Value>,
) -> R<Vec<u8>> {
    let mut buffers: Vec<v8::Local<'_, v8::ArrayBuffer>> = Vec::with_capacity(transfer.len());
    let mut pictures: Vec<u32> = Vec::new();
    for t in transfer {
        let v = cx.local(t);
        if let Some((Obj::Slab(id), Iface::ImageBitmap)) = crate::cv::unwrap_any(cx, v) {
            let live = matches!(cx.st().slot(id), Some(Slot::ImageBitmap(Some(_))));
            if !live || pictures.contains(&id) {
                return Err(Error::dom(
                    "DataCloneError",
                    "Failed to execute 'postMessage': an ImageBitmap is detached or listed twice.",
                ));
            }
            pictures.push(id);
            continue;
        }
        let Ok(b) = v8::Local::<v8::ArrayBuffer>::try_from(v) else {
            return Err(Error::dom(
                "DataCloneError",
                "Failed to execute 'postMessage': pageon transfers only ArrayBuffers, ImageBitmaps and MessagePorts.",
            ));
        };
        if !b.is_detachable() || buffers.iter().any(|o| o.strict_equals(b.into())) {
            return Err(Error::dom(
                "DataCloneError",
                "Failed to execute 'postMessage': an ArrayBuffer is detached or listed twice.",
            ));
        }
        buffers.push(b);
    }
    let local = cx.local(value);
    let bytes = serialize_in(cx.scope, local, ports)?;
    for b in buffers {
        let _ = b.detach(None);
    }
    for id in pictures {
        if let Some(Slot::ImageBitmap(b)) = cx.st().slot_mut(id) {
            *b = None;
        }
    }
    Ok(bytes)
}
