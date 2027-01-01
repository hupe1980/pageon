//! Visibility, viewport, cover and hidden-field checks.

use crate::page::{FramePage, Page};

/// How a DOM node presents to a sighted user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    /// Rendered and perceivable.
    Visible,
    /// Rendered (in layout) but not perceivable: opacity 0, zero size, `visibility:hidden`.
    Hidden,
    /// Not rendered at all.
    NotRendered,
}

/// Visibility of DOM node `idx` in `frame`. What the pointer shows counts as visible.
pub fn visibility(frame: &FramePage, idx: usize) -> Visibility {
    match visible_now(frame, idx) {
        Visibility::Hidden if on_hover(frame, idx) => Visibility::Visible,
        v => v,
    }
}

/// Whether the node is, or is in, what nobody sees until the pointer is there.
fn on_hover(frame: &FramePage, idx: usize) -> bool {
    std::iter::successors(Some(idx), |&i| frame.dom[i].parent).any(|i| frame.dom[i].on_hover)
}

fn visible_now(frame: &FramePage, idx: usize) -> Visibility {
    let node = &frame.dom[idx];
    let Some(layout) = node.layout.as_ref() else {
        // Elements without a box (e.g. `display: contents`) inherit from their parent;
        // the AX tree already drops `display: none` subtrees.
        return match node.parent {
            Some(p) => visible_now(frame, p),
            None => Visibility::Visible,
        };
    };
    if layout.visibility == "hidden" || layout.visibility == "collapse" {
        return Visibility::Hidden;
    }
    if layout.bounds.area() < 1.0 {
        return Visibility::Hidden;
    }
    let mut opacity = layout.opacity;
    let mut p = node.parent;
    let mut guard = 0;
    while let Some(i) = p {
        guard += 1;
        if guard > 512 {
            break;
        }
        if let Some(l) = frame.dom[i].layout.as_ref() {
            opacity *= l.opacity;
        }
        p = frame.dom[i].parent;
    }
    if opacity <= 0.01 {
        return Visibility::Hidden;
    }
    Visibility::Visible
}

/// Whether node `idx`'s box intersects the viewport.
pub fn in_viewport(page: &Page, frame: &FramePage, idx: usize) -> bool {
    let mut i = Some(idx);
    while let Some(k) = i {
        if let Some(l) = frame.dom[k].layout.as_ref() {
            return l.bounds.intersect(&page.viewport).is_some();
        }
        i = frame.dom[k].parent;
    }
    false
}

/// The `<label>` associated with form control `idx` (`for=` or wrapping label).
pub fn label_of(frame: &FramePage, idx: usize) -> Option<usize> {
    let node = &frame.dom[idx];
    if let Some(id) = node.attr("id").filter(|s| !s.is_empty())
        && let Some(l) = frame
            .dom
            .iter()
            .position(|n| n.name == "label" && n.attr("for") == Some(id))
    {
        return Some(l);
    }
    let mut p = node.parent;
    let mut guard = 0;
    while let Some(i) = p {
        guard += 1;
        if guard > 64 {
            break;
        }
        if frame.dom[i].name == "label" {
            return Some(i);
        }
        p = frame.dom[i].parent;
    }
    None
}

/// Whether DOM node `idx` is an editable field.
pub fn is_editable(frame: &FramePage, idx: usize) -> bool {
    let n = &frame.dom[idx];
    match n.name.as_str() {
        "textarea" | "select" => true,
        "input" => !matches!(
            n.attr("type")
                .unwrap_or("text")
                .to_ascii_lowercase()
                .as_str(),
            "button" | "submit" | "reset" | "image" | "hidden"
        ),
        _ => n
            .attr("contenteditable")
            .is_some_and(|v| v.is_empty() || v == "true"),
    }
}
