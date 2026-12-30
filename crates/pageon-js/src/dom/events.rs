//! Events: targets, dispatch (capture, target, bubble), handlers and the event classes.

use std::cell::Cell;
use std::rc::Rc;

use pageon_dom::NodeId;
use pageon_net::csp::{Code, Pass};

use crate::cv::{Cx, Error, Obj, OrBool, R, Value};
use crate::generated::{
    AddEventListenerOptions, CustomEventInit, EventInit, EventListenerOptions, FocusEventInit,
    Iface, KeyboardEventInit, MouseEventInit, PromiseRejectionEventInit, SubmitEventInit,
    ToggleEventInit, UIEventInit, WheelEventInit,
};
use crate::realm::{EventData, InputData, Listener, Pointer, Slot, Target};

pub(super) fn ev<T>(cx: &Cx<'_, '_, '_>, this: Obj, f: impl FnOnce(&EventData) -> T) -> R<T> {
    let id = this.slab()?;
    match cx.realm.st.borrow().slot(id) {
        Some(Slot::Event(e)) => Ok(f(e)),
        _ => Err(Error::Type("Illegal invocation".into())),
    }
}

fn ev_mut<T>(cx: &Cx<'_, '_, '_>, this: Obj, f: impl FnOnce(&mut EventData) -> T) -> R<T> {
    let id = this.slab()?;
    match cx.realm.st.borrow_mut().slot_mut(id) {
        Some(Slot::Event(e)) => Ok(f(e)),
        _ => Err(Error::Type("Illegal invocation".into())),
    }
}

fn target_obj(t: Target) -> Obj {
    match t {
        Target::Window => Obj::Window,
        Target::Node(n) => Obj::Node(n),
        Target::Object(i) => Obj::Slab(i),
    }
}

/// The time since the navigation to the document began (ms).
pub(crate) fn now(cx: &Cx<'_, '_, '_>) -> f64 {
    cx.realm.shared.borrow().now - cx.realm.origin.get()
}

pub(super) fn base(cx: &Cx<'_, '_, '_>, ty: String, init: &EventInit) -> EventData {
    EventData {
        ty,
        bubbles: init.bubbles,
        cancelable: init.cancelable,
        composed: init.composed,
        initialized: true,
        time: now(cx),
        ..EventData::default()
    }
}

fn related(o: Option<Obj>) -> Option<Target> {
    match o {
        Some(Obj::Window) => Some(Target::Window),
        Some(Obj::Node(n)) => Some(Target::Node(n)),
        _ => None,
    }
}

/// `EventTarget`.
pub mod event_target {
    use super::*;

    pub fn constructor(cx: &mut Cx<'_, '_, '_>) -> R<Obj> {
        Ok(cx.alloc(Iface::EventTarget, Slot::Target))
    }

    fn target(this: Obj) -> R<Target> {
        Ok(match this {
            Obj::Window => Target::Window,
            Obj::Node(n) => Target::Node(n),
            Obj::Slab(i) => Target::Object(i),
            Obj::Frame(..) | Obj::Foreign(..) | Obj::Away(..) => {
                return Err(Error::dom("NotSupportedError", crate::cv::FOREIGN));
            }
        })
    }

    pub fn add_event_listener(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        ty: String,
        cb: Option<Value>,
        options: OrBool<AddEventListenerOptions>,
    ) -> R<()> {
        let Some(cb) = cb else { return Ok(()) };
        let t = target(this)?;
        let (capture, once, passive, signal) = match options {
            OrBool::Bool(b) => (b, false, None, None),
            OrBool::Dict(d) => (d.capture, d.once, d.passive, d.signal),
        };
        if let Some(s) = signal
            && crate::dom::abort_signal::get_aborted(cx, s)?
        {
            return Ok(());
        }
        let passive = passive.unwrap_or_else(|| passive_by_default(cx, t, &ty));
        let cb_local = cx.local(&cb);
        let mut st = cx.st();
        super::super::animations::listens(&mut st, &ty);
        let heard = ty == "storage";
        let list = st.listeners.entry(t).or_default();
        let exists = list.iter().any(|l| {
            !l.removed.get() && l.handler.is_none() && l.ty == ty && l.capture == capture && {
                let other = v8::Local::new(&*cx.scope, &l.cb);
                other.strict_equals(cb_local)
            }
        });
        if exists {
            return Ok(());
        }
        let removed = Rc::new(Cell::new(false));
        list.push(Listener {
            ty,
            cb,
            capture,
            once,
            passive,
            removed: removed.clone(),
            handler: None,
        });
        drop(st);
        if heard {
            super::super::broadcast::listens(cx, t, "storage");
        }
        match signal {
            Some(s) => crate::dom::net::follow(cx, s, t, removed),
            None => Ok(()),
        }
    }

    /// Listeners that would hold up scrolling are passive where a page puts them on all of
    /// it (DOM's default passive value).
    fn passive_by_default(cx: &Cx<'_, '_, '_>, t: Target, ty: &str) -> bool {
        matches!(ty, "touchstart" | "touchmove" | "wheel" | "mousewheel")
            && match t {
                Target::Window => true,
                Target::Node(n) => {
                    let dom = cx.dom();
                    n == dom.root() || dom.parent(n) == Some(dom.root()) || body_of(cx) == Some(n)
                }
                Target::Object(_) => false,
            }
    }

    pub fn remove_event_listener(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        ty: String,
        cb: Option<Value>,
        options: OrBool<EventListenerOptions>,
    ) -> R<()> {
        let Some(cb) = cb else { return Ok(()) };
        let t = target(this)?;
        let capture = match options {
            OrBool::Bool(b) => b,
            OrBool::Dict(d) => d.capture,
        };
        let cb_local = cx.local(&cb);
        let mut st = cx.st();
        if let Some(list) = st.listeners.get_mut(&t) {
            list.retain(|l| {
                let same = l.handler.is_none() && l.ty == ty && l.capture == capture && {
                    let other = v8::Local::new(&*cx.scope, &l.cb);
                    other.strict_equals(cb_local)
                };
                if same {
                    l.removed.set(true);
                }
                !same
            });
        }
        Ok(())
    }

    pub fn dispatch_event(cx: &mut Cx<'_, '_, '_>, this: Obj, event: Obj) -> R<bool> {
        let t = target(this)?;
        let event = crate::dom::adopt::event(cx, event)?;
        let (dispatching, initialized) = ev(cx, event, |e| (e.dispatching, e.initialized))?;
        if dispatching || !initialized {
            return Err(Error::dom(
                "InvalidStateError",
                "The event is already being dispatched or was not initialized.",
            ));
        }
        ev_mut(cx, event, |e| e.trusted = false)?;
        dispatch(cx, t, event)
    }

    /// The event path (DOM §2.9), innermost first, each with whether the event is at its target
    /// there: from a node to its slot or parent, from a shadow root to its host when the event
    /// is composed, and from the document to the window (except for `load`). At a host the
    /// event has the host as its target; it ends where that is its related target too, as
    /// focus that moves within one shadow tree is nobody's business outside.
    fn path(
        cx: &Cx<'_, '_, '_>,
        t: Target,
        ty: &str,
        composed: bool,
        related: Option<Target>,
    ) -> Vec<(Target, bool)> {
        let mut out = vec![(t, true)];
        let Target::Node(n) = t else { return out };
        let dom = cx.dom();
        let mut target = n;
        let mut cur = n;
        loop {
            let slot = dom.assigned_slot(cur);
            let Some(next) = slot.or_else(|| dom.parent(cur)) else {
                let Some(host) = dom.host(cur).filter(|_| composed) else {
                    break;
                };
                // Leaving the shadow tree the target is in: the host stands for it.
                let at = dom.root_of(target) == cur;
                if at {
                    if let Some(Target::Node(r)) = related
                        && crate::dom::shadow::retarget(&dom, r, host) == host
                    {
                        break;
                    }
                    target = host;
                }
                out.push((Target::Node(host), at));
                cur = host;
                continue;
            };
            out.push((Target::Node(next), false));
            cur = next;
        }
        if cur == dom.root() && ty != "load" {
            out.push((Target::Window, false));
        }
        out
    }

    /// Marks an event that script of the engine made as the engine's.
    pub(crate) fn trust(cx: &Cx<'_, '_, '_>, event: Obj) -> R<()> {
        ev_mut(cx, event, |e| e.trusted = true)
    }

    /// Whether `stopImmediatePropagation()` ran.
    pub(crate) fn stopped(cx: &Cx<'_, '_, '_>, event: Obj) -> R<bool> {
        ev(cx, event, |e| e.stop_immediate)
    }

    /// Dispatches `event` at `t`; returns `false` if it was canceled.
    pub fn dispatch(cx: &mut Cx<'_, '_, '_>, t: Target, event: Obj) -> R<bool> {
        let (ty, bubbles, composed, related) = ev(cx, event, |e| {
            (e.ty.clone(), e.bubbles, e.composed, e.related)
        })?;
        let path = path(cx, t, &ty, composed, related);
        // A click acts through the first element of the path that has an activation behaviour,
        // whoever dispatched it.
        let click = ty == "click" && is_mouse(cx, event);
        let active = path
            .iter()
            .enumerate()
            .filter(|(i, (_, at))| click && (*i == 0 || *at || bubbles))
            .find_map(|(_, (t, _))| match t {
                Target::Node(n) if crate::dom::input::activates(cx, *n) => Some(*n),
                _ => None,
            });
        let toggled = active.and_then(|n| crate::dom::input::toggle(cx, n));
        ev_mut(cx, event, |e| {
            e.dispatching = true;
            e.target = Some(t);
            e.path = path.iter().map(|(t, _)| *t).collect();
        })?;
        // What is in a shadow tree is not told once the event is over.
        let secret = {
            let dom = cx.dom();
            let last = path.iter().rev().find(|(_, at)| *at).map(|(t, _)| *t);
            dom.has_shadow()
                && [last, related]
                    .into_iter()
                    .flatten()
                    .any(|t| matches!(t, Target::Node(n) if dom.host(dom.root_of(n)).is_some()))
        };
        let capture = path.iter().rev().map(|&(t, at)| (t, at, true));
        let bubble = path
            .iter()
            .filter(|(_, at)| *at || bubbles)
            .map(|&(t, at)| (t, at, false));
        let mut result = Ok(());
        for (cur, at, capture) in capture.chain(bubble) {
            // Stopped before the dispatch counts too.
            if ev(cx, event, |e| e.stop)? {
                break;
            }
            let phase = match (at, capture) {
                (true, _) => 2,
                (false, true) => 1,
                (false, false) => 3,
            };
            let before = cx.st().event;
            // `window.event` does not show what happens in a shadow tree.
            let hidden = matches!(cur, Target::Node(n) if {
                let dom = cx.dom();
                dom.has_shadow() && dom.host(dom.root_of(n)).is_some()
            });
            if !hidden {
                cx.st().event = Some(event);
            }
            result = invoke(cx, cur, event, &ty, phase, capture);
            cx.st().event = before;
            if result.is_err() {
                break;
            }
        }
        ev_mut(cx, event, |e| {
            e.dispatching = false;
            e.stop = false;
            e.stop_immediate = false;
            e.phase = 0;
            e.current = None;
            if secret {
                e.target = None;
                e.related = None;
            }
        })?;
        result?;
        let canceled = |cx: &Cx<'_, '_, '_>| ev(cx, event, |e| e.canceled);
        match (active, canceled(cx)?) {
            (Some(n), false) => {
                let user = ev(cx, event, |e| e.trusted)?;
                let before = std::mem::replace(&mut cx.st().by_user, user);
                let done = crate::dom::input::activate(cx, t, n, toggled);
                cx.st().by_user = before;
                done?;
            }
            (_, true) => {
                if let Some(toggled) = toggled {
                    toggled.undo(cx);
                }
            }
            _ => {}
        }
        Ok(!canceled(cx)?)
    }

    pub(super) fn is_mouse(cx: &Cx<'_, '_, '_>, event: Obj) -> bool {
        ev_iface(cx, event).is_some_and(|i| i.is_a(Iface::MouseEvent))
    }

    fn ev_iface(cx: &Cx<'_, '_, '_>, event: Obj) -> Option<Iface> {
        let st = cx.st();
        let id = event.slab().ok()?;
        st.slab.get(id as usize).map(|e| e.iface)
    }

    fn invoke(
        cx: &mut Cx<'_, '_, '_>,
        cur: Target,
        event: Obj,
        ty: &str,
        phase: u16,
        capture: bool,
    ) -> R<()> {
        ev_mut(cx, event, |e| {
            e.phase = phase;
            e.current = Some(cur);
        })?;
        let listeners: Vec<Listener> = cx
            .st()
            .listeners
            .get(&cur)
            .map(|l| {
                l.iter()
                    .filter(|l| l.ty == ty && l.capture == capture)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        // Event handlers run in the place they were first set; one without a place (a content
        // attribute, `onclick="…"`, set as the page parsed) runs before the listeners.
        if !capture {
            let worlds = u32::try_from(cx.realm.worlds.borrow().len()).unwrap_or(1);
            for w in 0..worlds.max(1) {
                if listeners.iter().any(|l| l.handler == Some(w)) {
                    continue;
                }
                cx.in_world(w, |cx| handler(cx, cur, event, ty))?;
                crate::cv::clean_up(cx);
                if ev(cx, event, |e| e.stop_immediate)? {
                    return Ok(());
                }
            }
        }
        for l in listeners {
            // A listener may remove another, or the frame that this document is in.
            if l.removed.get() || !crate::frames::active(&cx.realm) {
                continue;
            }
            if let Some(w) = l.handler {
                cx.in_world(w, |cx| handler(cx, cur, event, ty))?;
            } else {
                if l.once {
                    l.removed.set(true);
                    if let Some(list) = cx.st().listeners.get_mut(&cur) {
                        list.retain(|x| !x.removed.get());
                    }
                }
                ev_mut(cx, event, |e| e.passive = l.passive)?;
                // Each listener runs in its own world, with that world's wrappers of the
                // target and the event.
                let world = cx.world_of(&l.cb);
                let ran = cx.in_world(world, |cx| {
                    let this = cx.wrap(target_obj(cur));
                    let ev_js = cx.wrap(event);
                    cx.invoke(&l.cb, this.into(), &[ev_js.into()])
                });
                ev_mut(cx, event, |e| e.passive = false)?;
                ran?;
            }
            crate::cv::clean_up(cx);
            if ev(cx, event, |e| e.stop_immediate)? {
                break;
            }
        }
        Ok(())
    }

    fn body_of(cx: &Cx<'_, '_, '_>) -> Option<NodeId> {
        crate::dom::documents::html_child_of(cx, cx.dom().root(), "body")
    }

    /// Events of the window whose handlers `<body>` holds (HTML's window-reflecting body
    /// element event handler set, and `WindowEventHandlers`).
    const BODY_IS_WINDOW: [&str; 22] = [
        "afterprint",
        "beforeprint",
        "beforeunload",
        "blur",
        "error",
        "focus",
        "hashchange",
        "languagechange",
        "load",
        "message",
        "messageerror",
        "offline",
        "online",
        "pagehide",
        "pageshow",
        "popstate",
        "rejectionhandled",
        "resize",
        "scroll",
        "storage",
        "unhandledrejection",
        "unload",
    ];

    /// The target whose handler `t.on{ty}` is: the window for some of `<body>`'s.
    pub(crate) fn handler_target(cx: &Cx<'_, '_, '_>, t: Target, ty: &str) -> Target {
        match t {
            Target::Node(n)
                if BODY_IS_WINDOW.contains(&ty)
                    && cx.dom().get(n).is_some_and(|x| x.is_html("body")) =>
            {
                Target::Window
            }
            t => t,
        }
    }

    /// The element whose `on{ty}` attribute is the target's handler, and the attribute's text.
    pub(crate) fn handler_attr(
        cx: &Cx<'_, '_, '_>,
        t: Target,
        ty: &str,
    ) -> Option<(NodeId, String)> {
        // Content attributes compile in the main world only.
        if cx.world != 0 {
            return None;
        }
        let dom = cx.dom();
        let n = match t {
            Target::Node(n) => n,
            Target::Window if BODY_IS_WINDOW.contains(&ty) => body_of(cx)?,
            _ => return None,
        };
        let text = dom.get(n)?.attr(&format!("on{ty}"))?;
        Some((n, text.to_string()))
    }

    /// The target's event handler: what a script set, or the content attribute, compiled when
    /// it is first asked for and again when its text changed.
    pub(crate) fn handler_of(
        cx: &mut Cx<'_, '_, '_>,
        t: Target,
        ty: &str,
    ) -> Option<crate::realm::Handler> {
        let attr = handler_attr(cx, t, ty);
        let key = (cx.world, t, ty.to_string());
        let known = cx.st().handlers.get(&key).cloned();
        if let Some(h) = known
            && h.attr.as_ref() == attr.as_ref().map(|(_, text)| text)
        {
            return Some(h);
        }
        let Some((node, text)) = attr else {
            cx.st().handlers.remove(&key);
            return None;
        };
        if cx.st().scripting_disabled() {
            return None;
        }
        let runs = (cx.realm).may_run(Code::Handler, &text, &Pass::default());
        let h = crate::realm::Handler {
            callback: runs
                .then(|| compile_handler(cx, &text, t, ty, node))
                .flatten(),
            attr: Some(text),
            inline_node: Some(node),
        };
        cx.st().handlers.insert(key, h.clone());
        Some(h)
    }

    /// Runs the target's event handler.
    fn handler(cx: &mut Cx<'_, '_, '_>, cur: Target, event: Obj, ty: &str) -> R<()> {
        if handler_target(cx, cur, ty) != cur {
            return Ok(());
        }
        let Some(crate::realm::Handler {
            callback: Some(f),
            inline_node,
            ..
        }) = handler_of(cx, cur, ty)
        else {
            return Ok(());
        };
        let this = cx.wrap(target_obj(cur));
        // `window.onerror(message, source, lineno, colno, error)`: returning true cancels.
        let info = if ty == "error" && cur == Target::Window {
            ev(cx, event, |e| e.error.clone())?
        } else {
            None
        };
        if let Some(info) = info {
            let (message, source, line, col, error) = *info;
            let args: [v8::Local<'_, v8::Value>; 5] = [
                cx.str(&message).into(),
                cx.str(&source).into(),
                v8::Integer::new_from_unsigned(cx.scope, line).into(),
                v8::Integer::new_from_unsigned(cx.scope, col).into(),
                match &error {
                    Some(v) => cx.local(v),
                    None => v8::null(cx.scope).into(),
                },
            ];
            let r = cx.invoke(&f, this.into(), &args)?;
            if r.is_some_and(|v| cx.local(&v).is_true()) {
                ev_mut(cx, event, |e| {
                    if e.cancelable {
                        e.canceled = true;
                    }
                })?;
            }
            return Ok(());
        }
        let ev_js = cx.wrap(event);
        let r = cx.invoke_at(&f, this.into(), &[ev_js.into()], inline_node)?;
        // `onbeforeunload` asks to stay with any value it returns.
        let asks = ty == "beforeunload"
            && ev_iface(cx, event).is_some_and(|i| i.is_a(Iface::BeforeUnloadEvent));
        if let Some(v) = &r
            && asks
        {
            let v = cx.local(v);
            if !v.is_null_or_undefined() {
                let text = v.to_rust_string_lossy(cx.scope);
                ev_mut(cx, event, |e| {
                    e.canceled = true;
                    if e.warning.as_ref().is_none_or(|w| w.is_empty()) {
                        e.warning = Some(text.into());
                    }
                })?;
            }
            return Ok(());
        }
        if let Some(v) = r {
            let v = cx.local(&v);
            if v.is_false() {
                ev_mut(cx, event, |e| {
                    if e.cancelable {
                        e.canceled = true;
                    }
                })?;
            }
        }
        Ok(())
    }

    /// Compiles a content attribute: its names are looked up on the element, its form, the
    /// document, and then as in any script.
    fn compile_handler(
        cx: &mut Cx<'_, '_, '_>,
        body: &str,
        t: Target,
        ty: &str,
        node: NodeId,
    ) -> Option<Value> {
        let (tag, form, root) = {
            let dom = cx.dom();
            let tag = dom.get(node)?.local_name().unwrap_or("element").to_string();
            (tag, pageon_dom::forms::owner(&dom, node), dom.root())
        };
        let origin = format!("{} (on{ty} of {tag})", cx.st().url);
        let around: Vec<NodeId> = match t {
            Target::Node(_) => [Some(root), form, Some(node)]
                .into_iter()
                .flatten()
                .collect(),
            _ => Vec::new(),
        };
        let around: Vec<v8::Local<'_, v8::Object>> =
            around.into_iter().map(|n| cx.wrap(Obj::Node(n))).collect();
        let args: &[&str] = if t == Target::Window && ty == "error" {
            &["event", "source", "lineno", "colno", "error"]
        } else {
            &["event"]
        };
        let args: Vec<v8::Local<'_, v8::String>> = args.iter().map(|a| cx.str(a)).collect();
        let code = cx.str(body);
        let own_name = cx.str(&format!("on{ty}"));
        let origin = cx.str(&origin);
        let scope = &mut *cx.scope;
        v8::tc_scope!(let tc, scope);
        let origin = v8::ScriptOrigin::new(
            tc,
            origin.into(),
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
        let mut source = v8::script_compiler::Source::new(code, Some(&origin));
        let f = v8::script_compiler::compile_function(
            tc,
            &mut source,
            &args,
            &around,
            v8::script_compiler::CompileOptions::NoCompileOptions,
            v8::script_compiler::NoCacheReason::NoReason,
        );
        if let (None, Some(ex)) = (&f, tc.exception()) {
            let msg = tc.message();
            let err = crate::engine::handler_error(tc, ex, msg, Some(node));
            cx.realm.shared.borrow_mut().push_error(err);
        }
        f.map(|f| {
            f.set_name(own_name);
            v8::Global::new(tc, v8::Local::<v8::Value>::from(f))
        })
    }

    /// Fires a simple engine event; returns `false` if canceled.
    pub fn fire(
        cx: &mut Cx<'_, '_, '_>,
        t: Target,
        ty: &str,
        bubbles: bool,
        cancelable: bool,
    ) -> R<bool> {
        let data = EventData {
            ty: ty.to_string(),
            bubbles,
            cancelable,
            initialized: true,
            trusted: true,
            time: now(cx),
            ..EventData::default()
        };
        let e = cx.alloc(Iface::Event, Slot::Event(Box::new(data)));
        dispatch(cx, t, e)
    }

    /// What a click comes from.
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub enum Click {
        /// The pointer, at a point.
        Pointer((f64, f64)),
        /// A key on the focused element.
        Key,
        /// A script: `click()`.
        Script,
    }

    /// `click()`: a synthetic click with its activation behaviour.
    pub fn click(cx: &mut Cx<'_, '_, '_>, el: NodeId) -> R<()> {
        click_with(cx, el, Click::Script)
    }

    /// A click event. A disabled control gets none.
    pub fn click_with(cx: &mut Cx<'_, '_, '_>, el: NodeId, from: Click) -> R<()> {
        if pageon_dom::forms::disabled(&cx.dom(), el) {
            return Ok(());
        }
        let trusted = from != Click::Script;
        let mods = if trusted {
            cx.st().mods
        } else {
            crate::dom::input::Mods::default()
        };
        // Pages tell a click of the pointer from others by its count, place and pointer.
        let (point, detail, pointer) = match from {
            Click::Pointer(p) => (
                p,
                i32::from(cx.st().click_count.max(1)),
                Pointer {
                    id: crate::dom::pointer::ID,
                    kind: "mouse".into(),
                    ..Pointer::default()
                },
            ),
            _ => (
                (0.0, 0.0),
                0,
                Pointer {
                    id: -1,
                    ..Pointer::default()
                },
            ),
        };
        let data = EventData {
            ty: "click".into(),
            bubbles: true,
            cancelable: true,
            composed: true,
            initialized: true,
            trusted,
            time: now(cx),
            view: Some(Obj::Window),
            ui_detail: detail,
            input: InputData {
                button: (0, 0),
                mods: (mods.ctrl, mods.shift, mods.alt, mods.meta),
                client: point,
                screen: (point.0 as i32, point.1 as i32),
                page_offset: crate::dom::scroll::offset(cx, crate::dom::scroll::Scroller::Viewport),
                pointer: Some(Box::new(pointer)),
                ..InputData::default()
            },
            ..EventData::default()
        };
        let e = cx.alloc(Iface::PointerEvent, Slot::Event(Box::new(data)));
        dispatch(cx, Target::Node(el), e)?;
        Ok(())
    }

    /// Moves focus, firing `blur`/`focusout` and `focus`/`focusin`.
    pub fn move_focus(cx: &mut Cx<'_, '_, '_>, to: Option<NodeId>) -> R<()> {
        // What was typed is committed before the focus leaves; its listeners may move it too.
        let left = cx.dom().focused().filter(|&f| Some(f) != to);
        if let Some(f) = left {
            crate::dom::input::commit(cx, f)?;
        }
        let from = cx.dom().focused();
        if from == to {
            return Ok(());
        }
        cx.dom_mut().point(pageon_dom::Pointed::Focus, to);
        cx.st().focus_seq = crate::realm::next_focus_seq();
        crate::frames::focus_here(cx);
        let focus_event =
            |cx: &mut Cx<'_, '_, '_>, ty: &str, bubbles: bool, related: Option<NodeId>| {
                let data = EventData {
                    ty: ty.into(),
                    bubbles,
                    composed: true,
                    initialized: true,
                    trusted: true,
                    time: now(cx),
                    view: Some(Obj::Window),
                    related: related.map(Target::Node),
                    ..EventData::default()
                };
                cx.alloc(Iface::FocusEvent, Slot::Event(Box::new(data)))
            };
        if let Some(f) = from {
            let e = focus_event(cx, "blur", false, to);
            dispatch(cx, Target::Node(f), e)?;
            let e = focus_event(cx, "focusout", true, to);
            dispatch(cx, Target::Node(f), e)?;
        }
        // A listener moved the focus on: `to` does not get it.
        if cx.dom().focused() != to {
            return Ok(());
        }
        if let Some(t) = to {
            let e = focus_event(cx, "focus", false, from);
            dispatch(cx, Target::Node(t), e)?;
            if cx.dom().focused() != to {
                return Ok(());
            }
            let e = focus_event(cx, "focusin", true, from);
            dispatch(cx, Target::Node(t), e)?;
            crate::dom::editing::focused(cx, t);
        }
        Ok(())
    }
}

/// `Event`.
pub mod event {
    use super::*;

    pub fn constructor(cx: &mut Cx<'_, '_, '_>, ty: String, init: EventInit) -> R<Obj> {
        let data = base(cx, ty, &init);
        Ok(cx.alloc(Iface::Event, Slot::Event(Box::new(data))))
    }

    pub fn get_type_(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        ev(cx, this, |e| e.ty.clone())
    }

    /// A node retargeted against the listener (shadow trees are invisible from outside).
    pub(crate) fn seen(
        cx: &Cx<'_, '_, '_>,
        t: Option<Target>,
        current: Option<Target>,
    ) -> Option<Obj> {
        let dom = cx.dom();
        match (t, current) {
            (Some(Target::Node(n)), cur) if dom.has_shadow() => {
                let against = match cur {
                    Some(Target::Node(c)) => c,
                    _ => dom.root(),
                };
                Some(Obj::Node(crate::dom::shadow::retarget(&dom, n, against)))
            }
            (t, _) => t.map(target_obj),
        }
    }

    pub fn get_target(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        let (t, cur) = ev(cx, this, |e| (e.target, e.current))?;
        Ok(seen(cx, t, cur))
    }

    pub fn get_src_element(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        get_target(cx, this)
    }

    pub fn get_current_target(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        ev(cx, this, |e| e.current.map(target_obj))
    }

    /// The path, without nodes in closed shadow trees the current target is not inside.
    pub fn composed_path(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Vec<Obj>> {
        let (path, dispatching, current) =
            ev(cx, this, |e| (e.path.clone(), e.dispatching, e.current))?;
        if !dispatching {
            return Ok(Vec::new());
        }
        let dom = cx.dom();
        let against = match current {
            Some(Target::Node(c)) => c,
            _ => dom.root(),
        };
        Ok(path
            .into_iter()
            .filter(|t| match t {
                Target::Node(n) => !crate::dom::shadow::closed_hidden(&dom, *n, against),
                _ => true,
            })
            .map(target_obj)
            .collect())
    }

    pub fn get_event_phase(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<u16> {
        ev(cx, this, |e| e.phase)
    }

    pub fn stop_propagation(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<()> {
        ev_mut(cx, this, |e| e.stop = true)
    }

    pub fn get_cancel_bubble(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        ev(cx, this, |e| e.stop)
    }

    pub fn set_cancel_bubble(cx: &mut Cx<'_, '_, '_>, this: Obj, v: bool) -> R<()> {
        ev_mut(cx, this, |e| e.stop |= v)
    }

    pub fn stop_immediate_propagation(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<()> {
        ev_mut(cx, this, |e| {
            e.stop = true;
            e.stop_immediate = true;
        })
    }

    pub fn get_bubbles(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        ev(cx, this, |e| e.bubbles)
    }

    pub fn get_cancelable(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        ev(cx, this, |e| e.cancelable)
    }

    pub fn get_return_value(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        ev(cx, this, |e| !e.canceled)
    }

    pub fn set_return_value(cx: &mut Cx<'_, '_, '_>, this: Obj, v: bool) -> R<()> {
        ev_mut(cx, this, |e| {
            if !v && e.cancelable && !e.passive {
                e.canceled = true;
            }
        })
    }

    pub fn prevent_default(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<()> {
        ev_mut(cx, this, |e| {
            if e.cancelable && !e.passive {
                e.canceled = true;
            }
        })
    }

    pub fn get_default_prevented(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        ev(cx, this, |e| e.canceled)
    }

    pub fn get_composed(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        ev(cx, this, |e| e.composed)
    }

    pub fn get_is_trusted(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        ev(cx, this, |e| e.trusted)
    }

    pub fn get_time_stamp(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        ev(cx, this, |e| e.time)
    }

    pub fn init_event(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        ty: String,
        bubbles: bool,
        cancelable: bool,
    ) -> R<()> {
        ev_mut(cx, this, |e| {
            if !e.dispatching {
                e.ty = ty;
                e.bubbles = bubbles;
                e.cancelable = cancelable;
                e.initialized = true;
                e.canceled = false;
                e.stop = false;
                e.stop_immediate = false;
                e.target = None;
            }
        })
    }
}

/// `CustomEvent`.
pub mod custom_event {
    use super::*;

    pub fn constructor(cx: &mut Cx<'_, '_, '_>, ty: String, init: CustomEventInit) -> R<Obj> {
        let mut data = base(
            cx,
            ty,
            &EventInit {
                bubbles: init.bubbles,
                cancelable: init.cancelable,
                composed: init.composed,
            },
        );
        data.detail = init.detail;
        Ok(cx.alloc(Iface::CustomEvent, Slot::Event(Box::new(data))))
    }

    pub fn get_detail(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Value> {
        let d = ev(cx, this, |e| e.detail.clone())?;
        Ok(d.unwrap_or_else(|| {
            let n = v8::null(cx.scope);
            cx.keep(n.into())
        }))
    }

    pub fn init_custom_event(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        ty: String,
        bubbles: bool,
        cancelable: bool,
        detail: Value,
    ) -> R<()> {
        super::event::init_event(cx, this, ty, bubbles, cancelable)?;
        ev_mut(cx, this, |e| {
            if !e.dispatching {
                e.detail = Some(detail);
            }
        })
    }
}

/// `UIEvent`.
pub mod ui_event {
    use super::*;

    pub fn constructor(cx: &mut Cx<'_, '_, '_>, ty: String, init: UIEventInit) -> R<Obj> {
        let mut data = base(
            cx,
            ty,
            &EventInit {
                bubbles: init.bubbles,
                cancelable: init.cancelable,
                composed: init.composed,
            },
        );
        data.ui_detail = init.detail;
        data.view = init.view;
        data.input.legacy.1 = init.which;
        Ok(cx.alloc(Iface::UIEvent, Slot::Event(Box::new(data))))
    }

    /// The window of an event of the engine; what a script gave its own.
    pub fn get_view(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        ev(
            cx,
            this,
            |e| if e.trusted { Some(Obj::Window) } else { e.view },
        )
    }

    #[allow(clippy::too_many_arguments)] // As the standard has them.
    pub fn init_ui_event(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        ty: String,
        bubbles: bool,
        cancelable: bool,
        view: Option<Obj>,
        detail: i32,
    ) -> R<()> {
        super::event::init_event(cx, this, ty, bubbles, cancelable)?;
        ev_mut(cx, this, |e| {
            if !e.dispatching {
                e.view = view;
                e.ui_detail = detail;
            }
        })
    }

    pub fn get_detail(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<i32> {
        ev(cx, this, |e| e.ui_detail)
    }

    pub fn get_which(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<u32> {
        let mouse = super::event_target::is_mouse(cx, this);
        ev(cx, this, |e| {
            if mouse {
                u32::try_from(e.input.button.0 + 1).unwrap_or(0)
            } else {
                e.input.legacy.1
            }
        })
    }
}

/// `MouseEvent`.
/// `DragEvent`: a mouse event with the drag's data.
pub mod drag_event {
    use super::*;
    use crate::generated::{DragEventInit, MouseEventInit};

    pub fn constructor(cx: &mut Cx<'_, '_, '_>, ty: String, init: DragEventInit) -> R<Obj> {
        let mouse = MouseEventInit {
            bubbles: init.bubbles,
            cancelable: init.cancelable,
            composed: init.composed,
            detail: init.detail,
            screen_x: init.screen_x,
            screen_y: init.screen_y,
            client_x: init.client_x,
            client_y: init.client_y,
            ctrl_key: init.ctrl_key,
            shift_key: init.shift_key,
            alt_key: init.alt_key,
            meta_key: init.meta_key,
            button: init.button,
            buttons: init.buttons,
            related_target: init.related_target,
            ..MouseEventInit::default()
        };
        let mut data = super::mouse_event::data(cx, ty, mouse);
        data.drag = match init.data_transfer {
            Some(d) => Some(d.slab()?),
            None => None,
        };
        Ok(cx.alloc(Iface::DragEvent, Slot::Event(Box::new(data))))
    }

    pub fn get_data_transfer(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        match cx.st().slot(this.slab()?) {
            Some(Slot::Event(e)) => Ok(e.drag.map(Obj::Slab)),
            _ => Err(Error::Type("Illegal invocation".into())),
        }
    }
}

pub mod mouse_event {
    use super::*;

    pub fn constructor(cx: &mut Cx<'_, '_, '_>, ty: String, init: MouseEventInit) -> R<Obj> {
        let data = data(cx, ty, init);
        Ok(cx.alloc(Iface::MouseEvent, Slot::Event(Box::new(data))))
    }

    #[allow(clippy::too_many_arguments)] // As the standard has them.
    pub fn init_mouse_event(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        ty: String,
        bubbles: bool,
        cancelable: bool,
        view: Option<Obj>,
        detail: i32,
        screen_x: i32,
        screen_y: i32,
        client_x: i32,
        client_y: i32,
        ctrl: bool,
        alt: bool,
        shift: bool,
        meta: bool,
        button: i16,
        related_target: Option<Obj>,
    ) -> R<()> {
        super::ui_event::init_ui_event(cx, this, ty, bubbles, cancelable, view, detail)?;
        let page_offset = page_offset(cx, view.is_some());
        let related = related(related_target);
        ev_mut(cx, this, |e| {
            if !e.dispatching {
                e.input = InputData {
                    screen: (screen_x, screen_y),
                    client: (f64::from(client_x), f64::from(client_y)),
                    mods: (ctrl, shift, alt, meta),
                    button: (button, 0),
                    page_offset,
                    ..InputData::default()
                };
                e.related = related;
            }
        })
    }

    /// How far the viewport of a made event is scrolled: only an event with a `view` has one.
    pub(super) fn page_offset(cx: &Cx<'_, '_, '_>, view: bool) -> (f64, f64) {
        if view {
            crate::dom::scroll::offset(cx, crate::dom::scroll::Scroller::Viewport)
        } else {
            (0.0, 0.0)
        }
    }

    /// The event data of a mouse event (and of events built on it).
    pub(crate) fn data(cx: &mut Cx<'_, '_, '_>, ty: String, init: MouseEventInit) -> EventData {
        let mut data = base(
            cx,
            ty,
            &EventInit {
                bubbles: init.bubbles,
                cancelable: init.cancelable,
                composed: init.composed,
            },
        );
        data.ui_detail = init.detail;
        data.view = init.view;
        data.input = InputData {
            screen: (init.screen_x, init.screen_y),
            client: (f64::from(init.client_x), f64::from(init.client_y)),
            mods: (init.ctrl_key, init.shift_key, init.alt_key, init.meta_key),
            button: (init.button, init.buttons),
            page_offset: page_offset(cx, init.view.is_some()),
            ..InputData::default()
        };
        data.related = related(init.related_target);
        data
    }

    pub fn get_screen_x(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<i32> {
        ev(cx, this, |e| e.input.screen.0)
    }

    pub fn get_screen_y(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<i32> {
        ev(cx, this, |e| e.input.screen.1)
    }

    pub fn get_client_x(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<i32> {
        ev(cx, this, |e| e.input.client.0 as i32)
    }

    pub fn get_client_y(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<i32> {
        ev(cx, this, |e| e.input.client.1 as i32)
    }

    pub fn get_page_x(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        ev(cx, this, |e| e.input.client.0 + e.input.page_offset.0)
    }

    pub fn get_page_y(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        ev(cx, this, |e| e.input.client.1 + e.input.page_offset.1)
    }

    pub fn get_x(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        ev(cx, this, |e| e.input.client.0)
    }

    pub fn get_y(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        ev(cx, this, |e| e.input.client.1)
    }

    pub fn get_offset_x(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        let (target, x) = ev(cx, this, |e| (e.target, e.input.client.0))?;
        let left = match target {
            Some(Target::Node(n)) => crate::dom::elements_rect_x(cx, n),
            _ => 0.0,
        };
        Ok(x - left)
    }

    pub fn get_offset_y(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        let (target, y) = ev(cx, this, |e| (e.target, e.input.client.1))?;
        let top = match target {
            Some(Target::Node(n)) => crate::dom::elements_rect_y(cx, n),
            _ => 0.0,
        };
        Ok(y - top)
    }

    pub fn get_ctrl_key(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        ev(cx, this, |e| e.input.mods.0)
    }

    pub fn get_shift_key(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        ev(cx, this, |e| e.input.mods.1)
    }

    pub fn get_alt_key(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        ev(cx, this, |e| e.input.mods.2)
    }

    pub fn get_meta_key(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        ev(cx, this, |e| e.input.mods.3)
    }

    /// `getModifierState` (also a `KeyboardEvent`'s): the keys that pageon holds.
    pub fn get_modifier_state(cx: &mut Cx<'_, '_, '_>, this: Obj, key: String) -> R<bool> {
        ev(cx, this, |e| match key.as_str() {
            "Control" => e.input.mods.0,
            "Shift" => e.input.mods.1,
            "Alt" => e.input.mods.2,
            "Meta" => e.input.mods.3,
            _ => false,
        })
    }

    pub fn get_button(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<i16> {
        ev(cx, this, |e| e.input.button.0)
    }

    pub fn get_buttons(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<u16> {
        ev(cx, this, |e| e.input.button.1)
    }

    pub fn get_related_target(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        let (r, cur) = ev(cx, this, |e| (e.related, e.current))?;
        Ok(super::event::seen(cx, r, cur))
    }
}

/// `WheelEvent`.
pub mod wheel_event {
    use super::*;

    pub fn constructor(cx: &mut Cx<'_, '_, '_>, ty: String, init: WheelEventInit) -> R<Obj> {
        let mut data = base(
            cx,
            ty,
            &EventInit {
                bubbles: init.bubbles,
                cancelable: init.cancelable,
                composed: init.composed,
            },
        );
        data.ui_detail = init.detail;
        data.view = init.view;
        data.input = InputData {
            screen: (init.screen_x, init.screen_y),
            client: (f64::from(init.client_x), f64::from(init.client_y)),
            mods: (init.ctrl_key, init.shift_key, init.alt_key, init.meta_key),
            button: (init.button, init.buttons),
            page_offset: super::mouse_event::page_offset(cx, init.view.is_some()),
            delta: (init.delta_x, init.delta_y, init.delta_z, init.delta_mode),
            ..InputData::default()
        };
        data.related = related(init.related_target);
        Ok(cx.alloc(Iface::WheelEvent, Slot::Event(Box::new(data))))
    }

    pub fn get_delta_x(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        ev(cx, this, |e| e.input.delta.0)
    }

    pub fn get_delta_y(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        ev(cx, this, |e| e.input.delta.1)
    }

    pub fn get_delta_z(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        ev(cx, this, |e| e.input.delta.2)
    }

    pub fn get_delta_mode(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<u32> {
        ev(cx, this, |e| e.input.delta.3)
    }
}

/// `KeyboardEvent`.
pub mod keyboard_event {
    use super::*;

    pub fn constructor(cx: &mut Cx<'_, '_, '_>, ty: String, init: KeyboardEventInit) -> R<Obj> {
        let mut data = base(
            cx,
            ty,
            &EventInit {
                bubbles: init.bubbles,
                cancelable: init.cancelable,
                composed: init.composed,
            },
        );
        data.input = InputData {
            mods: (init.ctrl_key, init.shift_key, init.alt_key, init.meta_key),
            key: (init.key, init.code),
            location: init.location,
            repeat: init.repeat,
            legacy: (init.char_code, init.key_code),
            ..InputData::default()
        };
        data.ui_detail = init.detail;
        data.view = init.view;
        if init.is_composing {
            data.input_kind = Some(Box::new((String::new(), None, true)));
        }
        Ok(cx.alloc(Iface::KeyboardEvent, Slot::Event(Box::new(data))))
    }

    #[allow(clippy::too_many_arguments)] // As the standard has them.
    pub fn init_keyboard_event(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        ty: String,
        bubbles: bool,
        cancelable: bool,
        view: Option<Obj>,
        key: String,
        location: u32,
        ctrl: bool,
        alt: bool,
        shift: bool,
        meta: bool,
    ) -> R<()> {
        super::ui_event::init_ui_event(cx, this, ty, bubbles, cancelable, view, 0)?;
        ev_mut(cx, this, |e| {
            if !e.dispatching {
                e.input = InputData {
                    mods: (ctrl, shift, alt, meta),
                    key: (key, String::new()),
                    location,
                    ..InputData::default()
                };
            }
        })
    }

    pub fn get_key(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        ev(cx, this, |e| e.input.key.0.clone())
    }

    pub fn get_code(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        ev(cx, this, |e| e.input.key.1.clone())
    }

    pub fn get_location(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<u32> {
        ev(cx, this, |e| e.input.location)
    }

    pub fn get_ctrl_key(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        ev(cx, this, |e| e.input.mods.0)
    }

    pub fn get_shift_key(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        ev(cx, this, |e| e.input.mods.1)
    }

    pub fn get_alt_key(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        ev(cx, this, |e| e.input.mods.2)
    }

    pub fn get_meta_key(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        ev(cx, this, |e| e.input.mods.3)
    }

    pub fn get_repeat(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        ev(cx, this, |e| e.input.repeat)
    }

    pub fn get_is_composing(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        ev(cx, this, |e| e.input_kind.as_ref().is_some_and(|k| k.2))
    }

    pub fn get_char_code(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<u32> {
        ev(cx, this, |e| e.input.legacy.0)
    }

    pub fn get_key_code(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<u32> {
        ev(cx, this, |e| e.input.legacy.1)
    }

    pub fn get_modifier_state(cx: &mut Cx<'_, '_, '_>, this: Obj, key: String) -> R<bool> {
        super::mouse_event::get_modifier_state(cx, this, key)
    }
}

/// `SubmitEvent`, with WebMCP's `agentInvoked` and `respondWith`.
pub mod submit_event {
    use super::*;

    pub fn constructor(cx: &mut Cx<'_, '_, '_>, ty: String, init: SubmitEventInit) -> R<Obj> {
        let mut data = base(
            cx,
            ty,
            &EventInit {
                bubbles: init.bubbles,
                cancelable: init.cancelable,
                composed: init.composed,
            },
        );
        data.submitter = init.submitter.and_then(|o| o.node().ok());
        Ok(cx.alloc(Iface::SubmitEvent, Slot::Event(Box::new(data))))
    }

    pub fn get_submitter(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        Ok(ev(cx, this, |e| e.submitter)?.map(Obj::Node))
    }

    pub fn get_agent_invoked(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        ev(cx, this, |e| e.agent)
    }

    /// Answers the agent's call with `response` (a promise or a value) instead of
    /// navigating: only for an agent's submission the page has already canceled.
    pub fn respond_with(cx: &mut Cx<'_, '_, '_>, this: Obj, response: Value) -> R<()> {
        let (agent, canceled) = ev(cx, this, |e| (e.agent, e.canceled))?;
        if !agent {
            return Err(Error::Dom(
                "InvalidStateError",
                "respondWith() is only for a submission an agent invoked".into(),
            ));
        }
        if !canceled {
            return Err(Error::Dom(
                "InvalidStateError",
                "call preventDefault() before respondWith()".into(),
            ));
        }
        cx.st().agent_response = Some(response);
        Ok(())
    }

    /// Fires `submit` at a form as a `SubmitEvent`; returns `false` if it was canceled.
    pub(crate) fn fire(
        cx: &mut Cx<'_, '_, '_>,
        form: NodeId,
        submitter: Option<NodeId>,
    ) -> R<bool> {
        let agent = cx.st().agent_submit;
        let data = EventData {
            ty: "submit".into(),
            bubbles: true,
            cancelable: true,
            initialized: true,
            trusted: true,
            time: now(cx),
            submitter,
            agent,
            ..EventData::default()
        };
        let e = cx.alloc(Iface::SubmitEvent, Slot::Event(Box::new(data)));
        super::event_target::dispatch(cx, Target::Node(form), e)
    }
}

/// `ToggleEvent`: a popover (or `<details>`) changed state.
pub mod toggle_event {
    use super::*;

    pub fn constructor(cx: &mut Cx<'_, '_, '_>, ty: String, init: ToggleEventInit) -> R<Obj> {
        let mut data = base(
            cx,
            ty,
            &EventInit {
                bubbles: init.bubbles,
                cancelable: init.cancelable,
                composed: init.composed,
            },
        );
        data.toggle = (init.old_state, init.new_state);
        data.source = init.source.and_then(|o| o.node().ok());
        Ok(cx.alloc(Iface::ToggleEvent, Slot::Event(Box::new(data))))
    }

    pub fn get_old_state(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        ev(cx, this, |e| e.toggle.0.clone())
    }

    pub fn get_new_state(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        ev(cx, this, |e| e.toggle.1.clone())
    }

    pub fn get_source(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        Ok(ev(cx, this, |e| e.source)?.map(Obj::Node))
    }

    /// Fires a trusted `beforetoggle` or `toggle` at `el`; false when it was cancelled.
    pub(crate) fn fire(
        cx: &mut Cx<'_, '_, '_>,
        el: NodeId,
        ty: &str,
        (old, new): (&str, &str),
        cancelable: bool,
        source: Option<NodeId>,
    ) -> R<bool> {
        let data = EventData {
            ty: ty.into(),
            cancelable,
            initialized: true,
            trusted: true,
            time: now(cx),
            toggle: (old.into(), new.into()),
            source,
            ..EventData::default()
        };
        let e = cx.alloc(Iface::ToggleEvent, Slot::Event(Box::new(data)));
        super::event_target::dispatch(cx, Target::Node(el), e)
    }
}

/// `CompositionEvent`: pages make them; no input method is at work here.
pub mod composition_event {
    use super::*;
    use crate::generated::CompositionEventInit;

    pub fn constructor(cx: &mut Cx<'_, '_, '_>, ty: String, init: CompositionEventInit) -> R<Obj> {
        let mut data = base(
            cx,
            ty,
            &EventInit {
                bubbles: init.bubbles,
                cancelable: init.cancelable,
                composed: init.composed,
            },
        );
        data.ui_detail = init.detail;
        data.view = init.view;
        data.input_kind = Some(Box::new((String::new(), Some(init.data), false)));
        Ok(cx.alloc(Iface::CompositionEvent, Slot::Event(Box::new(data))))
    }

    pub fn get_data(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        ev(cx, this, |e| {
            let kind = e.input_kind.as_ref();
            kind.and_then(|k| k.1.clone()).unwrap_or_default()
        })
    }
}

/// `FormDataEvent`.
pub mod form_data_event {
    use super::*;
    use crate::generated::FormDataEventInit;

    pub fn constructor(cx: &mut Cx<'_, '_, '_>, ty: String, init: FormDataEventInit) -> R<Obj> {
        let mut data = base(
            cx,
            ty,
            &EventInit {
                bubbles: init.bubbles,
                cancelable: init.cancelable,
                composed: init.composed,
            },
        );
        let Some(form_data) = init.form_data else {
            return Err(Error::Type(
                "FormDataEvent needs a formData in its options".into(),
            ));
        };
        data.form_data = Some(form_data.slab()?);
        Ok(cx.alloc(Iface::FormDataEvent, Slot::Event(Box::new(data))))
    }

    pub fn get_form_data(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        ev(cx, this, |e| e.form_data)?
            .map(Obj::Slab)
            .ok_or_else(|| Error::Type("Illegal invocation".into()))
    }

    /// Lets the page change what `form` sends.
    pub(crate) fn fire(cx: &mut Cx<'_, '_, '_>, form: NodeId, form_data: Obj) -> R<()> {
        let data = EventData {
            ty: "formdata".into(),
            bubbles: true,
            initialized: true,
            trusted: true,
            time: now(cx),
            form_data: Some(form_data.slab()?),
            ..EventData::default()
        };
        let e = cx.alloc(Iface::FormDataEvent, Slot::Event(Box::new(data)));
        super::event_target::dispatch(cx, Target::Node(form), e).map(|_| ())
    }
}

/// `PageTransitionEvent`: a page never comes back from a cache.
pub mod page_transition_event {
    use super::*;
    use crate::generated::PageTransitionEventInit;

    pub fn constructor(
        cx: &mut Cx<'_, '_, '_>,
        ty: String,
        init: PageTransitionEventInit,
    ) -> R<Obj> {
        let mut data = base(
            cx,
            ty,
            &EventInit {
                bubbles: init.bubbles,
                cancelable: init.cancelable,
                composed: init.composed,
            },
        );
        data.persisted = init.persisted;
        Ok(cx.alloc(Iface::PageTransitionEvent, Slot::Event(Box::new(data))))
    }

    pub fn get_persisted(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        ev(cx, this, |e| e.persisted)
    }

    /// `pageshow`, after `load`.
    pub(crate) fn shown(cx: &mut Cx<'_, '_, '_>) -> R<()> {
        fire(cx, "pageshow")
    }

    /// `pagehide`, then `visibilitychange` once the document is hidden, in Chrome's order.
    pub(crate) fn hidden(cx: &mut Cx<'_, '_, '_>) -> R<()> {
        let told = fire(cx, "pagehide");
        cx.st().hidden = true;
        let root = Target::Node(cx.dom().root());
        super::event_target::fire(cx, root, "visibilitychange", true, false)?;
        told
    }

    fn fire(cx: &mut Cx<'_, '_, '_>, ty: &str) -> R<()> {
        let data = EventData {
            ty: ty.into(),
            bubbles: true,
            cancelable: true,
            initialized: true,
            trusted: true,
            time: now(cx),
            ..EventData::default()
        };
        let e = cx.alloc(Iface::PageTransitionEvent, Slot::Event(Box::new(data)));
        super::event_target::dispatch(cx, Target::Window, e).map(|_| ())
    }
}

/// `BeforeUnloadEvent`.
pub mod before_unload_event {
    use super::*;

    pub fn get_return_value(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        ev(cx, this, |e| {
            e.warning.as_deref().unwrap_or_default().to_string()
        })
    }

    pub fn set_return_value(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        ev_mut(cx, this, |e| e.warning = Some(v.into()))
    }

    /// Whether the page asks to stay.
    pub(crate) fn asks(cx: &mut Cx<'_, '_, '_>) -> R<bool> {
        let data = EventData {
            ty: "beforeunload".into(),
            cancelable: true,
            initialized: true,
            trusted: true,
            time: now(cx),
            ..EventData::default()
        };
        let e = cx.alloc(Iface::BeforeUnloadEvent, Slot::Event(Box::new(data)));
        let goes = super::event_target::dispatch(cx, Target::Window, e)?;
        let warned = ev(cx, e, |e| e.warning.as_ref().is_some_and(|w| !w.is_empty()))?;
        Ok(!goes || warned)
    }
}

/// `FocusEvent`.
pub mod focus_event {
    use super::*;

    pub fn constructor(cx: &mut Cx<'_, '_, '_>, ty: String, init: FocusEventInit) -> R<Obj> {
        let mut data = base(
            cx,
            ty,
            &EventInit {
                bubbles: init.bubbles,
                cancelable: init.cancelable,
                composed: init.composed,
            },
        );
        data.related = related(init.related_target);
        data.ui_detail = init.detail;
        data.view = init.view;
        Ok(cx.alloc(Iface::FocusEvent, Slot::Event(Box::new(data))))
    }

    pub fn get_related_target(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        let (r, cur) = ev(cx, this, |e| (e.related, e.current))?;
        Ok(super::event::seen(cx, r, cur))
    }
}

/// `PointerEvent`.
pub mod pointer_event {
    use super::*;
    use crate::generated::PointerEventInit;

    pub fn constructor(cx: &mut Cx<'_, '_, '_>, ty: String, init: PointerEventInit) -> R<Obj> {
        let mut data = base(
            cx,
            ty,
            &EventInit {
                bubbles: init.bubbles,
                cancelable: init.cancelable,
                composed: init.composed,
            },
        );
        data.ui_detail = init.detail;
        data.view = init.view;
        data.input = InputData {
            screen: (init.screen_x, init.screen_y),
            client: (f64::from(init.client_x), f64::from(init.client_y)),
            mods: (init.ctrl_key, init.shift_key, init.alt_key, init.meta_key),
            button: (init.button, init.buttons),
            page_offset: super::mouse_event::page_offset(cx, init.view.is_some()),
            pointer: Some(Box::new(Pointer {
                id: init.pointer_id,
                kind: init.pointer_type,
                primary: init.is_primary,
                size: (init.width, init.height),
                pressure: (init.pressure, init.tangential_pressure),
                tilt: (
                    init.tilt_x.unwrap_or_default(),
                    init.tilt_y.unwrap_or_default(),
                    init.twist,
                ),
                angle: (
                    init.altitude_angle.unwrap_or(std::f64::consts::FRAC_PI_2),
                    init.azimuth_angle.unwrap_or_default(),
                ),
                device: init.persistent_device_id,
            })),
            ..InputData::default()
        };
        data.related = related(init.related_target);
        Ok(cx.alloc(Iface::PointerEvent, Slot::Event(Box::new(data))))
    }

    fn of<T>(cx: &mut Cx<'_, '_, '_>, this: Obj, f: impl FnOnce(&Pointer) -> T) -> R<T> {
        ev(cx, this, |e| match &e.input.pointer {
            Some(p) => f(p),
            None => f(&Pointer::default()),
        })
    }

    pub fn get_pointer_id(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<i32> {
        of(cx, this, |p| p.id)
    }

    pub fn get_pointer_type(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        of(cx, this, |p| p.kind.clone())
    }

    pub fn get_is_primary(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        of(cx, this, |p| p.primary)
    }

    pub fn get_width(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        of(cx, this, |p| p.size.0)
    }

    pub fn get_height(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        of(cx, this, |p| p.size.1)
    }

    pub fn get_pressure(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        of(cx, this, |p| p.pressure.0)
    }

    pub fn get_tangential_pressure(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        of(cx, this, |p| p.pressure.1)
    }

    pub fn get_tilt_x(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<i32> {
        of(cx, this, |p| p.tilt.0)
    }

    pub fn get_tilt_y(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<i32> {
        of(cx, this, |p| p.tilt.1)
    }

    pub fn get_twist(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<i32> {
        of(cx, this, |p| p.tilt.2)
    }

    pub fn get_altitude_angle(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        of(cx, this, |p| p.angle.0)
    }

    pub fn get_azimuth_angle(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        of(cx, this, |p| p.angle.1)
    }

    pub fn get_persistent_device_id(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<i32> {
        of(cx, this, |p| p.device)
    }

    /// The moves an event stands for: a move of the engine's pointer is one, itself.
    pub fn get_coalesced_events(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Vec<Obj>> {
        let whole = ev(cx, this, |e| e.trusted && e.ty == "pointermove")?;
        Ok(whole.then_some(this).into_iter().collect())
    }

    /// The engine guesses no moves.
    pub fn get_predicted_events(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Vec<Obj>> {
        ev(cx, this, |_| Vec::new())
    }
}

/// `PromiseRejectionEvent`.
pub mod promise_rejection_event {
    use super::*;

    pub fn constructor(
        cx: &mut Cx<'_, '_, '_>,
        ty: String,
        init: PromiseRejectionEventInit,
    ) -> R<Obj> {
        let promise = init.promise.ok_or_else(|| {
            Error::Type("Failed to construct 'PromiseRejectionEvent': required member promise is undefined.".into())
        })?;
        let reason = init.reason.unwrap_or_else(|| {
            let u: v8::Local<'_, v8::Value> = v8::undefined(cx.scope).into();
            v8::Global::new(cx.scope, u)
        });
        let ev = EventData {
            ty,
            bubbles: init.bubbles,
            cancelable: init.cancelable,
            composed: init.composed,
            initialized: true,
            rejection: Some(Box::new((promise, reason))),
            ..EventData::default()
        };
        Ok(cx.alloc(Iface::PromiseRejectionEvent, Slot::Event(Box::new(ev))))
    }

    fn field(cx: &Cx<'_, '_, '_>, this: Obj, second: bool) -> R<Value> {
        match cx.st().slot(this.slab()?) {
            Some(Slot::Event(e)) => e
                .rejection
                .as_deref()
                .map(|(p, r)| if second { r.clone() } else { p.clone() })
                .ok_or_else(|| Error::Type("Illegal invocation".into())),
            _ => Err(Error::Type("Illegal invocation".into())),
        }
    }

    pub fn get_promise(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Value> {
        field(cx, this, false)
    }

    pub fn get_reason(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Value> {
        field(cx, this, true)
    }
}

/// Tells the window about the realm's uncaught exceptions (`error`, an `ErrorEvent`) as they
/// happen, and queues the task that announces rejections nothing handles until then
/// (`unhandledrejection`). A page that cancels an event has handled the error, so it is not
/// recorded as a page error. What an `error` listener throws is recorded without another
/// event. `true` if there was anything to tell.
pub(crate) fn deliver_page_errors(cx: &mut Cx<'_, '_, '_>) -> R<bool> {
    if cx.world != 0 || cx.st().reporting {
        return Ok(false);
    }
    let context = cx.scope.get_current_context();
    let (rejected, thrown) = crate::engine::take_page_errors(cx.scope, context);
    if rejected.is_empty() && thrown.is_empty() {
        return Ok(false);
    }
    let time = now(cx);
    let origin = cx.st().origin.clone();
    let mut handled = Vec::new();
    cx.st().reporting = true;
    let mut result = Ok(());
    for t in thrown {
        let e = &t.error;
        // Errors of another origin's scripts are muted, as browsers mute them: the page
        // learns that one happened, not what or where (pageon's own record keeps it).
        let foreign = url::Url::parse(&e.source)
            .ok()
            .filter(|u| matches!(u.scheme(), "http" | "https"))
            .is_some_and(|u| u.origin().ascii_serialization() != origin);
        let info = if foreign {
            ("Script error.".to_string(), String::new(), 0, 0, None)
        } else {
            (
                e.message.clone(),
                e.source.clone(),
                e.line,
                e.column,
                Some(t.value),
            )
        };
        let ev = EventData {
            ty: "error".into(),
            cancelable: true,
            initialized: true,
            trusted: true,
            time,
            error: Some(Box::new(info)),
            ..EventData::default()
        };
        let obj = cx.alloc(Iface::ErrorEvent, Slot::Event(Box::new(ev)));
        match event_target::dispatch(cx, Target::Window, obj) {
            Ok(true) => {}
            Ok(false) => handled.push(t.error),
            Err(e) => {
                result = Err(e);
                break;
            }
        }
    }
    cx.st().reporting = false;
    result?;
    let (more, _) = crate::engine::take_page_errors(cx.scope, context);
    if !rejected.is_empty() || !more.is_empty() {
        cx.st().rejected.extend(rejected.into_iter().chain(more));
        cx.task(announce_rejections, Vec::new())?;
    }
    let mut sh = cx.realm.shared.borrow_mut();
    for e in handled {
        if let Some(i) = sh.errors.iter().rposition(|x| *x == e) {
            sh.errors.remove(i);
        }
    }
    Ok(true)
}

/// The task that announces rejections nothing handled in the meantime.
fn announce_rejections(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    crate::cv::call(scope, &args, &mut rv, |cx, _| {
        rejections(cx)?;
        cx.ret(())
    });
}

fn rejections(cx: &mut Cx<'_, '_, '_>) -> R<()> {
    let rejected = std::mem::take(&mut cx.st().rejected);
    let time = now(cx);
    let mut unhandled = Vec::new();
    for r in rejected {
        let ev = EventData {
            ty: "unhandledrejection".into(),
            cancelable: true,
            initialized: true,
            trusted: true,
            time,
            rejection: Some(Box::new((
                {
                    let p: v8::Local<'_, v8::Value> = v8::Local::new(cx.scope, &r.promise).into();
                    v8::Global::new(cx.scope, p)
                },
                r.reason,
            ))),
            ..EventData::default()
        };
        let obj = cx.alloc(Iface::PromiseRejectionEvent, Slot::Event(Box::new(ev)));
        if event_target::dispatch(cx, Target::Window, obj)? {
            unhandled.push(r.error);
        }
    }
    let mut sh = cx.realm.shared.borrow_mut();
    for e in unhandled {
        sh.push_error(e);
    }
    Ok(())
}
