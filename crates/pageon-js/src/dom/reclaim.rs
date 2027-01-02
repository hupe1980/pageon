//! Memory given back: what neither a script nor the engine can reach is freed.
//!
//! A node outside every document, and an object only scripts hold (a rectangle, an event, a
//! list), is an entry of a table here and an object for scripts. Whether a script still holds
//! the object only V8 knows, and its weak handles do not work in an isolate that is used under
//! a lock. So, between two tasks and once a page made enough ([`Engine::reclaim`]):
//!
//! 1. What goes together forms a group: a tree with its shadow trees and templates, and the
//!    objects that name its nodes. A group the engine needs is left alone.
//! 2. Each group's objects and listeners are handed to V8 as one list that lives as long as a
//!    script can reach any of the objects.
//! 3. V8 collects its heap.
//! 4. The lists that are left are taken back. The nodes and objects of the others are freed.
//!
//! When this runs depends on the counts of a page only, so a replay does the same.

use std::collections::HashMap;
use std::rc::Rc;

use pageon_dom::{Dom, NodeData, NodeId};

use crate::cv::{Cx, Obj, Value};
use crate::engine::Engine;
use crate::modules::ScriptJob;
use crate::realm::{Coll, Parked, Realm, Shared, Slot, State, Target};

/// So many nodes and objects are made before anything is looked at, and as many must be
/// candidates before V8 collects: most pages never get there.
const ENOUGH: usize = 10_000;

/// When a page is looked at again.
#[derive(Debug, Default)]
pub(crate) struct Tally {
    /// Nodes and objects after the last look.
    seen: usize,
    /// Candidates the scripts held at the last collection.
    held: usize,
    /// How often V8 collected.
    #[cfg(test)]
    times: usize,
}

/// What an object names.
#[derive(Default)]
struct Names {
    nodes: Vec<NodeId>,
    objects: Vec<u32>,
    /// Of other documents.
    away: Vec<(u32, Thing)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Thing {
    Node(NodeId),
    Object(u32),
}

impl Names {
    fn target(&mut self, t: Option<Target>) {
        match t {
            Some(Target::Node(n)) => self.nodes.push(n),
            Some(Target::Object(o)) => self.objects.push(o),
            Some(Target::Window) | None => {}
        }
    }

    fn obj(&mut self, o: Option<Obj>) {
        match o {
            Some(Obj::Node(n)) => self.nodes.push(n),
            Some(Obj::Slab(o)) => self.objects.push(o),
            Some(Obj::Foreign(r, n)) => self.away.push((r, Thing::Node(n))),
            Some(Obj::Away(r, o)) => self.away.push((r, Thing::Object(o))),
            Some(Obj::Window | Obj::Frame(..)) | None => {}
        }
    }
}

/// Whether only scripts hold objects of this kind: the engine keeps no number of them, except
/// where [`pinned`] says so.
pub(crate) fn only_scripts(slot: &Slot) -> bool {
    match slot {
        Slot::Event(e) => !e.dispatching,
        Slot::TextMetrics(_)
        | Slot::Computed(..)
        | Slot::Static(_)
        | Slot::StaticRange(..)
        | Slot::Range(_)
        | Slot::CaretPosition(..)
        | Slot::Rect(_)
        | Slot::RectList(_)
        | Slot::ResizeEntry(_)
        | Slot::ResizeSize(_)
        | Slot::IoEntry(_)
        | Slot::Record(_)
        | Slot::Idle(_)
        | Slot::Attr(..)
        | Slot::Collection(_)
        | Slot::Walker(_)
        | Slot::XPathResult(_)
        | Slot::Exception { .. }
        | Slot::Quota(..) => true,
        _ => false,
    }
}

/// What the object names.
fn names(slot: &Slot, dom: &Dom) -> Names {
    let mut n = Names::default();
    match slot {
        Slot::Event(e) => {
            for t in [e.target, e.current, e.related] {
                n.target(t);
            }
            for &t in &e.path {
                n.target(Some(t));
            }
            n.nodes.extend(e.submitter);
            n.nodes.extend(e.source);
            n.obj(e.view);
            n.obj(e.message.as_ref().and_then(|m| m.2));
            n.objects.extend(e.ports.iter().copied());
            n.objects.extend(e.form_data);
            n.objects.extend(e.drag);
        }
        Slot::TokenList(id, _)
        | Slot::Validity(id)
        | Slot::Internals(id)
        | Slot::States(id)
        | Slot::SheetList(id)
        | Slot::Style(id)
        | Slot::Computed(id, _)
        | Slot::ChildNodes(id)
        | Slot::DataSet(id)
        | Slot::CaretPosition(id, _)
        | Slot::NamedNodeMap(id)
        | Slot::Attr(id, _) => n.nodes.push(*id),
        Slot::Static(ids) => n.nodes.extend(ids.iter().copied()),
        Slot::Collection(c) => n.nodes.extend(match c {
            Coll::Tag(id, _)
            | Coll::TagNs(id, ..)
            | Coll::Class(id, _)
            | Coll::Children(id)
            | Coll::ChildNodes(id)
            | Coll::Options(id)
            | Coll::Selected(id)
            | Coll::FormElements(id)
            | Coll::Radio(id, _)
            | Coll::TableRows(id)
            | Coll::SectionRows(id)
            | Coll::RowCells(id)
            | Coll::TableBodies(id) => Some(*id),
            Coll::Name(_) | Coll::Named(_) | Coll::Doc(_) => None,
        }),
        Slot::Range(r) => {
            if let Some((s, e)) = dom.range(*r) {
                n.nodes.extend([s.node, e.node]);
            }
        }
        Slot::StaticRange(s, e) => n.nodes.extend([s.node, e.node]),
        Slot::Canvas(crate::dom::canvas::Target::Element(id)) => n.nodes.push(*id),
        Slot::Canvas(crate::dom::canvas::Target::Offscreen(id)) => n.objects.push(*id),
        Slot::ResizeEntry(e) => n.nodes.push(e.target()),
        Slot::IoEntry(e) => n.nodes.push(e.target()),
        Slot::Record(r) => {
            n.nodes.extend(r.nodes());
            n.objects.extend(r.lists());
        }
        Slot::Walker(w) => n.nodes.extend(w.nodes()),
        Slot::XPathResult(r) => n.nodes.extend(r.nodes()),
        // Records nobody took yet. What an observer watches does not live for it.
        Slot::Observer(o) => n.objects.extend(o.queue()),
        Slot::Intersection(o) => {
            n.objects.extend(o.queue());
            n.nodes.extend(o.root());
        }
        _ => {}
    }
    n
}

/// What the engine itself needs of a document, whether or not a script holds it.
fn pinned(realm: &Realm, sh: &Shared) -> Names {
    let mut n = Names::default();
    let st = realm.st.borrow();
    let dom = realm.dom.borrow();
    n.nodes.push(dom.root());
    n.nodes.extend(&st.modals);
    n.nodes.extend(&st.inserted_scripts);
    n.nodes
        .extend(st.referred.iter().flat_map(|((a, _), b)| [*a, *b]));
    n.nodes
        .extend(st.dialog_from.iter().flat_map(|(a, b)| [*a, *b]));
    n.nodes.extend(st.images.loading());
    n.nodes.extend(st.autofocus.waiting());
    n.nodes.extend(st.animations.nodes());
    n.nodes.extend(st.custom.busy());
    n.nodes.extend(st.sheets.nodes());
    n.nodes
        .extend(st.blocked.iter().flat_map(|b| [b.node, b.focus]));
    n.nodes.extend(st.capture.nodes());
    n.nodes.extend(st.pressed.as_ref().map(|p| p.node));
    if let Some(d) = &st.drag {
        n.nodes.extend(d.source.into_iter().chain(d.target));
    }
    n.nodes.extend(&st.control_sel);
    n.nodes.extend(&st.left);
    n.nodes.extend(st.declared.iter().map(|d| d.0));
    n.nodes
        .extend(st.last_written.into_iter().flat_map(|(a, b)| [a, b]));
    n.nodes
        .extend(st.current_script.into_iter().chain(st.chooser));
    if let Some((_, by, _)) = &st.planned {
        n.nodes.extend(by.source);
    }
    if let Some((r, _)) = dom.selection()
        && let Some((s, e)) = dom.range(r)
    {
        n.nodes.extend([s.node, e.node]);
    }
    n.obj(st.event);
    n.objects.extend(st.sel_obj.map(|(_, id)| id));
    n.objects.extend(st.window_same.values());
    if let Some((frames, _)) = &st.frame {
        let f = frames.borrow();
        n.nodes.extend(f.entries.iter().filter_map(|e| e.owner));
        n.nodes.extend(f.sources.iter().map(|s| s.1));
    }
    let parked = sh.waiting.values().flatten().filter_map(|p| match p {
        Parked::Script(j) => Some(j),
        Parked::Request(_) => None,
    });
    for j in sh.scripts.iter().chain(&sh.held).chain(parked) {
        if let ScriptJob::Element { realm: r, node } | ScriptJob::Link { realm: r, node } = j
            && *r == realm.id
        {
            n.nodes.push(*node);
        }
    }
    let waiting = sh.in_order.iter().chain(&sh.blank_frames);
    n.nodes
        .extend(waiting.filter(|w| w.0 == realm.id).map(|w| w.1));
    n
}

/// Sets of things that go together.
#[derive(Default)]
struct Sets {
    up: Vec<usize>,
    pinned: Vec<bool>,
}

impl Sets {
    fn new_set(&mut self) -> usize {
        self.up.push(self.up.len());
        self.pinned.push(false);
        self.up.len() - 1
    }

    fn of(&mut self, mut i: usize) -> usize {
        while self.up[i] != i {
            self.up[i] = self.up[self.up[i]];
            i = self.up[i];
        }
        i
    }

    fn join(&mut self, a: usize, b: usize) {
        let (a, b) = (self.of(a), self.of(b));
        if a != b {
            self.up[b] = a;
            self.pinned[a] |= self.pinned[b];
        }
    }

    fn is_pinned(&mut self, a: usize) -> bool {
        let a = self.of(a);
        self.pinned[a]
    }

    fn pin(&mut self, a: usize) {
        let a = self.of(a);
        self.pinned[a] = true;
    }
}

/// The set of each node and object of a document.
struct Places {
    realm: Rc<Realm>,
    /// By the node's index.
    nodes: Vec<Option<(NodeId, usize)>>,
    objects: Vec<usize>,
}

impl Places {
    fn node(&self, id: NodeId) -> Option<usize> {
        let (n, set) = (*self.nodes.get(id.index() as usize)?)?;
        (n == id).then_some(set)
    }

    fn find(&self, t: Thing) -> Option<usize> {
        match t {
            Thing::Node(n) => self.node(n),
            Thing::Object(o) => self.objects.get(o as usize).copied(),
        }
    }
}

/// A group of which no part is needed by the engine.
#[derive(Default)]
struct Group {
    /// Trees by their top, and objects, each with the place of its document.
    trees: Vec<(usize, NodeId)>,
    nodes: Vec<(usize, NodeId)>,
    objects: Vec<(usize, u32)>,
}

impl Group {
    fn len(&self) -> usize {
        self.nodes.len() + self.objects.len()
    }
}

/// Where a handle goes back to.
enum Home {
    Node(u32, NodeId),
    Object(u32, u32),
    Listener(Target, usize),
    Handler((u32, Target, String)),
}

/// The handles of a group: its objects, then what listens on them.
struct Handles {
    homes: Vec<(usize, Home)>,
    objects: usize,
}

fn places(realm: &Rc<Realm>, sets: &mut Sets) -> Places {
    let dom = realm.dom.borrow();
    let mut nodes = vec![None; dom.index_bound()];
    let mut joins = Vec::new();
    for i in 0..dom.index_bound() {
        let Some(top) = dom.node_at(i).filter(|&n| dom.parent(n).is_none()) else {
            continue;
        };
        let set = sets.new_set();
        let mut below = vec![top];
        while let Some(n) = below.pop() {
            nodes[n.index() as usize] = Some((n, set));
            joins.extend(dom.shadow_root(n).map(|s| (set, s)));
            if let Some(NodeData::Element {
                template_contents: Some(t),
                ..
            }) = dom.get(n).map(|x| &x.data)
            {
                joins.push((set, *t));
            }
            below.extend(dom.children(n));
        }
    }
    for (set, other) in joins {
        if let Some((_, b)) = nodes[other.index() as usize] {
            sets.join(set, b);
        }
    }
    let made = realm.st.borrow().slab.len();
    let objects = (0..made).map(|_| sets.new_set()).collect();
    Places {
        realm: realm.clone(),
        nodes,
        objects,
    }
}

/// The groups V8 is to judge.
fn groups(all: &[Places], sets: &mut Sets, sh: &Shared) -> Vec<Group> {
    let by_id: HashMap<u32, usize> = all
        .iter()
        .enumerate()
        .filter_map(|(i, p)| Some((u32::try_from(p.realm.id).ok()?, i)))
        .collect();
    // Calls `f` with the set of each thing named, and an object's place.
    let each = |n: &Names, own: usize, f: &mut dyn FnMut(usize, Option<(usize, u32)>)| {
        let nodes = n.nodes.iter().map(|&n| (own, Thing::Node(n)));
        let objects = n.objects.iter().map(|&o| (own, Thing::Object(o)));
        let away = n
            .away
            .iter()
            .filter_map(|(realm, t)| Some((*by_id.get(realm)?, *t)));
        for (i, t) in nodes.chain(objects).chain(away) {
            if let Some(set) = all[i].find(t) {
                let object = match t {
                    Thing::Object(o) => Some((i, o)),
                    Thing::Node(_) => None,
                };
                f(set, object);
            }
        }
    };
    // What the engine needs, and all that names.
    let mut needed: Vec<(usize, u32)> = Vec::new();
    for (i, p) in all.iter().enumerate() {
        let st = p.realm.st.borrow();
        let of_node: std::collections::HashSet<u32> = st
            .same
            .iter()
            .filter(|((n, _), _)| p.node(*n).is_some())
            .map(|(_, &id)| id)
            .collect();
        for (o, entry) in st.slab.iter().enumerate() {
            let o = u32::try_from(o).unwrap_or(u32::MAX);
            if let Slot::Canvas(crate::dom::canvas::Target::Element(n)) = entry.slot
                && let Some(node) = p.node(n)
            {
                sets.join(node, p.objects[o as usize]);
            } else if !matches!(entry.slot, Slot::Free)
                && !only_scripts(&entry.slot)
                && !of_node.contains(&o)
            {
                needed.push((i, o));
            }
        }
        // `el.style` and its like end with the element, not before.
        for (&(n, _), &id) in &st.same {
            if let (Some(node), Some(&set)) = (p.node(n), p.objects.get(id as usize)) {
                sets.join(node, set);
            }
        }
        drop(st);
        let n = pinned(&p.realm, sh);
        each(&n, i, &mut |set, _| sets.pin(set));
        needed.extend(n.objects.iter().map(|&o| (i, o)));
    }
    let mut met = std::collections::HashSet::new();
    while let Some((i, o)) = needed.pop() {
        if !met.insert((i, o)) {
            continue;
        }
        let p = &all[i];
        if let Some(&set) = p.objects.get(o as usize) {
            sets.pin(set);
            let n = names(
                &p.realm.st.borrow().slab[o as usize].slot,
                &p.realm.dom.borrow(),
            );
            each(&n, i, &mut |set, object| {
                sets.pin(set);
                needed.extend(object);
            });
        }
    }
    // A script that holds one of these reaches what it names.
    for (i, p) in all.iter().enumerate() {
        let st = p.realm.st.borrow();
        let dom = p.realm.dom.borrow();
        for (entry, &set) in st.slab.iter().zip(&p.objects) {
            each(&names(&entry.slot, &dom), i, &mut |other, _| {
                if !sets.is_pinned(other) && !sets.is_pinned(set) {
                    sets.join(set, other);
                }
            });
        }
    }
    let mut at: HashMap<usize, usize> = HashMap::new();
    let mut out: Vec<Group> = Vec::new();
    let mut group = |set: usize, sets: &mut Sets, f: &mut dyn FnMut(&mut Group)| {
        let set = sets.of(set);
        if !sets.pinned[set] {
            let i = *at.entry(set).or_insert_with(|| {
                out.push(Group::default());
                out.len() - 1
            });
            f(&mut out[i]);
        }
    };
    for (i, p) in all.iter().enumerate() {
        let dom = p.realm.dom.borrow();
        for &(n, set) in p.nodes.iter().flatten() {
            group(set, sets, &mut |g| {
                g.nodes.push((i, n));
                if dom.parent(n).is_none() {
                    g.trees.push((i, n));
                }
            });
        }
        let st = p.realm.st.borrow();
        for (o, (entry, &set)) in st.slab.iter().zip(&p.objects).enumerate() {
            if !matches!(entry.slot, Slot::Free) {
                let o = u32::try_from(o).unwrap_or(u32::MAX);
                group(set, sets, &mut |g| g.objects.push((i, o)));
            }
        }
    }
    out
}

impl Engine {
    /// Frees what the page dropped, when it made enough since the last time. Between tasks.
    pub(crate) fn reclaim(&mut self) {
        let all: Vec<Rc<Realm>> = self
            .realms
            .iter()
            .map(|(_, r)| r.clone())
            .filter(|r| !r.st.borrow().closed)
            .collect();
        let made = |all: &[Rc<Realm>]| -> usize {
            let of = |r: &Rc<Realm>| {
                let st = r.st.borrow();
                r.dom.borrow().len() + st.slab.len() - st.free.len()
            };
            all.iter().map(of).sum()
        };
        let now = made(&all);
        let tally = &mut self.tally;
        tally.seen = tally.seen.min(now);
        // A parser holds nodes outside the tree.
        let parsing = |r: &Rc<Realm>| {
            let st = r.st.borrow();
            st.ready_state == "loading" || st.writes.open()
        };
        // Looking costs what is there, so it takes half as many new ones as were there.
        if now - tally.seen < ENOUGH.max(tally.seen / 2) || all.iter().any(parsing) {
            return;
        }
        tally.seen = now;
        let mut sets = Sets::default();
        let all: Vec<Places> = all.iter().map(|r| places(r, &mut sets)).collect();
        let groups = groups(&all, &mut sets, &self.shared.borrow());
        let size: usize = groups.iter().map(Group::len).sum();
        if size < tally.held * 2 || size < tally.held + ENOUGH {
            return;
        }
        #[cfg(test)]
        {
            tally.times += 1;
        }
        let kept = self.judge(&groups, &all);
        let (mut held, mut freed) = (0, vec![false; all.len()]);
        for (g, kept) in groups.iter().zip(kept) {
            if kept {
                held += g.len();
                continue;
            }
            for &(i, n) in &g.nodes {
                all[i]
                    .realm
                    .st
                    .borrow_mut()
                    .listeners
                    .remove(&Target::Node(n));
                freed[i] = true;
            }
            for &(i, n) in &g.trees {
                // One in a tree that went before is gone already.
                let _ = all[i].realm.dom.borrow_mut().remove(n);
            }
            for &(i, o) in &g.objects {
                let mut st = all[i].realm.st.borrow_mut();
                if let Slot::Range(r) = st.slab[o as usize].slot {
                    all[i].realm.dom.borrow_mut().drop_range(r);
                }
                st.slab[o as usize].slot = Slot::Free;
                st.free.push(o);
                freed[i] = true;
            }
        }
        for (p, _) in all.iter().zip(freed).filter(|(_, f)| *f) {
            let mut dom = p.realm.dom.borrow_mut();
            dom.forget_gone();
            forget_gone(&mut p.realm.st.borrow_mut(), &dom);
        }
        let live: Vec<Rc<Realm>> = all.into_iter().map(|p| p.realm).collect();
        self.tally.seen = made(&live);
        self.tally.held = held;
    }

    /// Hands the groups to V8, lets it collect, and takes back what scripts can reach: whether
    /// they can, for each group.
    fn judge(&mut self, groups: &[Group], all: &[Places]) -> Vec<bool> {
        let Some(first) = self.realms.iter().position(|(_, r)| !r.st.borrow().closed) else {
            return vec![true; groups.len()];
        };
        let mut handles = Vec::with_capacity(groups.len());
        let given = self.in_realm(first, |cx| {
            let handlers = handlers(all);
            let none: Value = {
                let none: v8::Local<'_, v8::Value> = v8::undefined(cx.scope).into();
                v8::Global::new(cx.scope, none)
            };
            let (mut flat, mut sizes) = (Vec::new(), Vec::new());
            for g in groups {
                let before = flat.len();
                let h = let_go(cx, g, all, &handlers, &none, &mut flat);
                for n in [flat.len() - before, h.objects] {
                    let n = u32::try_from(n).unwrap_or(u32::MAX);
                    sizes.push(v8::Integer::new_from_unsigned(cx.scope, n).into());
                }
                handles.push(h);
            }
            let list = v8::Array::new_with_elements(cx.scope, &flat).into();
            let sizes = v8::Array::new_with_elements(cx.scope, &sizes).into();
            match crate::dom::bodies::helper(cx, "lend", &[list, sizes]) {
                Ok(v) => Some(v8::Global::new(cx.scope, v)),
                Err(_) => {
                    // V8 is stopping this script: nothing was given away.
                    let mut at = flat.into_iter();
                    for h in &handles {
                        take_back(cx, h, all, &mut at);
                    }
                    None
                }
            }
        });
        let Some(lent) = given else {
            return vec![true; groups.len()];
        };
        {
            let mut isolate = self.isolate.lock();
            isolate.clear_kept_objects();
            // Not one collection under pressure: it would end a marking that has begun, which
            // takes what died since for alive.
            isolate.low_memory_notification();
        }
        self.in_realm(first, |cx| {
            let v = v8::Local::new(cx.scope, &lent);
            let left = crate::dom::bodies::helper(cx, "left", &[v]).ok();
            let left = left.and_then(|v| v8::Local::<v8::Array>::try_from(v).ok());
            let mut kept = Vec::with_capacity(handles.len());
            for (i, h) in handles.iter().enumerate() {
                let i = u32::try_from(i).unwrap_or(u32::MAX);
                let list = left.and_then(|l| l.get_index(cx.scope, i));
                let list = list.and_then(|l| v8::Local::<v8::Array>::try_from(l).ok());
                if let Some(list) = list {
                    let values: Vec<_> = (0..list.length())
                        .filter_map(|n| list.get_index(cx.scope, n))
                        .collect();
                    take_back(cx, h, all, &mut values.into_iter());
                }
                kept.push(list.is_some());
            }
            kept
        })
    }

    /// Runs `f` in the main world of a document, and nothing after it.
    fn in_realm<T>(&mut self, realm: usize, f: impl FnOnce(&mut Cx<'_, '_, '_>) -> T) -> T {
        let (context, realm) = &self.realms[realm];
        let mut isolate = self.isolate.lock();
        let hs = std::pin::pin!(v8::HandleScope::new(&mut *isolate));
        let hs = &mut hs.init();
        let context = v8::Local::new(hs, context);
        let scope = &mut v8::ContextScope::new(hs, context);
        f(&mut Cx {
            scope,
            realm: realm.clone(),
            world: 0,
        })
    }
}

type Handlers = HashMap<(usize, NodeId), Vec<(u32, Target, String)>>;

/// The event handlers (`el.onclick`) by node.
fn handlers(all: &[Places]) -> Handlers {
    let mut out = Handlers::new();
    for (i, p) in all.iter().enumerate() {
        for key in p.realm.st.borrow().handlers.keys() {
            if let Target::Node(n) = key.1 {
                out.entry((i, n)).or_default().push(key.clone());
            }
        }
    }
    out.values_mut()
        .for_each(|k| k.sort_by(|a, b| (a.0, &a.2).cmp(&(b.0, &b.2))));
    out
}

/// Takes the handles of a group out of the tables and adds their values to `flat`.
fn let_go<'s>(
    cx: &mut Cx<'_, 's, '_>,
    g: &Group,
    all: &[Places],
    handlers: &Handlers,
    none: &Value,
    flat: &mut Vec<v8::Local<'s, v8::Value>>,
) -> Handles {
    let mut homes = Vec::new();
    for &(i, n) in &g.nodes {
        let realm = &all[i].realm;
        let worlds = u32::try_from(realm.worlds.borrow().len()).unwrap_or(1);
        let mut st = realm.st.borrow_mut();
        for w in 0..worlds.max(1) {
            if let Some(o) = st.wrappers.remove(&(w, n)) {
                homes.push((i, Home::Node(w, n)));
                flat.push(v8::Local::new(cx.scope, &o).into());
            }
        }
    }
    for &(i, o) in &g.objects {
        let mut st = all[i].realm.st.borrow_mut();
        for (w, object) in st.slab[o as usize].wrappers.drain(..) {
            homes.push((i, Home::Object(w, o)));
            flat.push(v8::Local::new(cx.scope, &object).into());
        }
    }
    let objects = homes.len();
    for &(i, n) in &g.nodes {
        let mut st = all[i].realm.st.borrow_mut();
        let t = Target::Node(n);
        for (at, l) in st.listeners.get_mut(&t).into_iter().flatten().enumerate() {
            homes.push((i, Home::Listener(t, at)));
            let cb = std::mem::replace(&mut l.cb, none.clone());
            flat.push(v8::Local::new(cx.scope, &cb));
        }
        for key in handlers.get(&(i, n)).into_iter().flatten() {
            if let Some(cb) = st.handlers.get_mut(key).and_then(|h| h.callback.take()) {
                homes.push((i, Home::Handler(key.clone())));
                flat.push(v8::Local::new(cx.scope, &cb));
            }
        }
    }
    Handles { homes, objects }
}

/// Puts the handles of a group back where they were.
fn take_back<'s>(
    cx: &mut Cx<'_, 's, '_>,
    h: &Handles,
    all: &[Places],
    values: &mut impl Iterator<Item = v8::Local<'s, v8::Value>>,
) {
    for ((i, home), v) in h.homes.iter().zip(values) {
        let mut st = all[*i].realm.st.borrow_mut();
        let object = v8::Local::<v8::Object>::try_from(v).map(|o| v8::Global::new(cx.scope, o));
        match (home, object) {
            (Home::Node(w, n), Ok(o)) => {
                st.wrappers.insert((*w, *n), o);
            }
            (Home::Object(w, id), Ok(o)) => st.slab[*id as usize].wrappers.push((*w, o)),
            (Home::Listener(t, at), _) => {
                if let Some(l) = st.listeners.get_mut(t).and_then(|l| l.get_mut(*at)) {
                    l.cb = v8::Global::new(cx.scope, v);
                }
            }
            (Home::Handler(key), _) => {
                if let Some(h) = st.handlers.get_mut(key) {
                    h.callback = Some(v8::Global::new(cx.scope, v));
                }
            }
            _ => {}
        }
    }
}

/// What the document noted about nodes that are gone.
fn forget_gone(st: &mut State, dom: &Dom) {
    let here = |n: &NodeId| dom.get(*n).is_some();
    st.same.retain(|(n, _), _| here(n));
    st.handlers
        .retain(|(_, t, _), _| !matches!(t, Target::Node(n) if !here(n)));
    st.media.retain(|n, _| here(n));
    st.output_defaults.retain(|n, _| here(n));
    st.dialog_return.retain(|n, _| here(n));
    st.files.retain(|n, _| here(n));
    st.slots.retain(|n, _| here(n));
    st.by_parser.retain(here);
    st.started_scripts.retain(here);
    st.force_async.retain(here);
    st.collections.clear();
    st.scroll.elements.retain(|n, _| here(n));
    st.images.retain(here);
    st.canvases.retain(here);
    st.custom.retain(here);
    let slab = &st.slab;
    st.iterators
        .retain(|&i| matches!(slab[i as usize].slot, Slot::Walker(_)));
    for e in &mut st.slab {
        match &mut e.slot {
            Slot::Observer(o) => o.retain(here),
            Slot::Intersection(o) => o.retain(here),
            Slot::Resize(o) => o.retain(here),
            _ => {}
        }
    }
    st.observed = None;
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use crate::engine::{Engine, Limits, RealmConfig};

    fn page() -> (Engine, usize) {
        let mut e = Engine::new(0, 1, Limits::default());
        let dom = pageon_dom::parse_document("<!doctype html>", Default::default());
        let url = url::Url::parse("https://a.test/").unwrap_or_else(|e| panic!("{e}"));
        let realm = e.add_realm(
            Rc::new(RefCell::new(dom)),
            RealmConfig {
                url: url.as_str().into(),
                origin: url.origin().ascii_serialization(),
                navigator: pageon_env::Profile::agent().navigator(),
                viewport: pageon_layout::Viewport::default(),
                stylesheets: Vec::new(),
                client: pageon_net::Client::top(&url),
                net: Rc::default(),
                accept_dialogs: false,
                crypto_key: [7; 32],
            },
        );
        e.set_ready_state(realm, "complete");
        (e, realm)
    }

    fn run(e: &mut Engine, realm: usize, src: &str) -> serde_json::Value {
        let h = e
            .evaluate(realm, src)
            .unwrap_or_else(|t| panic!("{}: {src}", t.text));
        let v = e.describe(realm, h, true).unwrap_or_default();
        e.release(h);
        v["value"].clone()
    }

    fn settle(e: &mut Engine) {
        e.settle(1.0, &pageon_env::Replay::new(pageon_env::Log::default()));
    }

    #[test]
    fn places_of_events_are_used_again() {
        let (mut e, realm) = page();
        run(
            &mut e,
            realm,
            "var told = 0;
             var registry = new FinalizationRegistry(() => told++);
             globalThis.FinalizationRegistry = null; Reflect.apply = null;
             var kept = [], seen = [], t = new EventTarget();
             t.addEventListener('x', (e) => { seen = [e, e.detail]; });
             var make = (n) => { for (let i = 0; i < n; i++) {
               const e = new CustomEvent('x', { detail: [i, 'y'.repeat(100)] });
               t.dispatchEvent(e);
               registry.register(e, i);
               if (i === 5) { e.mark = kept.length; kept.push(e); }
             } }; 0",
        );
        for _ in 0..60 {
            run(&mut e, realm, "make(1000); 0");
            settle(&mut e);
        }
        // Of 60,000 events those since the last collection have a place.
        let places = e.realms[realm].1.st.borrow().slab.len();
        assert!(places < 40_000, "{places}");
        // The ones the page kept are what they were, also dispatched again.
        let same = run(
            &mut e,
            realm,
            "String(kept.length === 60 && kept.every((k, i) => {
               t.dispatchEvent(k);
               return k.mark === i && k.detail[0] === 5 && seen[0] === k && seen[1] === k.detail;
             }))",
        );
        assert_eq!(same, "true");
        // When memory is collected is nothing a page may see: a replay would differ.
        assert_eq!(run(&mut e, realm, "told"), 0);
    }

    /// Nodes and objects with a place.
    fn places(e: &Engine, realm: usize) -> (usize, usize) {
        let r = &e.realms[realm].1;
        let st = r.st.borrow();
        (r.dom.borrow().len(), st.slab.len() - st.free.len())
    }

    #[test]
    fn what_a_page_drops_is_freed() {
        let (mut e, realm) = page();
        run(
            &mut e,
            realm,
            "var make = () => { const all = []; for (let i = 0; i < 1000; i++) {
               const d = document.createElement('div');
               d.innerHTML = '<b class=x>' + i + '</b><template><i>t</i></template>';
               d.attachShadow({ mode: 'open' }).innerHTML = '<u>s</u>';
               d.data = [d, i]; d.onclick = () => d; d.addEventListener('x', () => d.data);
               d.style.color = 'red'; d.getBoundingClientRect(); getComputedStyle(d);
               d.childNodes.length; document.createRange().selectNode(d.firstChild);
               all.push(d); }
             document.body.replaceChildren(...all); }; 0",
        );
        for _ in 0..30 {
            run(&mut e, realm, "make(); 0");
            settle(&mut e);
        }
        // 9 nodes and some objects for each of 1,000 elements, 30 times.
        let (nodes, objects) = places(&e, realm);
        assert!(nodes < 40_000 && objects < 40_000, "{nodes} {objects}");
    }

    #[test]
    fn what_a_script_reaches_stays_as_it_was() {
        let (mut e, realm) = page();
        run(
            &mut e,
            realm,
            "var said = [], weak = new WeakMap(), noise = (n) => {
               for (let i = 0; i < n; i++) document.createElement('p').append('x'); };
             document.body.innerHTML = '<div id=a><p class=c>one<b>two</b></p></div>';
             (() => {
               const a = document.getElementById('a'), b = a.querySelector('b');
               a.mark = 'kept'; a.addEventListener('x', () => said.push('heard'));
               a.onfoo = 1; a.onclick = () => said.push('clicked');
               weak.set(a, 'in the map'); b.dataset.x = '1';
               globalThis.leaf = b.firstChild;             // one text of the tree
               globalThis.list = a.querySelectorAll('p');  // no node of it
               globalThis.data = b.dataset;
               globalThis.template = document.createElement('template');
               template.innerHTML = '<i>in it</i>'; template.content.firstChild.mark = 7;
               const host = document.createElement('div');
               host.attachShadow({ mode: 'open' }).innerHTML = '<u>in the shadow</u>';
               globalThis.deep = host.shadowRoot.firstChild; host.mark = 8;
               globalThis.record = new Promise((r) => new MutationObserver(r).observe(document.body, { childList: true }));
               a.remove();
               globalThis.range = document.createRange(); range.selectNodeContents(b);
             })(); 0",
        );
        for _ in 0..4 {
            run(&mut e, realm, "noise(12000); 0");
            settle(&mut e);
        }
        let (nodes, _) = places(&e, realm);
        assert!(nodes < 40_000, "{nodes}");
        let same = run(
            &mut e,
            realm,
            "(() => {
               const a = leaf.parentNode.parentNode.parentNode;
               a.dispatchEvent(new Event('x')); a.click();
               return [a.id, a.mark, weak.get(a), list.length, list[0] === a.firstChild, data === leaf.parentNode.dataset,
                 data.x, range.startContainer === leaf.parentNode, `${range}`, template.content.firstChild.mark,
                 deep.getRootNode().host.mark, said.join()].join('|');
             })()",
        );
        assert_eq!(
            same,
            "a|kept|in the map|1|true|true|1|true|two|7|8|heard,clicked"
        );
    }

    #[test]
    fn what_the_engine_still_needs_stays() {
        let (mut e, realm) = page();
        run(
            &mut e,
            realm,
            "var said = []; for (let i = 0; i < 12000; i++) document.createElement('p');
             (() => { const i = new Image(); i.onload = () => said.push('loaded'); i.src = 'x.png';
               const b = document.createElement('b'); b.addEventListener('late', () => said.push('late'));
               setTimeout(() => b.dispatchEvent(new Event('late')), 50); })(); 0",
        );
        settle(&mut e);
        assert!(places(&e, realm).0 < 1_000);
        e.settle(100.0, &pageon_env::Replay::new(pageon_env::Log::default()));
        assert_eq!(run(&mut e, realm, "said.sort().join()"), "late,loaded");
    }

    #[test]
    fn collections_are_few() {
        let (mut e, realm) = page();
        run(
            &mut e,
            realm,
            "var held = [], make = (n, to) => { for (let i = 0; i < n; i++) {
               const d = document.createElement('p'); if (to) to.push(d); } }; make(30000, held); 0",
        );
        // 200,000 more that the page keeps: one collection each time they doubled.
        for _ in 0..40 {
            run(&mut e, realm, "make(5000, held); 0");
            settle(&mut e);
        }
        assert!((1..=4).contains(&e.tally.times), "{}", e.tally.times);
        assert!(places(&e, realm).0 > 230_000);
        // As many again that it drops: none before they are as many as those it keeps.
        for _ in 0..40 {
            run(&mut e, realm, "make(5000); 0");
            settle(&mut e);
        }
        assert!(e.tally.times <= 5, "{}", e.tally.times);
        // Tasks that make nothing collect nothing.
        let times = e.tally.times;
        for _ in 0..40 {
            settle(&mut e);
        }
        assert_eq!(e.tally.times, times);
    }
}
