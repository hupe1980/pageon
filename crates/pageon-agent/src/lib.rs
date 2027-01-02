//! Token-budgeted views of web pages for LLM agents.
//!
//! `pageon-agent` turns a captured page state into the `ax` view: a compact outline of what
//! an agent can read and act on, cut to a token budget that names its tokenizer, with short
//! element refs (`e12`) that stay stable across steps and are never written into the page.
//! The AX view quotes page text to distinguish it from engine annotations.
//!
//! ```no_run
//! use pageon_agent::{Budget, Capture, Episode, Mode};
//!
//! let capture = Capture::load("page.capture.json.gz")?;
//! println!("{}", pageon_agent::ax(&capture, Budget::o200k(4000)));
//!
//! let mut episode = Episode::new(Budget::o200k(4000), Mode::Diff);
//! let first = episode.observe(&capture);
//! let target = episode.resolve("e3", &capture)?; // the element to act on
//! # let _ = (first, target);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! Under a budget, article headings come before navigation off screen, and each region says
//! what it left out.

pub mod ax;
pub mod browsergym;
pub mod budget;
mod caption;
pub mod capture;
pub mod diff;
mod editor;
mod hints;
mod o200k;
mod overlay;
pub mod page;
pub mod quote;
pub mod refs;
mod token_hash;
pub mod visibility;

pub use ax::takes_ref;
pub use browsergym::browsergym;
pub use budget::{Budget, Tokenizer, count_tokens, cut_head_tail};
pub use capture::{Capture, CaptureError};
pub use overlay::MAX_CHOICES;
pub use refs::RefError;

use ax::Line;
use page::Page;
use refs::{RefTable, parse_ref, ref_name};

/// How follow-up observations are sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Every observation is complete.
    Full,
    /// After the first step, only changes are sent (falls back to full when large).
    Diff,
}

/// How much of the page a view shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Detail {
    /// Everything: elements, structure and text.
    #[default]
    Full,
    /// Elements, landmarks, headings, alerts and status, frames and flags; no text runs
    /// (read them with a markdown or text view).
    Compact,
}

impl Detail {
    /// `full` or `compact`.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "full" => Some(Self::Full),
            "compact" => Some(Self::Compact),
            _ => None,
        }
    }

    /// Whether a line is shown at this level.
    fn shows(self, l: &Line) -> bool {
        self == Self::Full
            || !matches!(
                (l.kind, l.role.as_str()),
                (ax::LineKind::Text, "text")
                    | (ax::LineKind::DrawnText | ax::LineKind::HiddenText, _)
            )
    }
}

/// Share of the full observation above which a diff with changes in many places is replaced by
/// the full observation.
pub const DIFF_FALLBACK: f64 = 0.4;

/// A change in at most this many places of the page reads well however long it is: a feed that
/// grew, a page of a table. It is sent unless the full observation is shorter.
const FEW_PLACES: usize = 4;
/// Up to this many tokens the full observation costs little and shows everything at once.
const SMALL: usize = 300;

/// How many of the versions shown last a diff can be against.
const VERSIONS: usize = 4;

/// The stateless `ax` view of one capture (fresh refs `e1…` in document order).
pub fn ax(capture: &Capture, budget: Budget) -> String {
    let page = Page::build(capture);
    let mut table = RefTable::default();
    let lines = ax::reconciled(&page, &mut table, capture.meta.step);
    let header = ax::header(capture, &page, 1, budget, false, lines.is_empty());
    let fitted = ax::fit_lines(&lines, &header, budget);
    ax::render_lines(&header, &fitted)
}

/// Map nodes to their [`ax()`] refs so a stateless Markdown view can reuse them.
pub fn ref_map(capture: &Capture) -> Vec<(page::NodeKey, String)> {
    let page = Page::build(capture);
    let mut table = RefTable::default();
    let present = ax::collect(&page);
    table.reconcile(&present, page.nav, capture.meta.step);
    let _ = ax::build_collected(&page, &mut table, &present);
    present
        .into_iter()
        .filter_map(|(key, _)| table.get(&key).map(|r| (key, ref_name(r))))
        .collect()
}

/// Which elements [`Episode::read`] shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Filter {
    /// What is in the viewport.
    #[default]
    Visible,
    /// The interactive elements in the viewport.
    Interactive,
    /// The whole page.
    All,
}

/// Words a search ignores.
const STOP_WORDS: &[&str] = &[
    "the", "an", "of", "to", "in", "on", "for", "and", "or", "with", "at", "by", "is", "it",
    "this", "that",
];

/// Each accessibility node's level below the start (the frames' roots, or one node), frames
/// counting from their owner `<iframe>`; nodes outside a start's subtree are absent.
fn ax_levels(
    page: &Page,
    start: Option<(usize, usize)>,
) -> std::collections::HashMap<(usize, usize), u32> {
    let mut levels = std::collections::HashMap::new();
    let mut queue = std::collections::VecDeque::new();
    match start {
        Some(s) => queue.push_back((s, 0)),
        None => {
            if let Some(r) = page.frames.first().and_then(|f| f.ax_root) {
                queue.push_back(((0, r), 0));
            }
        }
    }
    while let Some(((f, i), level)) = queue.pop_front() {
        if levels.contains_key(&(f, i)) || levels.len() > 200_000 {
            continue;
        }
        levels.insert((f, i), level);
        let frame = &page.frames[f];
        let node = &frame.ax[i];
        // Ignored nodes (wrappers a reader never sees) add no level.
        let below = level + u32::from(!ax::ignored(node));
        for c in &node.child_ids {
            if let Some(&ci) = frame.ax_by_id.get(c.as_str()) {
                queue.push_back(((f, ci), below));
            }
        }
        // An <iframe>'s document continues below it.
        if let Some(b) = node.backend_dom_node_id
            && let Some(cf) = page.child_frame(f, b)
            && let Some(r) = page.frames[cf].ax_root
        {
            queue.push_back(((cf, r), below));
        }
    }
    levels
}

/// The element an action targets.
#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    /// The document in which this node was observed.
    pub document_generation: u32,
    /// Backend DOM node id.
    pub backend_node_id: i64,
    /// CDP frame id.
    pub frame_id: String,
    /// BrowserGym's `bid` attribute on the node, if present.
    pub bid: Option<String>,
}

/// An element with a ref, as [`Episode::elements`] lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct Element {
    /// Its ref (`e14`).
    pub reference: String,
    /// Its `ax` line (`button e14 "Pay now"`).
    pub line: String,
    /// The node it names.
    pub target: Target,
    /// Something to act on, not a picture or a player that is only seen.
    pub control: bool,
}

/// One task played once: owns the ref table and the last observation the agent saw.
#[derive(Debug)]
pub struct Episode {
    budget: Budget,
    mode: Mode,
    detail: Detail,
    table: RefTable,
    step: u32,
    version: u64,
    /// The versions the agent was shown last, the newest at the end.
    shown: Vec<(u64, Vec<Line>)>,
    pending: Vec<String>,
}

/// Why a heading-scoped search could not safely select a section.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SectionError {
    /// Invalid heading, query, limit or output budget.
    Invalid,
    /// No matching visible heading.
    Missing,
    /// Several visible headings have that name.
    Ambiguous,
}

/// A table row, list item or article, as `find` reads it.
struct Entry {
    /// Its text, in the list of contexts.
    context: usize,
    /// How well each word of the query matches it.
    hits: Vec<u8>,
}

/// A row of a table whose texts match a query, with the names of its columns.
struct Row {
    /// Its lines.
    lines: std::ops::Range<usize>,
    /// The first line of the row that names the columns.
    head: Option<usize>,
    /// How well each word matches.
    hits: Vec<u8>,
    /// Its own texts hold every word, without the names of the columns.
    own: bool,
}

/// The most of a row that `find` prints, in characters, without the ` …` after a cut.
const MAX_ROW_TEXT: usize = 998;

/// The row at the start of `lines`, as the view shows it.
fn row_line(lines: &[Line]) -> String {
    let cell = lines.first().and_then(|l| l.cell);
    let end = lines
        .iter()
        .position(|l| l.cell.map(|c| c.row) != cell.map(|c| c.row))
        .unwrap_or(lines.len());
    let text = ax::row_text(&lines[..end]);
    match text.char_indices().nth(MAX_ROW_TEXT) {
        // The cells that fit: a text is never cut in its quotes.
        Some(_) => {
            let mut fits = 1;
            while fits < end && ax::row_text(&lines[..=fits]).chars().count() <= MAX_ROW_TEXT {
                fits += 1;
            }
            format!("{} …", ax::row_text(&lines[..fits]))
        }
        None => text,
    }
}

/// The part of a long text that has `word`.
fn around(text: &str, word: &str) -> String {
    const MAX: usize = 240;
    let long = text.chars().count();
    if long <= MAX {
        return text.to_owned();
    }
    let lower = text.to_lowercase();
    let at = lower.find(word).map_or(0, |b| lower[..b].chars().count());
    let start = at.saturating_sub(MAX / 3).min(long - MAX);
    let part: String = text.chars().skip(start).take(MAX).collect();
    let end = if start + MAX < long { "…" } else { "" };
    format!("{}{part}{end}", if start > 0 { "…" } else { "" })
}

impl Episode {
    /// A new episode.
    pub fn new(budget: Budget, mode: Mode) -> Self {
        Self {
            budget,
            mode,
            detail: Detail::Full,
            table: RefTable::default(),
            step: 0,
            version: 0,
            shown: Vec::new(),
            pending: Vec::new(),
        }
    }

    /// The current observation version.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// Records an action just taken; its outcome line prefixes the next observation (several
    /// actions between two observations give several lines, in order).
    /// `error` is the failure text, if the action failed.
    pub fn note_action(&mut self, verb: &str, reference: &str, error: Option<&str>) {
        let line = match error {
            None => format!("ok {verb} {reference}"),
            Some(e) => format!("err {verb} {reference}: {e}"),
        };
        self.pending.push(line);
    }

    /// How much the next observations show; a change makes the next one complete.
    pub fn set_detail(&mut self, detail: Detail) {
        if detail != self.detail {
            self.detail = detail;
            self.shown.clear();
        }
    }

    /// The token budget of the next observations; a change makes the next one complete.
    pub fn set_budget(&mut self, budget: Budget) {
        if budget != self.budget {
            self.budget = budget;
            self.shown.clear();
        }
    }

    /// Change the delivery mode without recycling any issued ref.
    pub fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
        self.reset_view();
    }

    /// How much observations show.
    pub fn detail(&self) -> Detail {
        self.detail
    }

    /// Makes the next observation complete again (refs stay as they are): for an agent that
    /// lost track of the page.
    pub fn reset_view(&mut self) {
        self.shown.clear();
    }

    /// Records a ready-made outcome line (for example a tab action's outcome); it prefixes the
    /// next observation.
    pub fn note(&mut self, line: impl Into<String>) {
        self.pending.push(line.into());
    }

    /// Replaces the last line recorded and not shown yet: more is known about that action.
    pub fn note_again(&mut self, line: impl Into<String>) {
        if let Some(last) = self.pending.last_mut() {
            *last = line.into();
        }
    }

    /// Observes a capture: a full observation on the first step, after navigation, or in
    /// [`Mode::Full`]; otherwise a diff against what the agent last saw.
    pub fn observe(&mut self, capture: &Capture) -> String {
        let page = Page::build(capture);
        let detail = self.detail;
        let (mut lines, behind) = ax::folded(&page, &mut self.table, self.step);
        let blank = lines.is_empty();
        lines.retain(|l| detail.shows(l));
        if detail == Detail::Compact {
            ax::no_rows(&mut lines);
        }
        let prev_version = self.version;
        let head = |version: u64, budget: Budget, fallback: bool| {
            let mut h = ax::header(capture, &page, version, budget, fallback, blank);
            if detail == Detail::Compact {
                h.push_str(" detail:compact");
            }
            h
        };
        // Fit with a provisional header; versions have a fixed width impact negligible here.
        let probe = head(self.version + 1, self.budget, false);
        let fitted = ax::fit_lines(&lines, &probe, self.budget);
        let changed = self.shown.last().is_none_or(|(_, l)| *l != fitted);
        if changed {
            self.version += 1;
        }
        let pending = std::mem::take(&mut self.pending);
        let mut outcome = (!pending.is_empty()).then(|| {
            let mut lines = pending.join("\n");
            lines.push_str(&format!(" v{prev_version}→v{}", self.version));
            if self.table.refs_reset() {
                lines.push_str(" refs-reset");
            }
            lines
        });
        if outcome.is_none() && self.table.refs_reset() {
            outcome = Some("refs-reset".into());
        }
        let full = |fallback: bool| {
            let header = head(self.version, self.budget, fallback);
            ax::render_lines(&header, &fitted)
        };
        if self.table.refs_reset() {
            self.shown.clear();
        }
        // What a layer hid comes back when it closes: the page is then most like the one
        // before the layer.
        let change = (self.mode == Mode::Diff)
            .then(|| {
                let known = if changed { VERSIONS } else { 1 };
                let told = self.shown.iter().rev().take(known).map(|(v, old)| {
                    let ops = diff::diff(old, &fitted);
                    let text = diff::render((*v, self.version), &ops, old, &lines, &behind);
                    (text, diff::places(&fitted, &ops))
                });
                told.min_by_key(|(text, _)| text.len())
            })
            .flatten();
        let body = match change {
            Some((d, places)) => {
                let full_text = full(false);
                let size = self.budget.count(&full_text);
                let share = if places <= FEW_PLACES && size > SMALL {
                    1.0
                } else {
                    DIFF_FALLBACK
                };
                if (self.budget.count(&d) as f64) > share * size as f64 {
                    full(true)
                } else {
                    d
                }
            }
            None => full(false),
        };
        if changed || self.shown.is_empty() {
            if self.shown.len() == VERSIONS {
                self.shown.remove(0);
            }
            self.shown.push((self.version, fitted));
        }
        self.step += 1;
        match outcome {
            Some(o) => format!("{o}\n{body}"),
            None => body,
        }
    }

    /// The elements with refs on this capture, in document order, with their `ax` line: the
    /// same refs [`Episode::observe`] gives (refs are reconciled the same way, and the version
    /// does not change). For views of the same page, such as set-of-marks.
    pub fn elements(&mut self, capture: &Capture) -> Vec<Element> {
        let page = Page::build(capture);
        let mut lines = ax::reconciled(&page, &mut self.table, self.step);
        lines.retain(|l| !l.off);
        self.of_lines(lines)
    }

    /// The elements the page has turned off (`inert`): the view shows them without a ref, and an
    /// action on one by its name is told why it cannot be.
    pub fn elements_off(&mut self, capture: &Capture) -> Vec<Element> {
        let page = Page::build(capture);
        let mut lines = ax::reconciled(&page, &mut self.table, self.step);
        lines.retain(|l| l.off);
        for l in &mut lines {
            let role = l.text.split(' ').next().unwrap_or_default().len();
            l.text.insert_str(role, &format!(" {}", l.key));
        }
        self.of_lines(lines)
    }

    /// The elements behind an open layer, which the view leaves out: they keep their refs, and
    /// an action on one is told what to close.
    pub fn elements_behind(&mut self, capture: &Capture) -> Vec<Element> {
        let page = Page::build(capture);
        let lines = ax::behind_lines(&page, &mut self.table, self.step);
        self.of_lines(lines)
    }

    fn of_lines(&self, lines: Vec<ax::Line>) -> Vec<Element> {
        lines
            .into_iter()
            .filter(|l| matches!(l.kind, ax::LineKind::Element | ax::LineKind::Container))
            .filter_map(|l| {
                let target = self.key(&l.key)?;
                Some(Element {
                    control: !ax::is_media(&l.role),
                    reference: l.key,
                    line: l.text,
                    target,
                })
            })
            .collect()
    }

    /// The named places of the page that are no controls and so have no ref: roles and targets,
    /// in document order. Something can be dropped there.
    pub fn places(capture: &Capture, roles: &[&str]) -> Vec<(String, String, Target)> {
        let page = Page::build(capture);
        let text =
            |v: &Option<capture::AxValue>| Some(v.as_ref()?.value.as_ref()?.as_str()?.to_string());
        let mut found = Vec::new();
        for f in &page.frames {
            for n in f.ax.iter().filter(|n| !n.ignored) {
                let (Some(role), Some(name), Some(id)) =
                    (text(&n.role), text(&n.name), n.backend_dom_node_id)
                else {
                    continue;
                };
                if roles.contains(&role.as_str()) {
                    let target = Target {
                        document_generation: f.document_generation,
                        backend_node_id: id,
                        frame_id: f.frame_id.clone(),
                        bid: None,
                    };
                    found.push((role, name, target));
                }
            }
        }
        found
    }

    /// The complete `ax` view with this episode's refs (reconciled as [`Episode::observe`]
    /// does), without changing the version or the last view: the agent's next diff is
    /// unaffected. For other consumers of the same page, such as BrowserGym observations.
    pub fn full_view(&mut self, capture: &Capture) -> String {
        let page = Page::build(capture);
        let lines = ax::reconciled(&page, &mut self.table, self.step);
        let header = ax::header(
            capture,
            &page,
            self.version,
            self.budget,
            false,
            lines.is_empty(),
        );
        let fitted = ax::fit_lines(&lines, &header, self.budget);
        ax::render_lines(&header, &fitted)
    }

    /// A read of the page with this episode's refs (reconciled as [`Episode::observe`] does,
    /// without changing the version or the last view): the elements in the viewport
    /// ([`Filter::Visible`]), only its interactive ones, or the whole page; at most `depth`
    /// levels of the accessibility tree below the document or below `root` (a ref, whose
    /// subtree alone is read); fitted to `budget`. A `root` the episode does not know is an
    /// error.
    pub fn read(
        &mut self,
        capture: &Capture,
        filter: Filter,
        depth: u32,
        root: Option<&str>,
        budget: Budget,
    ) -> Result<String, RefError> {
        let page = Page::build(capture);
        let mut lines = ax::reconciled(&page, &mut self.table, self.step);
        let start = match root {
            Some(r) => {
                let key = self
                    .table
                    .lookup(parse_ref(r).ok_or(RefError::Unknown)?)?
                    .clone();
                let f = page
                    .frames
                    .iter()
                    .position(|fr| fr.frame_id == key.frame_id)
                    .ok_or(RefError::Unknown)?;
                let ax = page.frames[f]
                    .ax
                    .iter()
                    .position(|n| n.backend_dom_node_id == Some(key.backend_id))
                    .ok_or(RefError::Stale {
                        since_step: self.step,
                    })?;
                Some((f, ax))
            }
            None => None,
        };
        if let Some(at) = start {
            ax::open_list(&page, &mut lines, at);
        }
        let levels = ax_levels(&page, start);
        let regions = ax::regions(&lines);
        let blank = lines.is_empty();
        let kept: Vec<Line> = lines
            .into_iter()
            .filter(|l| {
                let Some(at) = l.at else {
                    return root.is_none() && l.key == ax::BEHIND_KEY;
                };
                let Some(&level) = levels.get(&at) else {
                    return false;
                };
                let shown = match filter {
                    Filter::Visible => l.in_view,
                    Filter::Interactive => {
                        l.in_view
                            && matches!(l.kind, ax::LineKind::Element | ax::LineKind::Container)
                            && !ax::is_media(&l.role)
                    }
                    Filter::All => true,
                };
                shown && level < depth.max(1)
            })
            .collect();
        let header = ax::header(capture, &page, self.version, budget, false, blank);
        let fitted = ax::fit_among(&kept, &regions, &header, budget);
        Ok(ax::render_lines(&header, &fitted))
    }

    /// Search roles, names, displayed values, states and nearby text. Elements named by
    /// every word rank first, then all-word matches that need the text around them (their row
    /// or list item, else the line before, and the heading), then
    /// direct hits, exact words, visibility and document order. Duplicate names keep their position and context.
    /// Text that has no ref is found when it holds every word itself. Matches of some words are
    /// listed only when nothing matches all.
    pub fn find(&mut self, capture: &Capture, query: &str, limit: usize) -> String {
        let page = Page::build(capture);
        let collected = ax::collect(&page);
        self.table.reconcile(&collected, page.nav, self.step);
        let lines = ax::build_collected(&page, &mut self.table, &collected);
        let mut out = self.rank_find(&page, &collected, &lines, query, limit, false);
        if let Some(l) = lines.iter().rfind(|l| l.key == ax::BEHIND_KEY) {
            out.push('\n');
            out.push_str(&l.text);
        }
        out
    }

    /// Find only within one visible, uniquely named top-document section.
    pub fn find_under(
        &mut self,
        capture: &Capture,
        query: &str,
        limit: usize,
        under: &str,
    ) -> Result<String, SectionError> {
        if !(1..=20).contains(&limit)
            || query.len() > 256
            || query.trim().is_empty()
            || under.len() > 256
            || under.trim().is_empty()
        {
            return Err(SectionError::Invalid);
        }
        let page = Page::build(capture);
        let collected = ax::collect(&page);
        self.table.reconcile(&collected, page.nav, self.step);
        let lines = ax::section(&page, &mut self.table, &collected, &quote::normalize(under))?;
        let mut out = self.rank_find(&page, &collected, &lines, query, limit, true);
        while self.budget.count(&out) > self.budget.max_tokens {
            let end = out.rfind('\n').ok_or(SectionError::Invalid)?;
            out.truncate(end);
            if out.starts_with("clipped=false") {
                out.replace_range(..13, "clipped=true");
            }
        }
        Ok(out)
    }

    fn rank_find(
        &self,
        page: &Page,
        collected: &[(page::NodeKey, refs::Signature)],
        lines: &[Line],
        query: &str,
        limit: usize,
        scoped: bool,
    ) -> String {
        let lower = query.to_lowercase();
        let mut words: Vec<_> = lower
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| {
                (w.chars().count() >= 2 || w.as_bytes().first().is_some_and(u8::is_ascii_digit))
                    && !STOP_WORDS.contains(w)
            })
            .collect();
        words.sort_unstable();
        words.dedup();
        let terms: Vec<_> = words
            .iter()
            .map(|&word| {
                let prefix = word.chars().count() >= 3 && word.chars().all(char::is_alphabetic);
                // Allow infixes in Thai, kana and Han runs without changing
                // whole-number matching or substring matching in Latin text.
                let substring = word
                    .chars()
                    .any(|c| matches!(c, 'ก'..='๛' | 'ぁ'..='ヿ' | '㐀'..='鿿' | '𠀀'..='𲎯'));
                (word, prefix, substring)
            })
            .collect();
        // Role and name of every element with a ref, from pageon's signatures (never parsed
        // back from page text).
        let sig: std::collections::HashMap<String, (&str, &str)> = collected
            .iter()
            .filter_map(|(k, s)| {
                let r = self.table.get(k)?;
                Some((ref_name(r), (s.role.as_str(), s.name.as_str())))
            })
            .collect();
        let captions: Vec<Option<String>> = lines.iter().map(caption::of).collect();
        let mut scored = Vec::new();

        // What stands around an element: its row or list item, else the line before it.
        let mut contexts: Vec<String> = Vec::new();
        let mut entries: std::collections::HashMap<(usize, usize), Option<Entry>> =
            std::collections::HashMap::new();
        let mut in_entry = vec![false; lines.len()];
        let mut context = None;
        let mut heading = None;
        let mut said = std::collections::HashMap::new();
        let mut context_of = vec![None; lines.len()];
        let mut groups: std::collections::HashMap<(&str, &str), Vec<usize>> =
            std::collections::HashMap::new();
        let mut all = 0;
        let mut named = 0;
        let mut hits = vec![0u8; terms.len()];
        let mut previous = hits.clone();
        let mut title = hits.clone();
        let mut inside = hits.clone();
        let mut holds = std::collections::HashMap::new();
        let classify = |text: &str, hits: &mut [u8]| {
            hits.fill(0);
            for token in text
                .split(|c: char| !c.is_alphanumeric())
                .filter(|w| !w.is_empty())
            {
                for (&(word, prefix, substring), hit) in terms.iter().zip(hits.iter_mut()) {
                    if token == word || (substring && token.contains(word)) {
                        *hit = 2;
                    } else if prefix && token.starts_with(word) {
                        *hit = (*hit).max(1);
                    }
                }
            }
        };
        // A text in a table says little without its row and the names of the columns.
        let mut rows: std::collections::HashMap<usize, Row> = std::collections::HashMap::new();
        let texts = |range: &[Line], hits: &mut Vec<u8>, best: &mut [u8]| {
            for l in range.iter().filter(|l| l.kind == ax::LineKind::Text) {
                let shown = l.text.split_once(' ').map_or("", |(_, q)| q);
                let text: String = serde_json::from_str(shown).unwrap_or_default();
                classify(&text.to_lowercase(), hits);
                for (b, &h) in best.iter_mut().zip(hits.iter()) {
                    *b = (*b).max(h);
                }
            }
        };
        let mut in_rows = std::collections::HashMap::new();
        let mut columns = (None, vec![0u8; terms.len()]);
        for (range, head) in ax::rows(lines) {
            in_rows.extend(range.clone().map(|i| (i, range.start)));
            let mut best = vec![0u8; terms.len()];
            texts(&lines[range.clone()], &mut hits, &mut best);
            if terms.is_empty() || best.iter().all(|&h| h == 0) {
                continue;
            }
            let own = best.iter().all(|&h| h > 0);
            if let Some(h) = head {
                if columns.0 != head {
                    let end = lines[h..]
                        .iter()
                        .position(|l| l.cell.map(|c| c.row) != lines[h].cell.map(|c| c.row))
                        .map_or(lines.len(), |n| h + n);
                    columns = (head, vec![0u8; terms.len()]);
                    texts(&lines[h..end], &mut hits, &mut columns.1);
                }
                for (b, &h) in best.iter_mut().zip(&columns.1) {
                    *b = (*b).max(h);
                }
            }
            if best.iter().all(|&h| h > 0) {
                let row = Row {
                    lines: range.clone(),
                    head,
                    hits: best,
                    own,
                };
                rows.insert(range.start, row);
            }
        }
        for (i, l) in lines.iter().enumerate() {
            if let Some(row) = rows.get(&i) {
                let exact = row.hits.iter().filter(|&&h| h == 2).count();
                let seen = lines[row.lines.clone()].iter().any(|l| l.in_view);
                scored.push(((true, true, false, terms.len(), exact, true), seen, i, l));
            }
            match l.kind {
                ax::LineKind::Text | ax::LineKind::DrawnText | ax::LineKind::Heading => {
                    let shown = l.text.split_once(' ').map_or("", |(_, q)| q);
                    let text: String = serde_json::from_str(shown).unwrap_or_default();
                    classify(&text.to_lowercase(), &mut previous);
                    if !terms.is_empty()
                        && !in_rows.contains_key(&i)
                        && previous.iter().all(|&h| h > 0)
                    {
                        let exact = previous.iter().filter(|&&h| h == 2).count();
                        let score = (true, true, false, terms.len(), exact, true);
                        scored.push((score, l.in_view, i, l));
                        said.insert(i, (contexts.len(), heading));
                    }
                    context = Some(contexts.len());
                    if l.kind == ax::LineKind::Heading {
                        title.copy_from_slice(&previous);
                        heading = context;
                    }
                    contexts.push(text);
                }
                ax::LineKind::Element | ax::LineKind::Container => {
                    let Some(&(role, name)) = sig.get(&l.key) else {
                        continue;
                    };
                    let name = captions[i].as_deref().unwrap_or(name);
                    context_of[i] = context;
                    groups.entry((role, name)).or_default().push(i);
                    let Some((frame, id)) = l.at else { continue };
                    let mut text = ax::search_text(&page.frames[frame].ax[id], role, name);
                    if name.is_empty()
                        && let Some(hint) =
                            ax::hint_at(&page.frames[frame], &page.frames[frame].ax[id], role)
                    {
                        text.push(' ');
                        text.push_str(&hint);
                    }
                    classify(&text, &mut hits);
                    // What a click would open: the one item that says more than the control.
                    let found = |hits: &[u8]| {
                        let words = hits.iter().filter(|&&h| h > 0).count();
                        (words, hits.iter().map(|&h| usize::from(h)).sum::<usize>())
                    };
                    let page = &page.frames[frame];
                    let entry = ax::entry_around(page, id).and_then(|at| {
                        entries
                            .entry((frame, at))
                            .or_insert_with(|| {
                                let text = ax::entry_text(page, at);
                                if text.is_empty() {
                                    return None;
                                }
                                let mut hits = vec![0u8; terms.len()];
                                classify(&text.to_lowercase(), &mut hits);
                                contexts.push(text);
                                Some(Entry {
                                    context: contexts.len() - 1,
                                    hits,
                                })
                            })
                            .as_ref()
                            // A link that is all its item says has nothing around it.
                            .filter(|e| contexts[e.context] != name)
                    });
                    if let Some(e) = entry {
                        context_of[i] = Some(e.context);
                        in_entry[i] = true;
                    }
                    let mut around = entry.map_or(&previous, |e| &e.hits).clone();
                    // A labelled group adds its name, and is quoted when the query names it.
                    if entry.is_none()
                        && let Some(group) = ax::group_around(page, id)
                    {
                        classify(&group.to_lowercase(), &mut inside);
                        if inside.iter().any(|&h| h > 0) {
                            for (a, &h) in around.iter_mut().zip(&inside) {
                                *a = (*a).max(h);
                            }
                            context_of[i] = Some(contexts.len());
                            in_entry[i] = true;
                            contexts.push(group);
                        }
                    }
                    let backend = page.ax[id].backend_dom_node_id;
                    let node = backend.and_then(|b| page.by_backend.get(&b));
                    for &item in node.map_or(&[][..], |&d| &page.dom[d].holds) {
                        classify(&item.to_lowercase(), &mut inside);
                        if found(&inside) > found(&hits) {
                            hits.copy_from_slice(&inside);
                            holds.insert(i, item);
                        }
                    }
                    let (mut matched, mut direct, mut exact) = (0, 0, 0);
                    for (n, &hit) in hits.iter().enumerate() {
                        let best = hit.max(around[n]).max(title[n]);
                        matched += usize::from(best > 0);
                        direct += usize::from(hit > 0);
                        exact += usize::from(best == 2);
                    }
                    if matched > 0 {
                        // Named by every word itself, or only with what stands around it.
                        let own = direct == terms.len();
                        let complete = matched == terms.len();
                        named += usize::from(own);
                        all += usize::from(complete);
                        // `edit bob` asks for the button, not for a row below the name "Edit".
                        if complete
                            && let Some(start) = in_rows.get(&i)
                            && rows.get(start).is_some_and(|r| !r.own)
                        {
                            rows.remove(start);
                        }
                        let itself = !holds.contains_key(&i);
                        scored.push((
                            (own, complete, true, direct, exact, itself),
                            l.in_view,
                            i,
                            l,
                        ));
                    }
                    classify(&name.to_lowercase(), &mut previous);
                }
                ax::LineKind::FrameOpen | ax::LineKind::FrameClose => {
                    context = None;
                    previous.fill(0);
                    title.fill(0);
                }
                _ => {}
            }
        }
        let context_at = |i: usize| context_of[i].map(|j| contexts[j].as_str());
        scored.retain(|s| s.0.2 || said.contains_key(&s.2) || rows.contains_key(&s.2));
        scored.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)).then(a.2.cmp(&b.2)));
        let some = scored.iter().filter(|s| !s.0.1).count();
        if scored.first().is_some_and(|s| s.0.1) {
            scored.retain(|s| s.0.1);
        }
        let total = scored.len();
        let mut out = if scoped {
            format!("clipped={} matches={total}", total > limit)
        } else {
            let q = quote::quote(query);
            if total == 0 {
                let r = lower.trim();
                if parse_ref(r).is_some() {
                    format!("find {q}: no match; {r} is a ref: act on it directly (click {r})")
                } else if !terms.is_empty() && words.iter().all(|w| parse_ref(w).is_some()) {
                    format!(
                        "find {q}: no match; act on one ref directly (click {})",
                        words[0]
                    )
                } else {
                    format!("find {q}: no match")
                }
            } else {
                format!(
                    "find {q}: {named} named by all words, {} with the text around them{}, {some} with some{}{}",
                    all - named,
                    match said.len() + rows.len() {
                        0 => String::new(),
                        n => format!(", {n} in text"),
                    },
                    if some > 0 && all > 0 {
                        " (not listed)"
                    } else {
                        ""
                    },
                    if total > limit {
                        format!("; the best {limit}")
                    } else {
                        String::new()
                    }
                )
            }
        };
        let mut last_head = None;
        for (score, _, i, l) in scored.into_iter().take(limit) {
            out.push('\n');
            // A row may begin with a control that is found itself.
            if let Some(row) = rows.get(&i).filter(|_| !score.2) {
                if let Some(h) = row.head.filter(|_| row.head != last_head) {
                    out.push_str(&row_line(&lines[h..]));
                    out.push('\n');
                    last_head = row.head;
                }
                out.push_str(&row_line(&lines[row.lines.clone()]));
                continue;
            }
            if let Some(&(text, heading)) = said.get(&i) {
                let word = words.first().copied().unwrap_or_default();
                let kind = match l.kind {
                    ax::LineKind::Heading => "heading",
                    ax::LineKind::DrawnText => "drawn-text",
                    _ => "text",
                };
                out.push_str(&format!(
                    "{kind} {}",
                    quote::quote(&around(&contexts[text], word))
                ));
                if let Some(h) = heading {
                    out.push_str(&format!(
                        " under:{}",
                        quote::quote(&quote::clip(&contexts[h], 40))
                    ));
                }
                let next = lines[i..].iter().find(|l| sig.contains_key(&l.key));
                if let Some(next) = next {
                    out.push_str(&format!(" before:{}", next.key));
                }
                continue;
            }
            out.push_str(&l.text);
            if let Some(item) = holds.get(&i) {
                let how = if l.text.contains(" hover:{") {
                    "hover"
                } else {
                    "opens"
                };
                out.push_str(&format!(" {how}:{}", quote::quote(item)));
            }
            let Some(group) = sig.get(&l.key).and_then(|k| groups.get(k)) else {
                continue;
            };
            if group.len() < 2 {
                continue;
            }
            let k = group.iter().position(|&j| j == i).unwrap_or(0) + 1;
            let here = context_at(i);
            let distinct = here.is_some()
                && group
                    .iter()
                    .filter(|&&j| j != i)
                    .all(|&j| context_at(j) != here);
            match here.filter(|_| distinct) {
                Some(c) => out.push_str(&format!(
                    " ({k} of {}, {} {})",
                    group.len(),
                    if in_entry[i] { "in" } else { "under" },
                    quote::quote(&quote::clip(c, 40))
                )),
                None => out.push_str(&format!(" ({k} of {})", group.len())),
            }
        }
        out
    }

    /// The lines the agent last saw (for tests of diff exactness).
    pub fn last_lines(&self) -> Option<&[Line]> {
        self.shown.last().map(|(_, l)| l.as_slice())
    }

    /// The ref the agent has for an element (frame, document generation and backend node id), if any.
    pub fn ref_of(&self, frame_id: &str, nav: u32, backend_id: i64) -> Option<String> {
        self.table
            .find(frame_id, nav, backend_id)
            .map(refs::ref_name)
    }

    /// The element a ref names (frame and backend node), without checking that it is still
    /// there or uncovered.
    pub fn key(&self, reference: &str) -> Option<Target> {
        let r = parse_ref(reference)?;
        let key = self.table.lookup(r).ok()?;
        Some(Target {
            document_generation: key.nav,
            backend_node_id: key.backend_id,
            frame_id: key.frame_id.clone(),
            bid: None,
        })
    }

    /// Reconcile a failed selection without consuming an observation or advancing the diff.
    /// The caller must still check live visibility and permission before displaying any hints.
    pub fn recovery(
        &mut self,
        reference: &str,
        capture: &Capture,
    ) -> Option<(String, Vec<String>, Budget)> {
        let r = parse_ref(reference)?;
        if !self.table.is_current(capture.meta.nav_counter) {
            return None;
        }
        let page = Page::build(capture);
        let present = ax::collect(&page);
        self.table.reconcile(&present, page.nav, self.step);
        let (name, refs) = self.table.recovery(r, &present)?;
        Some((name, refs, self.budget))
    }

    /// The buttons and links of what lies over `reference`, with their refs: at most
    /// [`MAX_CHOICES`], buttons first. A backdrop has none itself: then what it belongs to is
    /// asked, or the dialog that is open.
    pub fn overlay(&mut self, reference: &str, capture: &Capture) -> Vec<String> {
        let found = parse_ref(reference).and_then(|r| {
            let key = self.table.lookup(r).ok()?;
            let page = Page::build(capture);
            let present = ax::collect(&page);
            let over = overlay::choices(&page, &present, key);
            self.table.reconcile(&present, page.nav, self.step);
            Some(over)
        });
        let mut out = Vec::new();
        for (key, name) in found.unwrap_or_default() {
            if let Some(r) = self.table.get(&key) {
                let name = quote::quote(&quote::clip(&name, 40));
                out.push(format!("{} {name}", ref_name(r)));
            }
        }
        out
    }

    /// Resolves a ref against the capture the agent just observed.
    pub fn resolve(&self, reference: &str, capture: &Capture) -> Result<Target, RefError> {
        let r = parse_ref(reference).ok_or(RefError::Unknown)?;
        let key = self.table.lookup(r)?;
        if !self.table.is_current(capture.meta.nav_counter) {
            return Err(RefError::Reset);
        }
        let page = Page::build(capture);
        let f = page
            .frames
            .iter()
            .position(|fr| fr.frame_id == key.frame_id && fr.document_generation == key.nav)
            .ok_or(RefError::Stale {
                since_step: self.step,
            })?;
        let frame = &page.frames[f];
        let d = *frame
            .by_backend
            .get(&key.backend_id)
            .ok_or(RefError::Stale {
                since_step: self.step,
            })?;
        if let Some(top) = frame.dom[d].covered_by {
            let mut i = Some(top);
            let mut by = None;
            while let Some(k) = i {
                if let Some(rf) = self.table.get(&page.key(f, frame.dom[k].backend_id)) {
                    by = Some(ref_name(rf));
                    break;
                }
                i = frame.dom[k].parent;
            }
            return Err(RefError::Covered { covered_by: by });
        }
        Ok(Target {
            document_generation: key.nav,
            backend_node_id: key.backend_id,
            frame_id: key.frame_id.clone(),
            bid: frame.dom[d]
                .attr("bid")
                .or_else(|| frame.dom[d].attr("browsergym_id"))
                .map(str::to_string),
        })
    }
}
