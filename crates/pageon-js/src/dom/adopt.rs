//! Objects that move to another document of this engine: a page and its frames of the same
//! origin insert each other's nodes (DOM, "adopt"). Each document has an arena and tables of
//! its own, so a node gets a new id; its wrapper is pointed there ([`crate::cv::point`]) and
//! stays the same object for scripts. What the document knew of the node moves along.

use std::collections::HashMap;

use pageon_dom::{NodeData, NodeId};

use crate::cv::{Cx, Error, Obj, R};
use crate::generated::Iface;
use crate::realm::{EventData, Slot, State, Target};

/// Most nodes that left a document it keeps the objects of, for records and events that name
/// them.
const MAX_LEFT: usize = 1024;

/// The node to insert into this document: one of another document is adopted.
pub(crate) fn node(cx: &mut Cx<'_, '_, '_>, obj: Obj) -> R<NodeId> {
    let Obj::Foreign(realm, id) = obj else {
        return obj.node();
    };
    let old = crate::frames::foreign(cx, realm)?;
    match old.dom.borrow().get(id).map(|n| &n.data) {
        None => return Err(Error::dom("NotFoundError", "the node is gone")),
        Some(NodeData::Document | NodeData::ShadowRoot { .. }) => {
            return Err(Error::dom(
                "HierarchyRequestError",
                "A document or a shadow root may not be inserted.",
            ));
        }
        Some(_) => {}
    }
    // It leaves the old document as by `remove()`; what that queues runs with the insertion.
    let object = crate::frames::enter(cx, old.clone(), |cx| {
        crate::dom::detach(cx, id)?;
        crate::dom::observers::tell(cx)?;
        let o = cx.wrap(Obj::Node(id));
        R::Ok(v8::Global::new(cx.scope, o))
    })
    .ok_or(Error::Terminated)??;
    let pairs = {
        let mut from = old.dom.borrow_mut();
        cx.dom_mut().take_from(&mut from, id)
    };
    let (Some(&(_, new)), true) = (pairs.first(), old.id != cx.realm.id) else {
        return Err(Error::dom("NotFoundError", "the node is gone"));
    };
    let moved = {
        let (mut from, mut to) = (old.st.borrow_mut(), cx.realm.st.borrow_mut());
        // Records and events of the old document still name the node.
        let moved = transfer(&mut from, &mut to, &cx.dom(), &pairs);
        from.wrappers.insert((0, id), object);
        from.left.push_back(id);
        if from.left.len() > MAX_LEFT
            && let Some(first) = from.left.pop_front()
        {
            from.wrappers.remove(&(0, first));
        }
        moved
    };
    for (object, iface, at) in moved {
        let o = v8::Local::new(cx.scope, &object);
        crate::cv::point(cx.scope, o, iface, cx.realm.id, at);
    }
    crate::dom::custom_elements::adopted(cx, &old, &pairs);
    Ok(new)
}

/// A wrapper to point at an object's new place.
type Moved = (v8::Global<v8::Object>, Iface, (u32, u32));

/// Moves what `from` knows of the first nodes of `pairs` to `to`, for the second ones.
fn transfer(
    from: &mut State,
    to: &mut State,
    dom: &pageon_dom::Dom,
    pairs: &[(NodeId, NodeId)],
) -> Vec<Moved> {
    let new: HashMap<NodeId, NodeId> = pairs.iter().copied().collect();
    let mut moved = Vec::new();
    for &(a, b) in pairs {
        if let Some(w) = from.wrappers.remove(&(0, a)) {
            let iface = crate::dom::node::iface_of(dom, b);
            moved.push((w.clone(), iface, (b.index(), b.generation())));
            to.wrappers.insert((0, b), w);
        }
        if let Some(l) = from.listeners.remove(&Target::Node(a)) {
            to.listeners.insert(Target::Node(b), l);
        }
        macro_rules! maps {
            ($($map:ident),*) => {$(
                if let Some(v) = from.$map.remove(&a) {
                    to.$map.insert(b, v);
                }
            )*};
        }
        maps!(media, output_defaults, dialog_return, files);
        macro_rules! sets {
            ($($set:ident),*) => {$(
                if from.$set.remove(&a) {
                    to.$set.insert(b);
                }
            )*};
        }
        sets!(started_scripts, force_async, by_parser);
    }
    // Other worlds make new objects.
    from.wrappers.retain(|(_, n), _| !new.contains_key(n));
    let keys: Vec<_> = from
        .handlers
        .keys()
        .filter(|(_, t, _)| matches!(t, Target::Node(n) if new.contains_key(n)))
        .cloned()
        .collect();
    for key in keys {
        if let (Some(mut h), Target::Node(n)) = (from.handlers.remove(&key), key.1) {
            h.inline_node = h.inline_node.and_then(|n| new.get(&n).copied());
            to.handlers.insert((key.0, Target::Node(new[&n]), key.2), h);
        }
    }
    // `style`, `classList` and `dataset` a script may hold.
    let same: Vec<_> = from
        .same
        .keys()
        .filter(|(n, _)| new.contains_key(n))
        .copied()
        .collect();
    for key in same {
        let Some(id) = from.same.remove(&key) else {
            continue;
        };
        let n = new[&key.0];
        let slot = match from.slot(id) {
            Some(Slot::Style(_)) => Slot::Style(n),
            Some(Slot::TokenList(_, a)) => Slot::TokenList(n, a),
            Some(Slot::DataSet(_)) => Slot::DataSet(n),
            _ => continue,
        };
        let (at, object) = shift(from, to, id, slot);
        to.same.insert((n, key.1), at);
        moved.extend(object);
    }
    moved
}

/// Gives the object `id` of `from` a place in `to`, with `slot`.
fn shift(from: &mut State, to: &mut State, id: u32, slot: Slot) -> (u32, Option<Moved>) {
    let entry = &mut from.slab[id as usize];
    let iface = entry.iface;
    let own = entry.wrappers.iter().position(|(w, _)| *w == 0);
    let object = own.map(|i| entry.wrappers.swap_remove(i).1);
    let at = to.alloc(iface, slot);
    if let Some(o) = &object {
        to.slab[at as usize].wrappers.push((0, o.clone()));
    }
    (at, object.map(|o| (o, iface, (at, 0))))
}

/// The event to dispatch in this document: one that another document's window made moves here.
pub(crate) fn event(cx: &mut Cx<'_, '_, '_>, obj: Obj) -> R<Obj> {
    let Obj::Away(realm, id) = obj else {
        return Ok(obj);
    };
    let old = crate::frames::foreign(cx, realm)?;
    let (at, moved) = {
        let (mut from, mut to) = (old.st.borrow_mut(), cx.realm.st.borrow_mut());
        let data = match from.slot_mut(id) {
            // One that is being dispatched stays: dispatching it again is an error.
            Some(Slot::Event(e)) if !e.dispatching => std::mem::take(&mut **e),
            _ => {
                return Err(Error::dom(
                    "InvalidStateError",
                    "The event is already being dispatched or was not initialized.",
                ));
            }
        };
        // What it says of nodes and objects of its document means nothing here.
        let data = EventData {
            target: None,
            current: None,
            related: data.related.filter(|t| *t == Target::Window),
            submitter: None,
            source: None,
            path: Vec::new(),
            ports: Vec::new(),
            drag: None,
            ranges: Vec::new(),
            ..data
        };
        shift(&mut from, &mut to, id, Slot::Event(Box::new(data)))
    };
    if let Some((object, iface, place)) = moved {
        let o = v8::Local::new(cx.scope, &object);
        crate::cv::point(cx.scope, o, iface, cx.realm.id, place);
    }
    Ok(Obj::Slab(at))
}

/// The objects an observer of this document uses in others, by realm.
pub(crate) type Twins = HashMap<u32, Vec<(u32, u32)>>;

/// Lets the observer `id` watch a node of realm `realm`: `f` runs there with an observer of
/// that document, which `make` makes the first time. It has the same callback and is the same
/// object to scripts.
pub(crate) fn observe(
    cx: &mut Cx<'_, '_, '_>,
    (id, iface): (u32, Iface),
    realm: u32,
    make: impl FnOnce(&mut Cx<'_, '_, '_>) -> Option<Slot>,
    f: impl FnOnce(&mut Cx<'_, '_, '_>, Obj) -> R<()>,
) -> R<()> {
    let there = crate::frames::foreign(cx, realm)?;
    let known = cx
        .st()
        .twins
        .get(&id)
        .and_then(|t| t.iter().find(|(r, _)| *r == realm).map(|&(_, other)| other));
    let twin = match known {
        Some(t) => t,
        None => {
            let slot = make(cx).ok_or_else(|| Error::Type("Illegal invocation".into()))?;
            let o = cx.wrap(Obj::Slab(id));
            let me = v8::Global::new(cx.scope, o);
            let mut st = there.st.borrow_mut();
            let twin = st.alloc(iface, slot);
            st.slab[twin as usize].wrappers.push((0, me));
            drop(st);
            cx.st().twins.entry(id).or_default().push((realm, twin));
            twin
        }
    };
    crate::frames::enter(cx, there, |cx| f(cx, Obj::Slab(twin))).ok_or(Error::Terminated)?
}

/// Runs `f` on what stands for the observer `id` in other documents, with their realms.
pub(crate) fn each_twin(
    cx: &mut Cx<'_, '_, '_>,
    id: u32,
    mut f: impl FnMut(&mut Cx<'_, '_, '_>, u32, Obj) -> R<()>,
) -> R<()> {
    let twins = cx.st().twins.get(&id).cloned().unwrap_or_default();
    for (realm, twin) in twins {
        if let Ok(there) = crate::frames::foreign(cx, realm) {
            crate::frames::enter(cx, there, |cx| f(cx, realm, Obj::Slab(twin)))
                .ok_or(Error::Terminated)??;
        }
    }
    Ok(())
}

/// Runs `f` for a node of another document in that document. What it makes there is named
/// from here.
pub(crate) fn there(
    cx: &mut Cx<'_, '_, '_>,
    realm: u32,
    f: impl FnOnce(&mut Cx<'_, '_, '_>) -> R<Obj>,
) -> R<Obj> {
    let other = crate::frames::foreign(cx, realm)?;
    Ok(
        match crate::frames::enter(cx, other, f).ok_or(Error::Terminated)?? {
            Obj::Slab(id) => Obj::Away(realm, id),
            Obj::Node(n) => Obj::Foreign(realm, n),
            other => other,
        },
    )
}
