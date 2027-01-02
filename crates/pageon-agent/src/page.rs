//! The joined page model: DOM snapshot + layout + accessibility tree, per frame.

use foldhash::{HashMap, HashMapExt as _};

use crate::capture::{AxNode, Capture, DocumentSnapshot, FrameState};

/// Identity of a DOM node across steps: frame, owning document, backend node id.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeKey {
    /// CDP frame id.
    pub frame_id: String,
    /// Generation of the document that owns this node.
    pub nav: u32,
    /// Backend node id.
    pub backend_id: i64,
}

/// A rectangle in CSS pixels, top-level document coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    /// Left.
    pub x: f64,
    /// Top.
    pub y: f64,
    /// Width.
    pub w: f64,
    /// Height.
    pub h: f64,
}

impl Rect {
    /// Area in square CSS pixels.
    pub fn area(&self) -> f64 {
        self.w.max(0.0) * self.h.max(0.0)
    }

    /// Intersection, if non-empty.
    pub fn intersect(&self, o: &Rect) -> Option<Rect> {
        let x0 = self.x.max(o.x);
        let y0 = self.y.max(o.y);
        let x1 = (self.x + self.w).min(o.x + o.w);
        let y1 = (self.y + self.h).min(o.y + o.h);
        (x1 > x0 && y1 > y0).then_some(Rect {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        })
    }

    /// Whether the point lies inside.
    pub fn contains(&self, px: f64, py: f64) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
}

/// Layout of one DOM node.
#[derive(Debug, Clone, Default)]
pub struct Layout<'a> {
    /// Border box in top-level coordinates.
    pub bounds: Rect,
    /// `display`.
    pub display: &'a str,
    /// `visibility`.
    pub visibility: &'a str,
    /// `opacity`.
    pub opacity: f64,
    /// `cursor`.
    pub cursor: &'a str,
    /// A scroll container's `[scrollLeft, scrollTop, scrollWidth, scrollHeight]`, when its
    /// `overflow` lets a person scroll it (`auto` or `scroll`).
    pub scroll: Option<[f64; 4]>,
    /// Its `overflow` lets a person scroll it, once there is enough in it.
    pub scrolls: bool,
}

/// One DOM node.
#[derive(Debug, Clone, Default)]
pub struct DomNode<'a> {
    /// Parent index within the frame's DOM.
    pub parent: Option<usize>,
    /// DOM node type.
    pub node_type: i64,
    /// Lowercase node name (`input`, `#text`, …).
    pub name: String,
    /// Backend node id.
    pub backend_id: i64,
    /// Attributes in source order.
    pub attrs: Vec<(String, &'a str)>,
    /// Layout, if rendered.
    pub layout: Option<Layout<'a>>,
    /// Current value of a form control.
    pub input_value: Option<&'a str>,
    /// Responds to clicks (CDP `isClickable`, includes JS listeners).
    pub clickable: bool,
    /// Listens for `drop`: something can be dragged or dropped onto it.
    pub drop_target: bool,
    /// Listens for a right click.
    pub right_click: bool,
    /// Listens for a double click.
    pub double_click: bool,
    /// Nobody sees it until the pointer is there.
    pub on_hover: bool,
    /// A line goes through its text.
    pub struck: bool,
    /// The element painted over all of it that is in the viewport.
    pub covered_by: Option<usize>,
    /// For a collapsed control, or one with a menu for the pointer: the names of what it opens.
    pub holds: Vec<&'a str>,
}

impl DomNode<'_> {
    /// Attribute value.
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|(k, _)| k == name).map(|(_, v)| *v)
    }
}

/// One frame's joined data.
#[derive(Debug, Clone)]
pub struct FramePage<'a> {
    /// Whether a line goes through any of its text.
    pub struck: bool,
    /// Changes when a different document occupies the frame.
    pub document_generation: u32,
    /// CDP frame id.
    pub frame_id: String,
    /// Origin.
    pub origin: String,
    /// Whether the origin differs from the top-level origin.
    pub third_party: bool,
    /// Its address.
    pub url: &'a str,
    /// Frame state.
    pub state: FrameState,
    /// Parent frame in this capture, if any.
    pub parent_frame_id: Option<&'a str>,
    /// Backend id of the owner `<iframe>` in the parent frame.
    pub owner_backend_id: Option<i64>,
    /// DOM nodes (empty if the frame has no document).
    pub dom: Vec<DomNode<'a>>,
    /// Backend id → DOM index.
    pub by_backend: HashMap<i64, usize>,
    /// AX nodes.
    pub ax: &'a [AxNode],
    /// AX id → index.
    pub ax_by_id: HashMap<&'a str, usize>,
    /// Backend id → AX index.
    pub ax_by_backend: HashMap<i64, usize>,
    /// Index of the AX root.
    pub ax_root: Option<usize>,
    /// Its editors that draw their own lines.
    pub editors: crate::editor::Editors,
    /// AX nodes dropped because their DOM node was missing.
    pub dropped_ax: usize,
}

/// The joined page.
#[derive(Debug, Clone)]
pub struct Page<'a> {
    /// Frames; the first is the top-level frame.
    pub frames: Vec<FramePage<'a>>,
    /// Viewport in top-level coordinates.
    pub viewport: Rect,
    /// Navigation counter of the capture.
    pub nav: u32,
}

impl<'a> Page<'a> {
    /// Builds the joined model from a capture.
    pub fn build(capture: &'a Capture) -> Self {
        let top_origin = capture
            .frames
            .first()
            .map(|f| f.origin.clone())
            .unwrap_or_default();
        let mut frames: Vec<FramePage<'a>> = capture
            .frames
            .iter()
            .map(|f| {
                let mut dom = f
                    .document
                    .map(|d| {
                        let snap = &capture.snapshots[d.snapshot];
                        decode_document(&snap.documents[d.document], &snap.strings)
                    })
                    .unwrap_or_default();
                let by_backend = dom
                    .iter()
                    .enumerate()
                    .map(|(i, n)| (n.backend_id, i))
                    .collect::<HashMap<_, _>>();
                let mut ax_by_id = HashMap::with_capacity(f.ax_nodes.len());
                let mut ax_by_backend = HashMap::with_capacity(f.ax_nodes.len());
                let mut dropped_ax = 0;
                for (i, n) in f.ax_nodes.iter().enumerate() {
                    ax_by_id.insert(n.node_id.as_str(), i);
                    if let Some(b) = n.backend_dom_node_id {
                        if n.properties.iter().any(|p| p.name == "onHover")
                            && let Some(&d) = by_backend.get(&b)
                        {
                            let d: &mut DomNode<'_> = &mut dom[d];
                            d.on_hover = true;
                        }
                        if by_backend.contains_key(&b) || dom.is_empty() {
                            ax_by_backend.insert(b, i);
                        } else {
                            dropped_ax += 1;
                        }
                    }
                }
                let ax_root = f.ax_nodes.iter().position(|n| n.parent_id.is_none());
                FramePage {
                    struck: dom.iter().any(|n: &DomNode<'_>| n.struck),
                    editors: crate::editor::Editors::of(&dom),
                    document_generation: f.document_generation.unwrap_or(capture.meta.nav_counter),
                    url: &f.url,
                    frame_id: f.frame_id.clone(),
                    origin: f.origin.clone(),
                    third_party: f.origin != top_origin,
                    state: f.state,
                    parent_frame_id: f.parent_frame_id.as_deref(),
                    owner_backend_id: f.owner_backend_node_id,
                    dom,
                    by_backend,
                    ax: &f.ax_nodes,
                    ax_by_id,
                    ax_by_backend,
                    ax_root,
                    dropped_ax,
                }
            })
            .collect();
        // Resolve all offsets before mutating any local box. A translated parent
        // would otherwise include the grandparent again in its child's offset.
        let offsets: Vec<_> = (1..frames.len())
            .map(|i| frame_offset(&frames, i))
            .collect();
        for (frame, offset) in frames.iter_mut().skip(1).zip(offsets) {
            if offset != (0.0, 0.0) {
                for n in &mut frame.dom {
                    if let Some(l) = n.layout.as_mut() {
                        l.bounds.x += offset.0;
                        l.bounds.y += offset.1;
                    }
                }
            }
        }
        let v = capture.viewport;
        Self {
            frames,
            viewport: Rect {
                x: v.x,
                y: v.y,
                w: v.width,
                h: v.height,
            },
            nav: capture.meta.nav_counter,
        }
    }

    /// The node key of a DOM node.
    pub fn key(&self, frame: usize, backend_id: i64) -> NodeKey {
        NodeKey {
            frame_id: self.frames[frame].frame_id.clone(),
            nav: self.frames[frame].document_generation,
            backend_id,
        }
    }

    /// The frame around frame `f`, and the index of the `<iframe>` in it.
    pub fn owner(&self, f: usize) -> Option<(usize, usize)> {
        let id = self.frames[f].parent_frame_id?;
        let parent = self.frames.iter().position(|p| p.frame_id == id)?;
        let owner = self.frames[f].owner_backend_id?;
        Some((parent, *self.frames[parent].by_backend.get(&owner)?))
    }

    /// Index of the frame owned by `<iframe>` with `backend_id` in frame `parent`.
    pub fn child_frame(&self, parent: usize, backend_id: i64) -> Option<usize> {
        let parent_id = &self.frames[parent].frame_id;
        self.frames.iter().position(|f| {
            f.owner_backend_id == Some(backend_id)
                && f.parent_frame_id == Some(parent_id.as_str())
                && f.frame_id != *parent_id
        })
    }
}

/// Offset of frame `i` relative to the top-level document: the content box of its owner
/// `<iframe>`, recursively. Same-process child documents report their own coordinates.
fn frame_offset(frames: &[FramePage], i: usize) -> (f64, f64) {
    let mut x = 0.0;
    let mut y = 0.0;
    let mut current = i;
    let mut guard = 0;
    while let Some(parent_id) = frames[current].parent_frame_id {
        guard += 1;
        if guard > 32 {
            break;
        }
        let Some(p) = frames.iter().position(|f| f.frame_id == parent_id) else {
            break;
        };
        if let Some(owner) = frames[current].owner_backend_id
            && let Some(&idx) = frames[p].by_backend.get(&owner)
            && let Some(l) = frames[p].dom[idx].layout.as_ref()
        {
            // Parent boxes are still in the parent's own coordinates here.
            x += l.bounds.x;
            y += l.bounds.y;
        }
        current = p;
    }
    (x, y)
}

fn decode_document<'a>(doc: &DocumentSnapshot, strings: &'a [String]) -> Vec<DomNode<'a>> {
    let s = |i: i64| {
        usize::try_from(i)
            .ok()
            .and_then(|i| strings.get(i))
            .map(String::as_str)
            .unwrap_or_default()
    };
    let n = doc.nodes.backend_node_id.len();
    let mut nodes: Vec<DomNode<'a>> = (0..n)
        .map(|i| {
            let attrs = doc
                .nodes
                .attributes
                .get(i)
                .map(|a| {
                    a.chunks(2)
                        .filter(|c| c.len() == 2)
                        .map(|c| (s(c[0]).to_ascii_lowercase(), s(c[1])))
                        .collect()
                })
                .unwrap_or_default();
            DomNode {
                parent: doc
                    .nodes
                    .parent_index
                    .get(i)
                    .and_then(|&p| usize::try_from(p).ok()),
                node_type: doc.nodes.node_type.get(i).copied().unwrap_or(0),
                name: doc
                    .nodes
                    .node_name
                    .get(i)
                    .map(|&x| s(x).to_ascii_lowercase())
                    .unwrap_or_default(),
                backend_id: doc.nodes.backend_node_id[i],
                attrs,
                layout: None,
                input_value: None,
                clickable: false,
                drop_target: false,
                right_click: false,
                double_click: false,
                on_hover: false,
                struck: false,
                covered_by: None,
                holds: Vec::new(),
            }
        })
        .collect();
    for (k, &idx) in doc.nodes.input_value.index.iter().enumerate() {
        if let (Ok(idx), Some(&v)) = (usize::try_from(idx), doc.nodes.input_value.value.get(k))
            && let Some(node) = nodes.get_mut(idx)
        {
            node.input_value = Some(s(v));
        }
    }
    for &idx in &doc.nodes.is_clickable.index {
        if let Some(node) = usize::try_from(idx).ok().and_then(|i| nodes.get_mut(i)) {
            node.clickable = true;
        }
    }
    for &idx in &doc.nodes.is_right_clickable.index {
        if let Some(node) = usize::try_from(idx).ok().and_then(|i| nodes.get_mut(i)) {
            node.right_click = true;
        }
    }
    for &idx in &doc.nodes.is_double_clickable.index {
        if let Some(node) = usize::try_from(idx).ok().and_then(|i| nodes.get_mut(i)) {
            node.double_click = true;
        }
    }
    for &idx in &doc.nodes.is_drop_target.index {
        if let Some(node) = usize::try_from(idx).ok().and_then(|i| nodes.get_mut(i)) {
            node.drop_target = true;
        }
    }
    let covers = &doc.nodes.covered_by;
    for (&idx, &by) in covers.index.iter().zip(&covers.value) {
        if let (Ok(idx), Ok(by)) = (usize::try_from(idx), usize::try_from(by))
            && by < n
            && let Some(node) = nodes.get_mut(idx)
        {
            node.covered_by = Some(by);
        }
    }
    for (&idx, list) in doc.nodes.holds.index.iter().zip(&doc.nodes.holds.value) {
        if let Some(node) = usize::try_from(idx).ok().and_then(|i| nodes.get_mut(i)) {
            node.holds = list.iter().map(|&i| s(i)).collect();
        }
    }
    for &idx in &doc.nodes.is_struck.index {
        if let Some(node) = usize::try_from(idx).ok().and_then(|i| nodes.get_mut(i)) {
            node.struck = true;
        }
    }
    if !doc.nodes.is_struck.index.is_empty() {
        // The line goes on through what is inside; parents come before their children.
        for i in 0..nodes.len() {
            let parent = nodes[i].parent.filter(|p| *p < i);
            nodes[i].struck |= parent.is_some_and(|p| nodes[p].struck);
        }
    }
    let l = &doc.layout;
    for (k, &idx) in l.node_index.iter().enumerate() {
        let Ok(idx) = usize::try_from(idx) else {
            continue;
        };
        let Some(node) = nodes.get_mut(idx) else {
            continue;
        };
        if node.layout.is_some() {
            continue; // first layout object (the element box) wins over continuations
        }
        let b = l.bounds.get(k).map(Vec::as_slice).unwrap_or_default();
        let st = |j: usize| {
            l.styles
                .get(k)
                .and_then(|v| v.get(j))
                .map(|&x| s(x))
                .unwrap_or_default()
        };
        let scrolls = st(7)
            .split_whitespace()
            .any(|v| v == "auto" || v == "scroll");
        node.layout = Some(Layout {
            bounds: Rect {
                x: b.first().copied().unwrap_or(0.0),
                y: b.get(1).copied().unwrap_or(0.0),
                w: b.get(2).copied().unwrap_or(0.0),
                h: b.get(3).copied().unwrap_or(0.0),
            },
            display: st(0),
            visibility: st(1),
            opacity: st(2).parse().unwrap_or(1.0),
            cursor: st(4),
            scrolls,
            scroll: l
                .scroll_rects
                .get(k)
                .filter(|r| r.len() == 4 && scrolls)
                .map(|r| [r[0], r[1], r[2], r[3]]),
        });
    }
    nodes
}
