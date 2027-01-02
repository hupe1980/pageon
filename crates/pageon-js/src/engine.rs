//! The engine: V8 (single-threaded), limits, the watchdog, realms and the event loop.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use pageon_dom::{Dom, NodeId};
use pageon_layout::{Stylesheet, Viewport};

use crate::cv::{self, Cx};
use crate::dom::scroll::{Amount, Scroller, Wheeled};

mod actions;
pub use actions::{Halt, Refuses, StatedRange, Typed};
mod context;
mod event_loop;
mod report;
mod streams;

pub(crate) use context::*;
use event_loop::*;
pub use report::page_error;
pub(crate) use report::*;

/// Scroll containers' offsets: `(node, x, y)`.
pub type ScrollOffsets = Vec<(NodeId, f64, f64)>;
use crate::dom::input::{DragKind, Dragged};
use crate::realm::{Realm, Shared, State, Target, Timer};
use crate::{PageError, PageErrorKind};

/// What a canvas with a 2D context shows.
#[derive(Debug, Clone, Copy)]
pub struct CanvasPicture<'a> {
    /// Width, height and premultiplied RGBA; `None` while nothing is drawn on it.
    pub rgba: Option<(u32, u32, &'a [u8])>,
    /// It found no room in the memory a page's pictures may hold, and shows nothing.
    pub lost: bool,
}

/// Limits on page scripts.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Wall time one task (script, timer, event) may run. A task over it is ended within an
    /// eighth of the limit more.
    pub task: Duration,
    /// JavaScript heap limit in bytes.
    pub heap: usize,
    /// Tasks run per settle.
    pub tasks: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            task: Duration::from_secs(10),
            heap: 512 << 20,
            tasks: 10_000,
        }
    }
}

/// A document's settings.
#[derive(Debug, Clone)]
pub struct RealmConfig {
    /// Document URL.
    pub url: String,
    /// Origin.
    pub origin: String,
    /// What `navigator` says (user agent, platform, `webdriver`, `userAgentData`): from the
    /// session's identity profile.
    pub navigator: pageon_env::Navigator,
    /// Viewport.
    pub viewport: Viewport,
    /// Stylesheets loaded with the page.
    pub stylesheets: Vec<Stylesheet>,
    /// The document as a network client (origin, top-level site).
    pub client: pageon_net::Client,
    /// The session's network state.
    pub net: Rc<RefCell<pageon_net::Net>>,
    /// Accept dialogs instead of dismissing them.
    pub accept_dialogs: bool,
    /// The key of the document's `crypto` stream: 32 bytes from the environment (the OS when
    /// live, the recording when replaying).
    pub crypto_key: [u8; 32],
}

/// What settling did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Settled {
    /// Tasks run.
    pub tasks: usize,
    /// Timers and messages still pending.
    pub pending: usize,
    /// Script requests not sent (the task limit stopped settling).
    pub pending_requests: usize,
    /// Virtual time spent (ms).
    pub virtual_ms: u64,
}

thread_local! {
    /// What holds the time of the running task.
    static HOLDER: RefCell<Option<crate::watchdog::Holder>> = const { RefCell::new(None) };
    /// Rejected promises without a handler, reported after the task's microtask checkpoint
    /// unless a handler is added by then.
    static REJECTED: RefCell<Vec<Rejected>> = const { RefCell::new(Vec::new()) };
    /// Uncaught exceptions not yet announced to their window (`error` events), with the
    /// realm they were thrown in.
    static THROWN: RefCell<Vec<Uncaught>> = const { RefCell::new(Vec::new()) };
}

extern "C" fn promise_rejected(msg: v8::PromiseRejectMessage) {
    // Nothing may unwind out of a V8 callback.
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        v8::callback_scope!(unsafe scope, &msg);
        let promise = msg.get_promise();
        let Some(context) = promise.get_creation_context(scope) else {
            return;
        };
        let scope = &mut v8::ContextScope::new(scope, context);
        match msg.get_event() {
            v8::PromiseRejectEvent::PromiseRejectWithNoHandler => {
                let value = msg
                    .get_value()
                    .unwrap_or_else(|| v8::undefined(scope).into());
                let message = v8::Exception::create_message(scope, value);
                let mut err = describe(scope, value, Some(message));
                err.message = format!(
                    "Uncaught (in promise) {}",
                    err.message.trim_start_matches("Uncaught ")
                );
                let g = v8::Global::new(scope, promise);
                let reason = v8::Global::new(scope, value);
                REJECTED.with(|r| r.borrow_mut().push((g, reason, err)));
            }
            v8::PromiseRejectEvent::PromiseHandlerAddedAfterReject => {
                // A promise is listed once; handlers are usually added in rejection order
                // (`Promise.allSettled` over many), so the search ends early.
                let found = REJECTED.with(|r| {
                    let mut r = r.borrow_mut();
                    let i = r
                        .iter()
                        .position(|(p, _, _)| v8::Local::new(&*scope, p) == promise);
                    i.map(|i| r.remove(i)).is_some()
                });
                if !found
                    && let Some((realm, _)) = crate::realm::current(scope)
                    && let Ok(mut st) = realm.st.try_borrow_mut()
                {
                    st.rejected
                        .retain(|u| v8::Local::new(&*scope, &u.promise) != promise);
                }
            }
            _ => {}
        }
    }));
}

/// Holds the time of the running task while it waits for the network.
pub(crate) fn hold() -> Option<crate::watchdog::Held> {
    HOLDER.with(|h| h.borrow().as_ref().map(crate::watchdog::Holder::hold))
}

/// An engine's isolate, and whether it reached its memory limit.
type Heap = (v8::IsolateHandle, Arc<AtomicBool>);

/// The heaps of the engines there are, by engine number. Engines nest (a page's script opens a
/// frame of another origin), so the one whose limit V8 reports is not always the last entered.
static HEAPS: std::sync::Mutex<std::collections::BTreeMap<usize, Heap>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

fn heaps() -> std::sync::MutexGuard<'static, std::collections::BTreeMap<usize, Heap>> {
    HEAPS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Called by V8 near the heap limit: ends the running script and grants headroom so it can
/// unwind (a safe `extern "C" fn` coerces to V8's callback type). `engine` is the engine's
/// number, not an address.
extern "C" fn near_heap_limit(
    engine: *mut std::ffi::c_void,
    current: usize,
    _initial: usize,
) -> usize {
    if let Some((h, hit)) = heaps().get(&engine.addr()) {
        hit.store(true, SeqCst);
        h.terminate_execution();
    }
    current + (64 << 20)
}

/// Where the watchdog found a task that ran too long (in the isolate's slot).
#[derive(Default)]
struct Overrun {
    /// Set by the watchdog with its interrupt. An interrupt V8 only runs in a later task finds
    /// it unset, and ends nothing.
    wanted: Arc<AtomicBool>,
    /// The first document's context: a stack is only read inside one (any will do).
    context: Option<v8::Global<v8::Context>>,
    /// Script, line and column (1-based) of the innermost frame that has a name.
    at: Option<(String, u32, u32)>,
}

/// Called by V8 on the engine's thread, between two steps of the running script: notes where it
/// is, and ends it.
#[allow(unsafe_code)]
unsafe extern "C" fn overrun(isolate: v8::UnsafeRawIsolatePtr, _data: *mut std::ffi::c_void) {
    // Nothing may unwind out of a V8 callback.
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // SAFETY: V8 passes the isolate that runs this callback, for the time it runs.
        let mut isolate = unsafe { v8::Isolate::from_raw_isolate_ptr(isolate) };
        if !isolate
            .get_slot::<Overrun>()
            .is_some_and(|o| o.wanted.swap(false, SeqCst))
        {
            return;
        }
        let context = isolate
            .get_slot::<Overrun>()
            .and_then(|o| o.context.clone());
        let at = context.and_then(|context| {
            v8::callback_scope!(unsafe scope, &mut isolate);
            let context = v8::Local::new(scope, context);
            let scope = &v8::ContextScope::new(scope, context);
            v8::StackTrace::current_stack_trace(scope, 32).and_then(|t| {
                (0..t.get_frame_count()).find_map(|i| {
                    let f = t.get_frame(scope, i)?;
                    let name = f.get_script_name_or_source_url(scope)?;
                    let name = name.to_rust_string_lossy(scope);
                    let line = u32::try_from(f.get_line_number()).unwrap_or(0);
                    let column = u32::try_from(f.get_column()).unwrap_or(0);
                    (!name.is_empty()).then_some((name, line, column))
                })
            })
        });
        if let Some(o) = isolate.get_slot_mut::<Overrun>() {
            o.at = at;
        }
        isolate.terminate_execution();
    }));
}

pub(crate) fn platform() {
    static INIT: OnceLock<()> = OnceLock::new();
    INIT.get_or_init(|| {
        // Maglev is the top tier. A single-threaded V8 (D026) runs its optimizing compilers
        // on the page's own thread, and TurboFan's compile time is rarely won back within
        // a page's life: on a news front page it was half of all CPU time for 2 % of the
        // time spent in the code it made. Maglev compiles about ten times faster; a
        // numeric loop runs at most 15 % slower without TurboFan, and ten times slower
        // without Maglev. The old generation starts at 64 MB: from its small default, a heavy
        // page is collected in full several times while it loads.
        v8::V8::set_flags_from_string(
            "--single-threaded --no-turbofan --stack-size=900 --initial-old-space-size=64",
        );
        let p = v8::new_single_threaded_default_platform(false).make_shared();
        v8::V8::initialize_platform(p);
        v8::V8::initialize();
    });
}

/// Context indices from here on are isolated worlds (below are documents' main worlds).
pub const WORLD_BASE: usize = 1 << 24;

/// The JavaScript engine of one page (its documents share a clock and a heap).
///
/// The V8 isolate is not entered at rest: every operation locks it for its duration, so
/// engines can be created and dropped in any order, and pages can stay live in tabs.
pub struct Engine {
    templates: Rc<Vec<v8::Global<v8::FunctionTemplate>>>,
    pub(crate) realms: Vec<(v8::Global<v8::Context>, Rc<Realm>)>,
    /// Isolated worlds' contexts (`(context, realm, world)`), addressed as `WORLD_BASE + i`.
    pub(crate) worlds: Vec<(v8::Global<v8::Context>, Rc<Realm>, u32)>,
    pub(crate) shared: Rc<RefCell<Shared>>,
    limits: Limits,
    memory_hit: Arc<AtomicBool>,
    pub(crate) tally: crate::dom::reclaim::Tally,
    pub(crate) scripts: usize,
    /// Registry keys of this engine's realms.
    keys: Vec<u32>,
    /// Values held for protocol clients (`eval`).
    pub(crate) handles: std::collections::HashMap<u32, cv::Value>,
    pub(crate) next_handle: u32,
    /// The security token of the engine's main-world contexts (one origin per engine).
    token: Option<v8::Global<v8::Value>>,
    handle: v8::IsolateHandle,
    pub(crate) code: crate::code::Code,
    /// Set while an action runs.
    pub(crate) watch: Option<crate::briefly::Watch>,
    /// Started with the first task.
    watchdog: Option<crate::watchdog::Watchdog>,
    // Last: handles above are released before the isolate goes.
    pub(crate) isolate: v8::SharedIsolate,
}

/// Turns a new isolate into one that is entered only while locked.
#[allow(unsafe_code)]
fn share(isolate: v8::OwnedIsolate) -> v8::SharedIsolate {
    // SAFETY: `try_into_shared` requires the embedder state attached to the isolate (context
    // slots holding `Rc<Realm>`, callbacks) to be `Send`, because a shared isolate may move
    // between threads. It never does here: the isolate lives inside `Engine`, which is `!Send`
    // (it holds `Rc`s), so it is locked and dropped only on the thread that created it. No
    // `Global::open` reference is live, the isolate is the current one, and it has no weak
    // handles, cppgc heap or snapshot creator.
    match unsafe { isolate.try_into_shared() } {
        Ok(shared) => shared,
        Err(e) => panic!("V8 isolate could not be shared: {e}"),
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // A heap that fills up from here on has no script to end.
        let number = self.shared.borrow().engine as usize;
        heaps().remove(&number);
        for k in self.keys.drain(..) {
            crate::realm::unregister(k);
        }
    }
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine")
            .field("realms", &self.realms.len())
            .finish_non_exhaustive()
    }
}

/// Elements that scripts listen on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Listening {
    /// For a click or a press of the pointer.
    pub presses: Vec<NodeId>,
    /// For `drop`.
    pub drops: Vec<NodeId>,
    /// For a right click.
    pub rights: Vec<NodeId>,
    /// For a double click.
    pub doubles: Vec<NodeId>,
}

/// Most tasks of its databases that a page runs when it is left.
const MAX_LAST_TASKS: usize = 1000;

impl Engine {
    /// A new engine whose clock starts at `now_ms` (Unix ms) and whose `Math.random` is seeded
    /// with `seed`, both from the environment.
    pub fn new(now_ms: u64, seed: u64, limits: Limits) -> Self {
        platform();
        // Scripts write styles before any is computed; both must know the same properties.
        pageon_style::prefs();
        let mut params = v8::CreateParams::default().heap_limits(0, limits.heap);
        let blob = crate::snapshot::blob();
        if let Some(blob) = blob {
            params = params
                .snapshot_blob(blob.into())
                .external_references(crate::snapshot::refs().into());
        }
        let mut isolate = v8::Isolate::new(params);
        isolate.set_microtasks_policy(v8::MicrotasksPolicy::Explicit);
        isolate.set_promise_reject_callback(promise_rejected);
        isolate.set_host_import_module_dynamically_callback(crate::modules::dynamic_import_hook);
        isolate.set_host_initialize_import_meta_object_callback(crate::modules::import_meta_hook);
        isolate.set_modify_code_generation_from_strings_callback(crate::policy::strings_hook);
        isolate.set_allow_wasm_code_generation_callback(crate::policy::wasm_hook);
        REJECTED.with(|r| r.borrow_mut().clear());
        static NEXT_ENGINE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let number = NEXT_ENGINE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let memory_hit = Arc::new(AtomicBool::new(false));
        heaps().insert(
            number as usize,
            (isolate.thread_safe_handle(), memory_hit.clone()),
        );
        isolate.add_near_heap_limit_callback(
            near_heap_limit,
            std::ptr::without_provenance_mut(number as usize),
        );
        let templates = {
            let hs = std::pin::pin!(v8::HandleScope::new(&mut isolate));
            let hs = &mut hs.init();
            crate::realm::prepare(hs);
            match blob {
                Some(_) => crate::snapshot::templates(hs),
                None => crate::generated::templates(hs),
            }
        };
        if blob.is_some() {
            isolate.set_slot(FromSnapshot);
        }
        isolate.set_slot(Overrun::default());
        let handle = isolate.thread_safe_handle();
        let isolate = share(isolate);
        let shared = Shared {
            now: now_ms as f64,
            origin: now_ms as f64,
            rng: seed | 1,
            engine: number,
            ..Shared::default()
        };
        Self {
            isolate,
            handle,
            templates: Rc::new(templates),
            realms: Vec::new(),
            worlds: Vec::new(),
            shared: Rc::new(RefCell::new(shared)),
            limits,
            memory_hit,
            tally: Default::default(),
            scripts: 0,
            keys: Vec::new(),
            handles: Default::default(),
            next_handle: 0,
            token: None,
            code: Default::default(),
            watch: None,
            watchdog: None,
        }
    }

    /// Adds a document; returns its realm number.
    pub fn add_realm(&mut self, dom: Rc<RefCell<Dom>>, cfg: RealmConfig) -> usize {
        self.add_realm_after(dom, cfg, None)
    }

    /// [`add_realm`](Self::add_realm) in the place of the realm `before` (a frame's empty
    /// document): scripts that kept its window have the new document's.
    pub fn add_realm_after(
        &mut self,
        dom: Rc<RefCell<Dom>>,
        cfg: RealmConfig,
        before: Option<usize>,
    ) -> usize {
        let before = before.and_then(|r| self.realm(r)).cloned();
        self.add_realm_with(dom, cfg, None, before.as_ref())
    }

    /// Adds a dedicated worker's realm (no document), linked to its `Worker`.
    pub(crate) fn add_worker_realm(
        &mut self,
        cfg: RealmConfig,
        link: crate::dom::workers::Link,
    ) -> usize {
        let realm = self.add_realm_with(Rc::new(RefCell::new(Dom::new())), cfg, Some(link), None);
        // Its time began as it was made, and its script reads a time above 0.
        self.shared.borrow_mut().tick();
        realm
    }

    fn add_realm_with(
        &mut self,
        dom: Rc<RefCell<Dom>>,
        cfg: RealmConfig,
        worker: Option<crate::dom::workers::Link>,
        before: Option<&Rc<Realm>>,
    ) -> usize {
        let id = self.realms.len();
        let realm = new_realm(
            id,
            dom,
            cfg,
            self.templates.clone(),
            self.shared.clone(),
            worker,
        );
        let (g, kept) = self.new_context(&realm, 0, before);
        realm.worlds.borrow_mut().push(crate::realm::World {
            name: String::new(),
            context: kept,
            index: id,
        });
        self.shared.borrow_mut().realms.push(Rc::downgrade(&realm));
        if let Some(o) = self.isolate.lock().get_slot_mut::<Overrun>() {
            o.context.get_or_insert_with(|| g.clone());
        }
        self.realms.push((g, realm));
        id
    }

    /// Takes in the realms scripts made (frames' `about:blank` documents).
    fn adopt(&mut self) {
        let made = std::mem::take(&mut self.shared.borrow_mut().adopted);
        for (g, realm, key) in made {
            self.keys.push(key);
            self.realms.push((g, realm));
        }
    }

    /// This engine's id (distinct for every engine in the process).
    pub fn id(&self) -> u64 {
        self.shared.borrow().engine
    }

    /// Places a realm in a page's frame tree, as context `context`.
    pub fn set_frame(
        &mut self,
        realm: usize,
        frames: Rc<RefCell<crate::frames::Frames>>,
        context: u32,
    ) {
        if let Some(r) = self.realm(realm) {
            let name = frames
                .borrow()
                .entries
                .get(context as usize)
                .map(|e| e.name.clone())
                .unwrap_or_default();
            let mut st = r.st.borrow_mut();
            st.frame = Some((frames, context));
            st.window_name = name;
            drop(st);
            r.fit_window();
        }
    }

    /// Where the first message for this engine's documents is in the page's mailbox, if there
    /// is one; past all of them for a window another engine's document gave another size.
    pub fn first_mail(&self) -> Option<usize> {
        let frames = self.frame_tree()?;
        let id = self.id();
        let f = frames.borrow();
        f.mailbox
            .iter()
            .position(|m| f.engine_of(m.to) == Some(id))
            .or_else(|| self.resized_from_outside(&f).next().map(|_| usize::MAX))
    }

    /// The documents whose window another engine's document gave another size.
    fn resized_from_outside<'a>(
        &'a self,
        frames: &'a crate::frames::Frames,
    ) -> impl Iterator<Item = &'a Rc<Realm>> {
        self.realms.iter().map(|(_, r)| r).filter(|r| {
            let st = r.st.borrow();
            let window = st
                .frame
                .as_ref()
                .and_then(|(_, own)| frames.entries.get(*own as usize)?.window);
            r.worker.is_none() && window.is_some_and(|w| w != st.viewport)
        })
    }

    /// Measures the windows of all frames the engine's documents hold; whether any changed.
    fn measure_frames(&self) -> bool {
        let mut any = false;
        for (_, r) in &self.realms {
            any |= r.worker.is_none() && r.measure_frames(true);
        }
        any
    }

    /// The frame tree the engine's documents are in.
    pub(crate) fn frame_tree(&self) -> Option<Rc<RefCell<crate::frames::Frames>>> {
        self.realms
            .iter()
            .find_map(|(_, r)| r.st.borrow().frame.as_ref().map(|(f, _)| f.clone()))
    }

    /// A context for `realm` in `world`, with the window's interfaces, the extras and the
    /// clock and RNG prelude: the main world's, or an isolated world's (same document, its own
    /// globals and prototypes).
    fn new_context(
        &mut self,
        realm: &Rc<Realm>,
        world: u32,
        before: Option<&Rc<Realm>>,
    ) -> (v8::Global<v8::Context>, v8::Global<v8::Context>) {
        let mut locker = self.isolate.lock();
        let hs = std::pin::pin!(v8::HandleScope::new(&mut *locker));
        let hs = &mut hs.init();
        let (g, kept, key) =
            build_context(hs, &self.templates, &mut self.token, realm, world, before);
        self.keys.push(key);
        (g, kept)
    }

    /// The context index of `realm`'s isolated world `name`, created on first use (`""` is the
    /// main world). A document holds at most [`crate::realm::MAX_WORLDS`] worlds.
    pub fn world(&mut self, realm: usize, name: &str) -> Result<usize, String> {
        let Some(r) = self.realm(realm).cloned() else {
            return Err("the document is gone".into());
        };
        if let Some(w) = r.worlds.borrow().iter().find(|w| w.name == name) {
            return Ok(w.index);
        }
        let n = r.worlds.borrow().len();
        if n > crate::realm::MAX_WORLDS {
            return Err(format!(
                "a document holds at most {} isolated worlds",
                crate::realm::MAX_WORLDS
            ));
        }
        let world = u32::try_from(n).unwrap_or(u32::MAX);
        let (g, kept) = self.new_context(&r, world, None);
        let index = WORLD_BASE + self.worlds.len();
        self.worlds.push((g, r.clone(), world));
        r.worlds.borrow_mut().push(crate::realm::World {
            name: name.to_string(),
            context: kept,
            index,
        });
        Ok(index)
    }

    /// A context by index: a document's main world, or an isolated world.
    pub(crate) fn entry(&self, i: usize) -> Option<(&v8::Global<v8::Context>, &Rc<Realm>, u32)> {
        if i >= WORLD_BASE {
            self.worlds.get(i - WORLD_BASE).map(|(c, r, w)| (c, r, *w))
        } else {
            self.realms.get(i).map(|(c, r)| (c, r, 0))
        }
    }

    /// The realm's state, for the loader.
    pub fn realm(&self, id: usize) -> Option<&Rc<Realm>> {
        self.entry(id).map(|(_, r, _)| r)
    }

    /// Scripts run so far.
    pub fn scripts_run(&self) -> usize {
        self.scripts
    }

    /// Whether the memory limit was hit (no more scripts run on this page).
    pub fn exhausted(&self) -> bool {
        self.memory_hit.load(SeqCst)
    }

    /// Runs `f` with the time-limit watchdog armed; returns whether it terminated the task.
    pub(crate) fn guarded<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> (T, bool) {
        let handle = self.handle.clone();
        let limit = self.limits.task;
        if self.watchdog.as_ref().is_some_and(|w| !w.alive()) {
            std::mem::forget(self.watchdog.take());
        }
        let isolate = &self.isolate;
        let watchdog = self.watchdog.get_or_insert_with(|| {
            let wanted = isolate
                .lock()
                .get_slot::<Overrun>()
                .map(|o| o.wanted.clone())
                .unwrap_or_default();
            // No thread, no time limit: no task runs without one.
            crate::watchdog::Watchdog::new(limit, move || {
                wanted.store(true, SeqCst);
                handle.request_interrupt(overrun, std::ptr::null_mut());
            })
            .unwrap_or_else(|e| panic!("cannot start the watchdog thread: {e}"))
        });
        {
            let mut sh = self.shared.borrow_mut();
            (sh.clock_reads, sh.waited) = (0, 0);
        }
        HOLDER.with(|h| *h.borrow_mut() = Some(watchdog.holder()));
        let armed = watchdog.arm();
        let r = f(self);
        self.adopt();
        let fired = self.watchdog.as_ref().is_some_and(|w| w.disarm(armed));
        let mut locker = self.isolate.lock();
        if fired && let Some(o) = locker.get_slot_mut::<Overrun>() {
            o.wanted.store(false, SeqCst);
        }
        if fired || locker.is_execution_terminating() {
            locker.cancel_terminate_execution();
        }
        (r, fired)
    }

    pub(crate) fn terminated(&mut self, fired: bool, source: &str) {
        if self.exhausted() {
            if !self
                .shared
                .borrow()
                .errors
                .iter()
                .any(|e| e.kind == PageErrorKind::MemoryLimit)
            {
                self.report(
                    PageErrorKind::MemoryLimit,
                    "script terminated: memory limit",
                    source,
                );
            }
        } else if fired {
            let at = self
                .isolate
                .lock()
                .get_slot_mut::<Overrun>()
                .and_then(|o| o.at.take());
            let (source, line, column) = at.unwrap_or_else(|| (source.into(), 0, 0));
            self.report(
                PageErrorKind::TimeLimit,
                "script terminated: time limit",
                source,
            );
            if let Some(e) = self.shared.borrow_mut().errors.last_mut() {
                (e.line, e.column) = (line, column);
            }
        }
    }

    /// Runs a classic script in a realm (`script` is its element, for `document.currentScript`).
    pub fn run_script(&mut self, realm: usize, source: &str, name: &str, script: Option<NodeId>) {
        if self.exhausted() || realm >= self.realms.len() {
            return;
        }
        self.scripts += 1;
        let (_, fired) = self.guarded(|e| {
            let (ctx, r) = (&e.realms[realm].0, e.realms[realm].1.clone());
            r.st.borrow_mut().current_script = script;
            let net = r.st.borrow().net.clone();
            let kept = e.code.find(&mut net.borrow_mut().code, false, source);
            let mut locker = e.isolate.lock();
            let hs = std::pin::pin!(v8::HandleScope::new(&mut *locker));
            let hs = &mut hs.init();
            let context = v8::Local::new(hs, ctx);
            let scope = &mut v8::ContextScope::new(hs, context);
            {
                v8::tc_scope!(let tc, scope);
                let (Some(code), Some(n)) =
                    (v8::String::new(tc, source), v8::String::new(tc, name))
                else {
                    return;
                };
                // A parsed script's lines count from its tag, as browsers report them.
                let line = script
                    .and_then(|s| r.dom.borrow().script_line(s))
                    .map_or(0, |l| i32::try_from(l.saturating_sub(1)).unwrap_or(0));
                let origin = v8::ScriptOrigin::new(
                    tc,
                    n.into(),
                    line,
                    0,
                    false,
                    0,
                    None,
                    false,
                    false,
                    false,
                    None,
                );
                let ok = e
                    .code
                    .script(tc, code, &origin, kept.as_deref())
                    .and_then(|s| s.run(tc))
                    .is_some();
                if !ok
                    && !tc.is_execution_terminating()
                    && let Some(ex) = tc.exception()
                {
                    let msg = tc.message();
                    let err = page_error(tc, ex, msg);
                    r.shared.borrow_mut().push_error(err);
                }
            }
            if !scope.is_execution_terminating() {
                let mut cx = Cx {
                    scope,
                    realm: r.clone(),
                    world: 0,
                };
                let _ = crate::dom::deliver_page_errors(&mut cx);
                cx.scope.perform_microtask_checkpoint();
                notify_observers(&mut cx);
            }
            r.st.borrow_mut().current_script = None;
        });
        report_rejections(&self.shared);
        self.terminated(fired, name);
        self.shared.borrow_mut().tag_errors(realm);
    }

    /// Hands every canvas element with a 2D context to `f`.
    pub fn each_canvas(&self, realm: usize, mut f: impl FnMut(NodeId, CanvasPicture<'_>)) {
        let Some(r) = self.realm(realm) else { return };
        for (id, c) in r.st.borrow().canvases.elements() {
            let picture = CanvasPicture {
                rgba: c.picture(),
                lost: c.lost(),
            };
            f(id, picture);
        }
    }

    /// The canvases of a document that hold a picture.
    pub fn drawn_canvases(&self, realm: usize) -> Vec<NodeId> {
        let mut out = Vec::new();
        self.each_canvas(realm, |id, c| {
            if c.rgba.is_some() {
                out.push(id);
            }
        });
        out
    }

    /// The words on a canvas now: each with its box as shares of the canvas, and whether it
    /// runs in another direction than from left to right.
    pub fn written(&self, realm: usize, canvas: NodeId) -> Vec<(String, [f32; 4], bool)> {
        let Some(r) = self.realm(realm) else {
            return Vec::new();
        };
        let st = r.st.borrow();
        let found = st.canvases.elements().find(|(id, _)| *id == canvas);
        let Some((words, (w, h))) = found.map(|(_, c)| c.written()) else {
            return Vec::new();
        };
        let part = |r: kurbo::Rect| {
            let share = |v: f64, of: u32| (v / f64::from(of)) as f32;
            [
                share(r.x0, w),
                share(r.y0, h),
                share(r.width(), w),
                share(r.height(), h),
            ]
        };
        let words = words.into_iter();
        words.map(|x| (x.text, part(x.at), x.turned)).collect()
    }

    /// Whether a part of a canvas (`x, y, width, height`, as shares of its size) holds more
    /// than one colour, by at most 16 rows of 128 pixels.
    pub fn is_drawn(&self, realm: usize, canvas: NodeId, part: [f32; 4]) -> bool {
        const ROWS: u32 = 16;
        const COLUMNS: u32 = 128;
        /// Colours closer than this in every channel are one: a page may shade its paper.
        const NEAR: u8 = 32;
        let Some(r) = self.realm(realm) else {
            return false;
        };
        let st = r.st.borrow();
        let picture = st.canvases.elements().find(|(id, _)| *id == canvas);
        let Some((w, h, rgba)) = picture.and_then(|(_, c)| c.picture()) else {
            return false;
        };
        let span = |at: f32, long: f32, size: u32| {
            let of = |v: f32| (v.clamp(0.0, 1.0) * size as f32) as u32;
            (of(at).min(size), of(at + long).min(size))
        };
        let ((x0, x1), (y0, y1)) = (span(part[0], part[2], w), span(part[1], part[3], h));
        let (across, down) = ((x1 - x0).div_ceil(COLUMNS), (y1 - y0).div_ceil(ROWS));
        if across == 0 || down == 0 {
            return false;
        }
        let mut first: Option<&[u8]> = None;
        for y in (y0..y1).step_by(down as usize) {
            for x in (x0..x1).step_by(across as usize) {
                let i = (y as usize * w as usize + x as usize) * 4;
                let Some(p) = rgba.get(i..i + 4) else {
                    return false;
                };
                let f = *first.get_or_insert(p);
                if f.iter().zip(p).any(|(a, b)| a.abs_diff(*b) >= NEAR) {
                    return true;
                }
            }
        }
        false
    }

    /// Starts or ends the parser's time for `document.write`.
    pub fn set_parsing(&self, realm: usize, parsing: bool) {
        if let Some(r) = self.realm(realm) {
            r.st.borrow_mut().written = parsing.then(String::new);
        }
    }

    /// What `document.write` wrote since the last call (empty when nothing).
    pub fn take_written(&self, realm: usize) -> String {
        self.realm(realm)
            .and_then(|r| r.st.borrow_mut().written.as_mut().map(std::mem::take))
            .unwrap_or_default()
    }

    /// Sets `document.readyState` and fires `readystatechange` at the document.
    pub fn set_ready_state(&mut self, realm: usize, state: &'static str) {
        let Some(r) = self.realm(realm).cloned() else {
            return;
        };
        let now = {
            let sh = r.shared.borrow();
            sh.now - r.origin.get()
        };
        {
            let mut st = r.st.borrow_mut();
            st.ready_state = state;
            crate::dom::navigation_timing::state(&mut st.milestones, state, now);
        }
        let root = r.dom.borrow().root();
        self.fire(realm, Target::Node(root), "readystatechange", false);
    }

    /// Fires a simple event (`DOMContentLoaded`, `load`) at a target.
    pub fn fire(&mut self, realm: usize, target: Target, ty: &str, bubbles: bool) {
        if self.exhausted() || realm >= self.realms.len() {
            return;
        }
        let (_, fired) = self.guarded(|e| {
            e.with_cx(realm, |cx| {
                use crate::dom::navigation_timing as timing;
                let own = match ty {
                    "DOMContentLoaded" => true,
                    "load" => matches!(target, Target::Window),
                    _ => false,
                };
                if own {
                    timing::event(cx, ty, false);
                }
                let _ = crate::dom::event_target::fire(cx, target, ty, bubbles, false);
                if own {
                    timing::event(cx, ty, true);
                    if ty == "DOMContentLoaded" {
                        crate::dom::autofocus::parsed(cx);
                    } else {
                        timing::loaded(cx);
                        if !std::mem::replace(&mut cx.st().shown, true) {
                            let _ = crate::dom::page_transition_event::shown(cx);
                        }
                    }
                }
            });
        });
        self.terminated(fired, ty);
    }

    /// Fires the events of the images that load before the window does.
    pub fn load_images(&mut self, realm: usize) {
        let due = self.with_cx(realm, crate::dom::images::before_load);
        for (id, ty) in due.unwrap_or_default() {
            self.fire(realm, Target::Node(id), ty, false);
        }
    }

    /// Runs `f` in a context of its own, without a page.
    pub(crate) fn plain<T>(
        &mut self,
        f: impl for<'s, 'i> FnOnce(&mut v8::PinScope<'s, 'i>) -> T,
    ) -> T {
        let mut locker = self.isolate.lock();
        let hs = std::pin::pin!(v8::HandleScope::new(&mut *locker));
        let hs = &mut hs.init();
        let context = v8::Context::new(hs, v8::ContextOptions::default());
        f(&mut v8::ContextScope::new(hs, context))
    }

    /// Runs `f` with a call context in a realm, then a microtask checkpoint.
    pub fn with_cx<T>(
        &mut self,
        realm: usize,
        f: impl FnOnce(&mut Cx<'_, '_, '_>) -> T,
    ) -> Option<T> {
        let (ctx, r, world) = if realm >= WORLD_BASE {
            let (c, r, w) = self.worlds.get(realm - WORLD_BASE)?;
            (c, r.clone(), *w)
        } else {
            let (c, r) = self.realms.get(realm)?;
            (c, r.clone(), 0)
        };
        let r_id = r.id;
        if r.st.borrow().closed {
            return None;
        }
        let errors_before = r.worker.map(|_| self.shared.borrow().errors.len());
        let mut locker = self.isolate.lock();
        let hs = std::pin::pin!(v8::HandleScope::new(&mut *locker));
        let hs = &mut hs.init();
        let context = v8::Local::new(hs, ctx);
        let scope = &mut v8::ContextScope::new(hs, context);
        let out = {
            let mut cx = Cx {
                scope,
                realm: r.clone(),
                world,
            };
            f(&mut cx)
        };
        if !scope.is_execution_terminating() {
            scope.perform_microtask_checkpoint();
            let mut cx = Cx {
                scope,
                realm: r,
                world,
            };
            crate::indexeddb::settle(&mut cx);
            cx.st().drop_unseen_events();
            notify_observers(&mut cx);
        }
        report_rejections(&self.shared);
        self.shared.borrow_mut().tag_errors(r_id);
        if let Some(before) = errors_before {
            self.forward_errors(r_id, before);
        }
        Some(out)
    }

    /// Keeps `job` until the answer `ticket` names comes.
    pub(crate) fn park(&mut self, ticket: u64, job: crate::realm::Parked) {
        self.shared
            .borrow_mut()
            .waiting
            .entry(ticket)
            .or_default()
            .push(job);
    }

    /// The history requests the page made since the last call (applied by the tab).
    pub fn take_history(&mut self, realm: usize) -> Vec<(u64, crate::HistoryOp)> {
        self.realm(realm)
            .map(|r| std::mem::take(&mut r.st.borrow_mut().history.ops))
            .unwrap_or_default()
    }

    /// Tells the document where it is in the tab's history.
    pub fn set_history(&mut self, realm: usize, at: crate::HistoryAt) {
        let Some(r) = self.realm(realm) else { return };
        let gone = {
            let mut st = r.st.borrow_mut();
            let mut before = std::mem::take(&mut st.history.places).into_iter();
            let gone = st.navigation_script.is_some()
                && before.any(|b| at.places.iter().all(|p| p.id != b.id));
            st.history.set(at);
            gone
        };
        if gone {
            let _ = self.input(realm, "dispose", |cx| {
                crate::dom::navigation::cut(cx);
                Ok(())
            });
        }
    }

    /// Tells a page that the tab does not go to the entry `to`, which it asked for, or that its
    /// window is gone (`None`).
    pub fn refuse_history(&mut self, realm: usize, to: Option<String>) {
        if self
            .realm(realm)
            .is_some_and(|r| r.st.borrow().navigation_script.is_some())
        {
            let _ = self.input(realm, "navigateerror", |cx| {
                crate::dom::navigation::refuse(cx, to);
                Ok(())
            });
        }
    }

    /// Whether the document of a frame may send the tab through its history: a sandbox needs the
    /// flag that lets it send the tab elsewhere.
    pub fn may_move_tab(&self, realm: usize) -> bool {
        let by_user = self.activated(realm);
        self.realm(realm).is_some_and(|r| {
            let sandbox = r.st.borrow().client.sandbox;
            sandbox.is_none_or(|s| s.top || s.top_by_user && by_user)
        })
    }

    /// Whether the page has a user activation now.
    pub fn activated(&self, realm: usize) -> bool {
        self.realm(realm).is_some_and(|r| {
            let now = {
                let sh = r.shared.borrow();
                sh.now - r.origin.get()
            };
            r.st.borrow().history.activated(now)
        })
    }

    /// Tells a new document, before its scripts run, how long it took to arrive (ms): its time
    /// began that long ago.
    pub fn took(&mut self, realm: usize, ms: u64) {
        if let Some(r) = self.realm(realm) {
            let ms = (ms as f64).max(r.arrival.get());
            r.origin.set(r.shared.borrow().now - ms);
            r.arrival.set(ms);
        }
    }

    /// Tells a new document, before its scripts run, where in the tab's history it is and how
    /// the tab came to it.
    pub fn arrive(&mut self, realm: usize, mut at: crate::HistoryAt, by: Option<crate::Arrival>) {
        if let Some(r) = self.realm(realm) {
            let mut st = r.st.borrow_mut();
            Rc::make_mut(&mut at.places[at.index]).url = st.url.clone();
            st.history.set(at);
            st.history.arrival = by;
        }
    }

    /// Fires `navigate` for a move of the tab to entry `index`, asked for by the agent
    /// (`forced`: the page cannot stop it) or by the page. Whether the tab goes there.
    pub fn may_traverse(&mut self, realm: usize, index: usize, forced: bool) -> bool {
        let mut goes = true;
        let _ = self.input(realm, "navigate", |cx| {
            goes = crate::dom::navigation::traverse(cx, index, forced);
            Ok(())
        });
        goes
    }

    /// Moves the document to one of its own history entries: URL, state, `popstate` and
    /// (fragment change) `hashchange`, then the entry's viewport scroll if given
    /// (`scrollRestoration` `auto`), after the page re-rendered for it.
    pub fn restore_history(&mut self, realm: usize, at: crate::HistoryAt, scroll: (f64, f64)) {
        let _ = self.input(realm, "popstate", |cx| {
            cx.st().history.scroll = Some(scroll);
            crate::dom::session::restore(cx, at)?;
            // What takes the move over scrolls when it is done.
            let manual = cx.st().history.manual_scroll;
            if !manual && !crate::dom::navigation::scrolls(cx) {
                crate::dom::navigation::restore_scroll(cx);
            }
            Ok(())
        });
    }

    /// The document's URL (it changes in place with the history API and fragments).
    pub fn url(&self, realm: usize) -> Option<String> {
        self.realm(realm).map(|r| r.st.borrow().url.clone())
    }

    /// The parser added nodes, which no script did: a layout made before is not the current
    /// one, and custom elements that have a definition are constructed.
    pub fn parsed(&mut self, realm: usize) {
        let active = self.realms.get(realm).is_some_and(|r| {
            let mut st = r.1.st.borrow_mut();
            st.mutations += 1;
            st.custom.active()
        });
        if active {
            let _ = self.input(realm, "upgrade", |cx| {
                let root = cx.dom().root();
                crate::dom::custom_elements::candidates(cx, root);
                crate::dom::observers::settle(cx)
            });
        }
    }

    /// Starts an agent's action: timers pending now are the page's own; timers set from
    /// here on, and timers those set, are the action's.
    pub fn begin_action(&mut self) {
        {
            let mut sh = self.shared.borrow_mut();
            sh.uncaused = false;
            for t in sh.timers.values_mut() {
                t.caused = false;
            }
        }
        for (_, r) in &self.realms {
            r.st.borrow_mut().requests_made = 0;
        }
        self.watch();
    }

    /// Changes to this engine's documents so far: edits (`Dom::edits`), and restyles that a
    /// layout shows. Focus or the pointer elsewhere is a change only when a stylesheet makes
    /// one of it (a menu that opens while it is hovered).
    pub fn page_changes(&self) -> u64 {
        self.realms
            .iter()
            .map(|(_, r)| {
                let _ = r.layout();
                r.dom.try_borrow().map_or(0, |d| d.edits()) + r.st.borrow().reshaped
            })
            .sum()
    }

    /// Whether a realm's document has asked for a navigation not yet taken.
    pub fn navigation_pending(&self, realm: usize) -> bool {
        self.realm(realm)
            .is_some_and(|r| r.st.borrow().navigation.is_some())
    }

    /// What a realm's document asked for since the last call: a navigation, dialogs, popups.
    pub fn take_requests(
        &mut self,
        realm: usize,
    ) -> (
        Option<crate::realm::NavRequest>,
        Vec<crate::realm::Dialog>,
        Vec<String>,
    ) {
        self.realm(realm).map_or_else(Default::default, |r| {
            let mut st = r.st.borrow_mut();
            (
                st.navigation.take(),
                std::mem::take(&mut st.dialogs),
                std::mem::take(&mut st.popups),
            )
        })
    }

    /// The controls whose validation blocked a submission (or failed `reportValidity()`) in a
    /// realm since the last call.
    pub fn take_blocked(&mut self, realm: usize) -> Vec<crate::dom::validation::Blocked> {
        self.realm(realm)
            .map(|r| std::mem::take(&mut r.st.borrow_mut().blocked))
            .unwrap_or_default()
    }

    /// Dialogs and popups beyond the per-action cap in a realm since the last call.
    pub fn take_dropped(&mut self, realm: usize) -> (usize, usize) {
        self.realm(realm).map_or((0, 0), |r| {
            let mut st = r.st.borrow_mut();
            (
                std::mem::take(&mut st.dialogs_more),
                std::mem::take(&mut st.popups_more),
            )
        })
    }

    /// How many layouts a document's scripts made the engine compute (reads of geometry or
    /// style after the page changed).
    pub fn layouts(&self, realm: usize) -> u32 {
        self.realm(realm).map_or(0, |r| r.st.borrow().layouts)
    }

    /// What asked for styles and layouts in every document of the page, and what each ask
    /// cost: the most computing cause first.
    pub fn layout_causes(&self) -> Vec<(&'static str, crate::LayoutCause)> {
        let mut all: Vec<(&'static str, crate::LayoutCause)> = Vec::new();
        for (_, realm) in &self.realms {
            for (name, c) in realm.causes.borrow().iter() {
                match all.iter_mut().find(|(n, _)| n == name) {
                    Some((_, a)) => a.add(c),
                    None => all.push((name, *c)),
                }
            }
        }
        all.sort_by_key(|(n, c)| (std::cmp::Reverse((c.computed(), c.asks)), *n));
        all
    }

    /// Whether the page has something to do before this engine's clock moves on: a frame to
    /// load, or messages or answers for documents of another engine.
    pub fn held(&self) -> bool {
        self.frame_tree().is_some_and(|f| {
            let f = f.borrow();
            f.pauses && (f.wants || f.mail_from(self.id()) || self.landed(&f.others))
        })
    }

    /// Whether one of these answers is here.
    fn landed(&self, tickets: &[u64]) -> bool {
        !tickets.is_empty()
            && self
                .net()
                .is_some_and(|n| !n.borrow().landed(tickets.iter().copied()).is_empty())
    }

    /// The tickets of the answers this engine waits for.
    pub fn tickets(&self) -> Vec<u64> {
        self.shared.borrow().waiting.keys().copied().collect()
    }

    /// Whether an answer this engine waits for is here.
    pub fn has_answers(&self) -> bool {
        !self.exhausted() && self.landed(&self.tickets())
    }

    /// Where a document asked to go since the last call.
    pub fn take_navigation(&mut self, realm: usize) -> Option<crate::realm::NavRequest> {
        self.realm(realm)?.st.borrow_mut().navigation.take()
    }

    /// Tells a document that the tab or its frame is about to go elsewhere (`beforeunload`).
    /// Whether it asks to stay, of those the agent has acted on.
    pub fn asks_to_stay(&mut self, realm: usize, env: &dyn pageon_env::Env) -> bool {
        let asks = self.leaving(realm, env, "beforeunload", |cx| {
            let asks = crate::dom::before_unload_event::asks(cx).unwrap_or(false);
            asks && cx.st().history.activated_at.is_some()
        });
        self.stays(realm);
        asks.unwrap_or(false)
    }

    /// Tells a document that it is left (`pagehide`, then `visibilitychange`), and finishes
    /// what it does with its databases then.
    pub fn is_left(&mut self, realm: usize, env: &dyn pageon_env::Env) {
        self.leaving(realm, env, "pagehide", |cx| {
            let _ = crate::dom::page_transition_event::hidden(cx);
        });
    }

    /// A document that was told it is left stays after all: nothing took its place.
    pub fn stays(&mut self, realm: usize) {
        if let Some(r) = self.realm(realm) {
            let mut st = r.st.borrow_mut();
            (st.leaving, st.hidden) = (false, false);
        }
    }

    /// Runs `f` in a document that is being left, and what its databases do then, with little
    /// time. What it sends is labelled for the policy; nobody takes the answers.
    fn leaving<T>(
        &mut self,
        realm: usize,
        env: &dyn pageon_env::Env,
        what: &str,
        f: impl FnOnce(&mut Cx<'_, '_, '_>) -> T,
    ) -> Option<T> {
        if self.exhausted() {
            return None;
        }
        let net = {
            let mut st = self.realm(realm)?.st.borrow_mut();
            st.leaving = true;
            st.net.clone()
        };
        net.borrow_mut().labels.push(pageon_net::LEAVING.into());
        if let Some(w) = &self.watchdog {
            w.brief(true);
        }
        let (out, fired) = self.guarded(|e| e.with_cx(realm, f));
        self.terminated(fired, what);
        for _ in 0..MAX_LAST_TASKS {
            let next = self.shared.borrow().mail.iter().find_map(|(due, m)| {
                matches!(m, crate::realm::Mail::Idb { realm: r, .. } if *r == realm).then_some(*due)
            });
            let Some(due) = next else { break };
            self.mail(due);
        }
        let sent: std::collections::VecDeque<_> = {
            let requests = &mut self.shared.borrow_mut().requests;
            let (sent, others) = std::mem::take(requests)
                .into_iter()
                .partition(|p: &crate::realm::Pending| p.realm == realm);
            *requests = others;
            sent
        };
        for p in sent {
            self.send(p, env);
        }
        if let Some(w) = &self.watchdog {
            w.brief(false);
        }
        net.borrow_mut().labels.retain(|l| l != pageon_net::LEAVING);
        out
    }

    /// Ends a document a frame left: its timers, requests, messages, connections and workers.
    pub fn end_document(&mut self, realm: usize, env: &dyn pageon_env::Env) {
        let mut gone = vec![realm];
        let mut i = 0;
        while let Some(&r) = gone.get(i) {
            let workers = self.realms.iter().map(|(_, x)| x);
            let workers = workers.filter(|x| x.worker.is_some_and(|l| l.owner == r));
            gone.extend(workers.map(|x| x.id).collect::<Vec<_>>());
            i += 1;
        }
        for r in gone {
            crate::dom::workers::end(&self.shared, r);
            self.close_streams_of(r, env);
        }
    }

    /// Goes to another place of the document a realm shows, if `url` is one: only the fragment
    /// differs.
    pub fn go_within(&mut self, realm: usize, url: &str) -> bool {
        let Some(own) = self.url(realm) else {
            return false;
        };
        let (Ok(a), Ok(b)) = (url::Url::parse(&own), url::Url::parse(url)) else {
            return false;
        };
        if b.fragment().is_none()
            || a[..url::Position::AfterQuery] != b[..url::Position::AfterQuery]
        {
            return false;
        }
        let (_, fired) = self.guarded(|e| {
            e.with_cx(realm, |cx| {
                crate::dom::input::navigate(cx, url, true, Default::default())
            });
        });
        self.terminated(fired, "navigation");
        true
    }

    /// The elements that listen for a press and for `drop` (script listeners and handlers),
    /// without the roots of frameworks, which listen for all that is in them.
    pub fn listening(&self, realm: usize) -> Listening {
        let Some(r) = self.realm(realm) else {
            return Listening::default();
        };
        let st = r.st.borrow();
        let listeners = st
            .listeners
            .iter()
            .filter(|(_, l)| !hears_everything(l.iter().map(|l| l.ty.as_str())))
            .flat_map(|(t, l)| l.iter().map(move |l| (t, l.ty.as_str())));
        let handlers = st.handlers.iter();
        let handlers = handlers
            .filter(|(_, h)| h.callback.is_some())
            .map(|((_, t, ty), _)| (t, ty.as_str()));
        let mut out = Listening::default();
        for (target, ty) in listeners.chain(handlers) {
            let Target::Node(n) = target else { continue };
            match ty {
                "click" | "mousedown" | "mouseup" | "pointerdown" | "pointerup" => {
                    out.presses.push(*n);
                }
                "drop" => out.drops.push(*n),
                "contextmenu" => out.rights.push(*n),
                "dblclick" => out.doubles.push(*n),
                _ => {}
            }
        }
        let all = [
            &mut out.presses,
            &mut out.drops,
            &mut out.rights,
            &mut out.doubles,
        ];
        for nodes in all {
            nodes.sort_unstable_by_key(|n| (n.index(), n.generation()));
            nodes.dedup();
        }
        out
    }

    /// The elements with an open modal dialog, innermost last.
    pub fn modals(&self, realm: usize) -> Vec<NodeId> {
        self.realm(realm)
            .map(|r| r.st.borrow().modals.clone())
            .unwrap_or_default()
    }
}

/// Whether an element listens for so many kinds of events that it takes them for what is in it:
/// React hears about 80 at its root and in each portal, a widget a dozen.
fn hears_everything<'a>(types: impl ExactSizeIterator<Item = &'a str>) -> bool {
    const KINDS: usize = 24;
    types.len() > KINDS && types.collect::<std::collections::HashSet<_>>().len() > KINDS
}

/// Runs an inline classic script that script just inserted, inside the call that inserted it.
pub(crate) fn run_inline(cx: &mut Cx<'_, '_, '_>, node: NodeId) -> crate::cv::R<()> {
    let text = {
        let dom = cx.dom();
        if !dom.is_connected(node) {
            return Ok(());
        }
        crate::dom::text_content(&dom, node)
    };
    let parsed = cx.st().by_parser.contains(&node);
    let pass = crate::policy::pass_of(&cx.dom(), node, parsed);
    if !(cx.realm).may_run(pageon_net::csp::Code::Script, &text, &pass) {
        return Ok(());
    }
    let name = cx.st().url.clone();
    let before = cx.st().current_script.replace(node);
    let ended = cx.in_world(0, |cx| {
        {
            let scope = &mut *cx.scope;
            v8::tc_scope!(let tc, scope);
            if let (Some(code), Some(name)) =
                (v8::String::new(tc, &text), v8::String::new(tc, &name))
            {
                let origin = v8::ScriptOrigin::new(
                    tc,
                    name.into(),
                    0,
                    0,
                    false,
                    0,
                    None,
                    false,
                    false,
                    false,
                    None,
                );
                let ran = v8::Script::compile(tc, code, Some(&origin)).and_then(|s| s.run(tc));
                if ran.is_none()
                    && !tc.is_execution_terminating()
                    && let Some(ex) = tc.exception()
                {
                    let msg = tc.message();
                    let err = page_error(tc, ex, msg);
                    cx.realm.shared.borrow_mut().push_error(err);
                }
            }
            if tc.is_execution_terminating() {
                return Err(crate::cv::Error::Terminated);
            }
        }
        crate::dom::deliver_page_errors(cx).map(|_| ())
    });
    cx.st().current_script = before;
    ended
}

/// Whitespace-collapsed text cut at `max` characters (`…` when cut).
fn pageon_agent_text(t: &str, max: usize) -> String {
    let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.chars().count() <= max {
        return t;
    }
    let mut s: String = t.chars().take(max.saturating_sub(1)).collect();
    s.push('…');
    s
}
