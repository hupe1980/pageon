//! User input dispatched by the engine (trusted events) and the browser's default actions:
//! pointer and mouse sequences, focus, typing, keys, `<select>`, hover; link navigation, form
//! submission, labels, `<details>`. Navigations are recorded on the realm and performed by the
//! caller after the task (never inside a V8 callback).

use super::events::now;
use pageon_dom::{Edge, NodeId};

use pageon_net::csp::{Code, Pass};

use crate::cv::{Cx, Obj, R};
use crate::dom::event_target::{Click, click_with, dispatch, fire, move_focus};
use crate::dom::html_or_svg_or_math_ml_element::{focusable, takes_focus};
use crate::dom::navigation::{Ask, By};
use crate::dom::pointer;
use crate::generated::Iface;
use crate::realm::{EventData, InputData, NavRequest, Pointer, Slot, Target};

mod drag;
mod keys;
mod links;

pub use drag::*;
pub use keys::*;
pub(crate) use links::*;

/// Modifier keys held during an input action.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Mods {
    /// Control.
    pub ctrl: bool,
    /// Shift.
    pub shift: bool,
    /// Alt (Option).
    pub alt: bool,
    /// Meta (Command, Super, Windows).
    pub meta: bool,
}

impl Mods {
    /// The modifier a name stands for (`ctrl`, `control`, `shift`, `alt`, `option`, `meta`,
    /// `super`, `cmd`, `command`, `win`), case-insensitive.
    pub fn with(mut self, name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => self.ctrl = true,
            "shift" => self.shift = true,
            "alt" | "option" => self.alt = true,
            "meta" | "super" | "cmd" | "command" | "win" => self.meta = true,
            _ => return None,
        }
        Some(self)
    }

    /// Whether no modifier is held.
    pub fn none(self) -> bool {
        self == Self::default()
    }

    /// The held modifiers' DOM key names, in pressing order.
    fn keys(self) -> Vec<&'static str> {
        [
            (self.ctrl, "Control"),
            (self.shift, "Shift"),
            (self.alt, "Alt"),
            (self.meta, "Meta"),
        ]
        .into_iter()
        .filter_map(|(on, k)| on.then_some(k))
        .collect()
    }

    fn tuple(self) -> (bool, bool, bool, bool) {
        (self.ctrl, self.shift, self.alt, self.meta)
    }
}

/// A mouse button.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Button {
    /// The primary button.
    #[default]
    Left,
    /// The wheel button.
    Middle,
    /// The secondary button.
    Right,
}

impl Button {
    /// `MouseEvent.button`.
    fn code(self) -> i16 {
        match self {
            Self::Left => 0,
            Self::Middle => 1,
            Self::Right => 2,
        }
    }

    /// The button's bit in `MouseEvent.buttons`.
    fn mask(self) -> u16 {
        match self {
            Self::Left => 1,
            Self::Middle => 4,
            Self::Right => 2,
        }
    }
}

/// How a click is given: the button, the clicks (1 single, 2 double, 3 triple), the modifiers
/// held, and whether only the `count`-th click runs (a protocol client sends each click).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ClickKind {
    /// The button.
    pub button: Button,
    /// The click count.
    pub count: u8,
    /// Modifier keys.
    pub mods: Mods,
    /// Only the `count`-th click.
    pub nth: bool,
}

/// The DOM key for a key name, accepting xdotool-style names as computer-use models send them
/// (`Return`, `BackSpace`, `Page_Down`, `Left`, `super` …); `None` for an unknown name.
pub fn key_name(name: &str) -> Option<String> {
    known_key(name).or_else(|| {
        // Protocol clients can pass through additional DOM names verbatim.
        (name.starts_with(|c: char| c.is_ascii_uppercase())
            && name.bytes().all(|c| c.is_ascii_alphanumeric()))
        .then(|| name.to_string())
    })
}

fn known_key(name: &str) -> Option<String> {
    let mut chars = name.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        return Some(c.to_string());
    }
    let k = match name.to_ascii_lowercase().as_str() {
        "return" | "enter" | "kp_enter" => "Enter",
        "tab" => "Tab",
        "backspace" => "Backspace",
        "escape" | "esc" => "Escape",
        "delete" | "del" => "Delete",
        "insert" => "Insert",
        "home" => "Home",
        "end" => "End",
        "page_up" | "pageup" | "prior" => "PageUp",
        "page_down" | "pagedown" | "next" => "PageDown",
        "left" | "arrowleft" => "ArrowLeft",
        "right" | "arrowright" => "ArrowRight",
        "up" | "arrowup" => "ArrowUp",
        "down" | "arrowdown" => "ArrowDown",
        "space" => " ",
        "ctrl" | "control" | "control_l" | "control_r" => "Control",
        "shift" | "shift_l" | "shift_r" => "Shift",
        "alt" | "option" | "alt_l" | "alt_r" => "Alt",
        "meta" | "super" | "super_l" | "super_r" | "cmd" | "command" | "win" => "Meta",
        "capslock" | "caps_lock" => "CapsLock",
        f if f.len() <= 3
            && f.starts_with('f')
            && f[1..].parse::<u8>().is_ok_and(|n| (1..=12).contains(&n)) =>
        {
            return Some(format!("F{}", &f[1..]));
        }
        "numlock" => "NumLock",
        "scrolllock" => "ScrollLock",
        "contextmenu" => "ContextMenu",
        "pause" => "Pause",
        "printscreen" => "PrintScreen",
        "audiovolumeup" => "AudioVolumeUp",
        "audiovolumedown" => "AudioVolumeDown",
        "audiovolumemute" => "AudioVolumeMute",
        _ => return None,
    };
    Some(k.to_string())
}

/// A chord (`ctrl+shift+Left`, `Return`, `a`): its modifiers and its key; `None` when a part is
/// unknown. A chord of modifiers only (`shift`) is that modifier's key.
pub fn chord(spec: &str) -> Option<(Mods, String)> {
    agent_chord(spec).ok()
}

/// Parse an agent chord, identifying the first invalid part and whether it was a modifier.
pub fn agent_chord(spec: &str) -> Result<(Mods, String), (&str, bool)> {
    let mut held = Mods::default();
    let (prefix, key) = match spec {
        "+" => return Ok((held, "+".into())),
        _ if spec.ends_with("++") => (&spec[..spec.len() - 2], "+"),
        _ => match spec.rsplit_once('+') {
            Some(parts) => parts,
            None => return Ok((held, known_key(spec).ok_or((spec, false))?)),
        },
    };
    for m in prefix.split('+') {
        held = held.with(m).ok_or((m, true))?;
    }
    Ok((held, known_key(key).ok_or((key, false))?))
}

fn attr(cx: &Cx<'_, '_, '_>, id: NodeId, name: &str) -> Option<String> {
    cx.dom().get(id)?.attr(name).map(str::to_string)
}

fn tag(cx: &Cx<'_, '_, '_>, id: NodeId) -> String {
    cx.dom()
        .get(id)
        .and_then(|n| n.local_name().map(str::to_string))
        .unwrap_or_default()
}

fn input_type(cx: &Cx<'_, '_, '_>, id: NodeId) -> String {
    pageon_dom::forms::input_type(&cx.dom(), id)
}

/// The centre of an element's box (viewport coordinates; 0,0 without a box).
fn center(cx: &Cx<'_, '_, '_>, el: NodeId) -> (f64, f64) {
    cx.realm.layout().client_rect(el).map_or((0.0, 0.0), |r| {
        (
            f64::from(r.x) + f64::from(r.width) / 2.0,
            f64::from(r.y) + f64::from(r.height) / 2.0,
        )
    })
}

/// Fires a trusted mouse (or pointer) event; returns `false` if it was cancelled.
pub(super) fn mouse(
    cx: &mut Cx<'_, '_, '_>,
    el: NodeId,
    ty: &str,
    point: (f64, f64),
    related: Option<NodeId>,
) -> R<bool> {
    if ty == "pointerdown" {
        // A press outside an open auto popover closes it (light dismiss).
        crate::dom::popover::light_dismiss(cx, el)?;
        cx.st().capture = pointer::Capture::press();
    }
    match ty {
        "pointerdown" => cx.dom_mut().point(pageon_dom::Pointed::Press, Some(el)),
        "pointerup" => cx.dom_mut().point(pageon_dom::Pointed::Press, None),
        _ => {}
    }
    let click = matches!(ty, "auxclick" | "contextmenu");
    let pointer = click || ty.contains("pointer");
    let bubbles = !ty.ends_with("enter") && !ty.ends_with("leave");
    let cancelable = bubbles && !ty.ends_with("capture");
    // The button is down from the press until the release (moves while dragging carry it).
    let pressed = matches!(ty, "mousedown" | "pointerdown")
        || (ty.ends_with("move") && cx.st().pressed.is_some());
    let page_offset = crate::dom::scroll::offset(cx, crate::dom::scroll::Scroller::Viewport);
    cx.st().scroll.pointer = Some(point);
    let (mods, button, clicks) = {
        let st = cx.st();
        (st.mods.tuple(), st.button, st.click_count.max(1))
    };
    let data = EventData {
        ty: ty.into(),
        bubbles,
        cancelable,
        composed: true,
        initialized: true,
        trusted: true,
        time: now(cx),
        view: Some(Obj::Window),
        ui_detail: if matches!(
            ty,
            "mousedown" | "mouseup" | "auxclick" | "dblclick" | "contextmenu"
        ) {
            i32::from(clicks)
        } else {
            0
        },
        input: InputData {
            client: point,
            screen: (point.0 as i32, point.1 as i32),
            mods,
            // A pointer event that changes no button names none.
            button: (
                if !pointer || click || matches!(ty, "pointerdown" | "pointerup") {
                    button.code()
                } else {
                    -1
                },
                if pressed { button.mask() } else { 0 },
            ),
            pointer: pointer.then(|| {
                Box::new(Pointer {
                    id: pointer::ID,
                    kind: "mouse".into(),
                    primary: !click,
                    pressure: (if pressed { 0.5 } else { 0.0 }, 0.0),
                    ..Pointer::default()
                })
            }),
            page_offset,
            ..InputData::default()
        },
        related: related.map(Target::Node),
        ..EventData::default()
    };
    let iface = if pointer {
        Iface::PointerEvent
    } else {
        Iface::MouseEvent
    };
    let e = cx.alloc(iface, Slot::Event(Box::new(data)));
    dispatch(cx, Target::Node(el), e)
}

/// A trusted, cancelable `wheel` event at `el` (pixel deltas); `false` if it was cancelled.
pub(crate) fn wheel_event(
    cx: &mut Cx<'_, '_, '_>,
    el: NodeId,
    point: (f64, f64),
    dx: f64,
    dy: f64,
) -> R<bool> {
    let page_offset = crate::dom::scroll::offset(cx, crate::dom::scroll::Scroller::Viewport);
    let mods = cx.st().mods.tuple();
    let data = EventData {
        ty: "wheel".into(),
        bubbles: true,
        cancelable: true,
        composed: true,
        initialized: true,
        trusted: true,
        time: now(cx),
        input: InputData {
            client: point,
            screen: (point.0 as i32, point.1 as i32),
            page_offset,
            delta: (dx, dy, 0.0, 0),
            mods,
            ..InputData::default()
        },
        ..EventData::default()
    };
    let e = cx.alloc(Iface::WheelEvent, Slot::Event(Box::new(data)));
    dispatch(cx, Target::Node(el), e)
}

/// The element input at `point` (default: the centre of `el`) goes to: the topmost element
/// there when it is `el` or inside it (a link inside a tab, a button inside a header), else
/// `el` itself.
fn target_at(cx: &Cx<'_, '_, '_>, el: NodeId, point: Option<(f64, f64)>) -> (NodeId, (f64, f64)) {
    let p = point.unwrap_or_else(|| center(cx, el));
    let hit = cx.realm.layout().element_at(p.0 as f32, p.1 as f32);
    let inside = hit.filter(|&h| h == el || cx.dom().flat_ancestors(h).any(|a| a == el));
    (inside.unwrap_or(el), p)
}

/// Moves the pointer onto `el` (at `point`, default its centre): `out`/`leave` on the previous
/// element, `over`/`enter` and `move` on the new one.
///
/// An element that has captured the pointer gets them in place of `el`.
pub fn hover(cx: &mut Cx<'_, '_, '_>, el: NodeId, point: Option<(f64, f64)>) -> R<()> {
    let (el, p) = target_at(cx, el, point);
    let el = pointer::captured(cx, p)?.unwrap_or(el);
    pointer_over(cx, el, p)?;
    mouse(cx, el, "pointermove", p, None)?;
    if !cx.st().capture.silent {
        mouse(cx, el, "mousemove", p, None)?;
    }
    Ok(())
}

/// The pointer is over `el` from now on: `out` on the element it was over, `leave` on each it
/// is no longer inside of, inner ones first, `over` on `el`, and `enter` on each it is newly
/// inside of, outer ones first.
///
/// Of an element that is gone nothing is left but the ones around it: `el` then only gets its
/// `over`.
fn pointer_over(cx: &mut Cx<'_, '_, '_>, el: NodeId, p: (f64, f64)) -> R<()> {
    let from = cx.dom().pointed(pageon_dom::Pointed::Hover);
    let told = cx.st().over.replace(el);
    if from == Some(el) && told == from {
        return Ok(());
    }
    cx.dom_mut().point(pageon_dom::Pointed::Hover, Some(el));
    let (left, entered) = {
        let dom = cx.dom();
        let around = |n: NodeId| -> Vec<NodeId> {
            std::iter::once(n)
                .chain(dom.flat_ancestors(n))
                .filter(|&n| crate::dom::is_element(&dom, n))
                .collect()
        };
        let (mut left, mut entered) = (from.map(around).unwrap_or_default(), around(el));
        while left.last().is_some() && left.last() == entered.last() {
            left.pop();
            entered.pop();
        }
        entered.reverse();
        (left, entered)
    };
    for kind in ["pointer", "mouse"] {
        if let Some(old) = from.filter(|&o| told == from && cx.dom().get(o).is_some()) {
            mouse(cx, old, &format!("{kind}out"), p, Some(el))?;
        }
        for &n in &left {
            if cx.dom().get(n).is_some() {
                mouse(cx, n, &format!("{kind}leave"), p, Some(el))?;
            }
        }
        mouse(cx, el, &format!("{kind}over"), p, from)?;
        for &n in &entered {
            if cx.dom().get(n).is_some() {
                mouse(cx, n, &format!("{kind}enter"), p, from)?;
            }
        }
    }
    Ok(())
}

/// Gives `el` the focus; a part of an editor cannot have it, so the editor gets it. Returns
/// whether it is there now.
pub(crate) fn focus_on(cx: &mut Cx<'_, '_, '_>, el: NodeId) -> R<bool> {
    let to = {
        let dom = cx.dom();
        match super::editing::editing_host(&dom, el) {
            Some(host) if !takes_focus(&dom, el) => host,
            _ => el,
        }
    };
    move_focus(cx, Some(to))?;
    Ok(cx.dom().focused() == Some(to))
}

/// The button goes down on `el`: `pointerdown`, then what follows unless the page cancels it:
/// `mousedown`, the focus and, with the primary button, the caret.
fn button_down(cx: &mut Cx<'_, '_, '_>, el: NodeId, p: (f64, f64)) -> R<()> {
    // Of an element that goes away meanwhile, the nearest one around it gets the rest.
    let around: Vec<NodeId> = {
        let dom = cx.dom();
        std::iter::once(el).chain(dom.flat_ancestors(el)).collect()
    };
    if !mouse(cx, el, "pointerdown", p, None)? {
        cx.st().capture.silent = true;
        return Ok(());
    }
    let there = |cx: &Cx<'_, '_, '_>| {
        let dom = cx.dom();
        around.iter().copied().find(|&n| dom.is_connected(n))
    };
    let Some(el) = there(cx) else {
        return Ok(());
    };
    if !mouse(cx, el, "mousedown", p, None)? {
        return Ok(());
    }
    let mut target = there(cx);
    while let Some(t) = target {
        if focusable(cx, t) {
            break;
        }
        target = cx.dom().flat_parent(t);
    }
    move_focus(cx, target)?;
    let (button, count, shift) = {
        let st = cx.st();
        (st.button, st.click_count.max(1), st.mods.shift)
    };
    if button == Button::Left {
        crate::dom::editing::pointer_down(cx, p.0, p.1, u32::from(count), shift)?;
    }
    Ok(())
}

/// Presses and releases the button on `el`, which the pointer is moved onto. Gives the
/// element to click: the page may cover or remove `el` meanwhile, and the release goes to
/// what is under the pointer then.
fn press_and_release(cx: &mut Cx<'_, '_, '_>, el: NodeId, p: (f64, f64)) -> R<Option<NodeId>> {
    hover(cx, el, Some(p))?;
    // An element that is not under the pointer (it is covered, or a control behind its
    // label) gets both.
    let direct = under(cx, p) == Some(el);
    button_down(cx, el, p)?;
    let menu = cx.st().button == Button::Right;
    if menu && cx.dom().is_connected(el) {
        mouse(cx, el, "contextmenu", p, None)?;
    }
    let to = if direct { under(cx, p) } else { None };
    let to = to.unwrap_or(el);
    release(cx, el, to, p)
}

fn under(cx: &Cx<'_, '_, '_>, p: (f64, f64)) -> Option<NodeId> {
    cx.realm.layout().element_at(p.0 as f32, p.1 as f32)
}

/// A full trusted click at `point` (default: the element's centre), on the topmost element
/// there inside `el`: hover, `pointerdown`/`mousedown`, focus, `pointerup`/`mouseup`, then
/// `click` with its activation behaviour.
///
/// `false` when the click did not reach `el`: it moved or went away before the release.
pub fn click(cx: &mut Cx<'_, '_, '_>, el: NodeId, point: Option<(f64, f64)>) -> R<bool> {
    let (inner, p) = target_at(cx, el, point);
    let Some(n) = press_and_release(cx, inner, p)? else {
        return Ok(false);
    };
    let reached = n == inner || n == el || cx.dom().flat_ancestors(n).any(|a| a == el);
    click_with(cx, n, Click::Pointer(p))?;
    Ok(reached)
}

/// The release of a press on `pressed` over `released`: `pointerup` and `mouseup`. Gives the
/// element to click: the nearest that holds both, or the one that has captured the pointer.
fn release(
    cx: &mut Cx<'_, '_, '_>,
    pressed: NodeId,
    released: NodeId,
    point: (f64, f64),
) -> R<Option<NodeId>> {
    let to = release_only(cx, released, point)?;
    crate::dom::dialog::clicked_beside(cx, pressed, released, point)?;
    let dom = cx.dom();
    if to != released {
        return Ok(Some(to));
    }
    Ok(std::iter::once(released)
        .chain(dom.flat_ancestors(released))
        .find(|&a| a == pressed || dom.flat_ancestors(pressed).any(|b| b == a))
        .filter(|&n| crate::dom::is_element(&dom, n)))
}

/// `pointerup` and `mouseup`; gives the element that got them.
fn release_only(cx: &mut Cx<'_, '_, '_>, el: NodeId, point: (f64, f64)) -> R<NodeId> {
    let to = pointer::captured(cx, point)?.unwrap_or(el);
    pointer_over(cx, to, point)?;
    let silent = cx.st().capture.silent;
    mouse(cx, to, "pointerup", point, None)?;
    pointer::end(cx, point)?;
    if !silent {
        mouse(cx, to, "mouseup", point, None)?;
    }
    Ok(to)
}

/// Selects `text` inside `el` (the first occurrence): in a text control's value or in the
/// element's text, focusing the control or editing host. In how many places it is.
pub fn select_text(cx: &mut Cx<'_, '_, '_>, el: NodeId, text: &str) -> R<usize> {
    crate::dom::editing::select_text(cx, el, text)
}

/// Puts `text` on the session clipboard and pastes it into the focused element (Ctrl+V).
pub fn paste_text(cx: &mut Cx<'_, '_, '_>, text: &str) -> R<()> {
    {
        let mut sh = cx.realm.shared.borrow_mut();
        sh.clipboard = Some(crate::dom::editing::Clip {
            text: text.to_string(),
            ..Default::default()
        });
    }
    press_chord(cx, Mods::default().with("ctrl").unwrap_or_default(), "v")
}

/// A trusted click with any button, click count (1–3) and modifiers, as a person's: for the
/// primary button each click runs as [`click`] (`detail` counting up) and the second fires
/// `dblclick` (with `nth`, only the `count`-th click: a protocol client sends each one); the middle button fires `auxclick` (a link opens in a new tab), the secondary
/// `contextmenu` (no menu) then `auxclick`. Modifiers are on every event; a ctrl-, meta- or
/// shift-click on a link opens it in a new tab.
pub fn click_ex(
    cx: &mut Cx<'_, '_, '_>,
    el: NodeId,
    point: Option<(f64, f64)>,
    kind: ClickKind,
) -> R<()> {
    let ClickKind {
        button,
        count,
        mods,
        nth,
    } = kind;
    let saved = {
        let mut st = cx.st();
        let saved = (st.mods, st.button, st.click_count);
        st.mods = mods;
        st.button = button;
        saved
    };
    let r = click_ex_inner(cx, el, point, button, count.clamp(1, 3), nth);
    {
        let mut st = cx.st();
        (st.mods, st.button, st.click_count) = saved;
    }
    r
}

fn click_ex_inner(
    cx: &mut Cx<'_, '_, '_>,
    el: NodeId,
    point: Option<(f64, f64)>,
    button: Button,
    count: u8,
    nth: bool,
) -> R<()> {
    let (el, p) = target_at(cx, el, point);
    if button == Button::Left {
        for n in (if nth { count } else { 1 })..=count {
            cx.st().click_count = n;
            click(cx, el, Some(p))?;
            if n == 2 {
                mouse(cx, el, "dblclick", p, None)?;
            }
        }
        return Ok(());
    }
    cx.st().click_count = 1;
    let Some(el) = press_and_release(cx, el, p)? else {
        return Ok(());
    };
    if mouse(cx, el, "auxclick", p, None)? && button == Button::Middle {
        // The middle button's default on a link: open it in a new tab.
        let mut cur = Some(el);
        while let Some(c) = cur {
            let href = live_link(cx, c);
            if let Some(href) = href {
                follow_link(cx, c, &href, Some("_blank"));
                break;
            }
            cur = cx.dom().parent(c);
        }
    }
    Ok(())
}

/// Where a click on the link `el` goes. In an editor it goes nowhere: the link is text there.
fn live_link(cx: &Cx<'_, '_, '_>, el: NodeId) -> Option<String> {
    let dom = cx.dom();
    let href = dom.get(el)?.link()?;
    super::editing::editing_host(&dom, el)
        .is_none()
        .then(|| href.to_owned())
}

/// Whether an element has an activation behaviour: what a click does unless it is cancelled.
pub(crate) fn activates(cx: &Cx<'_, '_, '_>, el: NodeId) -> bool {
    let dom = cx.dom();
    dom.get(el).is_some_and(|n| {
        n.link().is_some()
            || n.namespace() == Some(pageon_dom::Namespace::Html)
                && match n.local_name() {
                    Some("button" | "input" | "label") => true,
                    Some("summary") => dom
                        .parent(el)
                        .and_then(|p| dom.get(p))
                        .is_some_and(|p| p.is_html("details")),
                    _ => false,
                }
    })
}

/// A checkbox or radio button that a click has changed before its listeners run.
pub(crate) struct Toggled {
    el: NodeId,
    checked: bool,
    mixed: bool,
    /// The radio button that was on.
    was: Option<NodeId>,
    /// `input` and `change` follow.
    pub(super) changed: bool,
}

/// Changes a checkbox or a radio button for a click that begins.
pub(crate) fn toggle(cx: &mut Cx<'_, '_, '_>, el: NodeId) -> Option<Toggled> {
    use crate::dom::html_input_element::{checked, set_checked_state};
    let radio = match tag(cx, el).as_str() {
        "input" => match input_type(cx, el).as_str() {
            "checkbox" => false,
            "radio" => true,
            _ => return None,
        },
        _ => return None,
    };
    let before = checked(cx, el);
    let was = if radio && !before {
        let dom = cx.dom();
        pageon_dom::forms::radio_group(&dom, el)
            .into_iter()
            .find(|&r| pageon_dom::forms::checked(&dom, r))
    } else {
        None
    };
    let mixed = !radio && cx.dom().control(el).is_some_and(|c| c.indeterminate);
    set_checked_state(cx, el, radio || !before);
    if !radio {
        cx.dom_mut().control_mut(el).indeterminate = false;
    }
    Some(Toggled {
        el,
        checked: before,
        mixed,
        was,
        changed: !(radio && before),
    })
}

impl Toggled {
    /// The click was cancelled.
    pub(crate) fn undo(self, cx: &mut Cx<'_, '_, '_>) {
        use crate::dom::html_input_element::set_checked_state;
        set_checked_state(cx, self.el, self.checked);
        cx.dom_mut().control_mut(self.el).indeterminate = self.mixed;
        if let Some(was) = self.was {
            set_checked_state(cx, was, true);
        }
    }
}

/// What the element `c` does after a click on `target`, itself or inside it.
pub(crate) fn activate(
    cx: &mut Cx<'_, '_, '_>,
    target: Target,
    c: NodeId,
    toggled: Option<Toggled>,
) -> R<()> {
    if let Some(t) = toggled {
        if t.changed && cx.dom().is_connected(c) {
            fire(cx, Target::Node(c), "input", true, false)?;
            fire(cx, Target::Node(c), "change", true, false)?;
        }
        return Ok(());
    }
    let href = live_link(cx, c);
    if let Some(href) = href {
        follow_link(cx, c, &href, attr(cx, c, "target").as_deref());
        return Ok(());
    }
    match tag(cx, c).as_str() {
        "button" if !pageon_dom::forms::disabled(&cx.dom(), c) => {
            match (crate::dom::html_button_element::kind(cx, c), form_of(cx, c)) {
                ("submit", Some(form)) => return submit_form(cx, form, Some(c), true),
                ("reset", Some(form)) => return reset_form(cx, form),
                // In a form, a command needs `type=button`.
                ("button", Some(_)) if !button_type(cx, c) => return Ok(()),
                _ => {}
            }
            if !crate::dom::commands::invoke(cx, c)? {
                crate::dom::popover::invoke(cx, c)?;
            }
        }
        "input" if !pageon_dom::forms::disabled(&cx.dom(), c) => {
            match (input_type(cx, c).as_str(), form_of(cx, c)) {
                ("submit" | "image", Some(form)) => return submit_form(cx, form, Some(c), true),
                ("reset", Some(form)) => return reset_form(cx, form),
                // A file input opens the file chooser (filled by an upload).
                ("file", _) => cx.st().chooser = Some(c),
                ("button" | "submit" | "reset" | "image", _) => {
                    crate::dom::popover::invoke(cx, c)?;
                }
                _ => {}
            }
        }
        "label" => {
            let Target::Node(el) = target else {
                return Ok(());
            };
            // A click on a control inside the label is that control's.
            let own = {
                let dom = cx.dom();
                std::iter::once(el)
                    .chain(dom.ancestors(el))
                    .take_while(|&n| n != c)
                    .any(|n| labelable(&dom, n))
            };
            if !own && let Some(control) = label_control(cx, c) {
                let at = center(cx, control);
                return click_with(cx, control, Click::Pointer(at));
            }
        }
        "summary" => {
            let parent = cx.dom().parent(c);
            if let Some(details) = parent.filter(|&d| tag(cx, d) == "details") {
                if attr(cx, details, "open").is_some() {
                    let _ = cx.dom_mut().remove_attr(details, "open");
                } else {
                    let _ = cx.dom_mut().set_attr(details, "open", "");
                }
                fire(cx, Target::Node(details), "toggle", false, false)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// Whether a button says `type=button`.
fn button_type(cx: &Cx<'_, '_, '_>, button: NodeId) -> bool {
    attr(cx, button, "type").is_some_and(|t| t.eq_ignore_ascii_case("button"))
}

/// An option of a `<select>`.
struct Choice {
    node: NodeId,
    /// What a person reads: its `label`, else its text.
    label: String,
    text: String,
    disabled: bool,
}

/// The options of a `<select>`, in tree order.
fn options(cx: &Cx<'_, '_, '_>, el: NodeId) -> Vec<Choice> {
    let dom = cx.dom();
    let off = |n: NodeId| dom.get(n).is_some_and(|x| x.attr("disabled").is_some());
    let grouped_off = |o: NodeId| {
        dom.parent(o)
            .is_some_and(|p| dom.get(p).is_some_and(|x| x.is_html("optgroup")) && off(p))
    };
    dom.traverse(el)
        .filter_map(|e| match e {
            Edge::Enter(o) => dom.get(o).filter(|x| x.is_html("option")).map(|x| (o, x)),
            Edge::Leave(_) => None,
        })
        .map(|(node, x)| {
            let text = dom.text(node);
            let text = text.split_ascii_whitespace().collect::<Vec<_>>().join(" ");
            let label = x.attr("label").filter(|l| !l.trim().is_empty());
            Choice {
                node,
                label: label.map_or_else(|| text.clone(), |l| l.trim().to_string()),
                text,
                disabled: off(node) || grouped_off(node),
            }
        })
        .collect()
}

/// Why nothing was selected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotSelected {
    /// No option has these values or labels.
    Missing(Vec<String>),
    /// The option is disabled.
    Disabled(String),
    /// Several options have this label: their values.
    Several(String, Vec<String>),
}

/// Selects the options of a `<select>` matching `values`, then fires `input` and `change`. What a
/// person reads comes first: the label, then the text, then the value, which a page may use for
/// another option. An enabled one is meant before a disabled one with the same label.
pub fn select(
    cx: &mut Cx<'_, '_, '_>,
    el: NodeId,
    values: &[String],
) -> R<Result<(), NotSelected>> {
    let options = options(cx, el);
    let mut read = Vec::with_capacity(options.len());
    for o in &options {
        read.push(crate::dom::html_option_element::get_value(
            cx,
            Obj::Node(o.node),
        )?);
    }
    let mut chosen = Vec::new();
    let mut missing = Vec::new();
    for want in values {
        let label = want.trim();
        let by: [&dyn Fn(usize) -> bool; 3] = [
            &|i| options[i].label == label,
            &|i| options[i].text == label,
            &|i| read[i] == *want,
        ];
        let named = by.iter().find_map(|by| {
            let all: Vec<usize> = (0..options.len()).filter(|&i| by(i)).collect();
            (!all.is_empty()).then_some(all)
        });
        let Some(named) = named else {
            missing.push(want.clone());
            continue;
        };
        let mut open = named.iter().filter(|&&i| !options[i].disabled);
        let Some(&first) = open.next() else {
            return Ok(Err(NotSelected::Disabled(options[named[0]].label.clone())));
        };
        let mut values = vec![read[first].clone()];
        values.extend(open.map(|&i| read[i].clone()));
        values.dedup();
        if values.len() > 1 {
            return Ok(Err(NotSelected::Several(want.clone(), values)));
        }
        chosen.push(options[first].node);
    }
    if !missing.is_empty() {
        return Ok(Err(NotSelected::Missing(missing)));
    }
    move_focus(cx, Some(el))?;
    let multiple = attr(cx, el, "multiple").is_some();
    if multiple {
        for o in &options {
            crate::dom::html_option_element::set_selected_state(cx, o.node, false);
        }
    }
    for o in chosen {
        crate::dom::html_option_element::set_selected_state(cx, o, true);
    }
    changed(cx, el)?;
    Ok(Ok(()))
}

/// The labels of the options of a `<select>` that can be chosen.
pub fn option_labels(cx: &Cx<'_, '_, '_>, el: NodeId) -> Vec<String> {
    let free = options(cx, el).into_iter().filter(|o| !o.disabled);
    free.map(|o| o.label).collect()
}
