//! pageon's accessibility tree.
//!
//! Computes what an assistive technology would get for each node of a `pageon-dom` document:
//! roles (HTML-AAM implicit roles, ARIA explicit roles with fallback and presentational conflict
//! resolution), accessible names (AccName 1.2), states and values. With a [`Layout`], nodes that
//! are not rendered or not visible are ignored by computed style; without one, by the `hidden`
//! attribute and never-rendered elements.
//!
//! ```
//! use pageon_dom::{ParseOptions, parse_document};
//!
//! let dom = parse_document(r#"<label for="e">Email</label><input id="e" type="email" required>"#, ParseOptions::default());
//! let tree = pageon_ax::Tree::build(&dom, None);
//! let input = tree.nodes().iter().find(|n| n.role == "textbox").unwrap();
//! assert_eq!(input.name, "Email");
//! assert!(input.states.required);
//! ```

mod name;
mod role;
mod state;

use foldhash::{HashMap, HashMapExt as _};

use pageon_dom::{Dom, Edge, NodeData, NodeId};
use pageon_layout::{Joint, Layout};

pub use role::tabbable;
pub use state::{Checked, States};

/// Why a node is not exposed (it stays in the tree so its children and text can be reached).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ignored {
    /// `display:none`, `hidden`, or never rendered (`head`, `script`, …), or inside such a node.
    NotRendered,
    /// `visibility: hidden` or `collapse`.
    NotVisible,
    /// `aria-hidden="true"` on the node or an ancestor.
    AriaHidden,
    /// `role="none"`/`presentation` without a conflict.
    Presentational,
    /// Outside the open modal dialog (inert, as the top layer makes it).
    Inert,
}

/// What keeps a shown node from being used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Away {
    /// An open layer (a dialog, a menu, a list of options) has the page to itself.
    Behind,
    /// The `inert` attribute, with no such layer.
    Inert,
}

/// Script-made state the tree reflects: open modal dialogs (top layer) and focus.
#[derive(Debug, Clone, Copy, Default)]
pub struct Interaction<'a> {
    /// Dialogs opened with `showModal()`, oldest first.
    pub modals: &'a [NodeId],
    /// The focused element.
    pub focused: Option<NodeId>,
    /// Hidden elements that the pointer shows: they count as shown, with what is in them.
    pub revealed: &'a [NodeId],
}

/// One accessible node.
#[derive(Debug, Clone, PartialEq)]
pub struct AxNode {
    /// The element, text node or document it describes.
    pub dom: NodeId,
    /// Role: an ARIA role (`button`, `generic`, `none`, …), `text` for text, `document` for the root.
    pub role: &'static str,
    /// Accessible name (whitespace-normalised; text content for text nodes).
    pub name: String,
    /// Value of a form control or range widget.
    pub value: Option<String>,
    /// States.
    pub states: States,
    /// Why the node is ignored, if it is. `inert` content is not ignored here: see
    /// [`AxNode::away`].
    pub ignored: Option<Ignored>,
    /// Why it would be ignored if the layer it is behind were closed. The same as `ignored`
    /// when it is behind none.
    pub own: Option<Ignored>,
    /// Whether it can be used now.
    pub away: Option<Away>,
    /// For text: it runs on from the text before it, with nothing seen between the two
    /// (`con<b>firm</b>ed`).
    pub runs_on: bool,
    /// Child indexes into [`Tree::nodes`], in document order.
    pub children: Vec<usize>,
    /// Parent index.
    pub parent: Option<usize>,
}

/// The accessibility tree of one document.
#[derive(Debug, Clone)]
pub struct Tree {
    nodes: Vec<AxNode>,
    by_dom: HashMap<NodeId, usize>,
}

/// Lookups built once per tree: elements by `id`, and `<label for>` elements by target id.
#[derive(Default)]
pub(crate) struct Index<'d> {
    /// By tree scope (the shadow root, `None` for the document) and id: ids are per tree.
    ids: HashMap<Option<NodeId>, HashMap<&'d str, NodeId>>,
    labels: HashMap<Option<NodeId>, HashMap<&'d str, Vec<NodeId>>>,
    dom: Option<&'d Dom>,
}

impl<'d> Index<'d> {
    pub(crate) fn new(dom: &'d Dom) -> Self {
        let mut ix = Self {
            dom: Some(dom),
            ..Self::default()
        };
        for e in dom.traverse(dom.root()) {
            let Edge::Enter(n) = e else { continue };
            let Some(x) = dom.get(n) else { continue };
            let scope = dom.tree_scope(n);
            if let Some(i) = x.attr("id") {
                // The first element with an id wins.
                ix.ids.entry(scope).or_default().entry(i).or_insert(n);
            }
            if x.is_html("label")
                && let Some(f) = x.attr("for")
            {
                ix.labels
                    .entry(scope)
                    .or_default()
                    .entry(f)
                    .or_default()
                    .push(n);
            }
        }
        ix
    }

    fn scope(&self, of: NodeId) -> Option<NodeId> {
        self.dom.and_then(|d| d.tree_scope(of))
    }

    /// The first element whose `id` attribute is `id`, in the tree of `from`.
    pub(crate) fn by_id(&self, from: NodeId, id: &str) -> Option<NodeId> {
        self.ids.get(&self.scope(from))?.get(id).copied()
    }

    /// `<label for=id>` elements in tree order, in the tree of `from`.
    pub(crate) fn labels_for(&self, from: NodeId, id: &str) -> &[NodeId] {
        self.labels
            .get(&self.scope(from))
            .and_then(|m| m.get(id))
            .map(Vec::as_slice)
            .unwrap_or_default()
    }
}

/// Concatenated descendant text.
pub(crate) fn text_content(dom: &Dom, id: NodeId) -> String {
    let mut s = String::new();
    for e in dom.traverse(id) {
        if let Edge::Enter(n) = e
            && let Some(NodeData::Text(t)) = dom.get(n).map(|x| &x.data)
        {
            s.push_str(t);
        }
    }
    s
}

/// The accessible name of the document in this DOM, without building a tree.
/// Pass the original DOM to exclude titles in shadow roots.
pub fn document_name(dom: &Dom) -> String {
    dom.traverse(dom.root())
        .find_map(|e| match e {
            Edge::Enter(n) if dom.get(n).is_some_and(|x| x.is_html("title")) => Some(n),
            _ => None,
        })
        .map(|t| name::normalize(&text_content(dom, t)))
        .unwrap_or_default()
}

const NEVER_RENDERED: &[&str] = &[
    "head", "script", "style", "template", "title", "meta", "link", "base",
];

/// Elements that show something else than their content.
const FALLBACK: &[&str] = &["progress", "meter", "canvas", "video", "audio", "iframe"];

/// Where the text of an editor stops being collected (bytes).
const MAX_WRITTEN: usize = 64 * 1024;

/// Boxes without text of their own that stand between the texts around them.
const BETWEEN: &[&str] = &[
    "br", "img", "svg", "video", "audio", "canvas", "iframe", "object", "embed", "input", "select",
    "text", "textarea", "button", "meter", "progress",
];

/// What stands between a text and the text before it, in document order.
struct Joints<'a> {
    dom: &'a Dom,
    layout: Option<&'a Layout>,
    joint: Joint,
    /// The last character before, if it is no white space.
    last: Option<char>,
}

impl<'a> Joints<'a> {
    fn new(dom: &'a Dom, layout: Option<&'a Layout>) -> Self {
        Self {
            dom,
            layout: layout.filter(|l| l.error().is_none()),
            joint: Joint::Apart,
            last: None,
        }
    }

    /// Passes the start (0) or the end (1) of an element.
    fn edge(&mut self, id: NodeId, side: usize) {
        if self.joint == Joint::Apart {
            return;
        }
        let between = |n: &pageon_dom::Node| {
            n.local_name()
                .is_some_and(|l| BETWEEN.contains(&l) || self.layout.is_none() && name::is_block(l))
        };
        let joint = if self.dom.get(id).is_some_and(between) {
            Joint::Apart
        } else {
            self.layout
                .and_then(|l| l.joints(id))
                .map_or(Joint::RunsOn, |j| j[side])
        };
        if joint != Joint::RunsOn {
            self.joint = joint;
        }
    }

    /// Passes a text. Whether it runs on from the text before it.
    fn text(&mut self, t: &str) -> bool {
        let (Some(first), Some(last)) = (t.chars().next(), t.chars().next_back()) else {
            return false;
        };
        let runs_on = !first.is_whitespace()
            && match self.joint {
                Joint::RunsOn => true,
                Joint::Shifted => !pageon_layout::misread(self.last, Some(first)),
                Joint::Apart => self.last.is_some() && pageon_layout::closes(first),
            };
        self.joint = if last.is_whitespace() {
            Joint::Apart
        } else {
            Joint::RunsOn
        };
        self.last = Some(last).filter(|c| !c.is_whitespace());
        runs_on
    }
}

/// SVG elements whose content is drawn only through others, or not at all.
const SVG_UNSEEN: &[&str] = &[
    "clipPath",
    "defs",
    "desc",
    "filter",
    "linearGradient",
    "marker",
    "mask",
    "metadata",
    "pattern",
    "radialGradient",
    "script",
    "style",
    "symbol",
    "title",
];

impl Tree {
    /// Builds the tree of `dom`. Pass the document's layout to judge visibility by computed
    /// style (a failed layout still knows the styles); without it, only markup is used.
    pub fn build(dom: &Dom, layout: Option<&Layout>) -> Self {
        Self::build_with(dom, layout, Interaction::default())
    }

    /// [`Tree::build`] with script-made state: content outside the top modal dialog is inert,
    /// and the focused element is marked.
    pub fn build_with(dom: &Dom, layout: Option<&Layout>, interaction: Interaction<'_>) -> Self {
        let top_modal = interaction.modals.last().copied();
        let ix = Index::new(dom);
        let mut nodes: Vec<AxNode> = Vec::new();
        let mut by_dom = HashMap::new();
        let mut stack: Vec<Option<usize>> = Vec::new();
        // Inherited ignore reasons, parallel to `stack`.
        let mut inherited: Vec<Option<Ignored>> = Vec::new();
        // Whether an `inert` attribute counts here, parallel too.
        let mut inert: Vec<bool> = Vec::new();
        // The element around what is read now that the pointer shows, and whether its
        // `visibility` hides it.
        let mut shown: Option<(NodeId, Option<Ignored>)> = None;
        let mut joints = Joints::new(dom, layout);
        for edge in dom.traverse(dom.root()) {
            match edge {
                Edge::Enter(id) => {
                    let Some(n) = dom.get(id) else { continue };
                    let parent = stack.last().copied().flatten();
                    let parent_ignored = inherited.last().copied().flatten();
                    let parent_inert = inert.last().copied().unwrap_or(false);
                    let mut now_inert = parent_inert;
                    let entry = match &n.data {
                        NodeData::Document => Some(("document", None, None)),
                        NodeData::Text(t) if !t.trim().is_empty() => {
                            let own = parent.and_then(|p| nodes[p].own);
                            // Of a closed disclosure only the summary is shown.
                            let closed = dom
                                .parent(id)
                                .and_then(|p| dom.get(p))
                                .is_some_and(|p| p.is_html("details") && p.attr("open").is_none());
                            let own = closed.then_some(Ignored::NotRendered).or(own);
                            // Text takes its parent's status (presentational parents do not hide text).
                            let own = own
                                .filter(|i| *i != Ignored::Presentational)
                                .or(parent_ignored);
                            Some(("text", own, parent.and_then(|p| nodes[p].away)))
                        }
                        NodeData::Element { .. } => {
                            let role = role::role(dom, &ix, id);
                            // The modal dialog is not inert for what is around it.
                            now_inert = n.attr("inert").is_some()
                                || (parent_inert && top_modal != Some(id));
                            let outside = top_modal.is_some_and(|m| {
                                !dom.is_inclusive_ancestor(m, id)
                                    && !dom.is_inclusive_ancestor(id, m)
                            });
                            let away = if outside {
                                Some(Away::Behind)
                            } else {
                                now_inert.then_some(Away::Inert)
                            };
                            let own = element_ignored(dom, layout, id, role, parent_ignored);
                            if shown.is_none() && interaction.revealed.contains(&id) {
                                let why = [Ignored::NotVisible, Ignored::NotRendered];
                                shown = Some((id, own.filter(|o| why.contains(o))));
                            }
                            let own = match shown.and_then(|s| s.1) {
                                // Without a box only the markup tells what stays hidden in it.
                                Some(Ignored::NotRendered) => {
                                    let up =
                                        parent_ignored.filter(|_| shown.is_some_and(|s| s.0 != id));
                                    element_ignored(dom, None, id, role, up)
                                }
                                why => own.filter(|_| why.is_none() || own != why),
                            };
                            Some((role, own, away))
                        }
                        _ => None,
                    };
                    let rendered = !matches!(entry, Some((_, Some(Ignored::NotRendered), _)));
                    let mut runs_on = false;
                    if rendered && let NodeData::Text(t) = &n.data {
                        runs_on = joints.text(t);
                    } else if rendered && matches!(n.data, NodeData::Element { .. }) {
                        joints.edge(id, 0);
                    }
                    match entry {
                        Some((role, own, away)) => {
                            let ignored = match (own, away) {
                                (Some(Ignored::NotRendered), _) => own,
                                (_, Some(Away::Behind)) => Some(Ignored::Inert),
                                _ => own,
                            };
                            let idx = nodes.len();
                            nodes.push(AxNode {
                                dom: id,
                                role,
                                name: String::new(),
                                value: None,
                                states: States::default(),
                                ignored,
                                own,
                                away,
                                runs_on,
                                children: Vec::new(),
                                parent,
                            });
                            if let Some(p) = parent {
                                nodes[p].children.push(idx);
                            }
                            by_dom.insert(id, idx);
                            stack.push(Some(idx));
                            // Only these reasons pass down to descendants.
                            let passes = own.filter(|i| {
                                matches!(i, Ignored::NotRendered | Ignored::AriaHidden)
                            });
                            // What these hold is for browsers that do not know them.
                            let fallback = FALLBACK.iter().any(|t| n.is_html(t));
                            let fallback = fallback.then_some(Ignored::NotRendered);
                            let above = parent_ignored.filter(|_| shown.is_none_or(|s| s.0 != id));
                            inherited.push(fallback.or(passes).or(above));
                            inert.push(now_inert);
                        }
                        None => {
                            // Not part of the tree; keep the stacks balanced.
                            stack.push(parent);
                            inherited.push(parent_ignored);
                            inert.push(parent_inert);
                        }
                    }
                }
                Edge::Leave(id) => {
                    let at = stack.last().copied().flatten().map(|i| &nodes[i]);
                    if at.is_some_and(|n| {
                        n.dom == id && n.role != "text" && n.ignored != Some(Ignored::NotRendered)
                    }) {
                        joints.edge(id, 1);
                    }
                    shown = shown.filter(|s| s.0 != id);
                    stack.pop();
                    inherited.pop();
                    inert.pop();
                }
            }
        }
        set_aside(&mut nodes, dom, layout);
        let mut tree = Self { nodes, by_dom };
        let names = tree.names(dom, &ix, layout);
        let written: Vec<_> = (0..tree.nodes.len())
            .map(|i| tree.written(dom, layout, i))
            .collect();
        let mut chosen = None;
        for ((node, name), written) in tree.nodes.iter_mut().zip(names).zip(written) {
            node.name = name;
            if node.role != "text" && node.parent.is_some() {
                let role = node.role;
                node.states = state::states(dom, node.dom, role, &mut chosen);
                node.states.modal |= interaction.modals.contains(&node.dom);
                node.states.focused = interaction.focused == Some(node.dom);
                node.value = state::value(dom, node.dom, role).or(written);
            }
        }
        tree
    }

    /// What an editor that is no form control holds: the text in it that a person sees.
    fn written(&self, dom: &Dom, layout: Option<&Layout>, i: usize) -> Option<String> {
        let node = &self.nodes[i];
        if !matches!(node.role, "textbox" | "searchbox" | "combobox")
            || node.own.is_some()
            || dom
                .get(node.dom)
                .is_some_and(|n| ["input", "textarea", "select"].iter().any(|t| n.is_html(t)))
        {
            return None;
        }
        let seen = |id: NodeId| {
            layout.zip(dom.parent(id)).is_none_or(|(l, p)| {
                l.visibility(p) == pageon_layout::Visibility::Visible
                    && !l.out_of_sight(p)
                    && !l.text_unpainted(p)
            })
        };
        let mut out = String::new();
        let mut open: Vec<usize> = node.children.iter().rev().copied().collect();
        while let Some(i) = open.pop() {
            let n = &self.nodes[i];
            open.extend(n.children.iter().rev());
            let Some(NodeData::Text(t)) = dom.get(n.dom).map(|x| &x.data) else {
                continue;
            };
            if n.own.is_none() && seen(n.dom) {
                if !n.runs_on {
                    out.push(' ');
                }
                out.push_str(t);
                if out.len() > MAX_WRITTEN {
                    break;
                }
            }
        }
        let out = name::normalize(&out);
        (!out.is_empty()).then_some(out)
    }

    fn names(&self, dom: &Dom, ix: &Index<'_>, layout: Option<&Layout>) -> Vec<String> {
        // References can point forward. Read the completed tree while collecting
        // names, then assign them without copying role and visibility maps.
        let role_fn = |id| self.role(id).unwrap_or_else(|| role::role(dom, ix, id));
        let hidden_fn = |id| {
            matches!(
                self.node(id).and_then(|n| n.own),
                Some(Ignored::NotRendered | Ignored::NotVisible | Ignored::AriaHidden)
            )
        };
        let namer = name::Namer {
            dom,
            ix,
            layout,
            role: &role_fn,
            hidden: &hidden_fn,
        };
        self.nodes
            .iter()
            .map(|node| match node.role {
                "text" => match dom.get(node.dom).map(|x| &x.data) {
                    Some(NodeData::Text(t)) => name::normalize(t),
                    _ => String::new(),
                },
                _ if node.parent.is_none() => document_name(dom),
                _ => namer.name(node.dom),
            })
            .collect()
    }

    /// All nodes; index 0 is the document.
    pub fn nodes(&self) -> &[AxNode] {
        &self.nodes
    }

    /// Consume the tree and return its nodes in document order, retaining child indexes.
    pub fn into_nodes(self) -> Vec<AxNode> {
        self.nodes
    }

    /// The node describing a DOM node (elements, non-whitespace text and the document).
    pub fn node(&self, id: NodeId) -> Option<&AxNode> {
        self.by_dom.get(&id).map(|&i| &self.nodes[i])
    }

    /// Index of the node describing a DOM node.
    pub fn index(&self, id: NodeId) -> Option<usize> {
        self.by_dom.get(&id).copied()
    }

    /// The computed role of a node.
    pub fn role(&self, id: NodeId) -> Option<&'static str> {
        self.node(id).map(|n| n.role)
    }

    /// The accessible name of a node.
    pub fn name(&self, id: NodeId) -> Option<&str> {
        self.node(id).map(|n| n.name.as_str())
    }
}

/// Roles of what opens over a page and has it to itself.
const LAYERS: &[&str] = &["alertdialog", "dialog", "listbox", "menu"];

/// Marks what is behind a layer. Libraries hide the page behind a menu or a dialog of theirs
/// with `aria-hidden` or `inert` on everything around it. The attributes alone say little:
/// `aria-hidden` is on icons and forgotten on pages too. So a layer has to be shown, and
/// say that it is modal, or hold every control shown outside the hidden parts but the one that
/// opened it.
fn set_aside(nodes: &mut [AxNode], dom: &Dom, layout: Option<&Layout>) {
    let hidden = |n: &AxNode| n.own == Some(Ignored::AriaHidden) || n.away == Some(Away::Inert);
    let attr = |n: &AxNode, name: &str| dom.get(n.dom).and_then(|e| e.attr(name));
    let control = |n: &AxNode| {
        !matches!(n.role, "text" | "generic" | "none" | "document") && role::tabbable(dom, n.dom)
    };
    if !nodes.iter().any(|n| hidden(n) && control(n)) {
        return;
    }
    let seen = |n: &AxNode| {
        matches!(n.own, None | Some(Ignored::Presentational))
            && n.away.is_none()
            && layout.is_none_or(|l| !l.out_of_sight(n.dom))
    };
    // In a layer, or in what speaks for itself (a toast). Parents come first.
    let mut within = vec![false; nodes.len()];
    let (mut layers, mut modal, mut used, mut others) = (false, false, false, false);
    for (i, n) in nodes.iter().enumerate() {
        if n.role == "text" {
            continue;
        }
        if n.parent.is_some_and(|p| within[p]) {
            within[i] = true;
        } else if hidden(n) {
            used |= control(n);
        } else if (LAYERS.contains(&n.role) || attr(n, "aria-modal") == Some("true")) && seen(n) {
            within[i] = true;
            layers = true;
            modal |= attr(n, "aria-modal") == Some("true");
        } else if matches!(n.role, "alert" | "log" | "status")
            || attr(n, "aria-live").is_some_and(|v| v != "off")
        {
            within[i] = true;
        } else if attr(n, "aria-expanded") != Some("true") && control(n) && seen(n) {
            others = true;
        }
    }
    if !(used && layers && (modal || !others)) {
        return;
    }
    // Whether an `aria-hidden` of its own counts, as it does without the layer.
    let mut nested = vec![false; nodes.len()];
    for i in 0..nodes.len() {
        let parent = nodes[i].parent;
        if parent.is_some_and(|p| within[p]) {
            within[i] = true;
        }
        if within[i] || !hidden(&nodes[i]) {
            continue;
        }
        let around = parent.filter(|&p| nodes[p].away == Some(Away::Behind));
        nested[i] = around.is_some_and(|p| {
            nested[p]
                || attr(&nodes[i], "aria-hidden")
                    .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"))
        });
        let n = &mut nodes[i];
        n.away = Some(Away::Behind);
        if n.own == Some(Ignored::AriaHidden) && !nested[i] {
            n.own = (n.role == "none").then_some(Ignored::Presentational);
        }
    }
}

fn element_ignored(
    dom: &Dom,
    layout: Option<&Layout>,
    id: NodeId,
    role: &str,
    inherited: Option<Ignored>,
) -> Option<Ignored> {
    let n = dom.get(id)?;
    if inherited == Some(Ignored::NotRendered) {
        return inherited;
    }
    if n.namespace() == Some(pageon_dom::Namespace::Svg)
        && n.local_name().is_some_and(|t| SVG_UNSEEN.contains(&t))
    {
        return Some(Ignored::NotRendered);
    }
    // Options belong to their select's popup: never judged by the select's box.
    let in_select = std::iter::successors(dom.parent(id), |&p| dom.parent(p)).any(|p| {
        dom.get(p)
            .is_some_and(|x| x.is_html("select") || x.is_html("datalist"))
    });
    if let Some(l) = layout.filter(|_| !in_select) {
        match l.css_visibility(id) {
            pageon_layout::Visibility::NotRendered => return Some(Ignored::NotRendered),
            pageon_layout::Visibility::Hidden => return Some(Ignored::NotVisible),
            pageon_layout::Visibility::Visible => {}
        }
    } else if n.attr("hidden").is_some()
        || n.local_name().is_some_and(|t| {
            NEVER_RENDERED.contains(&t) && n.namespace() == Some(pageon_dom::Namespace::Html)
        })
        || dom.mutes(id)
    {
        return Some(Ignored::NotRendered);
    }
    if n.attr("aria-hidden")
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"))
        || inherited == Some(Ignored::AriaHidden)
    {
        return Some(Ignored::AriaHidden);
    }
    if role == "none" {
        return Some(Ignored::Presentational);
    }
    None
}

#[test]
#[ignore = "timing; run in release on a quiet host"]
#[allow(clippy::disallowed_methods)]
fn profile_names() {
    use std::hint::black_box;
    use std::time::Instant;

    let repeated = format!(
        "<span hidden id='label'>Add to cart</span>{}",
        "<button aria-labelledby='label'></button>".repeat(1000)
    );
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../bench/fixtures/pages/long-list.html");
    let list = std::fs::read_to_string(path).unwrap();
    for (case, html) in [("long-list", list), ("shared-label", repeated)] {
        let dom = pageon_dom::parse_document(&html, Default::default());
        let layout = Layout::new(&dom, Default::default(), &[], None);
        assert!(layout.error().is_none());
        let tree = Tree::build(&dom, Some(&layout));
        assert_eq!(
            tree.nodes
                .iter()
                .filter(|n| n.role == "button" && n.name == "Add to cart")
                .count(),
            1000
        );
        let ix = Index::new(&dom);
        let mut samples = [0; 11];
        for sample in &mut samples {
            let start = Instant::now();
            let names = black_box(tree.names(&dom, &ix, Some(&layout)));
            *sample = start.elapsed().as_micros();
            assert!(names.iter().eq(tree.nodes.iter().map(|n| &n.name)));
        }
        samples.sort_unstable();
        println!("{case} names median us: {}", samples[5]);
    }
}

#[test]
fn forward_labels_are_independent_of_visual_actionability() {
    let dom = pageon_dom::parse_document(
        r#"<button style="opacity:0" aria-labelledby="later"></button>
        <button aria-labelledby="later"></button>
        <span hidden id="later">Buy</span>
        <button id="self" aria-labelledby="self later" aria-label="Now"></button>
        <button style="visibility:hidden">Hidden</button>"#,
        Default::default(),
    );
    let layout = Layout::new(&dom, Default::default(), &[], None);
    let tree = Tree::build(&dom, Some(&layout));
    let buttons: Vec<_> = tree
        .nodes()
        .iter()
        .filter(|n| n.role == "button")
        .map(|n| (n.name.as_str(), n.ignored))
        .collect();
    assert_eq!(
        buttons,
        [
            ("Buy", None),
            ("Buy", None),
            ("Now Buy", None),
            ("", Some(Ignored::NotVisible))
        ]
    );
}
