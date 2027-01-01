//! Build the AX view, fit its lines to a token budget and render the result.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::budget::{Budget, Candidate, fit};
use crate::capture::{AxNode, Capture, FrameState};
use crate::page::{NodeKey, Page};
use crate::quote::{clip, normalize, quote};
use crate::refs::{RefTable, Signature, ref_name};
use crate::visibility::{Visibility, in_viewport, is_editable, label_of, visibility};

/// Maximum characters of a name or value.
const MAX_NAME: usize = 120;
/// Maximum characters of a text run.
const MAX_TEXT: usize = 1000;
/// Maximum characters of what a field for text holds.
const MAX_WRITTEN: usize = 500;
/// Levels of the accessibility tree that are read.
const MOST_NESTED: u32 = 400;
/// Options of a list and items of a closed menu that a line names: all of a short one, for who
/// does not see the wanted one takes another; the first of a long one, and `+N`.
const OPTIONS: Named = Named { all: 12, first: 3 };
const HELD: Named = Named { all: 8, first: 6 };
/// Options named when the list alone is asked for.
const OPENED: Named = Named {
    all: 300,
    first: 300,
};

struct Named {
    all: usize,
    first: usize,
}

impl Named {
    /// ` {"Germany"|"France"|+3}`; nothing for an empty list.
    fn of(&self, names: &[impl AsRef<str>], most: usize) -> String {
        if names.is_empty() {
            return String::new();
        }
        let shown = if names.len() <= self.all {
            names.len()
        } else {
            self.first
        };
        let mut out: Vec<String> = names[..shown]
            .iter()
            .map(|n| quote(&clip(n.as_ref(), most)))
            .collect();
        if shown < names.len() {
            out.push(format!("+{}", names.len() - shown));
        }
        format!(" {{{}}}", out.join("|"))
    }
}

/// Roles rendered as actionable element lines without descending.
const LEAF: &[&str] = &[
    "button",
    "file",
    "link",
    "textbox",
    "searchbox",
    "checkbox",
    "radio",
    "switch",
    "slider",
    "spinbutton",
    "splitter",
    "combobox",
    "menuitem",
    "menuitemcheckbox",
    "menuitemradio",
    "option",
    "tab",
    "treeitem",
    "DisclosureTriangle",
    "ColorWell",
    "Date",
    "DateTime",
    "InputTime",
];
/// Those of [`LEAF`] that can have controls of their own in them.
const HOLDS: &[&str] = &[
    "button",
    "link",
    "checkbox",
    "radio",
    "switch",
    "menuitem",
    "menuitemcheckbox",
    "menuitemradio",
    "option",
    "tab",
    "treeitem",
    "DisclosureTriangle",
];
/// Roles rendered as element lines whose children nest below them.
const CONTAINER: &[&str] = &[
    "dialog",
    "alertdialog",
    "listbox",
    "menu",
    "menubar",
    "tablist",
    "radiogroup",
    "tree",
    "grid",
];
/// How the line starts that stands for what is behind a layer. No text of a page starts a line.
pub(crate) const BEHIND: &str = "@behind";
/// The key of that line.
pub(crate) const BEHIND_KEY: &str = "behind";
/// What opens over a page.
const LAYERS: &[&str] = &["alertdialog", "dialog", "listbox", "menu"];
/// Whether elements of this role are lines with a ref.
pub fn takes_ref(role: &str) -> bool {
    LEAF.contains(&role) || CONTAINER.contains(&role)
}

/// Landmark roles rendered as `## <role>`.
const LANDMARK: &[&str] = &[
    "banner",
    "navigation",
    "main",
    "complementary",
    "contentinfo",
    "search",
    "form",
    "region",
];
/// The property of a text that runs on from the text before it. pageon's own; without it texts
/// are taken as apart.
const RUNS_ON: &str = "runsOn";
const DRAWN: &str = "drawn";
/// Text a stylesheet puts before and after what is in an element.
const GENERATED: [&str; 2] = ["before", "after"];
/// Live-region roles rendered as quoted text with their role.
const ALERTISH: &[&str] = &["alert", "status"];
/// Roles without an action of their own: `clickable` lines when the element takes clicks.
const GENERIC: &[&str] = &[
    "generic",
    "paragraph",
    "listitem",
    "cell",
    "gridcell",
    "row",
    "columnheader",
    "rowheader",
    "image",
    "figure",
    "article",
    "group",
    "heading",
    "strong",
    "emphasis",
    "code",
    "term",
    "definition",
    "blockquote",
    "caption",
    "none",
];

/// The kind of an observation line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    /// `## main`: the lines below are in this region.
    Landmark,
    /// `# "Title"`.
    Heading,
    /// An actionable element with a ref.
    Element,
    /// A container element with a ref (dialog, listbox, …).
    Container,
    /// A visible text run.
    Text,
    /// Text in no colour over something drawn, which may show other words.
    DrawnText,
    /// Text present in the layout but invisible.
    HiddenText,
    /// An invisible editable field with no visible label (excluded from acting).
    Flagged,
    /// `== frame …`.
    FrameOpen,
    /// `== /frame`.
    FrameClose,
    /// The omission summary.
    Omission,
}

/// One observation line.
#[derive(Debug, Clone)]
pub struct Line {
    /// Stable key: the ref for elements, a hidden key otherwise.
    pub key: String,
    /// Nesting depth (frames and dialogs).
    pub depth: u16,
    /// Kind.
    pub kind: LineKind,
    /// Role label used in the omission summary.
    pub role: String,
    /// Fit priority (lower kept first).
    pub priority: u8,
    /// Rendered text without indentation.
    pub text: String,
    pub(crate) block: Option<(usize, usize)>,
    /// The accessibility node the line was built from (frame, index), for scoped reads.
    pub(crate) at: Option<(usize, usize)>,
    /// The line's element is in the viewport.
    pub(crate) in_view: bool,
    /// The text runs on from the text before it.
    runs_on: bool,
    // Frame and AX index of the nearest landmark, scoped to this capture.
    landmark: Option<(usize, usize)>,
    chrome: bool,
    /// An open layer is over it.
    pub(crate) behind: bool,
    /// The page has turned it off (`inert`): it has no ref in its text.
    pub(crate) off: bool,
    /// One of many empty cells: one line stands for them ([`fold_spare`]).
    spare: bool,
    /// Where in a table it is, when its row is one line.
    pub(crate) cell: Option<Cell>,
}

/// The place of a line in a table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Cell {
    /// The row's accessibility node (frame, index).
    pub(crate) row: (usize, usize),
    column: u16,
    /// The row holds the headers of the columns.
    pub(crate) head: bool,
}

impl Cell {
    /// How a row starts, up to this cell.
    fn start(self) -> String {
        let word = if self.head { "columns" } else { "row" };
        format!("{word} {}", "| ".repeat(self.column.into()))
    }

    /// What stands between this cell and one after it in its row.
    fn until(self, next: Self) -> String {
        format!(
            " {}",
            "| ".repeat(next.column.saturating_sub(self.column).into())
        )
    }
}

/// Most lines that are written as one row.
const MAX_ROW: usize = 40;

/// Lets go of the rows that are more than texts and controls side by side: a table that
/// arranges a page is listed line by line.
fn keep_rows(lines: &mut [Line]) {
    let mut seen = HashSet::new();
    let mut from = 0;
    while from < lines.len() {
        let Some(first) = lines[from].cell else {
            from += 1;
            continue;
        };
        let same = |l: &Line| l.cell.is_some_and(|c| c.row == first.row);
        let n = lines[from..].iter().take_while(|l| same(l)).count();
        let row = &mut lines[from..from + n];
        let flat = row.iter().all(|l| {
            l.depth == row[0].depth
                && matches!(
                    l.kind,
                    LineKind::Text | LineKind::DrawnText | LineKind::HiddenText | LineKind::Element
                )
        });
        let apart = row
            .iter()
            .any(|l| l.cell.map(|c| c.column) != Some(first.column));
        if !flat || !apart || n > MAX_ROW || !seen.insert(first.row) {
            row.iter_mut().for_each(|l| l.cell = None);
        }
        from += n;
    }
}

/// The lines that are kept or left out together, as ranges: the cells of a row, else one line.
fn units(lines: &[Line]) -> Vec<std::ops::Range<usize>> {
    let mut out: Vec<std::ops::Range<usize>> = Vec::with_capacity(lines.len());
    for (i, l) in lines.iter().enumerate() {
        match out.last_mut() {
            Some(last) if l.cell.is_some_and(|c| in_row(&lines[last.start], c)) => {
                last.end = i + 1;
            }
            _ => out.push(i..i + 1),
        }
    }
    out
}

fn in_row(line: &Line, cell: Cell) -> bool {
    line.cell.is_some_and(|c| c.row == cell.row)
}

/// The rows of tables among the lines, each with the line its headers start at.
pub(crate) fn rows(lines: &[Line]) -> Vec<(std::ops::Range<usize>, Option<usize>)> {
    let mut head = None;
    let mut out = Vec::new();
    for unit in units(lines) {
        match lines[unit.start].cell {
            None => head = None,
            Some(c) if c.head => head = Some(unit.start),
            Some(_) => out.push((unit, head)),
        }
    }
    out
}

/// The text of a row, or of a single line.
pub(crate) fn row_text(cells: &[Line]) -> String {
    let mut out = String::new();
    let mut last: Option<Cell> = None;
    for l in cells {
        if let Some(cell) = l.cell {
            out.push_str(&last.map_or_else(|| cell.start(), |last| last.until(cell)));
            last = Some(cell);
            out.push_str(l.text.strip_prefix("text ").unwrap_or(&l.text));
        } else {
            out.push_str(&l.text);
        }
    }
    out
}

// Where a line came from and whether it is in view do not make it another line: the diff
// compares what the agent reads.
impl PartialEq for Line {
    fn eq(&self, o: &Self) -> bool {
        self.key == o.key
            && self.depth == o.depth
            && self.kind == o.kind
            && self.role == o.role
            && self.priority == o.priority
            && self.text == o.text
            && self.block == o.block
    }
}

impl Line {
    /// A line that says what is not shown.
    fn omission(key: &str, text: String) -> Self {
        Self {
            key: key.into(),
            depth: 0,
            kind: LineKind::Omission,
            role: "omission".into(),
            priority: 0,
            text,
            block: None,
            at: None,
            in_view: true,
            runs_on: false,
            landmark: None,
            chrome: false,
            behind: false,
            off: false,
            spare: false,
            cell: None,
        }
    }

    /// The line with indentation.
    pub fn render(&self) -> String {
        format!("{}{}", "  ".repeat(self.depth as usize), self.text)
    }
}

/// Signatures of every element that can carry a ref, for [`RefTable::reconcile`].
pub fn collect(page: &Page) -> Vec<(NodeKey, Signature)> {
    let mut w = Walker::new(page, None);
    w.run();
    w.collected
}

/// Builds the unfitted lines of the page, handing out refs from `table`.
pub fn build(page: &Page, table: &mut RefTable) -> Vec<Line> {
    build_collected(page, table, &collect(page))
}

pub(crate) fn reconciled(page: &Page, table: &mut RefTable, step: u32) -> Vec<Line> {
    folded(page, table, step).0
}

/// [`reconciled`], and the keys of the lines behind the open layer.
pub(crate) fn folded(page: &Page, table: &mut RefTable, step: u32) -> (Vec<Line>, HashSet<String>) {
    // A label can precede its control, including in a child frame. Without labels
    // or existing refs the rendering walk alone records every new signature.
    let collected = if table.needs_signatures(page.nav) || has_labels(page) {
        collect(page)
    } else {
        Vec::new()
    };
    table.reconcile(&collected, page.nav, step);
    let (lines, back) = build_folded(page, table, &collected);
    (lines, back.into_iter().map(|l| l.key).collect())
}

/// The lines behind the open layer, which [`reconciled`] leaves out.
pub(crate) fn behind_lines(page: &Page, table: &mut RefTable, step: u32) -> Vec<Line> {
    let collected = collect(page);
    table.reconcile(&collected, page.nav, step);
    build_folded(page, table, &collected).1
}

/// Whether the layout bears out a dialog that says it is modal: of the controls beside it that
/// are on screen some are covered and none is free. The word of the page alone hides nothing.
fn all_covered(page: &Page, beside: &[Line]) -> bool {
    let covered = |(mut f, ax): (usize, usize)| {
        let frame = &page.frames[f];
        let id = frame.ax[ax].backend_dom_node_id;
        let mut node = id.and_then(|id| frame.by_backend.get(&id).copied());
        // What covers a frame covers what is in it.
        for _ in 0..=page.frames.len() {
            let frame = &page.frames[f];
            if node.is_some_and(|d| frame.dom[d].covered_by.is_some()) {
                return true;
            }
            let Some((parent, owner)) = page.owner(f) else {
                return false;
            };
            (f, node) = (parent, Some(owner));
        }
        false
    };
    let mut any = false;
    for l in beside {
        if l.kind == LineKind::Element && l.in_view && !is_media(&l.role) {
            if !l.at.is_some_and(covered) {
                return false;
            }
            any = true;
        }
    }
    any
}

fn has_labels(page: &Page) -> bool {
    page.frames.iter().any(|frame| {
        frame.ax.iter().any(|node| {
            node.role
                .as_ref()
                .and_then(|role| role.value.as_ref())
                .and_then(serde_json::Value::as_str)
                == Some("LabelText")
        })
    })
}

fn control_names(collected: &[(NodeKey, Signature)]) -> HashSet<&str> {
    collected
        .iter()
        .map(|(_, sig)| sig.name.as_str())
        .filter(|name| !name.is_empty())
        .collect()
}

pub(crate) fn build_collected(
    page: &Page,
    table: &mut RefTable,
    collected: &[(NodeKey, Signature)],
) -> Vec<Line> {
    build_folded(page, table, collected).0
}

/// The lines of the page, and those that are behind an open layer: they are made, so that their
/// refs stay, and one line stands for them.
fn build_folded(
    page: &Page,
    table: &mut RefTable,
    collected: &[(NodeKey, Signature)],
) -> (Vec<Line>, Vec<Line>) {
    let mut w = Walker::new(page, Some(table));
    w.control_names = control_names(collected);
    w.run();
    let mut lines = std::mem::take(&mut w.modal);
    if !lines.is_empty() && all_covered(page, &w.lines) {
        for l in &mut w.lines {
            l.behind = !ALERTISH.contains(&l.role.as_str());
        }
    }
    lines.extend(w.lines);
    keep_rows(&mut lines);
    crate::caption::give(page, &mut lines);
    let mut hidden = Vec::new();
    if lines.iter().any(|l| l.behind) {
        let (back, front): (Vec<_>, Vec<_>) = lines.into_iter().partition(|l| l.behind);
        lines = front;
        hidden = back;
        // The one opened last is over the others.
        let over = lines
            .iter()
            .rfind(|l| l.kind == LineKind::Container && LAYERS.contains(&l.role.as_str()));
        let of = over.map_or(String::new(), |l| format!(" {}", l.key));
        let n = hidden.len();
        let text = format!("{BEHIND}{of}: {n} lines until it closes; markdown shows them now");
        lines.push(Line::omission(BEHIND_KEY, text));
    }
    let used: HashSet<_> = lines.iter().filter_map(|line| line.landmark).collect();
    lines.retain(|line| {
        line.kind != LineKind::Landmark || line.at.is_some_and(|id| used.contains(&id))
    });
    if w.cut {
        let text = format!("… content nested deeper than {MOST_NESTED} levels is not shown");
        lines.push(Line::omission("nested", text));
    }
    (lines, hidden)
}

/// Keep document order for section boundaries, even inside a modal. Heading names
/// and ranks come from the accessibility tree before clipping for display.
pub(crate) fn section(
    page: &Page,
    table: &mut RefTable,
    collected: &[(NodeKey, Signature)],
    under: &str,
) -> Result<Vec<Line>, crate::SectionError> {
    use crate::SectionError;
    let mut w = Walker::new(page, Some(table));
    w.document_order = true;
    w.control_names = control_names(collected);
    w.run();
    let mut active = None;
    let mut found = false;
    let mut result = Vec::new();
    keep_rows(&mut w.lines);
    crate::caption::give(page, &mut w.lines);
    for line in w.lines.into_iter().filter(|l| !l.behind) {
        let Some((0, idx)) = line.at else { continue };
        let frame = &page.frames[0];
        let node = &frame.ax[idx];
        let Some(&dom) = node
            .backend_dom_node_id
            .and_then(|id| frame.by_backend.get(&id))
        else {
            continue;
        };
        if visibility(frame, dom) != Visibility::Visible {
            continue;
        }
        if line.kind == LineKind::Heading {
            let level = prop(node, "level").and_then(|v| v.as_i64()).unwrap_or(2);
            if name_of(node) == under {
                if found {
                    return Err(SectionError::Ambiguous);
                }
                active = Some(level);
                found = true;
            } else if active.is_some_and(|rank| level <= rank) {
                active = None;
            }
        }
        if active.is_some()
            && matches!(
                line.kind,
                LineKind::Text | LineKind::Heading | LineKind::Element | LineKind::Container
            )
            && !frame.dom[dom]
                .attr("type")
                .is_some_and(|v| v.eq_ignore_ascii_case("password"))
        {
            result.push(line);
        }
    }
    if found {
        Ok(result)
    } else {
        Err(SectionError::Missing)
    }
}

/// Share of the viewport at or above which drawn content earns the `pixels:` mark.
pub const PIXELS_SHARE: f64 = 0.4;

/// The share of the viewport (0–1) covered by content the view cannot read: canvases, video,
/// embedded objects and images without a text alternative, in every frame. Overlaps count
/// once per element, so the share is capped at 1.
pub fn drawn_share(page: &Page) -> f64 {
    let view = page.viewport;
    if view.area() <= 0.0 {
        return 0.0;
    }
    let mut drawn = 0.0;
    for frame in &page.frames {
        for n in &frame.dom {
            let Some(l) = &n.layout else { continue };
            let pixels = match n.name.as_str() {
                "canvas" | "video" | "embed" | "object" => true,
                "img" => ["alt", "aria-label", "title"]
                    .iter()
                    .all(|a| n.attr(a).is_none_or(|v| v.trim().is_empty())),
                _ => false,
            };
            if !pixels || l.display == "none" || l.visibility == "hidden" || l.opacity <= 0.0 {
                continue;
            }
            if let Some(r) = l.bounds.intersect(&view) {
                drawn += r.area();
            }
        }
    }
    (drawn / view.area()).min(1.0)
}

/// ` missing:"/app.js HTTP 404"+2` in a header: a script that did not load, and how many more.
pub fn missing(script: &str, more: usize) -> String {
    let more = if more > 0 {
        format!("+{more}")
    } else {
        String::new()
    };
    format!(" missing:{}{more}", quote(&clip(script, MAX_NAME)))
}

/// ` empty:"TypeError: x is null"` in a header: why a page shows nothing.
pub fn empty(why: &str) -> String {
    format!(" empty:{}", quote(&clip(why, MAX_NAME)))
}

/// The header line. `pixels:N%` says that much of the viewport is drawn content the view
/// cannot read (see [`drawn_share`]): a screenshot shows it. `blank`: the page has no line.
pub fn header(
    capture: &Capture,
    page: &Page,
    version: u64,
    budget: Budget,
    fallback: bool,
    blank: bool,
) -> String {
    let url = capture.url.replace(' ', "%20").replace('"', "%22");
    let v = &capture.viewport;
    // Where the viewport is on a page larger than it: top / height (x,y / w,h once sideways).
    let scroll = if v.content_width > v.width + 0.5 && v.x > 0.0 {
        format!(
            " scroll:{},{}/{},{}",
            v.x.round(),
            v.y.round(),
            v.content_width.round(),
            v.content_height.round()
        )
    } else if v.content_height > v.height + 0.5 {
        format!(" scroll:{}/{}", v.y.round(), v.content_height.round())
    } else {
        String::new()
    };
    // A narrow window folds parts of a page away: the reader has to know it.
    let window = if (v.width, v.height) == (1280.0, 720.0) {
        String::new()
    } else {
        format!(" viewport:{}x{}", v.width.round(), v.height.round())
    };
    let mut h = format!(
        "@page v{version} {} {url} load:{}{window}{scroll} budget:{budget}",
        quote(&clip(&capture.title, MAX_NAME)),
        capture.load_state
    );
    if fallback {
        h.push_str(" full:fallback");
    }
    let drawn = drawn_share(page);
    if drawn >= PIXELS_SHARE {
        h.push_str(&format!(" pixels:{}%", (drawn * 100.0).round()));
    }
    // A capture built without geometry: no visibility, cover or hidden marks are possible.
    if capture
        .extras
        .get("layout")
        .is_some_and(|v| v == "unavailable")
    {
        h.push_str(" layout:unavailable");
    }
    // A document read as a page (a PDF, Markdown, text), and the site's AI usage preferences.
    if let Some(s) = capture.extras.get("source") {
        h.push_str(" source:");
        h.push_str(s);
    }
    if let Some(u) = capture.extras.get("usage") {
        h.push_str(" usage:");
        h.push_str(&quote(&clip(u, MAX_NAME)));
    }
    // What the structured data of the page describes: `view data` has it.
    if let Some(t) = capture.extras.get("data") {
        h.push_str(" data:");
        h.push_str(t);
    }
    // The page shows no box for a search, but states the address of its site's.
    if let Some(s) = capture.extras.get("search") {
        h.push_str(" search:");
        h.push_str(s);
    }
    // Sites whose requests by the page were refused: what they would show is missing.
    if let Some(s) = capture.extras.get("held") {
        h.push_str(" held:");
        h.push_str(s);
    }
    // Scripts of the page's site that did not load: what they would do is missing.
    if let Some(s) = capture.extras.get("missing") {
        let more = capture
            .extras
            .get("missing-more")
            .and_then(|n| n.parse().ok());
        h.push_str(&missing(s, more.unwrap_or(0)));
    }
    // Why a page without a line has none.
    if let Some(s) = capture.extras.get("empty").filter(|_| blank) {
        h.push_str(&empty(s));
    }
    // A challenge widget (CAPTCHA) is on the page: a person clears it in takeover.
    if let Some(c) = capture.extras.get("challenge") {
        h.push_str(" challenge:");
        h.push_str(c);
    }
    h
}

/// The text of each region's line.
type Regions = HashMap<(usize, usize), String>;

pub(crate) fn regions(lines: &[Line]) -> Regions {
    let of = |l: &Line| (l.kind == LineKind::Landmark).then(|| Some((l.at?, l.text.clone())))?;
    lines.iter().filter_map(of).collect()
}

/// Says the region again where a line is not in the one named last: after a nested region the
/// one around it, or `## page` outside of all. Deeper lines (a frame, a dialog) speak for
/// themselves only.
fn name_regions(lines: Vec<Line>, regions: &Regions) -> Vec<Line> {
    if !lines.iter().any(|l| l.kind == LineKind::Landmark) {
        return lines;
    }
    let mut out = Vec::with_capacity(lines.len());
    // Depth and region of the `##` lines that hold here.
    let mut said: Vec<(u16, Option<(usize, usize)>)> = Vec::new();
    for line in lines {
        while said.last().is_some_and(|s| s.0 > line.depth) {
            said.pop();
        }
        let region = match line.kind {
            LineKind::Omission => None,
            LineKind::Landmark => Some(line.at),
            _ => said
                .last()
                .is_some_and(|s| s.1 != line.landmark)
                .then_some(line.landmark),
        };
        if let Some(region) = region {
            if line.kind != LineKind::Landmark {
                let text = region.and_then(|id| regions.get(&id)).cloned();
                out.push(Line {
                    key: format!("in:{}", line.key),
                    kind: LineKind::Landmark,
                    role: "region".into(),
                    text: text.unwrap_or_else(|| "## page".into()),
                    block: None,
                    cell: None,
                    ..line.clone()
                });
            }
            said.retain(|s| s.0 < line.depth);
            said.push((line.depth, region));
        }
        out.push(line);
    }
    out
}

/// Lets go of all rows: their texts are not shown, so a row says no more than its controls.
pub(crate) fn no_rows(lines: &mut [Line]) {
    lines.iter_mut().for_each(|l| l.cell = None);
}

/// Fits lines into the budget (the header counts against it), names the region where it
/// changes and appends the omission line.
pub fn fit_lines(lines: &[Line], header: &str, budget: Budget) -> Vec<Line> {
    if lines.iter().any(|l| l.spare) {
        let lines = fold_spare(lines);
        return fit_among(&lines, &regions(&lines), header, budget);
    }
    fit_among(lines, &regions(lines), header, budget)
}

/// One line in the place of the empty cells that follow each other: what is written in between
/// stays. A name reaches each of them.
fn fold_spare(lines: &[Line]) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::with_capacity(lines.len());
    let mut n = 0;
    for (i, line) in lines.iter().enumerate() {
        if !line.spare {
            out.push(line.clone());
            continue;
        }
        n += 1;
        if lines.get(i + 1).is_some_and(|l| l.spare) {
            continue;
        }
        let mut fold = line.clone();
        fold.key = format!("spare:{}", line.key);
        fold.kind = LineKind::Text;
        fold.spare = false;
        fold.cell = None;
        // The last one, as a person would write it.
        let name = line.text.split_once(" \"").map(|(_, name)| name);
        fold.text = match name {
            Some(name) => format!("… {n} empty cells, each by its name, to \"{name}"),
            None => format!("… {n} empty cells"),
        };
        out.push(fold);
        n = 0;
    }
    out
}

/// [`fit_lines`] of some lines of a page with these `regions`.
pub(crate) fn fit_among(
    lines: &[Line],
    regions: &Regions,
    header: &str,
    budget: Budget,
) -> Vec<Line> {
    let whole = name_regions(lines.to_vec(), regions);
    // Each o200k token consumes at least one byte. Include the newline and
    // indentation charged by render_lines, stopping at the first uncertain line.
    let mut bytes = header.len();
    if bytes <= budget.max_tokens
        && whole.iter().all(|line| {
            bytes = bytes
                .saturating_add(1 + 2 * line.depth as usize)
                .saturating_add(line.cell.map_or(0, |c| 8 + 2 * c.column as usize))
                .saturating_add(line.text.len());
            bytes <= budget.max_tokens
        })
    {
        return whole;
    }
    let header_cost = budget.count(header) + 1;
    let reserve = 40; // omission line
    let available = budget.max_tokens.saturating_sub(header_cost + reserve);
    let units = units(lines);
    let first = |u: &std::ops::Range<usize>| {
        let priorities = lines[u.clone()].iter().map(|l| l.priority);
        priorities.min().unwrap_or(u8::MAX)
    };
    let mut counts: BTreeMap<u8, usize> = BTreeMap::new();
    for u in &units {
        *counts.entry(first(u)).or_default() += u.len();
    }
    // A line that names its region again pays for it.
    let mut named = whole.iter();
    let mut seen: BTreeMap<u8, usize> = BTreeMap::new();
    let mut candidates: Vec<Candidate> = units
        .iter()
        .map(|u| {
            let row = &lines[u.clone()];
            let again: usize = row
                .iter()
                .map(|l| {
                    let before = named.by_ref().take_while(|n| n.key != l.key);
                    before.map(|n| budget.count(&n.render()) + 1).sum::<usize>()
                })
                .sum();
            let priority = first(u);
            let pos = seen.entry(priority).or_default();
            let n = counts[&priority];
            // Counted in lines: a row of many controls is not nearer to the end than they are.
            let edge = (*pos).min(n - u.len() - *pos);
            *pos += u.len();
            let text = match row {
                [line] => line.render(),
                row => row_text(row),
            };
            Candidate {
                priority,
                edge_distance: edge,
                tokens: budget.count(&text) + 1 + again,
            }
        })
        .collect();
    // Charge for a possible summary only if the unabridged view won't fit.
    let estimate = candidates.iter().map(|c| c.tokens).sum::<usize>();
    // A newline can merge with adjacent punctuation. Check the exact size near
    // the boundary before reserving space for omissions that may not exist.
    if estimate <= budget.max_tokens.saturating_add(lines.len())
        && budget.count(&render_lines(header, &whole)) <= budget.max_tokens
    {
        return whole;
    }
    if estimate > available {
        for (u, cost) in units.iter().zip(&mut candidates) {
            let line = &lines[u.start];
            if line.chrome && line.kind == LineKind::Landmark {
                cost.tokens += 12;
            }
        }
    }
    let mut keep: Vec<bool> = fit(&candidates, available)
        .into_iter()
        .zip(&units)
        .flat_map(|(kept, u)| std::iter::repeat_n(kept, u.len()))
        .collect();
    fix_frames(lines, &mut keep);
    loop {
        let out = name_regions(assemble(lines, &keep), regions);
        let text = render_lines(header, &out);
        if budget.count(&text) <= budget.max_tokens {
            return out;
        }
        // Drop the least important kept line and retry.
        let Some(victim) = (0..units.len())
            .filter(|&i| {
                let at = units[i].start;
                keep[at] && lines[at].kind != LineKind::FrameClose
            })
            .max_by_key(|&i| (candidates[i].priority, candidates[i].edge_distance, i))
        else {
            return out;
        };
        keep[units[victim].clone()].fill(false);
        fix_frames(lines, &mut keep);
    }
}

/// Renders the header and lines.
pub fn render_lines(header: &str, lines: &[Line]) -> String {
    let mut out = String::from(header);
    for u in units(lines) {
        out.push('\n');
        match &lines[u] {
            [line] if line.cell.is_none() => out.push_str(&line.render()),
            row => {
                out.push_str(&"  ".repeat(row[0].depth.into()));
                out.push_str(&row_text(row));
            }
        }
    }
    out
}

#[derive(Default)]
struct Omissions<'a> {
    total: usize,
    roles: BTreeMap<&'a str, usize>,
}

impl<'a> Omissions<'a> {
    fn add(&mut self, role: &'a str) {
        self.total += 1;
        *self.roles.entry(role).or_default() += 1;
    }

    fn summary(&self) -> String {
        let mut roles: Vec<_> = self.roles.iter().collect();
        roles.sort_by_key(|(role, count)| (std::cmp::Reverse(**count), **role));
        let mut text = format!("… {} more:", self.total);
        for (role, n) in roles.into_iter().take(6) {
            use std::fmt::Write as _;
            let _ = write!(text, " {role}×{n}");
        }
        text
    }
}

fn assemble(lines: &[Line], keep: &[bool]) -> Vec<Line> {
    let mut omitted = Omissions::default();
    let mut regions = BTreeMap::new();
    for (l, k) in lines.iter().zip(keep) {
        if !*k
            && !matches!(
                l.kind,
                LineKind::FrameClose | LineKind::FrameOpen | LineKind::Landmark
            )
        {
            omitted.add(&l.role);
            if l.chrome
                && let Some(id) = l.landmark
            {
                regions
                    .entry(id)
                    .or_insert_with(Omissions::default)
                    .add(&l.role);
            }
        }
    }
    let mut out = Vec::new();
    for (line, kept) in lines.iter().zip(keep) {
        if !kept {
            continue;
        }
        let mut line = line.clone();
        if line.kind == LineKind::Landmark
            && let Some(count) = line.at.and_then(|id| regions.get(&id))
        {
            line.text.push(' ');
            line.text.push_str(&count.summary());
        }
        out.push(line);
    }
    if omitted.total > 0 {
        let text = format!("{} (scroll or act on visible elements)", omitted.summary());
        out.push(Line::omission("omission", text));
    }
    out
}

fn fix_frames(lines: &[Line], keep: &mut [bool]) {
    for i in 0..lines.len() {
        if lines[i].kind == LineKind::FrameClose {
            let open = format!("fo:{}", &lines[i].key[3..]);
            keep[i] = lines
                .iter()
                .zip(keep.iter())
                .any(|(l, k)| *k && l.key == open);
        }
    }
}

#[derive(Clone)]
struct Ctx {
    depth: u16,
    suppress_text: bool,
    in_label: bool,
    in_modal: bool,
    behind: bool,
    /// The frame is behind a layer of the page around it.
    frame_behind: bool,
    block: Option<(usize, usize)>,
}

struct Walker<'a, 'b> {
    page: &'a Page<'a>,
    table: Option<&'b mut RefTable>,
    lines: Vec<Line>,
    modal: Vec<Line>,
    document_order: bool,
    collected: Vec<(NodeKey, Signature)>,
    control_names: HashSet<&'a str>,
    in_main: bool,
    /// The accessibility node being walked (frame, index).
    current: Option<(usize, usize)>,
    landmark: Option<(usize, usize)>,
    chrome: bool,
    /// Of several alike the active one, by frame.
    chosen: HashMap<usize, HashMap<usize, &'static str>>,
    /// The numbers of the lines of editors, by frame and DOM index of the line.
    numbers: HashMap<(usize, usize), String>,
    /// Names that several radio buttons of a frame have.
    alike: HashMap<usize, HashSet<String>>,
    /// Something nested deeper than [`MOST_NESTED`] was left out.
    cut: bool,
    /// The grid being walked.
    grid: Option<Grid>,
    /// The next line is one of many empty cells.
    spare: bool,
    /// The places of the cells of the table being walked, by accessibility node.
    table_cells: HashMap<usize, Cell>,
    /// The cell being walked.
    cell: Option<Cell>,
}

/// A grid whose cells a person can use, unlike those of a table.
struct Grid {
    /// It says that nothing can be entered.
    readonly: bool,
    /// What its column headers say, by position.
    columns: Vec<String>,
    /// How many empty cells it had so far.
    empty: usize,
    /// The row looked at last: its node, its cells and its header.
    row: (usize, Vec<usize>, String),
}

/// Empty cells of a grid that are lines of their own.
const MAX_EMPTY: usize = 30;

impl Grid {
    fn of(frame: &crate::page::FramePage, ax: usize) -> Self {
        let node = &frame.ax[ax];
        let readonly = node
            .backend_dom_node_id
            .and_then(|b| frame.by_backend.get(&b))
            .is_some_and(|&d| frame.dom[d].attr("aria-readonly") == Some("true"));
        let mut rows = Vec::new();
        below(frame, ax, &["row"], &mut rows, 1);
        let mut cells = Vec::new();
        if let Some(&row) = rows.first() {
            below(frame, row, &CELLS, &mut cells, usize::MAX);
        }
        let head = cells
            .iter()
            .any(|&c| role_of(&frame.ax[c]) == "columnheader");
        let columns = cells.iter().filter(|_| head);
        Self {
            readonly,
            columns: columns
                .map(|&c| normalize(&name_of(&frame.ax[c])))
                .collect(),
            empty: 0,
            row: (usize::MAX, Vec::new(), String::new()),
        }
    }

    /// What a person calls the cell at `ax`: its column and its row (`"B 2"`).
    fn place(&mut self, frame: &crate::page::FramePage, ax: usize) -> String {
        let Some(row) = entry_around(frame, ax) else {
            return String::new();
        };
        if self.row.0 != row {
            let mut cells = Vec::new();
            below(frame, row, &CELLS, &mut cells, usize::MAX);
            let head = cells
                .iter()
                .find(|&&c| role_of(&frame.ax[c]) == "rowheader")
                .map(|&c| normalize(&name_of(&frame.ax[c])));
            self.row = (row, cells, head.unwrap_or_default());
        }
        let (_, cells, head) = &self.row;
        let column = cells.iter().position(|&c| c == ax);
        let column = column.and_then(|i| self.columns.get(i));
        let words = [column.map_or("", String::as_str), head.as_str()];
        let words: Vec<_> = words.into_iter().filter(|w| !w.is_empty()).collect();
        clip(&words.join(" "), MAX_NAME)
    }
}

/// Roles of what a row holds.
const CELLS: [&str; 4] = ["gridcell", "cell", "columnheader", "rowheader"];

/// Most columns a cell spans, as in HTML.
const MAX_SPAN: usize = 1000;

/// The place of each cell of the table at `ax`. A cell that spans rows takes its place in each.
fn places_in(frame: &crate::page::FramePage, f: usize, ax: usize) -> HashMap<usize, Cell> {
    let span = |cell: usize, name: &str| {
        let dom = frame.ax[cell].backend_dom_node_id;
        let dom = dom.and_then(|b| frame.by_backend.get(&b));
        let n = dom.and_then(|&d| frame.dom[d].attr(name)?.trim().parse().ok());
        n.unwrap_or(1).clamp(1, MAX_SPAN)
    };
    let mut rows = Vec::new();
    below(frame, ax, &["row"], &mut rows, usize::MAX);
    let mut out = HashMap::new();
    // For how many more rows a column is taken from above.
    let mut taken: Vec<usize> = Vec::new();
    for row in rows {
        let mut cells = Vec::new();
        below(frame, row, &CELLS, &mut cells, usize::MAX);
        let head = cells
            .iter()
            .all(|&c| role_of(&frame.ax[c]) == "columnheader");
        let mut next: Vec<usize> = taken.iter().map(|n| n.saturating_sub(1)).collect();
        let mut column = 0;
        for cell in cells {
            while taken.get(column).is_some_and(|&n| n > 0) {
                column += 1;
            }
            let (wide, high) = (span(cell, "colspan"), span(cell, "rowspan"));
            // A place far to the right would be a line of bars.
            let Ok(at) = u16::try_from(column.min(MAX_ROW)) else {
                break;
            };
            let row = (f, row);
            out.insert(
                cell,
                Cell {
                    row,
                    column: at,
                    head,
                },
            );
            if high > 1 {
                next.resize(next.len().max(column + wide), 0);
                next[column..column + wide].fill(high - 1);
            }
            column += wide;
        }
        taken = next;
    }
    out
}

/// The nearest nodes with one of `roles` below `ax`, in order, at most `most`.
fn below(
    frame: &crate::page::FramePage,
    ax: usize,
    roles: &[&str],
    out: &mut Vec<usize>,
    most: usize,
) {
    let kids = |i: usize| {
        let ids = frame.ax[i].child_ids.iter().rev();
        ids.filter_map(|k| frame.ax_by_id.get(k.as_str()).copied())
    };
    let mut open: Vec<usize> = kids(ax).collect();
    while let Some(i) = open.pop() {
        if out.len() >= most {
            return;
        }
        if !ignored(&frame.ax[i]) && roles.contains(&role_of(&frame.ax[i]).as_str()) {
            out.push(i);
        } else {
            open.extend(kids(i));
        }
    }
}

/// Both inputs are normalized, JSON-quoted text lines from the same block. `runs_on`: nothing
/// is seen between the two.
fn append_text(previous: &mut String, next: &str, runs_on: bool) {
    let word = previous.split(' ').next().unwrap_or_default().to_owned();
    let decode = |line: &str| {
        serde_json::from_str::<String>(line.split_once(' ').map_or("", |l| l.1)).unwrap_or_default()
    };
    let a = decode(previous);
    // Appending can no longer change this prefix. A literal ellipsis on a
    // shorter line still needs the following run.
    if a.ends_with('…') && a.chars().count() == MAX_TEXT {
        return;
    }
    let b = decode(next);
    let gap = if runs_on { "" } else { " " };
    // One line through both.
    let joined = match (a.strip_suffix("~~"), b.strip_prefix("~~")) {
        (Some(x), Some(y)) if !x.is_empty() && !y.is_empty() => format!("{x}{gap}{y}"),
        _ => format!("{a}{gap}{b}"),
    };
    *previous = format!("{word} {}", quote(&clip(&joined, MAX_TEXT)));
}

fn role_of(n: &AxNode) -> String {
    n.role
        .as_ref()
        .and_then(|r| r.as_text())
        .unwrap_or_default()
}

fn name_of(n: &AxNode) -> String {
    n.name
        .as_ref()
        .and_then(|v| v.as_text())
        .map(|s| normalize(&s))
        .unwrap_or_default()
}

fn prop<'n>(n: &'n AxNode, name: &str) -> Option<&'n serde_json::Value> {
    n.properties
        .iter()
        .find(|p| p.name == name)
        .and_then(|p| p.value.value.as_ref())
}

fn prop_true(n: &AxNode, name: &str) -> bool {
    match prop(n, name) {
        Some(serde_json::Value::Bool(b)) => *b,
        Some(serde_json::Value::String(s)) => s == "true",
        _ => false,
    }
}

impl<'a, 'b> Walker<'a, 'b> {
    fn new(page: &'a Page<'a>, table: Option<&'b mut RefTable>) -> Self {
        Self {
            page,
            table,
            lines: Vec::new(),
            modal: Vec::new(),
            document_order: false,
            numbers: HashMap::default(),
            collected: Vec::new(),
            control_names: HashSet::new(),
            in_main: false,
            current: None,
            landmark: None,
            chrome: false,
            chosen: HashMap::new(),
            alike: HashMap::new(),
            cut: false,
            grid: None,
            spare: false,
            table_cells: HashMap::new(),
            cell: None,
        }
    }

    fn run(&mut self) {
        if let Some(root) = self.page.frames.first().and_then(|f| f.ax_root) {
            let ctx = Ctx {
                depth: 0,
                suppress_text: false,
                in_label: false,
                in_modal: false,
                behind: false,
                frame_behind: false,
                block: None,
            };
            self.walk(0, root, &ctx, 0);
        }
    }

    fn reference(&mut self, key: &NodeKey, sig: Signature) -> String {
        match self.table.as_deref_mut() {
            Some(t) => ref_name(t.ref_for_owned(key, Some(sig))),
            None => {
                self.collected.push((key.clone(), sig));
                String::new()
            }
        }
    }

    fn push(&mut self, ctx: &Ctx, mut line: Line, in_view: bool) {
        line.in_view = in_view || ctx.in_modal;
        line.priority = match line.kind {
            _ if ctx.in_modal => 1,
            // What went wrong is said here: it decides the next step.
            LineKind::Text if line.role == "alert" => {
                if in_view {
                    1
                } else {
                    3
                }
            }
            LineKind::Text if line.role == "status" && in_view => 2,
            LineKind::HiddenText => 8,
            // Seen, not used: as text is.
            LineKind::Element if is_media(&line.role) => {
                if in_view {
                    3
                } else {
                    6
                }
            }
            LineKind::Element
            | LineKind::Container
            | LineKind::FrameOpen
            | LineKind::FrameClose
                if in_view =>
            {
                2
            }
            LineKind::Flagged => 3,
            _ if in_view => 3,
            LineKind::Landmark => 4,
            _ if line.chrome && !ALERTISH.contains(&line.role.as_str()) => 7,
            LineKind::Heading => 4,
            LineKind::Element
            | LineKind::Container
            | LineKind::FrameOpen
            | LineKind::FrameClose => 5,
            _ => 6,
        };
        let target = if ctx.in_modal && !self.document_order {
            &mut self.modal
        } else {
            &mut self.lines
        };
        // A viewer places each scrap of a line by itself.
        if line.kind == LineKind::DrawnText
            && let Some(last) = target.last_mut()
            && last.kind == LineKind::DrawnText
            && last.depth == line.depth
            && last.landmark == line.landmark
            && last.text.len() + line.text.len() < MAX_TEXT
        {
            append_text(&mut last.text, &line.text, line.runs_on);
            last.priority = last.priority.min(line.priority);
            return;
        }
        // Merge consecutive text runs of the same block.
        if line.kind == LineKind::Text
            && let Some(last) = target.last_mut()
            && last.kind == LineKind::Text
            && last.block.is_some()
            && last.block == line.block
            && last.depth == line.depth
            && last.landmark == line.landmark
            && last.role == line.role
        {
            append_text(&mut last.text, &line.text, line.runs_on);
            last.priority = last.priority.min(line.priority);
            return;
        }
        target.push(line);
    }

    fn line(
        &self,
        key: String,
        ctx: &Ctx,
        kind: LineKind,
        role: &str,
        text: String,
        block: Option<(usize, usize)>,
    ) -> Line {
        Line {
            key,
            depth: ctx.depth,
            kind,
            role: role.to_string(),
            priority: 5,
            text,
            block,
            at: self.current,
            in_view: false,
            runs_on: false,
            landmark: self.landmark,
            chrome: self.chrome,
            behind: ctx.behind,
            off: false,
            spare: self.spare,
            cell: self.cell,
        }
    }

    /// A text line for the text a stylesheet generates in an element, unless it is part of the
    /// element's name.
    fn generated(&mut self, f: usize, ax: usize, ctx: &Ctx, side: &str) {
        let frame = &self.page.frames[f];
        let node = &frame.ax[ax];
        let Some(text) = prop(node, side).and_then(|v| v.as_str()) else {
            return;
        };
        let role = role_of(node);
        let dom = node.backend_dom_node_id;
        let dom = dom.and_then(|b| frame.by_backend.get(&b).copied());
        let (Some(k), Some(d)) = (node.backend_dom_node_id.map(|b| self.page.key(f, b)), dom)
        else {
            return;
        };
        if ctx.suppress_text
            || role == "heading"
            || LEAF.contains(&role.as_str())
            || visibility(frame, d) != Visibility::Visible
        {
            return;
        }
        let inline = |l: &crate::page::Layout<'_>| l.display.starts_with("inline");
        let block = match (frame.dom[d].layout.as_ref(), ctx.block) {
            (Some(l), Some(b)) if inline(l) => b,
            (None, Some(b)) => b,
            _ => (f, ax),
        };
        let text = quote(&clip(&normalize(text), MAX_TEXT));
        let l = self.line(
            format!("t:{}:{side}", key_str(&k)),
            ctx,
            LineKind::Text,
            "text",
            format!("text {text}"),
            Some(block),
        );
        let in_view = in_viewport(self.page, frame, d);
        self.push(ctx, l, in_view);
    }

    fn walk(&mut self, f: usize, ax: usize, ctx: &Ctx, guard: u32) {
        if guard > MOST_NESTED {
            self.cut = true;
            return;
        }
        let outer = self.current.replace((f, ax));
        let frame = &self.page.frames[f];
        let role = role_of(&frame.ax[ax]);
        let grid = matches!(role.as_str(), "grid" | "treegrid")
            .then(|| self.grid.replace(Grid::of(frame, ax)));
        let cell_around = self.cell;
        let mut cells_around = None;
        if matches!(role.as_str(), "table" | "grid" | "treegrid") {
            self.cell = None;
            let cells = places_in(frame, f, ax);
            cells_around = Some(std::mem::replace(&mut self.table_cells, cells));
        } else if CELLS.contains(&role.as_str()) {
            let own = self.table_cells.get(&ax).copied();
            self.cell = own.filter(|c| c.row.0 == f);
        }
        self.generated(f, ax, ctx, GENERATED[0]);
        self.walk_node(f, ax, ctx, guard);
        self.generated(f, ax, ctx, GENERATED[1]);
        if let Some(around) = grid {
            self.grid = around;
        }
        self.cell = cell_around;
        if let Some(cells) = cells_around {
            self.table_cells = cells;
        }
        self.current = outer;
    }

    fn walk_node(&mut self, f: usize, ax: usize, ctx: &Ctx, guard: u32) {
        let page = self.page;
        let frame = &page.frames[f];
        let node = &frame.ax[ax];
        let role = role_of(node);
        let name = name_of(node);
        let dom = node
            .backend_dom_node_id
            .and_then(|b| frame.by_backend.get(&b).copied());
        let key = node.backend_dom_node_id.map(|b| page.key(f, b));
        let in_view = dom.is_some_and(|d| in_viewport(page, frame, d));
        let children: Vec<usize> = node
            .child_ids
            .iter()
            .filter_map(|c| frame.ax_by_id.get(c.as_str()).copied())
            .collect();
        let walk_children = |w: &mut Self, ctx: &Ctx| {
            for &c in &children {
                w.walk(f, c, ctx, guard + 1);
            }
        };

        // The number of a line in an editor is told with the line.
        if role == "StaticText"
            && let Some(line) = dom.and_then(|d| frame.editors.line_right_of(&frame.dom, d))
            && name.trim().chars().all(|c| c.is_ascii_digit())
        {
            self.numbers.insert((f, line), name.trim().to_owned());
            return;
        }

        // Each node says it for itself; a document does not know what is over its frame.
        let here = Ctx {
            behind: ctx.frame_behind || behind(node),
            ..ctx.clone()
        };
        let ctx = &here;

        // A frame shows its document whatever role its `<iframe>` has: `role="presentation"`
        // takes the element's semantics, not the document a person sees in it.
        if role != "Iframe"
            && node
                .ignored_reasons
                .iter()
                .all(|r| r.name == "presentationalRole" || !ignored(node))
            && let Some(k) = key.as_ref()
            && page.child_frame(f, k.backend_id).is_some()
        {
            self.frame_marker(f, node, Some(k), ctx, in_view, guard);
            return;
        }

        // A person sees and clicks the label of a control that is not rendered itself.
        if ignored(node)
            && !ctx.suppress_text
            && let Some(d) = dom.filter(|&d| through_label(frame, d))
            && not_rendered(node)
        {
            let label = label_of(frame, d);
            let at = label.is_some_and(|l| in_viewport(page, frame, l));
            // What is not rendered has no accessible name.
            let name = label
                .and_then(|l| frame.ax_by_backend.get(&frame.dom[l].backend_id))
                .map(|&l| {
                    let kids = frame.ax[l].child_ids.iter();
                    let kids = kids.filter_map(|k| frame.ax_by_id.get(k.as_str()).copied());
                    descendant_text(frame, &kids.collect::<Vec<_>>())
                })
                .unwrap_or(name);
            self.element(f, node, &role, &name, key.as_ref(), dom, ctx, at, false);
            return;
        }
        let takes = takes_clicks(frame, &role, &name, dom, &children, ctx);
        if takes == Takes::Nothing
            && !ctx.suppress_text
            && let Some(word) = media(frame, &role, &name, node, dom, &children)
            && self.element(
                f,
                node,
                word,
                &media_name(frame, dom, name.clone()),
                key.as_ref(),
                dom,
                ctx,
                in_view,
                false,
            )
        {
            return;
        }
        if ignored(node) {
            // An icon that screen readers skip, with a handler.
            if takes == Takes::Whole
                && dom.is_some_and(|d| frame.dom[d].layout.is_some())
                && self.element(
                    f,
                    node,
                    word_of(frame, dom),
                    &content_name(frame, &children),
                    key.as_ref(),
                    dom,
                    ctx,
                    in_view,
                    false,
                )
            {
                return;
            }
            let aria_hidden = node
                .ignored_reasons
                .iter()
                .any(|r| r.name.starts_with("ariaHidden"));
            // Screen readers skip it; a person sees it all the same, unless it is an icon.
            let icon = |c: char| matches!(c, '\u{e000}'..='\u{f8ff}' | '\u{f0000}'..);
            if role == "StaticText"
                && aria_hidden
                && !name.chars().all(icon)
                && !ctx.suppress_text
                && let (Some(k), Some(d)) = (key.as_ref(), dom)
                && frame.dom[d].layout.is_some()
            {
                let (kind, word) = match visibility(frame, d) {
                    Visibility::Visible if prop_true(node, DRAWN) => {
                        (LineKind::DrawnText, "drawn-text")
                    }
                    Visibility::Visible => (LineKind::Text, "text"),
                    _ => (LineKind::HiddenText, "hidden-text"),
                };
                if kind == LineKind::HiddenText && !tells(&name) {
                    return;
                }
                let l = self.line(
                    format!("t:{}", key_str(k)),
                    ctx,
                    kind,
                    word,
                    format!("{word} {}", quote(&clip(&name, MAX_TEXT))),
                    ctx.block,
                );
                self.push(ctx, l, in_view);
            }
            walk_children(self, ctx);
            return;
        }

        let block = if dom.is_some_and(|d| {
            frame.dom[d]
                .layout
                .as_ref()
                .is_some_and(|l| !l.display.starts_with("inline"))
        }) || ctx.block.is_none()
        {
            Some((f, ax))
        } else {
            ctx.block
        };
        if role == "gridcell" && self.cell(f, ax, &name, &children, ctx, in_view) {
            return;
        }
        // Its content follows one level deeper, so that a card's heading stays a heading.
        let around = takes == Takes::Around
            && self.element(
                f,
                node,
                "clickable",
                &name_of_card(frame, dom),
                key.as_ref(),
                dom,
                ctx,
                in_view,
                false,
            );
        let deeper = Ctx {
            depth: ctx.depth + u16::from(around),
            ..ctx.clone()
        };
        let ctx = &deeper;
        let sub = |depth: u16, suppress: bool, label: bool, modal: bool| Ctx {
            depth,
            suppress_text: suppress,
            in_label: label,
            in_modal: modal,
            behind: ctx.behind,
            frame_behind: ctx.frame_behind,
            block,
        };

        match role.as_str() {
            "RootWebArea" => walk_children(
                self,
                &sub(ctx.depth, ctx.suppress_text, false, ctx.in_modal),
            ),
            "Iframe" => self.frame_marker(f, node, key.as_ref(), ctx, in_view, guard),
            r if LANDMARK.contains(&r) => {
                if (r == "form" || r == "region") && name.is_empty() {
                    self.drop_target(f, node, &name, &children, key.as_ref(), dom, ctx, in_view);
                    walk_children(
                        self,
                        &sub(ctx.depth, ctx.suppress_text, false, ctx.in_modal),
                    );
                    return;
                }
                let outer = (self.landmark, self.chrome, self.in_main);
                if let Some(k) = key.as_ref() {
                    self.landmark = self.current;
                    self.chrome = matches!(r, "navigation" | "complementary" | "contentinfo")
                        && !self.in_main;
                    let text = if name.is_empty() {
                        format!("## {r}")
                    } else {
                        format!("## {r} {}", quote(&clip(&name, MAX_NAME)))
                    };
                    let mut l = self.line(
                        format!("l:{}", key_str(k)),
                        ctx,
                        LineKind::Landmark,
                        r,
                        text,
                        None,
                    );
                    l.landmark = None;
                    self.push(ctx, l, in_view);
                }
                self.in_main |= r == "main";
                self.drop_target(f, node, &name, &children, key.as_ref(), dom, ctx, in_view);
                walk_children(
                    self,
                    &sub(ctx.depth, ctx.suppress_text, false, ctx.in_modal),
                );
                (self.landmark, self.chrome, self.in_main) = outer;
            }
            // No one sees its text: the text is marked, not passed off as a heading or a status.
            r if (r == "heading" || ALERTISH.contains(&r)) && unseen(frame, dom, &children) => {
                walk_children(self, ctx);
            }
            "heading" => {
                if let Some(k) = key.as_ref() {
                    let level = prop(node, "level").and_then(|v| v.as_i64()).unwrap_or(2);
                    let mark = if level <= 2 { "#" } else { "###" };
                    let l = self.line(
                        format!("h:{}", key_str(k)),
                        ctx,
                        LineKind::Heading,
                        "heading",
                        format!(
                            "{mark} {}",
                            quote(&strike_in(frame, &children, clip(&name, MAX_NAME)))
                        ),
                        None,
                    );
                    self.push(ctx, l, in_view);
                }
                walk_children(self, &sub(ctx.depth, true, false, ctx.in_modal));
            }
            r if ALERTISH.contains(&r) => {
                let name = if name.is_empty() {
                    descendant_text(frame, &children)
                } else {
                    name.clone()
                };
                if let Some(k) = key.as_ref()
                    && !name.is_empty()
                {
                    let l = self.line(
                        format!("t:{}", key_str(k)),
                        ctx,
                        LineKind::Text,
                        r,
                        format!("{r} {}", quote(&clip(&name, MAX_TEXT))),
                        None,
                    );
                    self.push(ctx, l, in_view);
                    walk_children(self, &sub(ctx.depth, true, false, ctx.in_modal));
                    return;
                }
                walk_children(
                    self,
                    &sub(ctx.depth, ctx.suppress_text, false, ctx.in_modal),
                );
            }
            r if LEAF.contains(&r) => {
                let shown = self.element(
                    f,
                    node,
                    &role,
                    &name,
                    key.as_ref(),
                    dom,
                    ctx,
                    in_view,
                    false,
                );
                if HOLDS.contains(&r) {
                    let mut inner = sub(
                        ctx.depth + u16::from(shown),
                        ctx.suppress_text,
                        ctx.in_label,
                        ctx.in_modal,
                    );
                    inner.block = ctx.block;
                    let arrow = r == "treeitem" && prop(node, "expanded").is_some();
                    let arrow = arrow.then(|| arrow_of(frame, &children)).flatten();
                    for c in arrow.into_iter().chain(held(frame, r, &name, &children)) {
                        self.walk(f, c, &inner, guard + 1);
                    }
                }
            }
            r if CONTAINER.contains(&r) => {
                let modal = r.contains("dialog") && prop_true(node, "modal");
                let ctx2 = sub(ctx.depth, ctx.suppress_text, false, ctx.in_modal || modal);
                let shown = self.element(
                    f,
                    node,
                    &role,
                    &name,
                    key.as_ref(),
                    dom,
                    &ctx2,
                    in_view,
                    modal,
                );
                if !shown {
                    self.drop_target(f, node, &name, &children, key.as_ref(), dom, ctx, in_view);
                }
                let depth = if shown { ctx.depth + 1 } else { ctx.depth };
                walk_children(
                    self,
                    &sub(depth, ctx.suppress_text, false, ctx.in_modal || modal),
                );
            }
            "StaticText" => {
                if ctx.suppress_text || name.is_empty() {
                    return;
                }
                if ctx.in_label && self.control_names.contains(name.as_str()) {
                    return;
                }
                let Some(k) = key.as_ref() else { return };
                let vis = dom
                    .map(|d| visibility(frame, d))
                    .unwrap_or(Visibility::Visible);
                let (kind, word) = match vis {
                    Visibility::Visible if prop_true(node, DRAWN) => {
                        (LineKind::DrawnText, "drawn-text")
                    }
                    Visibility::Visible => (LineKind::Text, "text"),
                    Visibility::Hidden => (LineKind::HiddenText, "hidden-text"),
                    Visibility::NotRendered => return,
                };
                if kind == LineKind::HiddenText && !tells(&name) {
                    return;
                }
                let mut l = self.line(
                    format!("t:{}", key_str(k)),
                    ctx,
                    kind,
                    word,
                    format!(
                        "{word} {}",
                        quote(&strike(frame, dom, clip(&name, MAX_TEXT)))
                    ),
                    ctx.block,
                );
                l.runs_on = prop_true(node, RUNS_ON);
                self.push(ctx, l, in_view);
            }
            // One the page made clickable: a click sets it.
            r if matches!(r, "progressbar" | "meter")
                && !ctx.suppress_text
                && dom.is_some_and(|d| hand_starts(frame, d))
                && self.element(f, node, r, &name, key.as_ref(), dom, ctx, in_view, false) => {}
            // Read like text: nothing can be done to them.
            r if matches!(r, "progressbar" | "meter")
                && !ctx.suppress_text
                && let Some(k) = key.as_ref()
                && (displayed_value(node, r, &name).is_some() || children.is_empty())
                && dom.is_none_or(|d| visibility(frame, d) == Visibility::Visible) =>
            {
                let named = match name.as_str() {
                    "" => String::new(),
                    n => format!(" {}", quote(&clip(n, MAX_NAME))),
                };
                let value = displayed_value(node, r, &name)
                    .filter(|v| !name.contains(v.as_str()))
                    .map_or(String::new(), |v| format!(" ={}", quote(&v)));
                let text = format!("{r}{named}{value}");
                let key = format!("t:{}", key_str(k));
                let l = self.line(key, ctx, LineKind::Text, r, text, None);
                self.push(ctx, l, in_view);
            }
            r => {
                if takes == Takes::Whole {
                    let text = if name.is_empty() {
                        content_name(frame, &children)
                    } else {
                        name.clone()
                    };
                    // Unnamed ones (colour swatches, icons, shapes) are listed too: an agent
                    // cannot act on what it is not shown.
                    self.element(
                        f,
                        node,
                        word_of(frame, dom),
                        &normalize(&text),
                        key.as_ref(),
                        dom,
                        ctx,
                        in_view,
                        false,
                    );
                    return;
                }
                let label = r == "LabelText" || ctx.in_label;
                self.drop_target(f, node, &name, &children, key.as_ref(), dom, ctx, in_view);
                walk_children(
                    self,
                    &sub(ctx.depth, ctx.suppress_text, label, ctx.in_modal),
                );
            }
        }
    }

    /// The line of a cell a person can click and type in, an empty one too; `false`: it is only
    /// read, or what is in it is used instead.
    fn cell(
        &mut self,
        f: usize,
        ax: usize,
        name: &str,
        children: &[usize],
        ctx: &Ctx,
        in_view: bool,
    ) -> bool {
        let frame = &self.page.frames[f];
        let node = &frame.ax[ax];
        let (Some(grid), Some(backend)) = (&mut self.grid, node.backend_dom_node_id) else {
            return false;
        };
        let mut inside = Inside::default();
        look_inside(frame, children, 0, &mut inside);
        let long = |s: &str| s.chars().count() > MAX_NAME;
        let text = normalize(&descendant_text(frame, children));
        if grid.readonly
            || ctx.suppress_text
            || inside.controls
            || inside.region
            || inside.heading
            || long(&text)
            || long(name)
        {
            return false;
        }
        let name = match name {
            "" => grid.place(frame, ax),
            n => n.to_string(),
        };
        let key = self.page.key(f, backend);
        let dom = frame.by_backend.get(&backend).copied();
        let empty = text.is_empty();
        self.spare = empty && grid.empty >= MAX_EMPTY;
        let shown = self.element(f, node, "cell", &name, Some(&key), dom, ctx, in_view, false);
        self.spare = false;
        if let (Some(grid), true) = (&mut self.grid, shown && empty) {
            grid.empty += 1;
        }
        shown
    }

    /// A `droptarget` line for an element that listens for `drop` (a board's column, a file
    /// drop zone): a ref to drag or drop onto. Its content follows as usual. A wrapper of the
    /// page's regions is none: it listens for all of them.
    #[allow(clippy::too_many_arguments)]
    fn drop_target(
        &mut self,
        f: usize,
        node: &AxNode,
        name: &str,
        children: &[usize],
        key: Option<&NodeKey>,
        dom: Option<usize>,
        ctx: &Ctx,
        in_view: bool,
    ) {
        let frame = &self.page.frames[f];
        let Some(d) = dom else { return };
        if !frame.dom[d].drop_target || ctx.suppress_text || holds_region(frame, children) {
            return;
        }
        let text = if name.is_empty() {
            text_below(frame, children, Read::Shown)
        } else {
            name.to_string()
        };
        self.element(
            f,
            node,
            "droptarget",
            &normalize(&clip(&text, MAX_NAME)),
            key,
            dom,
            ctx,
            in_view,
            false,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn element(
        &mut self,
        f: usize,
        node: &AxNode,
        role: &str,
        name: &str,
        key: Option<&NodeKey>,
        dom: Option<usize>,
        ctx: &Ctx,
        in_view: bool,
        modal: bool,
    ) -> bool {
        let page = self.page;
        let frame = &page.frames[f];
        let Some(key) = key else { return false };
        let label = role_label(role);
        let mut covered: Option<Option<String>> = None;
        if let Some(d) = dom {
            match visibility(frame, d) {
                Visibility::Visible => {}
                Visibility::Hidden if role == "combobox" && in_a_box(frame, d) => {}
                Visibility::Hidden if frame.editors.field(d) => {}
                Visibility::Hidden => {
                    let labelled = label_of(frame, d)
                        .is_some_and(|l| visibility(frame, l) == Visibility::Visible);
                    if !labelled {
                        if is_editable(frame, d) && self.table.is_some() {
                            let n = &frame.dom[d];
                            let ident = n
                                .attr("name")
                                .map(|v| format!(" name:{}", quote(v)))
                                .or_else(|| n.attr("id").map(|v| format!(" id:{}", quote(v))))
                                .unwrap_or_default();
                            let l = self.line(
                                format!("x:{}", key_str(key)),
                                ctx,
                                LineKind::Flagged,
                                "flagged",
                                format!("flagged hidden-field {label}{ident}"),
                                None,
                            );
                            self.push(ctx, l, in_view);
                        }
                        return false;
                    }
                }
                Visibility::NotRendered => return false,
            }
            // Coverage changes the displayed line, never the control signature.
            if self.table.is_some()
                && let Some(top) = frame.dom[d].covered_by
            {
                covered = Some(self.covering_ref(f, top));
            }
        }
        let sig = Signature {
            role: role.to_string(),
            name: name.to_string(),
        };
        let r = self.reference(key, sig);
        if self.table.is_none() {
            return true;
        }
        // What the page has turned off has nothing to take hold of: of two buttons with one
        // name, the agent sees the one that works. Behind a layer it keeps its ref, so that the
        // page is the same when the layer closes.
        let off = inert(node) && !ctx.behind;
        let mut text = if off {
            label.to_string()
        } else {
            format!("{label} {r}")
        };
        if !name.is_empty() {
            let kids = node.child_ids.iter();
            let kids = kids.filter_map(|k| frame.ax_by_id.get(k.as_str()).copied());
            let kids: Vec<usize> = kids.collect();
            // A title that repeats the text is no other name.
            let prefix = dom
                .map(|d| name_prefix(&frame.dom[d], name))
                .filter(|p| !p.is_empty() && normalize(&descendant_text(frame, &kids)) != name);
            text.push(' ');
            text.push_str(prefix.unwrap_or(""));
            text.push_str(&quote(&strike_in(frame, &kids, clip(name, MAX_NAME))));
        } else if let Some(hint) = hint_at(frame, node, role) {
            text.push_str(&format!(" hint:{hint}"));
        }
        if matches!(role, "video" | "audio")
            && let Some(d) = dom
        {
            let languages = captions(frame, d);
            if !languages.is_empty() {
                text.push_str(&format!(" captions:{}", languages.join(",")));
            }
        }
        let written = match role {
            // What is in it, when its name is another.
            "cell" => {
                let kids = node.child_ids.iter();
                let kids = kids.filter_map(|k| frame.ax_by_id.get(k.as_str()).copied());
                let v = normalize(&descendant_text(frame, &kids.collect::<Vec<_>>()));
                (!v.is_empty() && v != name).then(|| clip(&v, MAX_NAME))
            }
            _ => displayed_value(node, role, name),
        };
        if let Some(v) = written {
            text.push_str(" =");
            text.push_str(&quote(&v));
        }
        if let Some(d) = dom {
            text.push_str(&limits(&frame.dom[d], role));
            if let Some(n) = self.numbers.get(&(f, d)) {
                text.push_str(&format!(" nr:{n}"));
            }
            if role == "radio" {
                text.push_str(&self.which(f, d, name));
            }
        }
        if role == "combobox" {
            text.push_str(&OPTIONS.of(&options(frame, node), 40));
        }
        for state in states(node)
            .into_iter()
            .filter(|s| !(role == "combobox" && *s == "collapsed"))
        {
            text.push(' ');
            text.push_str(state);
        }
        if let Some(word) = dom.and_then(|d| self.chosen(f, d)) {
            text.push_str(&format!(" class:{word}"));
        }
        if let Some(n) = dom.map(|d| &frame.dom[d]) {
            if n.attr("aria-current")
                .is_some_and(|v| !matches!(v, "" | "false"))
            {
                text.push_str(" current");
            }
            // Like the options of a combobox: what a click would show.
            text.push_str(&HELD.of(&n.holds, 30));
            // Often the reason.
            if prop_true(node, "disabled")
                && let Some(why) = n.attr("title").map(normalize)
                && !why.is_empty()
                && why != name
            {
                text.push_str(&format!(" title:{}", quote(&clip(&why, MAX_NAME))));
            }
        }
        if modal {
            text.push_str(" modal");
        }
        if off {
            text.push_str(" inert");
        }
        match covered {
            // Of no use, whatever is over it.
            _ if inert(node) => {}
            Some(Some(by)) if by != r => text.push_str(&format!(" covered-by:{by}")),
            Some(None) => text.push_str(" covered"),
            _ => {}
        }
        // A scroll container: where it is scrolled to, of how much.
        if let Some([x, y, w, h]) = dom.and_then(|d| frame.dom[d].layout.as_ref()?.scroll)
            && let Some(l) = dom.and_then(|d| frame.dom[d].layout.as_ref())
        {
            if w > l.bounds.w + 0.5 && x > 0.0 {
                text.push_str(&format!(
                    " scroll:{},{}/{},{}",
                    x.round(),
                    y.round(),
                    w.round(),
                    h.round()
                ));
            } else if h > l.bounds.h + 0.5 {
                text.push_str(&format!(" scroll:{}/{}", y.round(), h.round()));
            }
        }
        let kind = if CONTAINER.contains(&role) {
            LineKind::Container
        } else {
            LineKind::Element
        };
        let mut l = self.line(r, ctx, kind, label, text, None);
        l.off = off;
        self.push(ctx, l, in_view);
        true
    }

    /// ` 4 of 5`: which one a radio button is, where others have the same name (stars).
    fn which(&mut self, f: usize, d: usize, name: &str) -> String {
        let page = self.page;
        let frame = &page.frames[f];
        let count = |a| frame.dom[d].attr(a)?.trim().parse::<u32>().ok();
        let (Some(at), Some(of)) = (count("aria-posinset"), count("aria-setsize")) else {
            return String::new();
        };
        let alike = self.alike.entry(f).or_insert_with(|| {
            let (mut seen, mut twice) = (HashSet::new(), HashSet::new());
            for n in frame.ax.iter().filter(|n| role_of(n) == "radio") {
                let name = name_of(n);
                if !seen.insert(name.clone()) {
                    twice.insert(name);
                }
            }
            twice
        });
        if alike.contains(name) {
            format!(" {at} of {of}")
        } else {
            String::new()
        }
    }

    /// The page's word for the active one of several, when `d` is it.
    fn chosen(&mut self, f: usize, d: usize) -> Option<&'static str> {
        let page = self.page;
        self.chosen
            .entry(f)
            .or_insert_with(|| crate::hints::chosen(&page.frames[f]))
            .get(&d)
            .copied()
    }

    fn covering_ref(&mut self, f: usize, top: usize) -> Option<String> {
        let page = self.page;
        let frame = &page.frames[f];
        let mut i = Some(top);
        let mut guard = 0;
        while let Some(d) = i {
            guard += 1;
            if guard > 128 {
                break;
            }
            let b = frame.dom[d].backend_id;
            if let Some(&ax) = frame.ax_by_backend.get(&b) {
                let n = &frame.ax[ax];
                let role = role_of(n);
                if !ignored(n) && takes_ref(&role) {
                    let sig = Signature {
                        role,
                        name: name_of(n),
                    };
                    let key = page.key(f, b);
                    return self.table.as_deref_mut().map(|t| {
                        ref_name(
                            t.get(&key)
                                .unwrap_or_else(|| t.ref_for_owned(&key, Some(sig))),
                        )
                    });
                }
            }
            i = frame.dom[d].parent;
        }
        None
    }

    fn frame_marker(
        &mut self,
        f: usize,
        node: &AxNode,
        key: Option<&NodeKey>,
        ctx: &Ctx,
        in_view: bool,
        guard: u32,
    ) {
        let page = self.page;
        let Some(key) = key else { return };
        let child = page.child_frame(f, key.backend_id);
        let (origin, third, state) = match child {
            Some(c) => (
                page.frames[c].origin.clone(),
                page.frames[c].third_party,
                page.frames[c].state,
            ),
            None => (String::from("about:blank"), false, FrameState::Loading),
        };
        let sig = Signature {
            role: "Iframe".into(),
            name: name_of(node),
        };
        let r = self.reference(key, sig);
        if self.table.is_some() {
            let mut text = format!("== frame {r} {origin}");
            if third {
                text.push_str(" third-party");
            }
            if state != FrameState::Loaded {
                text.push_str(&format!(" state:{state}"));
            }
            if state == FrameState::Refused
                && let Some(c) = child
            {
                let url = page.frames[c].url;
                text.push_str(&format!(" (its site forbids framing: open {url})"));
            }
            let fid = child
                .map(|c| page.frames[c].frame_id.clone())
                .unwrap_or_else(|| key_str(key));
            let l = self.line(
                format!("fo:{fid}"),
                ctx,
                LineKind::FrameOpen,
                "frame",
                text,
                None,
            );
            self.push(ctx, l, in_view);
            if let Some(c) = child
                && let Some(root) = page.frames[c].ax_root
            {
                let inner = Ctx {
                    depth: ctx.depth + 1,
                    suppress_text: false,
                    in_label: false,
                    in_modal: ctx.in_modal,
                    behind: ctx.behind,
                    frame_behind: ctx.behind,
                    block: None,
                };
                self.walk(c, root, &inner, guard + 1);
            }
            let l = self.line(
                format!("fc:{fid}"),
                ctx,
                LineKind::FrameClose,
                "frame",
                "== /frame".into(),
                None,
            );
            self.push(ctx, l, in_view);
        } else if let Some(c) = child
            && let Some(root) = page.frames[c].ax_root
        {
            let inner = Ctx {
                depth: ctx.depth + 1,
                suppress_text: false,
                in_label: false,
                in_modal: ctx.in_modal,
                behind: ctx.behind,
                frame_behind: ctx.behind,
                block: None,
            };
            self.walk(c, root, &inner, guard + 1);
        }
    }
}

fn key_str(k: &NodeKey) -> String {
    format!("{}:{}:{}", k.frame_id, k.nav, k.backend_id)
}

fn role_label(role: &str) -> &str {
    match role {
        "DisclosureTriangle" => "disclosure",
        "ColorWell" => "color",
        "Date" => "date",
        "DateTime" => "datetime",
        "InputTime" => "time",
        "splitter" => "separator",
        r => r,
    }
}

/// ` range:0..500 step:10`: what a control takes, where the page states it as numbers or dates.
fn limits(n: &crate::page::DomNode, role: &str) -> String {
    let number = matches!(role, "slider" | "spinbutton" | "splitter");
    if !number && !matches!(role, "Date" | "DateTime" | "InputTime") {
        return String::new();
    }
    let said = |names: &[&str]| {
        let v = names.iter().find_map(|a| n.attr(a))?.trim();
        let own = if number {
            v.parse::<f64>().is_ok_and(f64::is_finite)
        } else {
            v.bytes()
                .all(|b| b.is_ascii_digit() || b"-:TW.".contains(&b))
        };
        (own && !v.is_empty() && v.len() <= 20).then_some(v)
    };
    let native = |v| (n.name == "input" && role == "slider").then_some(v);
    let min = said(&["aria-valuemin", "min"]).or(native("0"));
    let max = said(&["aria-valuemax", "max"]).or(native("100"));
    let mut out = String::new();
    if min.is_some() || max.is_some() {
        out = format!(" range:{}..{}", min.unwrap_or(""), max.unwrap_or(""));
    }
    if number && let Some(step) = said(&["step"]).filter(|s| *s != "1") {
        out.push_str(&format!(" step:{step}"));
    }
    out
}

fn name_prefix(n: &crate::page::DomNode, name: &str) -> &'static str {
    let labelled = n.attr("aria-label").is_some() || n.attr("aria-labelledby").is_some();
    if labelled {
        return "";
    }
    if n.attr("placeholder").is_some_and(|p| normalize(p) == name) {
        "ph:"
    } else if n.attr("title").is_some_and(|t| normalize(t) == name) {
        "title:"
    } else if n.attr("alt").is_some_and(|t| normalize(t) == name) {
        "alt:"
    } else {
        ""
    }
}

fn displayed_value(node: &AxNode, role: &str, name: &str) -> Option<String> {
    if matches!(role, "checkbox" | "radio" | "switch" | "link") {
        return None;
    }
    let v = normalize(&node.value.as_ref()?.as_text()?);
    // What is written in a field is read, not only recognised.
    let most = if role == "textbox" {
        MAX_WRITTEN
    } else {
        MAX_NAME
    };
    (!v.is_empty() && v != name).then(|| clip(&v, most))
}

// Index only fields that describe the control. Ref IDs, overlay owners and
// scroll coordinates in the rendered line are engine metadata.
pub(crate) fn search_text(node: &AxNode, role: &str, name: &str) -> String {
    let mut out = format!("{role} {name}");
    if let Some(value) = displayed_value(node, role, name) {
        out.push(' ');
        out.push_str(&value);
    }
    if role.contains("dialog") && prop_true(node, "modal") {
        out.push_str(" modal");
    }
    for state in states(node) {
        if role != "combobox" || state != "collapsed" {
            out.push(' ');
            out.push_str(state);
        }
    }
    out.to_lowercase()
}

fn states(n: &AxNode) -> Vec<&'static str> {
    let mut out = Vec::new();
    match prop(n, "checked") {
        Some(serde_json::Value::String(s)) if s == "true" => out.push("checked"),
        Some(serde_json::Value::String(s)) if s == "mixed" => out.push("mixed"),
        Some(serde_json::Value::Bool(true)) => out.push("checked"),
        _ => {}
    }
    if prop_true(n, "disabled") {
        out.push("disabled");
    }
    match prop(n, "expanded") {
        Some(serde_json::Value::Bool(true)) => out.push("expanded"),
        Some(serde_json::Value::Bool(false)) => out.push("collapsed"),
        _ => {}
    }
    match prop(n, "pressed").and_then(serde_json::Value::as_str) {
        Some("true") => out.push("pressed"),
        Some("false") => out.push("unpressed"),
        Some("mixed") => out.push("mixed"),
        _ => {}
    }
    if prop_true(n, "readonly") {
        out.push("readonly");
    }
    if prop_true(n, "selected") {
        out.push("selected");
    }
    if prop_true(n, "required") {
        out.push("required");
    }
    match prop(n, "invalid") {
        Some(serde_json::Value::String(s)) if s != "false" => out.push("invalid"),
        _ => {}
    }
    if prop_true(n, "focused") {
        out.push("focused");
    }
    out
}

/// Names the options that the line of the list at `at` leaves out.
pub(crate) fn open_list(page: &Page, lines: &mut [Line], at: (usize, usize)) {
    let frame = &page.frames[at.0];
    let node = &frame.ax[at.1];
    let Some(line) = lines.iter_mut().find(|l| l.at == Some(at)) else {
        return;
    };
    if role_of(node) == "combobox" {
        let names = options(frame, node);
        let (short, whole) = (OPTIONS.of(&names, 40), OPENED.of(&names, 80));
        line.text = line.text.replacen(&short, &whole, 1);
    }
}

fn options(frame: &crate::page::FramePage, node: &AxNode) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack: Vec<&str> = node.child_ids.iter().rev().map(String::as_str).collect();
    let mut guard = 0;
    while let Some(id) = stack.pop() {
        guard += 1;
        if guard > 2000 {
            break;
        }
        let Some(&i) = frame.ax_by_id.get(id) else {
            continue;
        };
        let n = &frame.ax[i];
        if role_of(n) == "option" {
            let name = name_of(n);
            if !name.is_empty() {
                out.push(name);
            }
            continue;
        }
        stack.extend(n.child_ids.iter().rev().map(String::as_str));
    }
    out
}

/// Whether a region of the page (navigation, main, footer, …) is below `children`.
fn holds_region(frame: &crate::page::FramePage, children: &[usize]) -> bool {
    let mut open: Vec<(usize, u32)> = children.iter().map(|&c| (c, 0)).collect();
    let mut left = 2000;
    while let Some((c, depth)) = open.pop() {
        let n = &frame.ax[c];
        if ["main", "navigation", "banner", "contentinfo"].contains(&role_of(n).as_str()) {
            return true;
        }
        left -= 1;
        if left == 0 {
            // Larger than any column or drop zone.
            return true;
        }
        if depth < 32 {
            let kids = n.child_ids.iter();
            let kids = kids.filter_map(|k| frame.ax_by_id.get(k.as_str()));
            open.extend(kids.map(|&k| (k, depth + 1)));
        }
    }
    false
}

/// Whether `idx` is a checkbox, a radio button or a file field with a visible label.
fn through_label(frame: &crate::page::FramePage, idx: usize) -> bool {
    let node = &frame.dom[idx];
    node.name == "input"
        && node.attr("type").is_some_and(|t| {
            ["checkbox", "radio", "file"]
                .iter()
                .any(|k| t.eq_ignore_ascii_case(k))
        })
        && label_of(frame, idx).is_some_and(|l| {
            frame.dom[l].layout.is_some() && visibility(frame, l) == Visibility::Visible
        })
}

/// How an element without an action of its own takes clicks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Takes {
    /// Not, or something else is to be clicked instead.
    Nothing,
    /// As one thing: a line with its text.
    Whole,
    /// Around content of its own: a line, and the content below it.
    Around,
}

/// What is inside an element that may take clicks.
#[derive(Default)]
struct Inside {
    /// Something that takes clicks itself.
    controls: bool,
    /// Text a person sees that belongs to none of these.
    text: bool,
    heading: bool,
    /// Items of a list or rows.
    items: usize,
    /// Landmarks and frames.
    region: bool,
}

/// Whether `d` is only transparent, in a box that a person sees: component libraries lay the
/// field of a list that opens over the value they show.
fn in_a_box(frame: &crate::page::FramePage, d: usize) -> bool {
    let n = &frame.dom[d];
    let clear = n
        .layout
        .as_ref()
        .is_some_and(|l| l.opacity <= 0.01 && l.visibility == "visible" && l.bounds.area() >= 1.0);
    if !clear || n.attr("role") != Some("combobox") {
        return false;
    }
    // The nearest element around it that has a size.
    let around = std::iter::successors(n.parent, |&p| frame.dom[p].parent)
        .take(4)
        .take_while(|&p| {
            let l = frame.dom[p].layout.as_ref();
            l.is_none_or(|l| l.opacity > 0.01)
        })
        .find(|&p| {
            let l = frame.dom[p].layout.as_ref();
            l.is_some_and(|l| l.bounds.area() >= 1.0)
        });
    around.is_some_and(|p| visibility(frame, p) == Visibility::Visible)
}

/// Lists and tables: a hand cursor on one is meant for its items.
fn is_list(node: &crate::page::DomNode<'_>) -> bool {
    matches!(
        node.name.as_str(),
        "ul" | "ol" | "table" | "thead" | "tbody" | "tfoot"
    )
}

/// Whether the hand cursor starts at `d`: a person sees that it can be clicked.
fn hand_starts(frame: &crate::page::FramePage, d: usize) -> bool {
    let hand = |d: usize| {
        let layout = frame.dom[d].layout.as_ref();
        layout.map(|l| l.cursor == "pointer")
    };
    if hand(d) != Some(true) {
        return false;
    }
    let mut up = frame.dom[d].parent;
    while let Some(p) = up {
        match hand(p) {
            Some(false) => return true,
            Some(true) if !is_list(&frame.dom[p]) => return false,
            // No box of its own, or a list: what is around it decides.
            _ => up = frame.dom[p].parent,
        }
    }
    true
}

/// Whether a person reaches `d` with the Tab key to use it: not to scroll it, and not to have a
/// paragraph read aloud, as consent banners do.
fn takes_focus(n: &crate::page::DomNode) -> bool {
    let prose = matches!(
        n.name.as_str(),
        "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6"
    );
    !prose
        && n.attr("tabindex")
            .and_then(|t| t.trim().parse::<i32>().ok())
            .is_some_and(|t| t >= 0)
        && n.layout.as_ref().is_some_and(|l| !l.scrolls)
}

/// Whether a person can drag `n`.
fn dragged(n: &crate::page::DomNode) -> bool {
    n.attr("draggable")
        .is_some_and(|v| v.eq_ignore_ascii_case("true"))
        || n.layout.as_ref().is_some_and(|l| l.cursor == "grab")
        || resizes(n)
}

/// The edge between two parts that a person moves: the cursor over it says so.
fn resizes(n: &crate::page::DomNode) -> bool {
    let cursor = n.layout.as_ref().map_or("", |l| l.cursor);
    matches!(
        cursor,
        "col-resize" | "row-resize" | "ew-resize" | "ns-resize"
    )
}

/// The word of the line for an element that takes clicks or a drag and has no role for it.
fn word_of(frame: &crate::page::FramePage, dom: Option<usize>) -> &'static str {
    if dom.is_some_and(|d| frame.editors.line(d)) {
        "line"
    } else if dom.is_some_and(|d| resizes(&frame.dom[d])) {
        "splitter"
    } else {
        "clickable"
    }
}

/// Whether `d` takes clicks, the focus or a drag itself, and whether a person sees that it
/// starts there (the hand cursor, something to drag).
fn signals(frame: &crate::page::FramePage, role: &str, d: usize) -> (bool, bool) {
    let n = &frame.dom[d];
    if !GENERIC.contains(&role)
        || n.node_type != 1
        || matches!(n.name.as_str(), "body" | "html" | "label")
    {
        return (false, false);
    }
    // The cursor is inherited: what is in a card to drag is no card.
    let drag = dragged(n)
        && !n
            .parent
            .is_some_and(|p| dragged(&frame.dom[p]) && n.attr("draggable").is_none());
    (
        n.clickable || drag || takes_focus(n),
        drag || (!is_list(n) && hand_starts(frame, d)),
    )
}

fn takes_clicks(
    frame: &crate::page::FramePage,
    role: &str,
    name: &str,
    dom: Option<usize>,
    children: &[usize],
    ctx: &Ctx,
) -> Takes {
    let Some(d) = dom.filter(|_| !ctx.suppress_text) else {
        return Takes::Nothing;
    };
    let (listens, hand) = signals(frame, role, d);
    let written = frame.editors.line(d);
    // In a label, the hand is for its control.
    let (listens, hand) = (listens || written, hand && !ctx.in_label || written);
    if !listens && !hand {
        return Takes::Nothing;
    }
    let mut inside = Inside::default();
    look_inside(frame, children, 0, &mut inside);
    if inside.region {
        return Takes::Nothing;
    }
    let text = descendant_text(frame, children);
    let short = text.chars().count() <= MAX_NAME && name.chars().count() <= MAX_NAME;
    let one = !inside.controls && inside.items < 2 && short;
    // A hand on something without a name, beside what has one, tells an agent nothing.
    if one && !listens && text.is_empty() && name.is_empty() && !resizes(&frame.dom[d]) {
        return Takes::Nothing;
    }
    if one {
        return if inside.heading || role == "heading" {
            Takes::Around
        } else {
            Takes::Whole
        };
    }
    // A wrapper that listens for what is in it (delegation) shows no hand; one that shows only
    // controls adds nothing to them.
    if hand && inside.text {
        Takes::Around
    } else {
        Takes::Nothing
    }
}

fn look_inside(frame: &crate::page::FramePage, children: &[usize], depth: u32, out: &mut Inside) {
    for &c in children {
        // Enough to decide.
        if out.region || (out.controls && out.text) {
            return;
        }
        let n = &frame.ax[c];
        let role = role_of(n);
        let r = role.as_str();
        let kids: Vec<usize> = n
            .child_ids
            .iter()
            .filter_map(|k| frame.ax_by_id.get(k.as_str()).copied())
            .collect();
        let dom = n
            .backend_dom_node_id
            .and_then(|b| frame.by_backend.get(&b).copied());
        if !ignored(n) {
            if takes_ref(r) {
                out.controls = true;
                continue;
            }
            out.region |= LANDMARK.contains(&r) || r == "Iframe" || depth > 16;
            out.heading |= r == "heading";
            out.items += usize::from(matches!(r, "listitem" | "row"));
            out.text |= r == "StaticText"
                && dom.is_none_or(|d| visibility(frame, d) == Visibility::Visible);
        }
        if let Some(d) = dom
            && signals(frame, r, d) != (false, false)
            && frame.dom[d].layout.is_some()
        {
            out.controls = true;
            continue;
        }
        if depth <= 16 {
            look_inside(frame, &kids, depth + 1, out);
        }
    }
}

/// The smaller side from which on a picture without a name is content, in CSS pixels: smaller
/// ones are mostly icons and spacers.
const PICTURE: f64 = 64.0;

/// Whether a line of this role is for something to see or hear, not to act on.
pub(crate) fn is_media(role: &str) -> bool {
    matches!(role, "image" | "canvas" | "video" | "audio")
}

/// Whether an open layer has the page to itself, and the node is not in it.
fn behind(n: &AxNode) -> bool {
    n.ignored_reasons.iter().any(|r| {
        matches!(
            r.name.as_str(),
            "activeModalDialog" | "activeAriaModalDialog"
        )
    })
}

/// Whether the node is `inert`: shown, and of no use.
fn inert(n: &AxNode) -> bool {
    n.ignored_reasons.iter().any(|r| r.name == "inertElement")
}

/// Whether the node is ignored for what it is itself. What cannot be used now is on the page
/// all the same.
pub(crate) fn ignored(n: &AxNode) -> bool {
    let own = |name: &str| {
        !matches!(
            name,
            "activeModalDialog" | "activeAriaModalDialog" | "inertElement"
        )
    };
    n.ignored && (n.ignored_reasons.is_empty() || n.ignored_reasons.iter().any(|r| own(&r.name)))
}

fn not_rendered(n: &AxNode) -> bool {
    n.ignored_reasons.iter().any(|r| r.name == "notRendered")
}

/// What a person sees or hears here that is no text: a picture, `canvas`, video or audio.
/// Decoration (`alt=""`) has no line, nor has what stands beside its text in one element.
fn media(
    frame: &crate::page::FramePage,
    role: &str,
    name: &str,
    node: &AxNode,
    dom: Option<usize>,
    children: &[usize],
) -> Option<&'static str> {
    let d = dom?;
    let n = &frame.dom[d];
    let word = match n.name.as_str() {
        "video" => "video",
        "audio" => "audio",
        "canvas" => "canvas",
        _ if role == "image" && !ignored(node) => "image",
        _ => return None,
    };
    let bounds = n.layout.as_ref()?.bounds;
    if n.attr("aria-hidden") == Some("true") || !text_below(frame, children, Read::Shown).is_empty()
    {
        return None;
    }
    // A drawing in the page without a name is mostly a logo or an ornament.
    let large = bounds.w.min(bounds.h) >= PICTURE && n.name != "svg";
    (!name.is_empty() || large || word == "audio").then_some(word)
}

/// The name of a picture or player. Players and canvases have no role that takes a name, but
/// pages label them all the same.
fn media_name(frame: &crate::page::FramePage, dom: Option<usize>, name: String) -> String {
    let label = dom.and_then(|d| frame.dom[d].attr("aria-label"));
    match label.map(normalize) {
        Some(label) if name.is_empty() => label,
        _ => name,
    }
}

/// The languages of the captions and subtitles that a player names, at most six.
fn captions<'n>(frame: &'n crate::page::FramePage, d: usize) -> Vec<&'n str> {
    let mut out = Vec::new();
    for n in frame.dom.iter().skip(d + 1).take(24) {
        if n.parent.is_none_or(|p| p < d) || out.len() == 6 {
            break;
        }
        let kind = n.attr("kind").unwrap_or("subtitles");
        if n.name != "track" || !matches!(kind, "captions" | "subtitles") {
            continue;
        }
        let language = n.attr("srclang").unwrap_or_default();
        let clean = |b: u8| b.is_ascii_alphanumeric() || b == b'-';
        let known = (1..=12).contains(&language.len()) && language.bytes().all(clean);
        let language = if known { language } else { "yes" };
        if !out.contains(&language) {
            out.push(language);
        }
    }
    out
}

/// `~~text~~` when a line goes through it.
fn strike(frame: &crate::page::FramePage, dom: Option<usize>, text: String) -> String {
    if dom.is_some_and(|d| frame.dom[d].struck) {
        format!("~~{text}~~")
    } else {
        text
    }
}

/// A name with `~~` around the parts a line goes through.
fn strike_in(frame: &crate::page::FramePage, children: &[usize], mut name: String) -> String {
    if !frame.struck {
        return name;
    }
    let mut from = 0;
    let mut open: Vec<(usize, u32)> = children.iter().rev().map(|&c| (c, 0)).collect();
    while let Some((c, depth)) = open.pop() {
        let n = &frame.ax[c];
        if role_of(n) == "StaticText" {
            let struck = n
                .backend_dom_node_id
                .and_then(|b| frame.by_backend.get(&b))
                .is_some_and(|&d| frame.dom[d].struck);
            let text = name_of(n);
            if struck
                && !text.is_empty()
                && let Some(at) = name.get(from..).and_then(|rest| rest.find(&text))
            {
                let at = from + at;
                name.replace_range(at..at + text.len(), &format!("~~{text}~~"));
                from = at + text.len() + 4;
            }
        } else if depth < 8 {
            let kids = n.child_ids.iter().rev();
            let kids = kids.filter_map(|k| frame.ax_by_id.get(k.as_str()));
            open.extend(kids.map(|&k| (k, depth + 1)));
        }
    }
    name
}

/// What the markup says about the control of `node`, which has no name.
pub(crate) fn hint_at(frame: &crate::page::FramePage, node: &AxNode, role: &str) -> Option<String> {
    let backend = node.backend_dom_node_id?;
    let dom = *frame.by_backend.get(&backend)?;
    let single = !CONTAINER.contains(&role);
    single.then(|| crate::hints::hint(frame, dom)).flatten()
}

/// What opens a tree item by itself: an element without text that listens for clicks.
fn arrow_of(frame: &crate::page::FramePage, children: &[usize]) -> Option<usize> {
    children.iter().copied().find(|&c| {
        let n = &frame.ax[c];
        let dom = n
            .backend_dom_node_id
            .and_then(|b| frame.by_backend.get(&b).copied());
        let drawn =
            |d: usize| frame.dom[d].clickable && visibility(frame, d) == Visibility::Visible;
        GENERIC.contains(&role_of(n).as_str())
            && dom.is_some_and(drawn)
            && descendant_text(frame, &[c]).is_empty()
    })
}

/// The outermost controls and groups of controls below `children`, the content of a control
/// named `name`. A control with the same name as the one around it is left out: one line and
/// one ref do for a button in a link.
fn held(frame: &crate::page::FramePage, outer: &str, name: &str, children: &[usize]) -> Vec<usize> {
    // The text of a group is part of other names.
    let grouped = outer == "treeitem" || outer.starts_with("menuitem");
    let mut out = Vec::new();
    let mut open: Vec<usize> = children.iter().rev().copied().collect();
    while let Some(c) = open.pop() {
        let n = &frame.ax[c];
        let role = role_of(n);
        let group = role == "group" && grouped || CONTAINER.contains(&role.as_str());
        if !ignored(n) && (group || LEAF.contains(&role.as_str())) {
            // What can be ticked has a state of its own.
            let ticked = matches!(role.as_str(), "checkbox" | "radio" | "switch");
            let same = !group && !ticked && name_of(n) == name && !name.is_empty();
            if !same {
                out.push(c);
            }
            continue;
        }
        let kids = n.child_ids.iter().rev();
        open.extend(kids.filter_map(|k| frame.ax_by_id.get(k.as_str()).copied()));
    }
    out
}

/// The name an author gave a card; its text follows below.
fn name_of_card(frame: &crate::page::FramePage, dom: Option<usize>) -> String {
    dom.and_then(|d| frame.dom[d].attr("aria-label"))
        .map(normalize)
        .unwrap_or_default()
}

/// Whether a person sees none of the text in `children`, or, without text, not `dom` itself.
fn unseen(frame: &crate::page::FramePage, dom: Option<usize>, children: &[usize]) -> bool {
    let mut text = false;
    let mut open = children.to_vec();
    while let Some(c) = open.pop() {
        let n = &frame.ax[c];
        if role_of(n) == "StaticText" {
            let shown = n
                .backend_dom_node_id
                .and_then(|b| frame.by_backend.get(&b))
                .is_none_or(|&d| visibility(frame, d) == Visibility::Visible);
            if shown {
                return false;
            }
            text = true;
        }
        let kids = n.child_ids.iter();
        open.extend(kids.filter_map(|k| frame.ax_by_id.get(k.as_str()).copied()));
    }
    text || dom.is_some_and(|d| visibility(frame, d) == Visibility::Hidden)
}

/// Whether hidden text could tell or ask something: a mark for the clipboard has no words.
fn tells(text: &str) -> bool {
    text.chars().any(char::is_alphanumeric)
}

/// Roles that hold what belongs together: one entry of a table or a list.
const ENTRY: [&str; 4] = ["row", "listitem", "article", "treeitem"];
/// Most characters of an entry's text that `find` reads.
const MAX_ENTRY: usize = 300;

/// The nearest table row, list item or article around the node at `ax`.
pub(crate) fn entry_around(frame: &crate::page::FramePage, ax: usize) -> Option<usize> {
    let mut at = ax;
    for _ in 0..64 {
        let parent = frame.ax[at].parent_id.as_deref()?;
        at = *frame.ax_by_id.get(parent)?;
        if ENTRY.contains(&role_of(&frame.ax[at]).as_str()) {
            return Some(at);
        }
    }
    None
}

/// The name of the nearest labelled group (a fieldset with a legend) around the node at `ax`.
pub(crate) fn group_around(frame: &crate::page::FramePage, ax: usize) -> Option<String> {
    let mut at = ax;
    for _ in 0..64 {
        let parent = frame.ax[at].parent_id.as_deref()?;
        at = *frame.ax_by_id.get(parent)?;
        let n = &frame.ax[at];
        if matches!(role_of(n).as_str(), "group" | "radiogroup") {
            let name = normalize(&name_of(n));
            if !name.is_empty() {
                return Some(crate::quote::clip(&name, MAX_ENTRY));
            }
        }
    }
    None
}

/// The text a person sees in the entry at `ax`, without its buttons and the options of its
/// fields, which every entry repeats.
pub(crate) fn entry_text(frame: &crate::page::FramePage, ax: usize) -> String {
    let mut out = String::new();
    let mut open = vec![ax];
    while let Some(i) = open.pop() {
        let n = &frame.ax[i];
        let role = role_of(n);
        if role == "StaticText" {
            let shown = n
                .backend_dom_node_id
                .and_then(|b| frame.by_backend.get(&b))
                .is_none_or(|&d| visibility(frame, d) == Visibility::Visible);
            if shown {
                if !out.is_empty() && !prop_true(n, RUNS_ON) {
                    out.push(' ');
                }
                out.push_str(&name_of(n));
                if out.len() > 4 * MAX_ENTRY {
                    break;
                }
            }
        } else if !matches!(role.as_str(), "button" | "combobox" | "listbox") {
            let kids = n.child_ids.iter().rev();
            open.extend(kids.filter_map(|k| frame.ax_by_id.get(k.as_str()).copied()));
        }
    }
    crate::quote::clip(&normalize(&out), MAX_ENTRY)
}

fn descendant_text(frame: &crate::page::FramePage, children: &[usize]) -> String {
    text_below(frame, children, Read::Text)
}

/// What a clickable element is called without a name of its own: the text and the names of the
/// pictures that a person sees in it, else, for an icon, the text for screen readers.
fn content_name(frame: &crate::page::FramePage, children: &[usize]) -> String {
    let seen = text_below(frame, children, Read::Seen);
    if seen.is_empty() {
        return descendant_text(frame, children);
    }
    seen
}

/// What [`text_below`] reads.
#[derive(Clone, Copy, PartialEq)]
enum Read {
    /// All text.
    Text,
    /// Text without what is not rendered (the `<title>` of a shape).
    Shown,
    /// Text and the names of pictures, each where a person sees it.
    Seen,
}

fn text_below(frame: &crate::page::FramePage, children: &[usize], read: Read) -> String {
    let mut out = String::new();
    let generated = |out: &mut String, n: &AxNode, side: &str| {
        if let Some(t) = prop(n, side).and_then(|v| v.as_str()) {
            out.push(' ');
            out.push_str(t);
        }
    };
    let picture = |n: &AxNode| {
        read == Read::Seen && role_of(n) == "image" && !ignored(n) && !name_of(n).is_empty()
    };
    let seen = |n: &AxNode| {
        n.backend_dom_node_id
            .and_then(|b| frame.by_backend.get(&b))
            .is_none_or(|&d| visibility(frame, d) == Visibility::Visible)
    };
    // The nodes to read. One with `true` was read: what a stylesheet puts after it is next.
    let start = children.iter().rev();
    let mut open: Vec<(usize, u32, bool)> = start.map(|&c| (c, 0, false)).collect();
    while let Some((c, depth, end)) = open.pop() {
        let n = &frame.ax[c];
        if end {
            generated(&mut out, n, GENERATED[1]);
        } else if role_of(n) == "StaticText" || picture(n) {
            if read == Read::Seen && !seen(n) {
                continue;
            }
            if !out.is_empty() && !prop_true(n, RUNS_ON) {
                out.push(' ');
            }
            out.push_str(&name_of(n));
            // Enough for the caller to see that it is too long, in any script.
            if out.len() > 4 * MAX_NAME {
                break;
            }
        } else if depth < 8 && !(read == Read::Shown && not_rendered(n)) {
            generated(&mut out, n, GENERATED[0]);
            open.push((c, depth, true));
            let kids = n.child_ids.iter().rev();
            let kids = kids.filter_map(|k| frame.ax_by_id.get(k.as_str()));
            open.extend(kids.map(|&k| (k, depth + 1, false)));
        }
    }
    normalize(&out)
}

#[cfg(test)]
impl Line {
    /// A blank line for tests.
    pub(crate) fn test_default() -> Self {
        Self {
            key: String::new(),
            depth: 0,
            kind: LineKind::Text,
            role: String::new(),
            priority: 5,
            text: String::new(),
            block: None,
            at: None,
            in_view: true,
            runs_on: false,
            landmark: None,
            chrome: false,
            behind: false,
            off: false,
            spare: false,
            cell: None,
        }
    }
}

#[test]
#[ignore = "requires local real-page capture from tests/corpus/SOURCES.md"]
fn mdn_content_budget() {
    let c =
        Capture::load("tests/corpus/real-mdn.capture.json.gz").unwrap_or_else(|e| panic!("{e}"));
    let page = Page::build(&c);
    let mut table = RefTable::default();
    table.reconcile(&collect(&page), page.nav, 0);
    let budget = Budget::o200k(4000);
    let lines = fit_lines(
        &build(&page, &mut table),
        &header(&c, &page, 1, budget, false, false),
        budget,
    );
    let (mut main, mut chrome) = (0, 0);
    for line in lines {
        if matches!(line.kind, LineKind::Landmark | LineKind::Omission) {
            continue;
        }
        let cost = budget.count(&line.render()) + 1;
        if !line.chrome {
            main += cost;
        } else if !line.in_view {
            chrome += cost;
        }
    }
    eprintln!("MDN: main {main}, offscreen navigation {chrome}");
    assert!(main >= 3224 && chrome <= 450);
}

#[test]
fn adjacent_text_matches_full_unicode_clipping() {
    let line = |text: &str| format!("text {}", quote(&clip(text, MAX_TEXT)));
    for prefix in ["a", "界", "👩", "\\", "\""] {
        for len in [2, MAX_TEXT - 2, MAX_TEXT - 1, MAX_TEXT, MAX_TEXT + 1] {
            for suffix in ["", "…", " …"] {
                let mut raw = clip(&format!("{}{suffix}", prefix.repeat(len)), MAX_TEXT);
                let mut actual = line(&raw);
                for part in [" next ", "مرحبا", "a\tb", "…", "last"] {
                    append_text(&mut actual, &line(part), false);
                    raw = clip(&format!("{raw} {}", clip(part, MAX_TEXT)), MAX_TEXT);
                    assert_eq!(actual, line(&raw));
                }
            }
        }
    }
}
