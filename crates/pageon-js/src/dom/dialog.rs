//! `<dialog>`: shown and closed by scripts, by forms, by command buttons, by Escape and by a
//! click beside it.

use pageon_dom::{Edge, NodeId};

use super::{gone, toggle_event};
use crate::cv::{Cx, Error, Obj, R};
use crate::realm::Target;

fn attr(cx: &Cx<'_, '_, '_>, id: NodeId, name: &str) -> Option<String> {
    cx.dom().get(id)?.attr(name).map(str::to_owned)
}

pub(crate) fn is_open(cx: &Cx<'_, '_, '_>, id: NodeId) -> bool {
    cx.dom().get(id).is_some_and(|n| n.attr("open").is_some())
}

/// Shows the dialog `id`, as a modal one or beside the page.
pub(crate) fn show(
    cx: &mut Cx<'_, '_, '_>,
    id: NodeId,
    modal: bool,
    source: Option<NodeId>,
) -> R<()> {
    if is_open(cx, id) {
        return if cx.st().modals.contains(&id) == modal {
            Ok(())
        } else {
            Err(Error::dom(
                "InvalidStateError",
                if modal {
                    "The dialog is already open as a non-modal dialog."
                } else {
                    "The dialog is already open as a modal dialog."
                },
            ))
        };
    }
    if modal && !cx.dom().is_connected(id) {
        return Err(Error::dom(
            "InvalidStateError",
            "The dialog is not connected.",
        ));
    }
    let states = ("closed", "open");
    if !toggle_event::fire(cx, id, "beforetoggle", states, true, source)?
        || is_open(cx, id)
        || (modal && !cx.dom().is_connected(id))
    {
        return Ok(());
    }
    cx.dom_mut().set_attr(id, "open", "").map_err(|_| gone())?;
    if modal {
        cx.st().modals.push(id);
    }
    if let Some(from) = cx.dom().focused() {
        cx.st().dialog_from.insert(id, from);
    }
    super::popover::leave_for(cx, id)?;
    toggle_event::fire(cx, id, "toggle", states, false, source)?;
    // The dialog focusing steps: the element with `autofocus`, else the first that takes focus.
    let inside: Vec<NodeId> = {
        let dom = cx.dom();
        dom.traverse(id)
            .filter_map(|e| match e {
                Edge::Enter(n) if n != id && super::is_element(&dom, n) => Some(n),
                _ => None,
            })
            .collect()
    };
    let first = inside
        .iter()
        .copied()
        .find(|&n| attr(cx, n, "autofocus").is_some())
        .or_else(|| {
            inside
                .into_iter()
                .find(|&n| super::html_or_svg_or_math_ml_element::focusable(cx, n))
        });
    super::event_target::move_focus(cx, first)
}

/// Closes the dialog `id` with `value` as its result.
pub(crate) fn close(
    cx: &mut Cx<'_, '_, '_>,
    id: NodeId,
    value: Option<String>,
    source: Option<NodeId>,
) -> R<()> {
    let states = ("open", "closed");
    if !is_open(cx, id) {
        return Ok(());
    }
    toggle_event::fire(cx, id, "beforetoggle", states, false, source)?;
    if !is_open(cx, id) {
        return Ok(());
    }
    cx.dom_mut().remove_attr(id, "open").map_err(|_| gone())?;
    toggle_event::fire(cx, id, "toggle", states, false, source)?;
    let modal = {
        let mut st = cx.st();
        let before = st.modals.len();
        st.modals.retain(|&m| m != id);
        if let Some(v) = value {
            st.dialog_return.insert(id, v);
        }
        st.modals.len() != before
    };
    // The focus goes back to where it was, unless the page has moved it on.
    let from = cx.st().dialog_from.remove(&id);
    let focused = cx.dom().focused();
    if let Some(from) = from
        && cx.dom().is_connected(from)
        && (modal || focused.is_some_and(|f| cx.dom().flat_ancestors(f).any(|a| a == id)))
    {
        super::event_target::move_focus(cx, Some(from))?;
    }
    super::event_target::fire(cx, Target::Node(id), "close", false, false)?;
    Ok(())
}

/// Closes the dialog `id` unless the page cancels it (`cancel`).
pub(crate) fn request_close(
    cx: &mut Cx<'_, '_, '_>,
    id: NodeId,
    value: Option<String>,
    source: Option<NodeId>,
) -> R<()> {
    if is_open(cx, id) && super::event_target::fire(cx, Target::Node(id), "cancel", false, true)? {
        close(cx, id, value, source)?;
    }
    Ok(())
}

/// What closes the dialog `id`: `any` (also a click beside it), `closerequest` (Escape) or
/// `none`. Without the attribute a modal dialog closes on request, another one does not.
fn closed_by(cx: &Cx<'_, '_, '_>, id: NodeId) -> &'static str {
    let v = attr(cx, id, "closedby").map(|v| v.to_ascii_lowercase());
    match v.as_deref() {
        Some("any") => "any",
        Some("closerequest") => "closerequest",
        Some("none") => "none",
        _ if cx.st().modals.contains(&id) => "closerequest",
        _ => "none",
    }
}

/// The open dialog on top: the last modal one, else the last one in the tree that `closedby`
/// lets close.
fn top(cx: &Cx<'_, '_, '_>) -> Option<NodeId> {
    if let Some(&m) = cx.st().modals.last() {
        return Some(m);
    }
    let dom = cx.dom();
    dom.traverse(dom.root())
        .filter_map(|e| match e {
            Edge::Enter(n) => Some(n),
            Edge::Leave(_) => None,
        })
        .filter(|&n| {
            dom.get(n).is_some_and(|e| {
                e.is_html("dialog") && e.attr("open").is_some() && e.attr("closedby").is_some()
            })
        })
        .last()
}

/// Escape: asks the dialog on top to close.
pub(crate) fn escape(cx: &mut Cx<'_, '_, '_>) -> R<()> {
    match top(cx) {
        Some(d) if closed_by(cx, d) != "none" => request_close(cx, d, None, None),
        _ => Ok(()),
    }
}

/// A press on `pressed` that was released on `released` at `point`: a dialog with
/// `closedby="any"` closes when both were beside it.
pub(crate) fn clicked_beside(
    cx: &mut Cx<'_, '_, '_>,
    pressed: NodeId,
    released: NodeId,
    point: (f64, f64),
) -> R<()> {
    let Some(d) = top(cx).filter(|&d| closed_by(cx, d) == "any") else {
        return Ok(());
    };
    // What stands behind a modal dialog (its backdrop) belongs to the dialog.
    let on_box = cx.realm.layout().client_rect(d).is_some_and(|r| {
        let (x, y) = (point.0 as f32, point.1 as f32);
        (r.x..r.x + r.width).contains(&x) && (r.y..r.y + r.height).contains(&y)
    });
    let inside = |n: NodeId| (n == d && on_box) || cx.dom().flat_ancestors(n).any(|a| a == d);
    if inside(pressed) || inside(released) {
        return Ok(());
    }
    request_close(cx, d, None, None)
}

/// `HTMLDialogElement`.
pub mod html_dialog_element {
    use super::*;

    pub fn get_return_value(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        let id = this.node()?;
        Ok(cx.st().dialog_return.get(&id).cloned().unwrap_or_default())
    }

    pub fn set_return_value(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        let id = this.node()?;
        cx.st().dialog_return.insert(id, v);
        Ok(())
    }

    pub fn get_closed_by(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        Ok(closed_by(cx, this.node()?).into())
    }

    pub fn show(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<()> {
        super::show(cx, this.node()?, false, None)
    }

    pub fn show_modal(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<()> {
        super::show(cx, this.node()?, true, None)
    }

    pub fn close(cx: &mut Cx<'_, '_, '_>, this: Obj, value: Option<String>) -> R<()> {
        super::close(cx, this.node()?, value, None)
    }

    pub fn request_close(cx: &mut Cx<'_, '_, '_>, this: Obj, value: Option<String>) -> R<()> {
        super::request_close(cx, this.node()?, value, None)
    }
}
