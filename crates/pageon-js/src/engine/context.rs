//! The contexts of a realm: its globals, its templates and what is loaded on first use.

use super::*;

/// The value of a script of pageon's own, in the current context.
pub(crate) fn evaluate<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    source: &str,
) -> Option<v8::Local<'s, v8::Value>> {
    let source = v8::String::new(scope, source)?;
    v8::tc_scope!(let tc, scope);
    v8::Script::compile(tc, source, None)?.run(tc)
}

/// Platform APIs written as script on the virtual clock (Web Animations, the scheduler,
/// `sendBeacon`): a function of the page's original `fetch`, evaluated on first use.
pub(super) const PLATFORM: &str = include_str!("../platform.js");

/// `host.platform()`: evaluates [`PLATFORM`] in the current context and returns the function.
pub(super) fn platform_load(
    scope: &mut v8::PinScope,
    _args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if let Some(v) = evaluate(scope, PLATFORM) {
        rv.set(v);
    }
}

/// Geometry Interfaces (`DOMMatrix`, `DOMPoint`, `DOMQuad`), evaluated on first use.
pub(super) const GEOMETRY: &str = include_str!("../geometry.js");

/// `host.geometry()`: evaluates [`GEOMETRY`] in the current context and returns its classes.
pub(super) fn geometry_load(
    scope: &mut v8::PinScope,
    _args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if let Some(v) = evaluate(scope, GEOMETRY) {
        rv.set(v);
    }
}

/// `WebAssembly.compileStreaming` and `instantiateStreaming`: from a response, compiled once it
/// is whole.
pub(super) const STREAMING: &str = r#"(async (instantiate, source, imports) => {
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
pub(super) fn wasm_streaming(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let f = evaluate(scope, STREAMING).and_then(|f| f.try_cast::<v8::Function>().ok());
    if let Some(f) = f {
        let this = v8::undefined(scope).into();
        let args = [args.data(), args.get(0), args.get(1)];
        if let Some(v) = f.call(scope, this, &args) {
            rv.set(v);
        }
    }
}

/// `Temporal.Now`'s functions (the first argument names one) at a time in milliseconds.
pub(super) const TEMPORAL_NOW: &str = r"(name, ms, zone = Temporal.Now.timeZoneId()) => {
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
pub(super) fn temporal_now(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let Some((realm, _)) = crate::realm::current(scope) else {
        return;
    };
    let ms = realm.shared.borrow_mut().read_clock().floor();
    let f = evaluate(scope, TEMPORAL_NOW).and_then(|f| f.try_cast::<v8::Function>().ok());
    if let Some(f) = f {
        let this = v8::undefined(scope).into();
        let args = [args.data(), v8::Number::new(scope, ms).into(), args.get(0)];
        if let Some(v) = f.call(scope, this, &args) {
            rv.set(v);
        }
    }
}

/// Puts a context's `Temporal.Now` on the page's clock. V8 adds `Temporal`, as `WebAssembly`,
/// to a context made from the startup snapshot, so this cannot be in the snapshot.
pub(super) fn add_temporal_now(scope: &mut v8::PinScope, global: v8::Local<v8::Object>) {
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
pub(super) fn add_wasm_streaming(scope: &mut v8::PinScope, global: v8::Local<v8::Object>) {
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

pub(super) const PRELUDE: &str = include_str!("prelude.js");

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
    // Asks the document's policies (`policy::strings_hook`); isolated worlds are the client's.
    if world == 0 {
        context.set_allow_generation_from_strings(false);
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
    // The prelude's own [SecureContext] interfaces.
    if !secure {
        let navigator = if worker {
            "WorkerNavigator"
        } else {
            "Navigator"
        };
        hide(scope, global, navigator, "locks");
        hide(scope, global, navigator, "storage");
        if !worker {
            hide(scope, global, navigator, "serviceWorker");
        }
        for name in [
            "caches",
            "Cache",
            "CacheStorage",
            "ServiceWorker",
            "ServiceWorkerContainer",
            "ServiceWorkerRegistration",
            "PushManager",
            "SyncManager",
            "PeriodicSyncManager",
            "ClipboardItem",
            "Lock",
            "LockManager",
            "StorageManager",
            "CookieStore",
            "CookieChangeEvent",
            "cookieStore",
        ] {
            if let Some(k) = v8::String::new(scope, name) {
                let _ = global.delete(scope, k.into());
            }
        }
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
}

/// The clock and RNG seam, then the prelude that rebinds `Date` and `Math.random` to it. The
/// host functions read the realm's clock and seed when called, so the seam holds no state.
pub(crate) fn fill_seam(scope: &mut v8::PinScope<'_, '_>, global: v8::Local<'_, v8::Object>) {
    let host = v8::Object::new(scope);
    for (name, func) in [
        ("now", v8::Function::new(scope, host_now)),
        ("random", v8::Function::new(scope, host_random)),
        ("streams", v8::Function::new(scope, crate::streams::load)),
        (
            "coder",
            v8::Function::new(scope, crate::dom::compression::make),
        ),
        (
            "code",
            v8::Function::new(scope, crate::dom::compression::run),
        ),
        ("idb", v8::Function::new(scope, crate::indexeddb::load)),
        ("platform", v8::Function::new(scope, platform_load)),
        ("geometry", v8::Function::new(scope, geometry_load)),
        (
            "navigation",
            v8::Function::new(scope, crate::dom::navigation::load),
        ),
        (
            "services",
            v8::Function::new(scope, crate::dom::services::load),
        ),
        (
            "workers",
            v8::Function::new(scope, crate::dom::service_workers::load),
        ),
        (
            "animated",
            v8::Function::new(scope, crate::dom::animations::animated),
        ),
        ("beacon", v8::Function::new(scope, crate::dom::net::beacon)),
        (
            "clip",
            v8::Function::new(scope, crate::dom::editing::clipboard::host_call),
        ),
        (
            "helpers",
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
            function: crate::dom::compression::make.map_fn_to(),
        },
        R {
            function: crate::dom::compression::run.map_fn_to(),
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
            function: crate::dom::navigation::load.map_fn_to(),
        },
        R {
            function: crate::dom::services::load.map_fn_to(),
        },
        R {
            function: crate::dom::service_workers::load.map_fn_to(),
        },
        R {
            function: crate::dom::animations::animated.map_fn_to(),
        },
        R {
            function: crate::dom::net::beacon.map_fn_to(),
        },
        R {
            function: crate::dom::editing::clipboard::host_call.map_fn_to(),
        },
        R {
            function: crate::dom::bodies::keep_helpers.map_fn_to(),
        },
        R {
            function: crate::dom::credentials::host_call.map_fn_to(),
        },
    ]);
}

/// The least time a document took to arrive (ms): scripts take a time of 0 for "not yet".
const AT_LEAST: f64 = 1.0;

/// A realm's state for a document (or a worker), before it has a context.
pub(crate) fn new_realm(
    id: usize,
    dom: Rc<RefCell<Dom>>,
    cfg: RealmConfig,
    templates: Rc<Vec<v8::Global<v8::FunctionTemplate>>>,
    shared: Rc<RefCell<Shared>>,
    worker: Option<crate::dom::workers::Link>,
) -> Rc<Realm> {
    // The time of a worker begins as it is made.
    let ago = if worker.is_some() { 0.0 } else { AT_LEAST };
    let origin = shared.borrow().now - ago;
    Rc::new(Realm {
        id,
        dom,
        origin: std::cell::Cell::new(origin),
        arrival: std::cell::Cell::new(ago),
        st: RefCell::new(State {
            history: crate::dom::session::HistoryState::new(id, cfg.url.clone()),
            url: cfg.url,
            origin: cfg.origin,
            wrappers: Default::default(),
            left: Default::default(),
            twins: Default::default(),
            slab: Vec::new(),
            free: Vec::new(),
            loose: Vec::new(),
            listing: Vec::new(),
            shown: false,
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
            writes: Default::default(),
            last_written: None,
            by_parser: Default::default(),
            ready_state: "loading",
            milestones: Default::default(),
            mutations: 0,
            focus_seen: 0,
            collections: std::collections::HashMap::new(),
            form_names: None,
            layout: None,
            viewport: cfg.viewport,
            screen: cfg.viewport,
            window_seen: None,
            frames_measured: None,
            stylesheets: cfg.stylesheets,
            modals: Vec::new(),
            referred: Default::default(),
            dialog_from: Default::default(),
            capture: Default::default(),
            over: None,
            navigator: cfg.navigator,
            layouts: 0,
            reshaped: 0,
            started_scripts: Default::default(),
            images: Default::default(),
            autofocus: Default::default(),
            coders: Default::default(),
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
            client_code: false,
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
            idb: None,
            service: None,
            service_news: None,
            modules_loaded: 0,
            pressed: None,
            mods: Default::default(),
            timing: Vec::new(),
            perf_observers: Vec::new(),
            iterators: Vec::new(),
            sel_obj: None,
            column: None,
            control_sel: Vec::new(),
            edits: Default::default(),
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
            navigation_script: None,
            planned: None,
            by_user: false,
            media_lists: Vec::new(),
            media_viewport: None,
            resize_observers: Vec::new(),
            resize_seen: None,
            styler: None,
            crypto: crate::dom::platform::CryptoStream::new(cfg.crypto_key),
            frame: None,
            cookies_seen: None,
            news: None,
            remote: Default::default(),
            closed: false,
            leaving: false,
            beacon: false,
            hidden: false,
        }),
        templates,
        shared,
        worlds: RefCell::new(Vec::new()),
        worker,
        causes: RefCell::new(Vec::new()),
        last_cause: std::cell::Cell::new(0),
    })
}

pub(super) fn host_now(
    scope: &mut v8::PinScope,
    _args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if let Some((r, _)) = crate::realm::current(scope) {
        rv.set_double(r.shared.borrow_mut().read_clock());
    }
}

pub(super) fn host_random(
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
pub(super) fn hide(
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
