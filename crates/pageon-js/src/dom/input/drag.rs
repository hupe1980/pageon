//! Dragging: with the pointer, as HTML drag and drop, and of files.

use super::*;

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
pub(super) fn draggable(
    cx: &Cx<'_, '_, '_>,
    el: NodeId,
) -> Option<(NodeId, Vec<crate::dom::dnd::Item>)> {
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
pub(super) fn drag_event(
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
pub(super) fn drag_over(cx: &mut Cx<'_, '_, '_>, el: NodeId, point: (f64, f64)) -> R<()> {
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
pub(super) fn drag_finish(
    cx: &mut Cx<'_, '_, '_>,
    el: NodeId,
    point: (f64, f64),
    drop: bool,
) -> R<Dragged> {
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
pub(super) fn scrolled(cx: &Cx<'_, '_, '_>, el: NodeId) -> (f64, f64) {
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
pub(super) fn follow(cx: &Cx<'_, '_, '_>, h: &mut Hold) {
    let Some(to) = h.to else { return };
    let now = scrolled(cx, to);
    h.end.0 -= now.0 - h.scrolled.0;
    h.end.1 -= now.1 - h.scrolled.1;
    h.scrolled = now;
}

/// Whether the page left the drag both ends. A page that follows the pointer may take the
/// dragged element away once it moves.
pub(super) fn holds(cx: &Cx<'_, '_, '_>, h: &Hold) -> bool {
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
pub(super) fn lies(cx: &Cx<'_, '_, '_>, p: (f64, f64), el: NodeId) -> bool {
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
