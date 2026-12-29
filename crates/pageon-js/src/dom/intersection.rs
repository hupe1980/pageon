//! `IntersectionObserver` (W3C Intersection Observer) against pageon's layout. At the end of
//! each task, after scroll events, targets are re-evaluated when they are new or when the
//! layout or a scroll position changed; an entry is queued when a target's threshold index
//! changed (the spec's "update intersection observations" steps). All observers are evaluated
//! before the first callback runs: a callback that changes the page costs the others no layout.

use pageon_dom::NodeId;
use pageon_layout::{Bounds, Margin};

use crate::cv::{self, Cx, Error, Obj, R, Value};
use crate::generated::{Iface, IntersectionObserverInit};
use crate::realm::Slot;

/// An `IntersectionObserver`.
#[derive(Debug, Clone)]
pub struct IoData {
    callback: Value,
    root: Option<NodeId>,
    root_margin: Margin,
    scroll_margin: Margin,
    thresholds: Vec<f64>,
    targets: Vec<NodeId>,
    /// Targets observed since the last notification.
    fresh: Vec<NodeId>,
    queue: Vec<u32>,
    /// Per target: the last threshold index.
    state: std::collections::HashMap<NodeId, usize>,
    /// (mutations, scroll moves) at the last evaluation.
    seen: (u64, u64),
}

impl IoData {
    /// Entries nobody took yet.
    pub(crate) fn queue(&self) -> &[u32] {
        &self.queue
    }

    /// The element whose box targets are compared with.
    pub(crate) fn root(&self) -> Option<NodeId> {
        self.root
    }

    /// Stops watching the others.
    pub(crate) fn retain(&mut self, here: impl Fn(&NodeId) -> bool) {
        self.targets.retain(&here);
        self.fresh.retain(&here);
        self.state.retain(|n, _| here(n));
    }
}

/// An `IntersectionObserverEntry`.
#[derive(Debug, Clone)]
pub struct EntryData {
    time: f64,
    root_bounds: Option<[f64; 4]>,
    bounding: [f64; 4],
    intersection: [f64; 4],
    intersecting: bool,
    ratio: f64,
    target: NodeId,
}

impl EntryData {
    /// What crossed.
    pub(crate) fn target(&self) -> NodeId {
        self.target
    }
}

fn io(cx: &Cx<'_, '_, '_>, this: Obj) -> R<u32> {
    let id = this.slab()?;
    match cx.realm.st.borrow().slot(id) {
        Some(Slot::Intersection(_)) => Ok(id),
        _ => Err(Error::Type("Illegal invocation".into())),
    }
}

fn with_io<T>(cx: &Cx<'_, '_, '_>, id: u32, f: impl FnOnce(&mut IoData) -> T) -> Option<T> {
    match cx.realm.st.borrow_mut().slot_mut(id) {
        Some(Slot::Intersection(o)) => Some(f(o)),
        _ => None,
    }
}

fn entry(cx: &Cx<'_, '_, '_>, this: Obj) -> R<EntryData> {
    match cx.realm.st.borrow().slot(this.slab()?) {
        Some(Slot::IoEntry(e)) => Ok((**e).clone()),
        _ => Err(Error::Type("Illegal invocation".into())),
    }
}

fn rect(cx: &mut Cx<'_, '_, '_>, r: [f64; 4]) -> Obj {
    cx.alloc(Iface::DOMRect, Slot::Rect(r))
}

pub mod intersection_observer {
    use super::*;

    /// `new IntersectionObserver(callback, options)`.
    pub fn constructor(
        cx: &mut Cx<'_, '_, '_>,
        callback: Value,
        init: IntersectionObserverInit,
    ) -> R<Obj> {
        if !cx.local(&callback).is_function() {
            return Err(Error::Type(
                "Failed to construct 'IntersectionObserver': parameter 1 is not of type 'Function'.".into(),
            ));
        }
        let root = match &init.root {
            None => None,
            Some(v) => {
                let l = cx.local(v);
                if l.is_null_or_undefined() {
                    None
                } else {
                    match cv::unwrap_any(cx, l) {
                        Some((Obj::Node(n), i)) if i.is_a(Iface::Element) => Some(n),
                        Some((Obj::Node(_), _)) => None,
                        _ => {
                            return Err(Error::Type(
                                "Failed to construct 'IntersectionObserver': 'root' is not an Element or Document.".into(),
                            ));
                        }
                    }
                }
            }
        };
        let mut thresholds = match &init.threshold {
            None => vec![0.0],
            Some(v) => {
                let l = cx.local(v);
                if let Ok(a) = v8::Local::<v8::Array>::try_from(l) {
                    let mut t = Vec::new();
                    for i in 0..a.length() {
                        let x = a
                            .get_index(cx.scope, i)
                            .and_then(|x| x.number_value(cx.scope))
                            .unwrap_or(f64::NAN);
                        t.push(x);
                    }
                    if t.is_empty() { vec![0.0] } else { t }
                } else {
                    vec![l.number_value(cx.scope).unwrap_or(f64::NAN)]
                }
            }
        };
        if thresholds.iter().any(|t| !t.is_finite()) {
            return Err(Error::Type(
                "Failed to construct 'IntersectionObserver': The provided double value is non-finite.".into(),
            ));
        }
        if thresholds.iter().any(|t| !(0.0..=1.0).contains(t)) {
            return Err(Error::Range(
                "Failed to construct 'IntersectionObserver': Threshold values must be numbers between 0 and 1".into(),
            ));
        }
        thresholds.sort_by(f64::total_cmp);
        let margin = |name: &str, text: &str| {
            Margin::parse(text).ok_or_else(|| {
                Error::dom(
                    "SyntaxError",
                    format!("Failed to construct 'IntersectionObserver': {name} must be specified in pixels or percent."),
                )
            })
        };
        let root_margin = margin("rootMargin", &init.root_margin)?;
        let scroll_margin = margin("scrollMargin", &init.scroll_margin)?;
        Ok(cx.alloc(
            Iface::IntersectionObserver,
            Slot::Intersection(Box::new(IoData {
                callback,
                root,
                root_margin,
                scroll_margin,
                thresholds,
                targets: Vec::new(),
                fresh: Vec::new(),
                queue: Vec::new(),
                state: std::collections::HashMap::new(),
                seen: (0, 0),
            })),
        ))
    }

    pub fn get_root(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Value>> {
        let id = io(cx, this)?;
        let root = with_io(cx, id, |o| o.root).flatten();
        Ok(root.map(|n| {
            let w = cx.wrap(Obj::Node(n));
            cx.keep(w.into())
        }))
    }

    pub fn get_root_margin(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        let id = io(cx, this)?;
        Ok(with_io(cx, id, |o| o.root_margin.to_string()).unwrap_or_default())
    }

    pub fn get_scroll_margin(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        let id = io(cx, this)?;
        Ok(with_io(cx, id, |o| o.scroll_margin.to_string()).unwrap_or_default())
    }

    pub fn get_thresholds(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Vec<f64>> {
        let id = io(cx, this)?;
        Ok(with_io(cx, id, |o| o.thresholds.clone()).unwrap_or_default())
    }

    /// `observe(target)`: the target is reported at the end of this task.
    pub fn observe(cx: &mut Cx<'_, '_, '_>, this: Obj, target: Obj) -> R<()> {
        let id = io(cx, this)?;
        if let Obj::Foreign(realm, n) = target {
            let make = |cx: &mut Cx<'_, '_, '_>| {
                with_io(cx, id, |o| {
                    Slot::Intersection(Box::new(IoData {
                        callback: o.callback.clone(),
                        // An element of this document is no root for that one.
                        root: None,
                        root_margin: o.root_margin,
                        scroll_margin: o.scroll_margin,
                        thresholds: o.thresholds.clone(),
                        targets: Vec::new(),
                        fresh: Vec::new(),
                        queue: Vec::new(),
                        state: std::collections::HashMap::new(),
                        seen: (0, 0),
                    }))
                })
            };
            let me = (id, Iface::IntersectionObserver);
            return crate::dom::adopt::observe(cx, me, realm, make, |cx, twin| {
                observe(cx, twin, Obj::Node(n))
            });
        }
        let target = target.node()?;
        with_io(cx, id, |o| {
            if !o.targets.contains(&target) {
                o.targets.push(target);
                o.fresh.push(target);
            }
        });
        let mut st = cx.realm.st.borrow_mut();
        if !st.intersections.contains(&id) {
            st.intersections.push(id);
        }
        Ok(())
    }

    pub fn unobserve(cx: &mut Cx<'_, '_, '_>, this: Obj, target: Obj) -> R<()> {
        let id = io(cx, this)?;
        if let Obj::Foreign(at, n) = target {
            return crate::dom::adopt::each_twin(cx, id, |cx, realm, twin| {
                if realm == at {
                    unobserve(cx, twin, Obj::Node(n))?;
                }
                Ok(())
            });
        }
        let target = target.node()?;
        with_io(cx, id, |o| {
            o.targets.retain(|t| *t != target);
            o.fresh.retain(|t| *t != target);
            o.state.remove(&target);
        });
        Ok(())
    }

    pub fn disconnect(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<()> {
        let id = io(cx, this)?;
        crate::dom::adopt::each_twin(cx, id, |cx, _, twin| disconnect(cx, twin))?;
        with_io(cx, id, |o| {
            o.targets.clear();
            o.fresh.clear();
            o.queue.clear();
            o.state.clear();
        });
        cx.realm.st.borrow_mut().intersections.retain(|&o| o != id);
        Ok(())
    }

    pub fn take_records(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Vec<Obj>> {
        let id = io(cx, this)?;
        Ok(with_io(cx, id, |o| std::mem::take(&mut o.queue))
            .unwrap_or_default()
            .into_iter()
            .map(Obj::Slab)
            .collect())
    }
}

pub mod intersection_observer_entry {
    use super::*;

    pub fn get_time(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        Ok(entry(cx, this)?.time)
    }
    pub fn get_root_bounds(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        Ok(entry(cx, this)?.root_bounds.map(|r| rect(cx, r)))
    }
    pub fn get_bounding_client_rect(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        let r = entry(cx, this)?.bounding;
        Ok(rect(cx, r))
    }
    pub fn get_intersection_rect(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        let r = entry(cx, this)?.intersection;
        Ok(rect(cx, r))
    }
    pub fn get_is_intersecting(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        Ok(entry(cx, this)?.intersecting)
    }
    pub fn get_intersection_ratio(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        Ok(entry(cx, this)?.ratio)
    }
    pub fn get_target(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        Ok(Obj::Node(entry(cx, this)?.target))
    }
}

/// A `DOMRect`'s x, y, width and height.
fn xywh(b: Bounds) -> [f64; 4] {
    [b.x0, b.y0, b.x1 - b.x0, b.y1 - b.y0]
}

/// The entry of a target and its threshold index: the first threshold above the visible part's
/// ratio (or their count), 0 when nothing of the target touches the root.
///
/// `isIntersecting` needs the smallest threshold, as in browsers
/// (web-platform-tests `isIntersecting-threshold.html`): half a target is not "intersecting"
/// for an observer that asked for all of it.
fn evaluate(
    root_bounds: Option<Bounds>,
    found: Option<pageon_layout::Intersection>,
    thresholds: &[f64],
    target: NodeId,
    time: f64,
) -> (EntryData, usize) {
    let mut e = EntryData {
        time,
        root_bounds: Some([0.0; 4]),
        bounding: [0.0; 4],
        intersection: [0.0; 4],
        intersecting: false,
        ratio: 0.0,
        target,
    };
    let Some(i) = found else {
        return (e, 0);
    };
    e.root_bounds = root_bounds.map(xywh);
    e.bounding = xywh(i.target);
    let Some(visible) = i.visible else {
        return (e, 0);
    };
    e.intersection = xywh(visible);
    let area = i.target.area();
    e.ratio = if area > 0.0 {
        (visible.area() / area).clamp(0.0, 1.0)
    } else {
        1.0
    };
    let index = thresholds
        .iter()
        .position(|&t| t > e.ratio)
        .unwrap_or(thresholds.len());
    e.intersecting = index > 0;
    (e, index)
}

/// Whether observers that read the layout (intersection, resize) may run now: in the first
/// update of a frame of the virtual clock, as browsers observe when they render (`now_anyway`:
/// the event loop's update at the frame's end). Tasks later in the frame leave theirs due.
pub(crate) fn rendering(cx: &Cx<'_, '_, '_>, now_anyway: bool) -> bool {
    let sh = cx.realm.shared.borrow();
    now_anyway || sh.frame_at(sh.now) != sh.frame
}

/// Leaves this document's rendering update for the end of the frame.
pub(crate) fn defer(cx: &Cx<'_, '_, '_>) {
    let realm = cx.realm.id;
    cx.realm.shared.borrow_mut().render_due.insert(realm);
}

/// A task may have changed the document of a frame, or that around it: those with observers
/// that read the layout look again at the end of the frame.
pub(crate) fn defer_others(cx: &Cx<'_, '_, '_>) {
    let mut sh = cx.realm.shared.borrow_mut();
    if sh.realms.len() < 2 {
        return;
    }
    let due: Vec<usize> = sh
        .realms
        .iter()
        .filter_map(std::rc::Weak::upgrade)
        .filter(|r| r.id != cx.realm.id)
        .filter(|r| {
            let st = r.st.borrow();
            !st.closed && !(st.resize_observers.is_empty() && st.intersections.is_empty())
        })
        .map(|r| r.id)
        .collect();
    sh.render_due.extend(due);
}

/// Records a rendering update of this document in the current frame.
pub(crate) fn rendered(cx: &Cx<'_, '_, '_>) {
    let realm = cx.realm.id;
    let mut sh = cx.realm.shared.borrow_mut();
    sh.frame = sh.frame_at(sh.now);
    sh.render_due.remove(&realm);
}

/// Re-evaluates observers whose targets are new or whose layout or scroll changed, and calls
/// back those with entries. Returns whether any callback ran.
///
/// Observations need a layout, so they are made only in a rendering update (`render`, see
/// [`rendering`]); otherwise they are left due.
pub(crate) fn deliver(cx: &mut Cx<'_, '_, '_>, render: bool) -> R<bool> {
    let (observers, now) = {
        let st = cx.realm.st.borrow();
        (st.intersections.clone(), (st.mutations, st.scroll.moves))
    };
    if observers.is_empty() {
        return Ok(false);
    }
    // Nothing new to observe: no layout needed.
    let work = observers
        .iter()
        .any(|&id| with_io(cx, id, |o| o.seen != now || !o.fresh.is_empty()).unwrap_or(false));
    if !work {
        return Ok(false);
    }
    if !render {
        defer(cx);
        return Ok(false);
    }
    let time = {
        let sh = cx.realm.shared.borrow();
        sh.now - sh.origin
    };
    // Taken once: nothing below runs script until every observer is evaluated.
    let layout = {
        let _c = crate::realm::cause("IntersectionObserver");
        cx.realm.layout()
    };
    for &id in &observers {
        let Some((root, margins, due, thresholds)) = with_io(cx, id, |o| {
            let due: Vec<NodeId> = if o.seen == now {
                std::mem::take(&mut o.fresh)
            } else {
                o.fresh.clear();
                o.targets.clone()
            };
            o.seen = now;
            (
                o.root,
                (o.root_margin, o.scroll_margin),
                due,
                o.thresholds.clone(),
            )
        }) else {
            continue;
        };
        let bounds = layout.root_bounds(root, &margins.0);
        for t in due {
            if cx.dom().get(t).is_none() {
                continue;
            }
            let found = bounds.and_then(|b| layout.intersection(root, b, &margins.1, t));
            let (e, index) = evaluate(bounds, found, &thresholds, t, time);
            if with_io(cx, id, |o| o.state.insert(t, index)) == Some(Some(index)) {
                continue;
            }
            let e = cx.alloc(Iface::IntersectionObserverEntry, Slot::IoEntry(Box::new(e)));
            if let Ok(e) = e.slab() {
                with_io(cx, id, |o| o.queue.push(e));
            }
        }
    }
    drop(layout);
    let mut ran = false;
    for id in observers {
        let Some((callback, queue)) = with_io(cx, id, |o| {
            (o.callback.clone(), std::mem::take(&mut o.queue))
        }) else {
            continue;
        };
        if queue.is_empty() {
            continue;
        }
        // Records are delivered in the observer's world, as its own wrappers.
        let world = cx.world_of(&callback);
        cx.in_world(world, |cx| {
            let items: Vec<v8::Local<v8::Value>> = queue
                .into_iter()
                .map(|e| cx.wrap(Obj::Slab(e)).into())
                .collect();
            let list: v8::Local<v8::Value> = v8::Array::new_with_elements(cx.scope, &items).into();
            let me: v8::Local<v8::Value> = cx.wrap(Obj::Slab(id)).into();
            cx.invoke(&callback, me, &[list, me])
        })?;
        ran = true;
    }
    Ok(ran)
}
