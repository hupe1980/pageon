//! From glyphs to blocks: lines and words, columns by XY-cut, running headers and footers,
//! headings by size and weight, list items, hyphenated line ends joined.

use std::collections::{HashMap, HashSet};

use crate::interp::{Glyph, PageGlyphs};
use crate::model::{Block, Run, Text};

/// A line of glyphs on one baseline.
#[derive(Debug, Clone)]
pub(crate) struct Line {
    pub(crate) runs: Text,
    pub(crate) x0: f64,
    pub(crate) x1: f64,
    pub(crate) y: f64,
    pub(crate) size: f64,
    pub(crate) bold: bool,
    chars: usize,
    /// A bold lead-in and the rest of the line ("**Encoder:** The encoder is ..."), for a
    /// paragraph that starts with a run-in heading.
    run_in: Option<Box<(Line, Line)>>,
}

impl Line {
    /// A line standing for given text (`/ActualText`), without a place on the page.
    pub(crate) fn from_runs(runs: Text) -> Line {
        let chars = runs.iter().map(|r| r.text.chars().count()).sum();
        Line {
            runs,
            x0: 0.0,
            x1: 0.0,
            y: 0.0,
            size: 0.0,
            bold: false,
            chars,
            run_in: None,
        }
    }

    pub(crate) fn text(&self) -> String {
        self.runs.iter().map(|r| r.text.as_str()).collect()
    }
}

/// The typographic ligatures (U+FB00–FB06) spelled out, as `pdftotext` and pdf.js do.
fn unligature(out: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '\u{FB00}' => out.push_str("ff"),
            '\u{FB01}' => out.push_str("fi"),
            '\u{FB02}' => out.push_str("fl"),
            '\u{FB03}' => out.push_str("ffi"),
            '\u{FB04}' => out.push_str("ffl"),
            '\u{FB05}' | '\u{FB06}' => out.push_str("st"),
            '\0' => {}
            c => out.push(c),
        }
    }
}

fn push_run(runs: &mut Text, text: &str, link: Option<&String>) {
    match runs.last_mut() {
        Some(r) if r.link.as_ref() == link => unligature(&mut r.text, text),
        _ => {
            let mut t = String::new();
            unligature(&mut t, text);
            runs.push(Run {
                text: t,
                link: link.cloned(),
            });
        }
    }
}

/// Lays glyphs (in content order) out into lines: a glyph joins the current line when it
/// sits on its baseline (superscripts included) and follows it closely; fragments on one
/// baseline that touch are joined afterwards.
pub(crate) fn lines(glyphs: &[&Glyph], links: &[([f64; 4], String)]) -> Vec<Line> {
    let mut frags: Vec<Vec<&Glyph>> = Vec::new();
    for &g in glyphs {
        if g.text.trim().is_empty() && frags.last().is_none_or(Vec::is_empty) {
            continue;
        }
        let joins = frags.last().and_then(|f| f.last()).is_some_and(|p| {
            let size = p.size.max(g.size);
            (g.y - p.y).abs() <= size * 0.5
                && g.x0 >= p.x1 - size * 0.6
                && g.x0 - p.x1 <= size * 1.2
        });
        if joins {
            if let Some(f) = frags.last_mut() {
                f.push(g);
            }
        } else {
            frags.push(vec![g]);
        }
    }
    // Fragments drawn out of order but on one baseline and touching become one.
    frags.retain(|f| f.iter().any(|g| !g.text.trim().is_empty()));
    let frags = rows(frags, |f| base(f), |f| f[0].size, |f| f[0].x0);
    let mut merged: Vec<Vec<&Glyph>> = Vec::new();
    for f in frags {
        if let Some(last) = merged.last_mut() {
            let p = last[last.len() - 1];
            let size = p.size.max(f[0].size);
            if (base(last) - base(&f)).abs() <= size * 0.25
                && f[0].x0 >= p.x1 - size * 0.6
                && f[0].x0 - p.x1 <= size * 1.2
            {
                last.extend(f);
                continue;
            }
        }
        merged.push(f);
    }
    merged.into_iter().map(|f| line(&f, links)).collect()
}

/// Items in reading order of rows: top to bottom, items whose baselines lie within a quarter
/// of their size of the row's first one form a row, read left to right.
pub(crate) fn rows<T>(
    mut items: Vec<T>,
    y: impl Fn(&T) -> f64,
    size: impl Fn(&T) -> f64,
    x: impl Fn(&T) -> f64,
) -> Vec<T> {
    items.sort_by(|a, b| y(b).total_cmp(&y(a)));
    let mut out = Vec::with_capacity(items.len());
    let mut row: Vec<T> = Vec::new();
    let mut row_y = f64::NAN;
    for it in items {
        if !row.is_empty() && (row_y - y(&it)).abs() > size(&it).max(1.0) * 0.25 {
            row.sort_by(|a, b| x(a).total_cmp(&x(b)));
            out.append(&mut row);
        }
        if row.is_empty() {
            row_y = y(&it);
        }
        row.push(it);
    }
    row.sort_by(|a, b| x(a).total_cmp(&x(b)));
    out.append(&mut row);
    out
}

/// The baseline of a fragment: its most common glyph baseline (superscripts ignored).
fn base(f: &[&Glyph]) -> f64 {
    let big = f.iter().map(|g| g.size).fold(0.0, f64::max);
    f.iter()
        .filter(|g| g.size >= big * 0.8)
        .map(|g| g.y)
        .next()
        .unwrap_or(f[0].y)
}

/// A spacing accent as its combining mark.
fn combining(t: &str) -> Option<char> {
    let mut cs = t.chars();
    let c = cs.next()?;
    if cs.next().is_some() {
        return None;
    }
    Some(match c {
        '\u{A8}' => '\u{308}',
        '\u{B4}' => '\u{301}',
        '\u{2C6}' => '\u{302}',
        '\u{2DC}' => '\u{303}',
        '\u{AF}' | '\u{2C9}' => '\u{304}',
        '\u{2D8}' => '\u{306}',
        '\u{2D9}' => '\u{307}',
        '\u{2DA}' => '\u{30A}',
        '\u{2DD}' => '\u{30B}',
        '\u{2C7}' => '\u{30C}',
        '\u{B8}' => '\u{327}',
        '\u{2DB}' => '\u{328}',
        _ => return None,
    })
}

fn line(f: &[&Glyph], links: &[([f64; 4], String)]) -> Line {
    let inked = |g: &&&Glyph| !g.text.trim().is_empty();
    // Where a bold lead-in ends: the first inked glyph that is not bold, after bold ones.
    let split = f
        .iter()
        .find(inked)
        .filter(|g| g.bold)
        .and_then(|_| f.iter().position(|g| inked(&g) && !g.bold));
    let run_in = split.map(|k| Box::new((line(&f[..k], links), line(&f[k..], links))));
    // Accents drawn over a letter (as TeX does) join it as combining marks.
    let mut items: Vec<(&Glyph, String)> = Vec::with_capacity(f.len());
    let mut pending: Option<char> = None;
    let mut composed = false;
    for (k, &g) in f.iter().enumerate() {
        if let Some(m) = combining(&g.text) {
            let c = (g.x0 + g.x1) / 2.0;
            let over = |h: &Glyph| c >= h.x0 && c <= h.x1;
            if f.get(k + 1).is_some_and(|n| over(n)) {
                pending = Some(m);
                composed = true;
                continue;
            }
            if let Some(last) = items.last_mut().filter(|(h, _)| over(h)) {
                last.1.push(m);
                composed = true;
                continue;
            }
        }
        let mut t = g.text.to_string();
        if let Some(m) = pending.take() {
            t.push(m);
        }
        items.push((g, t));
    }
    let mut runs: Text = Vec::new();
    let mut last: Option<&Glyph> = None;
    let mut chars = 0;
    for (g, t) in &items {
        let g = *g;
        let link = {
            let (cx, cy) = ((g.x0 + g.x1) / 2.0, g.y + g.size * 0.3);
            links
                .iter()
                .find(|(r, _)| cx >= r[0] && cx <= r[2] && cy >= r[1] && cy <= r[3])
                .map(|(_, u)| u)
        };
        if let Some(p) = last {
            let gap = g.x0 - p.x1;
            let ends_space = runs.last().is_some_and(|r| r.text.ends_with(' '));
            if gap > p.size.max(g.size) * 0.12 && !ends_space && !t.starts_with(' ') {
                // The space belongs to the link only when both sides do.
                let shared = runs
                    .last()
                    .and_then(|r| r.link.clone())
                    .filter(|l| Some(l) == link);
                push_run(&mut runs, " ", shared.as_ref());
            }
        }
        push_run(&mut runs, t, link);
        chars += t.chars().count();
        last = Some(g);
    }
    if composed {
        let nfc = icu_normalizer::ComposingNormalizerBorrowed::new_nfc();
        for r in &mut runs {
            let t = r
                .text
                .replace("\u{131}\u{308}", "i\u{308}")
                .replace("\u{131}\u{301}", "i\u{301}")
                .replace("\u{131}\u{300}", "i\u{300}")
                .replace("\u{131}\u{302}", "i\u{302}");
            r.text = nfc.normalize(&t).into_owned();
        }
    }
    // Collapse doubled spaces and trim the ends.
    for r in &mut runs {
        while r.text.contains("  ") {
            r.text = r.text.replace("  ", " ");
        }
    }
    if let Some(r) = runs.first_mut() {
        r.text = r.text.trim_start().to_string();
    }
    if let Some(r) = runs.last_mut() {
        r.text = r.text.trim_end().to_string();
    }
    runs.retain(|r| !r.text.is_empty());
    let size = f.iter().map(|g| g.size).fold(0.0, f64::max);
    Line {
        runs,
        x0: f.iter().map(|g| g.x0).fold(f64::INFINITY, f64::min),
        x1: f.iter().map(|g| g.x1).fold(f64::NEG_INFINITY, f64::max),
        y: base(f),
        size,
        bold: f
            .iter()
            .filter(|g| !g.text.trim().is_empty())
            .all(|g| g.bold),
        chars,
        run_in,
    }
}

/// Text joined line by line: a word hyphenated at a line end is joined again.
pub(crate) fn join(lines: &[Line]) -> Text {
    let mut out: Text = Vec::new();
    for l in lines {
        if let Some(last) = out.last_mut() {
            let t = &last.text;
            let next_lower = l
                .runs
                .first()
                .and_then(|r| r.text.chars().next())
                .is_some_and(char::is_lowercase);
            let next_first = l.runs.first().and_then(|r| r.text.chars().next());
            let word = t.rsplit(' ').next().unwrap_or_default();
            let mut before = t.chars().rev();
            let hyphen = matches!(before.next(), Some('-' | '\u{AD}'))
                && before.next().is_some_and(char::is_alphabetic)
                && next_lower;
            // "left-to-" + "right" is a compound that keeps its hyphens; a URL broken after a
            // separator ("github.com/" + "google-research") goes on without a space.
            let compound = hyphen && word.trim_end_matches(['-', '\u{AD}']).contains('-');
            let url = (word.contains("://") || word.starts_with("www."))
                && (word.ends_with('/')
                    || (word.ends_with(['-', '_', '.', '=', '&', '?', '#'])
                        && next_first.is_some_and(|c| c.is_lowercase() || c.is_ascii_digit())));
            if compound || url {
                // Joined as they are.
            } else if hyphen || t.ends_with('\u{AD}') {
                last.text.pop();
            } else if !t.ends_with(' ') {
                let link = last
                    .link
                    .clone()
                    .filter(|_| l.runs.first().and_then(|r| r.link.as_ref()) == last.link.as_ref());
                push_run(&mut out, " ", link.as_ref());
            }
        }
        for r in &l.runs {
            push_run(&mut out, &r.text, r.link.as_ref());
        }
    }
    out
}

fn median(mut v: Vec<f64>) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

/// Orders a page's lines into regions by recursive XY-cut, columns first: horizontal bands
/// that split at one shared gutter are read as one pair of columns.
pub(crate) fn regions(lines: &[Line], page_width: f64) -> Vec<Vec<usize>> {
    let mut out = Vec::new();
    let all: Vec<usize> = (0..lines.len()).collect();
    cut(lines, all, page_width, &mut out, 0);
    out
}

/// A gutter's left and right edge, if there is one.
type Gutter = Option<(f64, f64)>;

/// The widest vertical gutter splitting `set` into two text columns: `(left edge, right edge)`.
fn gutter(lines: &[Line], set: &[usize], page_width: f64) -> Option<(f64, f64)> {
    let mut spans: Vec<(f64, f64)> = set.iter().map(|&i| (lines[i].x0, lines[i].x1)).collect();
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    let size = median(set.iter().map(|&i| lines[i].size).collect());
    let mut best: Option<(f64, f64)> = None;
    let mut reach = f64::NEG_INFINITY;
    for (x0, x1) in spans {
        if reach > f64::NEG_INFINITY && x0 - reach >= (size * 0.6).max(3.0) {
            let (l, r) = (reach, x0);
            let left: Vec<usize> = set.iter().copied().filter(|&i| lines[i].x1 <= l).collect();
            let right: Vec<usize> = set.iter().copied().filter(|&i| lines[i].x0 >= r).collect();
            let width = |s: &[usize]| {
                let a = s.iter().map(|&i| lines[i].x0).fold(f64::INFINITY, f64::min);
                let b = s
                    .iter()
                    .map(|&i| lines[i].x1)
                    .fold(f64::NEG_INFINITY, f64::max);
                b - a
            };
            let column = |s: &[usize]| s.len() >= 2 && width(s) >= page_width * 0.2;
            if column(&left) && column(&right) && best.is_none_or(|(bl, br)| r - l > br - bl) {
                best = Some((l, r));
            }
        }
        reach = reach.max(x1);
    }
    best
}

fn cut(lines: &[Line], set: Vec<usize>, page_width: f64, out: &mut Vec<Vec<usize>>, depth: usize) {
    if set.len() <= 1 || depth > 48 {
        if !set.is_empty() {
            out.push(set);
        }
        return;
    }
    if let Some((l, _)) = gutter(lines, &set, page_width) {
        let (left, right): (Vec<usize>, Vec<usize>) = set.iter().partition(|&&i| lines[i].x1 <= l);
        cut(lines, left, page_width, out, depth + 1);
        cut(lines, right, page_width, out, depth + 1);
        return;
    }
    // Horizontal bands, top to bottom.
    let mut spans: Vec<(f64, f64, usize)> = set
        .iter()
        .map(|&i| {
            (
                lines[i].y + lines[i].size,
                lines[i].y - lines[i].size * 0.3,
                i,
            )
        })
        .collect();
    spans.sort_by(|a, b| b.0.total_cmp(&a.0));
    let min_gap = median(set.iter().map(|&i| lines[i].size).collect()) * 0.5;
    let mut bands: Vec<Vec<usize>> = Vec::new();
    let mut floor = f64::INFINITY;
    for (top, bottom, i) in spans {
        if bands.is_empty() || top < floor - min_gap {
            bands.push(Vec::new());
        }
        floor = if bands.last().is_some_and(|b| b.is_empty()) {
            bottom
        } else {
            floor.min(bottom)
        };
        if let Some(b) = bands.last_mut() {
            b.push(i);
        }
    }
    if bands.len() <= 1 {
        out.push(rows(
            set,
            |&i| lines[i].y,
            |&i| lines[i].size,
            |&i| lines[i].x0,
        ));
        return;
    }
    // Consecutive bands sharing a gutter read as one region of columns.
    let gutters: Vec<Gutter> = bands.iter().map(|b| gutter(lines, b, page_width)).collect();
    let mut groups: Vec<(Vec<usize>, Gutter)> = Vec::new();
    for (b, g) in bands.into_iter().zip(gutters) {
        if let Some((last, lg)) = groups.last_mut()
            && let (Some((l0, r0)), Some((l1, r1))) = (*lg, g)
            && l0.max(l1) < r0.min(r1)
        {
            last.extend(b);
            *lg = Some((l0.max(l1), r0.min(r1)));
            continue;
        }
        groups.push((b, g));
    }
    let whole = groups.len() == 1;
    for (g, gut) in groups {
        if whole {
            // One region of columns: split at the shared gutter directly.
            if let Some((l, _)) = gut {
                let (left, right): (Vec<usize>, Vec<usize>) =
                    g.iter().partition(|&&i| lines[i].x1 <= l);
                cut(lines, left, page_width, out, depth + 1);
                cut(lines, right, page_width, out, depth + 1);
            } else {
                out.push(g);
            }
        } else {
            cut(lines, g, page_width, out, depth + 1);
        }
    }
}

/// A normalised line for repetition checks: digits as `#`, lowercase, spaces collapsed.
fn furniture_key(t: &str) -> String {
    let mut k = String::new();
    for c in t.chars() {
        if c.is_ascii_digit() {
            if !k.ends_with('#') {
                k.push('#');
            }
        } else if c.is_whitespace() {
            if !k.ends_with(' ') {
                k.push(' ');
            }
        } else {
            k.extend(c.to_lowercase());
        }
    }
    k.trim().to_string()
}

fn page_number(k: &str) -> bool {
    let k = k.trim_matches(|c: char| c == '-' || c == '–' || c == ' ' || c == '|');
    matches!(
        k,
        "#" | "# / #"
            | "# of #"
            | "page #"
            | "page # of #"
            | "page # / #"
            | "seite #"
            | "seite # von #"
    ) || (k.len() <= 6 && k.chars().all(|c| "ivxlc".contains(c)) && !k.is_empty())
}

/// Lines repeated in the top or bottom band of most pages (headers, footers, page numbers),
/// as `(page, line index)`.
pub(crate) fn furniture(pages: &[(Vec<Line>, f64)]) -> HashSet<(usize, usize)> {
    let mut seen: HashMap<(bool, String), HashSet<usize>> = HashMap::new();
    let mut at: Vec<(usize, usize, bool, String)> = Vec::new();
    for (p, (lines, height)) in pages.iter().enumerate() {
        for (i, l) in lines.iter().enumerate() {
            let top = l.y > height * 0.92;
            if !(top || l.y < height * 0.08) || l.chars > 120 {
                continue;
            }
            let k = furniture_key(&l.text());
            seen.entry((top, k.clone())).or_default().insert(p);
            at.push((p, i, top, k));
        }
    }
    let n = pages.len();
    at.into_iter()
        .filter(|(_, _, top, k)| {
            let count = seen.get(&(*top, k.clone())).map_or(0, HashSet::len);
            (n >= 2 && page_number(k)) || (n >= 3 && count >= 3 && count * 2 >= n)
        })
        .map(|(p, i, _, _)| (p, i))
        .collect()
}

fn list_marker(t: &str) -> bool {
    let mut cs = t.chars();
    let Some(c) = cs.next() else { return false };
    if "•◦▪▫‣⁃∙·○●■□►▸➢✓✔–*".contains(c) {
        return cs.next().is_some_and(char::is_whitespace) || t.chars().count() == 1;
    }
    let head: String = t.chars().take_while(|c| !c.is_whitespace()).collect();
    let body = head.trim_start_matches('(');
    let Some(mark) = body.strip_suffix(['.', ')']) else {
        return false;
    };
    let numeric = !mark.is_empty() && mark.len() <= 3 && mark.chars().all(|c| c.is_ascii_digit());
    let letter = mark.len() == 1 && mark.chars().all(|c| c.is_ascii_lowercase());
    (numeric || letter) && t.len() > head.len()
}

/// Heading levels by size: sizes clearly above the body, largest first, then bold lines at
/// body size.
pub(crate) struct Headings {
    body: f64,
    sizes: Vec<i64>,
    /// Sizes of bold headings below the candidate sizes, largest first.
    bold: Vec<i64>,
    /// Normalised texts drawn at more than one candidate size: figure labels.
    scaled: HashSet<String>,
    /// Normalised outline titles and their depth.
    outline: HashMap<String, u8>,
}

fn norm(t: &str) -> String {
    t.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

impl Headings {
    pub(crate) fn new(lines: &[&Line], outline: &[(String, u8)]) -> Headings {
        let mut counts: HashMap<i64, usize> = HashMap::new();
        for l in lines {
            *counts.entry((l.size * 2.0).round() as i64).or_default() += l.chars;
        }
        let body = counts
            .iter()
            .max_by_key(|(s, n)| (**n, -**s))
            .map_or(12.0, |(s, _)| *s as f64 / 2.0);
        // Text drawn at several sizes is a figure's labels scaled with it ("Input-Input
        // Layer5" in each of five attention maps), not a heading.
        let mut drawn: HashMap<String, HashSet<i64>> = HashMap::new();
        for l in lines.iter().filter(|l| Self::candidate(l, body)) {
            drawn
                .entry(norm(&l.text()))
                .or_default()
                .insert((l.size * 2.0).round() as i64);
        }
        let scaled: HashSet<String> = drawn
            .into_iter()
            .filter(|(_, s)| s.len() > 1)
            .map(|(t, _)| t)
            .collect();
        let mut sizes: Vec<i64> = lines
            .iter()
            .filter(|l| Self::candidate(l, body) && !scaled.contains(&norm(&l.text())))
            .map(|l| (l.size * 2.0).round() as i64)
            .collect();
        sizes.sort_unstable_by(|a, b| b.cmp(a));
        sizes.dedup();
        sizes.truncate(4);
        // Bold lines between the body size and the candidates: section headings set in bold a
        // point or two above the text (ACL: 12 pt sections, 11 pt subsections), larger first.
        let mut bold: Vec<i64> = lines
            .iter()
            .filter(|l| Self::bold_heading(l, body))
            .map(|l| (l.size * 2.0).round() as i64)
            .collect();
        bold.sort_unstable_by(|a, b| b.cmp(a));
        bold.dedup();
        bold.truncate(3);
        Headings {
            body,
            sizes,
            bold,
            scaled,
            outline: outline.iter().map(|(t, d)| (norm(t), *d)).collect(),
        }
    }

    fn bold_heading(l: &Line, body: f64) -> bool {
        let t = l.text();
        let first = t.chars().next();
        l.bold
            && l.size >= body - 0.6
            && l.size < body * 1.15
            && l.chars <= 90
            // A word, not a bold number in a table.
            && t.chars().filter(|c| c.is_alphabetic()).count() >= 2
            && first.is_some_and(|c| c.is_uppercase() || c.is_ascii_digit())
            && !t.ends_with([',', ';', ':'])
            && !(t.ends_with('.') && t.split_whitespace().count() > 6)
    }

    fn candidate(l: &Line, body: f64) -> bool {
        let t = l.text();
        // A heading line is short: a wrapped title runs over lines of a dozen words.
        l.size >= body * 1.15
            && l.chars <= 160
            && t.split_whitespace().count() <= 16
            && t.matches(',').count() < 3
            && t.chars().any(char::is_alphabetic)
    }

    /// The level of a paragraph's bold lead-in, if it reads as a run-in heading: a few words
    /// at the body size, not a figure or table caption's label.
    fn run_in(&self, head: &Line) -> Option<u8> {
        let t = head.text();
        let label = ["Figure", "Fig.", "Table", "Algorithm", "Listing"]
            .iter()
            .any(|k| t.starts_with(k));
        let fits = head.bold
            && (head.size - self.body).abs() <= 0.6
            && head.chars <= 60
            && t.chars().filter(|c| c.is_alphabetic()).count() >= 2
            && t.chars()
                .next()
                .is_some_and(|c| c.is_uppercase() || c.is_ascii_digit())
            && !t.ends_with(',')
            && !label;
        if !fits {
            return None;
        }
        let s = (head.size * 2.0).round() as i64;
        let rank = self
            .bold
            .iter()
            .position(|&x| x == s)
            .unwrap_or(self.bold.len());
        Some((self.sizes.len() + rank + 1).min(6) as u8)
    }

    /// The heading level of a line, if it is one.
    pub(crate) fn level(&self, l: &Line) -> Option<u8> {
        let t = l.text();
        if let Some(d) = self.outline.get(&norm(&t)).filter(|_| l.chars <= 200) {
            return Some((*d + 1).min(6));
        }
        if Self::candidate(l, self.body) {
            if self.scaled.contains(&norm(&t)) {
                return None;
            }
            let s = (l.size * 2.0).round() as i64;
            return self
                .sizes
                .iter()
                .position(|&x| x == s)
                .map(|i| (i as u8 + 1).min(6));
        }
        if !Self::bold_heading(l, self.body) || self.scaled.contains(&norm(&t)) {
            return None;
        }
        let s = (l.size * 2.0).round() as i64;
        let rank = self.bold.iter().position(|&x| x == s)?;
        Some((self.sizes.len() + rank + 1).min(6) as u8)
    }
}

/// Blocks of one region: headings, list items and paragraphs.
pub(crate) fn blocks(lines: &[&Line], headings: &Headings, out: &mut Vec<Block>) {
    if lines.is_empty() {
        return;
    }
    let left = lines.iter().map(|l| l.x0).fold(f64::INFINITY, f64::min);
    let right = lines.iter().map(|l| l.x1).fold(f64::NEG_INFINITY, f64::max);
    let pitch = median(
        lines
            .windows(2)
            .map(|w| w[0].y - w[1].y)
            .filter(|d| *d > 0.0)
            .collect(),
    );
    enum Open {
        None,
        Heading(u8),
        Para,
        Item(f64),
    }
    let mut open = Open::None;
    let mut cur: Vec<Line> = Vec::new();
    let flush = |open: &Open, cur: &mut Vec<Line>, out: &mut Vec<Block>| {
        if cur.is_empty() {
            return;
        }
        let text = join(cur);
        cur.clear();
        if text.iter().all(|r| r.text.trim().is_empty()) {
            return;
        }
        // Lines of a heading's size that run past two dozen words are a notice set large.
        let words: usize = text.iter().map(|r| r.text.split_whitespace().count()).sum();
        out.push(match open {
            Open::Heading(n) if words <= 24 => Block::Heading(*n, text),
            Open::Item(_) => Block::Item(text),
            _ => Block::Paragraph(text),
        });
    };
    let mut prev: Option<&Line> = None;
    for &l in lines {
        let t = l.text();
        let gap = prev.map_or(0.0, |p| p.y - l.y);
        let near = prev.is_some_and(|p| {
            gap > 0.0 && gap <= p.size.max(l.size) * 2.0 && (pitch == 0.0 || gap <= pitch * 1.45)
        });
        let same_size = prev.is_some_and(|p| (p.size - l.size).abs() <= 0.6);
        if let Some(level) = headings.level(l) {
            if matches!(open, Open::Heading(n) if n == level) && near && same_size {
                cur.push(l.clone());
            } else {
                flush(&open, &mut cur, out);
                open = Open::Heading(level);
                cur.push(l.clone());
            }
            prev = Some(l);
            continue;
        }
        if list_marker(&t) {
            flush(&open, &mut cur, out);
            open = Open::Item(l.x0);
            cur.push(l.clone());
            prev = Some(l);
            continue;
        }
        let continues = match open {
            Open::Para => {
                let p = prev.unwrap_or(l);
                let short_before =
                    p.x1 < right - p.size * 4.0 && p.text().ends_with(['.', ':', '!', '?']);
                let indented = l.x0 > left + l.size * 0.8 && p.x0 <= left + p.size * 0.5;
                near && same_size && !short_before && !indented
            }
            Open::Item(x) => near && same_size && l.x0 > x + l.size * 0.3,
            _ => false,
        };
        if !continues {
            flush(&open, &mut cur, out);
            open = Open::Para;
            // A lead-in followed by a short tail is a name and affiliation, not a paragraph.
            if let Some((head, rest)) = l.run_in.as_deref()
                && rest.chars >= 20
                && let Some(level) = headings.run_in(head)
            {
                out.push(Block::Heading(level, head.runs.clone()));
                cur.push(rest.clone());
                prev = Some(l);
                continue;
            }
        }
        cur.push(l.clone());
        prev = Some(l);
    }
    flush(&open, &mut cur, out);
}

/// Splits a page's glyphs: visible on a baseline, rotated, hidden.
pub(crate) fn split(page: &PageGlyphs) -> [Vec<&Glyph>; 3] {
    let mut out: [Vec<&Glyph>; 3] = Default::default();
    for g in &page.glyphs {
        let k = if g.hidden {
            2
        } else if g.rotated {
            1
        } else {
            0
        };
        out[k].push(g);
    }
    out
}
