//! CSS selectors over pageon-dom: Stylo's parser and pseudo-classes, `selectors`' matching.

use std::cell::RefCell;
use std::ptr::NonNull;

use pageon_dom::{Dom, Edge, NodeData, NodeId};
use selectors::attr::{AttrSelectorOperation, CaseSensitivity, NamespaceConstraint};
use selectors::matching::{
    ElementSelectorFlags, MatchingContext, MatchingForInvalidation, MatchingMode,
    NeedsSelectorFlags, QuirksMode, SelectorCaches,
};
use selectors::parser::{Combinator, Component};
use selectors::{OpaqueElement, SelectorList};
use style::selector_parser::{NonTSPseudoClass, PseudoElement, SelectorImpl, SelectorParser};
use style::stylesheets::UrlExtraData;
use style::values::AtomString;
use style::{LocalName, Namespace};

use crate::cv::{Error, R};

/// State the pseudo-classes read.
#[derive(Debug, Clone, Copy)]
pub struct Ctx<'a> {
    /// The focused element.
    pub focused: Option<NodeId>,
    /// Open modal dialogs.
    pub modals: &'a [NodeId],
}

#[derive(Clone, Copy)]
struct El<'a> {
    dom: &'a Dom,
    id: NodeId,
    cx: Ctx<'a>,
}

impl std::fmt::Debug for El<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "El({:?})", self.id)
    }
}

impl<'a> El<'a> {
    fn at(&self, id: NodeId) -> Self {
        Self {
            dom: self.dom,
            id,
            cx: self.cx,
        }
    }

    fn node(&self) -> Option<&'a pageon_dom::Node> {
        self.dom.get(self.id)
    }

    fn is_element(dom: &Dom, id: NodeId) -> bool {
        dom.get(id)
            .is_some_and(|n| matches!(n.data, NodeData::Element { .. }))
    }

    fn attr(&self, name: &str) -> Option<&'a str> {
        self.node()?.attr(name)
    }

    fn is(&self, local: &str) -> bool {
        self.node().is_some_and(|n| n.is_html(local))
    }

    fn checked(&self) -> bool {
        (self.is("input")
            && self.attr("type").is_some_and(|t| {
                t.eq_ignore_ascii_case("checkbox") || t.eq_ignore_ascii_case("radio")
            })
            && self.attr("checked").is_some())
            || (self.is("option") && self.attr("selected").is_some())
    }

    fn disabled(&self) -> bool {
        if pageon_dom::forms::is_form_associated(self.dom, self.id) {
            return pageon_dom::forms::disabled(self.dom, self.id);
        }
        let form = [
            "button", "input", "select", "textarea", "optgroup", "option", "fieldset",
        ]
        .iter()
        .any(|t| self.is(t));
        form && (self.attr("disabled").is_some()
            || std::iter::successors(self.dom.parent(self.id), |&p| self.dom.parent(p)).any(|p| {
                self.dom
                    .get(p)
                    .is_some_and(|n| n.is_html("fieldset") && n.attr("disabled").is_some())
            }))
    }
}

impl selectors::Element for El<'_> {
    type Impl = SelectorImpl;

    fn opaque(&self) -> OpaqueElement {
        opaque(self.id)
    }

    fn parent_element(&self) -> Option<Self> {
        self.dom
            .parent(self.id)
            .filter(|&p| Self::is_element(self.dom, p))
            .map(|p| self.at(p))
    }

    fn parent_node_is_shadow_root(&self) -> bool {
        false
    }

    fn containing_shadow_host(&self) -> Option<Self> {
        None
    }

    fn is_pseudo_element(&self) -> bool {
        false
    }

    fn prev_sibling_element(&self) -> Option<Self> {
        std::iter::successors(self.dom.prev_sibling(self.id), |&s| {
            self.dom.prev_sibling(s)
        })
        .find(|&s| Self::is_element(self.dom, s))
        .map(|s| self.at(s))
    }

    fn next_sibling_element(&self) -> Option<Self> {
        std::iter::successors(self.dom.next_sibling(self.id), |&s| {
            self.dom.next_sibling(s)
        })
        .find(|&s| Self::is_element(self.dom, s))
        .map(|s| self.at(s))
    }

    fn first_element_child(&self) -> Option<Self> {
        self.dom
            .children(self.id)
            .find(|&c| Self::is_element(self.dom, c))
            .map(|c| self.at(c))
    }

    fn is_html_element_in_html_document(&self) -> bool {
        self.node()
            .is_some_and(|n| n.namespace() == Some(pageon_dom::Namespace::Html))
    }

    fn has_local_name(&self, local_name: &html5ever::LocalName) -> bool {
        match self.node().map(|n| &n.data) {
            Some(NodeData::Element { name, .. }) => name.local == *local_name,
            _ => false,
        }
    }

    fn has_namespace(&self, ns: &html5ever::Namespace) -> bool {
        match self.node().map(|n| &n.data) {
            Some(NodeData::Element { name, .. }) => name.ns == *ns,
            _ => false,
        }
    }

    fn is_same_type(&self, other: &Self) -> bool {
        match (self.node().map(|n| &n.data), other.node().map(|n| &n.data)) {
            (Some(NodeData::Element { name: a, .. }), Some(NodeData::Element { name: b, .. })) => {
                a.local == b.local && a.ns == b.ns
            }
            _ => false,
        }
    }

    fn attr_matches(
        &self,
        ns: &NamespaceConstraint<&Namespace>,
        local_name: &LocalName,
        operation: &AttrSelectorOperation<&AtomString>,
    ) -> bool {
        let Some(n) = self.node() else { return false };
        n.attrs().iter().any(|a| {
            let q = a.qual_name();
            q.local == local_name.0
                && match ns {
                    NamespaceConstraint::Any => true,
                    NamespaceConstraint::Specific(ns) => q.ns == ns.0,
                }
                && operation.eval_str(&a.value)
        })
    }

    fn match_non_ts_pseudo_class(
        &self,
        pc: &NonTSPseudoClass,
        _: &mut MatchingContext<'_, Self::Impl>,
    ) -> bool {
        match pc {
            NonTSPseudoClass::Checked => self.checked(),
            NonTSPseudoClass::Disabled => self.disabled(),
            NonTSPseudoClass::Enabled => {
                [
                    "button", "input", "select", "textarea", "optgroup", "option", "fieldset",
                ]
                .iter()
                .any(|t| self.is(t))
                    && !self.disabled()
            }
            NonTSPseudoClass::AnyLink | NonTSPseudoClass::Link => {
                (self.is("a") || self.is("area")) && self.attr("href").is_some()
            }
            NonTSPseudoClass::Focus | NonTSPseudoClass::FocusVisible => {
                self.cx.focused == Some(self.id)
            }
            NonTSPseudoClass::FocusWithin => self
                .cx
                .focused
                .is_some_and(|f| self.dom.is_inclusive_ancestor(self.id, f)),
            NonTSPseudoClass::Required => {
                (self.is("input") || self.is("select") || self.is("textarea"))
                    && self.attr("required").is_some()
            }
            NonTSPseudoClass::Optional => {
                (self.is("input") || self.is("select") || self.is("textarea"))
                    && self.attr("required").is_none()
            }
            NonTSPseudoClass::Valid | NonTSPseudoClass::Invalid => {
                use pageon_dom::forms;
                let invalid = if self.is("form") || self.is("fieldset") {
                    Some(forms::has_invalid(self.dom, self.id))
                } else {
                    (!forms::barred(self.dom, self.id))
                        .then(|| !forms::validity(self.dom, self.id).valid())
                };
                invalid.is_some_and(|i| i == matches!(pc, NonTSPseudoClass::Invalid))
            }
            NonTSPseudoClass::UserInvalid => pageon_dom::forms::user_invalid(self.dom, self.id),
            NonTSPseudoClass::UserValid => {
                use pageon_dom::forms;
                self.dom.control(self.id).is_some_and(|c| c.user_validity)
                    && !forms::barred(self.dom, self.id)
                    && forms::validity(self.dom, self.id).valid()
            }
            NonTSPseudoClass::CustomState(state) => {
                let name = state.0.to_string();
                self.dom
                    .internals(self.id)
                    .is_some_and(|i| i.states.contains(&name))
            }
            NonTSPseudoClass::ReadOnly => {
                !(self.is("input") || self.is("textarea")) || self.attr("readonly").is_some()
            }
            NonTSPseudoClass::ReadWrite => {
                (self.is("input") || self.is("textarea")) && self.attr("readonly").is_none()
            }
            NonTSPseudoClass::PlaceholderShown => {
                self.attr("placeholder").is_some() && self.attr("value").is_none_or(str::is_empty)
            }
            NonTSPseudoClass::Modal => self.cx.modals.contains(&self.id),
            NonTSPseudoClass::PopoverOpen => self.dom.popover_open(self.id),
            NonTSPseudoClass::Open => {
                (self.is("details") || self.is("dialog")) && self.attr("open").is_some()
            }
            NonTSPseudoClass::Defined => true,
            _ => false,
        }
    }

    fn match_pseudo_element(
        &self,
        _: &PseudoElement,
        _: &mut MatchingContext<'_, Self::Impl>,
    ) -> bool {
        false
    }

    fn apply_selector_flags(&self, _: ElementSelectorFlags) {}

    fn is_link(&self) -> bool {
        (self.is("a") || self.is("area")) && self.attr("href").is_some()
    }

    fn is_html_slot_element(&self) -> bool {
        false
    }

    fn has_id(&self, id: &style::values::AtomIdent, cs: CaseSensitivity) -> bool {
        self.attr("id")
            .is_some_and(|v| cs.eq(v.as_bytes(), id.0.as_bytes()))
    }

    fn has_class(&self, name: &style::values::AtomIdent, cs: CaseSensitivity) -> bool {
        self.attr("class").is_some_and(|c| {
            c.split_ascii_whitespace()
                .any(|v| cs.eq(v.as_bytes(), name.0.as_bytes()))
        })
    }

    fn imported_part(&self, _: &style::values::AtomIdent) -> Option<style::values::AtomIdent> {
        None
    }

    fn is_part(&self, _: &style::values::AtomIdent) -> bool {
        false
    }

    fn is_empty(&self) -> bool {
        self.dom
            .children(self.id)
            .all(|c| match self.dom.get(c).map(|n| &n.data) {
                Some(NodeData::Element { .. }) => false,
                Some(NodeData::Text(t)) => t.is_empty(),
                _ => true,
            })
    }

    fn is_root(&self) -> bool {
        self.dom.parent(self.id).is_some_and(|p| {
            self.dom
                .get(p)
                .is_some_and(|n| matches!(n.data, NodeData::Document))
        })
    }

    fn has_custom_state(&self, _: &style::values::AtomIdent) -> bool {
        false
    }

    fn add_element_unique_hashes(&self, _: &mut selectors::bloom::BloomFilter) -> bool {
        false
    }
}

/// A parsed selector list.
#[derive(Clone)]
pub struct Selectors(SelectorList<SelectorImpl>);

/// Most parsed selector lists kept for the next call with the same text.
const KEPT: usize = 256;
/// Longest text kept.
const KEPT_LEN: usize = 1024;

thread_local! {
    /// Parsed lists by text. What a selector means does not depend on the page.
    static PARSED: RefCell<foldhash::HashMap<Box<str>, Selectors>> = RefCell::default();
    static ABOUT_BLANK: Option<UrlExtraData> =
        url::Url::parse("about:blank").ok().map(UrlExtraData::from);
}

/// Parses a selector list; invalid input is a `SyntaxError`.
pub fn parse(selector: &str) -> R<Selectors> {
    if let Some(kept) = PARSED.with_borrow(|p| p.get(selector).cloned()) {
        return Ok(kept);
    }
    pageon_style::prefs();
    let parsed = ABOUT_BLANK
        .with(|url| SelectorParser::parse_author_origin_no_namespace(selector, url.as_ref()?).ok())
        .map(Selectors)
        .ok_or_else(|| {
            Error::dom(
                "SyntaxError",
                format!("'{selector}' is not a valid selector."),
            )
        })?;
    if selector.len() <= KEPT_LEN {
        PARSED.with_borrow_mut(|p| {
            if p.len() >= KEPT {
                p.clear();
            }
            p.insert(selector.into(), parsed.clone());
        });
    }
    Ok(parsed)
}

/// Where a query looks.
enum Start {
    /// At every element below a node.
    Below(NodeId),
    /// At these elements.
    These(Vec<NodeId>),
}

impl Selectors {
    /// Runs `f` with the one matching context of a query. `:scope` is `scope`, or the root
    /// element when that is not an element.
    fn matching<T>(
        &self,
        dom: &Dom,
        scope: NodeId,
        f: impl FnOnce(&mut MatchingContext<'_, SelectorImpl>) -> T,
    ) -> T {
        let mut caches = SelectorCaches::default();
        let mut mc = MatchingContext::new(
            MatchingMode::Normal,
            None,
            &mut caches,
            match dom.quirks_mode {
                pageon_dom::QuirksMode::Quirks => QuirksMode::Quirks,
                pageon_dom::QuirksMode::LimitedQuirks => QuirksMode::LimitedQuirks,
                pageon_dom::QuirksMode::NoQuirks => QuirksMode::NoQuirks,
            },
            NeedsSelectorFlags::No,
            MatchingForInvalidation::No,
        );
        mc.scope_element = El::is_element(dom, scope).then(|| opaque(scope));
        f(&mut mc)
    }

    /// Whether element `id` matches; `:scope` is `scope`.
    pub fn matches(&self, dom: &Dom, id: NodeId, scope: NodeId, cx: Ctx<'_>) -> bool {
        El::is_element(dom, id)
            && self.matching(dom, scope, |mc| {
                selectors::matching::matches_selector_list(&self.0, El { dom, id, cx }, mc)
            })
    }

    /// The nearest of `id` and its ancestors that matches; `:scope` is `id`.
    pub fn closest(&self, dom: &Dom, id: NodeId, cx: Ctx<'_>) -> Option<NodeId> {
        self.matching(dom, id, |mc| {
            std::iter::successors(Some(id), |&n| dom.parent(n))
                .filter(|&n| El::is_element(dom, n))
                .find(|&id| {
                    selectors::matching::matches_selector_list(&self.0, El { dom, id, cx }, mc)
                })
        })
    }

    /// Matching descendants of `root` in tree order (`first`: stop at the first).
    pub fn query(&self, dom: &Dom, root: NodeId, cx: Ctx<'_>, first: bool) -> Vec<NodeId> {
        let mut out = Vec::new();
        self.matching(dom, root, |mc| {
            // Whether the query goes on after `id`.
            let mut look = |id: NodeId| {
                if El::is_element(dom, id)
                    && selectors::matching::matches_selector_list(&self.0, El { dom, id, cx }, mc)
                {
                    out.push(id);
                }
                !first || out.is_empty()
            };
            match self.start(dom, root) {
                Start::These(ids) => {
                    let _ = ids.into_iter().all(look);
                }
                Start::Below(from) => {
                    let _ = dom.traverse(from).all(|e| match e {
                        Edge::Enter(id) if id != from => look(id),
                        _ => true,
                    });
                }
            }
        });
        out
    }

    /// An id in the selector says where matches can be: on the elements that carry it, or
    /// below the one that does. Not in quirks mode, where ids ignore case.
    fn start(&self, dom: &Dom, root: NodeId) -> Start {
        let everywhere = Start::Below(root);
        let [selector] = self.0.slice() else {
            return everywhere;
        };
        if dom.quirks_mode == pageon_dom::QuirksMode::Quirks {
            return everywhere;
        }
        let mut compound = selector.iter();
        let mut subject = true;
        loop {
            let mut id = None;
            for c in &mut compound {
                if let Component::ID(v) = c {
                    id = Some(v);
                }
            }
            if let Some(id) = id {
                if subject {
                    return dom.all_by_id(root, &id.0).map_or(everywhere, Start::These);
                }
                // The element may be outside `root`: a selector is matched against the tree.
                let Some(top) = std::iter::once(root).chain(dom.ancestors(root)).last() else {
                    return everywhere;
                };
                return match dom.all_by_id(top, &id.0).as_deref() {
                    _ if dom.get(top).and_then(|n| n.attr("id")) == Some(&*id.0) => everywhere,
                    Some([]) => Start::These(Vec::new()),
                    Some(&[one]) if dom.is_inclusive_ancestor(one, root) => everywhere,
                    Some(&[one]) if dom.is_inclusive_ancestor(root, one) => Start::Below(one),
                    Some([_]) => Start::These(Vec::new()),
                    _ => everywhere,
                };
            }
            match compound.next_sequence() {
                Some(Combinator::Child | Combinator::Descendant) => subject = false,
                _ => return everywhere,
            }
        }
    }
}

fn opaque(id: NodeId) -> OpaqueElement {
    let key = ((id.index() as usize) << 1 | 1).max(1);
    NonNull::new(std::ptr::without_provenance_mut::<()>(key)).map_or_else(
        || OpaqueElement::from_ptr(NonNull::<()>::dangling()),
        OpaqueElement::from_ptr,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use pageon_dom::{ParseOptions, parse_document};

    const NONE: Ctx<'static> = Ctx {
        focused: None,
        modals: &[],
    };

    /// A query answers as asking each descendant does, wherever it starts.
    #[test]
    fn queries_equal_asking_every_element() {
        let body = "<div id=a class='x Y'><p id=b class=x><i id=d></i><i class=y></i></p>\
             <p id=dup><b id=c>1</b></p></div><ul id=e><li class=x><li id=dup class=Y><b>2</b></ul>";
        for doctype in ["<!doctype html>", ""] {
            let dom = parse_document(&format!("{doctype}{body}"), ParseOptions::default());
            let all: Vec<NodeId> = (0..dom.index_bound())
                .filter_map(|i| dom.node_at(i))
                .collect();
            for selector in [
                "#a",
                "#A",
                "#dup",
                "#none",
                "p#dup",
                "#a .x",
                "#a > p > i",
                "#dup b",
                "#none b",
                "#b ~ p b",
                "#b + #dup b",
                "#a, #e",
                ".x",
                ".X",
                ".y",
                "li.y b",
                "b, i, p",
                ":scope > p",
                ":scope .x",
                ":scope",
                "#a :scope i",
                "p:not(#b)",
                ":is(#a, #e) b",
                "li:nth-child(2)",
                "[id]",
                "*",
                "#e > :first-child",
                "html #a b",
            ] {
                let s = parse(selector).unwrap_or_else(|_| panic!("{selector}"));
                for &root in &all {
                    let each: Vec<NodeId> = dom
                        .traverse(root)
                        .filter_map(|e| match e {
                            Edge::Enter(n) if n != root && s.matches(&dom, n, root, NONE) => {
                                Some(n)
                            }
                            _ => None,
                        })
                        .collect();
                    assert_eq!(
                        s.query(&dom, root, NONE, false),
                        each,
                        "{selector} {root:?}"
                    );
                    assert_eq!(
                        s.query(&dom, root, NONE, true),
                        each.first().copied().into_iter().collect::<Vec<_>>(),
                        "{selector} first"
                    );
                }
            }
        }
    }

    #[test]
    fn kept_selectors_are_bounded() {
        for i in 0..1000 {
            assert!(parse(&format!(".c{i}")).is_ok());
        }
        assert!(parse(&format!(".{}", "x".repeat(2000))).is_ok());
        PARSED.with_borrow(|p| {
            assert!(p.len() <= KEPT);
            assert!(p.keys().all(|k| k.len() <= KEPT_LEN));
        });
    }
}
