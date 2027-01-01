//! User input dispatched by the engine (trusted events) and the browser's default actions:
//! pointer and mouse sequences, focus, typing, keys, `<select>`, hover; link navigation, form
//! submission, labels, `<details>`. Navigations are recorded on the realm and performed by the
//! caller after the task (never inside a V8 callback).

use super::events::now;
use pageon_dom::{Edge, NodeId};

use pageon_net::csp::{Code, Pass};

use crate::cv::{Cx, Obj, R};
use crate::dom::event_target::{Click, click_with, dispatch, fire, move_focus};
use crate::dom::navigation::{Ask, By};
use crate::dom::pointer;
use crate::generated::Iface;
use crate::realm::{EventData, InputData, NavRequest, Pointer, Slot, Target};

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

/// Whether an element takes focus when it is clicked: also one inside an editing host.
pub(crate) fn focusable(cx: &Cx<'_, '_, '_>, id: NodeId) -> bool {
    use super::html_or_svg_or_math_ml_element::{reachable, takes_focus};
    let takes = {
        let dom = cx.dom();
        takes_focus(&dom, id) || super::editing::editing_host(&dom, id).is_some()
    };
    takes && reachable(cx, id)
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
/// element's text, focusing the control or editing host. `false` when it is not there.
pub fn select_text(cx: &mut Cx<'_, '_, '_>, el: NodeId, text: &str) -> R<bool> {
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
            let href = cx.dom().get(c).and_then(|n| n.link().map(str::to_owned));
            if let Some(href) = href {
                follow_link(cx, c, &href, Some("_blank"));
                break;
            }
            cur = cx.dom().parent(c);
        }
    }
    Ok(())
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
    changed: bool,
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
    let href = cx.dom().get(c).and_then(|n| n.link().map(str::to_owned));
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

/// The control a `<label>` labels (`for`, or its first labelable descendant).
fn label_control(cx: &Cx<'_, '_, '_>, label: NodeId) -> Option<NodeId> {
    let dom = cx.dom();
    if let Some(id) = dom.get(label)?.attr("for") {
        return dom
            .find_by_id(dom.root_of(label), id)
            .filter(|&n| labelable(&dom, n));
    }
    dom.traverse(label).find_map(|e| match e {
        Edge::Enter(n) if n != label && labelable(&dom, n) => Some(n),
        _ => None,
    })
}

/// Whether a `<label>` can name the element.
fn labelable(dom: &pageon_dom::Dom, n: NodeId) -> bool {
    dom.get(n)
        .filter(|x| x.namespace() == Some(pageon_dom::Namespace::Html))
        .is_some_and(|x| match x.local_name() {
            Some("input") => !(x.attr("type")).is_some_and(|t| t.eq_ignore_ascii_case("hidden")),
            Some("button" | "select" | "textarea" | "meter" | "output" | "progress") => true,
            _ => pageon_dom::forms::is_form_associated(dom, n),
        })
}

/// The form owner of a control (`form` attribute, or the nearest ancestor form).
pub(crate) fn form_of(cx: &Cx<'_, '_, '_>, el: NodeId) -> Option<NodeId> {
    pageon_dom::forms::owner(&cx.dom(), el)
}

fn base_url(cx: &Cx<'_, '_, '_>) -> Option<url::Url> {
    crate::dom::document_base(cx)
}

/// The referrer policy that a link or form asks for.
fn referrer_of(cx: &Cx<'_, '_, '_>, el: NodeId) -> Option<pageon_net::ReferrerPolicy> {
    cx.dom().get(el).and_then(crate::policy::referrer_of)
}

fn follow_link(cx: &mut Cx<'_, '_, '_>, link: NodeId, href: &str, target: Option<&str>) {
    let href = href.trim();
    if let Some(code) = href.strip_prefix("javascript:") {
        run_javascript_url(cx, code);
        return;
    }
    let Some(url) = base_url(cx).and_then(|b| b.join(href).ok()) else {
        return;
    };
    let by = By {
        source: Some(link),
        ..By::default()
    };
    if let Some(name) = attr(cx, link, "download") {
        let ask = Ask {
            download: Some(name.clone()),
            ..Ask::by("push", url.as_str(), &by)
        };
        if !super::navigation::ask(cx, ask) {
            return;
        }
        if crate::frames::save(cx, &url, &name) {
            super::navigation::stop(cx);
            return;
        }
    }
    let request = NavRequest {
        referrer: referrer_of(cx, link),
        ..NavRequest::get(url.to_string(), false)
    };
    let mods = cx.st().mods;
    let new_tab = mods.ctrl || mods.meta || mods.shift || cx.st().button == Button::Middle;
    match (new_tab, chosen(cx, target)) {
        (true, _) | (_, Chosen::Window) => {
            if !crate::dom::sandbox_blocks(cx, |s| s.popups, "allow-popups", "opening a new window")
            {
                let target = if new_tab { Some("_blank") } else { target };
                open(cx, link, request, target);
            }
        }
        (_, Chosen::Frame(to)) => {
            crate::frames::go(cx, to, request);
        }
        (_, Chosen::This) => navigate(cx, url.as_str(), false, by),
    }
}

/// Opens a window for a link or a form. `_blank` gives it no opener unless `rel` asks for one.
fn open(cx: &mut Cx<'_, '_, '_>, el: NodeId, request: NavRequest, target: Option<&str>) {
    let name = target.map(str::trim).unwrap_or_default();
    let blank = name.eq_ignore_ascii_case("_blank");
    let rel = attr(cx, el, "rel").unwrap_or_default();
    let has = |k: &str| rel.split_whitespace().any(|r| r.eq_ignore_ascii_case(k));
    let opener = !has("noopener") && !has("noreferrer") && (!blank || has("opener"));
    let name = if blank { "" } else { name };
    if opener
        && let Some(w) = crate::frames::window::opened(cx, name)
        && request.method == "GET"
    {
        crate::frames::window::go(cx, w, request);
        return;
    }
    let _ = crate::frames::open_window(cx, request, name, opener);
}

/// Where a link or form with this `target` navigates (HTML "choose a navigable").
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Chosen {
    /// This document (no target, `_self`; `_parent` and `_top` of the tab's document).
    This,
    /// A new window: `_blank`, or a name no frame has.
    Window,
    /// Another window of the page, by its context: it goes there, and this document stays.
    Frame(u32),
}

pub(crate) fn chosen(cx: &mut Cx<'_, '_, '_>, target: Option<&str>) -> Chosen {
    let t = target.map(str::trim).unwrap_or_default();
    if t.is_empty() || t.eq_ignore_ascii_case("_self") {
        return Chosen::This;
    }
    let (parent, top) = (
        t.eq_ignore_ascii_case("_parent"),
        t.eq_ignore_ascii_case("_top"),
    );
    if parent || top {
        let (frames, own) = crate::frames::frame_of(cx);
        let f = frames.borrow();
        return match f.entries.get(own as usize).and_then(|e| e.parent) {
            Some(p) => Chosen::Frame(if top { 0 } else { p }),
            None => Chosen::This,
        };
    }
    if t.eq_ignore_ascii_case("_blank") {
        return Chosen::Window;
    }
    crate::frames::named(cx, t).map_or(Chosen::Window, Chosen::Frame)
}

/// Runs the code of a `javascript:` URL (`javascript:void(0)` does nothing).
fn run_javascript_url(cx: &mut Cx<'_, '_, '_>, code: &str) {
    if cx.st().scripting_disabled() {
        return;
    }
    let code = percent_encoding::percent_decode_str(code).decode_utf8_lossy();
    let address = format!("javascript:{code}");
    if !(cx.realm).may_run(Code::Address, &address, &Pass::default()) {
        return;
    }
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
            let err = crate::engine::page_error(tc, ex, msg);
            cx.realm.shared.borrow_mut().push_error(err);
        }
    }
}

/// Asks for a navigation of this document (the last request of a task wins). A change of the
/// fragment only is handled in place (`popstate`, then `hashchange` in a task).
pub(crate) fn navigate(cx: &mut Cx<'_, '_, '_>, url: &str, replace: bool, by: By) {
    let current = cx.st().url.clone();
    let replace = replace || (current == url && !by.push);
    if let (Ok(a), Ok(b)) = (url::Url::parse(&current), url::Url::parse(url))
        && b.fragment().is_some()
        && a[..url::Position::AfterQuery] == b[..url::Position::AfterQuery]
    {
        let kind = if replace { "replace" } else { "push" };
        cx.st().history.asked = None;
        let ask = Ask {
            same: true,
            hash: current != url,
            ..Ask::by(kind, url, &by)
        };
        if !super::navigation::ask(cx, ask) {
            return;
        }
        let shared = by
            .shared
            .unwrap_or_else(|| cx.st().history.current().shared.clone());
        crate::dom::session::commit(cx, url, None, shared, replace);
        let _ = crate::dom::session::moved(cx, &current, url);
        crate::dom::scroll::to_fragment(cx, b.fragment().unwrap_or_default());
        return;
    }
    let request = NavRequest {
        shared: by.shared.clone().flatten(),
        referrer: by.source.and_then(|el| referrer_of(cx, el)),
        ..NavRequest::get(url.to_string(), replace)
    };
    super::navigation::leave(cx, request, by);
}

/// Submits a form (`submitter` is the button, if any). `event`: fire `submit` first, which can
/// cancel (`requestSubmit`, buttons, implicit submission); `submit()` does not.
pub(crate) fn submit_form(
    cx: &mut Cx<'_, '_, '_>,
    form: NodeId,
    submitter: Option<NodeId>,
    event: bool,
) -> R<()> {
    // One that is in no document sends nothing.
    if !cx.dom().is_connected(form) {
        return Ok(());
    }
    // Interactive validation (HTML): unless `novalidate` or the submitter's `formnovalidate`.
    let validate = event
        && attr(cx, form, "novalidate").is_none()
        && submitter.is_none_or(|s| attr(cx, s, "formnovalidate").is_none());
    if validate && !crate::dom::validation::interactive(cx, form)? {
        return Ok(());
    }
    if event && !crate::dom::submit_event::fire(cx, form, submitter)? {
        return Ok(());
    }
    let pick = |cx: &Cx<'_, '_, '_>, sub: &str, own: &str| {
        submitter
            .and_then(|s| attr(cx, s, sub))
            .or_else(|| attr(cx, form, own))
    };
    let method = pick(cx, "formmethod", "method")
        .map(|m| m.to_ascii_lowercase())
        .unwrap_or_else(|| "get".into());
    if method == "dialog" {
        let dialog = cx
            .dom()
            .ancestors(form)
            .find(|&a| cx.dom().get(a).is_some_and(|n| n.is_html("dialog")));
        if let Some(d) = dialog {
            let rv = submitter.and_then(|s| attr(cx, s, "value"));
            crate::dom::dialog::close(cx, d, rv, submitter)?;
        }
        return Ok(());
    }
    if crate::dom::sandbox_blocks(cx, |s| s.forms, "allow-forms", "form submission") {
        return Ok(());
    }
    let Some(base) = base_url(cx) else {
        return Ok(());
    };
    let action = pick(cx, "formaction", "action").unwrap_or_default();
    let Ok(mut url) = base.join(action.trim()) else {
        return Ok(());
    };
    let policies = cx.st().client.policies.clone();
    let refused = policies.form(&url, &url);
    if !refused.is_empty() {
        for v in refused {
            policies.refuse(v);
        }
        return Ok(());
    }
    let Some(entries) = crate::dom::urls::entry_list(cx, form, submitter)? else {
        return Ok(());
    };
    let name = pick(cx, "formtarget", "target");
    let target = chosen(cx, name.as_deref());
    let replace = super::navigation::early(cx);
    if method == "post" {
        let enctype = pick(cx, "formenctype", "enctype")
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        let (body, ct) = if enctype == "multipart/form-data" {
            crate::dom::bodies::multipart(cx, &entries)
        } else {
            (
                crate::dom::urls::serialize_entries(&entries).into_bytes(),
                "application/x-www-form-urlencoded".to_string(),
            )
        };
        let post = NavRequest {
            method: "POST".into(),
            body,
            content_type: Some(ct),
            form: true,
            referrer: referrer_of(cx, form),
            ..NavRequest::get(url.to_string(), replace)
        };
        let by = By {
            source: Some(submitter.unwrap_or(form)),
            form: Some(entries),
            ..By::default()
        };
        send(cx, form, target, post, name.as_deref(), by);
        return Ok(());
    }
    let query = crate::dom::urls::serialize_entries(&entries);
    url.set_query(Some(&query));
    let request = NavRequest {
        form: true,
        referrer: referrer_of(cx, form),
        ..NavRequest::get(url.to_string(), replace)
    };
    let by = By {
        source: Some(submitter.unwrap_or(form)),
        ..By::default()
    };
    send(cx, form, target, request, name.as_deref(), by);
    Ok(())
}

/// Sends a form's request to the window it names.
fn send(
    cx: &mut Cx<'_, '_, '_>,
    form: NodeId,
    to: Chosen,
    request: NavRequest,
    name: Option<&str>,
    by: By,
) {
    match to {
        Chosen::Window => open(cx, form, request, name),
        Chosen::Frame(to) => crate::frames::go(cx, to, request),
        Chosen::This => super::navigation::submit(cx, request, by),
    }
}

/// Gives a file input its files.
pub(crate) fn put_files(
    cx: &mut Cx<'_, '_, '_>,
    el: NodeId,
    files: Vec<std::rc::Rc<crate::dom::blobs::BlobData>>,
) {
    let names = files
        .iter()
        .filter_map(|f| Some(f.file.as_ref()?.0.clone()))
        .collect();
    cx.dom_mut().control_mut(el).files = names;
    if files.is_empty() {
        cx.st().files.remove(&el);
    } else {
        cx.st().files.insert(el, files);
    }
}

/// Sets a file input's files as a person picking them does: `input`, then `change`.
pub(crate) fn set_files(
    cx: &mut Cx<'_, '_, '_>,
    el: NodeId,
    files: Vec<crate::dom::blobs::BlobData>,
) -> R<()> {
    put_files(cx, el, files.into_iter().map(std::rc::Rc::new).collect());
    input_event(cx, el, "input", false)?;
    input_event(cx, el, "change", false)?;
    Ok(())
}

/// Resets a form (HTML): fires `reset` (cancelable); then each control returns to its default
/// value, checkedness and selectedness, user validity is cleared, and form-associated custom
/// elements get `formResetCallback`.
pub(crate) fn reset_form(cx: &mut Cx<'_, '_, '_>, form: NodeId) -> R<()> {
    if !fire(cx, Target::Node(form), "reset", true, true)? {
        return Ok(());
    }
    let controls = pageon_dom::forms::listed(&cx.dom(), form);
    for c in controls {
        put_files(cx, c, Vec::new());
        crate::dom::written::output::reset(cx, c)?;
        let (select, face) = {
            let dom = cx.dom();
            (
                dom.get(c).is_some_and(|n| n.is_html("select")),
                pageon_dom::forms::is_form_associated(&dom, c),
            )
        };
        {
            let mut dom = cx.dom_mut();
            let st = dom.control_mut(c);
            st.value = None;
            st.before_edit = None;
            st.checked = None;
            st.selection = None;
            st.from_vault = false;
            st.user_edited = false;
            st.user_validity = false;
        }
        if select {
            let options: Vec<NodeId> = {
                let dom = cx.dom();
                dom.traverse(c)
                    .filter_map(|e| match e {
                        Edge::Enter(o) if dom.get(o).is_some_and(|n| n.is_html("option")) => {
                            Some(o)
                        }
                        _ => None,
                    })
                    .collect()
            };
            for o in options {
                cx.dom_mut().control_mut(o).selected = None;
            }
        }
        if face {
            crate::dom::custom_elements::form_reset(cx, c)?;
        }
    }
    Ok(())
}

// ----- keyboard -----

/// The keys of the US keyboard that are no letters and no digits: what each gives alone and
/// with Shift, its `code` and its legacy `keyCode`.
const SIGNS: [(char, char, &str, u32); 11] = [
    (';', ':', "Semicolon", 186),
    ('=', '+', "Equal", 187),
    (',', '<', "Comma", 188),
    ('-', '_', "Minus", 189),
    ('.', '>', "Period", 190),
    ('/', '?', "Slash", 191),
    ('`', '~', "Backquote", 192),
    ('[', '{', "BracketLeft", 219),
    ('\\', '|', "Backslash", 220),
    (']', '}', "BracketRight", 221),
    ('\'', '"', "Quote", 222),
];

/// `code` and legacy `keyCode` of a key, as on a US keyboard: editors tell the keys that move
/// and delete by them. Of a character which that keyboard has not: none.
fn key_info(key: &str) -> (String, u32) {
    let mut chars = key.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        // The digit whose key gives the sign with Shift.
        let c = ")!@#$%^&*("
            .find(c)
            .map_or(c, |i| char::from(b'0' + i as u8));
        return match c {
            'a'..='z' | 'A'..='Z' => (
                format!("Key{}", c.to_ascii_uppercase()),
                c.to_ascii_uppercase() as u32,
            ),
            '0'..='9' => (format!("Digit{c}"), c as u32),
            ' ' => ("Space".into(), 32),
            _ => SIGNS
                .iter()
                .find(|(alone, shifted, ..)| [*alone, *shifted].contains(&c))
                .map_or_else(Default::default, |(_, _, code, n)| ((*code).into(), *n)),
        };
    }
    let code = match key {
        "Enter" => 13,
        "Tab" => 9,
        "Backspace" => 8,
        "Escape" => 27,
        "ArrowLeft" => 37,
        "ArrowUp" => 38,
        "ArrowRight" => 39,
        "ArrowDown" => 40,
        "PageUp" => 33,
        "PageDown" => 34,
        "End" => 35,
        "Home" => 36,
        "Delete" => 46,
        "Insert" => 45,
        "Shift" => return ("ShiftLeft".into(), 16),
        "Control" => return ("ControlLeft".into(), 17),
        "Alt" => return ("AltLeft".into(), 18),
        "Meta" => return ("MetaLeft".into(), 91),
        "CapsLock" => 20,
        f if f.starts_with('F') && f[1..].parse::<u32>().is_ok() => {
            return (f.to_string(), 111 + f[1..].parse::<u32>().unwrap_or(1));
        }
        _ => 0,
    };
    (key.to_string(), code)
}

fn key_event(cx: &mut Cx<'_, '_, '_>, target: NodeId, ty: &str, key: &str) -> R<bool> {
    key_event_with(cx, target, ty, key, false)
}

fn key_event_with(
    cx: &mut Cx<'_, '_, '_>,
    target: NodeId,
    ty: &str,
    key: &str,
    repeat: bool,
) -> R<bool> {
    let (code, key_code) = key_info(key);
    let printable = key.chars().count() == 1;
    let char_code = if ty == "keypress" {
        if printable {
            key.chars().next().map_or(0, |c| c as u32)
        } else {
            13
        }
    } else {
        0
    };
    let mods = cx.st().mods.tuple();
    let data = EventData {
        ty: ty.into(),
        bubbles: true,
        cancelable: true,
        composed: true,
        initialized: true,
        trusted: true,
        time: now(cx),
        input: InputData {
            key: (key.to_string(), code),
            mods,
            repeat,
            legacy: (
                char_code,
                if ty == "keypress" {
                    char_code
                } else {
                    key_code
                },
            ),
            ..InputData::default()
        },
        ..EventData::default()
    };
    let e = cx.alloc(Iface::KeyboardEvent, Slot::Event(Box::new(data)));
    dispatch(cx, Target::Node(target), e)
}

/// Whether the element is a slider, a colour, a date or a time: keys do not write their
/// value, it is set, as dragging or picking ends in it.
pub(crate) fn takes_value(cx: &Cx<'_, '_, '_>, el: NodeId) -> bool {
    tag(cx, el) == "input"
        && matches!(
            input_type(cx, el).as_str(),
            "range" | "color" | "date" | "month" | "week" | "time" | "datetime-local"
        )
        && !pageon_dom::forms::disabled(&cx.dom(), el)
        && (matches!(input_type(cx, el).as_str(), "range" | "color")
            || attr(cx, el, "readonly").is_none())
}

/// Whether [`type_text`] writes the element: it is editable or its value is set.
pub(crate) fn takes_text(cx: &Cx<'_, '_, '_>, el: NodeId) -> bool {
    editable(cx, el).is_some() || takes_value(cx, el)
}

/// A text control's kind: `Some(true)` for `<input>`/`<textarea>`, `Some(false)` for
/// `contenteditable`, `None` when not editable.
pub(crate) fn editable(cx: &Cx<'_, '_, '_>, el: NodeId) -> Option<bool> {
    let t = tag(cx, el);
    let disabled = attr(cx, el, "disabled").is_some() || attr(cx, el, "readonly").is_some();
    match t.as_str() {
        "textarea" if !disabled => Some(true),
        "input" if !disabled => matches!(
            input_type(cx, el).as_str(),
            "text"
                | "search"
                | "email"
                | "url"
                | "tel"
                | "password"
                | "number"
                | "date"
                | "time"
                | "datetime-local"
                | "month"
                | "week"
        )
        .then_some(true),
        _ => super::editing::editing_host(&cx.dom(), el).map(|_| false),
    }
}

fn value_of(cx: &mut Cx<'_, '_, '_>, el: NodeId) -> R<String> {
    match tag(cx, el).as_str() {
        "input" => crate::dom::html_input_element::get_value(cx, Obj::Node(el)),
        "textarea" => crate::dom::html_text_area_element::get_value(cx, Obj::Node(el)),
        _ => Ok(cx.dom().text(el)),
    }
}

/// The fields for text that would be sent empty with the form of `el`, a submit button or a
/// field in which Enter is pressed.
pub(crate) fn empty_beside(cx: &mut Cx<'_, '_, '_>, el: NodeId) -> R<Vec<NodeId>> {
    let sends = match tag(cx, el).as_str() {
        "button" => crate::dom::html_button_element::kind(cx, el) == "submit",
        "input" => {
            matches!(input_type(cx, el).as_str(), "submit" | "image")
                || editable(cx, el) == Some(true)
        }
        _ => false,
    };
    let Some(form) = form_of(cx, el).filter(|_| sends) else {
        return Ok(Vec::new());
    };
    let fields = pageon_dom::forms::listed(&cx.dom(), form);
    let mut empty = Vec::new();
    for f in fields {
        if editable(cx, f) == Some(true) && value_of(cx, f)?.is_empty() {
            empty.push(f);
        }
    }
    Ok(empty)
}

fn input_event(cx: &mut Cx<'_, '_, '_>, el: NodeId, ty: &str, cancelable: bool) -> R<bool> {
    // A user edit (`tooLong`/`tooShort` apply) and a committed change (`:user-invalid`).
    match ty {
        "input" => cx.dom_mut().control_mut(el).user_edited = true,
        "change" => {
            let mut dom = cx.dom_mut();
            let c = dom.control_mut(el);
            c.user_validity = true;
            c.before_edit = None;
        }
        _ => {}
    }
    let data = EventData {
        ty: ty.into(),
        bubbles: true,
        cancelable,
        composed: true,
        initialized: true,
        trusted: true,
        time: now(cx),
        ..EventData::default()
    };
    let e = cx.alloc(Iface::Event, Slot::Event(Box::new(data)));
    dispatch(cx, Target::Node(el), e)
}

/// Ends the user's edit of a text control, as leaving it or Enter does: `change` fires when
/// the value differs from the one before the edit.
pub(crate) fn commit(cx: &mut Cx<'_, '_, '_>, el: NodeId) -> R<()> {
    let edited = {
        let dom = cx.dom();
        let before = dom.control(el).and_then(|c| c.before_edit.as_ref());
        before.is_some_and(|b| *b != pageon_dom::forms::value(&dom, el))
    };
    if edited {
        input_event(cx, el, "change", false)?;
    }
    Ok(())
}

/// A trusted `input` `InputEvent` of a fill (`insertReplacementText`).
fn edit_event(
    cx: &mut Cx<'_, '_, '_>,
    el: NodeId,
    ty: &str,
    cancelable: bool,
    input_type: &str,
    data: Option<String>,
) -> R<bool> {
    if ty == "input" {
        cx.dom_mut().control_mut(el).user_edited = true;
    }
    let ev = EventData {
        ty: ty.into(),
        bubbles: true,
        cancelable,
        composed: true,
        initialized: true,
        trusted: true,
        time: now(cx),
        input_kind: Some(Box::new((input_type.to_string(), data, false))),
        ..EventData::default()
    };
    let e = cx.alloc(Iface::InputEvent, Slot::Event(Box::new(ev)));
    dispatch(cx, Target::Node(el), e)
}

/// One typed character in an editable element: a line break or text at the selection.
fn type_char(cx: &mut Cx<'_, '_, '_>, el: NodeId, ch: char) -> R<()> {
    use crate::dom::editing::{Kind, edit};
    if ch == '\n' {
        match editable(cx, el) {
            Some(true) if tag(cx, el) != "textarea" => implicit_submit(cx, el),
            Some(true) => edit(cx, el, Kind::InsertLineBreak, None, false).map(|_| ()),
            _ => edit(cx, el, Kind::InsertParagraph, None, false).map(|_| ()),
        }
    } else {
        let mut b = [0u8; 4];
        edit(
            cx,
            el,
            Kind::InsertText,
            Some(ch.encode_utf8(&mut b)),
            false,
        )
        .map(|_| ())
    }
}

/// Types one character into `el`, which has the focus, at its selection.
pub(crate) fn type_key(cx: &mut Cx<'_, '_, '_>, el: NodeId, ch: char) -> R<()> {
    let key = if ch == '\n' {
        "Enter".to_string()
    } else {
        ch.to_string()
    };
    if key_event(cx, el, "keydown", &key)? && key_event(cx, el, "keypress", &key)? {
        type_char(cx, el, ch)?;
    }
    // Listeners may have moved the focus: the release goes where it is now.
    let to = cx.dom().focused().unwrap_or(el);
    key_event(cx, to, "keyup", &key).map(|_| ())
}

/// Begins to replace an editable element's content with `text`: everything in it is selected,
/// as a person selects all and types over it. `true`: nothing is left to type, the value is
/// set or the field is empty.
pub(crate) fn type_over(cx: &mut Cx<'_, '_, '_>, el: NodeId, text: &str) -> R<bool> {
    if takes_value(cx, el) {
        let value = pageon_dom::forms::sanitize(&cx.dom(), el, text.trim());
        fill(cx, el, &value)?;
        return Ok(true);
    }
    move_focus(cx, Some(el))?;
    crate::dom::editing::select_all(cx, Some(el))?;
    if text.is_empty() {
        use crate::dom::editing::{Kind, edit};
        edit(cx, el, Kind::DeleteBackward, None, false)?;
        commit(cx, el)?;
    }
    Ok(text.is_empty())
}

/// Fills an editable element as a password manager does: focus, the whole value at once,
/// `input` and `change`, and no key events, so no partial value ever exists in the page.
pub fn fill(cx: &mut Cx<'_, '_, '_>, el: NodeId, value: &str) -> R<()> {
    move_focus(cx, Some(el))?;
    if cx.dom().get(el).is_none() || value_of(cx, el)? == value {
        return Ok(());
    }
    if editable(cx, el) == Some(false) {
        crate::dom::editing::select_all(cx, Some(el))?;
        crate::dom::editing::edit(
            cx,
            el,
            crate::dom::editing::Kind::InsertReplacementText,
            Some(value),
            false,
        )?;
        return Ok(());
    }
    {
        let mut dom = cx.dom_mut();
        let c = dom.control_mut(el);
        c.value = Some(value.to_string());
        c.selection = None;
    }
    edit_event(cx, el, "input", false, "insertReplacementText", None)?;
    input_event(cx, el, "change", false).map(|_| ())
}

/// Fills a value from the vault: as [`fill`], and the value is never copied from the field
/// or put on the clipboard.
pub fn fill_secret(cx: &mut Cx<'_, '_, '_>, el: NodeId, value: &str) -> R<()> {
    cx.st().vault_values.push(value.to_string());
    fill(cx, el, value)?;
    let host = crate::dom::editing::editing_host(&cx.dom(), el).unwrap_or(el);
    cx.dom_mut().control_mut(host).from_vault = true;
    Ok(())
}

/// A form's default button: the first submit button it owns, in tree order.
pub(crate) fn default_button(cx: &Cx<'_, '_, '_>, form: NodeId) -> Option<NodeId> {
    let dom = cx.dom();
    pageon_dom::forms::listed(&dom, form)
        .into_iter()
        .find(|&n| {
            dom.get(n).is_some_and(|x| {
                if x.is_html("button") {
                    let other = |t: &str| ["button", "reset"].map(|o| t.eq_ignore_ascii_case(o));
                    return !x.attr("type").is_some_and(|t| other(t).contains(&true));
                }
                x.is_html("input")
                    && matches!(
                        pageon_dom::forms::input_type(&dom, n).as_str(),
                        "submit" | "image"
                    )
            })
        })
}

/// Implicit submission (Enter in a field), after the edit is committed: a click on the form's
/// default button. A form without one is sent only from its single text field.
fn implicit_submit(cx: &mut Cx<'_, '_, '_>, el: NodeId) -> R<()> {
    commit(cx, el)?;
    let Some(form) = form_of(cx, el) else {
        return Ok(());
    };
    if let Some(b) = default_button(cx, form) {
        if pageon_dom::forms::disabled(&cx.dom(), b) {
            return Ok(());
        }
        return click_with(cx, b, Click::Key);
    }
    let alone = {
        let dom = cx.dom();
        let mut fields = pageon_dom::forms::listed(&dom, form)
            .into_iter()
            .filter(|&n| blocks_submission(&dom, n));
        fields.next() == Some(el) && fields.next().is_none()
    };
    if alone {
        submit_form(cx, form, None, true)?;
    }
    Ok(())
}

/// HTML's "field that blocks implicit submission".
fn blocks_submission(dom: &pageon_dom::Dom, id: NodeId) -> bool {
    dom.get(id).is_some_and(|n| n.is_html("input"))
        && matches!(
            pageon_dom::forms::input_type(dom, id).as_str(),
            "text"
                | "search"
                | "tel"
                | "url"
                | "email"
                | "password"
                | "date"
                | "month"
                | "week"
                | "time"
                | "datetime-local"
                | "number"
        )
}

/// What an arrow or paging key does to the control `el`: a radio button gives way to the next
/// of its group, a range or number changes by a step, a `<select>` changes its option.
/// `false` when the key is not for it.
fn key_changes(cx: &mut Cx<'_, '_, '_>, el: NodeId, key: &str) -> R<bool> {
    let arrow = match key {
        "ArrowDown" | "ArrowRight" => 1,
        "ArrowUp" | "ArrowLeft" => -1,
        _ => 0,
    };
    if arrow == 0 && !matches!(key, "Home" | "End" | "PageUp" | "PageDown") {
        return Ok(false);
    }
    let t = tag(cx, el);
    if pageon_dom::forms::disabled(&cx.dom(), el) {
        return Ok(false);
    }
    match (t.as_str(), input_type(cx, el).as_str()) {
        ("input", "radio") if arrow != 0 => {
            let group: Vec<NodeId> = pageon_dom::forms::radio_group(&cx.dom(), el)
                .into_iter()
                .filter(|&n| n == el || focusable(cx, n))
                .collect();
            let at = group.iter().position(|&n| n == el).unwrap_or(0) as isize;
            let to = group[(at + arrow).rem_euclid(group.len() as isize) as usize];
            if to != el {
                move_focus(cx, Some(to))?;
                click_with(cx, to, Click::Key)?;
            }
            Ok(true)
        }
        ("input", ty @ ("range" | "number")) => {
            if ty == "number" && editable(cx, el).is_none() {
                return Ok(false);
            }
            let old = pageon_dom::forms::value(&cx.dom(), el);
            let Some(new) = pageon_dom::forms::keyed(&cx.dom(), el, &old, key) else {
                return Ok(false);
            };
            if new != old {
                {
                    let mut dom = cx.dom_mut();
                    let c = dom.control_mut(el);
                    c.value = Some(new);
                    c.selection = None;
                    c.from_vault = false;
                }
                changed(cx, el)?;
            }
            Ok(true)
        }
        ("select", _) => {
            let options = options(cx, el);
            let last = options.len() as isize - 1;
            let at = options
                .iter()
                .position(|o| crate::dom::html_option_element::selected(cx, o.node))
                .map_or(-1, |i| i as isize);
            // Where the search starts, and which way it goes past disabled options.
            let (from, way) = match key {
                "Home" => (0, 1),
                "End" => (last, -1),
                "PageDown" => ((at + 3).min(last), -1),
                "PageUp" => ((at - 3).max(0), 1),
                _ => (at + arrow, arrow),
            };
            let to = std::iter::successors(Some(from), |i| Some(i + way))
                .take_while(|i| (0..=last).contains(i))
                .find(|&i| !options[i as usize].disabled);
            if let Some(to) = to.filter(|&i| i != at) {
                for o in &options {
                    crate::dom::html_option_element::set_selected_state(cx, o.node, false);
                }
                let to = options[to as usize].node;
                crate::dom::html_option_element::set_selected_state(cx, to, true);
                changed(cx, el)?;
            }
            Ok(true)
        }
        _ => Ok(false),
    }
}

/// The user changed a control in one go: `input`, then `change`.
fn changed(cx: &mut Cx<'_, '_, '_>, el: NodeId) -> R<()> {
    input_event(cx, el, "input", false)?;
    input_event(cx, el, "change", false)?;
    Ok(())
}

/// Presses a key on the focused element (or the body), with its default action.
pub fn press(cx: &mut Cx<'_, '_, '_>, key: &str) -> R<()> {
    press_chord(cx, Mods::default(), key)
}

/// The element key events go to: the focused element, else the body.
fn key_target(cx: &Cx<'_, '_, '_>) -> Option<NodeId> {
    cx.dom()
        .focused()
        .filter(|&f| cx.dom().get(f).is_some())
        .or_else(|| {
            let dom = cx.dom();
            dom.traverse(dom.root()).find_map(|e| match e {
                Edge::Enter(n) if dom.get(n).is_some_and(|x| x.is_html("body")) => Some(n),
                _ => None,
            })
        })
}

/// Presses a chord: each modifier's `keydown` (the modifiers accumulating on the events), the
/// key with its default action, then the modifiers' `keyup` in reverse. With ctrl or meta, a
/// printable key inserts nothing; `a` selects a text control's whole value.
pub fn press_chord(cx: &mut Cx<'_, '_, '_>, mods: Mods, key: &str) -> R<()> {
    let saved = cx.st().mods;
    let r = press_chord_inner(cx, mods, key);
    cx.st().mods = saved;
    r
}

fn press_chord_inner(cx: &mut Cx<'_, '_, '_>, mods: Mods, key: &str) -> R<()> {
    let Some(t) = key_target(cx) else {
        return Ok(());
    };
    let mut held = Mods::default();
    for m in mods.keys() {
        held = held.with(m).unwrap_or(held);
        cx.st().mods = held;
        key_event(cx, t, "keydown", m)?;
    }
    cx.st().mods = mods;
    if !mods.keys().contains(&key) {
        press_key(cx, key)?;
    }
    for m in mods.keys().into_iter().rev() {
        cx.st().mods = held;
        key_event(cx, t, "keyup", m)?;
        held = match m {
            "Control" => Mods {
                ctrl: false,
                ..held
            },
            "Shift" => Mods {
                shift: false,
                ..held
            },
            "Alt" => Mods { alt: false, ..held },
            _ => Mods {
                meta: false,
                ..held
            },
        };
    }
    Ok(())
}

/// Holds a chord down (`keydown`, repeated when `repeat`) or releases it (`keyup`), for a key
/// held over time: the modifiers go down first and up last.
pub fn key_hold(cx: &mut Cx<'_, '_, '_>, mods: Mods, key: &str, down: bool, repeat: bool) -> R<()> {
    let Some(t) = key_target(cx) else {
        return Ok(());
    };
    let saved = cx.st().mods;
    cx.st().mods = mods;
    let r = (|| {
        if down {
            if !repeat {
                for m in mods.keys() {
                    key_event(cx, t, "keydown", m)?;
                }
            }
            if !mods.keys().contains(&key) || repeat {
                key_event_with(cx, t, "keydown", key, repeat)?;
            }
        } else {
            if !mods.keys().contains(&key) {
                key_event(cx, t, "keyup", key)?;
            }
            for m in mods.keys().into_iter().rev() {
                key_event(cx, t, "keyup", m)?;
            }
        }
        Ok(())
    })();
    cx.st().mods = saved;
    r
}

/// One key on the focused element (or the body) with its default action, under the modifiers
/// in the realm's state.
fn press_key(cx: &mut Cx<'_, '_, '_>, key: &str) -> R<()> {
    let target = cx
        .dom()
        .focused()
        .filter(|&f| cx.dom().get(f).is_some())
        .or_else(|| {
            let dom = cx.dom();
            dom.traverse(dom.root()).find_map(|e| match e {
                Edge::Enter(n) if dom.get(n).is_some_and(|x| x.is_html("body")) => Some(n),
                _ => None,
            })
        });
    let Some(t) = target else { return Ok(()) };
    let mods = cx.st().mods;
    let command = mods.ctrl || mods.meta;
    let printable = key.chars().count() == 1;
    let mut go = key_event(cx, t, "keydown", key)?;
    if go && !command && (printable || key == "Enter") {
        go = key_event(cx, t, "keypress", key)?;
    }
    if go {
        let tg = tag(cx, t);
        match key {
            "a" | "A" if command => crate::dom::editing::select_all(cx, Some(t))?,
            "c" | "C" if command => crate::dom::editing::copy(cx, false)?,
            "x" | "X" if command => crate::dom::editing::copy(cx, true)?,
            "v" | "V" if command => crate::dom::editing::paste(cx)?,
            _ if command && printable => {}
            "Tab" => {
                let to = super::tab_order::next(cx, t, mods.shift);
                move_focus(cx, to)?;
            }
            k if !command && !mods.alt && !mods.shift && key_changes(cx, t, k)? => {}
            "Enter" if editable(cx, t).is_some() => {
                use crate::dom::editing::Kind;
                if editable(cx, t) == Some(true) && tg != "textarea" {
                    implicit_submit(cx, t)?;
                } else {
                    let kind = if mods.shift || tg == "textarea" {
                        Kind::InsertLineBreak
                    } else {
                        Kind::InsertParagraph
                    };
                    crate::dom::editing::edit(cx, t, kind, None, false)?;
                }
            }
            "Enter" if tg == "a" || by_space(cx, t) && !ticks(cx, t) => {
                click_with(cx, t, Click::Key)?;
            }
            // A checkbox and a radio button are ticked with the space bar.
            "Enter" if ticks(cx, t) => implicit_submit(cx, t)?,
            // Its click comes when the key is let go.
            " " if by_space(cx, t) => {}
            "Backspace" | "Delete" if editable(cx, t).is_some() => {
                use crate::dom::editing::Kind;
                let word = mods.ctrl || mods.alt;
                let kind = match (key == "Delete", word) {
                    (false, false) => Kind::DeleteBackward,
                    (false, true) => Kind::DeleteWordBackward,
                    (true, false) => Kind::DeleteForward,
                    (true, true) => Kind::DeleteWordForward,
                };
                crate::dom::editing::edit(cx, t, kind, None, false)?;
            }
            "ArrowLeft" | "ArrowRight" | "ArrowUp" | "ArrowDown" | "Home" | "End"
                if editable(cx, t).is_some() || mods.shift =>
            {
                use crate::dom::editing::{Granularity, Step};
                let forward = matches!(key, "ArrowRight" | "ArrowDown" | "End");
                let unit = match key {
                    "ArrowLeft" | "ArrowRight" if mods.ctrl || mods.alt => Granularity::Word,
                    "ArrowLeft" | "ArrowRight" if mods.meta => Granularity::LineBoundary,
                    "ArrowLeft" | "ArrowRight" => Granularity::Character,
                    "ArrowUp" | "ArrowDown" if mods.meta => Granularity::DocumentBoundary,
                    "ArrowUp" | "ArrowDown" => Granularity::Line,
                    _ if mods.ctrl || mods.meta => Granularity::DocumentBoundary,
                    _ => Granularity::LineBoundary,
                };
                let el = editable(cx, t).is_some().then_some(t);
                crate::dom::editing::move_caret(cx, el, Step { forward, unit }, mods.shift)?;
            }
            "Escape" if crate::dom::popover::escape(cx)? => {}
            "Escape" => crate::dom::dialog::escape(cx)?,
            k if printable && editable(cx, t).is_some() => {
                if let Some(c) = k.chars().next() {
                    type_char(cx, t, c)?;
                }
            }
            // Scrolling keys, outside fields and selects: the focused element's nearest
            // scroll container, else the viewport.
            k if editable(cx, t).is_none() && tg != "select" => {
                use crate::dom::scroll::{Amount, chain};
                let amount = match k {
                    "PageDown" | " " => Some(Amount::Pages(0.0, 1.0)),
                    "PageUp" => Some(Amount::Pages(0.0, -1.0)),
                    "End" => Some(Amount::Edge(0.0, 1.0)),
                    "Home" => Some(Amount::Edge(0.0, -1.0)),
                    "ArrowDown" => Some(Amount::Pixels(0.0, 40.0)),
                    "ArrowUp" => Some(Amount::Pixels(0.0, -40.0)),
                    "ArrowRight" => Some(Amount::Pixels(40.0, 0.0)),
                    "ArrowLeft" => Some(Amount::Pixels(-40.0, 0.0)),
                    _ => None,
                };
                if let Some(a) = amount {
                    chain(cx, Some(t), a);
                }
            }
            _ => {}
        }
    }
    // Listeners may have moved the focus: the release goes where it is now.
    let to = cx.dom().focused().unwrap_or(t);
    if key_event(cx, to, "keyup", key)? && go && key == " " && to == t && by_space(cx, t) {
        click_with(cx, t, Click::Key)?;
    }
    Ok(())
}

/// Whether the space bar clicks the element.
fn by_space(cx: &Cx<'_, '_, '_>, el: NodeId) -> bool {
    match tag(cx, el).as_str() {
        "button" | "summary" => true,
        "input" => matches!(
            input_type(cx, el).as_str(),
            "checkbox" | "radio" | "submit" | "button" | "reset" | "image" | "file" | "color"
        ),
        _ => false,
    }
}

/// Whether it is a checkbox or a radio button.
fn ticks(cx: &Cx<'_, '_, '_>, el: NodeId) -> bool {
    tag(cx, el) == "input" && matches!(input_type(cx, el).as_str(), "checkbox" | "radio")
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

/// Where the pointer's button went down.
#[derive(Debug, Clone)]
pub struct Press {
    /// The element pressed.
    pub node: NodeId,
    /// The point.
    pub point: (f64, f64),
    /// The pointer has moved since.
    pub moved: bool,
}

/// An HTML drag and drop in progress.
#[derive(Debug, Clone)]
pub struct DragSession {
    /// The element dragged (`None`: data from outside the page, a drop of files).
    pub source: Option<NodeId>,
    /// Its `DataTransfer` (slab id).
    pub dt: u32,
    /// The element under the pointer that the drag entered last.
    pub target: Option<NodeId>,
    /// The target's last `dragover` was cancelled: it accepts the drop.
    pub accepted: bool,
    /// The client drives the drag (CDP's drag interception).
    pub intercepted: bool,
}

/// What a drag did.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Dragged {
    /// HTML drag and drop ran (else a pointer drag).
    pub html: bool,
    /// A `drop` event fired (the target accepted).
    pub dropped: bool,
    /// The client took the drag over (CDP interception): its data, as (type, value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intercepted: Option<Vec<(String, String)>>,
    /// After a drag by a distance: how far the element itself moved, in whole CSS pixels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moved: Option<(i32, i32)>,
}

/// The element a drag starts from when the press was on `el`: `draggable=true`, a link or an
/// image (`draggable=false` stops the search).
fn draggable(cx: &Cx<'_, '_, '_>, el: NodeId) -> Option<(NodeId, Vec<crate::dom::dnd::Item>)> {
    use crate::dom::dnd::Item;
    let dom = cx.dom();
    let mut cur = Some(el);
    while let Some(c) = cur {
        let n = dom.get(c)?;
        if n.local_name().is_some() {
            match n.attr("draggable").map(str::to_ascii_lowercase).as_deref() {
                Some("true") => return Some((c, Vec::new())),
                Some("false") => return None,
                _ => {}
            }
            let url = |v: &str| {
                let base = crate::dom::document_base(cx);
                Some(match base {
                    Some(b) => b.join(v).map_or_else(|_| v.to_string(), |u| u.to_string()),
                    None => v.to_string(),
                })
            };
            let link = n.link().and_then(url);
            let img = n.attr("src").filter(|_| n.is_html("img")).and_then(url);
            if let Some(u) = link.or(img) {
                let items = vec![
                    Item::Text {
                        ty: "text/uri-list".into(),
                        data: u.clone(),
                    },
                    Item::Text {
                        ty: "text/plain".into(),
                        data: u,
                    },
                ];
                return Some((c, items));
            }
        }
        cur = dom.parent(c);
    }
    None
}

/// Fires a drag event at `el`; `false` if it was cancelled.
fn drag_event(
    cx: &mut Cx<'_, '_, '_>,
    el: NodeId,
    ty: &str,
    point: (f64, f64),
    dt: u32,
) -> R<bool> {
    use crate::dom::dnd::{Mode, set_mode};
    let mode = match ty {
        "dragstart" => Mode::ReadWrite,
        "drop" => Mode::ReadOnly,
        _ => Mode::Protected,
    };
    set_mode(cx, dt, mode);
    let cancelable = !matches!(ty, "dragleave" | "dragend");
    let page_offset = crate::dom::scroll::offset(cx, crate::dom::scroll::Scroller::Viewport);
    let data = EventData {
        ty: ty.into(),
        bubbles: true,
        cancelable,
        composed: true,
        initialized: true,
        trusted: true,
        time: now(cx),
        input: InputData {
            client: point,
            screen: (point.0 as i32, point.1 as i32),
            page_offset,
            ..InputData::default()
        },
        drag: Some(dt),
        ..EventData::default()
    };
    let e = cx.alloc(Iface::DragEvent, Slot::Event(Box::new(data)));
    let ok = dispatch(cx, Target::Node(el), e);
    set_mode(cx, dt, Mode::Protected);
    ok
}

/// Presses the pointer's button on `el` at `point`: hover, `pointerdown`/`mousedown`, focus.
pub fn pointer_down(cx: &mut Cx<'_, '_, '_>, el: NodeId, point: (f64, f64)) -> R<()> {
    cx.st().drag = None;
    // A press where the pointer already is moves nothing (no extra `mousemove`).
    if cx.dom().pointed(pageon_dom::Pointed::Hover) != Some(el) {
        hover(cx, el, Some(point))?;
    }
    cx.st().pressed = Some(Press {
        node: el,
        point,
        moved: false,
    });
    button_down(cx, el, point)
}

/// Moves the pointer to `el` at `point`. With the button held from a draggable element, the
/// first move starts HTML drag and drop (`dragstart`); with `intercept`, the drag's data is
/// returned instead of running it (the client drives it). During a drag: `drag`, then
/// `dragenter`/`dragleave`/`dragover` on the element under the pointer.
pub fn pointer_move(
    cx: &mut Cx<'_, '_, '_>,
    el: NodeId,
    point: (f64, f64),
    intercept: bool,
) -> R<Option<Vec<(String, String)>>> {
    if cx.st().drag.as_ref().is_some_and(|d| !d.intercepted) {
        drag_over(cx, el, point)?;
        return Ok(None);
    }
    let first = match cx.st().pressed.as_mut() {
        Some(p) if !p.moved => {
            p.moved = true;
            Some((p.node, p.point))
        }
        _ => None,
    };
    if let Some((pressed, at)) = first
        && let Some((source, items)) = draggable(cx, pressed)
    {
        // As in browsers, the move that starts a drag is a move first.
        hover(cx, el, Some(point))?;
        let dt = crate::dom::dnd::new_data_transfer(cx, crate::dom::dnd::DtData::drag(items));
        if drag_event(cx, source, "dragstart", at, dt)? {
            // The drag takes the pointer: no more mouse events for this press.
            let to = pointer::captured(cx, at)?.unwrap_or(pressed);
            mouse(cx, to, "pointercancel", at, None)?;
            pointer::end(cx, at)?;
            cx.st().pressed = None;
            cx.st().drag = Some(DragSession {
                source: Some(source),
                dt,
                target: None,
                accepted: false,
                intercepted: intercept,
            });
            if intercept {
                let data = match cx.st().slot(dt) {
                    Some(Slot::DataTransfer(d)) => d.strings(),
                    _ => Vec::new(),
                };
                return Ok(Some(data));
            }
            drag_over(cx, el, point)?;
            return Ok(None);
        }
    }
    hover(cx, el, Some(point))?;
    Ok(None)
}

/// One step of a drag over the page: `drag` at the source, then enter/leave and `dragover` at
/// the element under the pointer; a cancelled `dragover` accepts the drop.
fn drag_over(cx: &mut Cx<'_, '_, '_>, el: NodeId, point: (f64, f64)) -> R<()> {
    let Some(s) = cx.st().drag.clone() else {
        return Ok(());
    };
    if let Some(src) = s.source.filter(|&n| cx.dom().get(n).is_some()) {
        drag_event(cx, src, "drag", point, s.dt)?;
    }
    if s.target != Some(el) {
        if let Some(old) = s.target.filter(|&n| cx.dom().get(n).is_some()) {
            drag_event(cx, old, "dragleave", point, s.dt)?;
        }
        drag_event(cx, el, "dragenter", point, s.dt)?;
    }
    // `dropEffect` starts from what `effectAllowed` allows; a cancelled `dragover` keeps
    // it (or what the page set), an uncancelled one makes it `none`.
    if let Some(Slot::DataTransfer(d)) = cx.st().slot_mut(s.dt) {
        d.drop_effect = match d.effect_allowed.as_str() {
            "none" => "none",
            "link" | "linkMove" => "link",
            "move" => "move",
            _ => "copy",
        }
        .into();
    }
    let accepted = !drag_event(cx, el, "dragover", point, s.dt)?;
    if !accepted && let Some(Slot::DataTransfer(d)) = cx.st().slot_mut(s.dt) {
        d.drop_effect = "none".into();
    }
    if let Some(d) = cx.st().drag.as_mut() {
        d.target = Some(el);
        d.accepted = accepted;
    }
    Ok(())
}

/// Ends a drag at `el`: `drop` there if it accepted (else `dragleave`), then `dragend` at the
/// source.
fn drag_finish(cx: &mut Cx<'_, '_, '_>, el: NodeId, point: (f64, f64), drop: bool) -> R<Dragged> {
    let Some(s) = cx.st().drag.take() else {
        return Ok(Dragged::default());
    };
    let mut dropped = false;
    if drop && s.accepted && s.target == Some(el) {
        drag_event(cx, el, "drop", point, s.dt)?;
        dropped = true;
    } else if let Some(t) = s.target.filter(|&n| cx.dom().get(n).is_some()) {
        drag_event(cx, t, "dragleave", point, s.dt)?;
    }
    if !dropped && let Some(Slot::DataTransfer(d)) = cx.st().slot_mut(s.dt) {
        d.drop_effect = "none".into();
    }
    if let Some(src) = s.source.filter(|&n| cx.dom().get(n).is_some()) {
        drag_event(cx, src, "dragend", point, s.dt)?;
    }
    cx.st().pressed = None;
    Ok(Dragged {
        html: true,
        dropped,
        intercepted: None,
        moved: None,
    })
}

/// Releases the button on `el` at `point`: the drop of a drag in progress, else
/// `pointerup`/`mouseup` and `click`.
pub fn pointer_up(cx: &mut Cx<'_, '_, '_>, el: NodeId, point: (f64, f64)) -> R<Dragged> {
    if cx.st().drag.as_ref().is_some_and(|d| !d.intercepted) {
        drag_over(cx, el, point)?;
        return drag_finish(cx, el, point, true);
    }
    let press = cx.st().pressed.take();
    if press.is_none() && cx.st().drag.is_some() {
        // The client drove an intercepted drag and never dropped it.
        cx.st().drag = None;
    }
    // A press that moved selected what it passed over.
    if press.as_ref().is_some_and(|p| p.moved) && !cx.st().capture.silent {
        crate::dom::editing::pointer_drag(cx, point.0, point.1)?;
    }
    match press.filter(|p| cx.dom().is_connected(p.node)) {
        Some(p) => {
            if let Some(n) = release(cx, p.node, el, point)? {
                click_with(cx, n, Click::Pointer(point))?;
            }
        }
        None => {
            release_only(cx, el, point)?;
        }
    }
    Ok(Dragged::default())
}

/// What a CDP client asks of a drag it drives (`Input.dispatchDragEvent`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DragKind {
    /// The drag enters the page (or moves within it).
    Enter,
    /// The drag moves.
    Over,
    /// The drag is dropped.
    Drop,
    /// The drag is cancelled.
    Cancel,
}

/// A drag the client drives at `el`/`point`: the intercepted one, or one from outside the page
/// with `items`.
pub fn drag_from_client(
    cx: &mut Cx<'_, '_, '_>,
    el: NodeId,
    point: (f64, f64),
    kind: DragKind,
    items: Vec<(String, String)>,
) -> R<Dragged> {
    use crate::dom::dnd::{DtData, Item};
    let active = cx.st().drag.is_some();
    if !active {
        if matches!(kind, DragKind::Drop | DragKind::Cancel) {
            return Ok(Dragged::default());
        }
        let items = items
            .into_iter()
            .map(|(ty, data)| Item::Text { ty, data })
            .collect();
        let dt = crate::dom::dnd::new_data_transfer(cx, DtData::drag(items));
        cx.st().drag = Some(DragSession {
            source: None,
            dt,
            target: None,
            accepted: false,
            intercepted: false,
        });
    }
    if let Some(d) = cx.st().drag.as_mut() {
        d.intercepted = false;
    }
    match kind {
        DragKind::Enter | DragKind::Over => {
            drag_over(cx, el, point)?;
            Ok(Dragged {
                html: true,
                ..Dragged::default()
            })
        }
        DragKind::Drop => drag_finish(cx, el, point, true),
        DragKind::Cancel => drag_finish(cx, el, point, false),
    }
}

/// Where a drag goes.
#[derive(Debug, Clone, Copy)]
pub enum DragTo {
    /// Onto an element, at a point of the viewport (default its centre).
    On(NodeId, Option<(f64, f64)>),
    /// By (x, y) CSS pixels, over whatever is there.
    By(f64, f64),
}

/// A drag under way: the button is down on an element.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Hold {
    from: NodeId,
    to: Option<NodeId>,
    start: (f64, f64),
    end: (f64, f64),
    moved: bool,
    /// How far the boxes around the target were scrolled when `end` was right.
    scrolled: (f64, f64),
}

/// How far everything around `el` is scrolled.
fn scrolled(cx: &Cx<'_, '_, '_>, el: NodeId) -> (f64, f64) {
    let layout = cx.realm.layout();
    let (x, y) = layout.viewport_scroll();
    let dom = cx.dom();
    let sum = dom.flat_ancestors(el).fold((x, y), |(x, y), a| {
        let (dx, dy) = layout.scroll_of(a);
        (x + dx, y + dy)
    });
    (f64::from(sum.0), f64::from(sum.1))
}

/// Goes after a target that scrolled, by the page or a person: the point in it stays the same.
fn follow(cx: &Cx<'_, '_, '_>, h: &mut Hold) {
    let Some(to) = h.to else { return };
    let now = scrolled(cx, to);
    h.end.0 -= now.0 - h.scrolled.0;
    h.end.1 -= now.1 - h.scrolled.1;
    h.scrolled = now;
}

/// Whether the page left the drag both ends. A page that follows the pointer may take the
/// dragged element away once it moves.
fn holds(cx: &Cx<'_, '_, '_>, h: &Hold) -> bool {
    let strict = cx.st().drag.is_some() || !h.moved;
    let dom = cx.dom();
    (!strict || dom.is_connected(h.from)) && h.to.is_none_or(|to| dom.is_connected(to))
}

/// Whether the release would reach the target. A page that follows the pointer may move,
/// redraw and cover things, and the release goes to the point where the target was; an HTML
/// drop goes only to the target, or to the dragged element that took its place.
pub(crate) fn drag_arrived(cx: &mut Cx<'_, '_, '_>, h: &mut Hold) -> bool {
    follow(cx, h);
    let html = cx.st().drag.is_some();
    !html
        || h.to
            .is_none_or(|to| lies(cx, h.end, to) || lies(cx, h.end, h.from))
}

/// Whether `el` is what a person sees at `p`.
fn lies(cx: &Cx<'_, '_, '_>, p: (f64, f64), el: NodeId) -> bool {
    under(cx, p).is_some_and(|hit| hit == el || cx.dom().flat_ancestors(hit).any(|a| a == el))
}

/// Presses the button on `from` for a drag.
pub(crate) fn drag_press(
    cx: &mut Cx<'_, '_, '_>,
    from: NodeId,
    start: Option<(f64, f64)>,
    to: DragTo,
) -> R<Option<Hold>> {
    let (pressed, start) = target_at(cx, from, start);
    let (to, end) = match to {
        DragTo::On(to, p) => (Some(to), p.unwrap_or_else(|| center(cx, to))),
        DragTo::By(x, y) => (None, (start.0 + x, start.1 + y)),
    };
    let at = to.map(|to| scrolled(cx, to)).unwrap_or_default();
    let seen = to.is_none_or(|to| lies(cx, end, to));
    pointer_down(cx, pressed, start)?;
    let hold = Hold {
        from,
        to,
        start,
        end,
        moved: false,
        scrolled: at,
    };
    // A press that moves or covers the target is no start of a drag to where it was.
    if seen && to.is_some_and(|to| cx.dom().is_connected(to) && !lies(cx, end, to)) {
        return Ok(None);
    }
    Ok(holds(cx, &hold).then_some(hold))
}

/// Moves a drag on to the part `t` of its way; `false`: the page took an end away.
pub(crate) fn drag_move(cx: &mut Cx<'_, '_, '_>, h: &mut Hold, t: f64) -> R<bool> {
    if !holds(cx, h) {
        return Ok(false);
    }
    h.moved = true;
    follow(cx, h);
    let p = (
        h.start.0 + (h.end.0 - h.start.0) * t,
        h.start.1 + (h.end.1 - h.start.1) * t,
    );
    let el = under(cx, p).unwrap_or(h.from);
    pointer_move(cx, el, p, false)?;
    Ok(true)
}

/// Brings the target of a drag into sight, as the wheel does while the button is down.
pub(crate) fn drag_seek(cx: &mut Cx<'_, '_, '_>, h: &Hold) -> R<()> {
    if let Some(to) = h.to {
        crate::dom::scroll::into_view(cx, to, "center", "center", true);
    }
    Ok(())
}

/// Lets the button go at the end of a drag; `None`: the page took an end away.
pub(crate) fn drag_drop(cx: &mut Cx<'_, '_, '_>, h: &Hold) -> R<Option<Dragged>> {
    if !holds(cx, h) {
        return Ok(None);
    }
    let el = under(cx, h.end).unwrap_or(h.from);
    pointer_up(cx, el, h.end).map(Some)
}

/// Ends a drag without a release: HTML drag and drop is cancelled, as Escape does, and no
/// button is left pressed for the next action.
pub(crate) fn drag_stop(cx: &mut Cx<'_, '_, '_>) -> R<()> {
    let source = cx.st().drag.as_ref().and_then(|d| d.source);
    let stopped = match source {
        Some(el) => drag_finish(cx, el, (0.0, 0.0), false).map(|_| ()),
        None => Ok(()),
    };
    cx.st().pressed = None;
    cx.st().capture = pointer::Capture::default();
    cx.st().drag = None;
    stopped
}

/// Drops files on `el` (a drop zone): `dragenter`, `dragover`, then `drop` if it accepts.
pub fn drop_files(
    cx: &mut Cx<'_, '_, '_>,
    el: NodeId,
    files: Vec<crate::dom::blobs::BlobData>,
) -> R<Dragged> {
    use crate::dom::dnd::{DtData, Item};
    let (el, p) = target_at(cx, el, None);
    let items = files
        .into_iter()
        .map(|f| Item::File(std::rc::Rc::new(f)))
        .collect();
    let dt = crate::dom::dnd::new_data_transfer(cx, DtData::drag(items));
    cx.st().drag = Some(DragSession {
        source: None,
        dt,
        target: None,
        accepted: false,
        intercepted: false,
    });
    hover(cx, el, Some(p))?;
    drag_over(cx, el, p)?;
    drag_finish(cx, el, p, true)
}

/// Whether an element (or an ancestor) listens for `drop`: a drop zone.
pub fn drop_zone(cx: &Cx<'_, '_, '_>, el: NodeId) -> bool {
    let st = cx.realm.st.borrow();
    let dom = cx.dom();
    let mut cur = Some(el);
    while let Some(c) = cur {
        let t = Target::Node(c);
        let listens = st
            .listeners
            .get(&t)
            .is_some_and(|l| l.iter().any(|x| x.ty == "drop"))
            || st
                .handlers
                .keys()
                .any(|(_, ht, ty)| *ht == t && ty == "drop")
            || dom.get(c).is_some_and(|n| n.attr("ondrop").is_some());
        if listens {
            return true;
        }
        cur = dom.parent(c);
    }
    false
}
