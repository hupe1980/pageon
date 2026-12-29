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

/// What a page asked of the tab's history during a task.
#[derive(Debug, Clone)]
pub enum HistoryOp {
    /// A new entry of this document (`pushState`, a fragment navigation).
    Push {
        /// The entry's URL.
        url: String,
        /// Its state.
        state: Option<State>,
        /// Whether the page had a user activation (otherwise the entry it left is skippable
        /// for the agent's back and forward).
        activated: bool,
    },
    /// The current entry changed (`replaceState`, `location.replace` of a fragment).
    Replace {
        /// The entry's URL.
        url: String,
        /// Its state.
        state: Option<State>,
    },
    /// `history.go(delta)` (`back`: -1, `forward`: 1).
    Traverse(i32),
}

/// A document's view of the session history.
#[derive(Debug)]
pub struct HistoryState {
    /// Entries in the tab (set by the tab, updated by this document's pushes).
    pub length: u32,
    /// The current entry's index (likewise).
    pub index: u32,
    /// The current entry's serialized state.
    pub state: Option<State>,
    /// `history.state` per world, deserialized once per state.
    pub cache: Vec<(u32, usize, Value)>,
    /// `scrollRestoration` is `manual`.
    pub manual_scroll: bool,
    /// Requests for the tab, in order.
    pub ops: Vec<HistoryOp>,
    /// Page time of the last user activation (trusted click, key or selection).
    pub activated_at: Option<f64>,
    /// The activation opened a window: it opens no second one.
    pub opened_window: bool,
}

impl Default for HistoryState {
    fn default() -> Self {
        Self {
            length: 1,
            index: 0,
            state: None,
            cache: Vec::new(),
            manual_scroll: false,
            ops: Vec::new(),
            activated_at: None,
            opened_window: false,
        }
    }
}

impl HistoryState {
    /// Whether the page has a user activation now.
    pub fn activated(&self, now: f64) -> bool {
        self.activated_at.is_some_and(|t| now - t <= ACTIVATION_MS)
    }
}

/// The serializer's delegate: records why a value cannot be cloned.
struct Delegate {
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

    // Of the DOM objects (wrappers with internal fields), blobs, files, exceptions, keys,
    // rectangles, image data and bitmaps are cloneable here.
    fn write_host_object<'s>(
        &self,
        scope: &mut v8::PinScope<'s, '_>,
        object: v8::Local<'s, v8::Object>,
        out: &dyn v8::ValueSerializerHelper,
    ) -> Option<bool> {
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
        let message = "a platform object could not be cloned";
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

struct Reader;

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
    serialize_in(cx.scope, local)
}

/// The same for a value of the current context.
pub(crate) fn serialize_in(
    scope: &mut v8::PinScope<'_, '_>,
    local: v8::Local<'_, v8::Value>,
) -> R<Vec<u8>> {
    let error = Rc::new(RefCell::new(None));
    v8::tc_scope!(let tc, scope);
    let context = tc.get_current_context();
    let ser = v8::ValueSerializer::new(
        tc,
        Box::new(Delegate {
            error: error.clone(),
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
    deserialize_in(cx.scope, bytes)
}

/// The same for any context.
pub(crate) fn deserialize_in(scope: &mut v8::PinScope<'_, '_>, bytes: &[u8]) -> R<Value> {
    v8::tc_scope!(let tc, scope);
    let context = tc.get_current_context();
    let de = v8::ValueDeserializer::new(tc, Box::new(Reader), bytes);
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
    let (state, world) = (cx.st().history.state.clone(), cx.world);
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
fn rewritable(current: &url::Url, target: &url::Url) -> bool {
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
    let bytes = serialize(cx, data)?;
    if bytes.len() > MAX_STATE {
        return Err(Error::dom(
            "DataCloneError",
            format!("Failed to execute '{method}' on 'History': the state is larger than 16 MiB."),
        ));
    }
    let state = Some(Rc::new(bytes));
    let activated = {
        let t = now(cx);
        cx.st().history.activated(t)
    };
    let mut st = cx.st();
    st.url = target.to_string();
    st.history.state.clone_from(&state);
    st.history.cache.clear();
    if push {
        let next = (st.history.index + 1).min(MAX_ENTRIES - 1);
        st.history.length = next + 1;
        st.history.index = next;
        st.history.ops.push(HistoryOp::Push {
            url: target.to_string(),
            state,
            activated,
        });
    } else {
        st.history.ops.push(HistoryOp::Replace {
            url: target.to_string(),
            state,
        });
    }
    Ok(())
}

/// A fragment navigation: a new entry of this document, with no state.
pub(crate) fn fragment(cx: &mut Cx<'_, '_, '_>, url: &str, replace: bool) {
    let t = now(cx);
    let mut st = cx.st();
    let activated = st.history.activated(t);
    st.history.state = None;
    st.history.cache.clear();
    if replace {
        st.history.ops.push(HistoryOp::Replace {
            url: url.into(),
            state: None,
        });
    } else {
        let next = (st.history.index + 1).min(MAX_ENTRIES - 1);
        st.history.length = next + 1;
        st.history.index = next;
        st.history.ops.push(HistoryOp::Push {
            url: url.into(),
            state: None,
            activated,
        });
    }
}

/// Moves this document to one of its entries (the tab's same-document traversal): its URL and
/// state, then `popstate` with the state, and `hashchange` if only the fragment changed.
pub(crate) fn restore(
    cx: &mut Cx<'_, '_, '_>,
    url: &str,
    state: Option<State>,
    index: u32,
    length: u32,
) -> R<()> {
    let old = std::mem::replace(&mut cx.st().url, url.to_string());
    {
        let mut st = cx.st();
        st.history.state = state;
        st.history.cache.clear();
        st.history.index = index;
        st.history.length = length;
    }
    moved(cx, &old, url)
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
        Ok(cx.st().history.length)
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
            crate::frames::leave(cx, crate::realm::NavRequest::get(url, true));
        } else {
            cx.st().history.ops.push(HistoryOp::Traverse(delta));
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
    transfer: &[Value],
) -> R<Value> {
    let bytes = serialize_transfer(cx, value, transfer)?;
    deserialize(cx, &bytes)
}

/// Serializes `value` for another context, moving the `ArrayBuffer`s and `ImageBitmap`s in
/// `transfer`: their bytes travel with the message and the sender's objects are left empty.
/// Anything else in the list is a `DataCloneError`.
pub(crate) fn serialize_transfer(
    cx: &mut Cx<'_, '_, '_>,
    value: &Value,
    transfer: &[Value],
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
                "Failed to execute 'postMessage': pageon transfers only ArrayBuffers and ImageBitmaps.",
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
    let bytes = serialize(cx, value)?;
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
