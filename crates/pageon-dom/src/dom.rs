//! The arena: nodes addressed by generational handles that never alias.

use std::fmt;

use html5ever::QualName;

/// A handle to a node. It resolves only while its node exists; after removal it never
/// resolves again, not even when the storage is reused.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId {
    index: u32,
    generation: u32,
}

impl NodeId {
    /// A handle from its parts, e.g. as stored by a script binding. It is checked like any other
    /// handle: [`Dom::get`] returns `None` unless the slot still holds that generation.
    pub fn from_parts(index: u32, generation: u32) -> Self {
        Self { index, generation }
    }

    /// The slot index (stable while the node lives; reused after removal).
    pub fn index(self) -> u32 {
        self.index
    }

    /// The slot generation.
    pub fn generation(self) -> u32 {
        self.generation
    }
}

impl fmt::Debug for NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{}v{}", self.index, self.generation)
    }
}

/// XML namespaces an element or attribute can be in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Namespace {
    /// HTML.
    Html,
    /// SVG.
    Svg,
    /// MathML.
    MathMl,
    /// XLink.
    Xlink,
    /// XML.
    Xml,
    /// XMLNS.
    Xmlns,
    /// No namespace.
    None,
}

impl Namespace {
    pub(crate) fn of(ns: &html5ever::Namespace) -> Self {
        match &**ns {
            "http://www.w3.org/1999/xhtml" => Self::Html,
            "http://www.w3.org/2000/svg" => Self::Svg,
            "http://www.w3.org/1998/Math/MathML" => Self::MathMl,
            "http://www.w3.org/1999/xlink" => Self::Xlink,
            "http://www.w3.org/XML/1998/namespace" => Self::Xml,
            "http://www.w3.org/2000/xmlns/" => Self::Xmlns,
            _ => Self::None,
        }
    }
}

/// The document's compatibility mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuirksMode {
    /// Standards mode.
    NoQuirks,
    /// Almost-standards mode.
    LimitedQuirks,
    /// Quirks mode.
    Quirks,
}

/// An attribute of an element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attribute {
    pub(crate) name: QualName,
    /// The value.
    pub value: String,
}

impl Attribute {
    /// A new attribute with no namespace.
    pub fn new(local: &str, value: impl Into<String>) -> Self {
        Self {
            name: QualName::new(None, html5ever::ns!(), local.into()),
            value: value.into(),
        }
    }

    /// A new attribute with a qualified name.
    pub fn named(name: QualName, value: impl Into<String>) -> Self {
        Self {
            name,
            value: value.into(),
        }
    }

    /// The local name.
    pub fn local_name(&self) -> &str {
        &self.name.local
    }

    /// The namespace.
    pub fn namespace(&self) -> Namespace {
        Namespace::of(&self.name.ns)
    }

    /// The parser's qualified name (for engine crates).
    #[doc(hidden)]
    pub fn qual_name(&self) -> &QualName {
        &self.name
    }

    /// The qualified name as written (`xlink:href`).
    pub fn qualified_name(&self) -> String {
        match &self.name.prefix {
            Some(p) => format!("{p}:{}", self.name.local),
            None => self.name.local.to_string(),
        }
    }
}

/// What a node is.
#[derive(Debug, Clone)]
pub enum NodeData {
    /// The document.
    Document,
    /// A document fragment (template contents, fragment parsing).
    DocumentFragment,
    /// A shadow root: a fragment attached to `host` (it has no parent).
    ShadowRoot {
        /// The element it is attached to.
        host: NodeId,
        /// Open or closed.
        mode: crate::ShadowMode,
        /// `delegatesFocus`.
        delegates_focus: bool,
        /// `clonable`.
        clonable: bool,
        /// `serializable`.
        serializable: bool,
        /// `slotAssignment`.
        slot_assignment: crate::SlotAssignment,
    },
    /// `<!DOCTYPE …>`.
    Doctype {
        /// Name.
        name: String,
        /// Public id.
        public_id: String,
        /// System id.
        system_id: String,
    },
    /// An element.
    Element {
        /// Qualified name.
        name: QualName,
        /// Attributes in source order.
        attrs: Vec<Attribute>,
        /// For `<template>`: the contents fragment.
        template_contents: Option<NodeId>,
        /// MathML `annotation-xml` integration point (parser bookkeeping).
        mathml_annotation_xml_integration_point: bool,
    },
    /// Text.
    Text(String),
    /// A comment.
    Comment(String),
    /// A processing instruction.
    ProcessingInstruction {
        /// Target.
        target: String,
        /// Data.
        data: String,
    },
}

/// A node and its tree links.
#[derive(Debug, Clone)]
pub struct Node {
    pub(crate) parent: Option<NodeId>,
    pub(crate) first_child: Option<NodeId>,
    pub(crate) last_child: Option<NodeId>,
    pub(crate) prev_sibling: Option<NodeId>,
    pub(crate) next_sibling: Option<NodeId>,
    /// What the node is.
    pub data: NodeData,
}

impl Node {
    /// The element's local name, if this is an element.
    pub fn local_name(&self) -> Option<&str> {
        match &self.data {
            NodeData::Element { name, .. } => Some(&name.local),
            _ => None,
        }
    }

    /// The element's namespace, if this is an element.
    pub fn namespace(&self) -> Option<Namespace> {
        match &self.data {
            NodeData::Element { name, .. } => Some(Namespace::of(&name.ns)),
            _ => None,
        }
    }

    /// The URL of the element's namespace, of any namespace (empty: none).
    pub fn namespace_url(&self) -> &str {
        match &self.data {
            NodeData::Element { name, .. } => &name.ns,
            _ => "",
        }
    }

    /// An attribute value by local name (no namespace).
    pub fn attr(&self, local: &str) -> Option<&str> {
        match &self.data {
            NodeData::Element { attrs, .. } => attrs
                .iter()
                .find(|a| a.name.ns.is_empty() && &*a.name.local == local)
                .map(|a| a.value.as_str()),
            _ => None,
        }
    }

    /// An attribute value by namespace (empty: none) and local name.
    pub fn attr_ns(&self, ns: &str, local: &str) -> Option<&str> {
        self.attrs()
            .iter()
            .find(|a| *a.name.ns == *ns && *a.name.local == *local)
            .map(|a| a.value.as_str())
    }

    /// The attributes (empty for non-elements).
    pub fn attrs(&self) -> &[Attribute] {
        match &self.data {
            NodeData::Element { attrs, .. } => attrs,
            _ => &[],
        }
    }

    /// The address of a hyperlink: `href` of an HTML `<a>` or `<area>`, or of an SVG `<a>`
    /// (`xlink:href` too).
    pub fn link(&self) -> Option<&str> {
        match self.namespace()? {
            Namespace::Html if self.is_html("a") || self.is_html("area") => self.attr("href"),
            Namespace::Svg if self.local_name() == Some("a") => self
                .attr("href")
                .or_else(|| self.attr_ns("http://www.w3.org/1999/xlink", "href")),
            _ => None,
        }
    }

    /// Whether this is an HTML element with the given local name.
    pub fn is_html(&self, local: &str) -> bool {
        matches!(&self.data, NodeData::Element { name, .. }
            if &*name.local == local && name.ns == html5ever::ns!(html))
    }
}

#[derive(Debug, Clone)]
struct Slot {
    generation: u32,
    node: Option<Node>,
}

/// Errors of tree mutations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DomError {
    /// A handle no longer resolves.
    Gone(NodeId),
    /// The operation would make a node its own ancestor.
    Cycle,
    /// The reference node is not a child of the given parent.
    NotAChild,
}

impl fmt::Display for DomError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Gone(id) => write!(f, "node {id:?} no longer exists; re-read the tree"),
            Self::Cycle => f.write_str("a node cannot be inserted into its own subtree"),
            Self::NotAChild => f.write_str("the reference node is not a child of the parent"),
        }
    }
}

impl std::error::Error for DomError {}

/// The arena DOM.
#[derive(Debug, Clone)]
pub struct Dom {
    slots: Vec<Slot>,
    free: Vec<u32>,
    root: NodeId,
    /// Document mode.
    pub quirks_mode: QuirksMode,
    controls: foldhash::HashMap<NodeId, ControlState>,
    /// Whether changes are logged (while a `MutationObserver` exists).
    pub(crate) observing: bool,
    /// Changes HTML acts on whether or not anything observes the document.
    notices: Vec<Notice>,
    pub(crate) mutations: Vec<Mutation>,
    /// Hosts and their shadow roots.
    pub(crate) shadow: foldhash::HashMap<NodeId, NodeId>,
    /// In a composed tree: each shadow-tree node's original shadow root.
    pub(crate) scopes: foldhash::HashMap<NodeId, NodeId>,
    /// `ElementInternals` of custom elements (see [`crate::forms`]).
    pub(crate) internals: foldhash::HashMap<NodeId, crate::forms::Internals>,
    /// Adopted stylesheets of the document or a shadow root: CSS texts in order.
    pub(crate) adopted: foldhash::HashMap<NodeId, Vec<std::sync::Arc<str>>>,
    /// The rules of `<style>` elements a script changed through the CSSOM (`insertRule`),
    /// which layout applies instead of the element's text.
    pub(crate) cssom: foldhash::HashMap<NodeId, String>,
    /// Sheets named by `@import`, by URL (`None`: asked for, not here yet).
    pub(crate) imports: foldhash::HashMap<String, Option<String>>,
    /// Imports a sheet names that were not asked for yet.
    pub(crate) wanted_imports: std::cell::RefCell<Vec<String>>,
    /// The document was parsed with scripting on, so `<noscript>` content is not rendered.
    pub(crate) scripting: bool,
    /// The document's policy refuses its `<base>`: [`Dom::base_url`] is without it.
    pub base_refused: bool,
    /// Parsed scripts and links with an attribute given twice.
    pub(crate) doubled: Vec<NodeId>,
    /// The source line (1-based) of each parsed `<script>`'s start tag.
    pub(crate) script_lines: foldhash::HashMap<NodeId, u32>,
    /// The content types of XML documents scripts made ([`Dom::content_type`]).
    pub(crate) content_types: foldhash::HashMap<NodeId, String>,
    /// Live ranges and the selection (see [`crate::ranges`]).
    pub(crate) ranges: crate::ranges::Ranges,
    /// Mutable accesses so far (see [`Dom::changes`]).
    pub(crate) changes: u64,
    /// The radio groups by tree, as of a number of `changes`.
    pub(crate) radios: std::cell::RefCell<(u64, crate::forms::RadioGroups)>,
    /// Those of `changes` that only point elsewhere.
    pub(crate) pointings: u64,
    node_edits: u64,
    /// Open popovers, in the order they were shown.
    popovers: Vec<NodeId>,
    /// What script animations give elements.
    animated: foldhash::HashMap<NodeId, String>,
    /// Changes styles depend on, since the style system last took them.
    pub(crate) style_log: Vec<StyleChange>,
    /// Nodes created since the style system last took the changes (`None`: more than
    /// [`CREATED_MAX`], or a new document).
    created: Option<Vec<NodeId>>,
    pub(crate) pointing: crate::pointed::Pointing,
    /// Nodes by `id` and `name`.
    pub(crate) index: crate::index::Index,
}

/// Most created nodes listed between two takes; past it the style system looks at all.
const CREATED_MAX: usize = 1 << 16;

/// A change styles depend on, logged for the style system ([`Dom::take_style_changes`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StyleChange {
    /// An attribute of `element` was set or removed; its value before.
    Attribute {
        /// The element.
        element: NodeId,
        /// Local name.
        name: String,
        /// The value before (`None`: absent).
        old: Option<String>,
    },
    /// A child was added to or removed from `parent`.
    Children {
        /// The parent.
        parent: NodeId,
        /// The child (`None`: a text change, or all children at once).
        child: Option<NodeId>,
        /// The siblings on either side of the change, as it happened (`None`: not known, as
        /// when a shadow root replaces the host's children; `Some((None, None))`: a text
        /// change, which moves no element). Sibling and edge selectors restyle only these.
        around: Option<(Option<NodeId>, Option<NodeId>)>,
    },
    /// State selectors read changed (`:checked`, an open popover), or the node was changed
    /// through `Dom::get_mut`.
    State {
        /// The element.
        element: NodeId,
    },
    /// Another element is hovered, pressed, focused or the target.
    Pointed,
    /// Stylesheets may have changed: a `<style>` or `<link>` came, went or changed, a
    /// script changed a sheet through the CSSOM, or adopted sheets were set.
    Sheets,
    /// More changes than are kept: everything is restyled.
    All,
    /// The nodes created since the last take (last in the log [`Dom::take_style_changes`]
    /// returns; a node can be gone again).
    Created(Vec<NodeId>),
    /// More nodes were created than are listed: any node may be new.
    CreatedMany,
}

/// Most style changes kept; past it the log is [`StyleChange::All`].
const STYLE_LOG_MAX: usize = 4096;

/// A change HTML itself acts on once the call that made it is done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Notice {
    /// A `<script>` without a `src` got one.
    Source(NodeId),
    /// The `src` or `srcset` of an `<img>` was set (also to the same value) or removed.
    Image(NodeId),
    /// The `src` or `srcdoc` of an `<iframe>` was set (also to the same value), or its
    /// `srcdoc` removed.
    Frame(NodeId),
    /// A child left a `<select>` or `<optgroup>` (`added` is `None`), or a selected option
    /// came in.
    Options {
        /// The `<select>` or `<optgroup>`.
        parent: NodeId,
        /// The option that came in.
        added: Option<NodeId>,
    },
}

/// Where a log of changes begins (see [`Dom::watch`]).
#[derive(Debug)]
pub struct Watch(usize);

/// A change to the tree, logged for `MutationObserver` while [`Dom::set_observing`] is on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mutation {
    /// A child was added to or removed from `target`.
    ChildList {
        /// The parent.
        target: NodeId,
        /// Added child, if any.
        added: Option<NodeId>,
        /// Removed child, if any.
        removed: Option<NodeId>,
        /// The sibling before the change point.
        previous: Option<NodeId>,
        /// The sibling after the change point.
        next: Option<NodeId>,
    },
    /// An attribute of `target` was set or removed.
    Attribute {
        /// The element.
        target: NodeId,
        /// Local name.
        name: String,
        /// The value before.
        old: Option<String>,
    },
    /// A text or comment node's data changed.
    CharacterData {
        /// The node.
        target: NodeId,
        /// The data before.
        old: String,
    },
}

/// The state of a form control once it differs from its markup (set by script or input): the
/// current value, checkedness and selectedness. Attributes keep the defaults (`value`,
/// `checked`, `selected`), as in HTML.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ControlState {
    /// The current value (`input`, `textarea`).
    pub value: Option<String>,
    /// The current checkedness (checkboxes and radios).
    pub checked: Option<bool>,
    /// The current selectedness (`option`).
    pub selected: Option<bool>,
    /// Neither checked nor unchecked to the eye (a checkbox's `indeterminate`).
    pub indeterminate: bool,
    /// The selection in the value: start, end (UTF-16) and direction; `None` is a caret at
    /// the end.
    pub selection: Option<(u32, u32, crate::Direction)>,
    /// The value came from the vault: it is never copied or cut.
    pub from_vault: bool,
    /// The custom validity message (`setCustomValidity`); empty or `None`: no custom error.
    pub custom_error: Option<String>,
    /// The value was last changed by a user action (`tooLong`/`tooShort` apply only then).
    pub user_edited: bool,
    /// The value before the user's first edit since the last `change`; `None`: no such edit.
    pub before_edit: Option<String>,
    /// HTML's user validity: the user changed the control, or a submission was blocked
    /// (`:user-invalid`).
    pub user_validity: bool,
    /// The names of the files chosen (`<input type=file>`), as the view shows them.
    pub files: Vec<String>,
}

impl Default for Dom {
    fn default() -> Self {
        Self::new()
    }
}

impl Dom {
    /// An empty document.
    pub fn new() -> Self {
        let mut dom = Self {
            slots: Vec::new(),
            free: Vec::new(),
            root: NodeId {
                index: 0,
                generation: 0,
            },
            quirks_mode: QuirksMode::NoQuirks,
            controls: foldhash::HashMap::default(),
            observing: false,
            notices: Vec::new(),
            mutations: Vec::new(),
            style_log: vec![StyleChange::All],
            created: None,
            changes: 0,
            radios: std::cell::RefCell::default(),
            pointings: 0,
            node_edits: 0,
            shadow: foldhash::HashMap::default(),
            scopes: foldhash::HashMap::default(),
            content_types: foldhash::HashMap::default(),
            internals: foldhash::HashMap::default(),
            adopted: foldhash::HashMap::default(),
            cssom: foldhash::HashMap::default(),
            imports: foldhash::HashMap::default(),
            wanted_imports: std::cell::RefCell::default(),
            scripting: false,
            base_refused: false,
            doubled: Vec::new(),
            script_lines: foldhash::HashMap::default(),
            ranges: crate::ranges::Ranges::default(),
            popovers: Vec::new(),
            animated: foldhash::HashMap::default(),
            pointing: [None; 4],
            index: crate::index::Index::default(),
        };
        dom.root = dom.create(NodeData::Document);
        dom
    }

    /// A form control's state, if it differs from its markup.
    pub fn control(&self, id: NodeId) -> Option<&ControlState> {
        self.get(id)?;
        self.controls.get(&id)
    }

    /// A form control's state, for changes.
    pub fn control_mut(&mut self, id: NodeId) -> &mut ControlState {
        self.changes += 1;
        self.log_style(StyleChange::State { element: id });
        self.controls.entry(id).or_default()
    }

    /// The open popovers that are still in the document, in the order they were shown.
    pub fn open_popovers(&self) -> Vec<NodeId> {
        let root = self.root;
        self.popovers
            .iter()
            .copied()
            .filter(|&p| self.get(p).is_some() && self.is_inclusive_ancestor(root, p))
            .collect()
    }

    /// Whether `id` is an open popover.
    pub fn popover_open(&self, id: NodeId) -> bool {
        self.popovers.contains(&id) && self.is_inclusive_ancestor(self.root, id)
    }

    /// Opens (at the top) or closes a popover.
    pub fn set_popover_open(&mut self, id: NodeId, open: bool) {
        self.changes += 1;
        self.log_style(StyleChange::State { element: id });
        self.popovers
            .retain(|&p| p != id && self.slots.len() > p.index as usize);
        if open {
            self.popovers.push(id);
        }
    }

    /// The declarations that script animations give an element: above its own style, below
    /// `!important`.
    pub fn animated(&self, id: NodeId) -> Option<&str> {
        self.animated.get(&id).map(String::as_str)
    }

    /// Sets what [`Self::animated`] gives (`""`: nothing).
    pub fn set_animated(&mut self, id: NodeId, css: &str) {
        let Some(node) = self.get(id) else { return };
        // Styled again as after a change of the `style` attribute, which it did not have.
        let old = node.attr("style").map(str::to_string);
        self.log_style(StyleChange::Attribute {
            element: id,
            name: "style".into(),
            old,
        });
        if css.is_empty() {
            self.animated.remove(&id);
        } else {
            self.animated.insert(id, css.to_string());
        }
    }

    /// A counter that grows with every change to the tree or a control (every mutable
    /// access counts, so it may grow without a visible change, never the reverse).
    pub fn changes(&self) -> u64 {
        self.changes
    }

    /// [`Self::changes`] without those that only point elsewhere ([`Self::point`]).
    pub fn edits(&self) -> u64 {
        self.changes - self.pointings
    }

    /// Of [`Self::changes`], those to nodes: the tree, attributes and text, not controls.
    pub fn node_edits(&self) -> u64 {
        self.node_edits
    }

    /// The content type of an XML document a script made; `None` for HTML documents.
    pub fn content_type(&self, document: NodeId) -> Option<&str> {
        self.content_types.get(&document).map(String::as_str)
    }

    /// Creates a detached XML document.
    pub fn create_xml_document(&mut self, content_type: &str) -> NodeId {
        let id = self.create(NodeData::Document);
        self.content_types.insert(id, content_type.into());
        id
    }

    /// The document node.
    pub fn root(&self) -> NodeId {
        self.root
    }

    /// Creates a detached node.
    pub fn create(&mut self, data: NodeData) -> NodeId {
        let id = self.create_node(data);
        if let Some(created) = &mut self.created {
            if created.len() < CREATED_MAX {
                created.push(id);
            } else {
                self.created = None;
            }
        }
        id
    }

    fn create_node(&mut self, data: NodeData) -> NodeId {
        let node = Node {
            parent: None,
            first_child: None,
            last_child: None,
            prev_sibling: None,
            next_sibling: None,
            data,
        };
        let id = match self.free.pop() {
            Some(i) => {
                let slot = &mut self.slots[i as usize];
                slot.node = Some(node);
                NodeId {
                    index: i,
                    generation: slot.generation,
                }
            }
            None => {
                let index = u32::try_from(self.slots.len())
                    .unwrap_or_else(|_| panic!("more than 4 billion nodes"));
                self.slots.push(Slot {
                    generation: 0,
                    node: Some(node),
                });
                NodeId {
                    index,
                    generation: 0,
                }
            }
        };
        if let Some(node) = self.slots[id.index as usize].node.as_ref() {
            self.index.node(id, &node.data, true);
        }
        id
    }

    /// The node behind a handle, or `None` if it was removed.
    pub fn get(&self, id: NodeId) -> Option<&Node> {
        self.slots
            .get(id.index as usize)
            .filter(|s| s.generation == id.generation)
            .and_then(|s| s.node.as_ref())
    }

    /// One past the highest node index in use: node ids index below it.
    pub fn index_bound(&self) -> usize {
        self.slots.len()
    }

    /// The live node at an index, if any.
    pub fn node_at(&self, index: usize) -> Option<NodeId> {
        let s = self.slots.get(index)?;
        s.node.as_ref()?;
        Some(NodeId {
            index: u32::try_from(index).ok()?,
            generation: s.generation,
        })
    }

    /// Mutable access to a node (attributes change through [`Dom::set_attr`], which keeps the
    /// index).
    pub(crate) fn get_mut(&mut self, id: NodeId) -> Option<&mut Node> {
        // A caller may change anything: styles of the node are recomputed.
        self.log_style(StyleChange::State { element: id });
        self.raw_mut(id)
    }

    /// Mutable access for this crate's own changes (they log what they change).
    pub(crate) fn raw_mut(&mut self, id: NodeId) -> Option<&mut Node> {
        self.changes += 1;
        self.node_edits += 1;
        self.slots
            .get_mut(id.index as usize)
            .filter(|s| s.generation == id.generation)
            .and_then(|s| s.node.as_mut())
    }

    fn node(&self, id: NodeId) -> Result<&Node, DomError> {
        self.get(id).ok_or(DomError::Gone(id))
    }

    fn node_mut(&mut self, id: NodeId) -> Result<&mut Node, DomError> {
        self.raw_mut(id).ok_or(DomError::Gone(id))
    }

    /// Parent.
    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        self.get(id)?.parent
    }

    /// The ancestors of a node, nearest first (not the node itself).
    pub fn ancestors(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        std::iter::successors(self.parent(id), move |&p| self.parent(p))
    }

    /// First child.
    pub fn first_child(&self, id: NodeId) -> Option<NodeId> {
        self.get(id)?.first_child
    }

    /// Last child.
    pub fn last_child(&self, id: NodeId) -> Option<NodeId> {
        self.get(id)?.last_child
    }

    /// Next sibling.
    pub fn next_sibling(&self, id: NodeId) -> Option<NodeId> {
        self.get(id)?.next_sibling
    }

    /// Previous sibling.
    pub fn prev_sibling(&self, id: NodeId) -> Option<NodeId> {
        self.get(id)?.prev_sibling
    }

    /// Children in order.
    pub fn children(&self, id: NodeId) -> Children<'_> {
        Children {
            dom: self,
            next: self.first_child(id),
        }
    }

    /// Whether `a` is a host-including inclusive ancestor of `b`: an inclusive ancestor, or
    /// one of the host of the shadow tree `b` is in (and so on outwards). Inserting `a` under
    /// `b` would make a cycle in the flat tree.
    pub fn is_host_including_ancestor(&self, a: NodeId, b: NodeId) -> bool {
        // Text and comments hold nothing.
        if matches!(
            self.get(a).map(|n| &n.data),
            Some(NodeData::Text(_) | NodeData::Comment(_))
        ) {
            return a == b;
        }
        let mut cur = Some(b);
        while let Some(c) = cur {
            if c == a {
                return true;
            }
            cur = self.shadow_parent(c);
        }
        false
    }

    /// Whether `a` is `b` or an ancestor of `b`.
    pub fn is_inclusive_ancestor(&self, a: NodeId, b: NodeId) -> bool {
        let mut cur = Some(b);
        while let Some(c) = cur {
            if c == a {
                return true;
            }
            cur = self.parent(c);
        }
        false
    }

    /// Unlinks a node from its parent (keeps its subtree).
    pub fn detach(&mut self, id: NodeId) -> Result<(), DomError> {
        let (parent, prev, next) = {
            let n = self.node(id)?;
            (n.parent, n.prev_sibling, n.next_sibling)
        };
        let Some(parent) = parent else { return Ok(()) };
        self.point_away(id);
        self.ranges_before_remove(id, parent);
        self.log_style(StyleChange::Children {
            parent,
            child: Some(id),
            around: Some((prev, next)),
        });
        if self.holds_sheets(id) {
            self.log_style(StyleChange::Sheets);
        }
        if self.holds_options(parent) {
            self.options_moved(parent, None);
        }
        if self.observing {
            self.mutations.push(Mutation::ChildList {
                target: parent,
                added: None,
                removed: Some(id),
                previous: prev,
                next,
            });
        }
        match prev {
            Some(p) => self.node_mut(p)?.next_sibling = next,
            None => self.node_mut(parent)?.first_child = next,
        }
        match next {
            Some(n) => self.node_mut(n)?.prev_sibling = prev,
            None => self.node_mut(parent)?.last_child = prev,
        }
        let n = self.node_mut(id)?;
        n.parent = None;
        n.prev_sibling = None;
        n.next_sibling = None;
        Ok(())
    }

    /// Copies `node` (`deep`: with its subtree and template contents) of `from`, or of this
    /// document, into this document: detached, with the state of its controls. Uses no
    /// recursion, whatever the depth.
    ///
    /// ```
    /// use pageon_dom::{ParseOptions, parse_document};
    ///
    /// let mut dom = parse_document("<p id=a><b>x</b></p>", ParseOptions::default());
    /// let p = dom.find_by_id(dom.root(), "a").expect("there is one");
    /// let copy = dom.copy(None, p, true).expect("it exists");
    /// assert_eq!(dom.to_html(copy), "<p id=\"a\"><b>x</b></p>");
    /// assert_eq!(dom.parent(copy), None);
    /// ```
    pub fn copy(&mut self, from: Option<&Dom>, node: NodeId, deep: bool) -> Option<NodeId> {
        let pairs = self.graft(from, node, deep, false)?;
        pairs.first().map(|&(_, copy)| copy)
    }

    /// Moves `node`, which has no parent, out of `from` into this document, with its subtree,
    /// template contents, shadow trees and all that is known of them: the pairs of old and new
    /// nodes, `node` first. The old ones are gone.
    ///
    /// ```
    /// use pageon_dom::{ParseOptions, parse_document};
    ///
    /// let mut old = parse_document("<p id=a><b>x</b></p>", ParseOptions::default());
    /// let mut new = parse_document("", ParseOptions::default());
    /// let p = old.find_by_id(old.root(), "a").expect("there is one");
    /// old.detach(p).expect("it exists");
    /// let moved = new.take_from(&mut old, p);
    /// assert_eq!(new.to_html(moved[0].1), "<p id=\"a\"><b>x</b></p>");
    /// assert!(old.get(p).is_none());
    /// ```
    pub fn take_from(&mut self, from: &mut Dom, node: NodeId) -> Vec<(NodeId, NodeId)> {
        let Some(pairs) = self.graft(Some(from), node, true, true) else {
            return Vec::new();
        };
        for &(old, new) in &pairs {
            if let Some(mut i) = from.internals.remove(&old) {
                i.anchor = i
                    .anchor
                    .and_then(|a| pairs.iter().find(|p| p.0 == a).map(|p| p.1));
                self.internals.insert(new, i);
            }
            if let Some(a) = from.adopted.remove(&old) {
                self.adopted.insert(new, a);
            }
            if let Some(c) = from.cssom.remove(&old) {
                self.cssom.insert(new, c);
            }
            if let Some(l) = from.script_lines.remove(&old) {
                self.script_lines.insert(new, l);
            }
            from.controls.remove(&old);
            if let Some(root) = from.shadow.remove(&old) {
                let _ = from.remove(root);
            }
        }
        let _ = from.remove(node);
        pairs
    }

    /// Copies `node` as [`Dom::copy`] does, with the shadow trees when `shadows` says so: the
    /// pairs of originals and copies, `node` first.
    fn graft(
        &mut self,
        from: Option<&Dom>,
        node: NodeId,
        deep: bool,
        shadows: bool,
    ) -> Option<Vec<(NodeId, NodeId)>> {
        fn shallow(to: &mut Dom, from: Option<&Dom>, node: NodeId) -> Option<NodeId> {
            let src = from.unwrap_or(to);
            let mut data = src.get(node)?.data.clone();
            if let NodeData::Element {
                template_contents,
                mathml_annotation_xml_integration_point,
                ..
            } = &mut data
            {
                *template_contents = None;
                *mathml_annotation_xml_integration_point = false;
            }
            // A copy has no files, as the files stay with the field.
            let control = src.control(node).cloned().map(|c| ControlState {
                files: Vec::new(),
                ..c
            });
            let copy = to.create(data);
            if let Some(c) = control {
                *to.control_mut(copy) = c;
            }
            Some(copy)
        }
        let copy = shallow(self, from, node)?;
        let mut pairs = vec![(node, copy)];
        if !deep {
            return Some(pairs);
        }
        // Children are attached from the deepest parent up, so every parent is a root when it
        // gets them. Nobody can observe a copy that is being made.
        let observing = std::mem::take(&mut self.observing);
        let mut todo = vec![(node, copy)];
        let mut families: Vec<(NodeId, Vec<NodeId>)> = Vec::new();
        while let Some((of, copy)) = todo.pop() {
            let src = from.unwrap_or(self);
            let contents = match src.get(of).map(|n| &n.data) {
                Some(NodeData::Element {
                    template_contents, ..
                }) => *template_contents,
                _ => None,
            };
            let shadow = src.shadow_root(of).filter(|_| shadows);
            let children: Vec<NodeId> = src.children(of).collect();
            if let Some(t) = contents
                && let Some(c) = shallow(self, from, t)
            {
                if let Ok(n) = self.node_mut(copy)
                    && let NodeData::Element {
                        template_contents, ..
                    } = &mut n.data
                {
                    *template_contents = Some(c);
                }
                pairs.push((t, c));
                todo.push((t, c));
            }
            if let Some(r) = shadow
                && let Some(c) = shallow(self, from, r)
            {
                if let Ok(n) = self.node_mut(c)
                    && let NodeData::ShadowRoot { host, .. } = &mut n.data
                {
                    *host = copy;
                }
                self.shadow.insert(copy, c);
                pairs.push((r, c));
                todo.push((r, c));
            }
            let mut copies = Vec::with_capacity(children.len());
            for child in children {
                if let Some(c) = shallow(self, from, child) {
                    copies.push(c);
                    pairs.push((child, c));
                    todo.push((child, c));
                }
            }
            if !copies.is_empty() {
                families.push((copy, copies));
            }
        }
        for (parent, children) in families.into_iter().rev() {
            for c in children {
                let _ = self.append(parent, c);
            }
        }
        self.observing = observing;
        Some(pairs)
    }

    /// Appends `child` as the last child of `parent` (moving it if attached).
    pub fn append(&mut self, parent: NodeId, child: NodeId) -> Result<(), DomError> {
        self.node(parent)?;
        if self.is_host_including_ancestor(child, parent) {
            return Err(DomError::Cycle);
        }
        self.detach(child)?;
        let last = self.node(parent)?.last_child;
        {
            let c = self.node_mut(child)?;
            c.parent = Some(parent);
            c.prev_sibling = last;
        }
        match last {
            Some(l) => self.node_mut(l)?.next_sibling = Some(child),
            None => self.node_mut(parent)?.first_child = Some(child),
        }
        self.node_mut(parent)?.last_child = Some(child);
        self.ranges_after_insert(child);
        self.log_style(StyleChange::Children {
            parent,
            child: Some(child),
            around: Some((last, None)),
        });
        if self.holds_sheets(child) {
            self.log_style(StyleChange::Sheets);
        }
        if self.holds_options(parent) && self.is_chosen(child) {
            self.options_moved(parent, Some(child));
        }
        if self.observing {
            self.mutations.push(Mutation::ChildList {
                target: parent,
                added: Some(child),
                removed: None,
                previous: last,
                next: None,
            });
        }
        Ok(())
    }

    /// Inserts `child` before `reference` (a child of `parent`).
    pub fn insert_before(
        &mut self,
        parent: NodeId,
        child: NodeId,
        reference: NodeId,
    ) -> Result<(), DomError> {
        if self.node(reference)?.parent != Some(parent) {
            return Err(DomError::NotAChild);
        }
        if self.is_host_including_ancestor(child, parent) {
            return Err(DomError::Cycle);
        }
        if child == reference {
            return Ok(());
        }
        self.detach(child)?;
        let prev = self.node(reference)?.prev_sibling;
        {
            let c = self.node_mut(child)?;
            c.parent = Some(parent);
            c.prev_sibling = prev;
            c.next_sibling = Some(reference);
        }
        self.node_mut(reference)?.prev_sibling = Some(child);
        match prev {
            Some(p) => self.node_mut(p)?.next_sibling = Some(child),
            None => self.node_mut(parent)?.first_child = Some(child),
        }
        self.ranges_after_insert(child);
        self.log_style(StyleChange::Children {
            parent,
            child: Some(child),
            around: Some((prev, Some(reference))),
        });
        if self.holds_sheets(child) {
            self.log_style(StyleChange::Sheets);
        }
        if self.holds_options(parent) && self.is_chosen(child) {
            self.options_moved(parent, Some(child));
        }
        if self.observing {
            self.mutations.push(Mutation::ChildList {
                target: parent,
                added: Some(child),
                removed: None,
                previous: prev,
                next: Some(reference),
            });
        }
        Ok(())
    }

    /// Removes a node and its whole subtree; every handle into it stops resolving.
    pub fn remove(&mut self, id: NodeId) -> Result<(), DomError> {
        self.detach(id)?;
        let mut stack = vec![id];
        while let Some(n) = stack.pop() {
            let Some(slot) = self.slots.get_mut(n.index as usize) else {
                continue;
            };
            if slot.generation != n.generation {
                continue;
            }
            let Some(node) = slot.node.take() else {
                continue;
            };
            slot.generation = slot.generation.wrapping_add(1);
            self.free.push(n.index);
            self.index.node(n, &node.data, false);
            let mut c = node.first_child;
            while let Some(k) = c {
                stack.push(k);
                c = self.get(k).and_then(|x| x.next_sibling);
            }
            if let NodeData::Element {
                template_contents: Some(t),
                ..
            } = node.data
            {
                stack.push(t);
            }
        }
        self.ranges_after_free();
        Ok(())
    }

    /// Forgets what is noted beside the tree about nodes that [`Dom::remove`] freed.
    pub fn forget_gone(&mut self) {
        let slots = &self.slots;
        let here = |n: &NodeId| {
            let s = slots.get(n.index as usize);
            s.is_some_and(|s| s.generation == n.generation && s.node.is_some())
        };
        self.controls.retain(|n, _| here(n));
        self.animated.retain(|n, _| here(n));
        self.shadow.retain(|h, r| here(h) && here(r));
        self.scopes.retain(|n, _| here(n));
        self.internals.retain(|n, _| here(n));
        self.adopted.retain(|n, _| here(n));
        self.cssom.retain(|n, _| here(n));
        self.script_lines.retain(|n, _| here(n));
        self.content_types.retain(|n, _| here(n));
        self.doubled.retain(here);
    }

    /// Sets (or replaces) an attribute with no namespace.
    pub fn set_attr(&mut self, id: NodeId, local: &str, value: &str) -> Result<(), DomError> {
        self.set_attr_named(
            id,
            QualName::new(None, html5ever::ns!(), local.into()),
            value,
        )
    }

    /// Sets (or replaces) the attribute of the name's namespace and local name.
    pub fn set_attr_named(
        &mut self,
        id: NodeId,
        name: QualName,
        value: &str,
    ) -> Result<(), DomError> {
        let plain = name.ns.is_empty();
        let local = &*name.local.clone();
        let mut old = None;
        let mut element = false;
        if let NodeData::Element { attrs, .. } = &mut self.node_mut(id)?.data {
            element = true;
            match attrs
                .iter_mut()
                .find(|a| a.name.ns == name.ns && a.name.local == name.local)
            {
                Some(a) => old = Some(std::mem::replace(&mut a.value, value.to_string())),
                None => attrs.push(Attribute::named(name, value)),
            }
        }
        if element && plain {
            self.index.changed(id, local, old.as_deref(), Some(value));
        }
        if element && old.as_deref() != Some(value) && self.is_sheet(id) {
            self.log_style(StyleChange::Sheets);
        }
        if element && old.as_deref() != Some(value) {
            self.log_style(StyleChange::Attribute {
                element: id,
                name: local.to_string(),
                old: old.clone(),
            });
        }
        if plain
            && local == "src"
            && old.is_none()
            && self.get(id).is_some_and(|n| n.is_html("script"))
        {
            self.notices.push(Notice::Source(id));
        }
        if plain
            && matches!(local, "src" | "srcset")
            && self.get(id).is_some_and(|n| n.is_html("img"))
        {
            self.notices.push(Notice::Image(id));
        }
        if plain
            && matches!(local, "src" | "srcdoc")
            && self.get(id).is_some_and(|n| n.is_html("iframe"))
        {
            self.notices.push(Notice::Frame(id));
        }
        if self.observing && element {
            self.mutations.push(Mutation::Attribute {
                target: id,
                name: local.to_string(),
                old,
            });
        }
        Ok(())
    }

    /// Removes an attribute with no namespace.
    pub fn remove_attr(&mut self, id: NodeId, local: &str) -> Result<(), DomError> {
        self.remove_attr_ns(id, "", local)
    }

    /// Removes the attribute of a namespace and local name.
    pub fn remove_attr_ns(&mut self, id: NodeId, ns: &str, local: &str) -> Result<(), DomError> {
        let mut old = None;
        if let NodeData::Element { attrs, .. } = &mut self.node_mut(id)?.data
            && let Some(i) = attrs
                .iter()
                .position(|a| *a.name.ns == *ns && &*a.name.local == local)
        {
            old = Some(attrs.remove(i).value);
        }
        if ns.is_empty() {
            self.index.changed(id, local, old.as_deref(), None);
        }
        if old.is_some() && self.is_sheet(id) {
            self.log_style(StyleChange::Sheets);
        }
        if old.is_some() {
            self.log_style(StyleChange::Attribute {
                element: id,
                name: local.to_string(),
                old: old.clone(),
            });
        }
        if old.is_some()
            && ns.is_empty()
            && matches!(local, "src" | "srcset")
            && self.get(id).is_some_and(|n| n.is_html("img"))
        {
            self.notices.push(Notice::Image(id));
        }
        if old.is_some()
            && ns.is_empty()
            && local == "srcdoc"
            && self.get(id).is_some_and(|n| n.is_html("iframe"))
        {
            self.notices.push(Notice::Frame(id));
        }
        if self.observing && old.is_some() {
            self.mutations.push(Mutation::Attribute {
                target: id,
                name: local.to_string(),
                old,
            });
        }
        Ok(())
    }

    /// Replaces a text or comment node's data (DOM's replace data over the whole node).
    pub fn set_text(&mut self, id: NodeId, text: &str) -> Result<(), DomError> {
        let len = self.node_length(id);
        self.replace_data(id, 0, len, text)
    }

    /// Starts or stops logging changes (for `MutationObserver`); stopping drops the log.
    pub fn set_observing(&mut self, on: bool) {
        self.observing = on;
        if !on {
            self.mutations.clear();
        }
    }

    /// Logs every change from here to [`Dom::watched`], whether or not it is observed.
    pub fn watch(&mut self) -> Watch {
        self.observing = true;
        Watch(self.mutations.len())
    }

    /// The changes since [`Dom::watch`], which observers still get; `None` when somebody took
    /// them before. Whoever watched says again whether changes are observed.
    pub fn watched(&self, since: Watch) -> Option<Vec<Mutation>> {
        self.mutations.get(since.0..).map(<[Mutation]>::to_vec)
    }

    /// The data of a text or comment node.
    pub fn character_data(&self, id: NodeId) -> Option<&str> {
        match &self.get(id)?.data {
            NodeData::Text(t) | NodeData::Comment(t) => Some(t),
            _ => None,
        }
    }

    fn holds_options(&self, id: NodeId) -> bool {
        self.get(id)
            .is_some_and(|n| n.is_html("select") || n.is_html("optgroup"))
    }

    /// Whether an option is selected of itself: by script or a user, else by its attribute.
    pub fn is_chosen(&self, option: NodeId) -> bool {
        self.get(option).is_some_and(|n| {
            n.is_html("option")
                && self
                    .control(option)
                    .and_then(|c| c.selected)
                    .unwrap_or_else(|| n.attr("selected").is_some())
        })
    }

    /// Notes that an option left `parent` or, chosen, entered it. Of a run of the same kind the
    /// last one decides.
    fn options_moved(&mut self, parent: NodeId, added: Option<NodeId>) {
        if let Some(Notice::Options {
            parent: p,
            added: a,
        }) = self.notices.last_mut()
            && *p == parent
            && a.is_some() == added.is_some()
        {
            *a = added;
            return;
        }
        self.notices.push(Notice::Options { parent, added });
    }

    /// Adds a change HTML acts on.
    pub fn notice(&mut self, n: Notice) {
        self.notices.push(n);
    }

    /// The changes HTML acts on since the last call.
    pub fn take_notices(&mut self) -> Vec<Notice> {
        std::mem::take(&mut self.notices)
    }

    /// Whether changes were logged since the last [`Dom::take_mutations`].
    pub fn changed(&self) -> bool {
        !self.mutations.is_empty()
    }

    /// The changes logged since the last call.
    pub fn take_mutations(&mut self) -> Vec<Mutation> {
        std::mem::take(&mut self.mutations)
    }

    /// The changes styles depend on since the last call (a new document starts with
    /// [`StyleChange::All`]), ending with the nodes created since ([`StyleChange::Created`],
    /// absent when none was).
    pub fn take_style_changes(&mut self) -> Vec<StyleChange> {
        let mut log = std::mem::take(&mut self.style_log);
        match self.created.replace(Vec::new()) {
            Some(created) if created.is_empty() => {}
            Some(created) => log.push(StyleChange::Created(created)),
            None => log.push(StyleChange::CreatedMany),
        }
        log
    }

    /// Whether `id` is a `<style>` or `<link>`.
    fn is_sheet(&self, id: NodeId) -> bool {
        self.get(id)
            .is_some_and(|n| n.is_html("style") || n.is_html("link"))
    }

    /// Whether `id` is or holds a `<style>` or `<link>` (its changes may change stylesheets).
    pub(crate) fn holds_sheets(&self, id: NodeId) -> bool {
        if self.style_log.first() == Some(&StyleChange::All) {
            return false;
        }
        self.traverse(id).any(|e| match e {
            crate::Edge::Enter(n) => self
                .get(n)
                .is_some_and(|n| n.is_html("style") || n.is_html("link")),
            crate::Edge::Leave(_) => false,
        })
    }

    pub(crate) fn log_style(&mut self, c: StyleChange) {
        self.changes += 1;
        if self.style_log.first() == Some(&StyleChange::All) {
            return;
        }
        if self.style_log.len() >= STYLE_LOG_MAX {
            self.style_log.clear();
            self.style_log.push(StyleChange::All);
            return;
        }
        self.style_log.push(c);
    }

    /// Number of live nodes.
    pub fn len(&self) -> usize {
        self.slots.len() - self.free.len()
    }

    /// Whether only the document node exists.
    pub fn is_empty(&self) -> bool {
        self.len() <= 1
    }

    /// The document's `<head>`.
    pub fn head(&self) -> Option<NodeId> {
        let html = self
            .children(self.root())
            .find(|&c| self.get(c).is_some_and(|n| n.is_html("html")))?;
        self.children(html)
            .find(|&c| self.get(c).is_some_and(|n| n.is_html("head")))
    }

    /// Whether the markup gave the script or link `id` an attribute twice.
    pub fn has_duplicate_attributes(&self, id: NodeId) -> bool {
        self.doubled.contains(&id)
    }

    /// The document base URL: the first `<base href>` in the document's `<head>`, resolved
    /// against `document` (the document's URL), else `document` itself. A `data:` or
    /// `javascript:` base is ignored, as browsers do.
    pub fn base_url(&self, document: &url::Url) -> url::Url {
        let Some(head) = self.head().filter(|_| !self.base_refused) else {
            return document.clone();
        };
        self.traverse(head)
            .filter_map(|e| match e {
                Edge::Enter(id) => self.get(id),
                Edge::Leave(_) => None,
            })
            .find(|n| n.is_html("base") && n.attr("href").is_some())
            .and_then(|n| document.join(n.attr("href")?.trim()).ok())
            .filter(|u| !matches!(u.scheme(), "data" | "javascript"))
            .unwrap_or_else(|| document.clone())
    }

    /// Pre-order traversal of the subtree at `id` with enter/leave events (iterative).
    pub fn traverse(&self, id: NodeId) -> Traverse<'_> {
        Traverse {
            dom: self,
            root: id,
            next: self.get(id).map(|_| Edge::Enter(id)),
        }
    }
}

/// Iterator over a node's children.
pub struct Children<'a> {
    dom: &'a Dom,
    next: Option<NodeId>,
}

impl Iterator for Children<'_> {
    type Item = NodeId;

    fn next(&mut self) -> Option<NodeId> {
        let cur = self.next?;
        self.next = self.dom.next_sibling(cur);
        Some(cur)
    }
}

/// A traversal event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    /// Entering a node (pre-order).
    Enter(NodeId),
    /// Leaving a node, after its children.
    Leave(NodeId),
}

/// Pre-order traversal with enter/leave events and constant auxiliary space.
pub struct Traverse<'a> {
    dom: &'a Dom,
    root: NodeId,
    next: Option<Edge>,
}

impl Iterator for Traverse<'_> {
    type Item = Edge;

    fn next(&mut self) -> Option<Edge> {
        let edge = self.next?;
        self.next = match edge {
            Edge::Enter(id) => Some(
                self.dom
                    .first_child(id)
                    .map_or(Edge::Leave(id), Edge::Enter),
            ),
            // A subtree root can have both a parent and a following sibling.
            Edge::Leave(id) if id == self.root => None,
            Edge::Leave(id) => self
                .dom
                .next_sibling(id)
                .map(Edge::Enter)
                .or_else(|| self.dom.parent(id).map(Edge::Leave)),
        };
        Some(edge)
    }
}

#[cfg(test)]
mod style_log {
    use super::*;

    /// The style log is bounded: past its limit it is one entry, everything.
    #[test]
    fn the_style_log_is_bounded() {
        let mut dom = Dom::new();
        let _ = dom.take_style_changes();
        let root = dom.root();
        let el = dom.create(NodeData::Element {
            name: html5ever::QualName::new(
                None,
                html5ever::ns!(html),
                html5ever::local_name!("div"),
            ),
            attrs: Vec::new(),
            template_contents: None,
            mathml_annotation_xml_integration_point: false,
        });
        let _ = dom.append(root, el);
        for i in 0..10_000 {
            let _ = dom.set_attr(el, "data-i", &i.to_string());
        }
        assert_eq!(
            dom.take_style_changes(),
            vec![StyleChange::All, StyleChange::Created(vec![el])]
        );
        let _ = dom.set_attr(el, "class", "a");
        let last = dom.take_style_changes();
        assert_eq!(last.len(), 1, "{last:?}");
    }

    /// Created nodes come last in the log, listed up to a bound and then as "many".
    #[test]
    fn created_nodes_are_listed() {
        let mut dom = Dom::new();
        assert!(dom.take_style_changes().contains(&StyleChange::CreatedMany));
        assert!(dom.take_style_changes().is_empty());
        let t = dom.create(NodeData::Text("x".into()));
        assert_eq!(
            dom.take_style_changes(),
            vec![StyleChange::Created(vec![t])]
        );
        for _ in 0..=CREATED_MAX {
            let _ = dom.create(NodeData::Text("x".into()));
        }
        assert_eq!(dom.take_style_changes(), vec![StyleChange::CreatedMany]);
    }

    /// A host cannot be inserted into its own shadow tree (a cycle in the flat tree).
    #[test]
    fn a_host_cannot_go_into_its_shadow_tree() {
        let mut dom = Dom::new();
        let root = dom.root();
        let host = dom.create(NodeData::Element {
            name: html5ever::QualName::new(
                None,
                html5ever::ns!(html),
                html5ever::local_name!("div"),
            ),
            attrs: Vec::new(),
            template_contents: None,
            mathml_annotation_xml_integration_point: false,
        });
        let _ = dom.append(root, host);
        let shadow = dom
            .attach_shadow(host, crate::ShadowInit::open())
            .unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!(dom.append(shadow, host), Err(DomError::Cycle));
    }
}
