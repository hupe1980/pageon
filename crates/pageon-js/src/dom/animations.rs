//! The events of CSS animations and transitions. Styles show where animations end at once;
//! their events come when a browser sends them, on the virtual clock.

use crate::cv::{self, Cx, Obj, R};
use crate::generated::{AnimationEventInit, EventInit, Iface, TransitionEventInit};
use crate::realm::{AnimationInfo, EventData, Slot, State, Target, Timer};
use pageon_style::Started;

/// The events, with the older name pages may listen for instead.
const EVENTS: [(&str, &str); 5] = [
    ("animationstart", "webkitAnimationStart"),
    ("animationend", "webkitAnimationEnd"),
    ("transitionrun", ""),
    ("transitionstart", ""),
    ("transitionend", "webkitTransitionEnd"),
];

/// What the page listens for: a bit per entry of [`EVENTS`], and per older name after those.
pub(crate) type Heard = u16;

/// A listener or handler for `ty` was added.
pub(crate) fn listens(st: &mut State, ty: &str) {
    if let Some(i) = EVENTS.iter().position(|e| e.0 == ty) {
        st.animations.heard |= 1 << i;
    } else if let Some(i) = EVENTS
        .iter()
        // `onwebkitanimationend` is a handler name; listeners are named with capitals.
        .position(|e| !e.1.is_empty() && e.1.eq_ignore_ascii_case(ty))
    {
        st.animations.heard |= 1 << (i + EVENTS.len());
    }
}

/// An event to come.
#[derive(Debug, Clone)]
pub struct Due {
    /// Its place in [`EVENTS`].
    event: usize,
    started: Started,
    elapsed: f64,
}

/// The animations and transitions of a document whose events are still to come.
#[derive(Debug, Default)]
pub struct Animations {
    heard: Heard,
    /// [`State::mutations`] when they were last looked for.
    seen: Option<u64>,
    /// What started since then.
    pub(crate) started: Vec<Started>,
    due: std::collections::HashMap<u32, Due>,
}

impl Animations {
    /// Elements that hear of an animation yet.
    pub(crate) fn nodes(&self) -> impl Iterator<Item = pageon_dom::NodeId> + '_ {
        let due = self.due.values().map(|d| d.started.element);
        self.started.iter().map(|s| s.element).chain(due)
    }
}

/// In a rendering update: sets the timers for what started since the last. Only a page that
/// listens for one of the events has its styles brought up to date for this.
pub(crate) fn deliver(cx: &mut Cx<'_, '_, '_>, render: bool) {
    let work = {
        let st = cx.realm.st.borrow();
        let a = &st.animations;
        a.heard != 0 && (a.seen != Some(st.mutations) || !a.started.is_empty())
    };
    if !render {
        if work {
            super::intersection::defer(cx);
        }
        return;
    }
    if !work {
        cx.realm.st.borrow_mut().animations.started.clear();
        return;
    }
    let _cause = crate::realm::cause("animation events");
    let _ = cx.realm.sync_styles();
    let (heard, started) = {
        let mut st = cx.realm.st.borrow_mut();
        st.animations.seen = Some(st.mutations);
        (
            st.animations.heard,
            std::mem::take(&mut st.animations.started),
        )
    };
    for s in started {
        // One that replaces a transition cancels it.
        if s.transition {
            let mut st = cx.realm.st.borrow_mut();
            st.animations.due.retain(|_, d| {
                !(d.started.transition
                    && d.started.element == s.element
                    && d.started.pseudo == s.pseudo
                    && d.started.name == s.name)
            });
        }
        let began = (-s.delay).max(0.0);
        let events = if s.transition {
            [Some((2, 0.0, began)), Some((3, s.delay, began)), None]
        } else {
            [Some((0, s.delay, began)), None, None]
        };
        let end = s
            .duration
            .map(|d| (if s.transition { 4 } else { 1 }, s.delay + d, d));
        for (event, after, elapsed) in events.into_iter().chain([end]).flatten() {
            if heard & (1 << event | 1 << (event + EVENTS.len())) == 0 {
                continue;
            }
            let timer = Timer {
                id: 0,
                realm: cx.realm.id,
                cb: cv::undefined(cx),
                args: Vec::new(),
                interval: None,
                frame: false,
                idle: false,
                caused: false,
                nesting: 0,
            };
            let id = cx.realm.shared.borrow_mut().schedule(timer, after * 1000.0);
            let due = Due {
                event,
                started: s.clone(),
                elapsed,
            };
            cx.realm.st.borrow_mut().animations.due.insert(id, due);
        }
    }
}

/// The timer of an event ran out: fires it, unless what it tells of was cancelled.
pub(crate) fn fire(cx: &mut Cx<'_, '_, '_>, timer: u32) {
    let Some(d) = cx.realm.st.borrow_mut().animations.due.remove(&timer) else {
        return;
    };
    let id = d.started.element;
    if !cx.dom().is_connected(id) {
        return;
    }
    if d.event != 2 {
        let _cause = crate::realm::cause("animation events");
        let _ = cx.realm.sync_styles();
        let st = cx.realm.st.borrow();
        let name = (!d.started.transition).then_some(d.started.name.as_str());
        if !st
            .styler
            .as_ref()
            .is_some_and(|s| s.styler.animates(id, d.started.pseudo, name))
        {
            return;
        }
    }
    // The older name is used when nothing listens for the new one.
    let heard = cx.realm.st.borrow().animations.heard;
    let (new, old) = EVENTS[d.event];
    let ty = if heard & (1 << d.event) == 0 {
        old
    } else {
        new
    };
    let data = EventData {
        ty: ty.into(),
        bubbles: true,
        initialized: true,
        trusted: true,
        time: super::events::now(cx),
        animation: Some(Box::new(AnimationInfo {
            name: d.started.name,
            elapsed: d.elapsed,
            pseudo: d.started.pseudo.map_or("", |p| p.name()).into(),
        })),
        ..EventData::default()
    };
    let iface = if d.started.transition {
        Iface::TransitionEvent
    } else {
        Iface::AnimationEvent
    };
    let e = cx.alloc(iface, Slot::Event(Box::new(data)));
    let _ = super::event_target::dispatch(cx, Target::Node(id), e);
}

/// `host.animated(element, css)`: what the element's script animations give it, as
/// declarations. [`pageon_dom::Dom::set_animated`]
pub(crate) fn animated(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    cv::call(scope, &args, &mut rv, |cx, args| {
        let css = cv::string(cx, args.get(1))?;
        let Some((element, _)) = cv::unwrap_any(cx, args.get(0)) else {
            return cx.ret(());
        };
        cx.dom_mut().set_animated(element.node()?, &css);
        cx.ret(())
    });
}

fn info<T>(cx: &Cx<'_, '_, '_>, this: Obj, f: impl FnOnce(&AnimationInfo) -> T) -> R<T> {
    super::events::ev(cx, this, |e| {
        f(e.animation.as_deref().unwrap_or(&AnimationInfo::default()))
    })
}

fn construct(
    cx: &mut Cx<'_, '_, '_>,
    iface: Iface,
    ty: String,
    init: &EventInit,
    animation: AnimationInfo,
) -> Obj {
    let mut data = super::events::base(cx, ty, init);
    data.animation = Some(Box::new(animation));
    cx.alloc(iface, Slot::Event(Box::new(data)))
}

/// `AnimationEvent`.
pub mod animation_event {
    use super::*;

    pub fn constructor(cx: &mut Cx<'_, '_, '_>, ty: String, init: AnimationEventInit) -> R<Obj> {
        let base = EventInit {
            bubbles: init.bubbles,
            cancelable: init.cancelable,
            composed: init.composed,
        };
        let animation = AnimationInfo {
            name: init.animation_name,
            elapsed: init.elapsed_time,
            pseudo: init.pseudo_element,
        };
        Ok(construct(cx, Iface::AnimationEvent, ty, &base, animation))
    }

    pub fn get_animation_name(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        info(cx, this, |a| a.name.clone())
    }

    pub fn get_elapsed_time(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        info(cx, this, |a| a.elapsed)
    }

    pub fn get_pseudo_element(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        info(cx, this, |a| a.pseudo.clone())
    }
}

/// `TransitionEvent`.
pub mod transition_event {
    use super::*;

    pub use super::animation_event::{get_elapsed_time, get_pseudo_element};

    pub fn constructor(cx: &mut Cx<'_, '_, '_>, ty: String, init: TransitionEventInit) -> R<Obj> {
        let base = EventInit {
            bubbles: init.bubbles,
            cancelable: init.cancelable,
            composed: init.composed,
        };
        let animation = AnimationInfo {
            name: init.property_name,
            elapsed: init.elapsed_time,
            pseudo: init.pseudo_element,
        };
        Ok(construct(cx, Iface::TransitionEvent, ty, &base, animation))
    }

    pub fn get_property_name(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        info(cx, this, |a| a.name.clone())
    }
}
