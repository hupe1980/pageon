//! `MutationObserver` and `MutationRecord` (DOM §4.3): the document logs its changes while
//! somebody listens. Each binding call that changed it ends with [`settle`], which turns the
//! changes into records for the observers registered then, and queues the microtask that
//! delivers them.

use pageon_dom::{Mutation, NodeId, Notice};

use crate::cv::{Cx, Error, Obj, R, Value};
use crate::generated::{Iface, MutationObserverInit};
use crate::realm::Slot;

/// One `observe(target, options)` registration (options already normalized).
#[derive(Debug, Clone)]
pub struct Registration {
    target: NodeId,
    child_list: bool,
    attributes: bool,
    character_data: bool,
    subtree: bool,
    attribute_old_value: bool,
    character_data_old_value: bool,
    attribute_filter: Option<Vec<String>>,
    /// Made for a subtree that left an observed one: what happens there still counts until
    /// the next delivery (DOM's transient registered observers).
    transient: bool,
}

/// A `MutationObserver`.
#[derive(Debug, Clone)]
pub struct ObserverData {
    callback: Value,
    registrations: Vec<Registration>,
    queue: Vec<u32>,
}

impl ObserverData {
    /// Records nobody took yet.
    pub(crate) fn queue(&self) -> &[u32] {
        &self.queue
    }

    /// Stops watching the others.
    pub(crate) fn retain(&mut self, here: impl Fn(&NodeId) -> bool) {
        self.registrations.retain(|r| here(&r.target));
    }
}

/// A `MutationRecord`.
#[derive(Debug, Clone)]
pub struct RecordData {
    kind: &'static str,
    target: NodeId,
    added: Vec<NodeId>,
    removed: Vec<NodeId>,
    previous: Option<NodeId>,
    next: Option<NodeId>,
    name: Option<String>,
    old: Option<String>,
    lists: [Option<u32>; 2],
}

impl RecordData {
    /// The nodes it names.
    pub(crate) fn nodes(&self) -> impl Iterator<Item = NodeId> + '_ {
        let lists = self.added.iter().chain(&self.removed).copied();
        let around = self.previous.into_iter().chain(self.next);
        lists.chain(around).chain([self.target])
    }

    /// `addedNodes` and `removedNodes`, once made.
    pub(crate) fn lists(&self) -> impl Iterator<Item = u32> + '_ {
        self.lists.iter().flatten().copied()
    }
}

fn observer(cx: &Cx<'_, '_, '_>, this: Obj) -> R<u32> {
    let id = this.slab()?;
    match cx.realm.st.borrow().slot(id) {
        Some(Slot::Observer(_)) => Ok(id),
        _ => Err(Error::Type("Illegal invocation".into())),
    }
}

fn record(cx: &Cx<'_, '_, '_>, this: Obj) -> R<RecordData> {
    match cx.realm.st.borrow().slot(this.slab()?) {
        Some(Slot::Record(r)) => Ok((**r).clone()),
        _ => Err(Error::Type("Illegal invocation".into())),
    }
}

/// Whether any observer of the realm has a registration, or any custom element is defined
/// (the document logs changes only then).
pub(crate) fn update_observing(cx: &Cx<'_, '_, '_>) {
    let on = {
        let st = cx.realm.st.borrow();
        !st.observers.is_empty() || st.custom.active()
    };
    cx.realm.dom.borrow_mut().set_observing(on);
}

pub mod mutation_observer {
    use super::*;

    /// `new MutationObserver(callback)`.
    pub fn constructor(cx: &mut Cx<'_, '_, '_>, callback: Value) -> R<Obj> {
        if !cx.local(&callback).is_function() {
            return Err(Error::Type(
                "Failed to construct 'MutationObserver': parameter 1 is not of type 'Function'."
                    .into(),
            ));
        }
        Ok(cx.alloc(
            Iface::MutationObserver,
            Slot::Observer(Box::new(ObserverData {
                callback,
                registrations: Vec::new(),
                queue: Vec::new(),
            })),
        ))
    }

    /// `observe(target, options)`, with the DOM standard's option rules.
    pub fn observe(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        target: Obj,
        o: MutationObserverInit,
    ) -> R<()> {
        let id = observer(cx, this)?;
        if let Obj::Foreign(realm, n) = target {
            let make = |cx: &mut Cx<'_, '_, '_>| match cx.st().slot(id) {
                Some(Slot::Observer(o)) => Some(Slot::Observer(Box::new(ObserverData {
                    callback: o.callback.clone(),
                    registrations: Vec::new(),
                    queue: Vec::new(),
                }))),
                _ => None,
            };
            let me = (id, Iface::MutationObserver);
            return crate::dom::adopt::observe(cx, me, realm, make, |cx, twin| {
                observe(cx, twin, Obj::Node(n), o)
            });
        }
        if crate::dom::attrs::of(cx, target).is_some() {
            return Ok(()); // Nothing in an attribute changes that observers hear of.
        }
        let target = target.node()?;
        let attributes = o
            .attributes
            .unwrap_or(o.attribute_old_value.is_some() || o.attribute_filter.is_some());
        let character_data = o
            .character_data
            .unwrap_or(o.character_data_old_value.is_some());
        let fail = |m: &str| {
            Err(Error::Type(format!(
                "Failed to execute 'observe' on 'MutationObserver': {m}"
            )))
        };
        if !o.child_list && !attributes && !character_data {
            return fail(
                "The options object must set at least one of 'attributes', 'characterData', or 'childList' to true.",
            );
        }
        if o.attribute_old_value == Some(true) && !attributes {
            return fail(
                "The options object may only set 'attributeOldValue' to true when 'attributes' is true or not present.",
            );
        }
        if o.attribute_filter.is_some() && !attributes {
            return fail(
                "The options object may only set 'attributeFilter' when 'attributes' is true or not present.",
            );
        }
        if o.character_data_old_value == Some(true) && !character_data {
            return fail(
                "The options object may only set 'characterDataOldValue' to true when 'characterData' is true or not present.",
            );
        }
        let reg = Registration {
            target,
            child_list: o.child_list,
            attributes,
            character_data,
            subtree: o.subtree,
            attribute_old_value: o.attribute_old_value.unwrap_or(false),
            character_data_old_value: o.character_data_old_value.unwrap_or(false),
            attribute_filter: o.attribute_filter,
            transient: false,
        };
        {
            let mut st = cx.realm.st.borrow_mut();
            if let Some(Slot::Observer(ob)) = st.slot_mut(id) {
                match ob
                    .registrations
                    .iter_mut()
                    .find(|r| r.target == target && !r.transient)
                {
                    Some(r) => *r = reg,
                    None => {
                        let i = ob.registrations.len();
                        ob.registrations.push(reg);
                        if let Some(at) = &mut st.observed {
                            at.entry(target).or_default().push((id, i));
                        }
                    }
                }
            }
            // Told in the order they were made (ids grow), not the order they began.
            if let Err(at) = st.observers.binary_search(&id) {
                st.observers.insert(at, id);
            }
        }
        update_observing(cx);
        Ok(())
    }

    /// `disconnect()`: no more records, and the queued ones are dropped.
    pub fn disconnect(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<()> {
        let id = observer(cx, this)?;
        crate::dom::adopt::each_twin(cx, id, |cx, _, twin| disconnect(cx, twin))?;
        {
            let mut st = cx.realm.st.borrow_mut();
            if let Some(Slot::Observer(ob)) = st.slot_mut(id) {
                let left = std::mem::take(&mut ob.registrations);
                ob.queue.clear();
                if let Some(at) = &mut st.observed {
                    for r in left {
                        if let Some(here) = at.get_mut(&r.target) {
                            here.retain(|&(o, _)| o != id);
                        }
                    }
                }
            }
            st.observers.retain(|&o| o != id);
        }
        update_observing(cx);
        Ok(())
    }

    /// `takeRecords()`: the queued records, now not delivered.
    pub fn take_records(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Vec<Obj>> {
        let id = observer(cx, this)?;
        // Changes the parser made since are not logged into records yet.
        settle(cx)?;
        let mut away = Vec::new();
        crate::dom::adopt::each_twin(cx, id, |cx, realm, twin| {
            let all = take_records(cx, twin)?;
            away.extend(
                all.into_iter()
                    .filter_map(|o| Some(Obj::Away(realm, o.slab().ok()?))),
            );
            Ok(())
        })?;
        let mut st = cx.realm.st.borrow_mut();
        let mut own: Vec<Obj> = match st.slot_mut(id) {
            Some(Slot::Observer(ob)) => std::mem::take(&mut ob.queue)
                .into_iter()
                .map(Obj::Slab)
                .collect(),
            _ => Vec::new(),
        };
        own.append(&mut away);
        Ok(own)
    }
}

pub mod mutation_record {
    use super::*;

    fn list(cx: &mut Cx<'_, '_, '_>, this: Obj, which: usize) -> R<Obj> {
        let r = record(cx, this)?;
        if let Some(l) = r.lists[which] {
            return Ok(Obj::Slab(l));
        }
        let nodes = if which == 0 { r.added } else { r.removed };
        let l = cx
            .alloc(Iface::NodeList, Slot::Static(nodes.into()))
            .slab()?;
        if let Some(Slot::Record(rec)) = cx.realm.st.borrow_mut().slot_mut(this.slab()?) {
            rec.lists[which] = Some(l);
        }
        Ok(Obj::Slab(l))
    }

    pub fn get_type_(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        Ok(record(cx, this)?.kind.to_string())
    }
    pub fn get_target(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        Ok(Obj::Node(record(cx, this)?.target))
    }
    pub fn get_added_nodes(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        list(cx, this, 0)
    }
    pub fn get_removed_nodes(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        list(cx, this, 1)
    }
    pub fn get_previous_sibling(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        Ok(record(cx, this)?.previous.map(Obj::Node))
    }
    pub fn get_next_sibling(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        Ok(record(cx, this)?.next.map(Obj::Node))
    }
    pub fn get_attribute_name(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<String>> {
        Ok(record(cx, this)?.name)
    }
    pub fn get_attribute_namespace(_cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<Option<String>> {
        Ok(None)
    }
    pub fn get_old_value(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<String>> {
        Ok(record(cx, this)?.old)
    }
}

/// Ends an operation that may have changed the document: records for mutation observers, the
/// inline scripts it inserted, then custom element reactions.
pub(crate) fn settle(cx: &mut Cx<'_, '_, '_>) -> R<()> {
    tell(cx)?;
    loop {
        let scripts = std::mem::take(&mut cx.st().inserted_scripts);
        if scripts.is_empty() {
            break;
        }
        for s in scripts {
            crate::engine::run_inline(cx, s)?;
        }
    }
    crate::dom::custom_elements::react(cx)
}

/// Turns what changed into records and reactions, and runs none yet.
pub(crate) fn tell(cx: &mut Cx<'_, '_, '_>) -> R<()> {
    // Not `dom_mut`: looking is no change of the document.
    let notices = cx.realm.dom.borrow_mut().take_notices();
    for n in notices {
        match n {
            Notice::Source(script) => crate::modules::inserted(cx, &[script]),
            Notice::Image(img) => crate::dom::images::source_set(cx, img)?,
            Notice::Frame(owner) => crate::frames::source_set(cx, owner),
            Notice::Options { parent, added } => {
                crate::dom::html::selectedness(cx, parent, added);
            }
        }
    }
    let log = {
        let mut dom = cx.realm.dom.borrow_mut();
        if dom.changed() {
            dom.take_mutations()
        } else {
            Vec::new()
        }
    };
    if !log.is_empty() {
        crate::dom::custom_elements::changed(cx, &log);
        if queue(cx, log) && !std::mem::replace(&mut cx.st().observers_told, true) {
            let f = v8::Function::builder(notify)
                .build(cx.scope)
                .ok_or(Error::Terminated)?;
            cx.scope.enqueue_microtask(f);
        }
    }
    Ok(())
}

/// The microtask that delivers records.
fn notify(scope: &mut v8::PinScope, args: v8::FunctionCallbackArguments, mut rv: v8::ReturnValue) {
    crate::cv::call(scope, &args, &mut rv, |cx, _| {
        deliver(cx)?;
        cx.ret(())
    });
}

/// What one record tells.
enum Change {
    /// Children of a node, taken out and put in at one place.
    Children {
        target: NodeId,
        added: Vec<NodeId>,
        removed: Vec<NodeId>,
        previous: Option<NodeId>,
        next: Option<NodeId>,
    },
    Other(Mutation),
}

/// The changes of one operation: `innerHTML = …`, `append(a, b)` or `replaceChild(a, b)`
/// changes the children of a node at one place, which is one record (DOM §4.2.3), however many
/// nodes it moves.
fn join(log: Vec<Mutation>) -> Vec<Change> {
    let mut out: Vec<Change> = Vec::new();
    let mut last: std::collections::HashMap<NodeId, usize> = std::collections::HashMap::new();
    for m in log {
        let Mutation::ChildList {
            target: at,
            added: new,
            removed: gone,
            previous: before,
            next: after,
        } = m
        else {
            out.push(Change::Other(m));
            continue;
        };
        if let Some(Change::Children {
            added,
            removed,
            previous,
            next,
            ..
        }) = last.get(&at).and_then(|&i| out.get_mut(i))
        {
            match (new, gone) {
                // The next one out, before anything came in.
                (None, Some(g)) if added.is_empty() && *next == Some(g) && *previous == before => {
                    removed.push(g);
                    *next = after;
                    continue;
                }
                // The next one in, behind the last or where the first went out.
                (Some(n), None)
                    if *next == after && before == added.last().copied().or(*previous) =>
                {
                    added.push(n);
                    continue;
                }
                _ => {}
            }
        }
        last.insert(at, out.len());
        out.push(Change::Children {
            target: at,
            added: new.into_iter().collect(),
            removed: gone.into_iter().collect(),
            previous: before,
            next: after,
        });
    }
    out
}

/// Queues the changes as records for the observers interested in them. Returns whether there
/// was any.
fn queue(cx: &mut Cx<'_, '_, '_>, mutations: Vec<Mutation>) -> bool {
    if cx.realm.st.borrow().observers.is_empty() {
        return false;
    }
    observed(cx);
    let mut any = false;
    for m in join(mutations) {
        let (target, kind) = match &m {
            Change::Children { target, .. } => (*target, "childList"),
            Change::Other(Mutation::Attribute { target, .. }) => (*target, "attributes"),
            Change::Other(Mutation::CharacterData { target, .. }) => (*target, "characterData"),
            Change::Other(Mutation::ChildList { .. }) => continue,
        };
        // The registrations that see it (on the target, or above it with `subtree`), by observer.
        let mut near: Vec<(u32, usize)> = {
            let dom = cx.realm.dom.borrow();
            let st = cx.realm.st.borrow();
            let sees = |&(o, i): &(u32, usize)| match st.slot(o) {
                Some(Slot::Observer(ob)) => {
                    (ob.registrations.get(i)).is_some_and(|r| r.target == target || r.subtree)
                }
                _ => false,
            };
            std::iter::successors(Some(target), |&n| dom.parent(n))
                .filter_map(|n| st.observed.as_ref()?.get(&n))
                .flatten()
                .copied()
                .filter(sees)
                .collect()
        };
        near.sort_unstable();
        for group in near.chunk_by(|a, b| a.0 == b.0) {
            let o = group[0].0;
            let st = cx.realm.st.borrow();
            let Some(Slot::Observer(ob)) = st.slot(o) else {
                continue;
            };
            let seeing = || group.iter().filter_map(|&(_, i)| ob.registrations.get(i));
            let mut wants = false;
            let mut old_value = false;
            for r in seeing() {
                let ok = match &m {
                    Change::Children { .. } => r.child_list,
                    Change::Other(Mutation::Attribute { name, .. }) => {
                        r.attributes
                            && r.attribute_filter
                                .as_ref()
                                .is_none_or(|f| f.iter().any(|x| x == name))
                    }
                    Change::Other(_) => r.character_data,
                };
                if ok {
                    wants = true;
                    old_value |= match &m {
                        Change::Other(Mutation::Attribute { .. }) => r.attribute_old_value,
                        Change::Other(_) => r.character_data_old_value,
                        Change::Children { .. } => false,
                    };
                }
            }
            // What leaves an observed subtree is observed until the next delivery.
            let gone: &[NodeId] = match &m {
                Change::Children { removed, .. } => removed,
                Change::Other(_) => &[],
            };
            let follow: Vec<Registration> = seeing()
                .filter(|r| r.subtree)
                .flat_map(|r| {
                    gone.iter().map(|g| Registration {
                        target: *g,
                        transient: true,
                        ..r.clone()
                    })
                })
                .collect();
            drop(st);
            if !follow.is_empty() {
                let mut st = cx.realm.st.borrow_mut();
                let at = follow.iter().map(|r| r.target).collect::<Vec<_>>();
                let mut first = 0;
                if let Some(Slot::Observer(ob)) = st.slot_mut(o) {
                    first = ob.registrations.len();
                    ob.registrations.extend(follow);
                }
                if let Some(observed) = &mut st.observed {
                    for (i, target) in at.into_iter().enumerate() {
                        observed.entry(target).or_default().push((o, first + i));
                    }
                }
            }
            if !wants {
                continue;
            }
            let rec = match &m {
                Change::Children {
                    added,
                    removed,
                    previous,
                    next,
                    ..
                } => RecordData {
                    kind,
                    target,
                    added: added.clone(),
                    removed: removed.clone(),
                    previous: *previous,
                    next: *next,
                    name: None,
                    old: None,
                    lists: [None, None],
                },
                Change::Other(Mutation::Attribute { name, old, .. }) => RecordData {
                    kind,
                    target,
                    added: Vec::new(),
                    removed: Vec::new(),
                    previous: None,
                    next: None,
                    name: Some(name.clone()),
                    old: if old_value { old.clone() } else { None },
                    lists: [None, None],
                },
                Change::Other(Mutation::CharacterData { old, .. }) => RecordData {
                    kind,
                    target,
                    added: Vec::new(),
                    removed: Vec::new(),
                    previous: None,
                    next: None,
                    name: None,
                    old: old_value.then(|| old.clone()),
                    lists: [None, None],
                },
                Change::Other(Mutation::ChildList { .. }) => continue,
            };
            let r = cx.alloc(Iface::MutationRecord, Slot::Record(Box::new(rec)));
            if let (Ok(r), Some(Slot::Observer(ob))) =
                (r.slab(), cx.realm.st.borrow_mut().slot_mut(o))
            {
                ob.queue.push(r);
                any = true;
            }
        }
    }
    any
}

/// Collects the registrations at each node (observer, index), if that is not known.
fn observed(cx: &Cx<'_, '_, '_>) {
    let mut st = cx.realm.st.borrow_mut();
    if st.observed.is_some() {
        return;
    }
    let mut at = std::collections::HashMap::<NodeId, Vec<(u32, usize)>>::new();
    for &o in &st.observers {
        if let Some(Slot::Observer(ob)) = st.slot(o) {
            for (i, r) in ob.registrations.iter().enumerate() {
                at.entry(r.target).or_default().push((o, i));
            }
        }
    }
    st.observed = Some(at);
}

/// Notifies mutation observers: calls each observer that has records with them, in creation
/// order. Returns whether any callback ran.
pub(crate) fn deliver(cx: &mut Cx<'_, '_, '_>) -> R<bool> {
    settle(cx)?;
    cx.st().observers_told = false;
    let mut ran = false;
    let observers = cx.realm.st.borrow().observers.clone();
    for o in observers {
        let (callback, records) = {
            let mut st = cx.realm.st.borrow_mut();
            match st.slot_mut(o) {
                // The isolate is locked here (delivery runs inside a task), so the callback's
                // handle may be cloned.
                Some(Slot::Observer(ob)) => {
                    let before = ob.registrations.len();
                    ob.registrations.retain(|r| !r.transient);
                    let fewer = ob.registrations.len() < before;
                    let due = (!ob.queue.is_empty())
                        .then(|| (ob.callback.clone(), std::mem::take(&mut ob.queue)));
                    if fewer {
                        st.observed = None;
                    }
                    let Some(due) = due else { continue };
                    due
                }
                _ => continue,
            }
        };
        // Records are delivered in the observer's world, as its own wrappers.
        let world = cx.world_of(&callback);
        cx.in_world(world, |cx| {
            let items: Vec<v8::Local<v8::Value>> = records
                .into_iter()
                .map(|r| cx.wrap(Obj::Slab(r)).into())
                .collect();
            let list: v8::Local<v8::Value> = v8::Array::new_with_elements(cx.scope, &items).into();
            let me: v8::Local<v8::Value> = cx.wrap(Obj::Slab(o)).into();
            cx.invoke(&callback, me, &[list, me])
        })?;
        ran = true;
    }
    Ok(ran)
}
