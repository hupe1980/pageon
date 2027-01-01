//! What a change can reach through `:has()` and `:nth-child(… of …)`: selectors whose subject
//! is above or beside the element that changed, which Stylo's invalidation from snapshots does
//! not follow.
//!
//! Stylo marks every element it tested as the anchor of a `:has()`, and lists what the
//! arguments mention. A change one of them mentions restyles the marked elements among its
//! ancestors (and their siblings, when an argument looks sideways); any other change none.
//!
//! What an anchor that is not the subject decides (`html:has(dialog[open]) .page`) is looked
//! up with the rest of the selector, by Stylo's own step for it: `.page`, not all of `html`.

use crate::node::N;
use pageon_dom::{Dom, Edge, NodeData, NodeId, StyleChange};
use selectors::Element as _;
use selectors::matching::{
    ElementSelectorFlags as Flags, MatchingContext, MatchingForInvalidation, MatchingMode,
    NeedsSelectorFlags, SelectorCaches, VisitedHandlingMode, matches_selector,
};
use std::collections::{HashMap, HashSet};
use style::Atom;
use style::context::QuirksMode;
use style::dom::TElement;
use style::invalidation::element::invalidation_map::{
    Dependency, DependencyInvalidationKind as Kind, RelativeDependencyInvalidationKind as Relative,
};
use style::invalidation::element::invalidator::{SiblingTraversalMap, TreeStyleInvalidator};
use style::invalidation::element::relative_selector::RelativeSelectorOuterInvalidationProcessor;
use style::selector_map::SelectorMap;
use style::selector_parser::SelectorImpl;
use style::stylist::CascadeData;

/// Where the anchors of the arguments that mention a change can be.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Reach {
    /// Above it.
    above: bool,
    /// Beside it or its ancestors.
    beside: bool,
    /// Below it too (`:has(:is(.changed .x))`: an anchor between the two).
    below: bool,
}

impl Reach {
    fn add(&mut self, o: Self) {
        self.above |= o.above;
        self.beside |= o.beside;
        self.below |= o.below;
    }

    fn of(d: &Dependency) -> Self {
        let relative = matches!(d.invalidation_kind(), Kind::Relative(_));
        Self {
            above: true,
            beside: !matches!(
                d.invalidation_kind(),
                Kind::Relative(Relative::Ancestors | Relative::Parent)
            ),
            below: !relative,
        }
    }

    const UNKNOWN: Self = Self {
        above: true,
        beside: true,
        below: false,
    };
}

/// Most anchors looked at, and most selectors looked up from them, in one restyle. Past it
/// anchors are restyled with all in them: a selector walks the same elements as that does, at
/// about a ninetieth of its cost.
const MANY: usize = 64;

/// What to restyle.
#[derive(Default)]
pub(crate) struct Reached<'a> {
    /// Elements whose own style can change.
    pub(crate) selves: Vec<NodeId>,
    /// Elements whose subtree's styles can.
    pub(crate) subtrees: Vec<NodeId>,
    /// Anchors that decide the styles of others, with the selectors that say of which: for
    /// [`invalidate`].
    pub(crate) anchors: Vec<(NodeId, Vec<&'a Dependency>)>,
}

/// The selectors around each `:has()` of the document's sheets.
pub(crate) struct Outer<'a>(Vec<&'a Dependency>);

impl<'a> Outer<'a> {
    pub(crate) fn new(sheets: &[&'a CascadeData]) -> Self {
        let mut all: Vec<&'a Dependency> = Vec::new();
        for s in sheets {
            let (map, more) = (
                s.relative_selector_invalidation_map(),
                s.relative_invalidation_map_attributes(),
            );
            if !more.used {
                continue;
            }
            all.extend(map.class_to_selector.iter().flat_map(|(_, d)| d));
            all.extend(map.id_to_selector.iter().flat_map(|(_, d)| d));
            all.extend(
                map.other_attribute_affecting_selectors
                    .values()
                    .chain(map.custom_state_affecting_selectors.values())
                    .chain(more.type_to_selector.values())
                    .flatten(),
            );
            all.extend(&more.any_to_selector);
            all.extend(entries(&map.state_affecting_selectors).map(|d| &d.dep));
            all.extend(entries(&more.ts_state_to_selector).map(|d| &d.dep));
        }
        let (mut seen, mut outer) = (HashSet::new(), Vec::new());
        while let Some(d) = all.pop() {
            let next = d.next.iter().flat_map(|n| n.slice());
            for n in next.filter(|n| seen.insert(std::ptr::from_ref(*n))) {
                match d.invalidation_kind() {
                    Kind::Relative(_) => outer.push(n),
                    // Inside the argument still.
                    _ => all.push(n),
                }
            }
        }
        // Each mention of an argument has an entry of its own for the same selector.
        let mut seen = HashSet::new();
        outer.retain(|d| {
            let next = d.next.as_ref().map(|n| n.slice().as_ptr());
            seen.insert((d.selector.thin_arc_heap_ptr(), d.selector_offset, next))
        });
        Self(outer)
    }

    /// Whether [`invalidate`] finds all they reach: what `::part()` and `::slotted()`
    /// match is in another tree.
    fn stay_in_the_tree(&self) -> bool {
        fn stays(d: &Dependency) -> bool {
            !d.selector.is_part()
                && !d.selector.is_slotted()
                && d.next.iter().flat_map(|n| n.slice()).all(stays)
        }
        self.0.iter().all(|d| stays(d))
    }

    /// The selectors whose part up to the `:has()` matches `n`.
    fn at(&self, n: N<'_>) -> Vec<&'a Dependency> {
        let mut caches = SelectorCaches::default();
        let mut context = context(&mut caches);
        (self.0.iter().copied())
            .filter(|d| matches_selector(&d.selector, d.selector_offset, None, n, &mut context))
            .collect()
    }
}

fn context(caches: &mut SelectorCaches) -> MatchingContext<'_, SelectorImpl> {
    MatchingContext::new_for_visited(
        MatchingMode::Normal,
        None,
        caches,
        VisitedHandlingMode::AllLinksVisitedAndUnvisited,
        QuirksMode::NoQuirks,
        NeedsSelectorFlags::No,
        MatchingForInvalidation::Yes,
    )
}

/// Marks what the anchor `n` decides through `selectors` for a restyle.
///
/// The rest of a selector is matched as it is now. When it changed in the same batch, Stylo's
/// snapshots find what it matched: a `:has()` counts as unknown there.
pub(crate) fn invalidate(n: N<'_>, selectors: &[&Dependency]) {
    for &dependency in selectors {
        let Some(mut data) = n.mutate_data() else {
            return;
        };
        let mut caches = SelectorCaches::default();
        let mut processor = RelativeSelectorOuterInvalidationProcessor {
            element: n,
            host: None,
            data: &mut data,
            dependency,
            matching_context: context(&mut caches),
            traversal_map: &SiblingTraversalMap::default(),
        };
        let found = TreeStyleInvalidator::new(n, None, &mut processor).invalidate();
        if found.has_invalidated_descendants() {
            n.slot().dirty_descendants.set(true);
        }
    }
    n.mark_ancestors_dirty();
}

/// Every entry of a map.
fn entries<T>(m: &SelectorMap<T>) -> impl Iterator<Item = &T> {
    let hashed = (m.id_hash.iter().chain(m.class_hash.iter()).map(|(_, e)| e))
        .chain(m.local_name_hash.values())
        .chain(m.attribute_hash.values())
        .chain(m.namespace_hash.values());
    (m.root.iter())
        .chain(&m.rare_pseudo_classes)
        .chain(&m.other)
        .chain(hashed.flatten())
}

/// The elements `changes` reach through the `:has()` and `:nth-child(… of …)` of `sheets`.
pub(crate) fn reached<'a>(
    root: N<'a>,
    sheets: &[&'a CascadeData],
    outer: Option<&Outer<'a>>,
    changes: &[StyleChange],
    states: &crate::States,
) -> Reached<'a> {
    let mut w = Walk {
        root,
        dom: root.t.dom,
        has: sheets
            .iter()
            .copied()
            .filter(|s| s.relative_invalidation_map_attributes().used)
            .collect(),
        changed: HashSet::new(),
        subtrees: HashMap::new(),
        moved: HashMap::new(),
        climbed: HashMap::new(),
        exact: outer.is_some_and(Outer::stay_in_the_tree),
        anchors: Vec::new(),
        out: Reached::default(),
    };
    if !w.has.is_empty() {
        w.changed = changes
            .iter()
            .filter_map(|c| match c {
                StyleChange::Attribute { element, .. } | StyleChange::State { element } => {
                    Some(*element)
                }
                StyleChange::Children { parent, .. } => Some(*parent),
                _ => None,
            })
            .collect();
    }
    for (&id, &before) in states {
        let diff = root.with(id).slot().state.get() ^ before;
        if diff.is_empty() {
            continue;
        }
        if sheets.iter().any(|s| s.has_nth_of_state_dependency(diff))
            && let Some(p) = w.dom.parent(id)
        {
            w.subtree(p);
        }
        if w.has.iter().any(|s| has_states(s)) {
            w.climb_from(id, Reach::UNKNOWN);
        }
    }
    for c in changes {
        match c {
            StyleChange::State { element } => {
                // Custom states are not among the states.
                if w.has.iter().any(|s| has_custom_states(s)) {
                    w.climb_from(*element, Reach::UNKNOWN);
                }
            }
            StyleChange::Attribute { element, name, old } => {
                if w.dom.get(*element).is_none() {
                    continue;
                }
                let now = w.dom.get(*element).and_then(|n| n.attr(name));
                if sheets.iter().any(|s| counted(s, name, old.as_deref(), now))
                    && let Some(p) = w.dom.parent(*element)
                {
                    w.subtree(p);
                }
                let reach = w.attribute(name, old.as_deref(), now);
                w.climb_from(*element, reach);
            }
            StyleChange::Children {
                parent,
                child,
                around,
            } if !w.has.is_empty() => {
                let reach = w.children(*parent, *child, *around);
                w.climb(*parent, reach);
                // The child itself stands before other siblings now.
                if let Some(c) = child.filter(|&c| w.dom.parent(c) == Some(*parent)) {
                    w.anchor(c);
                }
            }
            _ => {}
        }
    }
    w.anchors.sort_unstable();
    w.anchors.dedup();
    let mut left = if w.anchors.len() > MANY { 0 } else { MANY };
    w.exact = false;
    for id in std::mem::take(&mut w.anchors) {
        let selectors = match outer {
            Some(o) if left > 0 => o.at(root.with(id)),
            _ => Vec::new(),
        };
        // One that ends at the anchor walks nowhere.
        let walks = selectors.iter().filter(|d| d.selector_offset > 0).count();
        if walks < left {
            left -= walks;
            w.out.anchors.push((id, selectors));
        } else {
            left = 0;
            w.anchor(id);
        }
    }
    w.out
}

/// Whether `:nth-child(… of …)` counts by a value the attribute lost or gained.
fn counted(sheet: &CascadeData, name: &str, old: Option<&str>, now: Option<&str>) -> bool {
    let by_value = match name {
        "class" => {
            words_changed(old, now).any(|c| sheet.might_have_nth_of_class_dependency(&c.into()))
        }
        "id" => [old, now]
            .into_iter()
            .flatten()
            .any(|i| sheet.might_have_nth_of_id_dependency(&i.into())),
        _ => false,
    };
    by_value || sheet.might_have_nth_of_attribute_dependency(&name.into())
}

/// The words one value has and the other has not.
fn words_changed<'s>(old: Option<&'s str>, now: Option<&'s str>) -> impl Iterator<Item = &'s str> {
    let words = |s: Option<&'s str>| -> Vec<&'s str> {
        s.unwrap_or_default().split_ascii_whitespace().collect()
    };
    let (a, b) = (words(old), words(now));
    let gone: Vec<&str> = a.iter().filter(|w| !b.contains(w)).copied().collect();
    let new: Vec<&str> = b.iter().filter(|w| !a.contains(w)).copied().collect();
    gone.into_iter().chain(new)
}

fn has_custom_states(sheet: &CascadeData) -> bool {
    !sheet
        .relative_selector_invalidation_map()
        .custom_state_affecting_selectors
        .is_empty()
}

fn has_states(sheet: &CascadeData) -> bool {
    let map = sheet.relative_selector_invalidation_map();
    !map.state_affecting_selectors.is_empty() || has_custom_states(sheet)
}

/// Whether a pseudo-class can tell the element from another (`:checked`, `:invalid`, `:open`).
fn stateful(dom: &Dom, id: NodeId) -> bool {
    dom.get(id).is_some_and(|n| {
        n.local_name().is_some_and(|l| {
            l.contains('-')
                || matches!(
                    l,
                    "a" | "area"
                        | "button"
                        | "details"
                        | "dialog"
                        | "fieldset"
                        | "form"
                        | "input"
                        | "optgroup"
                        | "option"
                        | "select"
                        | "table"
                        | "textarea"
                )
        }) || n.attr("popover").is_some()
            || n.attr("contenteditable").is_some()
    })
}

struct Walk<'a> {
    root: N<'a>,
    dom: &'a Dom,
    /// The sheets with a `:has()`.
    has: Vec<&'a CascadeData>,
    /// The elements that changed themselves.
    changed: HashSet<NodeId>,
    /// What the arguments mention in each subtree looked at.
    subtrees: HashMap<NodeId, Reach>,
    /// Whether anything inside a node that left its parent changed.
    moved: HashMap<NodeId, bool>,
    /// The elements whose ancestors were looked at, and how.
    climbed: HashMap<NodeId, Reach>,
    /// Whether the rest of a selector finds what an anchor decides.
    exact: bool,
    /// The anchors to look up the rest of a selector from.
    anchors: Vec<NodeId>,
    out: Reached<'a>,
}

impl<'a> Walk<'a> {
    fn deps<'d>(reach: &mut Reach, deps: Option<impl IntoIterator<Item = &'d Dependency>>) {
        for d in deps.into_iter().flatten() {
            reach.add(Reach::of(d));
        }
    }

    /// What mentions a value the attribute lost or gained.
    fn attribute(&self, name: &str, old: Option<&str>, now: Option<&str>) -> Reach {
        let mut r = Reach::default();
        for s in &self.has {
            let map = s.relative_selector_invalidation_map();
            Self::deps(
                &mut r,
                map.other_attribute_affecting_selectors
                    .get(&style::LocalName::from(name)),
            );
            match name {
                "class" => {
                    for c in words_changed(old, now) {
                        let c = Atom::from(c);
                        Self::deps(&mut r, map.class_to_selector.get(&c, QuirksMode::NoQuirks));
                    }
                }
                "id" => {
                    for i in [old, now].into_iter().flatten() {
                        let i = Atom::from(i);
                        Self::deps(&mut r, map.id_to_selector.get(&i, QuirksMode::NoQuirks));
                    }
                }
                "style" => {}
                n if n.starts_with("data-") || n.starts_with("aria-") => {}
                // `disabled`, `open`, `required`, …: read by pseudo-classes.
                _ if has_states(s) => r.add(Reach::UNKNOWN),
                _ => {}
            }
        }
        r
    }

    /// The dependencies on an element of this name, id, classes and attributes.
    fn mentions(&self, id: NodeId, mut f: impl FnMut(&Dependency)) {
        let Some(node) = self.dom.get(id) else { return };
        let NodeData::Element { name, .. } = &node.data else {
            return;
        };
        for s in &self.has {
            let (map, more) = (
                s.relative_selector_invalidation_map(),
                s.relative_invalidation_map_attributes(),
            );
            more.any_to_selector.iter().for_each(&mut f);
            let local = style::LocalName::from(&*name.local);
            more.type_to_selector
                .get(&local)
                .into_iter()
                .flatten()
                .for_each(&mut f);
            for a in node.attrs() {
                let local = &a.qual_name().local;
                map.other_attribute_affecting_selectors
                    .get(&style::LocalName::from(&**local))
                    .into_iter()
                    .flatten()
                    .for_each(&mut f);
                let (of, words): (_, Vec<&str>) = match &**local {
                    "class" => (
                        &map.class_to_selector,
                        a.value.split_ascii_whitespace().collect(),
                    ),
                    "id" => (&map.id_to_selector, vec![&a.value]),
                    _ => continue,
                };
                for w in words {
                    of.get(&Atom::from(w), QuirksMode::NoQuirks)
                        .into_iter()
                        .flatten()
                        .for_each(&mut f);
                }
            }
        }
    }

    /// What mentions an element that came or went, by itself.
    fn element(&self, id: NodeId) -> Reach {
        let mut r = Reach::default();
        self.mentions(id, |d| r.add(Reach::of(d)));
        if self.has.iter().any(|s| has_states(s)) && stateful(self.dom, id) {
            r.add(Reach::UNKNOWN);
        }
        r
    }

    /// What mentions `top` or an element inside it; each element is looked at once.
    fn inside(&mut self, top: NodeId) -> Reach {
        if let Some(&r) = self.subtrees.get(&top) {
            return r;
        }
        let mut open = vec![(top, self.element(top), self.dom.first_child(top))];
        loop {
            let Some((id, reach, next)) = open.last_mut() else {
                return Reach::default();
            };
            if let Some(child) = *next {
                *next = self.dom.next_sibling(child);
                match self.subtrees.get(&child) {
                    Some(&r) => reach.add(r),
                    None => open.push((child, self.element(child), self.dom.first_child(child))),
                }
                continue;
            }
            let (id, reach) = (*id, *reach);
            open.pop();
            self.subtrees.insert(id, reach);
            match open.last_mut() {
                Some((_, up, _)) => up.add(reach),
                None => return reach,
            }
        }
    }

    /// Whether `top` or a node inside it changed too.
    fn changed_inside(&mut self, top: NodeId) -> bool {
        if let Some(&c) = self.moved.get(&top) {
            return c;
        }
        let c = self
            .dom
            .traverse(top)
            .any(|e| matches!(e, Edge::Enter(i) if self.changed.contains(&i)));
        self.moved.insert(top, c);
        c
    }

    /// What mentions a child coming or going between `around`.
    fn children(
        &mut self,
        parent: NodeId,
        child: Option<NodeId>,
        around: Option<(Option<NodeId>, Option<NodeId>)>,
    ) -> Reach {
        // `:empty`, `:first-child`, `:nth-child()`: any child counts.
        let mut r = Reach::default();
        if self.has.iter().any(|s| {
            !s.relative_invalidation_map_attributes()
                .ts_state_to_selector
                .is_empty()
        }) {
            r.add(Reach::UNKNOWN);
        }
        if around == Some((None, None)) && child.is_none() {
            return r; // a text changed
        }
        let gone = match child {
            Some(c) if self.dom.get(c).is_none() => true,
            // It left, and what it was then is not known any more.
            Some(c) if self.dom.parent(c) != Some(parent) => self.changed_inside(c),
            Some(_) => false,
            None => true,
        };
        if gone {
            r.add(Reach::UNKNOWN);
            r.below = true;
            return r;
        }
        if let Some(c) = child {
            r.add(self.inside(c));
        }
        // It came or went between two elements a `+` can join.
        for (n, back) in around
            .map(|(prev, next)| [(prev, true), (next, false)])
            .into_iter()
            .flatten()
        {
            let mut at = n;
            while let Some(i) = at {
                if self.dom.parent(i) != Some(parent) {
                    r.add(Reach::UNKNOWN);
                    break;
                }
                if self.dom.get(i).is_some_and(|n| n.local_name().is_some()) {
                    self.mentions(i, |d| {
                        if d.right_combinator_is_next_sibling()
                            || d.dependency_is_relative_with_single_next_sibling()
                        {
                            r.add(Reach::of(d));
                        }
                    });
                    break;
                }
                at = if back {
                    self.dom.prev_sibling(i)
                } else {
                    self.dom.next_sibling(i)
                };
            }
        }
        r
    }

    fn climb_from(&mut self, element: NodeId, reach: Reach) {
        if let Some(p) = self.dom.parent(element) {
            self.climb(p, reach);
        }
    }

    /// Restyles the anchors among `from`, its ancestors and (when `reach` says so) their
    /// siblings and the children of `from`.
    fn climb(&mut self, from: NodeId, reach: Reach) {
        if !reach.above {
            return;
        }
        if reach.below {
            self.subtree(from);
        }
        let mut at = Some(from);
        while let Some(id) = at {
            let before = self.climbed.get(&id).copied();
            if before.is_some_and(|b| b.beside || !reach.beside) {
                return;
            }
            self.climbed.insert(id, reach);
            if before.is_none() {
                self.anchor(id);
            }
            if reach.beside {
                let mut c = self.dom.first_child(id);
                while let Some(child) = c {
                    self.anchor(child);
                    c = self.dom.next_sibling(child);
                }
            }
            at = self.dom.parent(id).or_else(|| self.dom.host(id));
        }
    }

    fn flags(&self, id: NodeId) -> Flags {
        self.root.with(id).slot().selector_flags.get()
    }

    /// Restyles what `id` decides as the anchor of a `:has()`.
    fn anchor(&mut self, id: NodeId) {
        let flags = self.flags(id);
        if !flags.intersects(
            Flags::ANCHORS_RELATIVE_SELECTOR | Flags::ANCHORS_RELATIVE_SELECTOR_NON_SUBJECT,
        ) {
            return;
        }
        let parent = self.dom.parent(id);
        let of_parent = parent.map_or(Flags::empty(), |p| self.flags(p));
        let non_subject = flags.contains(Flags::ANCHORS_RELATIVE_SELECTOR_NON_SUBJECT);
        if non_subject
            && self.exact
            && !of_parent.contains(Flags::HAS_SLOW_SELECTOR_NTH_OF)
            && !self.in_reach_of_a_shadow_sheet(id)
        {
            self.anchors.push(id);
        } else if let Some(p) = parent
            && (of_parent.contains(Flags::HAS_SLOW_SELECTOR_NTH_OF)
                || (non_subject && of_parent.contains(Flags::HAS_SLOW_SELECTOR_LATER_SIBLINGS)))
        {
            self.subtree(p);
        } else if non_subject {
            self.subtree(id);
        } else {
            self.out.selves.push(id);
        }
    }

    /// Whether a `:has()` of a shadow tree's sheet can have `id` as its anchor: an element of
    /// that tree, its host, or one in its slots.
    fn in_reach_of_a_shadow_sheet(&self, id: NodeId) -> bool {
        let n = self.root.with(id);
        let has = |root: NodeId| {
            (n.t.shadows.get(&root))
                .is_some_and(|s| s.styles.data.relative_invalidation_map_attributes().used)
        };
        n.containing_shadow_host().is_some()
            || self.dom.shadow_root(id).is_some_and(has)
            || std::iter::successors(n.assigned_slot(), |slot| slot.assigned_slot())
                .filter_map(|slot| slot.containing_shadow_host())
                .any(|host| self.dom.shadow_root(host.id).is_some_and(has))
    }

    fn subtree(&mut self, id: NodeId) {
        // A shadow root (or the document) has no style: its host's subtree holds it.
        let id = self.dom.host(id).unwrap_or(id);
        if id == self.dom.root() {
            let mut c = self.dom.first_child(id);
            while let Some(child) = c {
                self.out.subtrees.push(child);
                c = self.dom.next_sibling(child);
            }
        } else {
            self.out.subtrees.push(id);
        }
    }
}
