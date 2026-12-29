//! Custom elements (HTML Standard): the registry, the HTML element constructor, upgrades,
//! and the lifecycle callbacks.
//!
//! Reactions run before the DOM call that caused them returns ("CEReactions"): every binding
//! call ends with [`crate::dom::observers::settle`], which turns the changes the call logged
//! into reactions ([`changed`]) and runs them ([`react`]). Each element has its own queue, and
//! a call runs the queues of the elements it touched, in the order it touched them: a callback
//! that touches an element whose queue waits runs what waits there first.

use std::collections::{HashMap, VecDeque};

use pageon_dom::{Mutation, NodeData, NodeId};

use crate::cv::{Cx, Error, Obj, R, Value};
use crate::generated::{ElementDefinitionOptions, Iface};

/// One `customElements.define`.
#[derive(Debug, Clone)]
pub struct Definition {
    name: String,
    /// It came with an element of another document: its name means nothing here.
    away: bool,
    /// The built-in element it customizes (`{extends: 'a'}`).
    extends: Option<String>,
    ctor: Value,
    proto: Value,
    observed: Vec<String>,
    connected: Option<Value>,
    disconnected: Option<Value>,
    adopted: Option<Value>,
    attribute_changed: Option<Value>,
    /// `static formAssociated = true`.
    form_associated: bool,
    /// `static disabledFeatures` holds `"internals"`.
    disable_internals: bool,
    form_associated_cb: Option<Value>,
    form_reset_cb: Option<Value>,
    form_disabled_cb: Option<Value>,
    /// The elements being upgraded with it, innermost last; `None`: its `super()` ran.
    construction: Vec<Option<NodeId>>,
}

/// What an element is to the registry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// Upgraded (or constructed): definition index, and whether it was last seen connected.
    Custom(usize, bool),
    /// Its constructor threw.
    Failed,
}

/// Moves what the registry of `old` knows of the first nodes of `pairs` to this document's, for
/// the second ones, and queues their `adoptedCallback`. An element keeps its definition, which
/// has no name here.
pub(crate) fn adopted(
    cx: &mut Cx<'_, '_, '_>,
    old: &crate::realm::Realm,
    pairs: &[(NodeId, NodeId)],
) {
    let mut told = Vec::new();
    {
        let mut from = old.st.borrow_mut();
        let from = &mut from.custom;
        if !from.active() {
            return;
        }
        let mut st = cx.st();
        let to = &mut st.custom;
        for &(a, b) in pairs {
            from.faces.remove(&a);
            let queue = from.queues.remove(&a);
            match from.state.remove(&a) {
                Some(State::Custom(d, was)) => {
                    let ctor = &from.defs[d].ctor;
                    let known = to.defs.iter().position(|d| d.ctor == *ctor);
                    let def = known.unwrap_or_else(|| {
                        to.defs.push(Definition {
                            away: true,
                            construction: Vec::new(),
                            ..from.defs[d].clone()
                        });
                        to.defs.len() - 1
                    });
                    to.state.insert(b, State::Custom(def, was));
                    if to.defs[def].form_associated {
                        to.faces.insert(b, (None, false));
                    }
                    // What waits for the element; an upgrade is over.
                    let calls = queue.unwrap_or_default().into_iter();
                    let calls = calls.filter(|r| matches!(r, Reaction::Call(_)));
                    to.queues.entry(b).or_default().extend(calls);
                    told.push(b);
                }
                Some(State::Failed) => {
                    to.state.insert(b, State::Failed);
                }
                None => {}
            }
        }
    }
    crate::dom::observers::update_observing(cx);
    for b in told {
        enqueue(cx, b, Reaction::Call(Callback::Adopted(old.id)));
    }
}

/// The realm's registry.
#[derive(Debug, Default)]
pub struct Registry {
    defs: Vec<Definition>,
    when_defined: HashMap<String, Vec<v8::Global<v8::PromiseResolver>>>,
    state: HashMap<NodeId, State>,
    /// Each element's reactions that wait.
    queues: HashMap<NodeId, VecDeque<Reaction>>,
    /// The elements the running call queued reactions for, in order.
    touched: Vec<NodeId>,
    /// Form-associated elements: the form owner and disabled state last told to them.
    faces: HashMap<NodeId, (Option<NodeId>, bool)>,
}

impl Registry {
    /// Elements whose reactions are still to run.
    pub(crate) fn busy(&self) -> impl Iterator<Item = NodeId> + '_ {
        let made = self.defs.iter().flat_map(|d| &d.construction).flatten();
        self.queues.keys().chain(&self.touched).chain(made).copied()
    }

    /// Forgets the others.
    pub(crate) fn retain(&mut self, here: impl Fn(&NodeId) -> bool) {
        self.state.retain(|n, _| here(n));
        self.faces.retain(|n, _| here(n));
    }
}

impl Registry {
    /// Whether any element is defined (then mutations are logged and reactions run).
    pub fn active(&self) -> bool {
        !self.defs.is_empty()
    }

    /// Elements whose definition ran (`:defined`), sorted.
    pub fn defined(&self) -> Vec<NodeId> {
        let mut all: Vec<NodeId> = self
            .state
            .iter()
            .filter(|(_, s)| matches!(s, State::Custom(..)))
            .map(|(&id, _)| id)
            .collect();
        all.sort_unstable();
        all
    }

    fn by_name(&self, name: &str) -> Option<usize> {
        self.defs.iter().position(|d| !d.away && d.name == name)
    }
}

/// A reaction to run.
#[derive(Debug)]
enum Reaction {
    /// The constructor, with this definition.
    Upgrade(usize),
    /// A lifecycle callback.
    Call(Callback),
}

/// Queues a reaction of `el`, for the end of the running call.
fn enqueue(cx: &Cx<'_, '_, '_>, el: NodeId, r: Reaction) {
    let mut st = cx.st();
    st.custom.queues.entry(el).or_default().push_back(r);
    st.custom.touched.push(el);
}

fn def_for(cx: &Cx<'_, '_, '_>, el: NodeId) -> Option<usize> {
    let dom = cx.dom();
    let n = dom.get(el)?;
    if n.namespace() != Some(pageon_dom::Namespace::Html) {
        return None;
    }
    let local = n.local_name()?;
    let st = cx.st();
    // `<a is="x-link">`; the engine keeps an element's is-value in this attribute.
    match n.attr("is") {
        Some(is) if !pageon_dom::is_custom_name(local) => {
            let d = st.custom.by_name(is)?;
            (st.custom.defs[d].extends.as_deref() == Some(local)).then_some(d)
        }
        _ => {
            let d = st.custom.by_name(local)?;
            st.custom.defs[d].extends.is_none().then_some(d)
        }
    }
}

/// Elements in `root`'s shadow-including subtree, in tree order: a host's shadow tree comes
/// before its children.
fn shadow_including(cx: &Cx<'_, '_, '_>, root: NodeId) -> Vec<NodeId> {
    let dom = cx.dom();
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        if matches!(dom.get(n).map(|x| &x.data), Some(NodeData::Element { .. })) {
            out.push(n);
        }
        let first = stack.len();
        stack.extend(dom.children(n));
        stack[first..].reverse();
        stack.extend(dom.shadow_root(n));
    }
    out
}

/// The HTML element constructor (`super()` in a custom element class, `new X()`) of the
/// interface `of`.
pub fn construct(cx: &mut Cx<'_, '_, '_>, new_target: Value, of: Iface) -> R<Obj> {
    let target = cx.local(&new_target);
    let def = {
        let st = cx.st();
        st.custom.defs.iter().position(|d| {
            let c = v8::Local::new(cx.scope, &d.ctor);
            c.strict_equals(target)
        })
    };
    let Some(i) = def else {
        return Err(Error::Type("Illegal constructor".into()));
    };
    // The class has to extend the interface of the element it is for.
    let extends = cx.st().custom.defs[i].extends.clone();
    if crate::dom::node::html_iface(extends.as_deref().unwrap_or("x-x")) != of {
        return Err(Error::Type("Illegal constructor".into()));
    }
    // An upgrade: the element being upgraded (its wrapper already has the prototype), once.
    let upgrading = cx.st().custom.defs[i]
        .construction
        .last_mut()
        .map(Option::take);
    match upgrading {
        Some(Some(el)) => return Ok(Obj::Node(el)),
        Some(None) => {
            return Err(Error::Type(
                "Failed to construct 'HTMLElement': This instance is already constructed".into(),
            ));
        }
        None => {}
    }
    let name = cx.st().custom.defs[i].name.clone();
    let local = extends.as_deref().unwrap_or(&name);
    let el = super::create_element(&mut cx.dom_mut(), html5ever::ns!(html), local);
    if extends.is_some() {
        let _ = cx.dom_mut().set_attr(el, "is", &name);
    }
    set_prototype(cx, el, i);
    cx.st().custom.state.insert(el, State::Custom(i, false));
    mark_form_associated(cx, el, i);
    Ok(Obj::Node(el))
}

fn set_prototype(cx: &mut Cx<'_, '_, '_>, el: NodeId, def: usize) {
    let proto = cx.st().custom.defs[def].proto.clone();
    let w = cx.wrap(Obj::Node(el));
    let p = cx.local(&proto);
    let _ = w.set_prototype(cx.scope, p);
}

/// Upgrades `el` with definition `def`: the constructor runs on the existing element; its
/// attributes and its place in the document are reactions of their own, after it.
fn upgrade(cx: &mut Cx<'_, '_, '_>, el: NodeId, def: usize) -> R<()> {
    if cx.st().custom.state.contains_key(&el) {
        return Ok(());
    }
    // Failed until the constructor returns: what it does to the element upgrades nothing.
    cx.st().custom.state.insert(el, State::Failed);
    let observed: Vec<(String, String)> = {
        let dom = cx.dom();
        let st = cx.st();
        let names = &st.custom.defs[def].observed;
        dom.get(el)
            .map(|n| {
                n.attrs()
                    .iter()
                    .filter(|a| names.iter().any(|o| o == a.local_name()))
                    .map(|a| (a.local_name().to_string(), a.value.to_string()))
                    .collect()
            })
            .unwrap_or_default()
    };
    for (name, v) in observed {
        let c = Callback::Attribute(name, None, Some(v));
        enqueue(cx, el, Reaction::Call(c));
    }
    let connected = cx.dom().is_connected(el);
    if connected {
        enqueue(cx, el, Reaction::Call(Callback::Connected));
    }
    set_prototype(cx, el, def);
    mark_form_associated(cx, el, def);
    let ctor = cx.st().custom.defs[def].ctor.clone();
    cx.st().custom.defs[def].construction.push(Some(el));
    // What waits for the element waits for its constructor, whose own calls run reactions.
    let held = cx.st().custom.queues.remove(&el);
    let made = new_instance(cx, &ctor);
    cx.st().custom.defs[def].construction.pop();
    let made = match made? {
        Some(made) if made == Obj::Node(el) => true,
        Some(_) => {
            report(
                cx,
                Error::Type(
                    "The custom element constructor did not produce the element being upgraded."
                        .into(),
                ),
            )?;
            false
        }
        None => false,
    };
    if !made {
        cx.st().custom.queues.remove(&el);
        return Ok(());
    }
    let state = State::Custom(def, cx.dom().is_connected(el));
    cx.st().custom.state.insert(el, state);
    if let Some(mut held) = held {
        let mut st = cx.st();
        let queue = st.custom.queues.entry(el).or_default();
        held.append(queue);
        *queue = held;
    }
    face_check(cx, el);
    Ok(())
}

/// `new ctor()`: the object it made (an exception is reported: `None`).
fn new_instance(cx: &mut Cx<'_, '_, '_>, ctor: &Value) -> R<Option<Obj>> {
    let f = cx.local(ctor);
    let made = {
        let scope = &mut *cx.scope;
        v8::tc_scope!(let tc, scope);
        let r = v8::Local::<v8::Function>::try_from(f)
            .ok()
            .and_then(|f| f.new_instance(tc, &[]));
        if tc.has_terminated() || tc.is_execution_terminating() {
            return Err(Error::Terminated);
        }
        match tc.exception() {
            Some(ex) => {
                let msg = tc.message();
                Err(crate::engine::page_error(tc, ex, msg))
            }
            None => Ok(r.map(|o| v8::Global::new(tc, o))),
        }
    };
    match made {
        Ok(o) => Ok(o.map(|o| {
            let o = v8::Local::new(cx.scope, &o);
            crate::cv::unwrap_any(cx, o.into()).map_or(Obj::Window, |(o, _)| o)
        })),
        Err(e) => {
            cx.realm.shared.borrow_mut().push_error(e);
            crate::dom::deliver_page_errors(cx)?;
            Ok(None)
        }
    }
}

/// Reports an exception no script can catch.
fn report(cx: &mut Cx<'_, '_, '_>, e: Error) -> R<()> {
    let Some(e) = crate::cv::error_value(cx, e) else {
        return Err(Error::Terminated);
    };
    let e = crate::engine::page_error(cx.scope, e, None);
    cx.realm.shared.borrow_mut().push_error(e);
    crate::dom::deliver_page_errors(cx).map(|_| ())
}

/// Marks an element of a form-associated definition (its form owner is tracked from now on).
fn mark_form_associated(cx: &mut Cx<'_, '_, '_>, el: NodeId, def: usize) {
    if cx.st().custom.defs[def].form_associated {
        cx.dom_mut().internals_mut(el).form_associated = true;
        cx.st().custom.faces.entry(el).or_insert((None, false));
    }
}

/// Queues what a form-associated element hears of a changed form owner or disabled state
/// (`formAssociatedCallback`, `formDisabledCallback`).
fn face_check(cx: &Cx<'_, '_, '_>, el: NodeId) {
    let (owner, disabled) = {
        let st = cx.st();
        match (st.custom.faces.get(&el), st.custom.state.get(&el)) {
            (Some(&f), Some(State::Custom(..))) => f,
            _ => return,
        }
    };
    let (now_owner, now_disabled) = {
        let dom = cx.dom();
        if dom.get(el).is_none() {
            drop(dom);
            cx.st().custom.faces.remove(&el);
            return;
        }
        (
            pageon_dom::forms::owner(&dom, el),
            pageon_dom::forms::disabled(&dom, el),
        )
    };
    if (now_owner, now_disabled) == (owner, disabled) {
        return;
    }
    cx.st().custom.faces.insert(el, (now_owner, now_disabled));
    cx.dom_mut().internals_mut(el).disabled = now_disabled;
    if now_owner != owner {
        let c = Callback::FormAssociated(now_owner);
        enqueue(cx, el, Reaction::Call(c));
    }
    if now_disabled != disabled {
        let c = Callback::FormDisabled(now_disabled);
        enqueue(cx, el, Reaction::Call(c));
    }
}

/// [`face_check`] of every form-associated element, in tree order.
fn face_checks(cx: &Cx<'_, '_, '_>) {
    let mut all: Vec<NodeId> = cx.st().custom.faces.keys().copied().collect();
    {
        let dom = cx.dom();
        // By id first: elements of different trees have no order of their own.
        all.sort();
        all.sort_by(|&a, &b| dom.tree_order(a, b).unwrap_or(a.cmp(&b)));
    }
    for el in all {
        face_check(cx, el);
    }
}

/// `formResetCallback` of a form-associated element.
pub(crate) fn form_reset(cx: &mut Cx<'_, '_, '_>, el: NodeId) -> R<()> {
    let state = cx.st().custom.state.get(&el).copied();
    if let Some(State::Custom(def, _)) = state {
        call(cx, el, def, Callback::FormReset)?;
    }
    Ok(())
}

/// What `attachInternals()` needs to know: whether `el` is a custom element (being constructed
/// or constructed), and whether its definition disables internals.
pub(crate) fn internals_allowed(cx: &Cx<'_, '_, '_>, el: NodeId) -> Option<bool> {
    let (state, constructing) = {
        let st = cx.st();
        (
            st.custom.state.get(&el).copied(),
            st.custom
                .defs
                .iter()
                .any(|d| d.construction.last().is_some())
                && matches!(st.custom.state.get(&el), Some(State::Failed)),
        )
    };
    let def = match state {
        Some(State::Custom(d, _)) => d,
        _ if constructing => def_for(cx, el)?,
        _ => return None,
    };
    let allowed = !cx.st().custom.defs[def].disable_internals;
    Some(allowed)
}

/// A lifecycle callback and its arguments.
#[derive(Debug)]
enum Callback {
    Connected,
    Disconnected,
    /// From the document of this realm.
    Adopted(usize),
    Attribute(String, Option<String>, Option<String>),
    FormAssociated(Option<NodeId>),
    FormReset,
    FormDisabled(bool),
}

fn call(cx: &mut Cx<'_, '_, '_>, el: NodeId, def: usize, c: Callback) -> R<()> {
    enum Arg {
        Str(Option<String>),
        Node(Option<NodeId>),
        /// That of a realm.
        Document(usize),
        Bool(bool),
    }
    let (f, args) = {
        let st = cx.st();
        let d = &st.custom.defs[def];
        match c {
            Callback::Connected => (d.connected.clone(), Vec::new()),
            Callback::Disconnected => (d.disconnected.clone(), Vec::new()),
            Callback::Adopted(from) => (
                d.adopted.clone(),
                vec![Arg::Document(from), Arg::Node(Some(cx.dom().root()))],
            ),
            Callback::Attribute(n, old, new) => (
                d.attribute_changed.clone(),
                vec![Arg::Str(Some(n)), Arg::Str(old), Arg::Str(new)],
            ),
            Callback::FormAssociated(f) => (d.form_associated_cb.clone(), vec![Arg::Node(f)]),
            Callback::FormReset => (d.form_reset_cb.clone(), Vec::new()),
            Callback::FormDisabled(b) => (d.form_disabled_cb.clone(), vec![Arg::Bool(b)]),
        }
    };
    let Some(f) = f else { return Ok(()) };
    let this: v8::Local<v8::Value> = cx.wrap(Obj::Node(el)).into();
    let args: Vec<v8::Local<v8::Value>> = args
        .into_iter()
        .map(|a| match a {
            Arg::Str(Some(s)) => cx.str(&s).into(),
            Arg::Node(Some(n)) => cx.wrap(Obj::Node(n)).into(),
            Arg::Document(realm) => {
                let realm = u32::try_from(realm).unwrap_or(u32::MAX);
                match crate::frames::foreign(cx, realm) {
                    Ok(r) => {
                        let root = Obj::Node(r.dom.borrow().root());
                        crate::frames::wrap_foreign(cx, realm, root).into()
                    }
                    Err(_) => v8::null(cx.scope).into(),
                }
            }
            Arg::Bool(b) => v8::Boolean::new(cx.scope, b).into(),
            Arg::Str(None) | Arg::Node(None) => v8::null(cx.scope).into(),
        })
        .collect();
    cx.invoke(&f, this, &args)?;
    Ok(())
}

/// Runs the reactions the finished call queued, element by element, in the page's own world,
/// where the elements were defined, also when a script of a client's world made the change.
pub(crate) fn react(cx: &mut Cx<'_, '_, '_>) -> R<()> {
    if cx.st().custom.touched.is_empty() {
        return Ok(());
    }
    cx.in_world(0, react_here)
}

fn react_here(cx: &mut Cx<'_, '_, '_>) -> R<()> {
    loop {
        let touched = std::mem::take(&mut cx.st().custom.touched);
        if touched.is_empty() {
            return Ok(());
        }
        for el in touched {
            loop {
                let next = {
                    let mut st = cx.st();
                    let next = st.custom.queues.get_mut(&el).and_then(VecDeque::pop_front);
                    if next.is_none() {
                        st.custom.queues.remove(&el);
                    }
                    next
                };
                let state = cx.st().custom.state.get(&el).copied();
                match (next, state) {
                    (None, _) => break,
                    (Some(Reaction::Upgrade(def)), _) => upgrade(cx, el, def)?,
                    (Some(Reaction::Call(c)), Some(State::Custom(def, _))) => {
                        call(cx, el, def, c)?;
                    }
                    (Some(Reaction::Call(_)), _) => {}
                }
            }
        }
    }
}

/// Queues the reactions the logged changes ask for: connections, disconnections, attributes,
/// and upgrades of candidates that came into the document.
pub(crate) fn changed(cx: &Cx<'_, '_, '_>, log: &[Mutation]) {
    if !cx.st().custom.active() {
        return;
    }
    let mut faces = false;
    for (i, m) in log.iter().enumerate() {
        match m {
            Mutation::ChildList { added, removed, .. } => {
                faces = true;
                if let Some(n) = *removed {
                    for el in shadow_including(cx, n) {
                        moved(cx, el, false);
                    }
                }
                if let Some(n) = *added
                    && cx.dom().is_connected(n)
                {
                    for el in shadow_including(cx, n) {
                        moved(cx, el, true);
                    }
                }
            }
            Mutation::Attribute {
                target, name, old, ..
            } => {
                faces |= matches!(name.as_str(), "disabled" | "form" | "id");
                let state = cx.st().custom.state.get(target).copied();
                let Some(State::Custom(d, _)) = state else {
                    continue;
                };
                if !cx.st().custom.defs[d].observed.contains(name) {
                    continue;
                }
                // The value this change gave: what the next one found.
                let next = log[i + 1..].iter().find_map(|m| match m {
                    Mutation::Attribute {
                        target: t,
                        name: n,
                        old,
                    } if t == target && n == name => Some(old.clone()),
                    _ => None,
                });
                let new = next.unwrap_or_else(|| {
                    let dom = cx.dom();
                    dom.get(*target)
                        .and_then(|n| n.attr(name).map(str::to_string))
                });
                let c = Callback::Attribute(name.clone(), old.clone(), new);
                enqueue(cx, *target, Reaction::Call(c));
            }
            Mutation::CharacterData { .. } => {}
        }
    }
    if faces && !cx.st().custom.faces.is_empty() {
        face_checks(cx);
    }
}

/// An element came into the document or left it.
fn moved(cx: &Cx<'_, '_, '_>, el: NodeId, connected: bool) {
    let state = cx.st().custom.state.get(&el).copied();
    match state {
        Some(State::Custom(d, was)) if was != connected => {
            let state = State::Custom(d, connected);
            cx.st().custom.state.insert(el, state);
            let c = if connected {
                Callback::Connected
            } else {
                Callback::Disconnected
            };
            enqueue(cx, el, Reaction::Call(c));
        }
        None if connected => candidate(cx, el),
        _ => {}
    }
}

/// Queues the upgrade of an element that has a definition and is none of its instances yet.
fn candidate(cx: &Cx<'_, '_, '_>, el: NodeId) {
    if !cx.st().custom.state.contains_key(&el)
        && let Some(d) = def_for(cx, el)
    {
        enqueue(cx, el, Reaction::Upgrade(d));
    }
}

/// Queues the upgrades of `root`'s shadow-including subtree, in tree order.
pub(crate) fn candidates(cx: &Cx<'_, '_, '_>, root: NodeId) {
    if cx.st().custom.active() {
        for el in shadow_including(cx, root) {
            candidate(cx, el);
        }
    }
}

/// `document.createElement` of a defined name: the element its constructor makes. One that
/// throws, or makes something else, leaves `el`, which is never upgraded.
pub(crate) fn created(cx: &mut Cx<'_, '_, '_>, el: NodeId) -> R<NodeId> {
    let Some(def) = def_for(cx, el) else {
        return Ok(el);
    };
    // A customized built-in is the element itself, upgraded at once.
    if cx.st().custom.defs[def].extends.is_some() {
        cx.in_world(0, |cx| upgrade(cx, el, def))?;
        return Ok(el);
    }
    let ctor = cx.st().custom.defs[def].ctor.clone();
    let made = cx.in_world(0, |cx| new_instance(cx, &ctor))?;
    let wrong = match made {
        Some(Obj::Node(n)) => {
            let dom = cx.dom();
            let name = dom.get(el).and_then(|e| e.local_name());
            if dom.first_child(n).is_some() {
                "The result must not have children"
            } else if dom.get(n).is_some_and(|e| !e.attrs().is_empty()) {
                "The result must not have attributes"
            } else if dom.parent(n).is_some() {
                "The result must not have a parent"
            } else if dom.get(n).and_then(|e| e.local_name()) != name {
                "The result must have the same localName"
            } else {
                return Ok(n);
            }
        }
        Some(_) => "The result must implement HTMLElement interface",
        None => "",
    };
    if !wrong.is_empty() {
        let why = format!("Failed to construct 'CustomElement': {wrong}");
        report(cx, Error::dom("NotSupportedError", why))?;
    }
    cx.st().custom.state.insert(el, State::Failed);
    cx.wrap_as(el, Iface::HTMLUnknownElement);
    Ok(el)
}

/// A property of an object; an exception its getter throws is rethrown.
fn prop(cx: &mut Cx<'_, '_, '_>, o: &Value, k: &str) -> R<Value> {
    let key = cx.str(k);
    let obj = cx.local(o);
    let scope = &mut *cx.scope;
    v8::tc_scope!(let tc, scope);
    let r = v8::Local::<v8::Object>::try_from(obj)
        .ok()
        .and_then(|o| o.get(tc, key.into()));
    if tc.has_terminated() || tc.is_execution_terminating() {
        return Err(Error::Terminated);
    }
    if let Some(ex) = tc.exception() {
        return Err(Error::Thrown(v8::Global::new(tc, ex)));
    }
    let v = r.unwrap_or_else(|| v8::undefined(tc).into());
    Ok(v8::Global::new(tc, v))
}

/// A `sequence<DOMString>` property of an object; none when it is undefined.
fn strings(cx: &mut Cx<'_, '_, '_>, o: &Value, k: &str) -> R<Vec<String>> {
    let v = prop(cx, o, k)?;
    let v = cx.local(&v);
    if v.is_undefined() {
        return Ok(Vec::new());
    }
    crate::cv::seq(cx, v, crate::cv::string)
}

/// A lifecycle callback of a prototype: a function, or absent.
fn callback(cx: &mut Cx<'_, '_, '_>, proto: &Value, k: &str) -> R<Option<Value>> {
    let v = prop(cx, proto, k)?;
    let l = cx.local(&v);
    if l.is_function() {
        Ok(Some(v))
    } else if l.is_undefined() {
        Ok(None)
    } else {
        Err(Error::Type(format!(
            "The '{k}' callback is not a function."
        )))
    }
}

/// `CustomElementRegistry`.
pub mod custom_element_registry {
    use super::*;

    pub fn define(
        cx: &mut Cx<'_, '_, '_>,
        _this: Obj,
        name: String,
        ctor: Value,
        options: ElementDefinitionOptions,
    ) -> R<()> {
        // Definitions belong to the page's main world, as in Chromium's isolated worlds.
        if cx.world != 0 {
            return Err(Error::dom(
                "NotSupportedError",
                "Failed to execute 'define' on 'CustomElementRegistry': custom elements cannot be defined in an isolated world",
            ));
        }
        let f = cx.local(&ctor);
        let Ok(func) = v8::Local::<v8::Object>::try_from(f) else {
            return Err(Error::Type(
                "Failed to execute 'define' on 'CustomElementRegistry': The provided value is not of type 'Function'.".into(),
            ));
        };
        if !func.is_constructor() {
            return Err(Error::Type(
                "Failed to execute 'define' on 'CustomElementRegistry': The provided value is not a constructor.".into(),
            ));
        }
        if !pageon_dom::is_custom_name(&name) {
            return Err(Error::dom(
                "SyntaxError",
                format!(
                    "Failed to execute 'define' on 'CustomElementRegistry': \"{name}\" is not a valid custom element name"
                ),
            ));
        }
        let taken = {
            let st = cx.st();
            st.custom.by_name(&name).is_some()
                || st.custom.defs.iter().any(|d| {
                    let c = v8::Local::new(cx.scope, &d.ctor);
                    c.strict_equals(f)
                })
        };
        if taken {
            return Err(Error::dom(
                "NotSupportedError",
                format!(
                    "Failed to execute 'define' on 'CustomElementRegistry': the name \"{name}\" or this constructor has already been used with this registry"
                ),
            ));
        }
        if let Some(base) = &options.extends
            && (pageon_dom::is_custom_name(base)
                || crate::dom::node::html_iface(base) == Iface::HTMLUnknownElement)
        {
            return Err(Error::dom(
                "NotSupportedError",
                format!(
                    "Failed to execute 'define' on 'CustomElementRegistry': \"{base}\" is not a built-in element"
                ),
            ));
        }
        let proto = prop(cx, &ctor, "prototype")?;
        if !cx.local(&proto).is_object() {
            return Err(Error::Type(
                "The constructor's prototype is not an object.".into(),
            ));
        }
        let connected = callback(cx, &proto, "connectedCallback")?;
        let disconnected = callback(cx, &proto, "disconnectedCallback")?;
        let adopted = callback(cx, &proto, "adoptedCallback")?;
        let attribute_changed = callback(cx, &proto, "attributeChangedCallback")?;
        let mut observed = Vec::new();
        if attribute_changed.is_some() {
            observed = strings(cx, &ctor, "observedAttributes")?;
        }
        let disable_internals = strings(cx, &ctor, "disabledFeatures")?
            .iter()
            .any(|f| f == "internals");
        let fa = prop(cx, &ctor, "formAssociated")?;
        let form_associated = cx.local(&fa).boolean_value(cx.scope);
        let (form_associated_cb, form_reset_cb, form_disabled_cb) = if form_associated {
            (
                callback(cx, &proto, "formAssociatedCallback")?,
                callback(cx, &proto, "formResetCallback")?,
                callback(cx, &proto, "formDisabledCallback")?,
            )
        } else {
            (None, None, None)
        };
        cx.st().custom.defs.push(Definition {
            name: name.clone(),
            extends: options.extends,
            ctor: ctor.clone(),
            proto,
            observed,
            connected,
            disconnected,
            adopted,
            away: false,
            attribute_changed,
            form_associated,
            disable_internals,
            form_associated_cb,
            form_reset_cb,
            form_disabled_cb,
            construction: Vec::new(),
        });
        super::super::observers::update_observing(cx);
        // Upgrade what is already in the document, in tree order.
        let root = cx.dom().root();
        candidates(cx, root);
        // Resolve `whenDefined`.
        let waiting = cx
            .st()
            .custom
            .when_defined
            .remove(&name)
            .unwrap_or_default();
        for r in waiting {
            let res = v8::Local::new(cx.scope, &r);
            let c = cx.local(&ctor);
            res.resolve(cx.scope, c);
        }
        Ok(())
    }

    pub fn get(cx: &mut Cx<'_, '_, '_>, _this: Obj, name: String) -> R<Value> {
        let st = cx.st();
        Ok(match st.custom.by_name(&name) {
            Some(i) => st.custom.defs[i].ctor.clone(),
            None => {
                drop(st);
                let u = v8::undefined(cx.scope).into();
                cx.keep(u)
            }
        })
    }

    pub fn get_name(cx: &mut Cx<'_, '_, '_>, _this: Obj, ctor: Value) -> R<Option<String>> {
        let f = cx.local(&ctor);
        let st = cx.st();
        Ok(st
            .custom
            .defs
            .iter()
            .find(|d| v8::Local::new(cx.scope, &d.ctor).strict_equals(f))
            .map(|d| d.name.clone()))
    }

    pub fn when_defined(cx: &mut Cx<'_, '_, '_>, _this: Obj, name: String) -> R<Value> {
        if !pageon_dom::is_custom_name(&name) {
            let r = v8::PromiseResolver::new(cx.scope).ok_or(Error::Terminated)?;
            let msg = cx.str(&format!("\"{name}\" is not a valid custom element name"));
            let e = v8::Exception::syntax_error(cx.scope, msg);
            r.reject(cx.scope, e);
            let p = r.get_promise(cx.scope);
            return Ok(cx.keep(p.into()));
        }
        let ctor = {
            let st = cx.st();
            st.custom
                .by_name(&name)
                .map(|i| st.custom.defs[i].ctor.clone())
        };
        let r = v8::PromiseResolver::new(cx.scope).ok_or(Error::Terminated)?;
        let p = r.get_promise(cx.scope);
        match ctor {
            Some(c) => {
                let c = cx.local(&c);
                r.resolve(cx.scope, c);
            }
            None => {
                let keep = v8::Global::new(cx.scope, r);
                cx.st()
                    .custom
                    .when_defined
                    .entry(name)
                    .or_default()
                    .push(keep);
            }
        }
        Ok(cx.keep(p.into()))
    }

    pub fn upgrade(cx: &mut Cx<'_, '_, '_>, _this: Obj, root: Obj) -> R<()> {
        let root = root.node()?;
        candidates(cx, root);
        Ok(())
    }
}
