//! A PDF reader for agents: every word a page shows, mapped to the right characters, in the
//! order a person reads it.
//!
//! [`read`] interprets each page's content stream (graphics and text state, form XObjects,
//! marked content), maps glyphs to Unicode through the font's ToUnicode map, encoding and
//! glyph names or embedded font, and orders the text by the document's structure tree when it
//! has a usable one, or by its layout (columns, running headers and footers, headings,
//! lists) when it does not. Text the page does not show (invisible, microscopic, off the
//! page, white on nothing, in a hidden layer) is kept apart as [`Block::Hidden`].
//!
//! Untrusted input is bounded by [`Limits`]; a malformed page is cut, never a panic.
//!
//! ```no_run
//! let bytes = std::fs::read("paper.pdf").unwrap();
//! let doc = pageon_pdf::read(&bytes, &pageon_pdf::Limits::default()).unwrap();
//! for page in &doc.pages {
//!     for block in &page.blocks {
//!         println!("{}", block.text());
//!     }
//! }
//! ```

#![forbid(unsafe_code)]

mod cmap;
#[allow(clippy::all)]
mod data;
mod font;
mod interp;
mod layout;
mod model;
mod obj;
mod structure;

use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};

pub use model::{Block, Cut, Document, Error, Limits, Page, Run, Text, plain};

use interp::{Glyph, Interp, PageGlyphs};
use layout::{Headings, Line};
use lopdf::{Object, ObjectId};
use obj::{get, get_dict};

/// A link target pageon keeps from a PDF: `http` or `https`.
pub(crate) fn safe_link(uri: &str) -> bool {
    let l = uri.trim().to_ascii_lowercase();
    (l.starts_with("http://") || l.starts_with("https://")) && l.len() > 8
}

/// Reads a PDF into pages of blocks.
pub fn read(bytes: &[u8], limits: &Limits) -> Result<Document, Error> {
    catch_unwind(AssertUnwindSafe(|| read_inner(bytes, limits)))
        .unwrap_or_else(|_| Err(Error::Malformed("the file is malformed".into())))
}

fn read_inner(bytes: &[u8], limits: &Limits) -> Result<Document, Error> {
    let options = lopdf::LoadOptions {
        max_decompressed_size: Some(limits.content_bytes),
        ..Default::default()
    };
    let mut doc = lopdf::Document::load_mem_with_options(bytes, options)
        .map_err(|e| Error::Malformed(e.to_string()))?;
    if doc.is_encrypted() && doc.decrypt("").is_err() {
        return Err(Error::Encrypted);
    }
    let ids: Vec<ObjectId> = doc.get_pages().into_values().collect();
    let total = ids.len();
    let ids = &ids[..total.min(limits.pages)];
    let title = info_title(&doc);
    let outline = outline(&doc);
    let mut interp = Interp::new(&doc, limits);
    let pages: Vec<PageGlyphs> = ids
        .iter()
        .map(|&id| {
            catch_unwind(AssertUnwindSafe(|| interp.page(id))).unwrap_or_else(|_| PageGlyphs {
                cut: Some(Cut::Malformed),
                ..PageGlyphs::default()
            })
        })
        .collect();
    let tree = catch_unwind(AssertUnwindSafe(|| {
        structure::read(&doc, limits.structure_depth)
    }))
    .ok()
    .flatten();
    let index: HashMap<ObjectId, usize> = ids.iter().enumerate().map(|(i, id)| (*id, i)).collect();
    let (pages, tagged) = match tree {
        Some(nodes) if covers(&nodes, &pages, &index) => {
            (tagged_pages(&nodes, &pages, &index, &outline), true)
        }
        _ => (untagged_pages(&pages, &outline), false),
    };
    Ok(Document {
        title,
        pages,
        total_pages: total,
        tagged,
    })
}

fn info_title(doc: &lopdf::Document) -> Option<String> {
    let info = doc
        .trailer
        .get(b"Info")
        .ok()
        .and_then(|o| obj::dict(doc, o))?;
    let t = get(doc, info, b"Title").and_then(obj::text)?;
    let t = t.trim().to_string();
    (!t.is_empty()).then_some(t)
}

/// Outline (bookmark) titles and their depth, from 1.
fn outline(doc: &lopdf::Document) -> Vec<(String, u8)> {
    let mut out = Vec::new();
    let Some(root) = doc
        .catalog()
        .ok()
        .and_then(|c| get_dict(doc, c, b"Outlines"))
    else {
        return out;
    };
    let mut seen = HashSet::new();
    let mut stack: Vec<(Option<&Object>, u8)> = vec![(root.get(b"First").ok(), 1)];
    while let Some((item, depth)) = stack.pop() {
        let Some(item) = item else { continue };
        if out.len() >= 2000 || depth > 16 {
            break;
        }
        if let Ok(id) = item.as_reference()
            && !seen.insert(id)
        {
            continue;
        }
        let Some(d) = obj::dict(doc, item) else {
            continue;
        };
        if let Some(t) = get(doc, d, b"Title").and_then(obj::text) {
            out.push((t.trim().to_string(), depth));
        }
        stack.push((d.get(b"Next").ok(), depth));
        stack.push((d.get(b"First").ok(), depth + 1));
    }
    out
}

/// Whether the structure tree claims at least half of the visible text it could.
fn covers(
    nodes: &[structure::Node],
    pages: &[PageGlyphs],
    index: &HashMap<ObjectId, usize>,
) -> bool {
    let used = structure::used(nodes);
    let used: HashSet<(usize, i64)> = used
        .keys()
        .filter_map(|(p, m)| index.get(p).map(|i| (*i, *m)))
        .collect();
    let (mut all, mut claimed) = (0usize, 0usize);
    for (i, p) in pages.iter().enumerate() {
        for g in p
            .glyphs
            .iter()
            .filter(|g| !g.hidden && !g.artifact && !g.text.trim().is_empty())
        {
            all += 1;
            if g.mcid.is_some_and(|m| used.contains(&(i, m))) {
                claimed += 1;
            }
        }
    }
    all == 0 || claimed * 2 >= all
}

fn texts(lines: &[Line]) -> Vec<Text> {
    lines
        .iter()
        .map(|l| l.runs.clone())
        .filter(|t| !t.is_empty())
        .collect()
}

/// Rotated text: glyphs grouped in drawing order while they stay close.
fn rotated(glyphs: &[&Glyph]) -> Vec<(Text, f64)> {
    let mut out: Vec<(String, f64, f64, f64)> = Vec::new();
    for g in glyphs {
        match out.last_mut() {
            Some((t, x, y, s)) if (g.x0 - *x).hypot(g.y - *y) <= g.size.max(*s) * 2.5 => {
                t.push_str(&g.text);
                (*x, *y, *s) = (g.x0, g.y, g.size);
            }
            _ => out.push((g.text.to_string(), g.x0, g.y, g.size)),
        }
    }
    out.into_iter()
        .filter(|(t, ..)| !t.trim().is_empty())
        .map(|(t, x, ..)| {
            (
                vec![Run {
                    text: t.split_whitespace().collect::<Vec<_>>().join(" "),
                    link: None,
                }],
                x,
            )
        })
        .collect()
}

/// Lays out the glyphs the tree does not place: regions, blocks, hidden and rotated text.
fn free_layout(
    page: &PageGlyphs,
    body: &[Line],
    headings: &Headings,
    rotated_glyphs: &[&Glyph],
    hidden: &[&Glyph],
    out: &mut Page,
) {
    let refs: Vec<&Line> = body.iter().collect();
    for region in layout::regions(body, page.width) {
        let lines: Vec<&Line> = region.iter().map(|&i| refs[i]).collect();
        layout::blocks(&lines, headings, &mut out.blocks);
    }
    for (t, x) in rotated(rotated_glyphs) {
        // Rotated text in the outer margins is a stamp or running title; inside, a figure's.
        if x < page.width * 0.08 || x > page.width * 0.92 {
            out.furniture.push(t);
        } else {
            out.blocks.push(Block::Figure(t));
        }
    }
    let hidden_lines = layout::lines(hidden, &page.links);
    for l in hidden_lines {
        out.blocks.push(Block::Hidden(l.runs));
    }
}

fn untagged_pages(pages: &[PageGlyphs], outline: &[(String, u8)]) -> Vec<Page> {
    let split: Vec<[Vec<&Glyph>; 3]> = pages.iter().map(|p| layout::split(p)).collect();
    let lines: Vec<(Vec<Line>, f64)> = pages
        .iter()
        .zip(&split)
        .map(|(p, s)| (layout::lines(&s[0], &p.links), p.height))
        .collect();
    let furniture = layout::furniture(&lines);
    let furniture = &furniture;
    let body: Vec<&Line> = lines
        .iter()
        .enumerate()
        .flat_map(|(p, (ls, _))| {
            ls.iter()
                .enumerate()
                .filter(move |(i, _)| !furniture.contains(&(p, *i)))
                .map(|(_, l)| l)
        })
        .collect();
    let headings = Headings::new(&body, outline);
    pages
        .iter()
        .enumerate()
        .map(|(p, page)| {
            let mut out = Page {
                cut: page.cut,
                ..Page::default()
            };
            let mut body = Vec::new();
            for (i, l) in lines[p].0.iter().enumerate() {
                if furniture.contains(&(p, i)) {
                    out.furniture.push(l.runs.clone());
                } else {
                    body.push(l.clone());
                }
            }
            free_layout(page, &body, &headings, &split[p][1], &split[p][2], &mut out);
            out
        })
        .collect()
}

fn tagged_pages(
    nodes: &[structure::Node],
    pages: &[PageGlyphs],
    index: &HashMap<ObjectId, usize>,
    outline: &[(String, u8)],
) -> Vec<Page> {
    use structure::{Kind, Seg};
    let mut by_mc: HashMap<(usize, i64), Vec<&Glyph>> = HashMap::new();
    for (i, p) in pages.iter().enumerate() {
        for g in &p.glyphs {
            if let Some(m) = g.mcid
                && !g.artifact
            {
                by_mc.entry((i, m)).or_default().push(g);
            }
        }
    }
    let used: HashSet<(usize, i64)> = structure::used(nodes)
        .keys()
        .filter_map(|(p, m)| index.get(p).map(|i| (*i, *m)))
        .collect();
    let mut out: Vec<Page> = pages
        .iter()
        .map(|p| Page {
            cut: p.cut,
            ..Page::default()
        })
        .collect();
    // The text of a run of segments, and whether any of it is hidden-only `/ActualText`.
    let text_of =
        |segs: &[Seg], page: &mut Option<usize>, hidden_out: &mut Vec<(usize, Text)>| -> Text {
            let mut lines: Vec<Line> = Vec::new();
            // Consecutive marked content on one page is laid out together, by position.
            let mut run: Vec<&Glyph> = Vec::new();
            let mut run_page: Option<usize> = None;
            let flush = |run: &mut Vec<&Glyph>, run_page: Option<usize>, lines: &mut Vec<Line>| {
                if let Some(pi) = run_page
                    && !run.is_empty()
                {
                    lines.extend(layout::lines(run, &pages[pi].links));
                }
                run.clear();
            };
            for s in segs {
                match s {
                    Seg::Mc((pid, m)) => {
                        let Some(&pi) = index.get(pid) else { continue };
                        page.get_or_insert(pi);
                        if run_page != Some(pi) {
                            flush(&mut run, run_page, &mut lines);
                            run_page = Some(pi);
                        }
                        if let Some(v) = by_mc.get(&(pi, *m)) {
                            run.extend(v.iter().copied().filter(|g| !g.hidden));
                        }
                    }
                    Seg::Text(t, covered) => {
                        flush(&mut run, run_page, &mut lines);
                        let gs: Vec<&Glyph> = covered
                            .iter()
                            .filter_map(|(pid, m)| index.get(pid).map(|pi| (*pi, *m)))
                            .flat_map(|k| by_mc.get(&k).into_iter().flatten().copied())
                            .collect();
                        let pi = covered.iter().find_map(|(pid, _)| index.get(pid).copied());
                        if let Some(pi) = pi {
                            page.get_or_insert(pi);
                        }
                        let text = vec![Run {
                            text: t.clone(),
                            link: None,
                        }];
                        if !gs.is_empty() && gs.iter().all(|g| g.hidden) {
                            hidden_out.push((pi.unwrap_or(0), text));
                        } else if !covered.is_empty() {
                            lines.push(Line::from_runs(text));
                        }
                    }
                }
            }
            flush(&mut run, run_page, &mut lines);
            layout::join(&lines)
        };
    let mut hidden_tree: Vec<(usize, Text)> = Vec::new();
    for n in nodes {
        let mut page = None;
        let block = match n.kind {
            Kind::Table => {
                let rows: Vec<Vec<Text>> = n
                    .rows
                    .iter()
                    .map(|r| {
                        r.iter()
                            .map(|c| text_of(c, &mut page, &mut hidden_tree))
                            .collect()
                    })
                    .filter(|r: &Vec<Text>| r.iter().any(|c| !c.is_empty()))
                    .collect();
                (!rows.is_empty()).then_some(Block::Table(rows))
            }
            kind => {
                let t = text_of(&n.content, &mut page, &mut hidden_tree);
                match kind {
                    Kind::Figure => {
                        let alt = n.alt.as_ref().map(|a| {
                            vec![Run {
                                text: a.trim().to_string(),
                                link: None,
                            }]
                        });
                        // A figure is shown unless all it draws is hidden text.
                        let drawn_hidden = n.content.iter().any(|s| matches!(s, Seg::Mc(_)))
                            && t.is_empty()
                            && n.content.iter().all(|s| match s {
                                Seg::Mc((pid, m)) => index
                                    .get(pid)
                                    .and_then(|pi| by_mc.get(&(*pi, *m)))
                                    .is_some_and(|gs| {
                                        !gs.is_empty() && gs.iter().all(|g| g.hidden)
                                    }),
                                Seg::Text(..) => false,
                            });
                        match (alt, drawn_hidden) {
                            (Some(a), true) => {
                                hidden_tree.push((page.unwrap_or(0), a));
                                None
                            }
                            (Some(a), false) => Some(Block::Figure(a)),
                            (None, _) => (!t.is_empty()).then_some(Block::Figure(t)),
                        }
                    }
                    _ if t.is_empty() => None,
                    Kind::Heading(l) => Some(Block::Heading(l, t)),
                    Kind::Item => Some(Block::Item(t)),
                    _ => Some(Block::Paragraph(t)),
                }
            }
        };
        if let (Some(b), Some(p)) = (block, page) {
            out[p].blocks.push(b);
        }
    }
    // What the tree leaves out: laid out as an untagged page and appended; artifacts as
    // furniture; hidden text kept apart.
    let mut leftovers: Vec<Vec<Line>> = Vec::new();
    for (i, p) in pages.iter().enumerate() {
        let free: Vec<&Glyph> = p
            .glyphs
            .iter()
            .filter(|g| {
                !g.hidden
                    && !g.rotated
                    && !g.artifact
                    && g.mcid.is_none_or(|m| !used.contains(&(i, m)))
            })
            .collect();
        leftovers.push(layout::lines(&free, &p.links));
        let art: Vec<&Glyph> = p
            .glyphs
            .iter()
            .filter(|g| g.artifact && !g.hidden)
            .collect();
        out[i].furniture = texts(&layout::lines(&art, &p.links));
    }
    let refs: Vec<&Line> = leftovers.iter().flatten().collect();
    let headings = Headings::new(&refs, outline);
    for (i, p) in pages.iter().enumerate() {
        let rot: Vec<&Glyph> = p
            .glyphs
            .iter()
            .filter(|g| {
                g.rotated
                    && !g.hidden
                    && !g.artifact
                    && g.mcid.is_none_or(|m| !used.contains(&(i, m)))
            })
            .collect();
        let hidden: Vec<&Glyph> = p.glyphs.iter().filter(|g| g.hidden).collect();
        let mut page = std::mem::take(&mut out[i]);
        free_layout(p, &leftovers[i], &headings, &rot, &hidden, &mut page);
        out[i] = page;
    }
    for (p, t) in hidden_tree {
        if let Some(page) = out.get_mut(p) {
            page.blocks.push(Block::Hidden(t));
        }
    }
    out
}
