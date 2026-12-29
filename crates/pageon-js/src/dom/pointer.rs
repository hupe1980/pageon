//! Pointer capture (Pointer Events, "Pointer capture"): an element that a script names gets the
//! moves and the release of a press, wherever the pointer is. Sliders and drawers rely on it.

use pageon_dom::NodeId;

use super::input::mouse;
use crate::cv::{Cx, Error, R};

/// The only pointer there is, the mouse.
pub(crate) const ID: i32 = 1;

/// Who gets the events of the pointer while its button is held.
#[derive(Debug, Clone, Copy, Default)]
pub struct Capture {
    /// The button is held: only then can an element capture the pointer.
    pub held: bool,
    /// The page cancelled `pointerdown`: the press has no mouse events.
    pub silent: bool,
    /// Who shall have it from the next event on.
    pending: Option<NodeId>,
    /// Who has it.
    current: Option<NodeId>,
}

impl Capture {
    pub(crate) fn nodes(&self) -> impl Iterator<Item = NodeId> {
        self.pending.into_iter().chain(self.current)
    }
}

impl Capture {
    /// A new press, captured by nobody.
    pub fn press() -> Self {
        Self {
            held: true,
            ..Self::default()
        }
    }
}

/// Settles what scripts asked for since the last event, and gives the element that has the
/// pointer, if any.
pub(crate) fn captured(cx: &mut Cx<'_, '_, '_>, point: (f64, f64)) -> R<Option<NodeId>> {
    let pending = cx.st().capture.pending;
    let pending = pending.filter(|&n| cx.dom().is_connected(n));
    let current = cx.st().capture.current;
    if pending != current {
        cx.st().capture.current = pending;
        if let Some(old) = current {
            let to = if cx.dom().is_connected(old) {
                old
            } else {
                cx.dom().root()
            };
            mouse(cx, to, "lostpointercapture", point, None)?;
        }
        if let Some(new) = pending {
            mouse(cx, new, "gotpointercapture", point, None)?;
        }
    }
    Ok(cx.st().capture.current)
}

/// The press is over, and with it the capture.
pub(crate) fn end(cx: &mut Cx<'_, '_, '_>, point: (f64, f64)) -> R<()> {
    cx.st().capture.pending = None;
    captured(cx, point)?;
    cx.st().capture = Capture::default();
    Ok(())
}

fn known(pointer: i32) -> R<()> {
    if pointer == ID {
        Ok(())
    } else {
        Err(Error::dom(
            "NotFoundError",
            "No active pointer with the given id is found.",
        ))
    }
}

/// `setPointerCapture`.
pub(crate) fn set(cx: &mut Cx<'_, '_, '_>, el: NodeId, pointer: i32) -> R<()> {
    known(pointer)?;
    if !cx.dom().is_connected(el) {
        return Err(Error::dom(
            "InvalidStateError",
            "The element is not connected.",
        ));
    }
    if cx.st().capture.held {
        cx.st().capture.pending = Some(el);
    }
    Ok(())
}

/// `releasePointerCapture`.
pub(crate) fn release(cx: &mut Cx<'_, '_, '_>, el: NodeId, pointer: i32) -> R<()> {
    known(pointer)?;
    if has(cx, el, pointer) {
        cx.st().capture.pending = None;
    }
    Ok(())
}

/// `hasPointerCapture`.
pub(crate) fn has(cx: &Cx<'_, '_, '_>, el: NodeId, pointer: i32) -> bool {
    pointer == ID && cx.st().capture.pending == Some(el)
}
