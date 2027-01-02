//! What a person could click though the markup does not say so.

use super::*;

pub(super) fn options(frame: &crate::page::FramePage, node: &AxNode) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack: Vec<&str> = node.child_ids.iter().rev().map(String::as_str).collect();
    let mut guard = 0;
    while let Some(id) = stack.pop() {
        guard += 1;
        if guard > 2000 {
            break;
        }
        let Some(&i) = frame.ax_by_id.get(id) else {
            continue;
        };
        let n = &frame.ax[i];
        if role_of(n) == "option" {
            let name = name_of(n);
            if !name.is_empty() {
                out.push(name);
            }
            continue;
        }
        stack.extend(n.child_ids.iter().rev().map(String::as_str));
    }
    out
}

/// Whether a region of the page (navigation, main, footer, …) is below `children`.
pub(super) fn holds_region(frame: &crate::page::FramePage, children: &[usize]) -> bool {
    let mut open: Vec<(usize, u32)> = children.iter().map(|&c| (c, 0)).collect();
    let mut left = 2000;
    while let Some((c, depth)) = open.pop() {
        let n = &frame.ax[c];
        if ["main", "navigation", "banner", "contentinfo"].contains(&role_of(n).as_str()) {
            return true;
        }
        left -= 1;
        if left == 0 {
            // Larger than any column or drop zone.
            return true;
        }
        if depth < 32 {
            let kids = n.child_ids.iter();
            let kids = kids.filter_map(|k| frame.ax_by_id.get(k.as_str()));
            open.extend(kids.map(|&k| (k, depth + 1)));
        }
    }
    false
}

/// Whether `idx` is a checkbox, a radio button or a file field with a visible label.
pub(super) fn through_label(frame: &crate::page::FramePage, idx: usize) -> bool {
    let node = &frame.dom[idx];
    node.name == "input"
        && node.attr("type").is_some_and(|t| {
            ["checkbox", "radio", "file"]
                .iter()
                .any(|k| t.eq_ignore_ascii_case(k))
        })
        && label_of(frame, idx).is_some_and(|l| {
            frame.dom[l].layout.is_some() && visibility(frame, l) == Visibility::Visible
        })
}

/// How an element without an action of its own takes clicks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Takes {
    /// Not, or something else is to be clicked instead.
    Nothing,
    /// As one thing: a line with its text.
    Whole,
    /// Around content of its own: a line, and the content below it.
    Around,
}

/// What is inside an element that may take clicks.
#[derive(Default)]
pub(super) struct Inside {
    /// Something that takes clicks itself.
    pub(super) controls: bool,
    /// Text a person sees that belongs to none of these.
    text: bool,
    pub(super) heading: bool,
    /// Items of a list or rows.
    items: usize,
    /// Landmarks and frames.
    pub(super) region: bool,
}

/// Whether `d` is only transparent, in a box that a person sees: component libraries lay the
/// field of a list that opens over the value they show.
pub(super) fn in_a_box(frame: &crate::page::FramePage, d: usize) -> bool {
    let n = &frame.dom[d];
    let clear = n
        .layout
        .as_ref()
        .is_some_and(|l| l.opacity <= 0.01 && l.visibility == "visible" && l.bounds.area() >= 1.0);
    if !clear || n.attr("role") != Some("combobox") {
        return false;
    }
    // The nearest element around it that has a size.
    let around = std::iter::successors(n.parent, |&p| frame.dom[p].parent)
        .take(4)
        .take_while(|&p| {
            let l = frame.dom[p].layout.as_ref();
            l.is_none_or(|l| l.opacity > 0.01)
        })
        .find(|&p| {
            let l = frame.dom[p].layout.as_ref();
            l.is_some_and(|l| l.bounds.area() >= 1.0)
        });
    around.is_some_and(|p| visibility(frame, p) == Visibility::Visible)
}

/// Lists and tables: a hand cursor on one is meant for its items.
pub(super) fn is_list(node: &crate::page::DomNode<'_>) -> bool {
    matches!(
        node.name.as_str(),
        "ul" | "ol" | "table" | "thead" | "tbody" | "tfoot"
    )
}

/// Whether the hand cursor starts at `d`: a person sees that it can be clicked.
pub(super) fn hand_starts(frame: &crate::page::FramePage, d: usize) -> bool {
    let hand = |d: usize| {
        let layout = frame.dom[d].layout.as_ref();
        layout.map(|l| l.cursor == "pointer")
    };
    if hand(d) != Some(true) {
        return false;
    }
    let mut up = frame.dom[d].parent;
    while let Some(p) = up {
        match hand(p) {
            Some(false) => return true,
            Some(true) if !is_list(&frame.dom[p]) => return false,
            // No box of its own, or a list: what is around it decides.
            _ => up = frame.dom[p].parent,
        }
    }
    true
}

/// Whether a person reaches `d` with the Tab key to use it: not to scroll it, and not to have a
/// paragraph read aloud, as consent banners do.
pub(super) fn takes_focus(n: &crate::page::DomNode) -> bool {
    let prose = matches!(
        n.name.as_str(),
        "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6"
    );
    !prose
        && n.attr("tabindex")
            .and_then(|t| t.trim().parse::<i32>().ok())
            .is_some_and(|t| t >= 0)
        && n.layout.as_ref().is_some_and(|l| !l.scrolls)
}

/// Whether a person can drag `n`.
pub(super) fn dragged(n: &crate::page::DomNode) -> bool {
    n.attr("draggable")
        .is_some_and(|v| v.eq_ignore_ascii_case("true"))
        || n.layout.as_ref().is_some_and(|l| l.cursor == "grab")
        || resizes(n)
}

/// The edge between two parts that a person moves: the cursor over it says so.
pub(super) fn resizes(n: &crate::page::DomNode) -> bool {
    let cursor = n.layout.as_ref().map_or("", |l| l.cursor);
    matches!(
        cursor,
        "col-resize" | "row-resize" | "ew-resize" | "ns-resize"
    )
}

/// The word of the line for an element that takes clicks or a drag and has no role for it.
pub(super) fn word_of(frame: &crate::page::FramePage, dom: Option<usize>) -> &'static str {
    if dom.is_some_and(|d| frame.editors.line(d)) {
        "line"
    } else if dom.is_some_and(|d| resizes(&frame.dom[d])) {
        "splitter"
    } else {
        "clickable"
    }
}

/// Whether `d` takes clicks, the focus or a drag itself, and whether a person sees that it
/// starts there (the hand cursor, something to drag).
pub(super) fn signals(frame: &crate::page::FramePage, role: &str, d: usize) -> (bool, bool) {
    let n = &frame.dom[d];
    if !GENERIC.contains(&role)
        || n.node_type != 1
        || matches!(n.name.as_str(), "body" | "html" | "label")
    {
        return (false, false);
    }
    // The cursor is inherited: what is in a card to drag is no card.
    let drag = dragged(n)
        && !n
            .parent
            .is_some_and(|p| dragged(&frame.dom[p]) && n.attr("draggable").is_none());
    (
        n.clickable || n.right_click || n.double_click || drag || takes_focus(n),
        drag || (!is_list(n) && hand_starts(frame, d)),
    )
}

pub(super) fn takes_clicks(
    frame: &crate::page::FramePage,
    role: &str,
    name: &str,
    dom: Option<usize>,
    children: &[usize],
    ctx: &Ctx,
) -> Takes {
    let Some(d) = dom.filter(|_| !ctx.suppress_text) else {
        return Takes::Nothing;
    };
    let (listens, hand) = signals(frame, role, d);
    let written = frame.editors.line(d);
    // In a label, the hand is for its control.
    let (listens, hand) = (listens || written, hand && !ctx.in_label || written);
    if !listens && !hand {
        return Takes::Nothing;
    }
    let mut inside = Inside::default();
    look_inside(frame, children, 0, &mut inside);
    if inside.region {
        return Takes::Nothing;
    }
    let text = descendant_text(frame, children);
    let short = text.chars().count() <= MAX_NAME && name.chars().count() <= MAX_NAME;
    let one = !inside.controls && inside.items < 2 && short;
    // A hand on something without a name, beside what has one, tells an agent nothing.
    if one && !listens && text.is_empty() && name.is_empty() && !resizes(&frame.dom[d]) {
        return Takes::Nothing;
    }
    if one {
        return if inside.heading || role == "heading" {
            Takes::Around
        } else {
            Takes::Whole
        };
    }
    // A wrapper that listens for what is in it (delegation) shows no hand; one that shows only
    // controls adds nothing to them.
    if hand && inside.text {
        Takes::Around
    } else {
        Takes::Nothing
    }
}

pub(super) fn look_inside(
    frame: &crate::page::FramePage,
    children: &[usize],
    depth: u32,
    out: &mut Inside,
) {
    for &c in children {
        // Enough to decide.
        if out.region || (out.controls && out.text) {
            return;
        }
        let n = &frame.ax[c];
        let role = role_of(n);
        let r = role.as_str();
        let kids: Vec<usize> = n
            .child_ids
            .iter()
            .filter_map(|k| frame.ax_by_id.get(k.as_str()).copied())
            .collect();
        let dom = n
            .backend_dom_node_id
            .and_then(|b| frame.by_backend.get(&b).copied());
        if !ignored(n) {
            if takes_ref(r) {
                out.controls = true;
                continue;
            }
            out.region |= LANDMARK.contains(&r) || r == "Iframe" || depth > 16;
            out.heading |= r == "heading";
            out.items += usize::from(matches!(r, "listitem" | "row"));
            out.text |= r == "StaticText"
                && dom.is_none_or(|d| visibility(frame, d) == Visibility::Visible);
        }
        if let Some(d) = dom
            && signals(frame, r, d) != (false, false)
            && frame.dom[d].layout.is_some()
        {
            out.controls = true;
            continue;
        }
        if depth <= 16 {
            look_inside(frame, &kids, depth + 1, out);
        }
    }
}

/// The smaller side from which on a picture without a name is content, in CSS pixels: smaller
/// ones are mostly icons and spacers.
pub(super) const PICTURE: f64 = 64.0;
