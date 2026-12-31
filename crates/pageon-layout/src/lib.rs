//! pageon's geometry.
//!
//! A document from `pageon-dom` is laid out at a viewport: CSS cascade (user agent, `<style>`,
//! `style` attributes and supplied stylesheets), block/inline/flex/grid/float/table layout and
//! text measured with **bundled** fonts — never host fonts — so boxes are identical on every
//! machine and close to Chromium's. Results are keyed by the document model's own handles.
//!
//! ```
//! use pageon_dom::{ParseOptions, parse_document};
//! use pageon_layout::{Layout, Viewport, Visibility};
//!
//! let dom = parse_document(r#"<p id="p">Hello</p><p style="display:none">x</p>"#, ParseOptions::default());
//! let layout = Layout::new(&dom, Viewport::default(), &[], None);
//! let p = dom.traverse(dom.root()).find_map(|e| match e {
//!     pageon_dom::Edge::Enter(id) if dom.get(id).and_then(|n| n.attr("id")) == Some("p") => Some(id),
//!     _ => None,
//! }).unwrap();
//! assert_eq!(layout.visibility(p), Visibility::Visible);
//! assert!(layout.box_of(p).unwrap().height > 0.0);
//! ```

mod canvas_text;
mod drawings;
pub use canvas_text::{CanvasFont, CanvasTextMetrics, Segment, canvas_text};
pub use drawings::Drawings;
mod actionability;
mod areas;
mod boxes;
mod caret;
mod fonts;
mod images;
mod inline_svg;
mod intersection;
mod legible;
mod media;
mod metrics;
pub mod near;
mod paint;
mod svg;
mod svg_shapes;
mod svg_size;

use boxes::tree::{BoxId, Special, Tree};
use pageon_dom::{Dom, NodeId};

pub use actionability::{Reach, Visibility};
pub use boxes::tree::{ReuseStats, image_url};
pub use images::{
    Images, MAX_BYTES as MAX_IMAGE_BYTES, MAX_SIDE as MAX_IMAGE_SIDE, decode_image, image_size,
    is_image,
};
pub use intersection::{Bounds, Intersection, Margin};
pub use media::{css_supports, media_query};
pub use metrics::font_metrics;
pub use pageon_style::imports;
pub use paint::Pixmap;
pub use svg_shapes::Outline;

/// Whether a character closes what is before it: it follows a gap (the padding of a code
/// sample) without a space.
pub fn closes(c: char) -> bool {
    matches!(
        c,
        '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '}' | '”' | '’' | '»' | '。' | '，' | '、'
    )
}

/// Whether raised or lowered text that starts with `next` could be read as more digits of what
/// ends with `before`: the cents of a price, the mark of a footnote.
pub fn misread(before: Option<char>, next: Option<char>) -> bool {
    before.is_some_and(|c| c.is_ascii_digit() || matches!(c, '.' | ','))
        && next.is_some_and(|c| c.is_ascii_digit())
}

/// How text on the two sides of an element's edge is seen ([`Layout::joints`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Joint {
    /// As one run: `con<b>firm</b>ed`.
    RunsOn,
    /// One run, one side raised or lowered: `$4<sup>99</sup>`.
    Shifted,
    /// Apart: another line, box or cell, or a gap of the width of a space.
    Apart,
}

/// The size of a window in CSS pixels; as text `390x844`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "(u32, u32)", into = "(u32, u32)")]
pub struct Viewport {
    /// Width.
    pub width: u32,
    /// Height.
    pub height: u32,
}

impl Default for Viewport {
    fn default() -> Self {
        Self {
            width: 1280,
            height: 720,
        }
    }
}

impl Viewport {
    /// The longest side of a window, and of a picture of a page.
    pub const MAX_SIDE: u32 = 16_384;

    /// A window of this size, or why there is none.
    pub fn new(width: u32, height: u32) -> Result<Self, String> {
        let sides = 1..=Self::MAX_SIDE;
        if sides.contains(&width) && sides.contains(&height) {
            return Ok(Self { width, height });
        }
        Err(format!(
            "a window is 1 to {} px wide and high, not {width}x{height}",
            Self::MAX_SIDE
        ))
    }
}

impl TryFrom<(u32, u32)> for Viewport {
    type Error = String;

    fn try_from((width, height): (u32, u32)) -> Result<Self, String> {
        Self::new(width, height)
    }
}

impl From<Viewport> for (u32, u32) {
    fn from(v: Viewport) -> Self {
        (v.width, v.height)
    }
}

impl std::str::FromStr for Viewport {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let side = |n: &str| n.trim().parse().ok();
        let (width, height) = s
            .split_once(['x', 'X', '×'])
            .and_then(|(w, h)| side(w).zip(side(h)))
            .ok_or_else(|| format!("a window size is WIDTHxHEIGHT, e.g. 390x844, not {s:?}"))?;
        Self::new(width, height)
    }
}

impl std::fmt::Display for Viewport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}x{}", self.width, self.height)
    }
}

/// A box in CSS pixels, document coordinates.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Rect {
    /// Left.
    pub x: f32,
    /// Top.
    pub y: f32,
    /// Width.
    pub width: f32,
    /// Height.
    pub height: f32,
}

impl Rect {
    /// Area in square CSS px.
    pub fn area(&self) -> f32 {
        self.width.max(0.0) * self.height.max(0.0)
    }

    /// Intersection, if non-empty.
    pub fn intersect(&self, o: &Rect) -> Option<Rect> {
        let x0 = self.x.max(o.x);
        let y0 = self.y.max(o.y);
        let x1 = (self.x + self.width).min(o.x + o.width);
        let y1 = (self.y + self.height).min(o.y + o.height);
        (x1 > x0 && y1 > y0).then_some(Rect {
            x: x0,
            y: y0,
            width: x1 - x0,
            height: y1 - y0,
        })
    }
}

/// An author stylesheet supplied by the loader: the `<link>` node it belongs to and its text
/// (shared, and hashed once: layouts look a sheet up by it many times).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stylesheet {
    /// The `<link rel=stylesheet>` element.
    pub link: NodeId,
    css: std::sync::Arc<str>,
    hash: u64,
}

impl Stylesheet {
    /// The sheet of a `<link>`.
    pub fn new(link: NodeId, css: impl Into<std::sync::Arc<str>>) -> Self {
        let css = css.into();
        let hash = pageon_style::text_hash(&css);
        Self { link, css, hash }
    }

    /// Its CSS text.
    pub fn css(&self) -> &str {
        &self.css
    }

    /// A hash of its text (computed once).
    pub fn hash(&self) -> u64 {
        self.hash
    }
}

/// What a layout takes besides the document: the top layer, images and redactions.
#[derive(Debug, Clone, Copy, Default)]
pub struct LayoutOptions<'a> {
    /// Element scroll offsets (CSS px) to apply; each is clamped to the element's range.
    pub scroll: &'a [(NodeId, f64, f64)],
    /// Modal dialogs (opened by script) in the top layer.
    pub modals: &'a [NodeId],
    /// Images: known ones take part in layout with their natural sizes, and
    /// [`Layout::wanted_images`] lists the image URLs the document uses that are not known
    /// yet. `None`: no image is asked for.
    pub images: Option<&'a Images>,
    /// Strings drawn as bullets wherever they appear in text or values (secrets typed into
    /// the page), so they never reach pixels.
    pub redact: &'a [String],
    /// Custom elements whose definition ran (`:defined`), sorted; others are undefined.
    pub defined: &'a [NodeId],
    /// Styles computed on the document and kept up to date from its changes. Without them
    /// the layout styles the document itself (and keeps its styler for the next layout).
    pub styles: Option<&'a pageon_style::Styler>,
    /// Compute styles only, no boxes: enough for computed style values that do not depend on
    /// layout ([`Layout::style`]); boxes need a full layout ([`Layout::has_boxes`]).
    pub styles_only: bool,
    /// Lay out from scratch, without taking over the previous layout's state for unchanged
    /// boxes ([`Layout::again`]). The result is the same; tests compare the two.
    pub fresh: bool,
    /// What changed since the previous layout: subtrees without changes are taken as they
    /// were instead of being built again ([`Layout::again`]). `None`, or not
    /// [known](Damage::is_known): everything is built.
    pub damage: Option<&'a Damage>,
}

/// What changed in a document since its last layout: the nodes its style log names
/// (attributes, children and text, state) and the elements the styler gave new styles.
/// Record both as they happen, hand it to the next layout ([`LayoutOptions::damage`]) and
/// [`reset`](Damage::reset) it after that layout.
#[derive(Debug, Clone, Default)]
pub struct Damage {
    nodes: Vec<NodeId>,
    /// Of `nodes`, those in the document when recorded. A change to a node outside it (a
    /// subtree a script builds before inserting it) shows only once the node is inserted,
    /// which records its new parent; it is kept for that build (the node may have boxes from
    /// before it was taken out).
    connected: usize,
    restyled: Vec<pageon_style::Changed>,
    known: bool,
}

impl Damage {
    /// More changes than this and the next layout builds everything.
    const MAX: usize = 1 << 16;

    /// Records a style log of `dom` ([`Dom::take_style_changes`]).
    pub fn record(&mut self, dom: &Dom, changes: &[pageon_dom::StyleChange]) {
        use pageon_dom::StyleChange;
        let start = self.nodes.len();
        for c in changes {
            match c {
                StyleChange::Attribute { element, .. } | StyleChange::State { element } => {
                    self.nodes.push(*element);
                }
                StyleChange::Children { parent, .. } => self.nodes.push(*parent),
                StyleChange::Created(ids) => self.nodes.extend_from_slice(ids),
                // Sheets reach the layout through the styles they change.
                StyleChange::Sheets | StyleChange::Pointed | StyleChange::CreatedMany => {}
                StyleChange::All => self.unknown(),
            }
        }
        if let Some(new) = self.nodes.get(start..) {
            self.connected += new.iter().filter(|&&n| dom.is_connected(n)).count();
        }
        self.bound();
    }

    /// Records the elements a restyle gave new styles ([`pageon_style::Restyled::changed`]).
    pub fn record_restyle(&mut self, changed: &[pageon_style::Changed]) {
        self.restyled.extend_from_slice(changed);
        self.bound();
    }

    /// Nothing is known: the next layout builds everything.
    pub fn unknown(&mut self) {
        self.known = false;
        self.connected = 0;
        self.nodes.clear();
        self.restyled.clear();
    }

    /// After a layout: what changes from now on is known.
    pub fn reset(&mut self) {
        self.known = true;
        self.connected = 0;
        self.nodes.clear();
        self.restyled.clear();
    }

    /// Whether what changed is known (else the next layout builds everything).
    pub fn is_known(&self) -> bool {
        self.known
    }

    /// Whether nothing in the document changed (and that is known): the last layout stands.
    pub fn is_empty(&self) -> bool {
        self.known && self.connected == 0 && self.restyled.is_empty()
    }

    pub(crate) fn nodes(&self) -> &[NodeId] {
        &self.nodes
    }

    pub(crate) fn restyled(&self) -> &[pageon_style::Changed] {
        &self.restyled
    }

    fn bound(&mut self) {
        if self.nodes.len() + self.restyled.len() > Self::MAX {
            self.unknown();
        }
    }
}

/// The document's author sheets in cascade order (`<style>`, loaded `<link>`, adopted), each
/// with its [`pageon_style::sheet_hash`], text and `media` attribute (a print sheet applies only
/// to print, `(max-width: 600px)` only to narrow viewports).
pub fn author_sheets(
    dom: &Dom,
    loaded: &[Stylesheet],
    document: &str,
) -> Vec<(u64, String, String)> {
    use pageon_style::imports::placed;
    let mut out = Vec::new();
    for e in dom.traverse(dom.root()) {
        let pageon_dom::Edge::Enter(id) = e else {
            continue;
        };
        let Some(n) = dom.get(id) else { continue };
        let media = n.attr("media").unwrap_or_default().to_string();
        if n.is_html("style") {
            let text: String = dom.cssom_text(id).map_or_else(
                || {
                    dom.children(id)
                        .filter_map(|c| match dom.get(c).map(|n| &n.data) {
                            Some(pageon_dom::NodeData::Text(t)) => Some(t.as_str()),
                            _ => None,
                        })
                        .collect()
                },
                str::to_string,
            );
            let text = placed(&text, document, dom).into_owned();
            out.push((pageon_style::sheet_hash(&text, &media), text, media));
        } else if n.is_html("link") {
            let loaded = || loaded.iter().find(|s| s.link == id).map(Stylesheet::css);
            if let Some(css) = dom.cssom_text(id).or_else(loaded) {
                let css = placed(css, document, dom).into_owned();
                out.push((pageon_style::sheet_hash(&css, &media), css, media));
            }
        }
    }
    for css in dom.adopted(dom.root()) {
        out.push((pageon_style::text_hash(css), css.to_string(), String::new()));
    }
    out
}

/// A styler a layout made itself (no styles given), kept for the next layout of the page.
struct Own {
    styler: pageon_style::Styler,
    viewport: Viewport,
    base: String,
    /// The styles follow the containers of the layout before: they are laid out as they are.
    current: bool,
}

impl Own {
    fn restyle(&mut self, dom: &Dom, stylesheets: &[Stylesheet], opts: &LayoutOptions<'_>) {
        let sheets = author_sheets(dom, stylesheets, &self.base);
        self.styler.set_sheets(
            &sheets
                .iter()
                .map(|(h, s, m)| (*h, s.as_str(), m.as_str()))
                .collect::<Vec<_>>(),
        );
        let linked: Vec<(NodeId, &str)> = stylesheets.iter().map(|s| (s.link, s.css())).collect();
        self.styler.restyle_all_with(
            dom,
            pageon_style::Page {
                top_layer: opts.modals,
                defined: opts.defined,
                linked: &linked,
            },
        );
    }
}

/// How often one layout follows the sizes of query containers: a round settles one level of
/// nesting.
pub const CONTAINER_ROUNDS: usize = 8;

/// A laid-out document.
pub struct Layout {
    /// Which layout this is, of all this process made.
    serial: u64,
    tree: Tree,
    own: Option<Own>,
    viewport: Viewport,
    /// The viewport's scroll offset (CSS px). Boxes are laid out at 0,0; the offset applies
    /// to client coordinates, fixed boxes and painting.
    scroll: std::cell::Cell<(f32, f32)>,
    /// Boxes with `position: fixed`: they follow the viewport.
    fixed: foldhash::HashSet<BoxId>,
    /// The areas of image maps.
    areas: Vec<areas::Area>,
    /// Boxes with `position: sticky`, outer ones first.
    sticky: Vec<BoxId>,
    /// Paint children and stacking contexts built (on first paint or hit test: most layouts
    /// only answer geometry).
    painted: std::cell::Cell<bool>,
    /// CSS transforms resolved (on first use of a box's geometry, paint or hit test).
    transformed: std::cell::Cell<bool>,
    /// Boxes that clip their content (found on first use).
    clippers: std::cell::OnceCell<foldhash::HashMap<BoxId, actionability::Clip>>,
    error: Option<String>,
    /// SVGs the last paint did not draw in full.
    lost_svgs: usize,
    /// Laid out (not only styled).
    boxes: bool,
    /// A styles-only layout keeps the last laid-out tree (and its viewport) for the next
    /// layout to take over: reading a style between two layouts costs nothing then.
    held: Option<(Tree, Viewport)>,
    /// What the canvases show, for text that lies over one.
    drawings: std::cell::RefCell<Option<std::rc::Rc<drawings::Looks>>>,
    /// How far its texts stand out, as far as it was asked.
    contrasts: std::cell::RefCell<legible::Contrasts>,
    /// The document lies in a frame.
    framed: std::cell::Cell<bool>,
}

impl std::fmt::Debug for Layout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Layout")
            .field("viewport", &self.viewport)
            .finish_non_exhaustive()
    }
}

impl Layout {
    /// Styles and lays out `dom` at `viewport`, with extra author `stylesheets`; relative URLs in
    /// CSS resolve against `base_url` (`None`: `about:blank`).
    ///
    /// Never panics: a failure inside layout yields an empty layout (every node reports *not
    /// rendered*) and [`Layout::error`] says why.
    pub fn new(
        dom: &Dom,
        viewport: Viewport,
        stylesheets: &[Stylesheet],
        base_url: Option<&str>,
    ) -> Self {
        Self::new_with(dom, viewport, stylesheets, base_url, &[])
    }

    /// [`Layout::new`] with modal dialogs (opened by script) in the top layer.
    pub fn new_with(
        dom: &Dom,
        viewport: Viewport,
        stylesheets: &[Stylesheet],
        base_url: Option<&str>,
        modals: &[NodeId],
    ) -> Self {
        let opts = LayoutOptions {
            modals,
            ..LayoutOptions::default()
        };
        Self::with_options(dom, viewport, stylesheets, base_url, &opts)
    }

    /// [`Layout::new`] with [`LayoutOptions`]: the top layer, images and redactions.
    pub fn with_options(
        dom: &Dom,
        viewport: Viewport,
        stylesheets: &[Stylesheet],
        base_url: Option<&str>,
        opts: &LayoutOptions<'_>,
    ) -> Self {
        Self::again(dom, viewport, stylesheets, base_url, opts, None)
    }

    /// [`Layout::with_options`], reusing `prev` (a layout of the same page): without
    /// [`LayoutOptions::styles`], its styler (parsed sheets) styles the document again.
    pub fn again(
        dom: &Dom,
        viewport: Viewport,
        stylesheets: &[Stylesheet],
        base_url: Option<&str>,
        opts: &LayoutOptions<'_>,
        prev: Option<Layout>,
    ) -> Self {
        let mut l = Self::once(dom, viewport, stylesheets, base_url, opts, prev);
        for _ in 0..CONTAINER_ROUNDS {
            let Some(mut own) = l.own.take_if(|o| l.boxes && o.styler.asks_containers()) else {
                break;
            };
            own.current = own
                .styler
                .resize_containers(dom, |id| l.container_size(id))
                .is_some();
            let more = own.current;
            l.own = Some(own);
            if !more {
                break;
            }
            l = Self::once(dom, viewport, stylesheets, base_url, opts, Some(l));
        }
        l
    }

    /// Which layout this is: no other has the number, and only the viewport's scroll position
    /// ([`Layout::viewport_scroll`]) changes on a layout that keeps it.
    pub fn serial(&self) -> u64 {
        self.serial
    }

    /// The content box of a query container; none when it has no box.
    pub fn container_size(&self, id: NodeId) -> Option<(f32, f32)> {
        let node = &self.tree[self.bx(id)?];
        node.size_container()?;
        let display = node.primary_styles()?.slow_clone_display();
        if display.is_none() || display.is_contents() || display.is_inline_flow() {
            return None;
        }
        let l = node.unrounded_layout();
        let w = l.size.width - l.border.left - l.border.right - l.padding.left - l.padding.right;
        let h = l.size.height - l.border.top - l.border.bottom - l.padding.top - l.padding.bottom;
        Some((w.max(0.0), h.max(0.0)))
    }

    fn once(
        dom: &Dom,
        viewport: Viewport,
        stylesheets: &[Stylesheet],
        base_url: Option<&str>,
        opts: &LayoutOptions<'_>,
        prev: Option<Layout>,
    ) -> Self {
        let base = base_url
            .filter(|u| {
                u.starts_with("http://") || u.starts_with("https://") || u.starts_with("file://")
            })
            .unwrap_or("about:blank")
            .to_string();
        let mut own = None;
        // The last laid-out tree (a styles-only layout holds it), and the last styles-only
        // tree. A failed layout is not held: it leaves nothing to take over.
        let (laid, styled, prev_own) = match prev {
            Some(p) if p.boxes => (
                p.error.is_none().then_some((p.tree, p.viewport)),
                None,
                p.own,
            ),
            Some(p) => (p.held, Some(p.tree), p.own),
            None => (None, None, None),
        };
        // Another viewport leaves nothing to take over either (ids still kept).
        let reuse =
            !opts.fresh && !opts.styles_only && laid.as_ref().is_some_and(|(_, v)| *v == viewport);
        let (recycle, held) = if opts.styles_only {
            (styled, laid)
        } else {
            (laid.map(|(t, _)| t).or(styled), None)
        };
        if opts.styles.is_none() {
            let mut kept = prev_own
                .filter(|o| o.viewport == viewport && o.base == base)
                .unwrap_or_else(|| Own {
                    styler: pageon_style::Styler::with_metrics(
                        viewport.width as f32,
                        viewport.height as f32,
                        &base,
                        font_metrics(),
                    ),
                    viewport,
                    base: base.clone(),
                    current: false,
                });
            if !std::mem::take(&mut kept.current) {
                kept.restyle(dom, stylesheets, opts);
            }
            own = Some(kept);
        }
        let styler = opts
            .styles
            .or(own.as_ref().map(|o| &o.styler))
            .unwrap_or_else(|| unreachable!("a styler was made above"));
        let build = boxes::tree::Build {
            recycle: std::cell::RefCell::new(recycle),
            reuse,
            styler,
            images: opts.images,
            redact: opts.redact,
            base: &base,
            viewport,
            ids: std::cell::RefCell::new(None),
            damage: opts.damage,
        };
        let built = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if opts.styles_only {
                let mut tree = Tree::build(dom, &build);
                tree.finish();
                return tree;
            }
            let mut tree = boxes::lay_out(dom, &build);
            // Decoded images now: the URLs a page wants are known right after layout.
            boxes::paint::resolve_images(&mut tree);
            tree
        }));
        let mut boxes = !opts.styles_only;
        let (mut tree, error) = match built {
            Ok(t) => (t, None),
            Err(e) => {
                let why = e
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| e.downcast_ref::<&str>().map(|s| (*s).to_string()))
                    .unwrap_or_else(|| "unknown".into());
                // The views still ask what is hidden: the styles answer. Without even those
                // nothing counts as rendered.
                boxes = false;
                let styled = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let mut tree = Tree::build(dom, &build);
                    tree.finish();
                    tree
                }));
                (
                    styled.unwrap_or_else(|_| Tree::empty()),
                    Some(format!("layout failed: {why}")),
                )
            }
        };
        tree.modal = opts.modals.last().copied();
        use style::computed_values::position::T as Position;
        let mut fixed = foldhash::HashSet::default();
        let mut sticky = Vec::new();
        for n in tree.nodes.iter().filter(|n| n.is_element()) {
            match n.primary_styles().map(|s| s.slow_clone_position()) {
                Some(Position::Fixed) if boxes::fixed_to_viewport(&tree, n) => {
                    fixed.insert(n.id);
                }
                Some(Position::Sticky) => sticky.push(n.id),
                _ => {}
            }
        }
        sticky.sort_by_key(|&b| (tree[b].depth, b));
        static MADE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let mut l = Self {
            serial: MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            areas: if tree.book.maps {
                areas::find(dom)
            } else {
                Vec::new()
            },
            tree,
            own,
            viewport,
            scroll: std::cell::Cell::default(),
            fixed,
            sticky,
            painted: std::cell::Cell::new(false),
            transformed: std::cell::Cell::new(false),
            clippers: std::cell::OnceCell::new(),
            error,
            lost_svgs: 0,
            boxes,
            held,
            drawings: Default::default(),
            contrasts: Default::default(),
            framed: Default::default(),
        };
        if l.boxes {
            l.apply_scroll(opts.scroll);
            l.stick();
        }
        l
    }

    /// The tree, ready to paint and hit test.
    fn paint_tree(&self) -> &Tree {
        let tree = self.transformed_tree();
        if self.boxes && !self.painted.replace(true) {
            boxes::paint::prepare(tree);
        }
        tree
    }

    /// The tree with each box's CSS transform resolved.
    fn transformed_tree(&self) -> &Tree {
        if self.boxes && !self.transformed.replace(true) {
            boxes::paint::resolve_transforms(&self.tree);
        }
        &self.tree
    }

    /// Applies element scroll offsets, each clamped to its element's range.
    fn apply_scroll(&mut self, offsets: &[(NodeId, f64, f64)]) {
        for &(id, x, y) in offsets {
            let Some((mx, my)) = self.scroll_range(id) else {
                continue;
            };
            let Some(b) = self.tree.by_dom.get(id) else {
                continue;
            };
            let (x, y) = ((x as f32).clamp(0.0, mx), (y as f32).clamp(0.0, my));
            self.tree.book.touched.borrow_mut().push(b);
            let node = &mut self.tree.nodes[b];
            match &mut node.special {
                // A textarea scrolls its text.
                Special::TextInput(t) if t.multiline => t.scroll = y,
                _ => node.layout.scroll = kurbo::Vec2::new(f64::from(x), f64::from(y)),
            }
        }
    }

    /// What this layout took over from the previous one ([`Layout::again`]): boxes whose
    /// layout state was reused or laid out fresh, inline formatting contexts shaped or kept.
    pub fn reuse_stats(&self) -> ReuseStats {
        self.tree.stats
    }

    /// The box tree, one line per box (for debugging tests).
    #[doc(hidden)]
    pub fn debug_boxes(&self) -> String {
        use std::fmt::Write as _;
        let mut out = String::new();
        for n in &self.tree.nodes {
            if n.kind == boxes::tree::Kind::Vacant {
                continue;
            }
            let _ = writeln!(
                out,
                "{:?} {:?} <{}> dom={:?} parent={:?} children={:?} layout={:?} inline={} special={} text={:?} rect={:?}",
                n.dom.map(|d| d.index()),
                n.kind,
                n.tag,
                n.dom,
                n.parent.map(|p| self.tree.nodes[p].dom),
                n.children
                    .iter()
                    .map(|&c| self.tree.nodes[c].dom)
                    .collect::<Vec<_>>(),
                n.layout_children.borrow().as_ref().map(|l| l.len()),
                n.inline_layout.is_some(),
                !matches!(n.special, boxes::tree::Special::None),
                n.text,
                (n.layout.layout.location, n.layout.layout.size),
            );
            let _ = writeln!(
                out,
                "   {:?} unrounded={:?} scroll={:?} hoisted={:?} cb={:?} flags={:?} depth={} sig={}",
                n.dom.map(|d| d.index()),
                (n.layout.unrounded.location, n.layout.unrounded.size),
                n.layout.scroll,
                n.hoisted_children.borrow().len(),
                n.oof_containing_block.get().map(|c| self.tree.nodes[c].dom),
                n.flags,
                n.depth,
                n.sig != 0,
            );
        }
        out
    }

    /// Box ids the layout keeps for the next one (by key and free): bounded by the largest
    /// tree so far. For tests.
    #[doc(hidden)]
    pub fn box_ids_held(&self) -> usize {
        self.tree.ids.held()
    }

    /// Whether this layout has boxes (it was not made with [`LayoutOptions::styles_only`]),
    /// or could not have them ([`Self::error`]): laying out again would give no more.
    pub fn has_boxes(&self) -> bool {
        self.boxes || self.error.is_some()
    }

    /// Whether a computed style value of `property` depends on layout (a used value: sizes,
    /// margins, padding, insets, grid tracks, origins), so a styles-only layout cannot give it.
    pub fn needs_boxes(property: &str) -> bool {
        const USED: [&str; 13] = [
            "width",
            "height",
            "margin",
            "padding",
            "inset",
            "top",
            "right",
            "bottom",
            "left",
            "grid-template",
            "transform",
            "transform-origin",
            "perspective-origin",
        ];
        // Absolute once computed: border, outline and rule widths, the font size.
        const ABSOLUTE: [&str; 3] = ["outline-width", "column-rule-width", "font-size"];
        if ABSOLUTE.contains(&property)
            || (property.starts_with("border-") && property.ends_with("-width"))
        {
            return false;
        }
        USED.iter().any(|p| property.starts_with(p))
            || property.ends_with("-size")
            || property.contains("width")
            || property.contains("height")
    }

    /// Why layout is unavailable, if it failed on this document.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Image URLs the document uses that the [`Images`] in [`LayoutOptions`] did not know
    /// (document order; empty without images).
    pub fn wanted_images(&self) -> &[String] {
        &self.tree.wanted
    }

    /// How many known images this layout applied.
    pub fn applied_images(&self) -> usize {
        self.tree.applied
    }

    /// The viewport.
    pub fn viewport(&self) -> Viewport {
        self.viewport
    }

    /// The box of a document node.
    fn bx(&self, id: NodeId) -> Option<BoxId> {
        self.tree.by_dom.get(id)
    }

    /// The border box of a rendered element in document coordinates (`None` for text and
    /// nodes that are not rendered; an element with `display: none` has an empty box). A box
    /// fixed to the viewport moves with the viewport's scroll.
    pub fn box_of(&self, id: NodeId) -> Option<Rect> {
        if !self.areas.is_empty()
            && let Some(r) = self.area_box(id)
        {
            return Some(r);
        }
        let mut r = self.raw_box(id)?;
        if self.is_fixed(id) {
            let (sx, sy) = self.scroll.get();
            r.x += sx;
            r.y += sy;
        }
        Some(r)
    }

    /// The border box relative to the viewport, as scripts see it (`getBoundingClientRect`).
    pub fn client_rect(&self, id: NodeId) -> Option<Rect> {
        let mut r = self.box_of(id)?;
        let (sx, sy) = self.scroll.get();
        r.x -= sx;
        r.y -= sy;
        Some(r)
    }

    /// The boxes of an element relative to the viewport (`getClientRects`): one for each line of
    /// an inline element, none for one without a box.
    pub fn client_rects(&self, id: NodeId) -> Vec<Rect> {
        let Some(b) = self.bx(id) else {
            return Vec::new();
        };
        if self.tree[b]
            .display_style()
            .is_none_or(|d| d.is_none() || d.is_contents())
        {
            return Vec::new();
        }
        // An inline element without content has a box, though an empty one.
        let whole = self.client_rect(id).unwrap_or_default();
        let lines = boxes::line_boxes(&self.tree, b).filter(|l| l.len() > 1);
        let Some((mut lines, from)) = lines.zip(boxes::border_box(&self.tree, b)) else {
            return vec![whole];
        };
        for r in &mut lines {
            r.x += whole.x - from.x;
            r.y += whole.y - from.y;
        }
        lines
    }

    /// Whether the element or an ancestor has `position: fixed` (its box follows the viewport).
    pub fn is_fixed(&self, id: NodeId) -> bool {
        self.bx(id).is_some_and(|b| self.box_fixed(b))
    }

    fn box_fixed(&self, b: BoxId) -> bool {
        if self.fixed.is_empty() {
            return false;
        }
        std::iter::successors(Some(b), |&c| self.tree[c].parent).any(|c| self.fixed.contains(&c))
    }

    /// The viewport's scroll offset (CSS px).
    pub fn viewport_scroll(&self) -> (f32, f32) {
        self.scroll.get()
    }

    /// The largest viewport scroll offset: the document size less the viewport.
    pub fn viewport_range(&self) -> (f32, f32) {
        let (w, h) = self.document_size();
        (
            (w - self.viewport.width as f32).max(0.0),
            (h - self.viewport.height as f32).max(0.0),
        )
    }

    /// Scrolls the viewport to `x, y` (clamped to its range) and returns the applied offset.
    /// Costs no layout.
    pub fn set_viewport_scroll(&self, x: f32, y: f32) -> (f32, f32) {
        let (mx, my) = self.viewport_range();
        let v = (x.clamp(0.0, mx), y.clamp(0.0, my));
        if self.scroll.replace(v) != v {
            self.stick();
        }
        v
    }

    /// Moves the sticky boxes to where they are at the scroll position.
    fn stick(&self) {
        if self.sticky.is_empty() || !self.boxes {
            return;
        }
        let (x, y) = self.scroll.get();
        let size = (
            f64::from(self.viewport.width),
            f64::from(self.viewport.height),
        );
        let scroll = kurbo::Vec2::new(f64::from(x), f64::from(y));
        if boxes::sticky::place(&self.tree, &self.sticky, size, scroll) {
            // What was worked out with their old places.
            self.transformed.set(false);
            for n in &self.tree.nodes {
                if let Some(s) = n.stacking_context.get() {
                    s.moved();
                }
            }
        }
    }

    /// The largest scroll offset of a scroll container (`overflow` `auto`, `scroll` or `hidden`
    /// on either axis, or a `<textarea>`); `None` for other elements, and for the root element
    /// and a body whose `overflow` is the viewport's.
    pub fn scroll_range(&self, id: NodeId) -> Option<(f32, f32)> {
        let node = &self.tree[self.bx(id)?];
        let style = node.primary_styles()?;
        let scrolls = |o: style::values::computed::Overflow| {
            o.is_scrollable() || o == style::values::computed::Overflow::Hidden
        };
        let b = style.get_box();
        if let Special::TextInput(t) = &node.special
            && t.multiline
        {
            let text = t.layout.height();
            return Some((
                0.0,
                (text - node.final_layout().content_box_height()).max(0.0),
            ));
        }
        if (!scrolls(b.overflow_x) && !scrolls(b.overflow_y))
            || boxes::paint::propagates_overflow(&self.tree, node)
        {
            return None;
        }
        let l = node.final_layout();
        Some((l.scroll_width(), l.scroll_height()))
    }

    /// The scroll offset applied to an element (0,0 for elements that do not scroll).
    pub fn scroll_of(&self, id: NodeId) -> (f32, f32) {
        let Some(b) = self.bx(id) else {
            return (0.0, 0.0);
        };
        let n = &self.tree[b];
        if let Special::TextInput(t) = &n.special
            && t.multiline
        {
            return (0.0, t.scroll);
        }
        (n.layout.scroll.x as f32, n.layout.scroll.y as f32)
    }

    fn raw_box(&self, id: NodeId) -> Option<Rect> {
        let b = self.bx(id)?;
        let node = &self.tree[b];
        if !node.is_element() {
            return None;
        }
        // Not rendered (`display: none`): an empty box, as in Chromium.
        if node.display_style().is_none_or(|d| d.is_none()) {
            return Some(Rect::default());
        }
        // Also a shape that is not painted has an empty box.
        if node.in_svg {
            return Some(self.shape_box(id).unwrap_or_default());
        }
        let rect = boxes::border_box(self.transformed_tree(), b)?;
        // A scrolled element's own box does not move; its content does.
        let own = node.scroll_offset();
        let rect = Rect {
            x: rect.x + own.x as f32,
            y: rect.y + own.y as f32,
            ..rect
        };
        self.with_cells(id, rect, |c| self.raw_box(c))
    }

    /// The border box in the document where nothing is scrolled or transformed.
    pub fn offset_box(&self, id: NodeId) -> Option<Rect> {
        let b = self.bx(id)?;
        let node = &self.tree[b];
        if !node.is_element() {
            return None;
        }
        if node.display_style().is_none_or(|d| d.is_none()) {
            return Some(Rect::default());
        }
        if node.in_svg {
            return None;
        }
        let rect = boxes::offset_box(&self.tree, b)?;
        self.with_cells(id, rect, |c| self.offset_box(c))
    }

    /// The box `rect` of an element. Table rows and row groups are laid out through their
    /// cells: their box is the union of their children's, as in Chromium.
    fn with_cells(
        &self,
        id: NodeId,
        rect: Rect,
        of: impl Fn(NodeId) -> Option<Rect>,
    ) -> Option<Rect> {
        if rect.area() > 0.0 {
            return Some(rect);
        }
        let node = &self.tree[self.bx(id)?];
        let display = self.style(id, "display").unwrap_or_default();
        if matches!(
            display.as_str(),
            "table-row" | "table-row-group" | "table-header-group" | "table-footer-group"
        ) {
            let union = node
                .children
                .iter()
                .filter_map(|&c| self.tree[c].dom)
                .filter_map(of)
                .filter(|c| c.area() > 0.0)
                .reduce(|a, c| {
                    let (x0, y0) = (a.x.min(c.x), a.y.min(c.y));
                    let (x1, y1) = (
                        (a.x + a.width).max(c.x + c.width),
                        (a.y + a.height).max(c.y + c.height),
                    );
                    Rect {
                        x: x0,
                        y: y0,
                        width: x1 - x0,
                        height: y1 - y0,
                    }
                });
            if union.is_some() {
                return union;
            }
        }
        Some(rect)
    }

    fn snapshot_source(&self, id: NodeId) -> Option<&style::properties::ComputedValues> {
        let node = &self.tree[self.bx(id)?];
        if !node.is_element() {
            return None;
        }
        Some(node.primary_styles()?)
    }

    /// Snapshot columns in wire order: display, visibility, opacity, pointer-events,
    /// cursor, position, z-index and overflow.
    pub fn snapshot_styles(&self, id: NodeId) -> Option<[String; 8]> {
        self.snapshot_source(id)
            .map(boxes::resolved::snapshot_styles)
    }

    /// Read the same columns across many elements of this layout. Drop the reader
    /// after the snapshot. Geometry and clipping remain specific to each element.
    pub fn snapshot_style_reader(
        &self,
    ) -> impl FnMut(NodeId) -> Option<std::rc::Rc<[String; 8]>> + '_ {
        use std::{collections::HashMap, rc::Rc};
        // The layout keeps every computed style alive and immutable throughout
        // this borrow. Addresses are identity keys only, never dereferenced.
        let mut rows = HashMap::new();
        move |id| {
            let style = self.snapshot_source(id)?;
            let key = std::ptr::from_ref(style);
            if let Some(row) = rows.get(&key) {
                return Some(Rc::clone(row));
            }
            let row = Rc::new(boxes::resolved::snapshot_styles(style));
            // Pages with a unique style per element need no second full index.
            if rows.len() < 256 {
                rows.insert(key, Rc::clone(&row));
            }
            Some(row)
        }
    }

    /// Whether the element's content runs on with its neighbours' (`display` `inline`,
    /// `contents` or `none`): a typed read for hot paths such as accessible names.
    pub fn runs_inline(&self, id: NodeId) -> Option<bool> {
        use style::values::computed::Display;
        let node = &self.tree[self.bx(id)?];
        if !node.is_element() {
            return None;
        }
        let d = node.primary_styles()?.slow_clone_display();
        Some(d == Display::inline() || d.is_contents() || d.is_none())
    }

    /// Whether the element draws a line through its text (`<s>`, `<del>`, an old price).
    pub fn strikes(&self, id: NodeId) -> bool {
        use style::values::computed::TextDecorationLine;
        self.bx(id)
            .map(|b| &self.tree[b])
            .filter(|n| n.is_element())
            .and_then(|n| n.primary_styles())
            .is_some_and(|s| {
                s.get_text()
                    .text_decoration_line
                    .contains(TextDecorationLine::LINE_THROUGH)
            })
    }

    /// How a person sees the element's text beside the text before and after it.
    pub fn joints(&self, id: NodeId) -> Option<[Joint; 2]> {
        use style::values::generics::length::GenericMargin;
        let style = self.tree[self.bx(id)?].primary_styles()?;
        let display = style.slow_clone_display();
        if display.is_contents() || display.is_none() {
            return Some([Joint::RunsOn; 2]);
        }
        // Boxes in a line and floats (a drop cap) touch their neighbours, unless they are given
        // a width.
        let in_line = display.outside() == style::values::specified::box_::DisplayOutside::Inline
            || style.get_box().get_float().is_floating();
        let plain = display == style::values::computed::Display::inline();
        if !in_line || !plain && !style.get_position().width.is_auto() {
            return Some([Joint::Apart; 2]);
        }
        let shifted = boxes::parley_style::vertical_align(style) != parley::VerticalAlign::BASELINE;
        // About half a space: letters moved by a pixel or two are still one word.
        let gap = style.get_font().font_size.used_size.0.px() * 0.15;
        let (margin, padding) = (style.get_margin(), style.get_padding());
        let side = |m: &style::values::computed::Margin, p: f32| {
            let m = match m {
                GenericMargin::LengthPercentage(m) => m.to_length().map_or(0.0, |l| l.px()),
                _ => 0.0,
            };
            if m + p > gap {
                Joint::Apart
            } else if shifted {
                Joint::Shifted
            } else {
                Joint::RunsOn
            }
        };
        let px = |p: &style::values::computed::NonNegativeLengthPercentage| {
            p.0.to_length().map_or(0.0, |l| l.px())
        };
        Some([
            side(&margin.margin_left, px(&padding.padding_left)),
            side(&margin.margin_right, px(&padding.padding_right)),
        ])
    }

    /// Whether the element's box starts a line of its own or is a flex or grid item. Floats and
    /// boxes in a line (`inline-block`) are not apart.
    pub fn stands_apart(&self, id: NodeId) -> bool {
        use style::values::specified::box_::DisplayOutside;
        self.bx(id)
            .map(|b| &self.tree[b])
            .filter(|n| n.is_element())
            .and_then(|n| n.primary_styles())
            .is_some_and(|s| {
                let b = s.get_box();
                b.get_display().outside() == DisplayOutside::Block && !b.get_float().is_floating()
            })
    }

    /// [`Self::generated`], without what a person does not see: text in no colour or size,
    /// transparent, clipped away or beside the page.
    pub fn generated_shown(&self, id: NodeId) -> [Option<String>; 2] {
        let texts = self.generated(id);
        let Some(b) = self.bx(id).filter(|_| texts.iter().any(Option::is_some)) else {
            return [None, None];
        };
        let pseudos = [self.tree[b].before, self.tree[b].after];
        let seen = |pe: BoxId| {
            let n = &self.tree[pe];
            let Some(s) = n.primary_styles() else {
                return false;
            };
            let text = s.get_inherited_text();
            let color = text
                ._webkit_text_fill_color
                .resolve_to_absolute(&text.color);
            let painted = color.alpha > 0.01 || !text.text_shadow.0.is_empty();
            let sized = s.get_font().font_size.used_size().px() >= 1.0;
            if !painted || !sized || s.get_effects().opacity <= 0.01 {
                return false;
            }
            if boxes::is_non_atomic_inline(n) || !self.boxes {
                return true;
            }
            boxes::border_box(self.transformed_tree(), pe).is_none_or(|r| {
                let clipped = self.clip_of(n).is_some() && (r.width <= 1.0 || r.height <= 1.0);
                !clipped && r.x + r.width > 1.0 && r.y + r.height > 1.0
            })
        };
        let mut pseudos = pseudos.into_iter();
        texts.map(|t| {
            let pe = pseudos.next().flatten()?;
            t.filter(|_| seen(pe)).map(|(t, _)| t)
        })
    }

    /// The text an element's `::before` and `::after` add to its accessible name, and whether
    /// each pseudo-element is a block: the alternative text after `/` when there is one, else
    /// the generated strings. Counters and quotes add nothing yet.
    pub fn generated(&self, id: NodeId) -> [Option<(String, bool)>; 2] {
        use style::computed_values::visibility::T as Vis;
        use style::values::computed::{Content, ContentItem, Display};
        let Some(b) = self.bx(id) else {
            return [None, None];
        };
        let node = &self.tree[b];
        [node.before, node.after].map(|pe| {
            let st = self.tree[pe?].primary_styles()?;
            if st.slow_clone_visibility() != Vis::Visible {
                return None;
            }
            let Content::Items(data) = &st.get_counters().content else {
                return None;
            };
            let items = if data.alt_start < data.items.len() {
                &data.items[data.alt_start..]
            } else {
                &data.items[..]
            };
            let text: String = items
                .iter()
                .filter_map(|i| match i {
                    ContentItem::String(s) => Some(&**s),
                    _ => None,
                })
                .collect();
            let d = st.slow_clone_display();
            Some((text, !(d == Display::inline() || d.is_contents())))
        })
    }

    /// The element's `text-transform` case: `uppercase`, `lowercase` or `capitalize`.
    pub fn text_case(&self, id: NodeId) -> Option<&'static str> {
        use style::values::specified::text::TextTransformCase;
        let node = &self.tree[self.bx(id)?];
        if !node.is_element() {
            return None;
        }
        match node.primary_styles()?.slow_clone_text_transform().case() {
            TextTransformCase::Uppercase => Some("uppercase"),
            TextTransformCase::Lowercase => Some("lowercase"),
            TextTransformCase::Capitalize => Some("capitalize"),
            _ => None,
        }
    }

    /// The resolved value of a CSS property (`getComputedStyle`: computed, or used for sizes
    /// and positions), e.g. `display`, `opacity`, `width`.
    pub fn style(&self, id: NodeId, property: &str) -> Option<String> {
        let b = self.bx(id)?;
        if !self.tree[b].is_element() {
            return None;
        }
        boxes::resolved::value(&self.tree, b, property).filter(|v| !v.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A failed layout leaves nothing to take over: the next one starts fresh.
    #[test]
    fn no_reuse_after_a_failed_layout() {
        let dom =
            pageon_dom::parse_document("<p>one</p><p>two</p>", pageon_dom::ParseOptions::default());
        let vp = Viewport::default();
        let mut styler = pageon_style::Styler::with_metrics(
            vp.width as f32,
            vp.height as f32,
            "about:blank",
            font_metrics(),
        );
        styler.restyle_all_with(&dom, pageon_style::Page::default());
        let opts = LayoutOptions {
            styles: Some(&styler),
            ..LayoutOptions::default()
        };
        // Control: an unchanged document is taken over.
        let first = Layout::again(&dom, vp, &[], None, &opts, None);
        let mut failed = Layout::again(&dom, vp, &[], None, &opts, Some(first));
        assert!(failed.reuse_stats().reused > 0);
        failed.error = Some("layout failed: injected".into());
        let next = Layout::again(&dom, vp, &[], None, &opts, Some(failed));
        assert!(next.error().is_none());
        assert_eq!(next.reuse_stats().reused, 0);
        assert!(next.reuse_stats().fresh > 0);
    }

    /// A style read between two layouts (a styles-only layout) does not cost the next
    /// layout its take-over.
    #[test]
    fn a_styles_only_layout_keeps_the_take_over() {
        let dom =
            pageon_dom::parse_document("<p>one</p><p>two</p>", pageon_dom::ParseOptions::default());
        let vp = Viewport::default();
        let mut styler = pageon_style::Styler::with_metrics(
            vp.width as f32,
            vp.height as f32,
            "about:blank",
            font_metrics(),
        );
        styler.restyle_all_with(&dom, pageon_style::Page::default());
        let opts = LayoutOptions {
            styles: Some(&styler),
            ..LayoutOptions::default()
        };
        let styles_only = LayoutOptions {
            styles_only: true,
            ..opts
        };
        let first = Layout::again(&dom, vp, &[], None, &opts, None);
        let styled = Layout::again(&dom, vp, &[], None, &styles_only, Some(first));
        let styled = Layout::again(&dom, vp, &[], None, &styles_only, Some(styled));
        let next = Layout::again(&dom, vp, &[], None, &opts, Some(styled));
        assert!(next.reuse_stats().reused > 0);
        assert_eq!(next.reuse_stats().fresh, 0);
    }

    /// A restyle of every element that leaves layout's values alone (a color on the root)
    /// takes the boxes over: styles are compared by their structs, not their address.
    #[test]
    fn a_paint_only_restyle_of_the_root_takes_the_boxes_over() {
        let mut dom =
            pageon_dom::parse_document("<p>one</p><p>two</p>", pageon_dom::ParseOptions::default());
        let vp = Viewport::default();
        let mut styler = pageon_style::Styler::with_metrics(
            vp.width as f32,
            vp.height as f32,
            "about:blank",
            font_metrics(),
        );
        styler.restyle_all_with(&dom, pageon_style::Page::default());
        let first = Layout::again(
            &dom,
            vp,
            &[],
            None,
            &LayoutOptions {
                styles: Some(&styler),
                ..LayoutOptions::default()
            },
            None,
        );
        let html = dom
            .children(dom.root())
            .find(|&id| dom.get(id).is_some_and(|n| n.is_html("html")))
            .unwrap_or_else(|| unreachable!("parsed documents have <html>"));
        let _ = dom.set_attr(html, "style", "color:#c03");
        styler.restyle_all_with(&dom, pageon_style::Page::default());
        let next = Layout::again(
            &dom,
            vp,
            &[],
            None,
            &LayoutOptions {
                styles: Some(&styler),
                ..LayoutOptions::default()
            },
            Some(first),
        );
        let stats = next.reuse_stats();
        assert!(stats.reused > 0, "{stats:?}");
        assert!(stats.kept > 0, "{stats:?}");
    }
}
