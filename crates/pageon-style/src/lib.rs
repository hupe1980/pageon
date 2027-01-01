//! CSS styling of pageon's document with Stylo, directly on its tree: style data is kept beside
//! the nodes (by node id), so nothing is copied into a second tree.

mod containers;
mod declarations;
mod ends;
mod has;
mod hints;
pub mod imports;
mod node;
mod state;

use std::cell::Cell;

use pageon_dom::{Dom, Edge, NodeData, NodeId, StyleChange};
use selectors::matching::ElementSelectorFlags;
use style::context::{
    QuirksMode, RegisteredSpeculativePainter, RegisteredSpeculativePainters, SharedStyleContext,
    StyleContext, ThreadLocalStyleContext,
};
use style::device::Device;
use style::device::servo::{FontMetricsProvider, MediaData};
use style::dom::{TElement, TNode};
use style::font_metrics::FontMetrics;
use style::global_style_data::GLOBAL_STYLE_DATA;
use style::invalidation::element::restyle_hints::RestyleHint;
use style::invalidation::stylesheets::StylesheetInvalidationSet;
use style::media_queries::{MediaList, MediaType};
use style::properties::ComputedValues;
use style::properties::style_structs::Font;
use style::queries::values::{
    PrefersColorScheme, PrefersContrast, PrefersReducedMotion, PrefersReducedTransparency,
};
use style::selector_parser::{PseudoElement, RestyleDamage, SnapshotMap};
use style::servo::media_features::PointerCapabilities;
use style::servo_arc::Arc;
use style::shared_lock::{SharedRwLock, StylesheetGuards};
use style::stylesheets::{
    AllowImportRules, DocumentStyleSheet, Origin, Stylesheet, StylesheetContents, UrlExtraData,
};
use style::stylist::{RuleInclusion, Stylist};
use style::thread_state::ThreadState;
use style::traversal::{DomTraversal, recalc_style_at};
use style::traversal_flags::TraversalFlags;
use style::values::computed::font::QueryFontMetricsFlags;
use style::values::computed::{CSSPixelLength, Length, font::GenericFontFamily};
use style_dom::ElementState;

pub use declarations::{Declarations, longhands, selector_text};
pub use ends::Started;
use node::{Handle, N, Slot, Tree};
pub use state::matches_pseudo_class;

/// pageon's user-agent sheet, beside the engine's default one: form controls, the top layer,
/// popovers and other things pageon renders its own way.
pub const UA_CSS: &str = include_str!("ua.css");
/// The HTML user-agent stylesheet (Servo's; MPL-2.0, see its header).
const HTML_CSS: &str = include_str!("html.css");

/// Font metrics for `ex`, `ch` and friends without fonts: the CSS defaults.
#[derive(Debug)]
struct Metrics;

impl FontMetricsProvider for Metrics {
    fn query_font_metrics(
        &self,
        _vertical: bool,
        _font: &Font,
        _base_size: CSSPixelLength,
        _flags: QueryFontMetricsFlags,
    ) -> FontMetrics {
        FontMetrics::default()
    }

    fn base_size_for_generic(&self, generic: GenericFontFamily) -> Length {
        Length::new(if generic == GenericFontFamily::Monospace {
            13.0
        } else {
            16.0
        })
    }
}

struct NoPainters;

impl RegisteredSpeculativePainters for NoPainters {
    fn get(&self, _name: &style::Atom) -> Option<&dyn RegisteredSpeculativePainter> {
        None
    }
}

/// What styles read that the document does not hold: the top layer (open modal dialogs) and
/// the custom elements whose definitions ran.
#[derive(Debug, Default, Clone, Copy)]
pub struct Page<'a> {
    /// Elements in the top layer.
    pub top_layer: &'a [NodeId],
    /// Defined custom elements (`:defined`), sorted.
    pub defined: &'a [NodeId],
    /// Loaded stylesheets of `<link>` elements (for those in shadow trees).
    pub linked: &'a [(NodeId, &'a str)],
}

/// Elements' states before a change.
type States = std::collections::HashMap<NodeId, ElementState>;

/// What one restyle did.
#[derive(Debug, Default, Clone)]
pub struct Restyled {
    /// Elements whose style was computed.
    pub styled: usize,
    /// Elements whose styles were replaced, in traversal order: what a layout has to look at
    /// again (Stylo's restyle damage, read and cleared once per restyle).
    pub changed: Vec<Changed>,
    /// The animations and transitions that started.
    pub started: Vec<Started>,
    /// Why every element was restyled (`None`: only what the changes reach).
    pub full: Option<Full>,
}

/// Why a restyle took every element instead of what the changes reach.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Full {
    /// The styler is new: nothing was styled before.
    New,
    /// The top layer (open modal dialogs) changed.
    TopLayer,
    /// The change log says so ([`StyleChange::All`]: a new document, or more changes than it
    /// keeps).
    Log,
}

/// A pseudo-element that generates content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pseudo {
    /// `::before`
    Before,
    /// `::after`
    After,
}

impl Pseudo {
    const ALL: [Self; 2] = [Self::Before, Self::After];

    fn selector(self) -> PseudoElement {
        match self {
            Self::Before => PseudoElement::Before,
            Self::After => PseudoElement::After,
        }
    }

    /// Its selector.
    pub fn name(self) -> &'static str {
        match self {
            Self::Before => "::before",
            Self::After => "::after",
        }
    }
}

/// An element whose styles a restyle replaced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Changed {
    /// The element.
    pub element: NodeId,
    /// Whether layout can differ (else only painting: a color, an outline).
    pub layout: bool,
}

/// Styles a document: the stylist with the user-agent and author sheets, and the style data
/// of every element.
pub struct Styler {
    stylist: Stylist,
    guard: SharedRwLock,
    snapshots: SnapshotMap,
    slots: Vec<Slot>,
    url: UrlExtraData,
    /// The author sheets in cascade order.
    authors: Vec<Author>,
    /// The attributes some sheet reads with `attr()`.
    attrs: std::collections::HashSet<String>,
    /// The styler is new: the next sync restyles everything.
    all: bool,
    top_layer: Vec<NodeId>,
    defined: Vec<NodeId>,
    /// The states some sheet reads.
    reads: ElementState,
    /// Elements whose state can change without a change to them.
    controls: std::collections::HashSet<NodeId>,
    /// The options of the select looked at last.
    shown: ShownOptions,
    /// The elements pointed at, with their ancestors, when last looked at.
    pointed: Vec<NodeId>,
    /// What the last sheet changes can reach, until the next traversal.
    resheeted: StylesheetInvalidationSet,
    /// Each shadow root's sheets and their cascade data.
    shadows: std::collections::HashMap<NodeId, ShadowStyles>,
    /// What the shadow sheets were last read from: the shadow roots and the loaded linked
    /// sheets. Unchanged, with no sheet change logged, they are not read again.
    shadow_inputs: u64,
    /// Presentational hints per node, made at most once per restyle (Stylo borrows them for
    /// the pass); kept between restyles so a restyle does not allocate one per node.
    hint_cells: Vec<HintCell>,
    /// The node each slot is for (by index): handles are made from these, not from the
    /// document's far larger slots.
    ids: Vec<NodeId>,
    /// The cells the last restyle filled: emptied before the next.
    hints_filled: Vec<u32>,
    /// The containers rules asked the size of, with their content box in the last layout.
    containers: Containers,
    /// Styles of elements inside a hidden subtree, which a restyle does not reach: computed
    /// when asked for, until the next restyle.
    hidden: std::cell::RefCell<style::traversal::UndisplayedStyleCache>,
}

/// A query container some rule asked, or an element that became one.
#[derive(Default)]
struct Container {
    /// The content box rules were answered with.
    size: euclid::default::Size2D<Option<app_units::Au>>,
    /// Its content was matched when it was another container, or none.
    rematch: bool,
}

type Containers = std::cell::RefCell<std::collections::HashMap<NodeId, Container>>;

/// One node's presentational hints for a restyle.
pub(crate) type HintCell = std::cell::OnceCell<
    Vec<Arc<style::shared_lock::Locked<style::properties::PropertyDeclarationBlock>>>,
>;

/// A shadow root's styles: its sheets (`<style>`, loaded `<link>`, adopted) by hash, and their
/// cascade data.
pub(crate) struct ShadowStyles {
    pub(crate) styles: style::author_styles::AuthorStyles<DocumentStyleSheet>,
    hashes: Vec<u64>,
}

/// Turns on Stylo's features (grid, columns, …), process-wide; styling does it itself, CSS
/// parsed outside a [`Styler`] (`@supports`, media queries) needs it first.
pub fn prefs() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        // Stylo 0.26 split the old `layout.unimplemented` switch into one pref per feature; these
        // are the features it (and the columns, flexbox-balance and variable-fonts prefs) turned
        // on, plus the `word-break: break-word` and `font-variant-caps` values Chrome has. Grid is
        // always on. Writing modes and anchor positioning stay off: layout has neither, and
        // `stylo_taffy` panics on an `anchor()` that gets through.
        macro_rules! on {
            ($($pref:tt),* $(,)?) => { $(style_config::set_pref!($pref, true);)* };
        }
        on!(
            "layout.css.appearance.enabled",
            "layout.css.backdrop-filter.enabled",
            "layout.css.basic-shape-shape.enabled",
            "layout.css.columns.enabled",
            "layout.css.contain.enabled",
            "layout.css.container-queries.enabled",
            "layout.css.content.alt-text.enabled",
            "layout.css.corner-shape.enabled",
            "layout.css.counters.enabled",
            "layout.css.flexbox-balance.enabled",
            "layout.css.font-size-adjust.enabled",
            "layout.css.font-variant-caps.all-values.enabled",
            "layout.css.font-variations.enabled",
            "layout.css.forced-color-adjust.enabled",
            "layout.css.has-selector.enabled",
            "layout.css.masking.enabled",
            "layout.css.math-properties.enabled",
            "layout.css.motion-path.enabled",
            "layout.css.nth-child-of.enabled",
            "layout.css.overscroll-behavior.enabled",
            "layout.css.progress-function.enabled",
            "layout.css.scroll-behavior.enabled",
            "layout.css.scroll-driven-animations.enabled",
            "layout.css.scrollbar-styling.enabled",
            "layout.css.svg-properties.enabled",
            "layout.css.text-decoration-inset.enabled",
            "layout.css.text-overflow.enabled",
            "layout.css.text-underline-position.enabled",
            "layout.css.tree-counting-functions.enabled",
            "layout.css.view-transitions.enabled",
            "layout.css.background-clip.text.enabled",
            "layout.css.webkit-text-fill-color.enabled",
            "layout.css.word-break.break-word.enabled",
            "layout.css.writing-mode.text-orientation.enabled",
            "layout.css.zoom.enabled",
        );
        style_config::set_pref!("layout.threads", -1);
    });
}

/// The lock of all style data: one per process, so parsed sheets are shared between pages.
static GUARD: std::sync::LazyLock<SharedRwLock> = std::sync::LazyLock::new(SharedRwLock::new);

/// A sheet's media list (`<link media>`, `<style media>`), evaluated by the stylist against the
/// device as `@media` is: empty for all media.
fn media_list(media: &str, url: &UrlExtraData) -> MediaList {
    let media = media.trim();
    if media.is_empty() {
        return MediaList::empty();
    }
    let mut context = style::parser::ParserContext::new(
        Origin::Author,
        url,
        Some(style::stylesheets::CssRuleType::Media),
        style_traits::ParsingMode::DEFAULT,
        QuirksMode::NoQuirks,
        Default::default(),
        None,
        None,
        Default::default(),
    );
    MediaList::parse(&mut context, &mut cssparser::Parser::new(media))
}

fn parse(css: &str, media: &str, url: &UrlExtraData, origin: Origin) -> DocumentStyleSheet {
    let css = containers::marked(css);
    let mut contents = StylesheetContents::from_str(
        &css,
        url.clone(),
        origin,
        &GUARD,
        None,
        None,
        QuirksMode::NoQuirks,
        AllowImportRules::Yes,
        None,
    );
    if matches!(css, std::borrow::Cow::Owned(_))
        && let Some(rules) = containers::placed(&contents.rules, &GUARD.read(), url)
        && let Some(contents) = Arc::get_mut(&mut contents)
    {
        contents.rules = rules;
    }
    DocumentStyleSheet(Arc::new(Stylesheet {
        contents: GUARD.wrap(contents),
        shared_lock: GUARD.clone(),
        media: Arc::new(GUARD.wrap(media_list(media, url))),
        disabled: false.into(),
    }))
}

/// The elements to restyle with their content, each once, in the order found.
#[derive(Default)]
struct Hinted {
    list: Vec<NodeId>,
    seen: foldhash::HashSet<NodeId>,
    /// Nodes whose later siblings are in the list.
    followed: foldhash::HashSet<NodeId>,
}

impl Hinted {
    /// Whether it was not there.
    fn push(&mut self, id: NodeId) -> bool {
        let new = self.seen.insert(id);
        if new {
            self.list.push(id);
        }
        new
    }
}

/// The names a sheet reads with `attr()`: an element whose attribute of such a name changes has a
/// new style, though no selector says so.
fn attr_names(css: &str) -> impl Iterator<Item = String> + '_ {
    css.match_indices("attr(").map(|(at, call)| {
        css[at + call.len()..]
            .trim_start()
            .chars()
            .take_while(|c| c.is_alphanumeric() || matches!(c, '-' | '_'))
            .collect::<String>()
            .to_ascii_lowercase()
    })
}

/// [`parsed`], or a copy of its own when `used` already holds that sheet: a document may
/// load the same text twice, and each cascades at its own place.
fn parsed_unique(
    css: &str,
    media: &str,
    url: &UrlExtraData,
    used: &[DocumentStyleSheet],
) -> DocumentStyleSheet {
    let sheet = parsed(css, media, url, Origin::Author);
    if used.contains(&sheet) {
        parse(css, media, url, Origin::Author)
    } else {
        sheet
    }
}

/// Parsed sheets by text, media, base URL and origin: a page that loads a sheet another page
/// loaded (the same site, a library's CSS) does not parse it again.
fn parsed(css: &str, media: &str, url: &UrlExtraData, origin: Origin) -> DocumentStyleSheet {
    type Cache = std::collections::HashMap<(u64, usize, u64, u64, bool), DocumentStyleSheet>;
    thread_local! {
        static SHEETS: std::cell::RefCell<(Cache, usize)> = std::cell::RefCell::default();
    }
    let key = (
        hash(css),
        css.len(),
        hash(media),
        hash(url.as_str()),
        origin == Origin::Author,
    );
    if let Some(s) = SHEETS.with(|c| c.borrow().0.get(&key).cloned()) {
        return s;
    }
    let sheet = parse(css, media, url, origin);
    SHEETS.with(|c| {
        let mut c = c.borrow_mut();
        // Past 64 MiB of sheet text the cache starts over.
        if c.1 + css.len() > 64 << 20 {
            c.0.clear();
            c.1 = 0;
        }
        c.1 += css.len();
        c.0.insert(key, sheet.clone());
    });
    sheet
}

impl std::fmt::Debug for Styler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Styler").finish_non_exhaustive()
    }
}

impl Styler {
    /// A styler for a viewport of `width`×`height` CSS px; URLs in sheets resolve against
    /// `base`.
    pub fn new(width: f32, height: f32, base: &str) -> Self {
        Self::with_metrics(width, height, base, Box::new(Metrics))
    }

    /// [`Styler::new`] with the fonts' metrics (`ex`, `ch`, `cap`, `ic` resolve against
    /// them, as layout shapes text).
    pub fn with_metrics(
        width: f32,
        height: f32,
        base: &str,
        metrics: Box<dyn FontMetricsProvider>,
    ) -> Self {
        prefs();
        let device = Device::new(
            ComputedValues::initial_values_with_font_override(Font::initial_values()),
            metrics,
            "Submit".into(),
            // A fixed key: CSS `random()` gives the same values on every run (replays match).
            (0, 0),
            MediaData {
                media_type: MediaType::screen(),
                viewport_size: euclid::Size2D::new(width, height),
                device_size: euclid::Size2D::new(width, height),
                device_pixel_ratio: euclid::Scale::new(1.0),
                quirks_mode: QuirksMode::NoQuirks,
                prefers_color_scheme: PrefersColorScheme::Light,
                prefers_contrast: PrefersContrast::NoPreference,
                prefers_reduced_motion: PrefersReducedMotion::NoPreference,
                prefers_reduced_transparency: PrefersReducedTransparency::NoPreference,
                primary_pointer_capabilities: PointerCapabilities::default(),
                all_pointer_capabilities: PointerCapabilities::default(),
            },
        );
        let url = url::Url::parse(base)
            .or_else(|_| url::Url::parse("about:blank"))
            .map(|u| UrlExtraData(Arc::new(u)))
            .unwrap_or_else(|_| {
                UrlExtraData(Arc::new(
                    url::Url::parse("data:,").unwrap_or_else(|e| panic!("{e}")),
                ))
            });
        let mut s = Self {
            stylist: Stylist::new(device, QuirksMode::NoQuirks),
            guard: GUARD.clone(),
            snapshots: SnapshotMap::new(),
            slots: Vec::new(),
            url,
            authors: Vec::new(),
            attrs: std::collections::HashSet::new(),
            all: true,
            top_layer: Vec::new(),
            defined: Vec::new(),
            reads: ElementState::empty(),
            controls: std::collections::HashSet::new(),
            shown: ShownOptions::default(),
            pointed: Vec::new(),
            resheeted: StylesheetInvalidationSet::new(),
            shadows: std::collections::HashMap::new(),
            shadow_inputs: 0,
            hint_cells: Vec::new(),
            ids: Vec::new(),
            hints_filled: Vec::new(),
            hidden: Default::default(),
            containers: Default::default(),
        };
        for css in [HTML_CSS, UA_CSS] {
            let sheet = s.sheet(css, Origin::UserAgent);
            s.stylist.append_stylesheet(sheet, &s.guard.read());
        }
        s
    }

    fn sheet(&self, css: &str, origin: Origin) -> DocumentStyleSheet {
        parsed(css, "", &self.url, origin)
    }

    /// The document's author sheets in cascade order: each with a hash of its text and media
    /// ([`sheet_hash`]), its text and its media list (`""` for all media). Whether any sheet
    /// changed.
    ///
    /// A sheet that stayed keeps its parsed rules, and one that grew at its end (CSS-in-JS)
    /// only gets the new ones, so Stylo restyles the elements that changed rules can reach.
    pub fn set_sheets(&mut self, sheets: &[(u64, &str, &str)]) -> bool {
        if sheets.len() == self.authors.len()
            && sheets.iter().zip(&self.authors).all(|(s, a)| s.0 == a.hash)
        {
            return false;
        }
        let pairs = matched(&self.authors, sheets);
        let guard = self.guard.read();
        let mut old: Vec<Option<Author>> = std::mem::take(&mut self.authors)
            .into_iter()
            .map(Some)
            .collect();
        let paired: Vec<Option<(usize, bool)>> = {
            let mut p = vec![None; sheets.len()];
            for &(i, j, exact) in &pairs {
                p[j] = Some((i, exact));
            }
            p
        };
        // Sheets that left.
        let kept: std::collections::HashSet<usize> = pairs.iter().map(|p| p.0).collect();
        for (i, a) in old.iter_mut().enumerate() {
            if !kept.contains(&i)
                && let Some(a) = a.take()
            {
                for c in a.chunks {
                    self.stylist.remove_stylesheet(c, &guard);
                }
            }
        }
        // The sheets in their new order; `true` marks a chunk that is not in the stylist yet.
        let mut used: Vec<DocumentStyleSheet> = old
            .iter()
            .flatten()
            .flat_map(|a| a.chunks.iter().cloned())
            .collect();
        let mut order: Vec<(DocumentStyleSheet, bool)> = Vec::new();
        let mut authors = Vec::with_capacity(sheets.len());
        for (j, &(h, css, media)) in sheets.iter().enumerate() {
            let (mut author, rest) =
                match paired[j].and_then(|(i, exact)| Some((old[i].take()?, exact))) {
                    // Unchanged: its text need not be read again.
                    Some((a, true)) => {
                        order.extend(a.chunks.iter().map(|c| (c.clone(), false)));
                        authors.push(a);
                        continue;
                    }
                    Some((a, false)) => {
                        let rest = &css[a.len..];
                        (a, rest)
                    }
                    None => (Author::new(h, css, media), css),
                };
            order.extend(author.chunks.iter().map(|c| (c.clone(), false)));
            if !rest.is_empty() || author.chunks.is_empty() {
                self.attrs.extend(attr_names(rest));
                let chunk = parsed_unique(rest, media, &self.url, &used);
                used.push(chunk.clone());
                order.push((chunk.clone(), true));
                author.chunks.push(chunk);
            }
            author.grown(h, css);
            authors.push(author);
        }
        // New chunks go before the next chunk that was there: kept chunks keep their order.
        let mut next: Option<DocumentStyleSheet> = None;
        let mut before = vec![None; order.len()];
        for (k, (c, new)) in order.iter().enumerate().rev() {
            before[k] = next.clone();
            if !new {
                next = Some(c.clone());
            }
        }
        for ((c, new), b) in order.into_iter().zip(before) {
            if new {
                match b {
                    Some(b) => self.stylist.insert_stylesheet_before(c, b, &guard),
                    None => self.stylist.append_stylesheet(c, &guard),
                }
            }
        }
        drop(guard);
        self.authors = authors;
        true
    }

    /// Styles every element of `dom` (all of them restyled).
    pub fn restyle_all(&mut self, dom: &Dom) -> Restyled {
        self.restyle_all_with(dom, Page::default())
    }

    /// [`Styler::restyle_all`] with what the page holds outside the document.
    pub fn restyle_all_with(&mut self, dom: &Dom, page: Page<'_>) -> Restyled {
        self.shown.forget();
        self.top_layer = page.top_layer.to_vec();
        self.defined = page.defined.to_vec();
        self.sync_shadows(dom, page.linked);
        self.flush();
        let elements = self.refresh(dom);
        self.traverse(dom, &elements, &[], &[], None, None)
    }

    /// Runs Stylo's traversal: over everything, or down to what `changes` reach and to
    /// `elements` (their snapshots say what to restyle). `created`: the nodes that may be new since the last
    /// restyle (`None`: any node).
    fn traverse(
        &mut self,
        dom: &Dom,
        elements: &[NodeId],
        hinted: &[NodeId],
        inline: &[NodeId],
        created: Option<&[NodeId]>,
        changes: Option<(&[StyleChange], &States)>,
    ) -> Restyled {
        self.hidden.get_mut().clear();
        // Every node has a slot of its own: a new node (one the log did not name, inside a
        // nested shadow tree, say) gets a fresh one and is styled.
        let mut elements = elements.to_vec();
        let bound = dom.index_bound();
        if self.slots.len() < bound {
            self.slots.resize_with(bound, Slot::default);
        }
        self.ids.resize(self.slots.len(), dom.root());
        let mut fresh = |s: &mut Self, id: NodeId| {
            if s.ensure_slot(id) {
                s.refresh_one(dom, id);
                if dom.get(id).is_some_and(|n| n.local_name().is_some()) {
                    elements.push(id);
                }
            }
        };
        match created {
            Some(created) => {
                for &id in created.iter().filter(|&&id| dom.get(id).is_some()) {
                    fresh(self, id);
                }
            }
            None => {
                for i in 0..bound {
                    if let Some(id) = dom.node_at(i) {
                        fresh(self, id);
                    }
                }
            }
        }
        if self.hint_cells.len() < self.slots.len() {
            self.hint_cells
                .resize_with(self.slots.len(), HintCell::default);
        }
        for i in std::mem::take(&mut self.hints_filled) {
            self.hint_cells[i as usize].take();
        }
        let elements = &elements[..];
        // Slotted nodes and their slots, once per restyle.
        let assigned = assigned(dom);
        // A host's child in no slot is not rendered: it has no style.
        for (host, _) in dom.shadow_hosts() {
            for child in dom.children(host).filter(|c| !assigned.contains_key(c)) {
                self.unstyle(dom, child);
            }
        }
        style::thread_state::enter(ThreadState::LAYOUT);
        let guards = StylesheetGuards {
            author: &self.guard.read(),
            ua_or_user: &self.guard.read(),
        };
        let resheeted = std::mem::take(&mut self.resheeted);
        let tree = self.tree(dom, &assigned, &self.hint_cells);
        let handles: Vec<Handle<'_>> = self.ids.iter().map(|&id| Handle { t: &tree, id }).collect();
        let _ = tree.handles.set(&handles);
        let Some(root) = root_element(&tree) else {
            style::thread_state::exit(ThreadState::LAYOUT);
            return Restyled::default();
        };
        resheeted.process_style(root, Some(&self.snapshots));
        if let Some((changes, states)) = changes {
            // Sheets of the document and of its shadow trees.
            let mut sheets = Vec::new();
            self.stylist
                .for_each_cascade_data_with_scope(root, |d, _| sheets.push(d));
            let outer = (sheets.iter())
                .any(|d| d.relative_invalidation_map_attributes().used)
                .then(|| has::Outer::new(&sheets));
            sheets.extend(shadow_rules(&self.shadows));
            let reached = has::reached(root, &sheets, outer.as_ref(), changes, states);
            for (id, selectors) in &reached.anchors {
                let n = N(&handles[id.index() as usize]);
                has::invalidate(n, selectors);
            }
            for &id in elements {
                N(&handles[id.index() as usize]).mark_ancestors_dirty();
            }
            for &id in inline {
                let n = N(&handles[id.index() as usize]);
                if let Some(mut data) = n.mutate_data() {
                    data.hint |= RestyleHint::RESTYLE_STYLE_ATTRIBUTE;
                }
                n.mark_ancestors_dirty();
            }
            // No selector names a presentational hint, and what `::part()` matches is left to
            // us, so Stylo's invalidation misses them.
            let hints = changes.iter().filter_map(|c| match c {
                StyleChange::Attribute { element, name, .. }
                    if (name == "part" || hints::reads(name)) && dom.get(*element).is_some() =>
                {
                    Some(element)
                }
                _ => None,
            });
            for &id in reached.selves.iter().chain(hints) {
                let n = N(&handles[id.index() as usize]);
                if let Some(mut data) = n.mutate_data() {
                    data.hint |= RestyleHint::RESTYLE_SELF;
                }
                n.mark_ancestors_dirty();
            }
            // Subtrees restyled in full (siblings that depend on position, changed state, parts
            // exported from a shadow tree).
            let exported = changes.iter().filter_map(|c| match c {
                StyleChange::Attribute { element, name, .. }
                    if name == "exportparts" && dom.get(*element).is_some() =>
                {
                    Some(element)
                }
                _ => None,
            });
            for &id in hinted.iter().chain(&reached.subtrees).chain(exported) {
                let n = N(&handles[id.index() as usize]);
                if let Some(mut data) = n.mutate_data() {
                    data.hint |= RestyleHint::restyle_subtree();
                }
                n.mark_ancestors_dirty();
            }
        } else {
            if let Some(mut data) = root.mutate_data() {
                data.hint |= RestyleHint::restyle_subtree();
            }
            // Every element is walked.
            for s in &self.slots {
                s.dirty_descendants.set(true);
            }
        }
        let context = self.context(guards);
        let count = Cell::new(0usize);
        let changed = std::cell::RefCell::new(Vec::new());
        let started = std::cell::RefCell::new(Vec::new());
        let traversal = Recalc {
            context,
            count: &count,
            changed: &changed,
            started: &started,
            noted: Default::default(),
        };
        let token = Recalc::pre_traverse(root, traversal.shared_context());
        if token.should_traverse() {
            style::driver::traverse_dom(&traversal, token, None);
        }
        style::thread_state::exit(ThreadState::LAYOUT);
        let filled = tree.hints_filled.take();
        self.hints_filled = filled;
        Restyled {
            styled: count.get(),
            changed: changed.into_inner(),
            started: started.into_inner(),
            full: None,
        }
    }

    /// Restyles what a child added or removed between `around` can change through selectors
    /// on `parent`'s children, as Gecko does: siblings after the change (`+`, `~`), the element
    /// siblings beside it (`:first-child`, `:last-child`), or all children (`:nth-child`,
    /// `:empty`, or an unknown position).
    fn hint_siblings(
        &self,
        dom: &Dom,
        parent: NodeId,
        around: Option<(Option<NodeId>, Option<NodeId>)>,
        hinted: &mut Hinted,
    ) {
        let flags = self
            .slots
            .get(parent.index() as usize)
            .map_or(ElementSelectorFlags::empty(), |s| s.selector_flags.get());
        let text = around == Some((None, None));
        let whole = if text {
            ElementSelectorFlags::HAS_EMPTY_SELECTOR
        } else {
            ElementSelectorFlags::HAS_SLOW_SELECTOR
                | ElementSelectorFlags::HAS_SLOW_SELECTOR_NTH
                | ElementSelectorFlags::HAS_SLOW_SELECTOR_NTH_OF
                | ElementSelectorFlags::HAS_EMPTY_SELECTOR
        };
        let sibling = ElementSelectorFlags::HAS_SLOW_SELECTOR_LATER_SIBLINGS
            | ElementSelectorFlags::HAS_EDGE_CHILD_SELECTOR;
        // Still beside the change and in this parent: else the position is lost.
        let here = |n: Option<NodeId>| n.is_none_or(|n| dom.parent(n) == Some(parent));
        let known = match around {
            Some((prev, next)) => here(prev) && here(next),
            None => false,
        };
        if flags.intersects(whole) || (!text && flags.intersects(sibling) && !known) {
            hinted.push(parent);
            return;
        }
        let Some((prev, next)) = around.filter(|_| !text) else {
            return;
        };
        let element = |n: NodeId| dom.get(n).is_some_and(|n| n.local_name().is_some());
        // Nodes between the two neighbours were inserted there (or moved there): they are
        // at a new position too.
        let start = match prev {
            Some(p) => dom.next_sibling(p),
            None => dom.first_child(parent),
        };
        if flags.contains(ElementSelectorFlags::HAS_SLOW_SELECTOR_LATER_SIBLINGS) {
            let mut at = start;
            // What follows a sibling reached from an earlier change was reached with it.
            while let Some(n) = at.filter(|&n| hinted.followed.insert(n)) {
                if element(n) {
                    hinted.push(n);
                }
                at = dom.next_sibling(n);
            }
        }
        if flags.contains(ElementSelectorFlags::HAS_EDGE_CHILD_SELECTOR) {
            let mut before = prev;
            while let Some(n) = before.filter(|&n| !element(n)) {
                before = dom.prev_sibling(n);
            }
            let mut at = start;
            while let Some(n) = at.filter(|&n| Some(n) != next) {
                if element(n) {
                    hinted.push(n);
                }
                at = dom.next_sibling(n);
            }
            let mut after = next;
            while let Some(n) = after.filter(|&n| !element(n)) {
                after = dom.next_sibling(n);
            }
            for n in [before, after].into_iter().flatten() {
                hinted.push(n);
            }
        }
    }

    /// Brings styles up to date with `changes` (from [`Dom::take_style_changes`]) and the
    /// top layer (open modal dialogs): changed attributes get a snapshot of their values
    /// before, so Stylo restyles only what they can affect; inserted elements are styled;
    /// siblings are restyled when the parent's selectors depend on position; state changes
    /// restyle their parent's subtree. Sheet changes and [`StyleChange::All`] restyle
    /// everything.
    pub fn sync(&mut self, dom: &Dom, changes: &[StyleChange], page: Page<'_>) -> Restyled {
        self.shown.forget();
        // A shadow tree's sheets reach only its host, the tree and the host's slotted
        // children: those hosts are restyled, not the document.
        let inputs = shadow_inputs(dom, page.linked);
        let shadow_hosts = if inputs != self.shadow_inputs
            || changes.iter().any(|c| matches!(c, StyleChange::Sheets))
        {
            self.sync_shadows(dom, page.linked)
        } else {
            Vec::new()
        };
        let full = if self.all {
            Some(Full::New)
        } else if self.top_layer != page.top_layer {
            Some(Full::TopLayer)
        } else if changes.iter().any(|c| matches!(c, StyleChange::All)) {
            Some(Full::Log)
        } else {
            None
        };
        if full.is_some() {
            self.all = false;
            return Restyled {
                full,
                ..self.restyle_all_with(dom, page)
            };
        }
        // Custom elements defined since the last sync change state like any other.
        let mut changes = std::borrow::Cow::Borrowed(changes);
        if self.defined != page.defined {
            let (old, new) = (&self.defined[..], page.defined);
            let absent = |from: &[NodeId], d: &NodeId| from.binary_search(d).is_err();
            changes.to_mut().extend(
                new.iter()
                    .filter(|d| absent(old, d))
                    .chain(old.iter().filter(|d| absent(new, d)))
                    .map(|&element| StyleChange::State { element }),
            );
            self.defined = new.to_vec();
        }
        let changes = &changes[..];
        let states = self.restate(dom, changes);
        let mut snapped: Vec<NodeId> = states
            .iter()
            .filter(|(id, old)| self.slots[id.index() as usize].state != **old)
            .map(|(&id, _)| id)
            .collect();
        // Pages ask for one style after another: nothing changed in between.
        if changes.is_empty()
            && snapped.is_empty()
            && shadow_hosts.is_empty()
            && self.resheeted.is_empty()
        {
            return Restyled::default();
        }
        let mut snapped_seen: foldhash::HashSet<NodeId> = snapped.iter().copied().collect();
        let mut fresh: Vec<NodeId> = Vec::new();
        let mut hinted = Hinted::default();
        // Elements whose inline style changed: their declarations, not their matching.
        let mut inline: Vec<NodeId> = Vec::new();
        let mut inline_seen: foldhash::HashSet<NodeId> = foldhash::HashSet::default();
        // A parent whose children changed many times (a script appending in a loop) is
        // looked at once.
        let mut parents: std::collections::HashSet<NodeId> = std::collections::HashSet::new();
        // Unstyled nodes already refreshed: a new subtree's own parents are logged too.
        let mut walked: std::collections::HashSet<NodeId> = std::collections::HashSet::new();
        // Selects whose options or choice changed.
        let mut selects: Vec<NodeId> = Vec::new();
        for c in changes {
            match c {
                StyleChange::Attribute { element, name, .. } => {
                    if dom.get(*element).is_some() && snapped_seen.insert(*element) {
                        snapped.push(*element);
                    }
                    if name == "style" && inline_seen.insert(*element) {
                        inline.push(*element);
                    }
                    if self.attrs.contains(&**name) {
                        hinted.push(*element);
                    }
                    // Which option a select shows follows these.
                    if matches!(&**name, "selected" | "disabled" | "multiple") {
                        self.select_changed(dom, *element, &mut selects);
                    }
                    // Read by everything inside (`:lang()`, `:read-write`).
                    if matches!(&**name, "lang" | "xml:lang" | "contenteditable") {
                        self.restate_inside(dom, *element);
                        hinted.push(*element);
                    }
                }
                StyleChange::Children { parent, around, .. } => {
                    if dom.get(*parent).is_none() {
                        continue;
                    }
                    self.hint_siblings(dom, *parent, *around, &mut hinted);
                    if !parents.insert(*parent) {
                        continue;
                    }
                    for child in dom.children(*parent) {
                        // Moved here from elsewhere (or styled under this parent before it
                        // changed): restyled with what it inherits now.
                        let parent_now = self
                            .slots
                            .get(parent.index() as usize)
                            .filter(|s| s.has_data.get())
                            .and_then(|s| {
                                s.data
                                    .borrow()
                                    .styles
                                    .get_primary()
                                    .map(|p| std::ptr::from_ref::<ComputedValues>(p) as usize)
                            })
                            .unwrap_or(0);
                        if let Some(s) = self.slots.get(child.index() as usize)
                            && s.generation.get() == Some(child.generation())
                            && s.has_data.get()
                            && (s.styled_under.get() != Some(*parent)
                                || s.inherited_from.get() != parent_now)
                            && hinted.push(child)
                        {
                            self.restate_inside(dom, child);
                        }
                        // New here, or never styled (it was in a subtree not rendered): its
                        // subtree too. Below a child styled before, anything new was logged
                        // under its own parent.
                        let new = self.ensure_slot(child);
                        if (!new && self.slots[child.index() as usize].has_data.get())
                            || walked.contains(&child)
                        {
                            continue;
                        }
                        for e in dom.traverse(child) {
                            let Edge::Enter(id) = e else { continue };
                            let new = self.ensure_slot(id);
                            if (new || !self.slots[id.index() as usize].has_data.get())
                                && walked.insert(id)
                            {
                                self.refresh_one(dom, id);
                                if dom.get(id).is_some_and(|n| n.local_name().is_some()) {
                                    fresh.push(id);
                                }
                            }
                        }
                    }
                    // A select shows its first enabled option when none is chosen: the order
                    // of its options decides which.
                    self.select_changed(dom, *parent, &mut selects);
                }
                StyleChange::State { element } => {
                    if dom.get(*element).is_none() {
                        continue;
                    }
                    self.ensure_slot(*element);
                    self.refresh_one(dom, *element);
                    // A select's options show its choice: their markers follow it.
                    self.select_changed(dom, *element, &mut selects);
                    let at = dom.parent(*element).unwrap_or(*element);
                    hinted.push(at);
                }
                // Sheets are compared by text in `set_sheets`.
                StyleChange::Sheets
                | StyleChange::Pointed
                | StyleChange::All
                | StyleChange::Created(_)
                | StyleChange::CreatedMany => {}
            }
        }
        for sel in selects {
            self.refresh_select(dom, sel, &mut hinted);
        }
        for host in shadow_hosts {
            hinted.push(host);
        }
        self.snapshot(dom, changes, &snapped, &states);
        // Nodes created since the last sync: listed, or any.
        let created: Option<Vec<NodeId>> = if changes
            .iter()
            .any(|c| matches!(c, StyleChange::CreatedMany))
        {
            None
        } else {
            Some(
                changes
                    .iter()
                    .filter_map(|c| match c {
                        StyleChange::Created(ids) => Some(ids.iter().copied()),
                        _ => None,
                    })
                    .flatten()
                    .collect(),
            )
        };
        let r = self.traverse(
            dom,
            &[&snapped[..], &fresh[..]].concat(),
            &hinted.list,
            &inline,
            created.as_deref(),
            Some((changes, &states)),
        );
        for &id in &snapped {
            if let Some(s) = self.slots.get(id.index() as usize) {
                s.has_snapshot.set(false);
            }
        }
        self.snapshots.clear();
        r
    }

    /// Whether some rule asked for the size of a container (`@container`): styles then
    /// depend on layout.
    pub fn asks_containers(&self) -> bool {
        !self.containers.borrow().is_empty()
    }

    /// Restyles the content of the containers whose size (`size`: the content box a layout
    /// gave them) is not what rules were answered; `None` when all are up to date.
    pub fn resize_containers(
        &mut self,
        dom: &Dom,
        size: impl Fn(NodeId) -> Option<(f32, f32)>,
    ) -> Option<Restyled> {
        let mut resized = Vec::new();
        self.containers.get_mut().retain(|&id, known| {
            let there = dom.get(id).is_some();
            let now = size(id)
                .filter(|_| there)
                .map_or_else(Default::default, |(w, h)| {
                    euclid::default::Size2D::new(
                        Some(app_units::Au::from_f32_px(w)),
                        Some(app_units::Au::from_f32_px(h)),
                    )
                });
            if there && (known.size != now || std::mem::take(&mut known.rematch)) {
                *known = Container {
                    size: now,
                    rematch: false,
                };
                resized.push(id);
            }
            there
        });
        if resized.is_empty() {
            return None;
        }
        resized.sort_unstable();
        let mut r = self.traverse(
            dom,
            &[],
            &resized,
            &[],
            Some(&[]),
            Some((&[], &States::new())),
        );
        // The page was not shown with the styles before: nothing moves from them.
        r.started.retain(|s| !s.transition);
        Some(r)
    }

    /// Whether an element, or its `::before` or `::after`, is rendered and still has the
    /// animation `name` (`None`: is rendered).
    pub fn animates(&self, id: NodeId, pseudo: Option<Pseudo>, name: Option<&str>) -> bool {
        let Some(slot) = self
            .slots
            .get(id.index() as usize)
            .filter(|s| s.generation.get() == Some(id.generation()) && s.has_data.get())
        else {
            return false;
        };
        let data = slot.data.borrow();
        let style = match pseudo {
            Some(p) => data.styles.pseudos.get(&p.selector()),
            None => data.styles.get_primary(),
        };
        style.is_some_and(|s| {
            !s.get_box().get_display().is_none()
                && name.is_none_or(|n| {
                    s.get_ui()
                        .animation_name_iter()
                        .any(|a| a.as_atom().is_some_and(|a| **a == *n))
                })
        })
    }

    /// Brings the stylist up to its sheets, and the states they read. The states read before.
    fn flush(&mut self) -> ElementState {
        let guard = self.guard.read();
        // Nothing is left behind: every flush is followed by a traversal.
        self.resheeted = self.stylist.flush(&StylesheetGuards::same(&guard));
        let before = self.reads;
        let rules = shadow_rules(&self.shadows);
        self.reads = state::KNOWN
            .iter()
            .copied()
            .filter(|&s| {
                self.stylist
                    .iter_origins()
                    .map(|(d, _)| d)
                    .chain(rules.iter().copied())
                    .any(|d| d.has_state_dependency(s))
            })
            .collect();
        before
    }

    /// The state of an element, as the sheets read it.
    fn state_of(&self, dom: &Dom, id: NodeId) -> ElementState {
        let page = Page {
            top_layer: &self.top_layer,
            defined: &self.defined,
            linked: &[],
        };
        state::state(dom, id, page, self.reads, &self.shown)
    }

    /// Updates the state of every element `changes` can give another one. Those looked at,
    /// with their state before.
    fn restate(&mut self, dom: &Dom, changes: &[StyleChange]) -> States {
        let read_before = self.flush();
        let mut look: Vec<NodeId> = Vec::new();
        let (mut others, mut pointed) = (false, false);
        for c in changes {
            match c {
                StyleChange::Attribute { element, .. } | StyleChange::State { element } => {
                    look.push(*element);
                    others = true;
                }
                StyleChange::Children { .. } => others = true,
                StyleChange::Pointed => pointed = true,
                _ => {}
            }
        }
        // A slot that came or went changes what is around the element pointed at, too.
        let around = pointed_at(dom);
        if pointed || around != self.pointed {
            // The elements before, wherever they are now, and those now.
            look.append(&mut self.pointed);
            look.extend_from_slice(&around);
            self.pointed = around;
        }
        if others {
            self.controls.retain(|&c| dom.get(c).is_some());
            look.extend(self.controls.iter().copied());
        }
        let mut before = States::default();
        for id in look {
            let known = |s: &Slot| s.generation.get() == Some(id.generation());
            if before.contains_key(&id) || !self.slots.get(id.index() as usize).is_some_and(known) {
                continue;
            }
            let now = self.state_of(dom, id);
            let slot = &mut self.slots[id.index() as usize];
            // A state no sheet read before did not change: the sheets did.
            before.insert(id, (slot.state & read_before) | (now & !read_before));
            slot.state = now;
        }
        if self.reads != read_before {
            for i in 0..self.slots.len() {
                if let Some(id) = dom.node_at(i)
                    && self.slots[i].generation.get() == Some(id.generation())
                {
                    self.slots[i].state = self.state_of(dom, id);
                }
            }
        }
        before
    }

    /// Updates the states of `top` and everything inside it.
    fn restate_inside(&mut self, dom: &Dom, top: NodeId) {
        for e in dom.traverse(top) {
            if let Edge::Enter(id) = e
                && self
                    .slots
                    .get(id.index() as usize)
                    .is_some_and(|s| s.generation.get() == Some(id.generation()))
            {
                self.slots[id.index() as usize].state = self.state_of(dom, id);
            }
        }
    }

    /// When `at` is or is inside a `<select>`: its options' markers refreshed and the select
    /// restyled (which option shows depends on the choice and on their order).
    fn select_changed(&mut self, dom: &Dom, at: NodeId, selects: &mut Vec<NodeId>) {
        let select = std::iter::once(at)
            .chain(dom.ancestors(at))
            .find(|&a| dom.get(a).is_some_and(|n| n.is_html("select")));
        if let Some(sel) = select
            && !selects.contains(&sel)
        {
            selects.push(sel);
        }
    }

    /// A changed select's options refreshed and the select restyled.
    fn refresh_select(&mut self, dom: &Dom, sel: NodeId, hinted: &mut Hinted) {
        for e in dom.traverse(sel) {
            if let Edge::Enter(id) = e {
                self.ensure_slot(id);
                self.refresh_one(dom, id);
            }
        }
        hinted.push(sel);
    }

    /// The slot of `id`, made fresh if it belonged to another node (or none). Whether it was.
    fn ensure_slot(&mut self, id: NodeId) -> bool {
        let i = id.index() as usize;
        if self.slots.len() <= i {
            self.slots.resize_with(i + 1, Slot::default);
        }
        let slot = &mut self.slots[i];
        if slot.generation.get() == Some(id.generation()) {
            return false;
        }
        *slot = Slot::default();
        slot.generation.set(Some(id.generation()));
        if self.ids.len() <= i {
            self.ids.resize(i + 1, id);
        }
        self.ids[i] = id;
        true
    }

    /// Snapshots of `elements`' attributes before `changes` (the earliest old value of each
    /// name), for Stylo's invalidation; their matching data refreshed.
    fn snapshot(
        &mut self,
        dom: &Dom,
        changes: &[StyleChange],
        elements: &[NodeId],
        states: &States,
    ) {
        use style::attr::AttrValue;
        use style::selector_parser::{ServoElementSnapshot, SnapshotFlags};
        for &id in elements {
            let Some(node) = dom.get(id) else { continue };
            let mut attrs: Vec<(String, Option<String>)> = node
                .attrs()
                .iter()
                .map(|a| (a.qual_name().local.to_string(), Some(a.value.clone())))
                .collect();
            let mut snap = ServoElementSnapshot::new();
            snap.state = states.get(&id).copied();
            let mut seen: Vec<&str> = Vec::new();
            for c in changes {
                let StyleChange::Attribute { element, name, old } = c else {
                    continue;
                };
                if *element != id || seen.contains(&name.as_str()) {
                    continue;
                }
                seen.push(name);
                match attrs.iter_mut().find(|(n, _)| n == name) {
                    Some(a) => a.1.clone_from(old),
                    None => attrs.push((name.clone(), old.clone())),
                }
                snap.flags |= match name.as_str() {
                    "class" => SnapshotFlags::CLASS_CHANGED,
                    "id" => SnapshotFlags::ID_CHANGED,
                    _ => SnapshotFlags::OTHER_ATTRIBUTES_CHANGED,
                };
                // `:-moz-table-border-nonzero` before the change.
                if name == "border" && node.local_name() == Some("table") {
                    snap.flags |= SnapshotFlags::HAS_OTHER_PSEUDO_CLASS_STATE;
                    if old.as_deref().is_some_and(node::border_nonzero) {
                        snap.flags |= SnapshotFlags::IS_TABLE_BORDER_NONZERO;
                    }
                }
                snap.changed_attrs
                    .push(style::LocalName::from(name.as_str()));
            }
            snap.attrs = Some(
                attrs
                    .into_iter()
                    .filter_map(|(n, v)| {
                        let v = v?;
                        let value = match n.as_str() {
                            "id" => AttrValue::from_atomic(v),
                            // Stylo asks these two for their tokens and ends the process when they have none.
                            "class" | "part" => AttrValue::from_serialized_tokenlist(v),
                            _ => AttrValue::String(v),
                        };
                        let local = style::LocalName::from(n.as_str());
                        Some((
                            style::attr::AttrIdentifier {
                                local_name: local.clone(),
                                name: local,
                                namespace: style::Namespace::default(),
                                prefix: None,
                            },
                            value,
                        ))
                    })
                    .collect(),
            );
            let key = (u64::from(id.generation()) << 32) | u64::from(id.index());
            self.snapshots
                .insert(style::dom::OpaqueNode(key as usize), snap);
            self.ensure_slot(id);
            self.refresh_one(dom, id);
            let slot = &self.slots[id.index() as usize];
            slot.has_snapshot.set(true);
            slot.handled_snapshot.set(false);
        }
    }

    /// An element's styles as computed (primary and pseudo-elements), for layout to
    /// lay out with; elements in subtrees not rendered may hold styles from before.
    pub fn element_styles(&self, dom: &Dom, id: NodeId) -> Option<style::data::ElementStyles> {
        let slot = self.slots.get(id.index() as usize)?;
        if slot.generation.get() != Some(id.generation()) || !slot.has_data.get() {
            return None;
        }
        dom.get(id)?;
        Some(slot.data.borrow().styles.clone())
    }

    /// The device styles are computed for (viewport, media type), for media queries.
    pub fn device(&self) -> &Device {
        self.stylist.device()
    }

    /// The style of an anonymous box (a block wrapping inline content) inside `parent`.
    pub fn anonymous_style(&self, parent: &ComputedValues) -> Arc<ComputedValues> {
        self.anonymous(
            &style::selector_parser::PseudoElement::ServoAnonymousBox,
            parent,
        )
    }

    /// The style of an anonymous table row (`cell: false`) or cell around content a table,
    /// row group or row cannot hold directly (CSS 2.1 §17.2.1).
    pub fn anonymous_table_style(
        &self,
        parent: &ComputedValues,
        cell: bool,
    ) -> Arc<ComputedValues> {
        use style::selector_parser::PseudoElement as P;
        let pseudo = if cell {
            P::ServoAnonymousTableCell
        } else {
            P::ServoAnonymousTableRow
        };
        self.anonymous(&pseudo, parent)
    }

    fn anonymous(
        &self,
        pseudo: &style::selector_parser::PseudoElement,
        parent: &ComputedValues,
    ) -> Arc<ComputedValues> {
        let guard = self.guard.read();
        self.stylist
            .style_for_anonymous::<N<'_>>(&StylesheetGuards::same(&guard), pseudo, parent)
    }

    /// The computed style of an element, once styled.
    pub fn style(&self, dom: &Dom, id: NodeId) -> Option<Arc<ComputedValues>> {
        let slot = self.slots.get(id.index() as usize)?;
        if slot.generation.get() != Some(id.generation()) || !slot.has_data.get() {
            return None;
        }
        dom.get(id)?;
        // Outside the flat tree (an unassigned child of a host) or inside an undisplayed
        // subtree nothing is styled: data from before is stale.
        let mut at = id;
        while at != dom.root() {
            let p = dom.flat_parent(at)?;
            if matches!(dom.get(p).map(|n| &n.data), Some(NodeData::Element { .. })) {
                let s = self.slots.get(p.index() as usize)?;
                if !s.has_data.get() {
                    return None;
                }
                let shown = s
                    .data
                    .borrow()
                    .styles
                    .get_primary()
                    .is_some_and(|p| !p.slow_clone_display().is_none());
                if !shown {
                    return None;
                }
            }
            at = p;
        }
        slot.data.borrow().styles.get_primary().cloned()
    }

    /// The computed value of a property (`display`, `overflow`, `--accent`), serialized.
    pub fn value(&self, dom: &Dom, id: NodeId, property: &str) -> Option<String> {
        Self::serialize(&*self.computed(dom, id)?, property)
    }

    /// [`Self::style`], and of an element inside a hidden subtree the style it would have:
    /// `None` only outside the flat tree. A container that only hidden elements ask about has no
    /// size until the next [`Self::resize_containers`].
    pub fn computed(&self, dom: &Dom, id: NodeId) -> Option<Arc<ComputedValues>> {
        if let Some(style) = self.style(dom, id) {
            return Some(style);
        }
        dom.get(id)?.local_name()?;
        let mut path = vec![id];
        while let Some(&at) = path.last()
            && at != dom.root()
        {
            path.push(dom.flat_parent(at)?);
        }
        // An element moved into the hidden subtree kept its style from before.
        let hidden = |e: &NodeId| {
            self.styled_slot(*e).is_some_and(|s| {
                (s.data.borrow().styles.get_primary())
                    .is_some_and(|p| p.slow_clone_display().is_none())
            })
        };
        let shown = path.iter().rposition(hidden)?;
        for &e in path[..shown].iter().rev() {
            self.unstyle(dom, e);
        }
        let mut cache = self.hidden.borrow_mut();
        if let Some(style) = cache.get(&node::opaque(id)) {
            return Some(style.clone());
        }
        let styles = self.resolve(dom, id, None, Some(&mut cache))?;
        styles.primary.clone()
    }

    /// Whether an element is rendered: neither it nor one around it has `display: none`.
    pub fn rendered(&self, dom: &Dom, id: NodeId) -> bool {
        self.style(dom, id)
            .is_some_and(|s| !s.slow_clone_display().is_none())
    }

    /// The slot of an element with a style.
    fn styled_slot(&self, id: NodeId) -> Option<&Slot> {
        self.slots
            .get(id.index() as usize)
            .filter(|s| s.generation.get() == Some(id.generation()) && s.has_data.get())
    }

    /// Drops the styles of an element that is not rendered, and of what is inside it.
    fn unstyle(&self, dom: &Dom, id: NodeId) {
        if self.styled_slot(id).is_none() {
            return;
        }
        for e in dom.traverse(id) {
            if let Edge::Enter(id) = e
                && let Some(s) = self.styled_slot(id)
            {
                s.unstyle();
            }
        }
    }

    /// [`Self::value`] of an element's `::before` or `::after`, generated or not.
    pub fn pseudo_value(
        &self,
        dom: &Dom,
        id: NodeId,
        pseudo: Pseudo,
        property: &str,
    ) -> Option<String> {
        let element = self.computed(dom, id)?;
        let slot = self.slots.get(id.index() as usize)?;
        if let Some(style) = slot.data.borrow().styles.pseudos.get(&pseudo.selector()) {
            return Self::serialize(style, property);
        }
        // Not generated: no rule gives it content, or it is not displayed.
        if let Some(style) = self.undisplayed(dom, id, pseudo) {
            return Self::serialize(&style, property);
        }
        match property {
            "content" => Some("none".into()),
            "display" => Some("inline".into()),
            _ => Self::serialize(&self.anonymous_style(&element), property),
        }
    }

    /// The style of a pseudo-element that generates nothing, if any rule matches it. Styles
    /// drop those, so it is matched on demand.
    fn undisplayed(&self, dom: &Dom, id: NodeId, pseudo: Pseudo) -> Option<Arc<ComputedValues>> {
        let pseudo = pseudo.selector();
        let styles = self.resolve(dom, id, Some(&pseudo), None)?;
        styles.pseudos.get(&pseudo).cloned()
    }

    /// Matches and cascades one element without keeping its style.
    fn resolve(
        &self,
        dom: &Dom,
        id: NodeId,
        pseudo: Option<&PseudoElement>,
        cache: Option<&mut style::traversal::UndisplayedStyleCache>,
    ) -> Option<style::data::ElementStyles> {
        if id.index() as usize >= self.ids.len() {
            return None;
        }
        let assigned = assigned(dom);
        let guards = StylesheetGuards {
            author: &self.guard.read(),
            ua_or_user: &self.guard.read(),
        };
        let hints: Vec<HintCell> = std::iter::repeat_with(HintCell::default)
            .take(self.slots.len())
            .collect();
        let tree = self.tree(dom, &assigned, &hints);
        let handles: Vec<Handle<'_>> = self.ids.iter().map(|&id| Handle { t: &tree, id }).collect();
        let _ = tree.handles.set(&handles);
        let shared = self.context(guards);
        style::thread_state::enter(ThreadState::LAYOUT);
        let mut thread_local = ThreadLocalStyleContext::new();
        let styles = style::traversal::resolve_style(
            &mut StyleContext {
                shared: &shared,
                thread_local: &mut thread_local,
            },
            N(&handles[id.index() as usize]),
            RuleInclusion::All,
            pseudo,
            cache,
        );
        style::thread_state::exit(ThreadState::LAYOUT);
        Some(styles)
    }

    fn tree<'a>(
        &'a self,
        dom: &'a Dom,
        assigned: &'a std::collections::HashMap<NodeId, NodeId>,
        hints: &'a [HintCell],
    ) -> Tree<'a> {
        Tree {
            dom,
            slots: &self.slots,
            guard: &self.guard,
            handles: std::cell::OnceCell::new(),
            shadows: &self.shadows,
            assigned,
            hints,
            hints_filled: std::cell::RefCell::new(Vec::new()),
            language: std::cell::Cell::new(None),
            containers: &self.containers,
        }
    }

    fn context<'a>(&'a self, guards: StylesheetGuards<'a>) -> SharedStyleContext<'a> {
        SharedStyleContext {
            traversal_flags: TraversalFlags::empty(),
            stylist: &self.stylist,
            options: GLOBAL_STYLE_DATA.options.clone(),
            guards,
            visited_styles_enabled: false,
            animations: Default::default(),
            current_time_for_animations: 0.0,
            snapshot_map: &self.snapshots,
            registered_speculative_painters: &NoPainters,
        }
    }

    fn serialize(style: &ComputedValues, property: &str) -> Option<String> {
        let p = style::properties::PropertyId::parse_enabled_for_all_content(property).ok()?;
        match p.as_shorthand() {
            Ok(shorthand) => Some(shorthand_value(style, shorthand)),
            Err(declaration) => Some(style.computed_value_to_string(declaration)),
        }
    }

    /// Refreshes what matching reads of one element (after its attributes changed).
    fn refresh_one(&mut self, dom: &Dom, id: NodeId) {
        let Some(node) = dom.get(id) else { return };
        let NodeData::Element { name, .. } = &node.data else {
            return;
        };
        let local = name.local.clone();
        let parse = |css: &str| {
            style::properties::parse_style_attribute(
                &containers::marked(css),
                &self.url,
                None,
                QuirksMode::NoQuirks,
                style::stylesheets::CssRuleType::Style,
            )
        };
        let block = |b| Arc::new(self.guard.wrap(b));
        let style_attribute = node.attr("style").map(|css| block(parse(css)));
        let animated = dom.animated(id).map(|css| block(ends::plain(&parse(css))));
        let Some(slot) = self.slots.get_mut(id.index() as usize) else {
            return;
        };
        slot.id = node
            .attr("id")
            .filter(|v| !v.is_empty())
            .map(style::Atom::from);
        slot.classes = node
            .attr("class")
            .map(|c| c.split_ascii_whitespace().map(style::Atom::from).collect())
            .unwrap_or_default();
        slot.style_attribute = style_attribute;
        slot.animated = animated;
        if state::controlled(&local) {
            self.controls.insert(id);
        }
        slot.state = state::state(
            dom,
            id,
            Page {
                top_layer: &self.top_layer,
                defined: &self.defined,
                linked: &[],
            },
            self.reads,
            &self.shown,
        );
        let shown = &*local == "option"
            && dom
                .ancestors(id)
                .find(|&a| dom.get(a).is_some_and(|n| n.is_html("select")))
                .is_some_and(|sel| self.shown.shows(dom, sel, id));
        slot.markers = node::Markers {
            shown,
            popover_open: dom.popover_open(id),
            scripting: &*local == "noscript" && dom.scripting(),
            top_layer: self.top_layer.contains(&id),
        };
    }

    /// Every element's matching data refreshed (the document's, its shadow trees' and any
    /// other live element's); the elements.
    fn refresh(&mut self, dom: &Dom) -> Vec<NodeId> {
        let mut elements = Vec::new();
        self.pointed = pointed_at(dom);
        let bound = dom.index_bound();
        if self.slots.len() < bound {
            self.slots.resize_with(bound, Slot::default);
        }
        for i in 0..bound {
            let Some(id) = dom.node_at(i) else { continue };
            self.ensure_slot(id);
            if dom.get(id).is_some_and(|n| n.local_name().is_some()) {
                self.refresh_one(dom, id);
                elements.push(id);
            }
        }
        elements
    }

    /// Brings each shadow root's styles up to date (its `<style>` and loaded `<link>`
    /// sheets, then its adopted ones). Whether any changed.
    fn sync_shadows(&mut self, dom: &Dom, linked: &[(NodeId, &str)]) -> Vec<NodeId> {
        self.shadow_inputs = shadow_inputs(dom, linked);
        let mut changed = Vec::new();
        // A sheet that many trees adopt is hashed once, known by where its text is.
        let mut shared: foldhash::HashMap<*const u8, u64> = foldhash::HashMap::default();
        let hosts: Vec<(NodeId, NodeId)> = dom.shadow_hosts().collect();
        // A root whose host left the document styles nothing any more.
        let roots: std::collections::HashSet<NodeId> = hosts.iter().map(|&(_, r)| r).collect();
        self.shadows.retain(|r, _| roots.contains(r));
        for (host, root) in hosts {
            let mut texts: Vec<(std::borrow::Cow<'_, str>, &str)> = Vec::new();
            for e in dom.traverse(root) {
                let Edge::Enter(id) = e else { continue };
                let Some(n) = dom.get(id) else { continue };
                let media = n.attr("media").unwrap_or_default();
                if n.is_html("style") {
                    let text = dom.cssom_text(id).map_or_else(
                        || {
                            dom.children(id)
                                .filter_map(|c| match dom.get(c).map(|n| &n.data) {
                                    Some(NodeData::Text(t)) => Some(t.as_str()),
                                    _ => None,
                                })
                                .collect()
                        },
                        str::to_string,
                    );
                    let text = imports::placed(&text, self.url.as_str(), dom).into_owned();
                    texts.push((text.into(), media));
                } else if n.is_html("link")
                    && let Some(css) = dom
                        .cssom_text(id)
                        .or_else(|| linked.iter().find(|(l, _)| *l == id).map(|(_, c)| *c))
                {
                    texts.push((imports::placed(css, self.url.as_str(), dom), media));
                }
            }
            let mut hashes: Vec<u64> = texts.iter().map(|(t, m)| sheet_hash(t, m)).collect();
            for t in dom.adopted(root) {
                hashes.push(*shared.entry(t.as_ptr()).or_insert_with(|| text_hash(t)));
                texts.push(((&**t).into(), ""));
            }
            if self.shadows.get(&root).is_some_and(|s| s.hashes == hashes) {
                continue;
            }
            changed.push(host);
            for (t, _) in &texts {
                self.attrs.extend(attr_names(t));
            }
            let mut styles = style::author_styles::AuthorStyles::new();
            {
                let guard = self.guard.read();
                let mut used = Vec::with_capacity(texts.len());
                for (t, m) in &texts {
                    let sheet = parsed_unique(t, m, &self.url, &used);
                    used.push(sheet.clone());
                    styles.stylesheets.append_stylesheet(sheet, &guard);
                }
                styles.flush(&mut self.stylist, &guard);
            }
            self.shadows.insert(root, ShadowStyles { styles, hashes });
        }
        changed
    }
}

/// The rules of all shadow trees, once each: trees with the same sheets share them.
fn shadow_rules(
    shadows: &std::collections::HashMap<NodeId, ShadowStyles>,
) -> Vec<&style::stylist::CascadeData> {
    let mut seen: foldhash::HashSet<*const style::stylist::CascadeData> =
        foldhash::HashSet::default();
    shadows
        .values()
        .map(|s| &*s.styles.data)
        .filter(|d| seen.insert(std::ptr::from_ref(*d)))
        .collect()
}

/// A fingerprint of what shadow sheets are read from besides logged sheet changes: which
/// shadow roots exist and which linked sheets have loaded (each by node and length).
fn shadow_inputs(dom: &Dom, linked: &[(NodeId, &str)]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let mut roots: Vec<(NodeId, NodeId)> = dom.shadow_hosts().collect();
    roots.sort_unstable();
    roots.hash(&mut h);
    for (id, css) in linked {
        (id, css.len()).hash(&mut h);
    }
    h.finish()
}

/// The elements hovered, pressed, focused and targeted, with their ancestors.
fn pointed_at(dom: &Dom) -> Vec<NodeId> {
    let mut all: Vec<NodeId> = pageon_dom::Pointed::ALL
        .into_iter()
        .filter_map(|how| dom.pointed(how))
        .flat_map(|n| std::iter::successors(Some(n), |&n| dom.flat_parent(n)))
        .collect();
    all.sort_unstable();
    all.dedup();
    all
}

/// The shown options of the `<select>` asked about last: every option asks for its own, and
/// a list may hold a hundred thousand. Forgotten whenever the document may have changed.
#[derive(Debug, Default)]
struct ShownOptions(std::cell::RefCell<Option<(NodeId, std::collections::HashSet<NodeId>)>>);

impl ShownOptions {
    fn shows(&self, dom: &Dom, select: NodeId, option: NodeId) -> bool {
        let mut last = self.0.borrow_mut();
        if last.as_ref().is_none_or(|(s, _)| *s != select) {
            *last = Some((select, shown_options(dom, select).into_iter().collect()));
        }
        last.as_ref().is_some_and(|(_, o)| o.contains(&option))
    }

    fn forget(&mut self) {
        *self.0.get_mut() = None;
    }
}

/// The `<option>`s a `<select>` shows as chosen: its selected ones; for a drop-down with none,
/// the first enabled option (as browsers show it).
fn shown_options(dom: &Dom, select: NodeId) -> Vec<NodeId> {
    let options: Vec<NodeId> = dom
        .traverse(select)
        .filter_map(|e| match e {
            Edge::Enter(id) if dom.get(id).is_some_and(|n| n.is_html("option")) => Some(id),
            _ => None,
        })
        .collect();
    let chosen: Vec<NodeId> = options
        .iter()
        .copied()
        .filter(|&o| {
            dom.control(o)
                .and_then(|c| c.selected)
                .unwrap_or_else(|| dom.get(o).is_some_and(|n| n.attr("selected").is_some()))
        })
        .collect();
    if dom
        .get(select)
        .is_some_and(|n| n.attr("multiple").is_some())
    {
        return chosen;
    }
    if let Some(&last) = chosen.last() {
        return vec![last];
    }
    options
        .into_iter()
        .find(|&o| dom.get(o).is_some_and(|n| n.attr("disabled").is_none()))
        .into_iter()
        .collect()
}

/// Which style an element inherited (its flat-tree parent's, by address; 0: none).
fn parent_style(el: N<'_>) -> usize {
    TElement::traversal_parent(&el)
        .and_then(|p| {
            p.borrow_data().and_then(|d| {
                d.styles
                    .get_primary()
                    .map(|s| std::ptr::from_ref::<ComputedValues>(s) as usize)
            })
        })
        .unwrap_or(0)
}

/// A shorthand from its longhands' resolved values (empty when they cannot form it).
pub fn shorthand_value(
    styles: &ComputedValues,
    shorthand: style::properties::ShorthandId,
) -> String {
    use style::properties::{PropertyDeclaration, PropertyId, ShorthandId};
    if shorthand == ShorthandId::All {
        return String::new();
    }
    let declarations: Vec<PropertyDeclaration> = shorthand
        .longhands()
        .map(|longhand| {
            let mut context = style::values::resolved::Context {
                style: styles,
                for_property: PropertyId::NonCustom(longhand.into()),
                current_longhand: Some(longhand),
            };
            styles.computed_or_resolved_declaration(longhand, Some(&mut context))
        })
        .collect();
    let refs: Vec<&PropertyDeclaration> = declarations.iter().collect();
    let mut css = style_traits::CssStringWriter::new();
    let _ = shorthand.longhands_to_css(&refs, &mut css);
    css
}

/// Each slotted node's slot.
fn assigned(dom: &Dom) -> std::collections::HashMap<NodeId, NodeId> {
    dom.shadow_hosts()
        .flat_map(|(host, _)| dom.slot_assignments(host))
        .collect()
}

fn root_element<'a>(tree: &'a Tree<'a>) -> Option<N<'a>> {
    let handles = tree.handles.get()?;
    let doc = N(&handles[tree.dom.root().index() as usize]);
    let mut at = doc.first_child();
    while let Some(n) = at {
        if n.as_element().is_some() {
            return n.as_element();
        }
        at = n.next_sibling();
    }
    None
}

/// A fast hash of a text (a word at a time, as FxHash), for telling sheets apart. Not keyed:
/// texts are the page's own.
pub fn text_hash(s: &str) -> u64 {
    const K: u64 = 0x517c_c1b7_2722_0a95;
    let b = s.as_bytes();
    let mut h: u64 = b.len() as u64;
    let (words, rest) = b.as_chunks::<8>();
    for w in words {
        h = (h.rotate_left(5) ^ u64::from_le_bytes(*w)).wrapping_mul(K);
    }
    for &x in rest {
        h = (h.rotate_left(5) ^ u64::from(x)).wrapping_mul(K);
    }
    h
}

fn hash(s: &str) -> u64 {
    text_hash(s)
}

struct Recalc<'a> {
    context: SharedStyleContext<'a>,
    count: &'a Cell<usize>,
    changed: &'a std::cell::RefCell<Vec<Changed>>,
    started: &'a std::cell::RefCell<Vec<Started>>,
    /// The children the element in hand passed on.
    noted: std::cell::RefCell<Vec<NodeId>>,
}

// Stylo's traversal is driven through its trait; data is reached through the slots' safe API.
impl<'dom> DomTraversal<N<'dom>> for Recalc<'_> {
    fn process_preorder<F: FnMut(N<'dom>)>(
        &self,
        context: &mut StyleContext<N<'dom>>,
        node: N<'dom>,
        mut note_child: F,
    ) {
        if let Some(el) = node.as_element() {
            #[allow(unsafe_code)]
            // SAFETY: the traversal is sequential and owns the tree's style data while it runs.
            let mut data = unsafe { el.ensure_data() };
            let before = data
                .styles
                .get_primary()
                .map(|p| std::ptr::from_ref::<ComputedValues>(p));
            let styles = &data.styles;
            let old = styles.get_primary().cloned();
            let pseudos = Pseudo::ALL.map(|p| styles.pseudos.get(&p.selector()).cloned());
            let mut noted = self.noted.borrow_mut();
            noted.clear();
            recalc_style_at(self, context, el, &mut data, |n| {
                noted.push(n.id);
                note_child(n);
            });
            if ends::settle(el, context.shared, &mut data, old.as_deref(), self.started) {
                // The element is not a candidate to share its first style with itself.
                context.thread_local.sharing_cache.clear();
                // What changed on an element before its first style has nothing to restyle.
                #[allow(unsafe_code)]
                // SAFETY: as above; it sets a flag of the element's slot.
                unsafe {
                    el.set_handled_snapshot();
                }
                // Children the first pass passed on are not passed on again.
                let noted: std::collections::HashSet<NodeId> = noted.iter().copied().collect();
                recalc_style_at(self, context, el, &mut data, |n| {
                    if !noted.contains(&n.id) {
                        note_child(n);
                    }
                });
            }
            let pseudo = ends::settle_pseudos(el, context, &mut data, &pseudos, self.started);
            if let (Some(old), Some(new)) = (&old, data.styles.get_primary())
                && container_changed(old, new)
            {
                let mut containers = el.t.containers.borrow_mut();
                containers.entry(el.id).or_default().rematch = true;
            }
            // Stylo's damage for what changed (pseudo-elements included); read once and
            // cleared, as Servo's layout does: else Stylo visits the element on every
            // traversal that passes its parent.
            let after = data
                .styles
                .get_primary()
                .map(|p| std::ptr::from_ref::<ComputedValues>(p));
            if before != after || pseudo || !data.damage.is_empty() {
                self.changed.borrow_mut().push(Changed {
                    element: el.id,
                    layout: before.is_none()
                        || pseudo
                        || data.damage.contains(RestyleDamage::RELAYOUT),
                });
            }
            data.clear_restyle_flags_and_damage();
            el.slot().styled_under.set(el.t.dom.parent(el.id));
            el.slot().inherited_from.set(parent_style(el));
            self.count.set(self.count.get() + 1);
            #[allow(unsafe_code)]
            // SAFETY: as above.
            unsafe {
                el.unset_dirty_descendants();
            }
        }
    }

    fn needs_postorder_traversal() -> bool {
        false
    }

    fn process_postorder(&self, _context: &mut StyleContext<N<'dom>>, _node: N<'dom>) {}

    fn shared_context(&self) -> &SharedStyleContext<'_> {
        &self.context
    }
}

// The traversal runs on one thread: the slots' cells are never shared across threads.
#[allow(unsafe_code)]
unsafe impl Sync for Recalc<'_> {}

/// One author sheet: what it was matched by, and its parsed chunks in cascade order (the
/// sheet, then rules appended to it later).
struct Author {
    /// [`sheet_hash`] of its text and media.
    hash: u64,
    /// Its text's length and [`text_hash`], and its first bytes: a later text that starts with
    /// it grew at its end.
    len: usize,
    text: u64,
    head: [u8; 16],
    media: String,
    /// Its text ends between rules (outside any block, comment or string) and declares no
    /// namespace: rules appended to it parse alike in a sheet of their own.
    open: bool,
    chunks: Vec<DocumentStyleSheet>,
}

impl Author {
    fn new(hash: u64, css: &str, media: &str) -> Self {
        let mut a = Self {
            hash,
            len: 0,
            text: 0,
            head: [0; 16],
            media: media.to_string(),
            open: false,
            chunks: Vec::new(),
        };
        a.grown(hash, css);
        a
    }

    /// Takes `css` as its text now.
    fn grown(&mut self, hash: u64, css: &str) {
        self.hash = hash;
        self.len = css.len();
        self.text = text_hash(css);
        self.head = [0; 16];
        let n = css.len().min(16);
        self.head[..n].copy_from_slice(&css.as_bytes()[..n]);
        self.open = ends_between_rules(css) && !has_at_rule(css, "@namespace");
    }

    /// `css` is this sheet's text with rules appended.
    fn grew_into(&self, css: &str, media: &str) -> bool {
        self.open
            && self.chunks.len() < 32
            && self.len < css.len()
            && media == self.media
            && css.as_bytes()[..self.len.min(16)] == self.head[..self.len.min(16)]
            && css.is_char_boundary(self.len)
            && text_hash(&css[..self.len]) == self.text
            && !["@import", "@charset", "@namespace"]
                .iter()
                .any(|r| has_at_rule(&css[self.len..], r))
    }
}

/// Queries of the element's content can find another container than before. That it stopped
/// being one is Stylo's to follow.
fn container_changed(old: &ComputedValues, new: &ComputedValues) -> bool {
    if std::ptr::eq(old, new) {
        return false;
    }
    let (a, b) = (old.get_box(), new.get_box());
    let (from, to) = (a.get_container_type(), b.get_container_type());
    a.get_container_name() != b.get_container_name()
        || to.is_size_container_type()
            && (from != to || a.get_display().is_contents() != b.get_display().is_contents())
}

/// `css` names the at-rule `name` (ASCII case-insensitive).
fn has_at_rule(css: &str, name: &str) -> bool {
    css.match_indices('@').any(|(i, _)| {
        css.as_bytes()
            .get(i..i + name.len())
            .is_some_and(|w| w.eq_ignore_ascii_case(name.as_bytes()))
    })
}

/// `css` ends outside any block, comment or string.
fn ends_between_rules(css: &str) -> bool {
    let b = css.as_bytes();
    let (mut depth, mut i) = (0i64, 0);
    while i < b.len() {
        match b[i] {
            b'{' => depth += 1,
            b'}' => depth -= 1,
            b'\\' => i += 1,
            b'/' if b.get(i + 1) == Some(&b'*') => match css[i + 2..].find("*/") {
                Some(end) => i += end + 3,
                None => return false,
            },
            q @ (b'"' | b'\'') => {
                i += 1;
                while i < b.len() && b[i] != q {
                    if b[i] == b'\\' {
                        i += 1;
                    } else if b[i] == b'\n' {
                        break;
                    }
                    i += 1;
                }
                if i >= b.len() {
                    return false;
                }
            }
            _ => {}
        }
        if depth < 0 {
            return false;
        }
        i += 1;
    }
    depth == 0
}

/// The last sheets matched in order to the new ones (the most matches, a sheet that stayed
/// before one that grew): `(old, new, stayed)`. Equal sheets at both ends pair up directly, so
/// a change among hundreds of sheets compares only those around it.
fn matched(old: &[Author], new: &[(u64, &str, &str)]) -> Vec<(usize, usize, bool)> {
    let same = |(a, s): &(&Author, &(u64, &str, &str))| a.hash == s.0;
    let head = old.iter().zip(new).take_while(same).count();
    let (rest, more) = (&old[head..], &new[head..]);
    let tail = rest
        .iter()
        .rev()
        .zip(more.iter().rev())
        .take_while(same)
        .count();
    let (n, m) = (rest.len(), more.len());
    let mut out: Vec<_> = (0..head).map(|i| (i, i, true)).collect();
    out.extend(
        matched_between(&rest[..n - tail], &more[..m - tail])
            .into_iter()
            .map(|(i, j, exact)| (head + i, head + j, exact)),
    );
    out.extend((0..tail).map(|k| (old.len() - tail + k, new.len() - tail + k, true)));
    out
}

/// [`matched`] for lists that differ at both ends, by dynamic programming.
fn matched_between(old: &[Author], new: &[(u64, &str, &str)]) -> Vec<(usize, usize, bool)> {
    let (n, m) = (old.len(), new.len());
    let rel = |i: usize, j: usize| -> u32 {
        let (h, css, media) = new[j];
        if old[i].hash == h {
            2
        } else if old[i].grew_into(css, media) {
            1
        } else {
            0
        }
    };
    let mut r = vec![0u32; n * m];
    for i in 0..n {
        for j in 0..m {
            r[i * m + j] = rel(i, j);
        }
    }
    // best[i][j]: the most weight matching old[i..] to new[j..].
    let mut best = vec![0u32; (n + 1) * (m + 1)];
    let at = |i: usize, j: usize| i * (m + 1) + j;
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            let w = r[i * m + j];
            let take = if w > 0 { w + best[at(i + 1, j + 1)] } else { 0 };
            best[at(i, j)] = take.max(best[at(i + 1, j)]).max(best[at(i, j + 1)]);
        }
    }
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        let w = r[i * m + j];
        if w > 0 && best[at(i, j)] == w + best[at(i + 1, j + 1)] {
            out.push((i, j, w == 2));
            i += 1;
            j += 1;
        } else if best[at(i + 1, j)] >= best[at(i, j + 1)] {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

/// The hash [`Styler::set_sheets`] compares: the text's [`text_hash`], and the media list's when
/// there is one.
pub fn sheet_hash(css: &str, media: &str) -> u64 {
    let h = text_hash(css);
    if media.trim().is_empty() {
        h
    } else {
        h ^ text_hash(media).rotate_left(17)
    }
}

#[cfg(test)]
mod sheet_matching {
    use super::*;

    /// Pairing equal ends directly loses nothing against comparing every pair: on random lists
    /// with moved, repeated, changed and grown sheets the matches weigh the same, in order.
    #[test]
    fn equal_ends_pair_as_well_as_a_full_comparison() {
        let pool: Vec<String> = (0..4)
            .flat_map(|i| [format!("a{i}{{}}"), format!("a{i}{{}}b{{}}")])
            .collect();
        let weight = |pairs: &[(usize, usize, bool)]| -> usize {
            pairs.iter().map(|p| if p.2 { 2 } else { 1 }).sum()
        };
        let mut seed = 7u64;
        let mut below = |n: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) as usize % n
        };
        for _ in 0..3000 {
            let old: Vec<usize> = (0..below(7)).map(|_| below(pool.len())).collect();
            let mut new = old.clone();
            for _ in 0..below(4) {
                let at = below(new.len() + 1);
                match below(3) {
                    0 if at < new.len() => drop(new.remove(at)),
                    1 if at < new.len() => new[at] = below(pool.len()),
                    _ => new.insert(at, below(pool.len())),
                }
            }
            let old: Vec<Author> = old
                .iter()
                .map(|&i| Author::new(sheet_hash(&pool[i], ""), &pool[i], ""))
                .collect();
            let new: Vec<(u64, &str, &str)> = new
                .iter()
                .map(|&i| (sheet_hash(&pool[i], ""), pool[i].as_str(), ""))
                .collect();
            let pairs = matched(&old, &new);
            assert_eq!(weight(&pairs), weight(&matched_between(&old, &new)));
            assert!(pairs.windows(2).all(|w| w[0].0 < w[1].0 && w[0].1 < w[1].1));
        }
    }
}
