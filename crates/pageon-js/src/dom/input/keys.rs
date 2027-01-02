//! Keys and text: what a key types, changes, submits and toggles.

use super::*;

/// The keys of the US keyboard that are no letters and no digits: what each gives alone and
/// with Shift, its `code` and its legacy `keyCode`.
pub(super) const SIGNS: [(char, char, &str, u32); 11] = [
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
pub(super) fn key_info(key: &str) -> (String, u32) {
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

pub(super) fn key_event(cx: &mut Cx<'_, '_, '_>, target: NodeId, ty: &str, key: &str) -> R<bool> {
    key_event_with(cx, target, ty, key, false)
}

pub(super) fn key_event_with(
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
        _ => crate::dom::editing::editing_host(&cx.dom(), el).map(|_| false),
    }
}

pub(super) fn value_of(cx: &mut Cx<'_, '_, '_>, el: NodeId) -> R<String> {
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

pub(super) fn input_event(
    cx: &mut Cx<'_, '_, '_>,
    el: NodeId,
    ty: &str,
    cancelable: bool,
) -> R<bool> {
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
pub(super) fn edit_event(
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
pub(super) fn type_char(cx: &mut Cx<'_, '_, '_>, el: NodeId, ch: char) -> R<()> {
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
    focus_on(cx, el)?;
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
    focus_on(cx, el)?;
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
    cx.st().edits.forget(host);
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
pub(super) fn implicit_submit(cx: &mut Cx<'_, '_, '_>, el: NodeId) -> R<()> {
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
pub(super) fn blocks_submission(dom: &pageon_dom::Dom, id: NodeId) -> bool {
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
pub(super) fn key_changes(cx: &mut Cx<'_, '_, '_>, el: NodeId, key: &str) -> R<bool> {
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
pub(super) fn changed(cx: &mut Cx<'_, '_, '_>, el: NodeId) -> R<()> {
    input_event(cx, el, "input", false)?;
    input_event(cx, el, "change", false)?;
    Ok(())
}

/// Presses a key on the focused element (or the body), with its default action.
pub fn press(cx: &mut Cx<'_, '_, '_>, key: &str) -> R<()> {
    press_chord(cx, Mods::default(), key)
}

/// The element key events go to: the focused element, else the body.
pub(super) fn key_target(cx: &Cx<'_, '_, '_>) -> Option<NodeId> {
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

pub(super) fn press_chord_inner(cx: &mut Cx<'_, '_, '_>, mods: Mods, key: &str) -> R<()> {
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
pub(super) fn press_key(cx: &mut Cx<'_, '_, '_>, key: &str) -> R<()> {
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
            "z" | "Z" | "y" if command => {
                let back = key != "y" && !mods.shift;
                crate::dom::editing::history::travel(cx, back, false)?;
            }
            "b" | "B" | "i" | "I" | "u" | "U" if command && editable(cx, t) == Some(false) => {
                let named = crate::dom::editing::format::named(&key.to_ascii_lowercase());
                if let Some(kind) = named {
                    crate::dom::editing::format::format(cx, t, kind, false)?;
                }
            }
            _ if command && printable => {}
            "Tab" => {
                let to = crate::dom::tab_order::next(cx, t, mods.shift);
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
pub(super) fn by_space(cx: &Cx<'_, '_, '_>, el: NodeId) -> bool {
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
pub(super) fn ticks(cx: &Cx<'_, '_, '_>, el: NodeId) -> bool {
    tag(cx, el) == "input" && matches!(input_type(cx, el).as_str(), "checkbox" | "radio")
}
