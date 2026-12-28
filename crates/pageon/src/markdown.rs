//! The `markdown` view: the page's main content as Markdown, for reading.
//!
//! - Main content: the `main` landmark, else the only `<article>`, else the body without
//!   banner, navigation, complementary and footer landmarks. The whole-page scope keeps them
//!   all (navigation, header, footer, asides), for readers that need the site around the text.
//! - Visible text only (computed style and boxes), so text hidden from sighted users, which is
//!   where injected instructions hide, never reaches the reader unasked. A shown icon link has
//!   its name. On request, what the page hides follows in a part of its own, after a mark.
//! - What a click on a shown control opens (a tab, an accordion, `<details>`, a menu) is read in
//!   place, between marks. The last line counts what was left out.
//! - Links use AX reference labels. Optional definitions follow the retained body.
//! - Page text is escaped, so it cannot forge links, emphasis or headings.
//! - Cut to the budget, keeping the head and the tail.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use pageon_ax::Tree;
use pageon_dom::{Dom, Edge, NodeData, NodeId};
use pageon_layout::{Joint, Layout, Viewport, Visibility};
use url::Url;

use crate::{Budget, Document, MarkdownLinks, MarkdownOptions};

/// Landmarks left out when the main content falls back to the body.
const CHROME: &[&str] = &[
    "banner",
    "navigation",
    "complementary",
    "contentinfo",
    "search",
];
/// Elements that never contribute text.
const SKIP: &[&str] = &[
    "head", "script", "style", "template", "noscript", "iframe", "object", "embed", "canvas",
    "svg", "input", "select", "textarea", "option", "datalist", "nav",
];
/// Elements that start and end a block.
const BLOCKS: &[&str] = &[
    "p",
    "div",
    "section",
    "article",
    "main",
    "header",
    "footer",
    "aside",
    "form",
    "fieldset",
    "figure",
    "figcaption",
    "address",
    "details",
    "summary",
    "legend",
    "caption",
    "center",
    "body",
    "html",
    "hgroup",
    "dl",
    "dd",
    "dt",
    "search",
];

/// Starts the part that holds what the page does not show. Page text cannot write it: a line of
/// page text does not start with `@`. Nothing ends the part, so nothing can pretend to.
const HIDDEN: &str = "@hidden not visible on the page:";
/// Stands for that part when the budget has no room for it.
const NO_ROOM: &str = "@hidden left out (a larger budget shows it)";

/// Around what a click opens, in place.
const COLLAPSED: &str = "@collapsed";
const END: &str = "@end";
/// Starts the line that counts what the view does not hold.
const LEFT_OUT: &str = "@left-out ";

/// Whether a line of page text would pass for one of the engine's.
fn poses(line: &str) -> bool {
    [COLLAPSED, END, LEFT_OUT.trim_end(), "@hidden", "@markdown"]
        .iter()
        .any(|mark| line.starts_with(mark))
}

/// A view without the line that counts what was left out: for files, which the next crawl
/// compares.
pub(crate) fn without_count(view: &str) -> String {
    let lines = view.lines().filter(|l| !l.starts_with(LEFT_OUT));
    lines.collect::<Vec<_>>().join("\n").trim_end().to_owned()
}

/// The part of a view that a person can see.
pub(crate) fn visible(view: &str) -> &str {
    view.split_once(HIDDEN).map_or(view, |(seen, _)| seen)
}

/// How what follows is read.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Sight {
    /// As the page shows it.
    Page,
    /// Inside what only a clip hides, such as a carousel's next slide.
    Slid,
    /// Inside a tab panel no one opened: layout says hidden, the `hidden` attribute decides.
    Panel,
    /// For the hidden part: all but what the page shows.
    Unseen,
}

/// Levels that are read. The parser nests to 513, and a level may count twice (a list and its
/// item); only a script builds deeper trees.
const MOST_NESTED: usize = 1200;

/// Longest name (characters) an icon link is read with: a label is short.
const LABEL: usize = 100;

struct Md<'a> {
    nav: u32,
    dom: &'a Dom,
    layout: &'a Layout,
    tree: &'a Tree,
    base: Option<Url>,
    refs: HashMap<i64, String>,
    episode: Option<&'a pageon_agent::Episode>,
    definitions: Option<HashMap<String, String>>,
    skip: HashSet<NodeId>,
    /// What a click on a shown control opens (tab panels, accordions, menus, the text of a
    /// `<details>`), and that control.
    panels: HashMap<NodeId, NodeId>,
    /// The panels that were read.
    opened: HashSet<NodeId>,
    /// For the hidden part: elements by `id`.
    ids: HashMap<&'a str, NodeId>,
    sight: Sight,
    /// Where a table of only a header ended, and its width.
    header: Option<(usize, usize)>,
    /// Levels entered, and whether one past [`MOST_NESTED`] was left out.
    level: usize,
    cut: bool,
    /// The whole page: landmarks and `<nav>` stay.
    whole_page: bool,
    out: String,
    line: String,
}

pub(crate) fn render(
    doc: &Document,
    viewport: Viewport,
    budget: Budget,
    episode: Option<&pageon_agent::Episode>,
    MarkdownOptions {
        links,
        whole_page,
        hidden,
    }: MarkdownOptions,
) -> String {
    let episode = episode.filter(|_| links != MarkdownLinks::Inline);
    let layout = doc.layout(viewport);
    // Shadow trees: the composed page, as it renders.
    let flat = doc.flat_dom();
    let dom: &pageon_dom::Dom = &flat;
    let tree = Tree::build(dom, Some(&layout));
    // Backend IDs already include the DOM generation. Avoid walking the DOM per ref.
    let refs = if episode.is_some() || links == MarkdownLinks::Inline {
        HashMap::new()
    } else {
        let capture = doc.capture(viewport);
        pageon_agent::ref_map(&capture)
            .into_iter()
            .filter(|(k, _)| k.frame_id == "F0" && k.nav == capture.meta.nav_counter)
            .map(|(k, r)| (k.backend_id, r))
            .collect()
    };
    let mut md = Md {
        nav: doc.nav,
        dom,
        layout: &layout,
        tree: &tree,
        base: Url::parse(doc.final_url()).ok().map(|u| dom.base_url(&u)),
        refs,
        episode,
        definitions: (links == MarkdownLinks::Definitions).then(HashMap::new),
        skip: HashSet::new(),
        panels: HashMap::new(),
        opened: HashSet::new(),
        ids: HashMap::new(),
        sight: Sight::Page,
        header: None,
        level: 0,
        cut: false,
        whole_page,
        out: String::new(),
        line: String::new(),
    };
    md.panels = md.tab_panels();
    for c in crate::disclosure::closed(dom, &layout) {
        for id in c.content {
            md.panels.entry(id).or_insert(c.control);
        }
    }
    let (root, skip) = if whole_page {
        (Some(dom.root()), HashSet::new())
    } else {
        main_content(&md)
    };
    md.skip = skip;
    if let Some(root) = root {
        md.block(root, 0);
        md.flush();
    }
    if md.cut {
        let _ = write!(
            md.out,
            "\n\n… content nested deeper than {MOST_NESTED} levels is not shown"
        );
    }
    let title = tree
        .nodes()
        .first()
        .map(|n| n.name.as_str())
        .unwrap_or_default();
    let mut header = format!(
        "@markdown v2 {} {} budget:{budget}",
        pageon_agent::quote::quote(title),
        destination(doc.final_url())
    );
    if layout.error().is_some() {
        header.push_str(" layout:unavailable");
    }
    if let Some(sites) = crate::policy::withheld(&doc.held) {
        let _ = write!(header, " held:{sites}");
    }
    let count = root.and_then(|root| md.left_out(root, hidden));
    let spent = count.as_ref().map_or(0, |c| budget.count(c) + 2);
    let count = count.filter(|_| spent * 4 <= budget.max_tokens);
    let room = Budget {
        max_tokens: budget.max_tokens - count.as_ref().map_or(0, |_| spent),
        ..budget
    };
    let mut text = fit(&header, md.out.trim(), md.definitions.as_ref(), room);
    if let Some(count) = count {
        text.push_str("\n\n");
        text.push_str(&count);
    }
    if hidden {
        let part = md.hidden_part();
        if !part.is_empty() {
            let left = budget.max_tokens.saturating_sub(budget.count(&text) + 2);
            let room = Budget {
                max_tokens: left,
                ..budget
            };
            let add = if left >= 4 * budget.count(HIDDEN) {
                fit(HIDDEN, &part, None, room)
            } else if left >= budget.count(NO_ROOM) {
                NO_ROOM.to_owned()
            } else {
                String::new()
            };
            if !add.is_empty() {
                text.push_str("\n\n");
                text.push_str(&add);
            }
        }
    }
    text
}

fn destination(url: &str) -> String {
    pageon_env::redact_params(url)
        .replace('\0', "%00")
        .replace('\r', "%0D")
        .replace('\n', "%0A")
        .replace(' ', "%20")
        .replace('(', "%28")
        .replace(')', "%29")
}

/// A line without its quote and list-item lead: where a code fence or a table row starts.
/// Page text cannot start one: it is escaped, and a fence is longer than any run of
/// backticks in its code.
fn bare(line: &str) -> &str {
    line.trim_end()
        .trim_start_matches(|c: char| matches!(c, ' ' | '>' | '-' | '.') || c.is_ascii_digit())
}

// Offsets partition the body without changing whitespace. Keep links, fenced
// code and table rows atomic. Fitting only ever removes whole pieces.
fn boundaries(body: &str, width: usize) -> Vec<usize> {
    let mut ends = vec![0];
    let mut offset = 0;
    let mut fence = "";
    for line in body.split_inclusive('\n') {
        let marker = bare(line);
        if !fence.is_empty() {
            if marker == fence {
                fence = "";
            }
        } else if marker.starts_with("```") {
            fence = marker;
        } else if !marker.starts_with('|') && line.len() > width {
            let mut start = 0;
            let mut space = 0;
            let mut link = false;
            let mut escaped = false;
            let mut code = false;
            for (i, c) in line.char_indices() {
                if c == '\0' {
                    link = !link;
                    continue;
                }
                if escaped {
                    escaped = false;
                    continue;
                }
                escaped = !code && c == '\\';
                if c == '`' {
                    code = !code;
                    continue;
                }
                if link || code {
                    continue;
                }
                if c.is_whitespace() {
                    space = i;
                }
                if i - start >= width {
                    start = if space > start { space } else { i };
                    ends.push(offset + start);
                }
            }
        }
        offset += line.len();
        if fence.is_empty() {
            ends.push(offset);
        }
    }
    ends
}

fn fit(
    header: &str,
    body: &str,
    definitions: Option<&HashMap<String, String>>,
    budget: Budget,
) -> String {
    // A very long title or data URL must leave room for the body.
    let short;
    let header = if budget.count(header) > budget.max_tokens / 2 {
        short = format!("@markdown v2 \"…\" … budget:{budget}");
        if budget.count(&short) > budget.max_tokens {
            return String::new();
        }
        &short
    } else {
        header
    };
    if body.is_empty() {
        return header.to_owned();
    }
    let width = (budget.max_tokens / 8).clamp(16, 512);
    let ends = boundaries(body, width);
    let count = ends.len() - 1;
    let line_start = |at: usize| at == 0 || body.as_bytes()[at - 1] == b'\n';
    let render = |n: usize, tail_only: bool| {
        let mut output = format!("{header}\n\n");
        // What follows the cut starts at the start of a line; without one, all goes to the head.
        let tail = |n: usize| {
            let starts = ends[count - n..count].iter();
            starts.copied().find(|&at| line_start(at))
        };
        let (head, tail) = if n == count {
            (body.len(), None)
        } else if tail_only {
            (0, tail(n))
        } else {
            match tail(n / 2) {
                Some(at) => (ends[n.div_ceil(2)], Some(at)),
                None => (ends[n], None),
            }
        };
        // Both sides of the cut say when they are inside something collapsed.
        let ending = format!("\n{END}").repeat(collapsed_levels(&body[..head]));
        let head = format!("{}{ending}", body[..head].trim_end());
        let tail = tail.map_or(String::new(), |at| {
            let levels = collapsed_levels(&body[..at]);
            format!(
                "{}{}",
                format!("{COLLAPSED}\n").repeat(levels),
                body[at..].trim_start()
            )
        });
        let mut urls = String::new();
        let mut seen = HashSet::new();
        for (i, part) in [&head, &tail].into_iter().enumerate() {
            if i == 1 && n != count {
                let _ = write!(
                    output,
                    "\n… {} blocks omitted (a larger budget shows them)",
                    count - n
                );
                if !part.is_empty() {
                    output.push('\n');
                }
            }
            for (j, token) in part.split('\0').enumerate() {
                output.push_str(token);
                if j % 2 == 1
                    && let Some(map) = definitions
                    && let Some((_, label)) = token.rsplit_once("][")
                    && let Some(r) = label.strip_suffix(']')
                    && let Some(url) = map.get(r)
                    && seen.insert(r)
                {
                    let _ = write!(urls, "\n[{r}]: {url}");
                }
            }
        }
        if !urls.is_empty() {
            output.push('\n');
            output.push_str(&urls);
        }
        output
    };
    // Never tokenize an entire oversized document just to discard its middle.
    let mut low = 0;
    let mut high = count;
    let mut best = render(0, false);
    if budget.count(&best) > budget.max_tokens {
        best = header.to_string();
    }
    let mut tail_only = false;
    while low < high {
        let n = if low == 0 && body.len() <= budget.max_tokens.saturating_mul(4) && high == count {
            count
        } else if low == 0 && high == count {
            1
        } else {
            (low + (high - low).div_ceil(2)).min(low.saturating_mul(2).max(1))
        };
        let candidate = render(n, tail_only);
        if budget.count(&candidate) <= budget.max_tokens {
            low = n;
            best = candidate;
        } else {
            if n == 1 && count > 1 && !tail_only {
                // An indivisible opening table row or code block may exceed the budget.
                tail_only = true;
                high = count - 1;
                continue;
            }
            high = n - 1;
        }
    }
    best
}

/// How many collapsed parts are open at the end of `body`.
fn collapsed_levels(body: &str) -> usize {
    body.lines()
        .filter(|l| l.contains('@'))
        .map(|l| (l.trim_start().starts_with('-'), bare(l)))
        .fold(0, |levels: usize, (item, l)| match l {
            END => levels.saturating_sub(1),
            // An item of a list that is collapsed ends with the item.
            _ if !item && l.starts_with(COLLAPSED) => levels + 1,
            _ => levels,
        })
}

/// The main-content root, and subtrees to leave out.
fn main_content(md: &Md<'_>) -> (Option<NodeId>, HashSet<NodeId>) {
    let (dom, tree) = (md.dom, md.tree);
    let rendered = |n: &pageon_ax::AxNode| {
        n.ignored
            .is_none_or(|i| i == pageon_ax::Ignored::Presentational)
    };
    let by_role = |role: &str| {
        tree.nodes()
            .iter()
            .filter(|n| n.role == role && rendered(n))
            .map(|n| n.dom)
            .collect::<Vec<_>>()
    };
    if let Some(&main) = by_role("main").first() {
        return (Some(main), HashSet::new());
    }
    let body = dom.traverse(dom.root()).find_map(|e| match e {
        Edge::Enter(id) if dom.get(id).is_some_and(|n| n.is_html("body")) => Some(id),
        _ => None,
    });
    let skip: HashSet<_> = tree
        .nodes()
        .iter()
        .filter(|n| CHROME.contains(&n.role))
        .map(|n| n.dom)
        .collect();
    let root = body.unwrap_or(dom.root());
    // The page's one article, unless most of the text is elsewhere: a home page may mark only
    // its lead story.
    if let [article] = by_role("article")[..]
        && md.weight(article, &skip) * 4 >= md.weight(root, &skip)
    {
        return (Some(article), HashSet::new());
    }
    (Some(root), skip)
}

/// Whether an element's own content is shown to a sighted reader (its ancestors decide too).
pub(crate) fn shown(layout: &Layout, id: NodeId) -> bool {
    !layout.out_of_sight(id) && rendered(layout, id)
}

/// The text `t` of node `id`, unless its element paints text in no colour.
pub(crate) fn ink<'t>(layout: &Layout, dom: &pageon_dom::Dom, id: NodeId, t: &'t str) -> &'t str {
    if dom.parent(id).is_some_and(|p| layout.text_unpainted(p)) {
        ""
    } else {
        t
    }
}

/// [`shown`], wherever its box is.
fn rendered(l: &Layout, id: NodeId) -> bool {
    match l.visibility(id) {
        Visibility::Visible => true,
        Visibility::NotRendered => false,
        // No box of its own: `display: contents` or an empty inline; its children decide.
        Visibility::Hidden => {
            l.style(id, "display").as_deref() == Some("contents")
                || (l
                    .style(id, "opacity")
                    .and_then(|o| o.parse::<f32>().ok())
                    .unwrap_or(1.0)
                    > 0.01
                    && !matches!(
                        l.style(id, "visibility").as_deref(),
                        Some("hidden" | "collapse")
                    )
                    && l.box_of(id).is_none())
        }
    }
}

/// Whether the element is hidden by `visibility`: its own text is, and a child element is
/// unless it says otherwise.
fn veiled(l: &Layout, id: NodeId) -> bool {
    l.visibility(id) == Visibility::Hidden
        && matches!(
            l.style(id, "visibility").as_deref(),
            Some("hidden" | "collapse")
        )
}

/// Whether an element that is not [`shown`] leaves it to its child elements: one hidden by
/// `visibility`, or a box with no area that clips nothing (`overflow: visible`), where what
/// overflows it is painted (absolutely positioned children, floats).
fn passes(l: &Layout, id: NodeId) -> bool {
    l.visibility(id) != Visibility::NotRendered
        && l.style(id, "opacity")
            .and_then(|o| o.parse::<f32>().ok())
            .unwrap_or(1.0)
            > 0.01
        && (veiled(l, id)
            || l.box_of(id).is_some_and(|r| r.area() < 1.0)
                && ["overflow-x", "overflow-y"]
                    .iter()
                    .all(|p| l.style(id, p).as_deref() == Some("visible")))
        && !l.out_of_sight(id)
}

/// Whether a person sees text `id`, or anything in element `id`, as far as its ancestors let
/// them: what the plain text and extracted records hold.
pub(crate) fn seen(layout: &Layout, dom: &Dom, id: NodeId) -> bool {
    match dom.get(id).map(|n| &n.data) {
        Some(NodeData::Element { .. }) => shown(layout, id) || passes(layout, id),
        Some(NodeData::Text(_)) => dom.parent(id).is_none_or(|p| {
            !layout.text_unpainted(p)
                && (shown(layout, p) || layout.visibility(id) == Visibility::Visible)
        }),
        _ => true,
    }
}

/// `1 link`, `2 links`.
fn many(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// Escapes Markdown syntax in page text.
fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(
            c,
            '\\' | '*' | '_' | '`' | '[' | ']' | '<' | '>' | '#' | '|' | '~'
        ) {
            out.push('\\');
        }
        out.push(if c == '\0' { '�' } else { c });
    }
    out
}

impl Md<'_> {
    /// Elements that contribute no text: `<nav>` only outside the whole-page scope and the
    /// hidden part, where it is a closed menu.
    fn skipped(&self, tag: &str) -> bool {
        SKIP.contains(&tag) && !(tag == "nav" && (self.whole_page || self.sight == Sight::Unseen))
    }

    fn tag(&self, id: NodeId) -> &str {
        self.dom
            .get(id)
            .filter(|n| n.namespace() == Some(pageon_dom::Namespace::Html))
            .and_then(|n| n.local_name())
            .unwrap_or("")
    }

    fn attr(&self, id: NodeId, k: &str) -> Option<&str> {
        self.dom.get(id).and_then(|n| n.attr(k))
    }

    /// Characters of shown text under `id`, outside the subtrees of `skip`.
    fn weight(&self, id: NodeId, skip: &HashSet<NodeId>) -> usize {
        self.dom
            .children(id)
            .map(|c| match self.dom.get(c).map(|n| &n.data) {
                Some(NodeData::Text(_)) if veiled(self.layout, id) => 0,
                Some(NodeData::Text(t)) => self
                    .ink(c, t)
                    .split_whitespace()
                    .map(|w| w.chars().count())
                    .sum(),
                Some(NodeData::Element { .. }) => {
                    let read = !skip.contains(&c)
                        && !self.skipped(self.tag(c))
                        && (self.shown(c) || self.through(c));
                    if read { self.weight(c, skip) } else { 0 }
                }
                _ => 0,
            })
            .sum()
    }

    /// The text of a node as it is painted (in a panel no one opened, as written).
    fn ink<'t>(&self, id: NodeId, t: &'t str) -> &'t str {
        match self.sight {
            Sight::Panel | Sight::Unseen => t,
            Sight::Page | Sight::Slid => ink(self.layout, self.dom, id, t),
        }
    }

    /// Whether the element's content is shown to a sighted reader.
    fn shown(&self, id: NodeId) -> bool {
        if self.skip.contains(&id) {
            return false;
        }
        match self.sight {
            Sight::Page => shown(self.layout, id),
            // It renders as it will in view; text for screen readers sits in a 1 px box.
            Sight::Slid => {
                self.layout
                    .box_of(id)
                    .is_none_or(|r| r.width > 1.0 && r.height > 1.0)
                    && rendered(self.layout, id)
            }
            Sight::Panel => {
                self.attr(id, "aria-hidden") != Some("true")
                    && (self.attr(id, "hidden").is_none() || self.panels.contains_key(&id))
            }
            Sight::Unseen => !self.opened.contains(&id) && !shown(self.layout, id),
        }
    }

    /// Whether `id` is a panel to read as its tab would show it.
    fn opens(&self, id: NodeId) -> bool {
        self.sight != Sight::Unseen
            && self.panels.contains_key(&id)
            && !self.opened.contains(&id)
            && !self.skip.contains(&id)
    }

    /// An element that is not shown but whose child elements decide ([`passes`]). Its own text
    /// is read only where that is visible.
    fn through(&self, id: NodeId) -> bool {
        matches!(self.sight, Sight::Page | Sight::Slid)
            && !self.skip.contains(&id)
            && passes(self.layout, id)
    }

    /// Hidden `role=tabpanel` elements that a shown `role=tab` controls (`aria-controls`) or
    /// labels (`aria-labelledby`): content behind tabs, as a person reads it by clicking.
    /// A hidden panel no visible tab opens stays out (hidden text is an injection carrier).
    fn tab_panels(&self) -> HashMap<NodeId, NodeId> {
        let mut tabs = HashMap::new();
        let mut panels = Vec::new();
        for e in self.dom.traverse(self.dom.root()) {
            let Edge::Enter(id) = e else { continue };
            match self.attr(id, "role") {
                Some("tab") if shown(self.layout, id) => {
                    if let Some(i) = self.attr(id, "id") {
                        tabs.insert(i.to_owned(), id);
                    }
                    for c in self
                        .attr(id, "aria-controls")
                        .unwrap_or("")
                        .split_whitespace()
                    {
                        tabs.insert(format!("controls:{c}"), id);
                    }
                }
                // Also one that peeks in beside the current one: its text may be cut off.
                Some("tabpanel")
                    if self.attr(id, "aria-hidden") == Some("true") || !shown(self.layout, id) =>
                {
                    panels.push(id);
                }
                _ => {}
            }
        }
        panels
            .into_iter()
            .filter_map(|p| {
                let named = self
                    .attr(p, "id")
                    .and_then(|i| tabs.get(&format!("controls:{i}")));
                let labels = self.attr(p, "aria-labelledby").unwrap_or("");
                let tab = named.or_else(|| labels.split_whitespace().find_map(|l| tabs.get(l)));
                Some((p, *tab?))
            })
            .collect()
    }

    /// Reads what follows as the content of panel `id`; returns the state to restore after.
    fn enter_panel(&mut self, id: NodeId) -> Sight {
        self.opened.insert(id);
        let outside = self.sight;
        self.sight = if outside != Sight::Panel && rendered(self.layout, id) {
            Sight::Slid
        } else {
            Sight::Panel
        };
        outside
    }

    /// Reads what one click opens, between marks that name the control. `panel` may be a text
    /// right in a `<details>`.
    fn collapsed(&mut self, panel: NodeId, depth: usize) {
        self.flush();
        let before = self.out.len();
        let control = self.panels.get(&panel).copied().unwrap_or(panel);
        let name = crate::disclosure::name(self.dom, control, &mut { 1000 });
        if name.is_empty() {
            let _ = write!(self.out, "{COLLAPSED}\n\n");
        } else {
            let name = pageon_agent::quote::quote(&pageon_agent::quote::clip(&name, 60));
            let _ = write!(self.out, "{COLLAPSED} {name}\n\n");
        }
        let start = self.out.len();
        // The rest of a `<details>` is one part.
        let after =
            std::iter::successors(self.dom.next_sibling(panel), |&n| self.dom.next_sibling(n));
        let alike =
            after.filter(|n| self.panels.get(n) == Some(&control) && !self.skip.contains(n));
        let content: Vec<NodeId> = std::iter::once(panel).chain(alike).collect();
        for id in content {
            let outside = self.enter_panel(id);
            let tag = self.tag(id);
            if tag == "li" || self.skipped(tag) {
                self.block(id, depth);
            } else {
                self.node(id, depth);
            }
            self.sight = outside;
        }
        self.flush();
        if self.out.len() == start {
            self.out.truncate(before);
        } else {
            let _ = write!(self.out, "{END}\n\n");
        }
    }

    /// The line that counts what the view does not hold; `None` when that is nothing. `root`
    /// is what was read.
    fn left_out(&mut self, root: NodeId, hidden: bool) -> Option<String> {
        struct At {
            id: NodeId,
            seen: bool,
            read: bool,
            /// In what was read as collapsed.
            opened: bool,
            /// Its part in `parts`.
            part: Option<usize>,
        }
        const PARTS: [(&str, &str); 6] = [
            ("navigation", "navigation"),
            ("banner", "header"),
            ("complementary", "aside"),
            ("search", "search"),
            ("contentinfo", "footer"),
            ("", "other text"),
        ];
        self.sight = Sight::Page;
        let dom = self.dom;
        let (mut links, mut words) = ([0usize; PARTS.len()], [0usize; PARTS.len()]);
        let (mut fields, mut unseen, mut pictures) = (0usize, 0usize, 0usize);
        let mut path: Vec<At> = Vec::new();
        let mut mute = None;
        for e in dom.traverse(dom.root()) {
            match e {
                Edge::Leave(id) => {
                    if mute == Some(id) {
                        mute = None;
                    }
                    if path.last().is_some_and(|a| a.id == id) {
                        path.pop();
                    }
                }
                Edge::Enter(_) if mute.is_some() => {}
                Edge::Enter(id) => {
                    let up = path.last();
                    let opened = up.is_some_and(|a| a.opened) || self.opened.contains(&id);
                    let (seen, read, part) = up.map_or((true, root == dom.root(), None), |a| {
                        (a.seen, a.read, a.part)
                    });
                    match dom.get(id).map(|n| &n.data) {
                        Some(NodeData::Text(t)) => {
                            let n = t.split_whitespace().count();
                            if n == 0 || opened {
                            } else if !seen || self.ink(id, t).is_empty() {
                                unseen += n;
                            } else if !read {
                                words[part.unwrap_or(PARTS.len() - 1)] += n;
                            }
                        }
                        Some(NodeData::Element { .. }) => {
                            let tag = self.tag(id);
                            if matches!(tag, "input" | "select" | "textarea") {
                                let button = matches!(
                                    self.attr(id, "type"),
                                    Some("hidden" | "submit" | "button" | "reset" | "image")
                                );
                                fields += usize::from(seen && !button && self.shown(id));
                            }
                            if SKIP.contains(&tag) && tag != "nav" {
                                mute = Some(id);
                                continue;
                            }
                            let seen = seen
                                && (self.shown(id)
                                    || self.through(id)
                                    || self.skip.contains(&id) && shown(self.layout, id));
                            let read = (read || id == root)
                                && !self.skip.contains(&id)
                                && !(tag == "nav" && !self.whole_page);
                            let role = || self.tree.node(id).map_or("", |n| n.role);
                            let part = part.or_else(|| {
                                (!read).then(role).and_then(|r| {
                                    PARTS.iter().position(|&(p, _)| !r.is_empty() && p == r)
                                })
                            });
                            if tag == "a"
                                && seen
                                && !read
                                && !opened
                                && self.attr(id, "href").is_some()
                            {
                                links[part.unwrap_or(PARTS.len() - 1)] += 1;
                            }
                            pictures += usize::from(seen && read && self.unnamed_picture(id));
                            path.push(At {
                                id,
                                seen,
                                read,
                                opened,
                                part,
                            });
                        }
                        _ => {}
                    }
                }
            }
        }
        let mut out = Vec::new();
        for (i, (_, name)) in PARTS.iter().enumerate() {
            match (links[i], words[i]) {
                (0, 0) => {}
                (0, n) => out.push(format!("{name} {}", many(n, "word"))),
                (n, _) => out.push(format!("{name} {}", many(n, "link"))),
            }
        }
        let whole = !out.is_empty();
        if fields > 0 {
            out.push(many(fields, "field"));
        }
        if pictures > 0 {
            out.push(format!("{} without a text", many(pictures, "picture")));
        }
        if unseen > 0 && !hidden {
            out.push(many(unseen, "hidden word"));
        }
        if out.is_empty() {
            return None;
        }
        let mut how = Vec::new();
        if whole {
            how.push("whole_page");
        }
        if unseen > 0 && !hidden {
            how.push("hidden");
        }
        let mut how = match how.is_empty() {
            true => Vec::new(),
            false => vec![format!("options {}", how.join(", "))],
        };
        match (fields > 0, pictures > 0) {
            (true, true) => how.push("fields and pictures: the ax view".to_owned()),
            (true, false) => how.push("fields: the ax view".to_owned()),
            (false, true) => how.push("pictures: the ax view".to_owned()),
            (false, false) => {}
        }
        Some(format!("{LEFT_OUT}{} ({})", out.join(", "), how.join("; ")))
    }

    /// What the page holds and does not show, outside the panels that were read, in the order
    /// of the page. The same piece is written once: a button's label for screen readers may
    /// stand a hundred times.
    fn hidden_part(&mut self) -> String {
        self.skip.clear();
        self.definitions = None;
        self.out.clear();
        self.line.clear();
        self.sight = Sight::Unseen;
        let dom = self.dom;
        for e in dom.traverse(dom.root()) {
            if let Edge::Enter(n) = e
                && let Some(id) = dom.get(n).and_then(|n| n.attr("id"))
            {
                self.ids.entry(id).or_insert(n);
            }
        }
        let mut pieces = Vec::new();
        self.unseen(self.dom.root(), true, &mut pieces);
        let mut seen = HashSet::new();
        pieces.retain(|p| seen.insert(p.clone()));
        pieces.join("\n\n")
    }

    /// Adds the topmost hidden parts under `id` to `pieces`. `shown`: whether the text right in
    /// `id` is seen, unless it is painted in no colour.
    fn unseen(&mut self, id: NodeId, shown_text: bool, pieces: &mut Vec<String>) {
        // The hidden items of a list and rows of a table keep their form.
        let tag = self.tag(id).to_owned();
        let (list, table) = (matches!(&*tag, "ul" | "ol" | "menu"), tag == "table");
        if list {
            let ordered = tag == "ol";
            self.piece(pieces, |md| md.list(id, ordered, 0));
        } else if table {
            self.piece(pieces, |md| md.table(id));
        }
        let taken: &[&str] = match &*tag {
            "ul" | "ol" | "menu" => &["li", "ul", "ol", "menu"],
            "table" | "tbody" | "thead" | "tfoot" => &["tr", "tbody", "thead", "tfoot"],
            _ => &[],
        };
        for c in self.dom.children(id).collect::<Vec<_>>() {
            match self.dom.get(c).map(|n| &n.data) {
                Some(NodeData::Text(t)) if !self.opened.contains(&c) => {
                    let seen = shown_text || self.layout.visibility(c) == Visibility::Visible;
                    if !t.trim().is_empty() && !(seen && ink(self.layout, self.dom, c, t) == t) {
                        self.piece(pieces, |md| md.line.push_str(&escape(t)));
                    }
                }
                Some(NodeData::Element { .. }) => {
                    if self.opened.contains(&c) || self.skipped(self.tag(c)) {
                        continue;
                    }
                    let shown = shown(self.layout, c);
                    if shown || passes(self.layout, c) && !veiled(self.layout, c) {
                        self.deeper(|md| md.unseen(c, shown, pieces));
                    } else if !taken.contains(&self.tag(c)) {
                        let found = pieces.len();
                        self.piece(pieces, |md| md.node(c, 0));
                        if let Some(piece) = pieces.get_mut(found)
                            && let Some(name) = self.region_name(c)
                            && !piece.contains(&name)
                        {
                            piece.insert_str(0, &format!("**{name}**\n\n"));
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// Adds what `write` writes to `pieces`.
    fn piece(&mut self, pieces: &mut Vec<String>, write: impl FnOnce(&mut Self)) {
        self.header = None;
        write(self);
        self.flush();
        let text = std::mem::take(&mut self.out);
        let text = text.trim();
        if !text.is_empty() {
            pieces.push(text.to_owned());
        }
    }

    /// The name a page gives a hidden menu, dialog or region: its own, or that of the one
    /// element it holds.
    fn region_name(&self, mut id: NodeId) -> Option<String> {
        for _ in 0..4 {
            let name = match self.attr(id, "aria-label") {
                Some(name) => name.to_owned(),
                None => self
                    .attr(id, "aria-labelledby")
                    .and_then(|l| self.ids.get(l.split_whitespace().next()?))
                    .map(|&n| self.dom.text(n))
                    .unwrap_or_default(),
            };
            let name = one_line(&name);
            let name = name.trim();
            if !name.is_empty() && name.chars().count() <= LABEL {
                return Some(escape(name));
            }
            let mut kids = self.dom.children(id).filter(|&c| {
                matches!(
                    self.dom.get(c).map(|n| &n.data),
                    Some(NodeData::Element { .. })
                )
            });
            let only = kids.next()?;
            if kids.next().is_some() {
                return None;
            }
            id = only;
        }
        None
    }

    fn flush(&mut self) {
        let text = self.line.split_whitespace().collect::<Vec<_>>().join(" ");
        self.line.clear();
        if !text.is_empty() {
            // A paragraph may not pose as the view's header line.
            if text.starts_with('@') {
                self.out.push('\\');
            }
            self.out.push_str(&text);
            self.out.push_str("\n\n");
        }
    }

    /// Reads one level further down, unless that is too deep for the stack.
    fn deeper<T: Default>(&mut self, read: impl FnOnce(&mut Self) -> T) -> T {
        if self.level == MOST_NESTED {
            self.cut = true;
            return T::default();
        }
        self.level += 1;
        let out = read(self);
        self.level -= 1;
        out
    }

    fn block(&mut self, id: NodeId, depth: usize) {
        for c in self.dom.children(id).collect::<Vec<_>>() {
            self.node(c, depth);
        }
    }

    /// The children of a box with no area (see `through`): its child elements decide, and
    /// its own text is read only where it has an area of its own.
    fn overflow(&mut self, id: NodeId, depth: usize) {
        for c in self.dom.children(id).collect::<Vec<_>>() {
            match self.dom.get(c).map(|n| &n.data) {
                Some(NodeData::Text(t)) => {
                    if self.layout.visibility(c) == Visibility::Visible {
                        self.line.push_str(&escape(self.ink(c, t)));
                    }
                }
                _ => self.node(c, depth),
            }
        }
    }

    fn node(&mut self, id: NodeId, depth: usize) {
        let Some(n) = self.dom.get(id) else { return };
        if self.opens(id) {
            self.deeper(|md| md.collapsed(id, depth));
            return;
        }
        match &n.data {
            NodeData::Text(t) => {
                self.line.push_str(&escape(self.ink(id, t)));
            }
            NodeData::Element { .. } => self.deeper(|md| md.element(id, depth)),
            _ => {}
        }
    }

    fn element(&mut self, id: NodeId, depth: usize) {
        let tag = self.tag(id).to_string();
        if self.skipped(&tag) {
            return;
        }
        if !self.shown(id) {
            if self.through(id) {
                // A link with no area of its own around floated or positioned blocks is
                // still a card: its heading or first line carries the target.
                if tag == "a"
                    && self.attr(id, "aria-hidden") != Some("true")
                    && self.holds_blocks(id)
                {
                    self.card(id, depth);
                } else {
                    self.flush();
                    self.overflow(id, depth);
                    self.flush();
                }
            }
            return;
        }
        if matches!(self.attr(id, "role"), Some("grid" | "treegrid" | "table"))
            && tag != "table"
            && let Some(rows) = self.grid(id)
        {
            self.flush();
            // Its columns past the edge are read: a person scrolls to them.
            let outside = self.sight;
            if outside == Sight::Page {
                self.sight = Sight::Slid;
            }
            self.rows(&rows);
            self.sight = outside;
            return;
        }
        match tag.as_str() {
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.flush();
                let level = usize::from(tag.as_bytes()[1] - b'0');
                let text = self.inline(id);
                if !text.is_empty() {
                    let _ = write!(self.out, "{} {text}\n\n", "#".repeat(level));
                }
            }
            "ul" | "ol" | "menu" => {
                self.flush();
                self.list(id, tag == "ol", depth);
                if depth == 0 {
                    self.out.push('\n');
                }
            }
            "pre" => {
                self.flush();
                let text = self.code(id).replace('\0', "�");
                let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
                let fence = "`".repeat(3.max(longest + 1));
                // A line of code may not pose as one of the engine's.
                let lines = text.trim_end_matches('\n').split('\n');
                let text: Vec<String> = lines
                    .map(|l| {
                        if poses(l) {
                            format!(" {l}")
                        } else {
                            l.to_owned()
                        }
                    })
                    .collect();
                let _ = write!(self.out, "{fence}\n{}\n{fence}\n\n", text.join("\n"));
            }
            "blockquote" => {
                self.flush();
                let saved = std::mem::take(&mut self.out);
                self.block(id, depth);
                self.flush();
                let inner = std::mem::replace(&mut self.out, saved);
                for l in inner.trim().lines() {
                    self.out.push_str(if l.is_empty() { ">" } else { "> " });
                    self.out.push_str(l);
                    self.out.push('\n');
                }
                self.out.push('\n');
            }
            "table" => {
                self.flush();
                self.table(id);
            }
            "hr" => {
                self.flush();
                self.out.push_str("---\n\n");
            }
            "br" => self.line.push_str("  \n"),
            _ if BLOCKS.contains(&tag.as_str()) => {
                self.flush();
                if tag == "dt" {
                    let text = self.inline(id);
                    if !text.is_empty() {
                        let _ = write!(self.out, "**{text}**\n\n");
                    }
                } else {
                    self.block(id, depth);
                    self.flush();
                }
            }
            // Block-in-inline (an unknown element such as `<is-land>` around a `<pre>`): the
            // blocks keep their structure, as they render.
            "a" if self.holds_blocks(id) => self.card(id, depth),
            _ if self.holds_blocks(id) => self.block(id, depth),
            _ => {
                let text = self.inline_element(id);
                let mut line = std::mem::take(&mut self.line);
                self.join(&mut line, id, &text);
                self.line = line;
            }
        }
    }

    /// The text of a code block, without what the page does not render in it.
    fn code(&self, id: NodeId) -> String {
        let mut out = String::new();
        let mut inside = None;
        for e in self.dom.traverse(id).skip(1) {
            match e {
                Edge::Enter(d) if inside.is_none() => match self.dom.get(d).map(|n| &n.data) {
                    Some(NodeData::Text(_))
                        if self.sight != Sight::Unseen
                            && self
                                .dom
                                .parent(d)
                                .is_some_and(|p| p != id && veiled(self.layout, p)) => {}
                    Some(NodeData::Text(t)) => out.push_str(self.ink(d, t)),
                    Some(_) if self.tag(d) == "br" => out.push('\n'),
                    Some(NodeData::Element { .. })
                        if !(self.shown(d) || self.through(d))
                            || matches!(
                                self.tag(d),
                                "script" | "style" | "template" | "noscript"
                            ) =>
                    {
                        inside = Some(d);
                    }
                    _ => {}
                },
                Edge::Leave(d) if inside == Some(d) => inside = None,
                _ => {}
            }
        }
        out
    }

    /// Whether an element starts a block of its own.
    fn is_block(&self, id: NodeId) -> bool {
        let t = self.tag(id);
        BLOCKS.contains(&t)
            || matches!(
                t,
                "pre"
                    | "table"
                    | "ul"
                    | "ol"
                    | "menu"
                    | "blockquote"
                    | "hr"
                    | "h1"
                    | "h2"
                    | "h3"
                    | "h4"
                    | "h5"
                    | "h6"
            )
    }

    /// Whether an element contains a block that inline rendering would flatten.
    fn holds_blocks(&self, id: NodeId) -> bool {
        self.dom
            .traverse(id)
            .skip(1)
            .any(|e| matches!(e, Edge::Enter(d) if self.is_block(d)))
    }

    /// Inline Markdown of an element's content, on one line.
    fn inline(&mut self, id: NodeId) -> String {
        let t = self.run(id);
        self.through_line(id, t.trim())
    }

    /// `~~old~~` for text with a line through it.
    fn through_line(&self, id: NodeId, t: &str) -> String {
        if t.trim().is_empty() || !self.layout.strikes(id) {
            return t.to_string();
        }
        within(t, |t| format!("~~{t}~~"))
    }

    /// [`Self::inline`] with a space where the content starts or ends with one: it stands
    /// between the element and its neighbour.
    fn run(&mut self, id: NodeId) -> String {
        let mut s = String::new();
        for c in self.dom.children(id).collect::<Vec<_>>() {
            let Some(n) = self.dom.get(c) else { continue };
            match &n.data {
                NodeData::Text(t) => s.push_str(&escape(self.ink(c, t))),
                NodeData::Element { .. } => {
                    let t = self.inline_element(c);
                    self.join(&mut s, c, &t);
                }
                _ => {}
            }
        }
        one_line(&s)
    }

    /// Adds the Markdown `t` of the element `c` to the line, with a space on the sides where a
    /// person sees it apart from its neighbours.
    fn join(&self, line: &mut String, c: NodeId, t: &str) {
        if t.is_empty() {
            return;
        }
        let [before, after] = self.layout.joints(c).unwrap_or([Joint::RunsOn; 2]);
        let first = t.trim_start_matches(['*', '_', '~', '[']).chars().next();
        let misread =
            before == Joint::Shifted && pageon_layout::misread(line.chars().next_back(), first);
        if before == Joint::Apart || misread {
            line.push(' ');
        }
        // `**one****two**` is no Markdown: marks that touch are one.
        let touching = ["**", "_"]
            .into_iter()
            .filter(|_| !line.ends_with(r"\_"))
            .find(|m| line.ends_with(m) && t.starts_with(m) && t.len() > 2 * m.len());
        let t = touching.map_or(t, |m| {
            line.truncate(line.len() - m.len());
            &t[m.len()..]
        });
        line.push_str(t);
        let closed = self
            .dom
            .next_sibling(c)
            .and_then(|n| match self.dom.get(n).map(|n| &n.data) {
                Some(NodeData::Text(t)) => t.chars().next(),
                _ => None,
            })
            .is_some_and(pageon_layout::closes);
        if after == Joint::Apart && !closed {
            line.push(' ');
        }
    }

    /// Inline Markdown of one element (empty when it is not shown).
    fn inline_element(&mut self, c: NodeId) -> String {
        let tag = self.tag(c).to_string();
        if self.skipped(&tag) {
            return String::new();
        }
        if !self.shown(c) {
            let mut s = String::new();
            if veiled(self.layout, c) && self.through(c) {
                for d in self.dom.children(c).collect::<Vec<_>>() {
                    if !self.tag(d).is_empty() {
                        let t = self.deeper(|md| md.inline_element(d));
                        self.join(&mut s, d, &t);
                    }
                }
            }
            return s;
        }
        let t = self.deeper(|md| md.phrase(c, &tag));
        self.through_line(c, &t)
    }

    fn phrase(&mut self, c: NodeId, tag: &str) -> String {
        match tag {
            "a" => self.link(c),
            "strong" | "b" => within(&self.run(c), |t| format!("**{t}**")),
            "em" | "i" => within(&self.run(c), |t| format!("_{t}_")),
            "code" | "kbd" | "samp" => {
                let t = self.code(c).replace('\0', "�").replace('`', "'");
                within(&one_line(&t), |t| format!("`{t}`"))
            }
            "img" => self.image(c),
            "video" | "audio" => self.player(c, tag),
            "br" => " ".into(),
            _ => {
                let inner = self.run(c);
                if BLOCKS.contains(&tag) || matches!(tag, "li" | "td" | "th" | "tr") {
                    format!(" {inner} ")
                } else {
                    inner
                }
            }
        }
    }

    fn absolute(&self, href: &str) -> Option<String> {
        let href = href.trim();
        if href.to_ascii_lowercase().starts_with("javascript:") {
            return None;
        }
        Some(match &self.base {
            Some(b) => b
                .join(href)
                .map(|u| u.to_string())
                .unwrap_or_else(|_| href.to_string()),
            None => href.to_string(),
        })
    }

    fn link(&mut self, id: NodeId) -> String {
        let text = self.run(id);
        if text.trim().is_empty()
            && let Some(name) = self.label(id)
        {
            return self.link_to(id, &name).unwrap_or(name);
        }
        within(&text, |t| {
            self.link_to(id, t).unwrap_or_else(|| t.to_string())
        })
    }

    /// The accessible name of a shown link that renders no text of its own (an icon). Left
    /// out: links within the page (permalinks beside headings), names read through
    /// `aria-labelledby` (they may hold text that is not rendered), names without a letter or
    /// digit (icon-font glyphs) and names too long to be a label.
    fn label(&self, id: NodeId) -> Option<String> {
        let n = self.tree.node(id)?;
        let url = Url::parse(&self.absolute(self.attr(id, "href")?)?).ok()?;
        let page = self.base.as_ref();
        let within = url.fragment().is_some()
            && page.is_some_and(|p| {
                p[..url::Position::AfterQuery] == url[..url::Position::AfterQuery]
            });
        let named = n.role == "link"
            && n.ignored.is_none()
            && n.name.chars().any(char::is_alphanumeric)
            && n.name.chars().count() <= LABEL;
        let by_reference =
            |e| matches!(e, Edge::Enter(d) if self.attr(d, "aria-labelledby").is_some());
        (named && !within && !self.dom.traverse(id).any(by_reference)).then(|| escape(&n.name))
    }

    /// `text` as a link to `id`'s target; `None` when it has none.
    fn link_to(&mut self, id: NodeId, text: &str) -> Option<String> {
        let url = self.attr(id, "href").and_then(|h| self.absolute(h))?;
        let backend = crate::capture::backend(0, id);
        let reference = match self.episode {
            // Nothing can be clicked there: its links are addresses.
            _ if self.sight == Sight::Unseen => None,
            Some(episode) => episode.ref_of("F0", self.nav, backend),
            None => self.refs.get(&backend).cloned(),
        };
        // NUL delimits generated links during fitting. Page text cannot supply it.
        if let Some(r) = reference {
            if let Some(definitions) = &mut self.definitions {
                definitions.insert(r.clone(), destination(&url));
            }
            Some(format!("\0[{text}][{r}]\0"))
        } else {
            Some(format!("\0[{text}]({})\0", destination(&url)))
        }
    }

    /// A link around blocks (a card: image, heading, description): the blocks keep their
    /// structure and the card's heading, else its first paragraph of text, carries the link,
    /// so the target is not lost. A card with no area of its own (floated or positioned
    /// blocks) is read like any such box: its child elements only.
    fn card(&mut self, id: NodeId, depth: usize) {
        self.flush();
        let saved = std::mem::take(&mut self.out);
        if self.shown(id) {
            self.block(id, depth);
        } else {
            self.overflow(id, depth);
        }
        self.flush();
        let inner = std::mem::replace(&mut self.out, saved);
        if inner.trim().is_empty() {
            if self.shown(id)
                && let Some(name) = self.label(id)
            {
                self.line = self.link_to(id, &name).unwrap_or(name);
                self.flush();
            }
            return;
        }
        let mut lines: Vec<String> = inner.lines().map(str::to_string).collect();
        // Code and table rows never carry the link: a linked fence would let code out.
        let mut fence = String::new();
        let text: Vec<bool> = lines
            .iter()
            .map(|l| {
                let b = bare(l);
                if !fence.is_empty() {
                    if b == fence {
                        fence.clear();
                    }
                    return false;
                }
                if b.starts_with("```") {
                    fence = b.to_string();
                    return false;
                }
                !l.is_empty() && !l.contains('\0') && !b.starts_with('|')
            })
            .collect();
        let plain = |i: usize| text[i] && !lines[i].starts_with("![");
        let at = (0..lines.len())
            .find(|&i| lines[i].starts_with('#') && plain(i))
            .or_else(|| (0..lines.len()).find(|&i| plain(i)))
            .or_else(|| (0..lines.len()).find(|&i| text[i]));
        if let Some(i) = at {
            let (marks, text) = match lines[i].find("# ") {
                Some(k) if lines[i][..k].chars().all(|c| c == '#') => {
                    (lines[i][..k + 2].to_string(), lines[i][k + 2..].to_string())
                }
                _ => (String::new(), lines[i].clone()),
            };
            if let Some(linked) = self.link_to(id, &text) {
                lines[i] = format!("{marks}{linked}");
            }
        }
        for l in lines {
            self.out.push_str(&l);
            self.out.push('\n');
        }
    }

    fn image(&self, id: NodeId) -> String {
        let alt = self
            .attr(id, "alt")
            .map(|a| a.split_whitespace().collect::<Vec<_>>().join(" "))
            .unwrap_or_default();
        if alt.is_empty() {
            return String::new();
        }
        match self.attr(id, "src").and_then(|s| self.absolute(s)) {
            Some(src) if !src.starts_with("data:") => {
                format!("![{}]({})", escape(&alt), destination(&src))
            }
            _ => escape(&alt),
        }
    }

    /// A video or audio: its file and its captions, as links. pageon plays neither.
    fn player(&self, id: NodeId, tag: &str) -> String {
        let link = |label: String, src: Option<&str>| match src.and_then(|s| self.absolute(s)) {
            Some(src) if src.starts_with("http") || src.starts_with("file:") => {
                format!("[{}]({})", escape(&label), destination(&src))
            }
            _ => escape(&label),
        };
        let kids = || self.dom.children(id).filter(|&c| !self.tag(c).is_empty());
        let mut source = self.attr(id, "src");
        source = source.or_else(|| {
            let mut sources = kids().filter(|&c| self.tag(c) == "source");
            sources.find_map(|c| self.attr(c, "src"))
        });
        let word = if tag == "video" { "Video" } else { "Audio" };
        let name = ["aria-label", "title"].iter();
        let name = name
            .filter_map(|a| self.attr(id, a))
            .find(|n| !n.is_empty());
        let named = |word: &str, name: Option<&str>| match name {
            Some(n) => format!("{word}: {}", one_line(n)),
            None => word.to_owned(),
        };
        let mut parts = vec![link(named(word, name), source)];
        for c in kids().filter(|&c| self.tag(c) == "track").take(6) {
            let kind = self.attr(c, "kind").unwrap_or("subtitles");
            if matches!(kind, "captions" | "subtitles") && self.attr(c, "src").is_some() {
                let name = self.attr(c, "label").or_else(|| self.attr(c, "srclang"));
                parts.push(link(named("Captions", name), self.attr(c, "src")));
            }
        }
        format!(" {} ", parts.join(" · "))
    }

    /// Whether a person sees a picture here that the page says nothing about.
    fn unnamed_picture(&self, id: NodeId) -> bool {
        self.tag(id) == "img"
            && ["alt", "aria-label", "title"]
                .iter()
                .all(|a| self.attr(id, a).is_none())
            && self
                .layout
                .box_of(id)
                .is_some_and(|b| b.width.min(b.height) >= 64.0)
            && self.shown(id)
            && !self
                .dom
                .ancestors(id)
                .any(|a| matches!(self.tag(a), "a" | "button"))
    }

    /// An attribute that is a whole number.
    fn number(&self, id: NodeId, name: &str) -> Option<i64> {
        pageon_dom::parse_integer(self.attr(id, name)?)
    }

    /// What a list shows, in order: its items, through elements that only group them, and
    /// anything else right in it, which browsers show between the items.
    fn list_content(&self, id: NodeId) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut stack: Vec<NodeId> = self.dom.children(id).collect();
        stack.reverse();
        while let Some(c) = stack.pop() {
            let tag = self.tag(c);
            if matches!(tag, "li" | "ul" | "ol" | "menu") || self.opens(c) {
                out.push(c);
            } else if self.sight == Sight::Unseen || self.skipped(tag) {
                // Hidden parts are read on their own ([`Self::unseen`]).
            } else if let Some(NodeData::Text(t)) = self.dom.get(c).map(|n| &n.data) {
                if !t.trim().is_empty() {
                    out.push(c);
                }
            } else if tag != "hr" && (self.shown(c) || self.through(c)) {
                let groups = tag != "a"
                    && self
                        .dom
                        .traverse(c)
                        .any(|e| matches!(e, Edge::Enter(d) if self.tag(d) == "li"));
                if groups {
                    let from = stack.len();
                    stack.extend(self.dom.children(c));
                    stack[from..].reverse();
                } else {
                    out.push(c);
                }
            }
        }
        out
    }

    fn list(&mut self, id: NodeId, ordered: bool, depth: usize) {
        let items = self.list_content(id);
        let step = if ordered && self.attr(id, "reversed").is_some() {
            -1
        } else {
            1
        };
        let first = self.number(id, "start").unwrap_or_else(|| match step {
            1 => 1,
            _ => items.iter().filter(|&&c| self.tag(c) == "li").count() as i64,
        });
        let mut next = first;
        for li in items {
            // A list right inside a list: browsers show it under the item before it.
            if matches!(self.tag(li), "ul" | "ol" | "menu") && self.shown(li) {
                let o = self.tag(li) == "ol";
                self.deeper(|md| md.list(li, o, depth + 1));
                continue;
            }
            // A slide behind its tab, as in a carousel.
            let panel = self.opens(li);
            let item = self.tag(li) == "li";
            if item && !(panel || self.shown(li)) {
                continue;
            }
            let outside = self.sight;
            if panel {
                self.enter_panel(li);
            }
            let marker = if ordered && item {
                let n = self.number(li, "value").unwrap_or(next);
                next = n + step;
                format!("{n}.")
            } else {
                "-".into()
            };
            let kids = if item {
                self.dom.children(li).collect()
            } else {
                vec![li]
            };
            let indent = "  ".repeat(depth);
            let under = " ".repeat(marker.len() + 1);
            let Some(one) = self.item_blocks(
                &kids,
                &format!("{indent}{marker} "),
                &format!("{indent}{under}"),
            ) else {
                self.sight = outside;
                continue;
            };
            // Text first, then nested lists.
            let mut text = String::new();
            let mut nested = Vec::new();
            for c in kids {
                if matches!(self.tag(c), "ul" | "ol") {
                    nested.push(c);
                } else if let Some(NodeData::Text(t)) = self.dom.get(c).map(|x| &x.data) {
                    text.push_str(&escape(self.ink(c, t)));
                } else if self
                    .dom
                    .get(c)
                    .is_some_and(|x| matches!(x.data, NodeData::Element { .. }))
                {
                    let t = self.inline_element(c);
                    self.join(&mut text, c, &t);
                }
            }
            let mut text = text.split_whitespace().collect::<Vec<_>>().join(" ");
            if text.is_empty() {
                // Content only block rendering reaches (a card link with no area).
                text = one;
            }
            let before = self.out.len();
            if panel && !text.is_empty() {
                text.insert_str(0, &format!("{COLLAPSED} "));
            }
            let _ = writeln!(self.out, "{indent}{marker} {text}");
            let written = self.out.len();
            for l in nested {
                let o = self.tag(l) == "ol";
                self.deeper(|md| md.list(l, o, depth + 1));
            }
            // Nothing to read (a carousel's dots).
            if text.is_empty() && self.out.len() == written {
                self.out.truncate(before);
            }
            self.sight = outside;
        }
    }

    /// An item that holds blocks (a card: labels, title, description) keeps a line for each:
    /// the first after the marker, the rest indented under the item. Headings lose their
    /// marks, as in an item without blocks. `None` when the item was written; otherwise the
    /// item's content is at most one line, which is returned and left to the caller.
    fn item_blocks(&mut self, kids: &[NodeId], first: &str, rest: &str) -> Option<String> {
        if !kids.iter().any(|&c| {
            !matches!(self.tag(c), "ul" | "ol") && (self.is_block(c) || self.holds_blocks(c))
        }) {
            return Some(String::new());
        }
        let saved = std::mem::take(&mut self.out);
        for &c in kids {
            self.node(c, 0);
        }
        self.flush();
        let inner = std::mem::replace(&mut self.out, saved);
        let unmarked = |l: &str| -> String {
            let text = l.trim_start_matches('#');
            match text.strip_prefix(' ') {
                Some(t) if text.len() < l.len() => t.to_string(),
                _ => l.to_string(),
            }
        };
        let mut lines = inner.lines().filter(|l| !l.is_empty());
        let one = lines.next().map(unmarked).unwrap_or_default();
        if lines.next().is_none() {
            return Some(one);
        }
        // A rule, a table or a quote ends only at a blank line.
        let apart = |l: &str| l == "---" || l.starts_with('|') || l.starts_with('>');
        let mut lead = first;
        let mut fence = "";
        let mut blank = false;
        let mut last = "";
        for l in inner.lines() {
            let b = bare(l);
            if !fence.is_empty() {
                // Inside a code block: every line is code, blank ones too.
                if b == fence {
                    fence = "";
                }
                if l.is_empty() {
                    self.out.push('\n');
                } else {
                    let _ = writeln!(self.out, "{rest}{l}");
                }
                continue;
            }
            if l.is_empty() {
                blank = true;
                continue;
            }
            if blank && (apart(last) || apart(l)) && !last.is_empty() {
                self.out.push('\n');
            }
            blank = false;
            last = l;
            if b.starts_with("```") {
                fence = b;
                let _ = writeln!(self.out, "{lead}{l}");
            } else {
                let _ = writeln!(self.out, "{lead}{}", unmarked(l));
            }
            lead = rest;
        }
        None
    }

    fn table(&mut self, id: NodeId) {
        // A table in a cell has rows of its own.
        let (mut own, mut nested) = (Vec::new(), HashSet::new());
        let mut cells: Vec<NodeId> = Vec::new();
        let mut inside = 0;
        for e in self.dom.traverse(id).skip(1) {
            match e {
                Edge::Enter(n) => match self.tag(n) {
                    "table" => {
                        inside += 1;
                        nested.extend(cells.last().copied());
                    }
                    "tr" if inside == 0 && self.shown(n) => own.push(n),
                    "td" | "th" if inside == 0 => cells.push(n),
                    _ => {}
                },
                Edge::Leave(n) if n == id => {}
                Edge::Leave(n) => match self.tag(n) {
                    "table" => inside -= 1,
                    "td" | "th" if inside == 0 => {
                        cells.pop();
                    }
                    _ => {}
                },
            }
        }
        let mut rows: Vec<Vec<NodeId>> = own
            .into_iter()
            .map(|r| {
                self.dom
                    .children(r)
                    .filter(|&c| matches!(self.tag(c), "td" | "th") && self.shown(c))
                    .collect()
            })
            .collect();
        if nested.is_empty() {
            self.rows(&rows);
            return;
        }
        // It lays out the page: what is in its cells is read as if they were blocks.
        while !rows.is_empty() {
            let plain = |r: &Vec<NodeId>| r.len() > 1 && !r.iter().any(|c| nested.contains(c));
            let tabular = plain(&rows[0]);
            let n = rows.iter().position(|r| plain(r) != tabular);
            let rest = rows.split_off(n.unwrap_or(rows.len()));
            if tabular {
                self.rows(&rows);
            } else {
                for c in rows.into_iter().flatten() {
                    self.block(c, 0);
                    self.flush();
                }
            }
            rows = rest;
        }
    }

    /// The columns of a table whose cells span: for each row, its cells and what stands in each
    /// column (an index into the cells of all rows). A cell stands in every row it spans, so
    /// that a row reads alone; in the columns it spans it stands once, unless it is a header of
    /// less than the row. Columns where no cell starts are left out. `None` when no cell spans,
    /// or when the spans make far more of the table than its cells are.
    fn spans(&self, rows: &[Vec<NodeId>]) -> Option<Vec<Vec<Option<usize>>>> {
        let span = |c: NodeId, k: &str, most: usize| {
            self.attr(c, k)
                .and_then(|v| v.trim().parse::<usize>().ok())
                .unwrap_or(1)
                .min(most)
        };
        let spanning = |&c: &NodeId| span(c, "rowspan", 2) != 1 || span(c, "colspan", 2) > 1;
        if !rows.iter().flatten().any(spanning) {
            return None;
        }
        struct Cell {
            row: usize,
            until: usize,
            from: usize,
            to: usize,
        }
        let group = |r: &Vec<NodeId>| {
            let row = self.dom.parent(*r.first()?)?;
            self.dom.parent(row)
        };
        let mut cells: Vec<Cell> = Vec::new();
        // The cells of rows above that reach into the row, by column.
        let mut above: Vec<usize> = Vec::new();
        for (row, r) in rows.iter().enumerate() {
            let end = rows[row..]
                .iter()
                .position(|o| !o.is_empty() && group(o) != group(r))
                .map_or(rows.len(), |n| row + n);
            above.retain(|&c| cells[c].until > row);
            let taken: Vec<_> = above
                .iter()
                .map(|&c| (cells[c].from, cells[c].to))
                .collect();
            let mut taken = taken.into_iter();
            let mut next = taken.next();
            let (mut at, mut new) = (0, Vec::new());
            for &c in r {
                while let Some((_, to)) = next.filter(|&(from, _)| from <= at) {
                    at = at.max(to);
                    next = taken.next();
                }
                let down = match span(c, "rowspan", rows.len()) {
                    0 => end,
                    n => (row + n).min(end),
                };
                // A span ends where a cell from above stands.
                let to = at + span(c, "colspan", 1000).max(1);
                let to = next.map_or(to, |(from, _)| to.min(from));
                new.push(cells.len());
                cells.push(Cell {
                    row,
                    until: down,
                    from: at,
                    to,
                });
                at = to;
            }
            above.extend(new.into_iter().filter(|&c| cells[c].until > row + 1));
            above.sort_by_key(|&c| cells[c].from);
        }
        let starts: Vec<usize> = cells
            .iter()
            .map(|c| c.from)
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        if rows.len() * starts.len() > 1000 + 20 * cells.len() {
            return None;
        }
        let mut grid = vec![vec![None; starts.len()]; rows.len()];
        let tags: Vec<&str> = rows.iter().flatten().map(|&c| self.tag(c)).collect();
        for (i, c) in cells.iter().enumerate() {
            let from = starts.partition_point(|&s| s < c.from);
            let to = starts.partition_point(|&s| s < c.to);
            let whole = to - from == starts.len();
            let to = if tags[i] == "th" && !whole {
                to
            } else {
                from + 1
            };
            for row in &mut grid[c.row..c.until] {
                row[from..to].fill(Some(i));
            }
        }
        Some(grid)
    }

    /// The rows of an ARIA grid or table (`role=row` with cells): in the order of their
    /// `aria-rowindex`, the parts of a row split over containers (pinned columns) joined.
    /// `None` when it is not tabular, or shows text outside its cells.
    fn grid(&self, id: NodeId) -> Option<Vec<Vec<NodeId>>> {
        let index = |n: NodeId, k: &str| self.attr(n, k).and_then(|v| v.parse::<u32>().ok());
        let mut rows: Vec<(Option<u32>, Vec<NodeId>)> = Vec::new();
        let mut open = vec![(id, None)];
        // In document order: the last child is taken last.
        while let Some((n, row)) = open.pop() {
            let mut inside = row;
            match self.attr(n, "role") {
                Some("row") if self.shown(n) => {
                    let at = index(n, "aria-rowindex");
                    let part = at.and_then(|_| rows.iter().position(|r| r.0 == at));
                    inside = Some(part.unwrap_or(rows.len()));
                    if part.is_none() {
                        rows.push((at, Vec::new()));
                    }
                }
                Some("gridcell" | "cell" | "columnheader" | "rowheader") => {
                    let read = match self.sight {
                        Sight::Page | Sight::Slid => rendered(self.layout, n),
                        Sight::Panel | Sight::Unseen => self.shown(n),
                    };
                    if let Some(r) = row
                        && read
                    {
                        rows[r].1.push(n);
                    }
                    continue;
                }
                _ => {}
            }
            let kids: Vec<_> = self.dom.children(n).collect();
            open.extend(kids.into_iter().rev().map(|c| (c, inside)));
        }
        rows.retain(|r| !r.1.is_empty());
        let width = rows.iter().map(|r| r.1.len()).max().unwrap_or(0);
        if rows.len() < 2 || width < 2 {
            return None;
        }
        let cells: HashSet<NodeId> = rows.iter().flat_map(|r| r.1.iter().copied()).collect();
        let skip: HashSet<NodeId> = cells.union(&self.skip).copied().collect();
        if self.weight(id, &skip) > 0 {
            return None;
        }
        if rows.iter().all(|r| r.0.is_some()) {
            rows.sort_by_key(|r| r.0);
        }
        for (_, row) in &mut rows {
            if row.iter().all(|&c| index(c, "aria-colindex").is_some()) {
                row.sort_by_key(|&c| index(c, "aria-colindex"));
            }
        }
        Some(rows.into_iter().map(|r| r.1).collect())
    }

    /// Writes rows as a table, the first as its header. Libraries with a fixed header build
    /// two tables, one of the header alone: the second goes on where the first ends.
    fn rows(&mut self, rows: &[Vec<NodeId>]) {
        let header = |c: &NodeId| self.tag(*c) == "th";
        let heads = rows.len() == 1 && rows[0].iter().all(header);
        let headless = !rows.iter().flatten().any(header);
        let grid = self.spans(rows);
        let mut texts: Vec<Vec<String>> = rows
            .iter()
            .map(|r| r.iter().map(|&c| self.inline(c)).collect())
            .collect();
        if let Some(grid) = grid {
            let all: Vec<String> = texts.into_iter().flatten().collect();
            let mut seen = vec![false; all.len()];
            texts = grid
                .iter()
                .zip(rows)
                .map(|(row, cells)| {
                    if cells.is_empty() {
                        return Vec::new();
                    }
                    let mut text = |c: &Option<usize>| {
                        let Some(c) = *c else { return String::new() };
                        // Long text stands once.
                        let again = std::mem::replace(&mut seen[c], true);
                        if again && all[c].len() > MOST_REPEATED {
                            return String::new();
                        }
                        all[c].clone()
                    };
                    row.iter().map(&mut text).collect()
                })
                .collect();
        }
        let cells: Vec<Vec<String>> = texts.into_iter().filter(|r| !r.is_empty()).collect();
        let width = cells.iter().map(Vec::len).max().unwrap_or(0);
        if width == 0 {
            return;
        }
        let goes_on = headless && self.header == Some((self.out.len(), width));
        if goes_on {
            // Without the blank line that ended the header.
            self.out.pop();
        }
        for (i, row) in cells.iter().enumerate() {
            let mut padded = row.clone();
            padded.resize(width, String::new());
            let _ = writeln!(self.out, "| {} |", padded.join(" | "));
            if i == 0 && !goes_on {
                let _ = writeln!(self.out, "|{}", " --- |".repeat(width));
            }
        }
        self.out.push('\n');
        self.header = heads.then_some((self.out.len(), width));
    }
}

/// The longest text a table cell that spans rows repeats in each of them.
const MOST_REPEATED: usize = 60;

/// `s` with each run of white space as one space, the first and last too.
fn one_line(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if !c.is_whitespace() {
            out.push(c);
        } else if !out.ends_with(' ') {
            out.push(' ');
        }
    }
    out
}

/// `text` marked by `mark`, its outer spaces left outside; no text gets no mark.
fn within(text: &str, mark: impl FnOnce(&str) -> String) -> String {
    let inner = text.trim();
    if inner.is_empty() {
        return text.to_string();
    }
    let space = |there: bool| if there { " " } else { "" };
    format!(
        "{}{}{}",
        space(text.starts_with(' ')),
        mark(inner),
        space(text.ends_with(' '))
    )
}
