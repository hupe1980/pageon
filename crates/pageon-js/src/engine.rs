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
            heap: 256 << 20,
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

/// Tasks between checks for answers on their way.
const POLL_EVERY: usize = 16;
/// How long the page waits for a request still on its way before it is ready without it, in
/// ms. The settle window bounds the page's timers, not its network: content a script or a
/// `fetch()` loads in that time still arrives (a straggler is listed, not waited for).
const STRAGGLER_MS: f64 = 5000.0;

/// A rejected promise, its reason and the error it is reported as.
type Rejected = (v8::Global<v8::Promise>, v8::Global<v8::Value>, PageError);
/// An uncaught exception: its realm, its value and the error it is reported as.
type Uncaught = (v8::Global<v8::Context>, v8::Global<v8::Value>, PageError);

thread_local! {
    static CURRENT: RefCell<Option<(v8::IsolateHandle, std::rc::Rc<std::cell::Cell<bool>>)>> = const { RefCell::new(None) };
    /// Rejected promises without a handler, reported after the task's microtask checkpoint
    /// unless a handler is added by then.
    static REJECTED: RefCell<Vec<Rejected>> = const { RefCell::new(Vec::new()) };
    /// Uncaught exceptions not yet announced to their window (`error` events), with the
    /// realm they were thrown in.
    static THROWN: RefCell<Vec<Uncaught>> = const { RefCell::new(Vec::new()) };
}

/// A promise rejected without a handler, still unhandled after a microtask checkpoint.
#[derive(Debug)]
pub(crate) struct Unhandled {
    pub promise: v8::Global<v8::Promise>,
    pub reason: v8::Global<v8::Value>,
    pub error: PageError,
}

/// An uncaught exception of the current realm, to announce with an `error` event.
pub(crate) struct Thrown {
    pub value: v8::Global<v8::Value>,
    pub error: PageError,
}

/// Takes the unhandled rejections and uncaught exceptions of `context` (the others stay).
pub(crate) fn take_page_errors(
    scope: &mut v8::PinScope<'_, '_>,
    context: v8::Local<'_, v8::Context>,
) -> (Vec<Unhandled>, Vec<Thrown>) {
    let rejected = REJECTED.with(|r| {
        let all = std::mem::take(&mut *r.borrow_mut());
        let (mine, rest): (Vec<_>, Vec<_>) = all.into_iter().partition(|(p, _, _)| {
            v8::Local::new(&*scope, p).get_creation_context(scope) == Some(context)
        });
        *r.borrow_mut() = rest;
        mine.into_iter()
            .map(|(promise, reason, error)| Unhandled {
                promise,
                reason,
                error,
            })
            .collect()
    });
    let thrown = THROWN.with(|t| {
        let all = std::mem::take(&mut *t.borrow_mut());
        let (mine, rest): (Vec<_>, Vec<_>) = all
            .into_iter()
            .partition(|(c, _, _)| v8::Local::new(&*scope, c) == context);
        *t.borrow_mut() = rest;
        mine.into_iter()
            .map(|(_, value, error)| Thrown { value, error })
            .collect()
    });
    (rejected, thrown)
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

/// Reports the rejections still unhandled after a microtask checkpoint.
pub(crate) fn report_rejections(shared: &RefCell<Shared>) {
    let list = REJECTED.with(|r| std::mem::take(&mut *r.borrow_mut()));
    // Exceptions of realms without a window to tell (workers) were recorded already.
    THROWN.with(|t| t.borrow_mut().clear());
    let mut sh = shared.borrow_mut();
    for (_, _, e) in list {
        if sh.errors.len() < 1000 {
            sh.errors.push(e);
        }
    }
}

/// Called by V8 near the heap limit: ends the running script and grants headroom so it can
/// unwind (a safe `extern "C" fn` coerces to V8's callback type).
extern "C" fn near_heap_limit(
    _data: *mut std::ffi::c_void,
    current: usize,
    _initial: usize,
) -> usize {
    CURRENT.with(|c| {
        if let Some((h, hit)) = c.borrow().as_ref() {
            hit.set(true);
            h.terminate_execution();
        }
    });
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
        // without Maglev.
        v8::V8::set_flags_from_string("--single-threaded --no-turbofan --stack-size=900");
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
    memory_hit: Rc<std::cell::Cell<bool>>,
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

/// Platform APIs written as script on the virtual clock (Web Animations, the scheduler,
/// `sendBeacon`): a function of the page's original `fetch`, evaluated on first use.
const PLATFORM: &str = include_str!("platform.js");

/// `host.platform()`: evaluates [`PLATFORM`] in the current context and returns the function.
fn platform_load(
    scope: &mut v8::PinScope,
    _args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let Some(src) = v8::String::new(scope, PLATFORM) else {
        return;
    };
    v8::tc_scope!(let tc, scope);
    if let Some(f) = v8::Script::compile(tc, src, None).and_then(|s| s.run(tc)) {
        rv.set(f);
    }
}

/// Geometry Interfaces (`DOMMatrix`, `DOMPoint`, `DOMQuad`), evaluated on first use.
const GEOMETRY: &str = include_str!("geometry.js");

/// `host.geometry()`: evaluates [`GEOMETRY`] in the current context and returns its classes.
fn geometry_load(
    scope: &mut v8::PinScope,
    _args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let Some(src) = v8::String::new(scope, GEOMETRY) else {
        return;
    };
    v8::tc_scope!(let tc, scope);
    if let Some(o) = v8::Script::compile(tc, src, None).and_then(|s| s.run(tc)) {
        rv.set(o);
    }
}

/// `WebAssembly.compileStreaming` and `instantiateStreaming`: from a response, compiled once it
/// is whole.
const STREAMING: &str = r#"(async (instantiate, source, imports) => {
  const name = instantiate ? 'instantiateStreaming' : 'compileStreaming';
  const fail = (why) => new TypeError(`Failed to execute '${name}' on 'WebAssembly': ${why}`);
  const r = await source;
  if (!(r instanceof Response)) throw fail('An argument must be provided, which must be a Response or Promise<Response> object');
  if (!r.ok) throw fail('HTTP status code is not ok');
  const type = (r.headers.get('content-type') || '').trim().toLowerCase();
  if (type !== 'application/wasm') throw fail("Incorrect response MIME type. Expected 'application/wasm'.");
  const bytes = await r.arrayBuffer();
  return instantiate ? WebAssembly.instantiate(bytes, imports) : WebAssembly.compile(bytes);
})"#;

/// Calls [`STREAMING`].
fn wasm_streaming(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let Some(src) = v8::String::new(scope, STREAMING) else {
        return;
    };
    let run = v8::Script::compile(scope, src, None).and_then(|s| s.run(scope));
    if let Some(f) = run.and_then(|f| f.try_cast::<v8::Function>().ok()) {
        let this = v8::undefined(scope).into();
        let args = [args.data(), args.get(0), args.get(1)];
        if let Some(v) = f.call(scope, this, &args) {
            rv.set(v);
        }
    }
}

/// `Temporal.Now`'s functions (the first argument names one) at a time in milliseconds.
const TEMPORAL_NOW: &str = r"(name, ms, zone = Temporal.Now.timeZoneId()) => {
  const now = Temporal.Instant.fromEpochMilliseconds(ms);
  if (name === 'instant') return now;
  const at = now.toZonedDateTimeISO(zone);
  switch (name) {
    case 'plainDateTimeISO': return at.toPlainDateTime();
    case 'plainDateISO': return at.toPlainDate();
    case 'plainTimeISO': return at.toPlainTime();
    default: return at;
  }
}";

/// A function of `Temporal.Now` on the page's clock (`data`: its name).
fn temporal_now(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let Some((realm, _)) = crate::realm::current(scope) else {
        return;
    };
    let ms = realm.shared.borrow_mut().read_clock().floor();
    let Some(src) = v8::String::new(scope, TEMPORAL_NOW) else {
        return;
    };
    let run = v8::Script::compile(scope, src, None).and_then(|s| s.run(scope));
    if let Some(f) = run.and_then(|f| f.try_cast::<v8::Function>().ok()) {
        let this = v8::undefined(scope).into();
        let args = [args.data(), v8::Number::new(scope, ms).into(), args.get(0)];
        if let Some(v) = f.call(scope, this, &args) {
            rv.set(v);
        }
    }
}

/// Puts a context's `Temporal.Now` on the page's clock. V8 adds `Temporal`, as `WebAssembly`,
/// to a context made from the startup snapshot, so this cannot be in the snapshot.
fn add_temporal_now(scope: &mut v8::PinScope, global: v8::Local<v8::Object>) {
    let mut now = Some(global);
    for k in ["Temporal", "Now"] {
        now = now.and_then(|o| {
            let k = v8::String::new(scope, k)?;
            o.get(scope, k.into())?.try_cast::<v8::Object>().ok()
        });
    }
    let Some(now) = now else { return };
    for name in [
        "instant",
        "plainDateTimeISO",
        "zonedDateTimeISO",
        "plainDateISO",
        "plainTimeISO",
    ] {
        let Some(k) = v8::String::new(scope, name) else {
            continue;
        };
        let f = v8::Function::builder(temporal_now)
            .data(k.into())
            .build(scope);
        if let Some(f) = f {
            f.set_name(k);
            now.set(scope, k.into(), f.into());
        }
    }
}

/// Gives a context's `WebAssembly` its streaming functions. V8 adds the object to a context
/// made from the startup snapshot, so they cannot be in the snapshot.
fn add_wasm_streaming(scope: &mut v8::PinScope, global: v8::Local<v8::Object>) {
    let wasm = v8::String::new(scope, "WebAssembly")
        .and_then(|k| global.get(scope, k.into()))
        .and_then(|v| v.try_cast::<v8::Object>().ok());
    let Some(wasm) = wasm else { return };
    for (name, instantiate) in [("compileStreaming", false), ("instantiateStreaming", true)] {
        let data = v8::Boolean::new(scope, instantiate).into();
        let f = v8::Function::builder(wasm_streaming)
            .data(data)
            .length(1)
            .build(scope);
        if let (Some(f), Some(k)) = (f, v8::String::new(scope, name)) {
            f.set_name(k);
            wasm.set(scope, k.into(), f.into());
        }
    }
}

const PRELUDE: &str = r#"(() => {
  const host = globalThis.__pageon;
  delete globalThis.__pageon;
  const NativeDate = globalThis.Date;
  const Date = function Date(...a) {
    if (!new.target) return new NativeDate(host.now()).toString();
    return Reflect.construct(NativeDate, a.length ? a : [host.now()], new.target === Date ? NativeDate : new.target);
  };
  Object.setPrototypeOf(Date, NativeDate);
  Date.prototype = NativeDate.prototype;
  Object.defineProperty(NativeDate.prototype, 'constructor', { value: Date, writable: true, configurable: true });
  Date.now = () => Math.floor(host.now());
  Date.parse = NativeDate.parse;
  Date.UTC = NativeDate.UTC;
  Object.defineProperty(globalThis, 'Date', { value: Date, writable: true, configurable: true });
  // Every clock of the page tells its time, also after it moved on without the machine's.
  const redefine = (o, k, f) => {
    const d = Object.getOwnPropertyDescriptor(o, k);
    if (d) Object.defineProperty(o, k, { ...d, [d.get ? 'get' : 'value']: f });
  };
  {
    const P = Intl.DateTimeFormat.prototype;
    const get = Object.getOwnPropertyDescriptor(P, 'format').get;
    const parts = P.formatToParts;
    const bound = new WeakMap();
    redefine(P, 'format', Object.getOwnPropertyDescriptor({
      get format() {
        const native = Reflect.apply(get, this, []);
        let f = bound.get(native);
        if (!f) bound.set(native, f = Object.defineProperty((date) => native(date === undefined ? host.now() : date), 'name', { value: '' }));
        return f;
      },
    }, 'format').get);
    redefine(P, 'formatToParts', ({
      formatToParts(date) { return Reflect.apply(parts, this, [date === undefined ? host.now() : date]); },
    }).formatToParts);
  }
  Object.defineProperty(Math, 'random', { value: host.random, writable: true, configurable: true });
  // WebIDL: DOMException's prototype inherits Error.prototype (`instanceof Error`, `toString`).
  if (globalThis.DOMException) Object.setPrototypeOf(DOMException.prototype, Error.prototype);
  // WebAuthn: options become JSON for the host (buffers as base64url); the answers are the
  // engine's own objects. Secure pages only (the classes are gone elsewhere).
  if (globalThis.CredentialsContainer) {
    const b64u = (v, what) => {
      if (!(v instanceof ArrayBuffer || ArrayBuffer.isView(v))) {
        throw new TypeError(`${what} must be a BufferSource`);
      }
      const u = v instanceof ArrayBuffer ? new Uint8Array(v) : new Uint8Array(v.buffer, v.byteOffset, v.byteLength);
      let s = '';
      for (const x of u) s += String.fromCharCode(x);
      return btoa(s).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
    };
    const unb64u = (s) => {
      const t = String(s).replace(/-/g, '+').replace(/_/g, '/');
      const bin = atob(t + '==='.slice((t.length + 3) % 4));
      const u = new Uint8Array(bin.length);
      for (let i = 0; i < bin.length; i++) u[i] = bin.charCodeAt(i);
      return u.buffer;
    };
    const descriptors = (list, what) => Array.from(list || [], (d) => ({ type: d.type, id: b64u(d.id, what) }));
    const passkey = host.passkey;
    const containerMethods = {
      create(options = {}) {
        if (!(this instanceof CredentialsContainer)) throw new TypeError('Illegal invocation');
        const pk = options && options.publicKey;
        if (!pk) return Promise.reject(new DOMException('Only public key credentials are supported.', 'NotSupportedError'));
        let json;
        try {
          json = JSON.stringify({
            rp: { id: pk.rp && pk.rp.id, name: pk.rp && pk.rp.name },
            user: { id: b64u(pk.user.id, 'user.id'), name: pk.user.name, displayName: pk.user.displayName },
            challenge: b64u(pk.challenge, 'challenge'),
            pubKeyCredParams: Array.from(pk.pubKeyCredParams || [], (p) => ({ type: p.type, alg: p.alg })),
            excludeCredentials: descriptors(pk.excludeCredentials, 'excludeCredentials id'),
          });
        } catch (e) {
          return Promise.reject(e);
        }
        return passkey('create', json);
      },
      get(options = {}) {
        if (!(this instanceof CredentialsContainer)) throw new TypeError('Illegal invocation');
        const pk = options && options.publicKey;
        if (!pk) return Promise.reject(new DOMException('Only public key credentials are supported.', 'NotSupportedError'));
        let json;
        try {
          json = JSON.stringify({
            challenge: b64u(pk.challenge, 'challenge'),
            rpId: pk.rpId,
            allowCredentials: descriptors(pk.allowCredentials, 'allowCredentials id'),
            mediation: options.mediation,
          });
        } catch (e) {
          return Promise.reject(e);
        }
        return passkey('get', json);
      },
    };
    for (const name of ['create', 'get']) {
      Object.defineProperty(CredentialsContainer.prototype, name, { value: containerMethods[name], writable: true, configurable: true });
    }
    const enc = (b) => b64u(b, 'buffer');
    const credentialMethods = {
      getClientExtensionResults() { return {}; },
      toJSON() {
        const r = this.response;
        const response = { clientDataJSON: enc(r.clientDataJSON) };
        if (r instanceof AuthenticatorAttestationResponse) {
          Object.assign(response, {
            attestationObject: enc(r.attestationObject),
            authenticatorData: enc(r.getAuthenticatorData()),
            transports: r.getTransports(),
            publicKeyAlgorithm: r.getPublicKeyAlgorithm(),
            publicKey: enc(r.getPublicKey()),
          });
        } else {
          Object.assign(response, {
            authenticatorData: enc(r.authenticatorData),
            signature: enc(r.signature),
            userHandle: r.userHandle ? enc(r.userHandle) : undefined,
          });
        }
        return { id: this.id, rawId: enc(this.rawId), response, authenticatorAttachment: this.authenticatorAttachment, clientExtensionResults: {}, type: this.type };
      },
    };
    for (const name of ['getClientExtensionResults', 'toJSON']) {
      Object.defineProperty(PublicKeyCredential.prototype, name, { value: credentialMethods[name], writable: true, configurable: true });
    }
    const statics = {
      parseCreationOptionsFromJSON(o) {
        return { ...o, challenge: unb64u(o.challenge), user: { ...o.user, id: unb64u(o.user.id) },
          excludeCredentials: Array.from(o.excludeCredentials || [], (d) => ({ ...d, id: unb64u(d.id) })) };
      },
      parseRequestOptionsFromJSON(o) {
        return { ...o, challenge: unb64u(o.challenge),
          allowCredentials: Array.from(o.allowCredentials || [], (d) => ({ ...d, id: unb64u(d.id) })) };
      },
    };
    for (const name of Object.keys(statics)) {
      Object.defineProperty(PublicKeyCredential, name, { value: statics[name], writable: true, configurable: true });
    }
  }
  // Web Animations, text tracks, the scheduler and sendBeacon: loaded on first use (see platform.js).
  {
    const fetch0 = globalThis.fetch;
    let loaded = false;
    const load = () => { if (!loaded) { loaded = true; host.platform()(fetch0, svg); } };
    const box = ['x', 'y', 'width', 'height'];
    // The animated attributes of SVG elements.
    const svg = {
      SVGElement: ['className'],
      SVGGraphicsElement: ['transform'],
      SVGSVGElement: [...box, 'viewBox'],
      SVGRectElement: [...box, 'rx', 'ry'],
      SVGCircleElement: ['cx', 'cy', 'r'],
      SVGEllipseElement: ['cx', 'cy', 'rx', 'ry'],
      SVGLineElement: ['x1', 'y1', 'x2', 'y2'],
      SVGUseElement: [...box, 'href'],
      SVGImageElement: [...box, 'href'],
      SVGForeignObjectElement: box,
      SVGSymbolElement: ['viewBox'],
      SVGAElement: ['href'],
      SVGPolylineElement: ['points'],
      SVGPolygonElement: ['points'],
      SVGTextContentElement: ['getComputedTextLength'],
    };
    const lazy = (o, names, fixed) => {
      for (const n of names) {
        Object.defineProperty(o, n, {
          configurable: true,
          enumerable: o !== globalThis,
          get() { load(); return Reflect.get(o, n, this); },
          // A read-only attribute has no setter: frameworks ask before they assign.
          set: fixed ? undefined : function (v) { load(); Reflect.set(o, n, v, this); },
        });
      }
    };
    if (globalThis.Element && globalThis.Document && 'performance' in globalThis) {
      lazy(globalThis, ['Animation', 'AnimationEffect', 'KeyframeEffect', 'AnimationTimeline',
        'DocumentTimeline', 'AnimationPlaybackEvent']);
      lazy(Element.prototype, ['animate', 'getAnimations']);
      lazy(Document.prototype, ['getAnimations', 'timeline']);
    }
    if (globalThis.SVGSVGElement) {
      for (const [name, attrs] of Object.entries(svg)) lazy(globalThis[name].prototype, attrs, true);
      Object.defineProperty(globalThis, 'SVGRect', { value: DOMRect, writable: true, configurable: true });
    }
    if (globalThis.HTMLMediaElement) {
      lazy(globalThis, ['TextTrack', 'TextTrackList', 'TextTrackCue', 'TextTrackCueList', 'VTTCue']);
      lazy(HTMLMediaElement.prototype, ['textTracks', 'addTextTrack']);
      if (globalThis.HTMLTrackElement) lazy(HTMLTrackElement.prototype, ['track', 'kind', 'readyState']);
    }
    if (globalThis.setTimeout && globalThis.AbortController) {
      lazy(globalThis, ['scheduler', 'Scheduler', 'TaskController', 'TaskSignal', 'TaskPriorityChangeEvent']);
    }
    if (globalThis.Navigator && fetch0) lazy(Navigator.prototype, ['sendBeacon']);
  }
  // IndexedDB: loaded on first use (see indexeddb.rs).
  {
    let idb = null;
    const idbNames = ['indexedDB', 'IDBCursor', 'IDBCursorWithValue', 'IDBDatabase', 'IDBFactory',
      'IDBIndex', 'IDBKeyRange', 'IDBObjectStore', 'IDBOpenDBRequest', 'IDBRecord', 'IDBRequest',
      'IDBTransaction', 'IDBVersionChangeEvent'];
    const keep = (n, v) => Object.defineProperty(globalThis, n, { value: v, writable: true, configurable: true });
    for (const n of idbNames) {
      Object.defineProperty(globalThis, n, {
        configurable: true,
        get() {
          if (!idb) { idb = host.idb(); for (const k of idbNames) keep(k, idb[k]); }
          return idb[n];
        },
        set(v) { keep(n, v); },
      });
    }
  }
  // Geometry interfaces: loaded on first use (see geometry.js).
  {
    const names = ['DOMPointReadOnly', 'DOMPoint', 'DOMQuad', 'DOMMatrixReadOnly', 'DOMMatrix',
      ...(globalThis.Element ? ['WebKitCSSMatrix', 'SVGMatrix', 'SVGPoint'] : [])];
    const settle = (n, v) => Object.defineProperty(globalThis, n, { value: v, writable: true, configurable: true });
    let all = null;
    for (const n of names) {
      Object.defineProperty(globalThis, n, {
        configurable: true,
        get() { if (!all) { all = host.geometry(); for (const k of names) settle(k, all[k]); } return all[n]; },
        set(v) { settle(n, v); },
      });
    }
  }
  // Streams: loaded on first use (see streams.rs).
  let streams = null;
  const loadStreams = () => {
    if (streams) return streams;
    const m = host.streams();
    const decode = Symbol(), encode = Symbol();
    class TextDecoderStream extends m.TransformStream {
      constructor(label = 'utf-8', options = {}) {
        const decoder = new TextDecoder(label, options);
        super({
          transform(chunk, c) { const s = decoder.decode(chunk, { stream: true }); if (s) c.enqueue(s); },
          flush(c) { const s = decoder.decode(); if (s) c.enqueue(s); },
        });
        this[decode] = decoder;
      }
      get encoding() { return this[decode].encoding; }
      get fatal() { return this[decode].fatal; }
      get ignoreBOM() { return this[decode].ignoreBOM; }
    }
    class TextEncoderStream extends m.TransformStream {
      constructor() {
        const encoder = new TextEncoder();
        super({ transform(chunk, c) { const b = encoder.encode(String(chunk)); if (b.length) c.enqueue(b); } });
        this[encode] = encoder;
      }
      get encoding() { return 'utf-8'; }
    }
    streams = { ...m, TextDecoderStream, TextEncoderStream };
    return streams;
  };
  const names = ['ReadableStream', 'ReadableStreamDefaultReader', 'ReadableStreamBYOBReader',
    'ReadableStreamDefaultController', 'ReadableByteStreamController', 'ReadableStreamBYOBRequest',
    'WritableStream', 'WritableStreamDefaultWriter', 'WritableStreamDefaultController',
    'TransformStream', 'TransformStreamDefaultController', 'ByteLengthQueuingStrategy',
    'CountQueuingStrategy', 'TextDecoderStream', 'TextEncoderStream'];
  const settle = (n, v) => Object.defineProperty(globalThis, n, { value: v, writable: true, configurable: true });
  for (const n of names) {
    Object.defineProperty(globalThis, n, {
      configurable: true,
      get() { const m = loadStreams(); for (const k of names) settle(k, m[k]); return m[n]; },
      set(v) { settle(n, v); },
    });
  }
  // Bodies as streams, for the bindings (see dom/bodies.rs). A body is one chunk: responses
  // arrive whole.
  host.bodies({
    is: (v) => streams !== null && v instanceof streams.ReadableStream,
    make: (bytes, spent) => {
      const s = new (loadStreams().ReadableStream)({
        type: 'bytes',
        start(c) { if (bytes.byteLength) c.enqueue(bytes); c.close(); },
      });
      if (spent) s.getReader().read();
      return s;
    },
    usable: (s) => !s.locked && !s._disturbed,
    disturbed: (s) => s._disturbed,
    tee: (s) => s.tee(),
    drain: async (s) => {
      const reader = s.getReader();
      const parts = [];
      let n = 0;
      for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        if (!(value instanceof Uint8Array)) throw new TypeError('Received non-Uint8Array chunk');
        parts.push(value);
        n += value.byteLength;
      }
      if (parts.length === 1) return parts[0];
      const all = new Uint8Array(n);
      n = 0;
      for (const p of parts) { all.set(p, n); n += p.byteLength; }
      return all;
    },
  });
  if (globalThis.PerformanceObserver) {
    const types = Object.freeze(['mark', 'measure', 'navigation']);
    Object.defineProperty(PerformanceObserver, 'supportedEntryTypes', { get() { return types; }, configurable: true, enumerable: true });
  }
})();"#;

/// Elements that scripts listen on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Listening {
    /// For a click or a press of the pointer.
    pub presses: Vec<NodeId>,
    /// For `drop`.
    pub drops: Vec<NodeId>,
}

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
        REJECTED.with(|r| r.borrow_mut().clear());
        isolate.add_near_heap_limit_callback(near_heap_limit, std::ptr::null_mut());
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
        static NEXT_ENGINE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let shared = Shared {
            now: now_ms as f64,
            origin: now_ms as f64,
            rng: seed | 1,
            engine: NEXT_ENGINE.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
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
            memory_hit: Rc::new(std::cell::Cell::new(false)),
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
        self.add_realm_with(Rc::new(RefCell::new(Dom::new())), cfg, Some(link), None)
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

    /// The page errors of one realm (documents sharing an engine have their own) and of the
    /// workers it started.
    pub fn errors_of(&self, realm: usize) -> Vec<PageError> {
        let owner = |r: usize| {
            std::iter::successors(Some(r), |&r| Some(self.realm(r)?.worker?.owner))
                .last()
                .unwrap_or(r)
        };
        let mut sh = self.shared.borrow_mut();
        sh.tag_errors(usize::MAX);
        sh.errors
            .iter()
            .zip(&sh.error_realms)
            .filter(|(_, r)| **r == usize::MAX || owner(**r) == realm)
            .map(|(e, _)| e.clone())
            .collect()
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

    /// Page errors so far.
    pub fn errors(&self) -> Vec<PageError> {
        self.shared.borrow().errors.clone()
    }

    /// Records a page error (e.g. a script that failed to load).
    pub fn report(
        &mut self,
        kind: PageErrorKind,
        message: impl Into<String>,
        source: impl Into<String>,
    ) {
        self.shared.borrow_mut().error(kind, message, source);
    }

    /// Whether the memory limit was hit (no more scripts run on this page).
    pub fn exhausted(&self) -> bool {
        self.memory_hit.get()
    }

    /// Runs `f` with the time-limit watchdog armed; returns whether it terminated the task.
    pub(crate) fn guarded<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> (T, bool) {
        CURRENT.with(|c| *c.borrow_mut() = Some((self.handle.clone(), self.memory_hit.clone())));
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
        self.shared.borrow_mut().clock_reads = 0;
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
        if self.memory_hit.get() {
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
                    r.shared.borrow_mut().errors.push(err);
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

    /// Records a page error of one document (e.g. its script failed to load).
    pub fn report_in(
        &mut self,
        realm: usize,
        kind: PageErrorKind,
        message: impl Into<String>,
        source: impl Into<String>,
    ) {
        let mut sh = self.shared.borrow_mut();
        sh.tag_errors(usize::MAX);
        sh.error(kind, message, source);
        sh.tag_errors(realm);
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
            sh.now - sh.origin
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
                    if ty == "load" {
                        timing::loaded(cx);
                    }
                }
            });
        });
        self.terminated(fired, ty);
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
            notify_observers(&mut cx);
        }
        report_rejections(&self.shared);
        self.shared.borrow_mut().tag_errors(r_id);
        if let Some(before) = errors_before {
            self.forward_errors(r_id, before);
        }
        Some(out)
    }

    /// Runs the event loop on the virtual clock until nothing is due within `window_ms`, or the
    /// task limit is reached: timers due now, then script requests in issue order (sent
    /// through the session's network state and `env`, outside any task, so network time never
    /// counts against a task's time limit), then the next timer.
    ///
    /// Realtime opens, frames and closes run in request order. Each incoming
    /// message becomes a task when no other work is due. After a send, the
    /// engine waits up to one second for a first reply. Replay skips the wait.
    pub fn settle(&mut self, window_ms: f64, env: &dyn pageon_env::Env) -> Settled {
        let start = self.shared.borrow().now;
        if let Some(frames) = self.frame_tree() {
            let resized: Vec<_> = self
                .resized_from_outside(&frames.borrow())
                .cloned()
                .collect();
            for r in resized {
                r.fit_window();
                self.shared.borrow_mut().render_due.insert(r.id);
            }
        }
        let mut s = self.run_loop(window_ms, env);
        // The frames' last sizes, and what their documents do about them.
        if self.measure_frames() && !self.exhausted() {
            let left = (start + window_ms - self.shared.borrow().now).max(0.0);
            let more = self.run_loop(left, env);
            s.tasks += more.tasks;
            s.pending = more.pending;
            s.pending_requests = more.pending_requests;
        }
        if self.imports_wanted() && !self.exhausted() {
            let left = (start + window_ms - self.shared.borrow().now).max(0.0);
            let more = self.run_loop(left, env);
            s.tasks += more.tasks;
            s.pending = more.pending;
            s.pending_requests = more.pending_requests;
        }
        let reply = {
            let mut sh = self.shared.borrow_mut();
            std::mem::take(&mut sh.streams.sent) && !sh.streams.open.is_empty()
        };
        if reply && !self.exhausted() {
            let n = self.stream_poll(env, crate::dom::realtime::REPLY_WAIT_MS);
            if n > 0 {
                let left = (start + window_ms - self.shared.borrow().now).max(0.0);
                let more = self.run_loop(left, env);
                s.tasks += n + more.tasks;
                s.pending = more.pending;
                s.pending_requests = more.pending_requests;
            }
            self.shared.borrow_mut().streams.sent = false;
        }
        s.virtual_ms = (self.shared.borrow().now - start).max(0.0) as u64;
        // What the page is read without: each once.
        let late = self
            .net()
            .map(|n| n.borrow().in_flight())
            .unwrap_or_default();
        let mut sh = self.shared.borrow_mut();
        for url in late {
            if sh.stragglers.insert(url.clone()) {
                sh.error(
                    PageErrorKind::Load,
                    format!(
                        "still loading after {} s; the page is read without it for now",
                        STRAGGLER_MS / 1000.0
                    ),
                    url,
                );
            }
        }
        drop(sh);
        s
    }

    /// Restyles the documents whose stylesheets changed, as the next view would; whether they
    /// name sheets by `@import` that are not loaded yet.
    fn imports_wanted(&self) -> bool {
        for (_, r) in &self.realms {
            let changed = r.dom.try_borrow().is_ok_and(|d| d.sheets_changed());
            if changed {
                let _ = r.sync_styles();
            }
        }
        !self.shared.borrow().scripts.is_empty()
    }

    /// Finishes the WebAssembly modules being compiled (`WebAssembly.compile`): V8 does that in
    /// tasks of its platform, which has no thread but this one. Whether there were any.
    fn finish_wasm(&mut self) -> bool {
        if !self.isolate.lock().has_pending_background_tasks() {
            return false;
        }
        let (ran, fired) = self.guarded(|e| {
            let platform = v8::V8::get_current_platform();
            let mut isolate = e.isolate.lock();
            let mut ran = false;
            while isolate.has_pending_background_tasks()
                && v8::Platform::pump_message_loop(&platform, &isolate, false)
            {
                ran = true;
            }
            isolate.perform_microtask_checkpoint();
            ran
        });
        report_rejections(&self.shared);
        self.terminated(fired, "wasm");
        ran
    }

    fn run_loop(&mut self, window_ms: f64, env: &dyn pageon_env::Env) -> Settled {
        let start = self.shared.borrow().now;
        let deadline = start + window_ms;
        let mut tasks = 0;
        // Answers are collected every few tasks (each check may cross to the broker), and
        // whenever the page has nothing else to do.
        let mut next_poll = 0;
        while tasks < self.limits.tasks && !self.exhausted() {
            if tasks >= next_poll {
                next_poll = tasks + POLL_EVERY;
                if self.in_flight() > 0 {
                    self.arrivals(env, 0);
                }
            }
            // Inserted scripts and dynamic imports run before any other task.
            let ran = self.run_scripts(env);
            if ran > 0 {
                tasks += ran;
                continue;
            }
            if self.finish_wasm() {
                tasks += 1;
                continue;
            }
            // Requests leave as soon as the task that made them is over; their answers are tasks.
            while let Some(p) = {
                let mut sh = self.shared.borrow_mut();
                sh.requests.pop_front()
            } {
                self.send(p, env);
            }
            self.collect_mail();
            // Messages and timers run in one order: by when they are due, then as they came.
            let (due_now, next) = {
                let sh = self.shared.borrow();
                (sh.task_due(), sh.next_task())
            };
            if due_now && let Some((key, true)) = next {
                tasks += 1;
                self.mail(key);
                continue;
            }
            // Passkey calls, answered by the environment (the broker in a sandbox).
            let call = self.shared.borrow_mut().passkey_calls.pop_front();
            if let Some(w) = call {
                tasks += 1;
                let reply = env.passkey(&w.call);
                let realm = w.realm;
                let (_, fired) = self.guarded(|e| {
                    e.with_cx(realm, |cx| crate::dom::credentials::answer(cx, w, reply));
                });
                self.terminated(fired, "passkey");
                continue;
            }
            if !due_now {
                let op = self.shared.borrow_mut().streams.ops.pop_front();
                if let Some(op) = op {
                    tasks += 1;
                    self.stream_op(op, env);
                    continue;
                }
                if !self.shared.borrow().streams.open.is_empty() {
                    let n = self.stream_poll(env, 0);
                    if n > 0 {
                        tasks += n;
                        continue;
                    }
                }
            }
            // Intersection updates left for the frame's end: due once the next timer is in a
            // later frame, or nothing else is due.
            if self.render(deadline) {
                tasks += 1;
                continue;
            }
            // Nothing to do but wait for answers: wait for real, up to the next timer, and the
            // page's clock moves on as long (a slow answer cannot freeze the page's timers).
            // Past the window, only requests younger than `STRAGGLER_MS` are waited for.
            let latest = self
                .net()
                .and_then(|n| n.borrow().latest_in_flight())
                .map(|t| t as f64 + STRAGGLER_MS);
            if let Some(stragglers) = latest {
                let now = self.shared.borrow().now;
                let next = self.shared.borrow().next_task();
                let until = next
                    .map(|(k, mail)| (k.0 as f64 / 1000.0, mail))
                    .filter(|(d, mail)| *mail || *d <= deadline)
                    .map_or(stragglers, |(d, _)| d.min(stragglers));
                if until > now {
                    // To the millisecond the clock then shows, and not past it: a recording
                    // tells by it whether an answer came in this wait or after it.
                    let wait = until as u64 - now as u64;
                    let (waited, came) = self.arrivals(env, wait);
                    self.look(waited as f64);
                    let mut sh = self.shared.borrow_mut();
                    // Whole milliseconds, as a recording keeps them.
                    sh.now = if came {
                        now + waited.min(wait) as f64
                    } else {
                        until
                    };
                    continue;
                }
            }
            let ahead = {
                let sh = self.shared.borrow();
                sh.next_task()
                    .map(|(key, _)| key.0 as f64 / 1000.0)
                    .filter(|due| *due <= deadline)
                    .map(|due| due - sh.now)
            };
            if let Some(ms) = ahead {
                self.look(ms);
            }
            let next = {
                let mut sh = self.shared.borrow_mut();
                let Some((key, mail)) = sh.next_task() else {
                    break;
                };
                let due = key.0 as f64 / 1000.0;
                // An answer that is here runs in this window, whenever it is due.
                if due > deadline && !mail {
                    break;
                }
                sh.now = sh.now.max(due.min(deadline));
                if mail {
                    drop(sh);
                    tasks += 1;
                    self.mail(key);
                    continue;
                }
                sh.timers.remove(&key)
            };
            let Some(mut timer) = next else { break };
            tasks += 1;
            let realm = timer.realm;
            if let Some(w) = self.watch.as_mut() {
                w.others |= !timer.caused;
            }
            timer.nesting = (timer.nesting + 1).min(crate::realm::MAX_NESTING);
            {
                let mut sh = self.shared.borrow_mut();
                sh.uncaused = !timer.caused;
                sh.nesting = timer.nesting;
            }
            let (_, fired) = self.guarded(|e| {
                e.with_cx(realm, |cx| run_timer(cx, &timer));
            });
            {
                let mut sh = self.shared.borrow_mut();
                sh.uncaused = false;
                sh.nesting = 0;
            }
            self.terminated(fired, "timer");
            self.shared.borrow_mut().tag_errors(realm);
            if let Some(every) = timer.interval {
                let mut sh = self.shared.borrow_mut();
                if !fired && !sh.cancelled.contains(&timer.id) {
                    // Rescheduling keeps the same callback; the timer is moved, not cloned
                    // (cloning a handle needs the isolate's lock).
                    let least = if timer.nesting >= crate::realm::MAX_NESTING {
                        4.0
                    } else {
                        1.0
                    };
                    sh.schedule(timer, every.max(least));
                }
            }
        }
        let inflight = self.in_flight();
        let sh = self.shared.borrow();
        Settled {
            tasks,
            pending: sh.timers.len() + sh.mail.len() - sh.answers(),
            pending_requests: sh.requests.len() + sh.answers() + inflight,
            virtual_ms: (sh.now - start).max(0.0) as u64,
        }
    }

    /// Makes the rendering updates left for the end of the current frame once nothing else is
    /// due in it: the clock moves to the next frame (when within `deadline`), as a browser
    /// renders at its next frame. Whether any ran.
    fn render(&mut self, deadline: f64) -> bool {
        use crate::dom::intersection::frame_of;
        let due: Vec<usize> = {
            let mut sh = self.shared.borrow_mut();
            if sh.render_due.is_empty() {
                return false;
            }
            let frame = frame_of(sh.now);
            let this_frame = sh
                .next_task()
                .is_some_and(|(k, _)| frame_of(k.0 as f64 / 1000.0) <= frame);
            // The next frame starts at frame * 1000 / 60 ms (frames count from 1).
            let next = frame as f64 * 1000.0 / 60.0;
            if this_frame {
                return false;
            }
            // Past the deadline the update still runs (observers fire before the loop
            // returns), without moving the clock beyond it.
            if next <= deadline {
                sh.now = sh.now.max(next);
            }
            std::mem::take(&mut sh.render_due).into_iter().collect()
        };
        for realm in due {
            let (_, fired) = self.guarded(|e| {
                e.with_cx(realm, |cx| notify(cx, true));
            });
            self.terminated(fired, "intersection");
        }
        true
    }

    /// Performs one queued realtime operation (outside tasks; the page's events in tasks).
    fn stream_op(&mut self, op: crate::dom::realtime::Op, env: &dyn pageon_env::Env) {
        use crate::dom::realtime::{self as rt, Op};
        use pageon_env::StreamCall;
        match op {
            Op::Open { realm, obj } => {
                let Some(call) = self.with_cx(realm, |cx| rt::handshake(cx, obj)).flatten() else {
                    return;
                };
                let reply = env.stream(&call);
                let (id, fired) =
                    self.guarded(|e| e.with_cx(realm, |cx| rt::opened(cx, obj, reply)).flatten());
                self.terminated(fired, "network task");
                if let Some(id) = id {
                    self.shared
                        .borrow_mut()
                        .streams
                        .open
                        .insert(id, (realm, obj));
                }
            }
            Op::Send {
                realm,
                obj,
                bytes,
                text,
            } => {
                let len = bytes.len();
                let Some(call) = self
                    .with_cx(realm, |cx| rt::send_call(cx, obj, bytes, text))
                    .flatten()
                else {
                    return;
                };
                let result = env.stream(&call);
                let (close, fired) = self.guarded(|e| {
                    e.with_cx(realm, |cx| rt::sent(cx, obj, len, result))
                        .flatten()
                });
                self.terminated(fired, "network task");
                if let Some((id, why)) = close {
                    self.shared.borrow_mut().streams.open.remove(&id);
                    let reason: String = why.chars().take(60).collect();
                    let _ = env.stream(&StreamCall::Close {
                        id,
                        code: 1008,
                        reason,
                    });
                }
            }
            Op::Close {
                realm,
                obj,
                code,
                reason,
            } => {
                let Some(id) = self.with_cx(realm, |cx| rt::conn(cx, obj)).flatten() else {
                    return;
                };
                let _ = env.stream(&StreamCall::Close { id, code, reason });
                // An event stream ends here; a WebSocket when the server's close arrives.
                let sse = self.realm(realm).is_some_and(|r| {
                    matches!(
                        r.st.borrow().slot(obj),
                        Some(crate::realm::Slot::EventSource(_))
                    )
                });
                if sse {
                    self.shared.borrow_mut().streams.open.remove(&id);
                }
            }
        }
    }

    /// Runs the messages that arrived as tasks, in arrival order (a live environment waits
    /// up to `wait_ms` of real time for the first); the number of tasks run.
    fn stream_poll(&mut self, env: &dyn pageon_env::Env, wait_ms: u64) -> usize {
        use pageon_env::{StreamCall, StreamEvent, StreamReply};
        let now = self.shared.borrow().now as u64;
        let Ok(StreamReply::Events(events)) = env.stream(&StreamCall::Poll { now, wait_ms }) else {
            return 0;
        };
        let mut n = 0;
        for (id, ev) in events {
            let entry = self.shared.borrow().streams.open.get(&id).copied();
            let Some((realm, obj)) = entry else { continue };
            if matches!(ev, StreamEvent::Closed { .. }) {
                self.shared.borrow_mut().streams.open.remove(&id);
            }
            n += 1;
            let (_, fired) = self.guarded(|e| {
                e.with_cx(realm, |cx| crate::dom::realtime::deliver(cx, obj, ev));
            });
            self.terminated(fired, "message");
            self.shared.borrow_mut().tag_errors(realm);
        }
        n
    }

    /// Closes every realtime connection of the page (its documents are going away).
    pub fn close_streams(&mut self, env: &dyn pageon_env::Env) {
        let ids: Vec<u64> = {
            let mut sh = self.shared.borrow_mut();
            sh.streams.ops.clear();
            let mut ids: Vec<u64> = sh.streams.open.drain().map(|(id, _)| id).collect();
            ids.sort_unstable();
            ids
        };
        for id in ids {
            let _ = env.stream(&pageon_env::StreamCall::Close {
                id,
                code: 1001,
                reason: String::new(),
            });
        }
    }

    /// Whether the page holds realtime connections (or is about to open one).
    pub fn has_streams(&self) -> bool {
        let sh = self.shared.borrow();
        !sh.streams.open.is_empty() || !sh.streams.ops.is_empty()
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

    /// The session's network state (shared by the engine's realms).
    fn net(&self) -> Option<Rc<RefCell<pageon_net::Net>>> {
        self.realms.first().map(|(_, r)| r.st.borrow().net.clone())
    }

    /// Collects the answers that came (waiting up to `wait_ms` for the first) and queues the
    /// work parked on them, in the order they came. How long it waited, and whether any came.
    fn arrivals(&mut self, env: &dyn pageon_env::Env, wait_ms: u64) -> (u64, bool) {
        let Some(net) = self.net() else {
            return (0, false);
        };
        let now = self.shared.borrow().now as u64;
        let (waited, came) = net.borrow_mut().poll(env, now, wait_ms);
        let woken = net.borrow_mut().take_woken();
        let mut sh = self.shared.borrow_mut();
        for t in woken {
            for job in sh.waiting.remove(&t).unwrap_or_default() {
                match job {
                    crate::realm::Parked::Request(mut p) => {
                        p.arrived = true;
                        sh.requests.push_back(*p);
                    }
                    crate::realm::Parked::Script(j) => sh.scripts.push_back(j),
                }
            }
        }
        (waited, came)
    }

    /// Requests on their way.
    fn in_flight(&self) -> usize {
        self.net().map_or(0, |n| n.borrow().in_flight_count())
    }

    /// Sends one script request, or takes the answer that came for it. An answer is a task: an
    /// immediate one is due in 1 ms, as none is faster in a browser.
    fn send(&mut self, mut p: crate::realm::Pending, env: &dyn pageon_env::Env) {
        let Some(realm) = self.realm(p.realm).cloned() else {
            return;
        };
        if crate::dom::net::dropped(&realm, &p.done) {
            return;
        }
        if p.answer.is_none() {
            let now = self.shared.borrow().now as u64;
            let net = realm.st.borrow().net.clone();
            let waited = net.borrow_mut().fetch_or_wait(env, p.req.clone(), now);
            match waited {
                Ok(r) => p.answer = Some(r),
                Err(ticket) => {
                    self.park(ticket, crate::realm::Parked::Request(Box::new(p)));
                    return;
                }
            }
        }
        let mut sh = self.shared.borrow_mut();
        let due = sh.stamp(if p.arrived { 0.0 } else { 1.0 });
        sh.mail.insert(due, crate::realm::Mail::Answer(Box::new(p)));
    }

    /// Runs the task `key` of the mail queue.
    fn mail(&mut self, key: crate::realm::Due) {
        use crate::realm::Mail;
        let mail = {
            let mut sh = self.shared.borrow_mut();
            let mail = sh.mail.remove(&key);
            if !matches!(mail, Some(Mail::Answer(_))) {
                sh.tick();
            }
            mail
        };
        match mail {
            Some(Mail::Port {
                realm,
                to,
                data,
                ports,
            }) => {
                let (_, fired) = self.guarded(|e| {
                    e.with_cx(realm, |cx| crate::dom::basics::deliver(cx, to, data, ports));
                });
                self.terminated(fired, "message");
            }
            Some(Mail::Worker(m)) => self.worker_mail(m),
            Some(Mail::Frame(m)) => self.frame_mail(&m),
            Some(Mail::Answer(p)) => {
                let crate::realm::Pending {
                    realm,
                    answer: Some(result),
                    done,
                    ..
                } = *p
                else {
                    return;
                };
                let (_, fired) = self.guarded(|e| {
                    e.with_cx(realm, |cx| {
                        let _ = crate::dom::net::complete(cx, done, result);
                    });
                });
                self.terminated(fired, "network task");
            }
            None => {}
        }
    }

    /// Runs one input task (`f` gets the realm's call context) under the time limit, with a
    /// microtask checkpoint; `None` if the realm is gone or the engine is exhausted.
    fn input<T>(
        &mut self,
        realm: usize,
        what: &str,
        f: impl FnOnce(&mut Cx<'_, '_, '_>) -> crate::cv::R<T>,
    ) -> Option<T> {
        if self.exhausted() || realm >= self.realms.len() {
            return None;
        }
        let _c = crate::realm::cause("input");
        let (out, fired) = self.guarded(|e| e.with_cx(realm, f));
        self.terminated(fired, what);
        out.and_then(Result::ok)
    }

    /// Records a user activation (HTML's transient activation): trusted clicks, keys and
    /// selections.
    fn activate(&self, realm: usize) {
        let now = {
            let sh = self.shared.borrow();
            sh.now - sh.origin
        };
        if let Some(r) = self.realm(realm) {
            let mut st = r.st.borrow_mut();
            st.history.activated_at = Some(now);
            st.history.opened_window = false;
        }
    }

    /// The history requests the page made since the last call (applied by the tab).
    pub fn take_history(&mut self, realm: usize) -> Vec<crate::dom::session::HistoryOp> {
        self.realm(realm)
            .map(|r| std::mem::take(&mut r.st.borrow_mut().history.ops))
            .unwrap_or_default()
    }

    /// Tells the document where it is in the tab's history.
    pub fn set_history(&mut self, realm: usize, index: u32, length: u32) {
        if let Some(r) = self.realm(realm) {
            let mut st = r.st.borrow_mut();
            st.history.index = index;
            st.history.length = length;
        }
    }

    /// The document's current history state and `scrollRestoration` (manual: true).
    pub fn history_state(&self, realm: usize) -> (Option<crate::dom::session::State>, bool) {
        self.realm(realm).map_or((None, false), |r| {
            let st = r.st.borrow();
            (st.history.state.clone(), st.history.manual_scroll)
        })
    }

    /// Sets the state of a document restored from history (a cross-document traversal), before
    /// its scripts read it.
    pub fn set_history_state(&mut self, realm: usize, state: Option<crate::dom::session::State>) {
        if let Some(r) = self.realm(realm) {
            r.st.borrow_mut().history.state = state;
        }
    }

    /// Moves the document to one of its own history entries: URL, state, `popstate` and
    /// (fragment change) `hashchange`, then the entry's viewport scroll if given
    /// (`scrollRestoration` `auto`), after the page re-rendered for it.
    pub fn restore_history(
        &mut self,
        realm: usize,
        entry: (&str, Option<crate::dom::session::State>),
        (index, length): (u32, u32),
        scroll: Option<(f64, f64)>,
    ) {
        let (url, state) = entry;
        let _ = self.input(realm, "popstate", |cx| {
            crate::dom::session::restore(cx, url, state, index, length)?;
            if let Some((x, y)) = scroll {
                crate::dom::scroll::set(cx, Scroller::Viewport, x, y);
            }
            Ok(())
        });
    }

    /// The document's URL (it changes in place with the history API and fragments).
    pub fn url(&self, realm: usize) -> Option<String> {
        self.realm(realm).map(|r| r.st.borrow().url.clone())
    }

    /// A trusted click on an element, at `point` (viewport coordinates; default its centre):
    /// pointer, mouse, focus, click, then its default action.
    pub fn click(&mut self, realm: usize, node: NodeId, point: Option<(f64, f64)>) {
        self.activate(realm);
        let _ = self.input(realm, "click", |cx| {
            crate::dom::input::click(cx, node, point)
        });
    }

    /// Whether `node` is an enabled file input, and whether it takes several files.
    pub fn file_input(&self, realm: usize, node: NodeId) -> Option<bool> {
        let r = self.realm(realm)?;
        let dom = r.dom.borrow();
        let n = dom.get(node)?;
        (n.is_html("input")
            && pageon_dom::forms::input_type(&dom, node) == "file"
            && !pageon_dom::forms::disabled(&dom, node))
        .then(|| n.attr("multiple").is_some())
    }

    /// The file input whose chooser the last activation opened, if any (cleared).
    pub fn take_chooser(&mut self, realm: usize) -> Option<NodeId> {
        self.realm(realm)?.st.borrow_mut().chooser.take()
    }

    /// Puts files into a file input as a person picking them does (`input`, `change`).
    /// Each file is `(name, type, bytes, lastModified ms)`.
    pub fn set_files(
        &mut self,
        realm: usize,
        node: NodeId,
        files: Vec<(String, String, Vec<u8>, i64)>,
    ) {
        self.activate(realm);
        let files = files
            .into_iter()
            .map(|(n, t, b, m)| crate::dom::blobs::BlobData::file(n, t, b, m))
            .collect();
        let _ = self.input(realm, "upload", |cx| {
            crate::dom::input::set_files(cx, node, files)
        });
    }

    /// Run focus handlers before the caller checks the final destination of an edit.
    pub fn focus_for_entry(&mut self, realm: usize, node: NodeId) -> bool {
        self.activate(realm);
        self.input(realm, "focus", |cx| {
            crate::dom::event_target::move_focus(cx, Some(node))?;
            Ok(cx.dom().focused() == Some(node) && crate::dom::input::takes_text(cx, node))
        })
        .unwrap_or(false)
    }

    /// What to write into a field whose type takes only values of one format, when `text` is
    /// no such value: the format's name and an example.
    pub fn malformed(
        &self,
        realm: usize,
        node: NodeId,
        text: &str,
    ) -> Option<(&'static str, &'static str)> {
        let r = self.realm(realm)?;
        pageon_dom::forms::malformed(&r.dom.borrow(), node, text)
    }

    /// Whether a `<select>` takes several options.
    pub fn takes_several(&self, realm: usize, node: NodeId) -> bool {
        self.realm(realm).is_some_and(|r| {
            r.dom
                .borrow()
                .get(node)
                .is_some_and(|n| n.attr("multiple").is_some())
        })
    }

    /// Replaces an editable element's text, typing it key by key.
    pub fn type_text(&mut self, realm: usize, node: NodeId, text: &str) {
        self.activate(realm);
        let _ = self.input(realm, "type", |cx| {
            crate::dom::input::type_text(cx, node, text)
        });
    }

    /// Presses a key on the focused element.
    pub fn press(&mut self, realm: usize, key: &str) {
        self.activate(realm);
        let _ = self.input(realm, "press", |cx| crate::dom::input::press(cx, key));
    }

    /// Dispatches a trusted click with the chosen button, count (1–3) and modifiers.
    pub fn click_ex(
        &mut self,
        realm: usize,
        node: NodeId,
        point: Option<(f64, f64)>,
        kind: crate::dom::input::ClickKind,
    ) {
        self.activate(realm);
        let _ = self.input(realm, "click", |cx| {
            crate::dom::input::click_ex(cx, node, point, kind)
        });
    }

    /// Presses a chord (modifiers and a key) on the focused element.
    pub fn press_chord(&mut self, realm: usize, mods: crate::dom::input::Mods, key: &str) {
        self.activate(realm);
        let _ = self.input(realm, "press", |cx| {
            crate::dom::input::press_chord(cx, mods, key)
        });
    }

    /// Holds a chord down (`repeat`: an auto-repeat `keydown`) or releases it.
    pub fn key_hold(
        &mut self,
        realm: usize,
        mods: crate::dom::input::Mods,
        key: &str,
        down: bool,
        repeat: bool,
    ) {
        if down && !repeat {
            self.activate(realm);
        }
        let _ = self.input(realm, "press", |cx| {
            crate::dom::input::key_hold(cx, mods, key, down, repeat)
        });
    }

    /// Replaces the whole value and fires input and change events without keystrokes.
    pub fn fill(&mut self, realm: usize, node: NodeId, value: &str) {
        self.activate(realm);
        let _ = self.input(realm, "fill", |cx| crate::dom::input::fill(cx, node, value));
    }

    /// Fills a vault value and prevents copying it from the field to the clipboard.
    pub fn fill_secret(&mut self, realm: usize, node: NodeId, value: &str) {
        self.activate(realm);
        let _ = self.input(realm, "fill", |cx| {
            crate::dom::input::fill_secret(cx, node, value)
        });
    }

    /// Gives the page the session clipboard (before an action).
    pub fn set_clipboard(&mut self, clip: Option<crate::dom::editing::Clip>) {
        let mut sh = self.shared.borrow_mut();
        sh.clipboard = clip;
        sh.clipboard_changed = false;
    }

    /// What the page put on the clipboard since [`Engine::set_clipboard`], if it changed it.
    pub fn take_clipboard(&mut self) -> Option<Option<crate::dom::editing::Clip>> {
        let mut sh = self.shared.borrow_mut();
        std::mem::take(&mut sh.clipboard_changed).then(|| sh.clipboard.clone())
    }

    /// Selects the first occurrence of `text` and returns false if absent.
    pub fn select_text(&mut self, realm: usize, node: NodeId, text: &str) -> bool {
        self.activate(realm);
        self.input(realm, "select", |cx| {
            crate::dom::input::select_text(cx, node, text)
        })
        .unwrap_or(false)
    }

    /// Pastes `text` (put on the clipboard first) into `node` at the end of its content, or
    /// into the focused element; `false` when nothing editable takes it.
    pub fn paste(&mut self, realm: usize, node: Option<NodeId>, text: &str) -> bool {
        self.activate(realm);
        self.input(realm, "paste", |cx| {
            if let Some(n) = node {
                crate::dom::event_target::move_focus(cx, Some(n))?;
                crate::dom::editing::caret_to_end(cx, n)?;
            }
            let focused = cx.dom().focused();
            let editable = focused.is_some_and(|f| crate::dom::input::editable(cx, f).is_some());
            crate::dom::input::paste_text(cx, text)?;
            Ok(editable)
        })
        .unwrap_or(false)
    }

    /// Whether `node` is a `<select>`.
    pub fn is_select(&self, realm: usize, node: NodeId) -> bool {
        self.realm(realm).is_some_and(|r| {
            r.dom
                .borrow()
                .get(node)
                .is_some_and(|n| n.is_html("select"))
        })
    }

    /// The start of an element's text, at most `max` characters.
    pub fn text_start(&self, realm: usize, node: NodeId, max: usize) -> String {
        self.realm(realm).map_or_else(String::new, |r| {
            let t = r.dom.borrow().text(node);
            pageon_agent_text(&t, max)
        })
    }

    /// The focused element of a realm, if any.
    pub fn focused(&self, realm: usize) -> Option<NodeId> {
        self.realm(realm).and_then(|r| r.dom.borrow().focused())
    }

    /// Whether the focused element of a realm takes text.
    pub fn focused_editable(&self, realm: usize) -> bool {
        self.realm(realm).is_some_and(|r| {
            let focused = r.dom.borrow().focused();
            focused.is_some_and(|f| {
                let dom = r.dom.borrow();
                dom.get(f).is_some_and(|n| {
                    n.is_html("textarea")
                        || (n.is_html("input")
                            && !matches!(
                                pageon_dom::forms::input_type(&dom, f).as_str(),
                                "checkbox"
                                    | "radio"
                                    | "submit"
                                    | "button"
                                    | "reset"
                                    | "file"
                                    | "image"
                                    | "hidden"
                                    | "range"
                                    | "color"
                            ))
                        || n.attr("contenteditable").is_some_and(|v| v != "false")
                })
            })
        })
    }

    /// Types text at the end of the focused element; `false` when nothing editable is focused.
    pub fn type_focused(&mut self, realm: usize, text: &str) -> bool {
        self.activate(realm);
        self.input(realm, "type", |cx| {
            crate::dom::input::type_focused(cx, text)
        })
        .unwrap_or(false)
    }

    /// Selects the options of a `<select>` by value or label; returns the values that matched
    /// no option (then nothing changed).
    pub fn select(&mut self, realm: usize, node: NodeId, values: &[String]) -> Vec<String> {
        self.activate(realm);
        self.input(realm, "select", |cx| {
            crate::dom::input::select(cx, node, values)
        })
        .unwrap_or_default()
    }

    /// The option labels of a `<select>`.
    pub fn option_labels(&mut self, realm: usize, node: NodeId) -> Vec<String> {
        self.with_cx(realm, |cx| crate::dom::input::option_labels(cx, node))
            .unwrap_or_default()
    }

    /// Upgrades the document's custom elements that have a definition and were created since
    /// (the parser's elements, between scripts). Cheap when nothing is defined.
    pub fn upgrade_custom_elements(&mut self, realm: usize) {
        let active = self
            .realms
            .get(realm)
            .is_some_and(|r| r.1.st.borrow().custom.active());
        if active {
            let _ = self.input(realm, "upgrade", |cx| {
                let root = cx.dom().root();
                crate::dom::custom_elements::candidates(cx, root);
                crate::dom::observers::settle(cx)
            });
        }
    }

    /// Scrolls `node` into view through every scroll container (centred, if it is not fully
    /// visible already): what a person does before acting on it. Returns whether anything moved.
    /// `centre`: also when it is visible (something may lie over it where it is).
    pub fn scroll_into_view(&mut self, realm: usize, node: NodeId, centre: bool) -> bool {
        self.input(realm, "scroll", |cx| {
            Ok(crate::dom::scroll::into_view(
                cx, node, "center", "center", !centre,
            ))
        })
        .unwrap_or(false)
    }

    /// A user scroll by the wheel: a trusted `wheel` event at `point` (default: the centre of
    /// `target`, else the last pointer position, else the viewport's centre), then — unless the
    /// page cancels it — `amount` on the innermost scroller from `target` (or what is under
    /// the point) that can move that way, ending at the viewport.
    pub fn wheel(
        &mut self,
        realm: usize,
        point: Option<(f64, f64)>,
        target: Option<NodeId>,
        amount: Amount,
    ) -> Wheeled {
        self.input(realm, "wheel", |cx| {
            let p = point
                .or_else(|| {
                    target.and_then(|t| {
                        cx.realm.layout().client_rect(t).map(|r| {
                            (
                                f64::from(r.x + r.width / 2.0),
                                f64::from(r.y + r.height / 2.0),
                            )
                        })
                    })
                })
                .or_else(|| cx.st().scroll.pointer);
            let p = p.unwrap_or_else(|| {
                let v = cx.st().viewport;
                (f64::from(v.width) / 2.0, f64::from(v.height) / 2.0)
            });
            crate::dom::scroll::wheel(cx, p, target, amount)
        })
        .unwrap_or(Wheeled::AtEnd)
    }

    /// Scrolls to a URL fragment (after a load whose URL has one). Returns whether it moved.
    pub fn scroll_to_fragment(&mut self, realm: usize, fragment: &str) -> bool {
        self.input(realm, "scroll", |cx| {
            Ok(crate::dom::scroll::to_fragment(cx, fragment))
        })
        .unwrap_or(false)
    }

    /// The scroll offset of the viewport (`None`) or of a scroll container.
    pub fn scroll_offset(&mut self, realm: usize, target: Option<NodeId>) -> (f64, f64) {
        self.with_cx(realm, |cx| {
            let s = target.map_or(Scroller::Viewport, |t| {
                crate::dom::scroll::scroller_of(cx, t)
            });
            crate::dom::scroll::offset(cx, s)
        })
        .unwrap_or_default()
    }

    /// The realm's scroll positions: the viewport's, and scroll containers' (`(node, x, y)`).
    pub fn scroll_state(&self, realm: usize) -> ((f64, f64), ScrollOffsets) {
        self.realms.get(realm).map_or_else(Default::default, |r| {
            let st = r.1.st.borrow();
            (
                st.scroll.viewport,
                st.scroll
                    .elements
                    .iter()
                    .map(|(&k, &(x, y))| (k, x, y))
                    .collect(),
            )
        })
    }

    /// Moves the pointer onto an element (at `point`; default its centre).
    pub fn hover(&mut self, realm: usize, node: NodeId, point: Option<(f64, f64)>) {
        let _ = self.input(realm, "hover", |cx| {
            crate::dom::input::hover(cx, node, point)
        });
    }

    /// Presses the pointer's button on an element at `point` (a trusted press).
    pub fn pointer_down(&mut self, realm: usize, node: NodeId, point: (f64, f64)) {
        self.activate(realm);
        let _ = self.input(realm, "pointerdown", |cx| {
            crate::dom::input::pointer_down(cx, node, point)
        });
    }

    /// Moves the pointer onto an element at `point`; with the button held from a draggable
    /// element, HTML drag and drop starts. With `intercept`, a drag that starts is not run:
    /// its data is returned (CDP drag interception).
    pub fn pointer_move(
        &mut self,
        realm: usize,
        node: NodeId,
        point: (f64, f64),
        intercept: bool,
    ) -> Option<Vec<(String, String)>> {
        self.input(realm, "pointermove", |cx| {
            crate::dom::input::pointer_move(cx, node, point, intercept)
        })
        .flatten()
    }

    /// Releases the pointer's button on an element at `point` (a drop, if dragging).
    pub fn pointer_up(&mut self, realm: usize, node: NodeId, point: (f64, f64)) -> Dragged {
        self.activate(realm);
        self.input(realm, "pointerup", |cx| {
            crate::dom::input::pointer_up(cx, node, point)
        })
        .unwrap_or_default()
    }

    /// Whether the pointer's button is held (or a drag is in progress) in a realm.
    pub fn pressed(&self, realm: usize) -> bool {
        self.realm(realm).is_some_and(|r| {
            let st = r.st.borrow();
            st.pressed.is_some() || st.drag.is_some()
        })
    }

    /// A trusted drag between two nodes. None means the gesture was interrupted.
    pub fn drag(
        &mut self,
        realm: usize,
        from: NodeId,
        to: NodeId,
        start: Option<(f64, f64)>,
        end: Option<(f64, f64)>,
    ) -> Option<Dragged> {
        self.activate(realm);
        self.input(realm, "drag", |cx| {
            crate::dom::input::drag(cx, from, to, start, end)
        })
        .flatten()
    }

    /// A step of a drag a CDP client drives (`Input.dispatchDragEvent`).
    pub fn drag_from_client(
        &mut self,
        realm: usize,
        node: NodeId,
        point: (f64, f64),
        kind: DragKind,
        items: Vec<(String, String)>,
    ) -> Dragged {
        self.input(realm, "drag", |cx| {
            crate::dom::input::drag_from_client(cx, node, point, kind, items)
        })
        .unwrap_or_default()
    }

    /// Drops files on an element (a drop zone).
    pub fn drop_files(
        &mut self,
        realm: usize,
        node: NodeId,
        files: Vec<(String, String, Vec<u8>, i64)>,
    ) -> Dragged {
        self.activate(realm);
        let files = files
            .into_iter()
            .map(|(n, t, b, m)| crate::dom::blobs::BlobData::file(n, t, b, m))
            .collect();
        self.input(realm, "drop", |cx| {
            crate::dom::input::drop_files(cx, node, files)
        })
        .unwrap_or_default()
    }

    /// Whether an element (or an ancestor) listens for `drop`.
    pub fn drop_zone(&mut self, realm: usize, node: NodeId) -> bool {
        self.with_cx(realm, |cx| crate::dom::input::drop_zone(cx, node))
            .unwrap_or(false)
    }

    /// Whether an element takes typed text: `Some(true)` for form fields, `Some(false)` for
    /// `contenteditable`, `None` otherwise.
    pub fn editable(&mut self, realm: usize, node: NodeId) -> Option<bool> {
        self.with_cx(realm, |cx| crate::dom::input::editable(cx, node))
            .flatten()
    }

    /// Whether [`Self::type_text`] writes the element: it is editable, a slider or a colour.
    pub fn takes_text(&mut self, realm: usize, node: NodeId) -> bool {
        self.with_cx(realm, |cx| crate::dom::input::takes_text(cx, node))
            .unwrap_or(false)
    }

    /// Lets `ms` of virtual time pass, running what falls due.
    ///
    /// While the page holds realtime connections, real time passes too: up to `ms`, until a
    /// first message arrives (none in a replay, where messages come at their recorded times).
    pub fn wait(&mut self, ms: u64, env: &dyn pageon_env::Env) -> Settled {
        let target = self.shared.borrow().now + ms as f64;
        let mut s = self.settle(ms as f64, env);
        if !self.shared.borrow().streams.open.is_empty() && !self.exhausted() {
            let n = self.stream_poll(env, ms);
            if n > 0 {
                let left = (target - self.shared.borrow().now).max(0.0);
                let more = self.settle(left, env);
                s.tasks += n + more.tasks;
            }
        }
        let mut sh = self.shared.borrow_mut();
        sh.now = sh.now.max(target);
        s
    }

    /// When focus last moved in a realm, if an element there still holds it (else 0).
    pub fn focus_seq(&self, realm: usize) -> u64 {
        self.realm(realm).map_or(0, |r| {
            let st = r.st.borrow();
            if r.dom.borrow().focused().is_some() {
                st.focus_seq
            } else {
                0
            }
        })
    }

    /// Console messages (level, text) since the last call.
    pub fn take_console(&mut self) -> Vec<(String, String)> {
        std::mem::take(&mut self.shared.borrow_mut().console)
    }

    /// The console messages recorded since `seen` messages (still kept; at most the latest
    /// 1,000), and the new count to pass next time.
    pub fn console_since(&self, seen: u64) -> (Vec<(String, String)>, u64) {
        let sh = self.shared.borrow();
        let new = usize::try_from(sh.console_total.saturating_sub(seen)).unwrap_or(usize::MAX);
        let n = new.min(sh.console.len());
        (
            sh.console[sh.console.len() - n..].to_vec(),
            sh.console_total,
        )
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

    /// Virtual ms until the soonest pending timer the current action set (animation-frame
    /// and idle callbacks aside), if any.
    pub fn caused_due_ms(&self) -> Option<u64> {
        let sh = self.shared.borrow();
        let now_us = (sh.now * 1000.0) as u64;
        sh.timers
            .iter()
            .find(|(_, t)| t.caused && !t.frame && !t.idle)
            .map(|(&(due_us, _), _)| due_us.saturating_sub(now_us).div_ceil(1000))
    }

    /// Timers and messages pending.
    pub fn pending_timers(&self) -> usize {
        let sh = self.shared.borrow();
        sh.timers.len() + sh.mail.len() - sh.answers()
    }

    /// Virtual ms until the next timer is due (`None` when no timer is pending).
    pub fn next_due_ms(&self) -> Option<u64> {
        let sh = self.shared.borrow();
        let &(due_us, _) = sh.timers.keys().next()?;
        let now_us = (sh.now * 1000.0) as u64;
        Some(due_us.saturating_sub(now_us).div_ceil(1000))
    }

    /// The virtual time (ms since the Unix epoch).
    pub fn now_ms(&self) -> u64 {
        self.shared.borrow().now as u64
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

    /// Whether script changed an iframe in a realm since the last call (frames must be loaded).
    pub fn take_frames_changed(&mut self, realm: usize) -> bool {
        self.realm(realm)
            .is_some_and(|r| std::mem::take(&mut r.st.borrow_mut().frames_changed))
    }

    /// The elements that listen for a press and for `drop` (script listeners and handlers).
    pub fn listening(&self, realm: usize) -> Listening {
        let Some(r) = self.realm(realm) else {
            return Listening::default();
        };
        let st = r.st.borrow();
        let listeners = st
            .listeners
            .iter()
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
                _ => {}
            }
        }
        for nodes in [&mut out.presses, &mut out.drops] {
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

fn run_timer(cx: &mut Cx<'_, '_, '_>, t: &Timer) {
    let f = cx.local(&t.cb);
    if f.is_undefined() {
        crate::dom::animations::fire(cx, t.id);
    } else if f.is_function() {
        // A timer runs in the world that set it (`this` is that world's window).
        let world = cx.world_of(&t.cb);
        cx.in_world(world, |cx| {
            let global = cx.scope.get_current_context().global(cx.scope);
            let args: Vec<v8::Local<v8::Value>> = if t.idle {
                let d = crate::dom::platform::idle_deadline(cx);
                vec![cx.wrap(d).into()]
            } else if t.frame {
                let now = {
                    let sh = cx.realm.shared.borrow();
                    sh.now - sh.origin
                };
                vec![v8::Number::new(cx.scope, now).into()]
            } else {
                t.args.iter().map(|a| cx.local(a)).collect()
            };
            let _ = cx.invoke(&t.cb, global.into(), &args);
        });
    } else if f.is_string() {
        // `setTimeout("code", …)`: compile and run as a script.
        let code = cv::string(cx, f).unwrap_or_default();
        let scope = &mut *cx.scope;
        v8::tc_scope!(let tc, scope);
        if let Some(src) = v8::String::new(tc, &code) {
            let ok = v8::Script::compile(tc, src, None)
                .and_then(|s| s.run(tc))
                .is_some();
            if !ok
                && !tc.is_execution_terminating()
                && let Some(ex) = tc.exception()
            {
                let msg = tc.message();
                let err = page_error(tc, ex, msg);
                cx.realm.shared.borrow_mut().errors.push(err);
            }
        }
    }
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
                    cx.realm.shared.borrow_mut().errors.push(err);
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

/// A page error from an uncaught V8 exception and its message; the exception is also kept
/// for the `error` event at the realm's window.
pub fn page_error(
    scope: &v8::PinScope<'_, '_>,
    ex: v8::Local<'_, v8::Value>,
    msg: Option<v8::Local<'_, v8::Message>>,
) -> PageError {
    handler_error(scope, ex, msg, None)
}

/// Attach the same identity to both copies so a cancelled error event removes the right error.
pub(crate) fn handler_error(
    scope: &v8::PinScope<'_, '_>,
    ex: v8::Local<'_, v8::Value>,
    msg: Option<v8::Local<'_, v8::Message>>,
    inline_node: Option<NodeId>,
) -> PageError {
    let mut err = describe(scope, ex, msg);
    err.inline_node = inline_node;
    let context = scope.get_current_context();
    let entry = (
        v8::Global::new(scope, context),
        v8::Global::new(scope, ex),
        err.clone(),
    );
    THROWN.with(|t| {
        let mut t = t.borrow_mut();
        if t.len() < 1000 {
            t.push(entry);
        }
    });
    err
}

/// A page error from a V8 exception and its message.
fn describe(
    scope: &v8::PinScope<'_, '_>,
    ex: v8::Local<'_, v8::Value>,
    msg: Option<v8::Local<'_, v8::Message>>,
) -> PageError {
    let mut text = msg
        .map(|m| m.get(scope).to_rust_string_lossy(scope))
        .unwrap_or_else(|| ex.to_rust_string_lossy(scope));
    // A thrown platform object (a `DOMException`) has no message of V8's: "Uncaught
    // DOMException: …", as browsers say.
    if text.trim_end() == "Uncaught"
        && let Ok(o) = v8::Local::<v8::Object>::try_from(ex)
    {
        let read = |k: &str| {
            let key = v8::String::new(scope, k)?;
            let v = o.get(scope, key.into())?;
            (!v.is_undefined()).then(|| v.to_rust_string_lossy(scope))
        };
        if let Some(m) = read("message") {
            let name = read("name").unwrap_or_else(|| "Error".into());
            text = format!("Uncaught {name}: {m}");
        }
    }
    let source = msg
        .and_then(|m| m.get_script_resource_name(scope))
        .map(|n| n.to_rust_string_lossy(scope))
        .unwrap_or_default();
    let line = msg.and_then(|m| m.get_line_number(scope)).unwrap_or(0);
    // V8 reports "no column" (an error raised natively) as -1, which arrives as `usize::MAX`:
    // it wraps to 0, "unknown".
    let column = msg.map_or(0, |m| m.get_start_column().wrapping_add(1));
    PageError {
        kind: PageErrorKind::Exception,
        inline_node: None,
        message: text,
        source,
        line: u32::try_from(line).unwrap_or(0),
        column: u32::try_from(column).unwrap_or(0),
    }
}

/// Notifies mutation observers until no callback queues more records (bounded), with a
/// microtask checkpoint after each round.
fn notify_observers(cx: &mut Cx<'_, '_, '_>) {
    notify(cx, false);
}

/// [`notify_observers`]; `render_now`: also the rendering update left for the frame's end.
fn notify(cx: &mut Cx<'_, '_, '_>, render_now: bool) {
    crate::dom::sheets::sync(cx);
    let render = crate::dom::intersection::rendering(cx, render_now);
    let mut resize_pass = 0;
    for _ in 0..100 {
        let mutations = crate::dom::observers::deliver(cx);
        // HTML's rendering update order: scroll events, then intersection observations.
        let slots = crate::dom::shadow::deliver_slotchange(cx);
        if render {
            cx.realm.measure_frames(false);
        }
        let window = crate::frames::deliver_resize(cx);
        let scrolled = crate::dom::scroll::deliver(cx);
        crate::dom::animations::deliver(cx, render);
        let intersections = crate::dom::intersection::deliver(cx, render);
        let media = crate::dom::platform::deliver_media(cx);
        let resized = crate::dom::platform::deliver_resize(cx, resize_pass, render);
        let timed = crate::dom::timing::deliver(cx);
        let frames = crate::frames::deliver_blank_frames(cx);
        let errors = crate::dom::deliver_page_errors(cx);
        let selected = crate::dom::selecting::deliver(cx);
        if matches!(resized, Ok(true)) {
            resize_pass += 1;
        }
        let ran = matches!(mutations, Ok(true))
            || matches!(slots, Ok(true))
            || matches!(scrolled, Ok(true))
            || matches!(intersections, Ok(true))
            || matches!(media, Ok(true))
            || matches!(timed, Ok(true))
            || matches!(errors, Ok(true))
            || frames
            || window
            || matches!(selected, Ok(true))
            || matches!(resized, Ok(true));
        if !ran || cx.scope.is_execution_terminating() {
            break;
        }
        cx.scope.perform_microtask_checkpoint();
    }
    // This frame's rendering update ran: later tasks in the frame leave theirs due.
    if render {
        crate::dom::intersection::rendered(cx);
    }
}

/// A context for `realm` in `world`, with the window's interfaces, the extras and the clock
/// and RNG prelude, and its registry key. `token` is the engine's security token for main
/// worlds (made on first use).
pub(crate) fn build_context(
    hs: &mut v8::PinScope<'_, '_, ()>,
    templates: &[v8::Global<v8::FunctionTemplate>],
    token: &mut Option<v8::Global<v8::Value>>,
    realm: &Rc<Realm>,
    world: u32,
    before: Option<&Rc<Realm>>,
) -> (v8::Global<v8::Context>, v8::Global<v8::Context>, u32) {
    let worker = realm.worker.is_some();
    // `navigator.userAgentData` is [SecureContext], and exists only where the profile has
    // client hints.
    let (secure, ua_data) = {
        let st = realm.st.borrow();
        let secure = pageon_net::site::trustworthy(&st.client.url);
        (secure, secure && st.navigator.ua_data.is_some())
    };
    // The window object of the document whose place this one takes.
    let window: Option<v8::Local<'_, v8::Value>> = before.and_then(|r| {
        let old = v8::Local::new(hs, &r.worlds.borrow().first()?.context);
        let window = {
            let scope = &mut v8::ContextScope::new(hs, old);
            v8::Global::new(scope, old.global(scope))
        };
        old.detach_global();
        Some(v8::Local::new(hs, &window).into())
    });
    // A document's main world starts from the startup snapshot when the isolate has one: the
    // interfaces, the host seam and the prelude are already in it.
    let snapped = !worker && world == 0 && hs.get_slot::<FromSnapshot>().is_some();
    let context = if snapped {
        let options = v8::ContextOptions {
            global_object: window,
            ..Default::default()
        };
        v8::Context::from_snapshot(hs, WINDOW_CONTEXT, options)
    } else {
        None
    };
    let (context, filled) = match context {
        Some(c) => (c, true),
        None => {
            let global_iface = if worker {
                crate::generated::Iface::DedicatedWorkerGlobalScope
            } else {
                crate::generated::Iface::Window
            };
            let template = v8::Local::new(hs, &templates[global_iface as usize]);
            let global_template = template.instance_template(hs);
            let c = v8::Context::new(
                hs,
                v8::ContextOptions {
                    global_template: Some(global_template),
                    global_object: window,
                    ..Default::default()
                },
            );
            (c, false)
        }
    };
    let scope = &mut v8::ContextScope::new(hs, context);
    // The documents of an engine share an origin, so their main worlds share a security
    // token and reach each other's windows; isolated worlds keep their own.
    // A worker shares nothing with the documents: a token of its own.
    if worker {
        let t: v8::Local<'_, v8::Value> = v8::Object::new(scope).into();
        context.set_security_token(t);
    } else if world == 0 {
        let token = match &*token {
            Some(t) => v8::Local::new(scope, t),
            None => {
                let t: v8::Local<'_, v8::Value> = v8::Object::new(scope).into();
                *token = Some(v8::Global::new(scope, t));
                t
            }
        };
        context.set_security_token(token);
    }
    let global = context.global(scope);
    let key = crate::realm::register(scope, global, realm.clone(), world);
    if !filled {
        if worker {
            crate::generated::expose_worker(scope, global, templates);
            crate::cv::expose(
                scope,
                global,
                &templates[crate::generated::Iface::DedicatedWorkerGlobalScope as usize],
                "DedicatedWorkerGlobalScope",
            );
            // No nested workers.
            if let Some(k) = v8::String::new(scope, "Worker") {
                let _ = global.delete(scope, k.into());
            }
        } else {
            fill_window(scope, global, templates);
        }
    }
    if !ua_data {
        hide(scope, global, "Navigator", "userAgentData");
    }
    // WebMCP (`document.modelContext`, `window.toolManager` and its interfaces) and
    // `crypto.randomUUID` are [SecureContext].
    if !secure {
        hide(scope, global, "Document", "modelContext");
        hide(scope, global, "Crypto", "randomUUID");
        hide(scope, global, "Crypto", "subtle");
        hide(scope, global, "Navigator", "credentials");
        for name in [
            "toolManager",
            "ModelContext",
            "ToolManager",
            "Tool",
            "ToolActivatedEvent",
            "ToolCancelEvent",
            "Credential",
            "CredentialsContainer",
            "PublicKeyCredential",
            "AuthenticatorResponse",
            "AuthenticatorAttestationResponse",
            "AuthenticatorAssertionResponse",
        ] {
            if let Some(k) = v8::String::new(scope, name) {
                let _ = global.delete(scope, k.into());
            }
        }
    }
    if !filled {
        fill_seam(scope, global);
    }
    add_wasm_streaming(scope, global);
    add_temporal_now(scope, global);
    // Two handles, made while the isolate is locked: the engine's and the realm's.
    (
        v8::Global::new(scope, context),
        v8::Global::new(scope, context),
        key,
    )
}

/// Marks an isolate created from the startup snapshot.
pub(crate) struct FromSnapshot;

/// The snapshot's index of the filled Window context.
pub(crate) const WINDOW_CONTEXT: usize = 0;

/// Puts a window's interfaces on its global: the part of a document's context that holds no
/// per-realm state, so the startup snapshot can hold it.
pub(crate) fn fill_window(
    scope: &mut v8::PinScope<'_, '_>,
    global: v8::Local<'_, v8::Object>,
    templates: &[v8::Global<v8::FunctionTemplate>],
) {
    crate::generated::expose(scope, global, templates);
    crate::dom::window::install_extras(scope, global);
}

/// The clock and RNG seam, then the prelude that rebinds `Date` and `Math.random` to it. The
/// host functions read the realm's clock and seed when called, so the seam holds no state.
pub(crate) fn fill_seam(scope: &mut v8::PinScope<'_, '_>, global: v8::Local<'_, v8::Object>) {
    let host = v8::Object::new(scope);
    for (name, func) in [
        ("now", v8::Function::new(scope, host_now)),
        ("random", v8::Function::new(scope, host_random)),
        ("streams", v8::Function::new(scope, crate::streams::load)),
        ("idb", v8::Function::new(scope, crate::indexeddb::load)),
        ("platform", v8::Function::new(scope, platform_load)),
        ("geometry", v8::Function::new(scope, geometry_load)),
        (
            "bodies",
            v8::Function::new(scope, crate::dom::bodies::keep_helpers),
        ),
        (
            "passkey",
            v8::Function::new(scope, crate::dom::credentials::host_call),
        ),
    ] {
        if let (Some(k), Some(func)) = (v8::String::new(scope, name), func) {
            host.set(scope, k.into(), func.into());
        }
    }
    if let Some(k) = v8::String::new(scope, "__pageon") {
        global.set(scope, k.into(), host.into());
    }
    v8::tc_scope!(let tc, scope);
    if let Some(src) = v8::String::new(tc, PRELUDE) {
        let ran = v8::Script::compile(tc, src, None).and_then(|s| s.run(tc));
        debug_assert!(ran.is_some(), "the prelude must run");
    }
}

/// The host seam's callbacks, for the startup snapshot's external references.
pub(crate) fn seam_refs(out: &mut Vec<v8::ExternalReference>) {
    use v8::{ExternalReference as R, MapFnTo};
    out.extend([
        R {
            function: host_now.map_fn_to(),
        },
        R {
            function: host_random.map_fn_to(),
        },
        R {
            function: crate::streams::load.map_fn_to(),
        },
        R {
            function: crate::indexeddb::load.map_fn_to(),
        },
        R {
            function: platform_load.map_fn_to(),
        },
        R {
            function: geometry_load.map_fn_to(),
        },
        R {
            function: crate::dom::bodies::keep_helpers.map_fn_to(),
        },
        R {
            function: crate::dom::credentials::host_call.map_fn_to(),
        },
    ]);
}

/// A realm's state for a document (or a worker), before it has a context.
pub(crate) fn new_realm(
    id: usize,
    dom: Rc<RefCell<Dom>>,
    cfg: RealmConfig,
    templates: Rc<Vec<v8::Global<v8::FunctionTemplate>>>,
    shared: Rc<RefCell<Shared>>,
    worker: Option<crate::dom::workers::Link>,
) -> Rc<Realm> {
    Rc::new(Realm {
        id,
        dom,
        st: RefCell::new(State {
            url: cfg.url,
            origin: cfg.origin,
            wrappers: Default::default(),
            slab: Vec::new(),
            image_sizes: Default::default(),
            same: Default::default(),
            window_same: Default::default(),
            event: None,
            notifications_denied: false,
            listeners: Default::default(),
            animations: Default::default(),
            handlers: Default::default(),
            current_script: None,
            written: None,
            ready_state: "loading",
            milestones: Default::default(),
            mutations: 0,
            collections: std::collections::HashMap::new(),
            form_names: None,
            layout: None,
            viewport: cfg.viewport,
            screen: cfg.viewport,
            window_seen: None,
            frames_measured: None,
            stylesheets: cfg.stylesheets,
            modals: Vec::new(),
            navigator: cfg.navigator,
            frames_changed: false,
            layouts: 0,
            reshaped: 0,
            started_scripts: Default::default(),
            force_async: Default::default(),
            inserted_scripts: Vec::new(),
            reporting: false,
            rejected: Vec::new(),
            dialog_return: Default::default(),
            media: Default::default(),
            output_defaults: Default::default(),
            window_name: String::new(),
            canvases: Default::default(),
            tools: Vec::new(),
            webmcp: Default::default(),
            declared: Vec::new(),
            agent_submit: false,
            agent_response: None,
            client: cfg.client,
            net: cfg.net,
            navigation: None,
            dialogs: Vec::new(),
            opener: None,
            popups: Vec::new(),
            blocked: Vec::new(),
            inline: None,
            sheets: Default::default(),
            refused: Default::default(),
            files: Default::default(),
            chooser: None,
            dialogs_more: 0,
            popups_more: 0,
            requests_made: 0,
            modules_loaded: 0,
            pressed: None,
            mods: Default::default(),
            timing: Vec::new(),
            perf_observers: Vec::new(),
            iterators: Vec::new(),
            sel_obj: None,
            control_sel: Vec::new(),
            vault_values: Vec::new(),
            button: Default::default(),
            click_count: 0,
            drag: None,
            accept_dialogs: cfg.accept_dialogs,
            dialog_answer: None,
            observers: Vec::new(),
            observed: None,
            observers_told: false,
            intersections: Vec::new(),
            scroll: crate::dom::scroll::ScrollState::default(),
            custom: crate::dom::custom_elements::Registry::default(),
            slots: std::collections::HashMap::new(),
            slots_checked: None,
            focus_seq: 0,
            modules: Vec::new(),
            import_map: Default::default(),
            history: Default::default(),
            media_lists: Vec::new(),
            media_viewport: None,
            resize_observers: Vec::new(),
            resize_seen: None,
            styler: None,
            crypto: crate::dom::platform::CryptoStream::new(cfg.crypto_key),
            frame: None,
            remote: Default::default(),
            closed: false,
            imports: Default::default(),
        }),
        templates,
        shared,
        worlds: RefCell::new(Vec::new()),
        worker,
        causes: RefCell::new(Vec::new()),
        last_cause: std::cell::Cell::new(0),
    })
}

fn host_now(
    scope: &mut v8::PinScope,
    _args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if let Some((r, _)) = crate::realm::current(scope) {
        rv.set_double(r.shared.borrow_mut().read_clock());
    }
}

fn host_random(
    scope: &mut v8::PinScope,
    _args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if let Some((r, _)) = crate::realm::current(scope) {
        rv.set_double(r.shared.borrow_mut().random());
    }
}

/// Removes `member` from `iface.prototype`: a member this realm does not expose (exposure is
/// decided per realm, like [SecureContext]).
fn hide(
    scope: &mut v8::PinScope<'_, '_>,
    global: v8::Local<'_, v8::Object>,
    iface: &str,
    member: &str,
) {
    let (Some(i), Some(p), Some(m)) = (
        v8::String::new(scope, iface),
        v8::String::new(scope, "prototype"),
        v8::String::new(scope, member),
    ) else {
        return;
    };
    let proto = global
        .get(scope, i.into())
        .and_then(|c| c.to_object(scope))
        .and_then(|c| c.get(scope, p.into()))
        .and_then(|p| p.to_object(scope));
    if let Some(proto) = proto {
        let _ = proto.delete(scope, m.into());
    }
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
