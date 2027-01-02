//! The engine's page state in the capture model of the agent views, so the proven views (`ax`, refs, diffs,
//! budgets) run on pageon's own DOM, layout and accessibility tree.
//!
//! - Frames are numbered `F0` (the page), then breadth-first; failed frames keep their number.
//! - Backend ids are unique across frames and never alias a removed node:
//!   `frame << 48 | generation << 32 | (node index + 1)`.
//! - Roles use the vocabulary the views key on (Chromium's for document, text, iframe, label,
//!   summary and date/time inputs; ARIA otherwise).

use foldhash::{HashMap, HashSet};
use std::collections::BTreeMap;
use std::rc::Rc;

use pageon_agent::capture::{
    AxNode as CAxNode, AxProperty, AxValue, DocRef, DocumentSnapshot, DomSnapshot, Frame as CFrame,
    FrameState as CState, LayoutTreeSnapshot, LoadState, Meta, NodeTreeSnapshot, SCHEMA,
};
use pageon_ax::{Away, Checked, Ignored, Tree};
use pageon_dom::{Edge, NodeData, NodeId};
use pageon_layout::{Layout, Viewport};
use serde_json::Value;

use crate::{Document, FrameState};

/// One frame of the flattened page.
pub(crate) struct Entry<'a> {
    pub(crate) doc: Option<&'a Document>,
    pub(crate) parent: Option<usize>,
    pub(crate) owner: Option<NodeId>,
    pub(crate) url: String,
    pub(crate) origin: String,
    pub(crate) failed: bool,
    /// Its site forbids framing.
    pub(crate) refused: bool,
}

/// The page's frames, breadth-first (index = frame number).
pub(crate) fn entries(root: &Document) -> Vec<Entry<'_>> {
    let mut out = vec![Entry {
        doc: Some(root),
        parent: None,
        owner: None,
        url: root.final_url().to_string(),
        origin: crate::frames::origin_of(root.final_url()),
        failed: false,
        refused: false,
    }];
    let mut i = 0;
    while i < out.len() {
        if let Some(doc) = out[i].doc {
            for f in doc.frames() {
                out.push(Entry {
                    doc: f.document(),
                    parent: Some(i),
                    owner: Some(f.owner()),
                    url: f.url().to_string(),
                    origin: f.origin().to_string(),
                    failed: matches!(f.state(), FrameState::Failed(_)),
                    refused: matches!(f.state(), FrameState::Failed(why) if why.ends_with(crate::load::NOT_FRAMED)),
                });
            }
        }
        i += 1;
    }
    // Keep breadth-first slots aligned with the live frame tree, but never
    // expose a detached document or any of its descendants through a capture.
    for i in 1..out.len() {
        if let (Some(parent), Some(owner)) = (out[i].parent, out[i].owner)
            && !out[parent]
                .doc
                .is_some_and(|doc| doc.dom().is_connected(owner))
        {
            out[i].doc = None;
            out[i].failed = true;
            out[i].refused = false;
        }
    }
    out
}

/// Each frame's document (`None` for failed frames), by frame number.
pub(crate) fn frame_documents(root: &Document) -> Vec<Option<&Document>> {
    entries(root).into_iter().map(|e| e.doc).collect()
}

pub(crate) fn backend(frame: usize, id: NodeId) -> i64 {
    ((frame as i64 & 0x7fff) << 48)
        | (i64::from(id.generation() & 0xffff) << 32)
        | (i64::from(id.index()) + 1)
}

/// The node index and generation (low 16 bits) inside its document of a capture backend id.
pub(crate) fn dom_index(backend: i64) -> Option<(u32, u32)> {
    let index = u32::try_from((backend & 0xffff_ffff) - 1).ok()?;
    Some((index, ((backend >> 32) & 0xffff) as u32))
}

#[derive(Default)]
struct Strings {
    list: Vec<String>,
    index: HashMap<String, i64>,
}

impl Strings {
    fn id(&mut self, s: &str) -> i64 {
        if let Some(&i) = self.index.get(s) {
            return i;
        }
        let i = self.list.len() as i64;
        self.list.push(s.to_string());
        self.index.insert(s.to_string(), i);
        i
    }
}

/// The layout facts of one element, as the views read them.
struct Facts {
    bounds: [f64; 4],
    styles: Rc<[String; 8]>,
    /// No one can bring it into sight.
    unseen: bool,
    /// Its own text is painted in no colour.
    unpainted: bool,
    /// A scroll container's `[scrollLeft, scrollTop, scrollWidth, scrollHeight]`.
    scroll: Option<[f64; 4]>,
}

/// What a capture is made from: equal keys, equal captures.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Key {
    viewport: Viewport,
    frames: Vec<FrameKey>,
    /// A refused request changes nothing else.
    held: Vec<String>,
    /// Nor does a script that did not load.
    missing: crate::missing::Missing,
}

#[derive(Debug, Clone, PartialEq)]
struct FrameKey {
    parent: Option<usize>,
    owner: Option<NodeId>,
    url: String,
    origin: String,
    failed: bool,
    document: Option<DocumentKey>,
}

/// The layout stands for the sheets, images, sizes, scroll positions and pointer states it was
/// made from.
#[derive(Debug, Clone, PartialEq)]
struct DocumentKey {
    nav: u32,
    edits: u64,
    layout: u64,
    scroll: (f32, f32),
    modals: Vec<NodeId>,
    focused: Option<NodeId>,
    selection: Option<Selection>,
    listening: pageon_js::Listening,
}

impl Key {
    pub(crate) fn of(doc: &Document) -> Self {
        let mut layouts = Vec::new();
        let frames = entries(doc)
            .into_iter()
            .map(|e| {
                let layout = lay_out(&e, &layouts);
                let document = e.doc.zip(layout.as_ref()).map(|(d, l)| DocumentKey {
                    nav: d.nav,
                    edits: d.dom().edits(),
                    layout: l.serial(),
                    scroll: l.viewport_scroll(),
                    modals: d.modals().to_vec(),
                    focused: d.focused(),
                    selection: d.js.selection,
                    listening: d.listening().clone(),
                });
                layouts.push(layout);
                FrameKey {
                    parent: e.parent,
                    owner: e.owner,
                    url: e.url,
                    origin: e.origin,
                    failed: e.failed,
                    document,
                }
            })
            .collect();
        Self {
            viewport: doc.window(),
            frames,
            held: doc.held.clone(),
            missing: crate::missing::Missing::of(doc),
        }
    }
}

/// `c` with the handle in place of every secret in what the page says. A view cuts long texts,
/// and half a secret is not found afterwards.
pub(crate) fn without(c: &Capture, secrets: &[(String, String)]) -> Capture {
    let spelled: Vec<(String, &str)> = secrets
        .iter()
        .flat_map(|(value, handle)| {
            let all = pageon_env::spellings(value).into_iter();
            all.map(move |s| (s, handle.as_str()))
        })
        .collect();
    let clean = |s: &str| {
        let mut out: Option<String> = None;
        for (value, handle) in &spelled {
            let now = out.as_deref().unwrap_or(s);
            if now.contains(value.as_str()) {
                out = Some(now.replace(value.as_str(), handle));
            }
        }
        out
    };
    let fix = |s: &mut String| {
        if let Some(t) = clean(s) {
            *s = t;
        }
    };
    let mut c = c.clone();
    fix(&mut c.title);
    c.extras.values_mut().for_each(fix);
    for n in c.frames.iter_mut().flat_map(|f| &mut f.ax_nodes) {
        let mut hides = false;
        for v in [&mut n.name, &mut n.value].into_iter().flatten() {
            if let Some(Value::String(s)) = &mut v.value
                && let Some(t) = clean(s)
            {
                (*s, hides) = (t, true);
            }
        }
        // What is selected may be half of it.
        if hides {
            n.properties.retain(|p| p.name != "selectedText");
        }
    }
    for snapshot in &mut c.snapshots {
        let strings = &mut snapshot.strings;
        let fixed: Vec<Option<i64>> = (0..strings.len())
            .map(|i| {
                let t = clean(&strings[i])?;
                strings.push(t);
                i64::try_from(strings.len() - 1).ok()
            })
            .collect();
        // A short string may also be the name of a tag or an attribute, or a type: only text
        // and values change, and a short attribute, which no view cuts, does not.
        let at = |i: &mut i64| {
            let to = usize::try_from(*i).ok().and_then(|i| *fixed.get(i)?);
            *i = to.unwrap_or(*i);
        };
        for d in &mut snapshot.documents {
            d.nodes.node_value.iter_mut().for_each(&at);
            d.nodes.input_value.value.iter_mut().for_each(&at);
            d.nodes.holds.value.iter_mut().flatten().for_each(&at);
            for a in &mut d.nodes.attributes {
                let long =
                    |i: &&mut i64| usize::try_from(**i).is_ok_and(|i| strings[i].len() > NEVER_CUT);
                a.iter_mut().skip(1).step_by(2).filter(long).for_each(&at);
            }
        }
    }
    c
}

/// No view cuts a text this short.
const NEVER_CUT: usize = 24;

/// The most of a selected text that is kept, in characters.
const MOST_SELECTED: usize = 120;

/// The text that is selected in the field or editor with the focus, and its node. None for a
/// password and for what came from the vault.
fn selected(dom: &pageon_dom::Dom, tree: &Tree, at: &Selection) -> Option<(NodeId, String)> {
    use pageon_dom::NodeData;
    use pageon_dom::Position::{After, Before};
    let clip = |units: &[u16]| {
        let text = String::from_utf16_lossy(units);
        let text = pageon_agent::quote::normalize(&text);
        let cut: String = text.chars().take(MOST_SELECTED).collect();
        (!cut.is_empty()).then(|| {
            if cut.len() < text.len() {
                cut + "…"
            } else {
                cut
            }
        })
    };
    let field = dom.focused()?;
    if dom.control(field).is_some_and(|c| c.from_vault) {
        return None;
    }
    let (start, end) = match *at {
        Selection::In(start, end) => {
            if pageon_dom::forms::input_type(dom, field).as_str() == "password" {
                return None;
            }
            let value: Vec<u16> = pageon_dom::forms::value(dom, field)
                .encode_utf16()
                .collect();
            return Some((field, clip(value.get(start as usize..end as usize)?)?));
        }
        Selection::Between(start, end) => (start, end),
    };
    let mut units: Vec<u16> = Vec::new();
    for n in tree.nodes().iter().filter(|n| n.role == "text") {
        let Some(NodeData::Text(t)) = dom.get(n.dom).map(|x| &x.data) else {
            continue;
        };
        if !dom.is_inclusive_ancestor(field, n.dom) {
            continue;
        }
        let text: Vec<u16> = t.encode_utf16().collect();
        let all = text.len() as u32;
        let from = if n.dom == start.node {
            start.offset.min(all)
        } else {
            0
        };
        let to = if n.dom == end.node {
            end.offset.min(all)
        } else {
            all
        };
        let point = |offset| pageon_dom::Boundary::new(n.dom, offset);
        if from >= to
            || dom.compare_points(point(from), start) == Some(Before)
            || dom.compare_points(point(to), end) == Some(After)
        {
            continue;
        }
        if !n.runs_on {
            units.push(u16::from(b' '));
        }
        units.extend(&text[from as usize..to as usize]);
        if units.len() > MOST_SELECTED * 4 {
            break;
        }
    }
    Some((field, clip(&units)?))
}

/// What is selected in the element with the focus.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Selection {
    /// Of the value of a field, in UTF-16 units.
    In(u32, u32),
    /// In an editor.
    Between(pageon_dom::Boundary, pageon_dom::Boundary),
}

impl Selection {
    /// `None`: nothing, or only a caret.
    pub(crate) fn of(dom: &pageon_dom::Dom) -> Option<Self> {
        Self::or_caret(dom).filter(|s| match s {
            Self::In(start, end) => start < end,
            Self::Between(start, end) => start != end,
        })
    }

    /// What is selected, or where the caret is.
    pub(crate) fn or_caret(dom: &pageon_dom::Dom) -> Option<Self> {
        let at = dom.focused()?;
        let n = dom.get(at)?;
        if n.is_html("input") || n.is_html("textarea") {
            let (start, end, _) = dom.control(at)?.selection?;
            return Some(Self::In(start, end));
        }
        let (start, end) = dom.range(dom.selection()?.0)?;
        let inside = |p: pageon_dom::Boundary| dom.is_inclusive_ancestor(at, p.node);
        (inside(start) && inside(end)).then_some(Self::Between(start, end))
    }
}

/// Whether two captures say the same.
pub(crate) fn same(a: &Capture, b: &Capture) -> bool {
    serde_json::to_string(a).ok() == serde_json::to_string(b).ok()
}

/// Lays out an entry's document, a frame's in the window its owner gives it in the layout of
/// its parent.
fn lay_out(e: &Entry<'_>, layouts: &[Option<Rc<Layout>>]) -> Option<Rc<Layout>> {
    let doc = e.doc?;
    if let Some((parent, owner)) = e.parent.zip(e.owner)
        && let Some(l) = &layouts[parent]
    {
        doc.window.set(l.frame_window(owner));
    }
    Some(doc.layout())
}

/// Builds the capture of `doc`.
pub(crate) fn build(doc: &Document) -> Capture {
    let viewport = doc.window();
    let frames = entries(doc);
    let mut strings = Strings::default();
    let mut documents = Vec::new();
    let mut out_frames = Vec::new();
    let mut title = String::new();
    let mut layouts: Vec<Option<Rc<Layout>>> = Vec::new();
    let mut layout_failed = false;
    let mut search = None;
    for (fi, entry) in frames.iter().enumerate() {
        let frame_id = format!("F{fi}");
        let owner_backend = entry.owner.zip(entry.parent).map(|(o, p)| backend(p, o));
        let Some(fdoc) = entry.doc else {
            layouts.push(None);
            out_frames.push(CFrame {
                frame_id,
                document_generation: None,
                parent_frame_id: entry.parent.map(|p| format!("F{p}")),
                owner_backend_node_id: owner_backend,
                url: entry.url.clone(),
                origin: entry.origin.clone(),
                state: if entry.refused {
                    CState::Refused
                } else if entry.failed {
                    CState::Failed
                } else {
                    CState::Loading
                },
                document: None,
                ax_nodes: Vec::new(),
            });
            continue;
        };
        let Some(layout) = lay_out(entry, &layouts) else {
            continue;
        };
        layout_failed |= layout.error().is_some();
        // Shadow trees: the composed (flat) tree, as the page renders (same node ids).
        let composed = fdoc.dom().has_shadow().then(|| fdoc.dom().composed().dom);
        let dom = composed.as_ref().unwrap_or(fdoc.dom());
        let mut closed = crate::disclosure::closed(dom, &layout);
        let revealed = revealed(fdoc, dom, &layout, &mut closed);
        let interaction = pageon_ax::Interaction {
            modals: fdoc.modals(),
            focused: fdoc.focused(),
            revealed: &revealed,
        };
        let tree = Tree::build_with(dom, Some(&layout), interaction);
        if fi == 0 {
            // The composed tree can include a shadow title or omit a light DOM title.
            title = if composed.is_some() {
                pageon_ax::document_name(fdoc.dom())
            } else {
                tree.name(dom.root()).unwrap_or_default().to_owned()
            };
            if layout.error().is_none() {
                search = crate::search::address(dom, &layout, doc.final_url());
            }
        }
        let controls = controls(dom, &tree);
        let snapshot = document(fi, fdoc, dom, &layout, &controls, &closed, &mut strings);
        let ax_nodes = ax_nodes(fi, dom, &layout, tree, fdoc.js.selection, &revealed);
        out_frames.push(CFrame {
            frame_id,
            document_generation: entry.parent.map(|_| fdoc.nav),
            parent_frame_id: entry.parent.map(|p| format!("F{p}")),
            owner_backend_node_id: owner_backend,
            url: entry.url.clone(),
            origin: entry.origin.clone(),
            state: CState::Loaded,
            document: Some(DocRef {
                snapshot: 0,
                document: documents.len(),
            }),
            ax_nodes,
        });
        documents.push(snapshot);
        layouts.push(Some(layout));
    }
    let mut extras = BTreeMap::new();
    if layout_failed {
        extras.insert("layout".to_string(), "unavailable".to_string());
    }
    if let Some(src) = doc.source {
        extras.insert("source".to_string(), src.to_string());
    }
    if let Some(u) = &doc.usage {
        extras.insert("usage".to_string(), u.clone());
    }
    if let Some(age) = doc.copy_age() {
        extras.insert("copy".to_string(), age);
    }
    if let Some(types) = crate::data::content_types(doc.dom()) {
        extras.insert("data".to_string(), types);
    }
    if let Some(address) = search {
        extras.insert("search".to_string(), address);
    }
    if let Some(sites) = crate::policy::withheld(&doc.held) {
        extras.insert("held".to_string(), sites);
    }
    let missing = crate::missing::Missing::of(doc);
    if let Some((first, more)) = missing.script {
        extras.insert("missing".to_string(), first);
        extras.insert("missing-more".to_string(), more.to_string());
    }
    if let Some(why) = missing.empty {
        extras.insert("empty".to_string(), why);
    }
    // Challenge widgets: `turnstile`, `turnstile(cleared)` once solved, or
    // `recaptcha(no-person-yet)` for one with nothing to do.
    let widgets = crate::challenge::detect(doc);
    if !widgets.is_empty() {
        let list: Vec<String> = widgets
            .iter()
            .map(|c| {
                if c.cleared {
                    format!("{}(cleared)", c.provider)
                } else if c.person {
                    c.provider.clone()
                } else {
                    format!("{}(no-person-yet)", c.provider)
                }
            })
            .collect();
        extras.insert("challenge".to_string(), list.join(","));
    }
    Capture {
        schema: SCHEMA,
        url: doc.final_url().to_string(),
        title,
        load_state: LoadState::Complete,
        viewport: {
            let top = layouts.first().and_then(Option::as_ref);
            let (x, y) = top.map_or((0.0, 0.0), |l| l.viewport_scroll());
            let (w, h) = top.map_or((0.0, 0.0), |l| l.document_size());
            pageon_agent::capture::Viewport {
                x: f64::from(x),
                y: f64::from(y),
                width: f64::from(viewport.width),
                height: f64::from(viewport.height),
                content_width: f64::from(w),
                content_height: f64::from(h),
            }
        },
        snapshots: vec![DomSnapshot {
            documents,
            strings: strings.list,
        }],
        frames: out_frames,
        extras,
        meta: Meta {
            tool_version: format!("pageon {}", env!("CARGO_PKG_VERSION")),
            // Another document is another navigation: refs never carry over by position.
            nav_counter: doc.nav,
            ..Meta::default()
        },
    }
}

use pageon_agent::Capture;

fn document(
    fi: usize,
    doc: &Document,
    dom: &pageon_dom::Dom,
    l: &Layout,
    controls: &HashSet<NodeId>,
    closed: &[crate::disclosure::Closed],
    s: &mut Strings,
) -> DocumentSnapshot {
    let mut nodes = NodeTreeSnapshot::default();
    let mut lay = LayoutTreeSnapshot::default();
    // Each open ancestor has a snapshot index and, if rendered, a facts index.
    let mut ancestors: Vec<(i64, Option<usize>)> = Vec::new();
    let mut facts: Vec<Facts> = Vec::new();
    let mut read = l.snapshot_style_reader();
    let mut rows = Vec::new();
    let set = |nodes: &[NodeId]| nodes.iter().copied().collect::<HashSet<_>>();
    let drops = set(&doc.listening().drops);
    let presses = set(&doc.listening().presses);
    let others = Others::of(doc);
    let beside = beside(dom, controls.iter().chain(&presses));
    let mut covered = Vec::new();
    let mut items = crate::disclosure::Items::new();
    let held: HashMap<NodeId, Vec<String>> = closed
        .iter()
        .map(|c| (c.control, items.of(dom, &c.content)))
        .collect();
    let mut skip_depth: Option<usize> = None;
    let mut depth = 0usize;
    for e in dom.traverse(dom.root()) {
        match e {
            Edge::Enter(id) => {
                depth += 1;
                if skip_depth.is_some() {
                    continue;
                }
                let Some(n) = dom.get(id) else { continue };
                let (ty, name, value) = match &n.data {
                    NodeData::Document => (9, "#document".to_string(), None),
                    NodeData::Doctype { name, .. } => (10, name.to_string(), None),
                    NodeData::Element { .. } => (
                        1,
                        n.local_name().unwrap_or_default().to_ascii_uppercase(),
                        None,
                    ),
                    NodeData::Text(t) => (3, "#text".to_string(), Some(t.to_string())),
                    NodeData::Comment(t) => (8, "#comment".to_string(), Some(t.to_string())),
                    _ => {
                        skip_depth = Some(depth); // template contents are not part of the page
                        continue;
                    }
                };
                let idx = nodes.backend_node_id.len() as i64;
                let (parent, parent_facts) = ancestors.last().copied().unwrap_or((-1, None));
                nodes.parent_index.push(parent);
                let mut own_facts = None;
                nodes.node_type.push(ty);
                nodes.node_name.push(s.id(&name));
                nodes.node_value.push(value.map(|v| s.id(&v)).unwrap_or(-1));
                nodes.backend_node_id.push(backend(fi, id));
                let mut attrs = Vec::new();
                for a in n.attrs() {
                    attrs.push(s.id(&a.qualified_name()));
                    attrs.push(s.id(&a.value));
                }
                nodes.attributes.push(attrs);
                if ty == 1 {
                    if let Some(v) = input_value(dom, id) {
                        nodes.input_value.index.push(idx);
                        nodes.input_value.value.push(s.id(&v));
                    }
                    if others.right(n, id) {
                        nodes.is_right_clickable.index.push(idx);
                    }
                    if others.double(n, id) {
                        nodes.is_double_clickable.index.push(idx);
                    }
                    let clicks = clickable(n) || presses.contains(&id);
                    if clicks {
                        nodes.is_clickable.index.push(idx);
                    }
                    if let Some(items) = held.get(&id).filter(|i| !i.is_empty()) {
                        nodes.holds.index.push(idx);
                        nodes
                            .holds
                            .value
                            .push(items.iter().map(|i| s.id(i)).collect());
                    }
                    let drops = n.attr("ondrop").is_some() || drops.contains(&id);
                    if drops {
                        nodes.is_drop_target.index.push(idx);
                    }
                    if l.strikes(id) {
                        nodes.is_struck.index.push(idx);
                    }
                    if let Some(mut f) = element_facts(l, id, &mut read) {
                        // Text in a picture is seen where the picture is: parts of an SVG have
                        // no box of their own here.
                        if n.local_name() == Some("text") || n.local_name() == Some("tspan") {
                            let svg = |n: &pageon_dom::Node| {
                                n.namespace() == Some(pageon_dom::Namespace::Svg)
                            };
                            let up = |&p: &NodeId| dom.parent(p);
                            let picture = std::iter::successors(dom.parent(id), up)
                                .take_while(|&p| dom.get(p).is_some_and(svg))
                                .last();
                            if let Some(r) = picture.filter(|_| svg(n)).and_then(|p| l.box_of(p)) {
                                f.bounds = [r.x, r.y, r.width, r.height].map(f64::from);
                            }
                        }
                        // Where the hand cursor starts, a person clicks as well.
                        let hand = |f: &Facts| f.styles[CURSOR] == "pointer";
                        let starts = hand(&f) && !parent_facts.is_some_and(|p| hand(&facts[p]));
                        // What covers a frame covers the controls in it.
                        let holds = n.is_html("iframe");
                        if (clicks || drops || starts || holds || controls.contains(&id))
                            && let Some(by) = l.covered_by(id)
                        {
                            covered.push((idx, backend(fi, by)));
                        }
                        let slot = facts.len();
                        facts.push(f);
                        own_facts = Some(slot);
                        rows.push((idx, slot, None));
                    }
                } else if let NodeData::Text(t) = &n.data
                    && !t.trim().is_empty()
                    && let Some(slot) = parent_facts
                {
                    let own = dom.parent(id).filter(|p| beside.contains(p));
                    rows.push((idx, slot, own.and_then(|_| text_box(l, id, t))));
                }
                ancestors.push((idx, own_facts));
            }
            Edge::Leave(_) => {
                if skip_depth.is_none() {
                    ancestors.pop();
                } else if skip_depth == Some(depth) {
                    skip_depth = None;
                }
                depth -= 1;
            }
        }
    }
    if !covered.is_empty() {
        let at: HashMap<i64, i64> = nodes.backend_node_id.iter().copied().zip(0..).collect();
        for (idx, by) in covered {
            if let Some(&by) = at.get(&by) {
                nodes.covered_by.index.push(idx);
                nodes.covered_by.value.push(by);
            }
        }
    }
    // Intern styles after all DOM strings to preserve snapshot string indices.
    for (idx, slot, own) in rows {
        let f = &facts[slot];
        let mut styles = f.styles.each_ref().map(String::as_str);
        let text = nodes.node_type[idx as usize] == 3;
        // Identical computed styles can be in different places. A control with unpainted
        // text still shows itself.
        if f.unseen || (text && f.unpainted) {
            styles[1] = "hidden";
        }
        let mut scroll = f.scroll;
        if text {
            styles[0] = "inline";
            styles[2] = "1";
            scroll = None;
        }
        lay.node_index.push(idx);
        lay.bounds.push(own.unwrap_or(f.bounds).to_vec());
        lay.styles
            .push(styles.into_iter().map(|v| s.id(v)).collect());
        lay.scroll_rects
            .push(scroll.map(|r| r.to_vec()).unwrap_or_default());
    }
    DocumentSnapshot {
        document_url: s.id(doc.final_url()),
        frame_id: s.id(&format!("F{fi}")),
        nodes,
        layout: lay,
    }
}

/// The elements close around a field or something to press: where a text in them stands says
/// whether it is the caption. Other text shares the box of its element, which costs nothing.
fn beside<'a>(
    dom: &pageon_dom::Dom,
    controls: impl Iterator<Item = &'a NodeId>,
) -> HashSet<NodeId> {
    let named_by_its_text = |n: &pageon_dom::Node| n.is_html("a") || n.is_html("button");
    controls
        .filter(|&&c| dom.get(c).is_some_and(|n| !named_by_its_text(n)))
        .flat_map(|&c| std::iter::successors(dom.parent(c), |&p| dom.parent(p)).take(3))
        .collect()
}

/// The box around the lines of a text, in document coordinates.
fn text_box(l: &Layout, id: NodeId, text: &str) -> Option<[f64; 4]> {
    let units = u32::try_from(text.encode_utf16().count()).ok()?;
    let lines = l.text_rects(id, 0, units);
    let (sx, sy) = l.viewport_scroll();
    let x = lines.iter().map(|r| r.x).reduce(f32::min)?;
    let y = lines.iter().map(|r| r.y).reduce(f32::min)?;
    let right = lines.iter().map(|r| r.x + r.width).reduce(f32::max)?;
    let bottom = lines.iter().map(|r| r.y + r.height).reduce(f32::max)?;
    Some([x + sx, y + sy, right - x, bottom - y].map(f64::from))
}

/// The nodes with a role that gets a ref.
/// Most hidden controls of a page that are asked about, and most that one element may hide:
/// more are a menu, as are some links alone, and its opener stands for it.
const ASKED: usize = 500;
const TOGETHER: usize = 12;
const LINKS: usize = 3;

/// The controls that nobody sees until the pointer is there, as with the actions of a row.
/// Menus go to `closed`, under the control beside them.
fn revealed(
    doc: &Document,
    dom: &pageon_dom::Dom,
    l: &Layout,
    closed: &mut Vec<crate::disclosure::Closed>,
) -> Vec<NodeId> {
    if l.error().is_some() {
        return Vec::new();
    }
    let menus: HashSet<NodeId> = closed.iter().flat_map(|c| &c.content).copied().collect();
    let presses: HashSet<NodeId> = doc.listening().presses.iter().copied().collect();
    // The link that a heading shows to itself leads nowhere.
    let here = |n: &pageon_dom::Node| n.link().is_some_and(|h| h.trim_start().starts_with('#'));
    let mut menu = None;
    let mut ask = Vec::new();
    // Controls that stand for too many to ask about.
    let mut many = HashSet::default();
    // What is not displayed: its outermost element, and where its controls begin in `ask`.
    let mut gone: Option<(NodeId, usize)> = None;
    for e in dom.traverse(dom.root()) {
        match e {
            Edge::Enter(id) if menu.is_none() => {
                let Some(n) = dom.get(id) else { continue };
                if menus.contains(&id) || dom.mutes(id) {
                    menu = Some(id);
                    continue;
                }
                let element = matches!(n.data, pageon_dom::NodeData::Element { .. });
                if gone.is_none()
                    && element
                    && l.visibility(id) == pageon_layout::Visibility::NotRendered
                {
                    gone = Some((id, ask.len()));
                }
                let control =
                    clickable(n) && !n.is_html("label") && !here(n) || presses.contains(&id);
                let asked = match gone {
                    Some((_, from)) => ask.len() - from <= TOGETHER,
                    None => {
                        l.visibility(id) == pageon_layout::Visibility::Hidden
                            && !l.out_of_sight(id)
                            && l.box_of(id).is_some_and(|b| b.width * b.height >= 1.0)
                    }
                };
                if control && asked && ask.len() < ASKED {
                    ask.push(id);
                }
            }
            Edge::Leave(id) => {
                if menu == Some(id) {
                    menu = None;
                }
                if let Some((_, from)) = gone.filter(|g| g.0 == id) {
                    gone = None;
                    if ask.len() - from > TOGETHER {
                        ask.truncate(from + 1);
                        many.insert(ask[from]);
                    }
                }
            }
            Edge::Enter(_) => {}
        }
    }
    let shown = doc.revealed(l, &ask);
    let link = |id: NodeId| dom.get(id).is_some_and(|n| n.link().is_some());
    let mut out = Vec::new();
    for group in shown.chunk_by(|a, b| a.hides == b.hides) {
        let (first, ids) = (group[0], group.iter().map(|r| r.id));
        let large = group.len() > TOGETHER || many.contains(&first.id);
        let opener = (large || group.len() >= LINKS && ids.clone().all(link))
            .then(|| opener(dom, l, &presses, first.pointer, first.hides))
            .flatten();
        match opener {
            Some(control) if closed.iter().all(|c| c.control != control) => {
                closed.push(crate::disclosure::Closed {
                    control,
                    content: vec![first.hides],
                });
            }
            None if !large => out.extend(ids),
            _ => {}
        }
    }
    out
}

/// The control right before `menu` in what the pointer has to be on for it.
fn opener(
    dom: &pageon_dom::Dom,
    l: &Layout,
    presses: &HashSet<NodeId>,
    around: NodeId,
    menu: NodeId,
) -> Option<NodeId> {
    dom.traverse(around)
        .filter_map(|e| match e {
            Edge::Enter(id) => Some(id),
            Edge::Leave(_) => None,
        })
        .take_while(|&id| id != menu)
        .filter(|id| dom.get(*id).is_some_and(clickable) || presses.contains(id))
        .filter(|&id| l.visibility(id) == pageon_layout::Visibility::Visible)
        .last()
}

fn controls(dom: &pageon_dom::Dom, tree: &Tree) -> HashSet<NodeId> {
    tree.nodes()
        .iter()
        .filter(|n| n.ignored.is_none())
        .filter(|n| pageon_agent::takes_ref(&view_role(dom, n, n.parent.is_none())))
        .map(|n| n.dom)
        .collect()
}

fn element_facts(
    l: &Layout,
    id: NodeId,
    read: &mut impl FnMut(NodeId) -> Option<Rc<[String; 8]>>,
) -> Option<Facts> {
    if l.css_visibility(id) == pageon_layout::Visibility::NotRendered {
        return None;
    }
    let styles = read(l.on_image(id)).unwrap_or_default();
    if styles[0] == "contents" {
        return None; // no box of its own; children carry the layout
    }
    let r = l.box_of(id).unwrap_or(pageon_layout::Rect {
        x: 0.0,
        y: 0.0,
        width: 0.0,
        height: 0.0,
    });
    Some(Facts {
        bounds: [
            f64::from(r.x),
            f64::from(r.y),
            f64::from(r.width),
            f64::from(r.height),
        ],
        styles,
        unseen: l.out_of_sight(id),
        unpainted: l.text_unpainted(id),
        scroll: l
            .scroll_range(id)
            .filter(|&(mx, my)| mx > 0.0 || my > 0.0)
            .map(|(mx, my)| {
                let (x, y) = l.scroll_of(id);
                [
                    f64::from(x),
                    f64::from(y),
                    f64::from(r.width + mx),
                    f64::from(r.height + my),
                ]
            }),
    })
}

/// Whether a node is a password field: its value is never shown.
pub(crate) fn is_password(dom: &pageon_dom::Dom, id: NodeId) -> bool {
    dom.get(id).is_some_and(|n| {
        n.is_html("input")
            && n.attr("type")
                .is_some_and(|t| t.eq_ignore_ascii_case("password"))
    })
}

/// What a password field's value shows (not its length either).
const MASK: &str = "•••";

fn input_value(dom: &pageon_dom::Dom, id: NodeId) -> Option<String> {
    let n = dom.get(id)?;
    if n.is_html("input") {
        let v = n.attr("value").map(str::to_string);
        return if is_password(dom, id) {
            v.filter(|v| !v.is_empty()).map(|_| MASK.into())
        } else {
            v
        };
    }
    if n.is_html("textarea") {
        return Some(dom.text(id));
    }
    None
}

/// The column of `cursor` in the snapshot's styles.
const CURSOR: usize = 4;

/// Responds to clicks without script: interactive elements and inline `onclick` handlers.
/// The elements that take a right or a double click.
pub(crate) struct Others {
    rights: HashSet<NodeId>,
    doubles: HashSet<NodeId>,
}

impl Others {
    pub(crate) fn of(doc: &Document) -> Self {
        let l = doc.listening();
        Self {
            rights: l.rights.iter().copied().collect(),
            doubles: l.doubles.iter().copied().collect(),
        }
    }

    /// Not where the page only keeps the browser's own menu shut: as a whole, or over a picture.
    pub(crate) fn right(&self, n: &pageon_dom::Node, id: NodeId) -> bool {
        let shut = |h: &str| {
            h.split_whitespace()
                .collect::<String>()
                .starts_with("returnfalse")
        };
        let whole = ["html", "body", "img", "picture", "video", "audio"];
        let handler = n.attr("oncontextmenu");
        (self.rights.contains(&id) || handler.is_some())
            && !handler.is_some_and(shut)
            && !whole.iter().any(|t| n.is_html(t))
    }

    /// Not on a link or button: it acts on the first click, and listens only to swallow a second.
    pub(crate) fn double(&self, n: &pageon_dom::Node, id: NodeId) -> bool {
        let acts = ["html", "body", "a", "button"];
        (self.doubles.contains(&id) || n.attr("ondblclick").is_some())
            && !acts.iter().any(|t| n.is_html(t))
    }
}

fn clickable(n: &pageon_dom::Node) -> bool {
    n.attr("onclick").is_some()
        || n.link().is_some()
        || ["button", "select", "textarea", "summary", "label"]
            .iter()
            .any(|t| n.is_html(t))
        || (n.is_html("input")
            && !n
                .attr("type")
                .is_some_and(|t| t.eq_ignore_ascii_case("hidden")))
}

fn val(kind: &str, v: Value) -> AxValue {
    AxValue {
        kind: kind.into(),
        value: Some(v),
    }
}

fn prop(name: &str, kind: &str, v: Value) -> AxProperty {
    AxProperty {
        name: name.into(),
        value: val(kind, v),
    }
}

/// The role string the views key on.
fn view_role(dom: &pageon_dom::Dom, node: &pageon_ax::AxNode, root: bool) -> String {
    if root {
        return "RootWebArea".into();
    }
    if node.role == "text" {
        return "StaticText".into();
    }
    let Some(n) = dom.get(node.dom) else {
        return node.role.into();
    };
    let ty = n
        .attr("type")
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let explicit = n.attr("role").is_some();
    match n.local_name().unwrap_or_default() {
        "iframe" if !explicit => "Iframe".into(),
        "label" if node.role == "generic" => "LabelText".into(),
        "summary" if !explicit => "DisclosureTriangle".into(),
        "input" if !explicit && n.is_html("input") => match ty.as_str() {
            "date" | "month" | "week" => "Date".into(),
            "time" => "InputTime".into(),
            "datetime-local" => "DateTime".into(),
            "color" => "ColorWell".into(),
            "file" => "file".into(),
            _ => node.role.into(),
        },
        _ if node.role == "graphics-document" => "image".into(),
        // One a person moves, unlike a line between two parts of a text.
        _ if node.role == "separator" && n.attr("tabindex").is_some() => "splitter".into(),
        _ => node.role.into(),
    }
}

fn tristate(c: Checked) -> Value {
    let v = match c {
        Checked::True => "true",
        Checked::False => "false",
        Checked::Mixed => "mixed",
    };
    Value::String(v.into())
}

/// Whether text a stylesheet generates says something: no separator or bullet, and not the
/// name of an icon that its font draws (`arrow_drop_down`).
fn reads(text: &str) -> bool {
    text.chars().any(char::is_alphanumeric) && !text.contains('_')
}

/// Whether the page lays words of its own over a drawing, as PDF viewers do: they stand for
/// those on the canvas.
fn has_drawn_text(dom: &pageon_dom::Dom, layout: &pageon_layout::Layout) -> bool {
    dom.traverse(dom.root()).any(|edge| match edge {
        pageon_dom::Edge::Enter(n) => {
            dom.get(n).is_some_and(|n| n.local_name().is_some()) && layout.text_drawn(n)
        }
        _ => false,
    })
}

/// Whether two boxes have their left, their right or their middle at one place.
fn lined_up(a: pageon_layout::Rect, b: pageon_layout::Rect) -> bool {
    let near = |share: f32| ((a.x + a.width * share) - (b.x + b.width * share)).abs() < 3.0;
    near(0.0) || near(0.5) || near(1.0)
}

/// The lines of a canvas, seen and not. Rows of one group of words are one line: the labels
/// of an axis, the lines of a paragraph.
fn written(layout: &pageon_layout::Layout, canvas: NodeId) -> (Vec<String>, Vec<String>) {
    let mut out: (Vec<String>, Vec<String>) = Default::default();
    let mut single: Option<pageon_layout::Rect> = None;
    for row in layout.written(canvas) {
        let text = |seen: bool| {
            let parts = row.parts.iter().filter(|p| p.seen == seen);
            let parts: Vec<&str> = parts.map(|p| p.text.trim()).collect();
            parts.join(" | ")
        };
        let (seen, unseen) = (text(true), text(false));
        if !unseen.is_empty() {
            out.1.push(unseen);
        }
        if seen.is_empty() {
            continue;
        }
        let alone = match row.parts.as_slice() {
            [one] => Some(one.at),
            _ => None,
        };
        match (single, alone, out.0.last_mut()) {
            (Some(above), Some(at), Some(last))
                if last.len() + seen.len() < 400 && lined_up(above, at) =>
            {
                let left = (above.x - at.x).abs() < 3.0;
                let next_line = left && at.y - above.y < above.height * 1.4;
                last.push_str(if next_line { " " } else { " | " });
                last.push_str(&seen);
            }
            _ => out.0.push(seen),
        }
        single = alone;
    }
    out
}

fn ax_nodes(
    fi: usize,
    dom: &pageon_dom::Dom,
    layout: &pageon_layout::Layout,
    tree: Tree,
    selection: Option<Selection>,
    revealed: &[NodeId],
) -> Vec<CAxNode> {
    let selected = selection.and_then(|at| selected(dom, &tree, &at));
    let laid_over = std::cell::OnceCell::new();
    tree.into_nodes()
        .into_iter()
        .enumerate()
        .map(|(i, node)| {
            let mut properties = Vec::new();
            let s = &node.states;
            if let Some(c) = s.checked {
                properties.push(prop("checked", "tristate", tristate(c)));
            }
            if s.disabled {
                properties.push(prop("disabled", "boolean", Value::Bool(true)));
            }
            if let Some(e) = s.expanded {
                properties.push(prop("expanded", "boolean", Value::Bool(e)));
            }
            if let Some(p) = s.pressed {
                properties.push(prop("pressed", "tristate", tristate(p)));
            }
            if s.readonly {
                properties.push(prop("readonly", "boolean", Value::Bool(true)));
            }
            // Should it be seen, then over a drawing: text in no colour never passes for painted.
            if node.role == "text" && dom.parent(node.dom).is_some_and(|p| layout.text_clear(p)) {
                properties.push(prop("drawn", "boolean", Value::Bool(true)));
            }
            if dom.get(node.dom).is_some_and(|n| n.is_html("canvas")) {
                let (seen, unseen) = written(layout, node.dom);
                for (name, lines) in [("written", seen), ("writtenUnseen", unseen)] {
                    if !lines.is_empty() && !*laid_over.get_or_init(|| has_drawn_text(dom, layout))
                    {
                        let lines = lines.into_iter().map(Value::String).collect();
                        properties.push(prop(name, "array", Value::Array(lines)));
                    }
                }
            }
            if node.role != "text"
                && matches!(node.own, None | Some(Ignored::Presentational))
                && layout.error().is_none()
            {
                let [before, after] = layout.generated_shown(node.dom);
                for (name, text) in [("before", before), ("after", after)] {
                    if let Some(t) = text.filter(|t| reads(t)) {
                        properties.push(prop(name, "string", Value::String(t)));
                    }
                }
            }
            if revealed.contains(&node.dom) {
                properties.push(prop("onHover", "boolean", Value::Bool(true)));
            }
            if node.runs_on {
                properties.push(prop("runsOn", "boolean", Value::Bool(true)));
            }
            if s.selected {
                properties.push(prop("selected", "boolean", Value::Bool(true)));
            }
            if s.required {
                properties.push(prop("required", "boolean", Value::Bool(true)));
            }
            if s.invalid {
                properties.push(prop("invalid", "token", Value::String("true".into())));
            }
            if let Some(l) = s.level {
                properties.push(prop("level", "integer", Value::from(l)));
            }
            if s.modal {
                properties.push(prop("modal", "boolean", Value::Bool(true)));
            }
            if s.focused {
                properties.push(prop("focused", "boolean", Value::Bool(true)));
            }
            if let Some((_, text)) = selected.as_ref().filter(|(at, _)| *at == node.dom) {
                properties.push(prop("selectedText", "string", Value::String(text.clone())));
            }
            let reason = |name| prop(name, "boolean", Value::Bool(true));
            // Chromium's names. Why it cannot be used comes first, then what would hide it
            // even so.
            let away = node.away.map(|a| match (a, node.ignored) {
                (Away::Behind, Some(Ignored::Inert)) => "activeModalDialog",
                (Away::Behind, _) => "activeAriaModalDialog",
                (Away::Inert, _) => "inertElement",
            });
            let own = node.own.map(|o| match o {
                Ignored::AriaHidden => "ariaHiddenElement",
                Ignored::NotRendered => "notRendered",
                Ignored::NotVisible => "notVisible",
                Ignored::Presentational => "presentationalRole",
                Ignored::Inert => "inertSubtree",
            });
            let ignored_reasons: Vec<_> = away.into_iter().chain(own).map(reason).collect();
            CAxNode {
                node_id: i.to_string(),
                ignored: !ignored_reasons.is_empty(),
                ignored_reasons,
                role: Some(val(
                    "role",
                    Value::String(view_role(dom, &node, node.parent.is_none())),
                )),
                name: (!node.name.is_empty())
                    .then(|| val("computedString", Value::String(node.name))),
                value: node.value.map(|v| {
                    let shown = if is_password(dom, node.dom) && !v.is_empty() {
                        MASK.to_string()
                    } else {
                        v
                    };
                    val("string", Value::String(shown))
                }),
                properties,
                parent_id: node.parent.map(|p| p.to_string()),
                child_ids: node.children.iter().map(ToString::to_string).collect(),
                backend_dom_node_id: Some(backend(fi, node.dom)),
            }
        })
        .collect()
}
