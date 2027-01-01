//! The caption of a field whose markup does not say it: the text a person sees beside or above
//! it. A guess, and marked as one: `textbox e1 by:"First name"`.

use crate::ax::{Line, LineKind};
use crate::page::{Page, Rect};

/// Most characters of a caption. Longer text explains.
const LENGTH: usize = 80;
/// How far a caption stands from its field at most, in CSS pixels: in a column of captions,
/// over the field, and behind a box to tick.
const BESIDE: f64 = 240.0;
const ABOVE: f64 = 24.0;
const BEHIND: f64 = 40.0;
/// A caption may reach this much over the edge of its field.
const OVER: f64 = 4.0;

const FIELDS: &[&str] = &[
    "textbox",
    "searchbox",
    "combobox",
    "listbox",
    "spinbutton",
    "slider",
    "file",
    "date",
    "datetime",
    "time",
    "color",
];
const TICKED: &[&str] = &["checkbox", "radio", "switch"];

/// Gives each field without a name its caption. The text has no line of its own then, but for a
/// cell of a table, which keeps its place.
pub(crate) fn give(page: &Page<'_>, lines: &mut Vec<Line>) {
    // Which text, and for which field.
    let mut claims: Vec<(usize, usize)> = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        let role = l.role.as_str();
        let (field, ticked) = (FIELDS.contains(&role), TICKED.contains(&role));
        // A switch made of a `div`: nothing on it says what it turns on.
        let bare = role == "clickable" && l.text.split(' ').count() == 2;
        if l.kind != LineKind::Element || !(field || ticked || bare) || named(l) {
            continue;
        }
        let Some(own) = bounds(page, l) else { continue };
        let before = i.checked_sub(1).filter(|&t| is_caption(lines, t, l));
        let after = Some(i + 1).filter(|&t| ticked && is_caption(lines, t, l));
        // It says what it takes: what stands over it may be anything, such as a total.
        let over = field && !l.text.contains(" ph:\"");
        let fits = |t: usize, most: f64| {
            bounds(page, &lines[t]).is_some_and(|b| same_row(&b, &own) && aside(&b, &own) <= most)
        };
        let text = after.filter(|&t| fits(t, BEHIND)).or_else(|| {
            before.filter(|&t| {
                fits(t, BESIDE)
                    || over
                        && bounds(page, &lines[t]).is_some_and(|b| {
                            let gap = own.y - (b.y + b.h);
                            let in_line = b.x >= own.x - ABOVE && b.x < own.x + own.w;
                            // What went wrong stands close below the field before.
                            let nearer = t
                                .checked_sub(1)
                                .filter(|&p| lines[p].kind == LineKind::Element)
                                .and_then(|p| bounds(page, &lines[p]))
                                .map(|p| b.y - (p.y + p.h))
                                .is_some_and(|above| above >= -OVER && above + 1.0 < gap);
                            in_line && (-OVER..=ABOVE).contains(&gap) && !nearer
                        })
            })
        });
        claims.extend(text.map(|t| (t, i)));
    }
    let mut gone = vec![false; lines.len()];
    for &(t, i) in &claims {
        // A text that two could claim belongs to neither.
        if claims.iter().filter(|c| c.0 == t).count() > 1 {
            continue;
        }
        let said = lines[t].text["text ".len()..].to_owned();
        let l = &mut lines[i];
        let at = l.role.len() + 1 + l.key.len();
        let Some(rest) = l.text.get(at..) else {
            continue;
        };
        // A guess from the markup is worth less than what stands there.
        let rest = match rest.strip_prefix(" hint:") {
            Some(r) => r.find(' ').map_or("", |n| &r[n..]),
            None => rest,
        };
        l.text = format!("{} {} by:{said}{rest}", l.role, l.key);
        gone[t] = l.cell.is_none() && l.role != "clickable";
    }
    let mut gone = gone.into_iter();
    lines.retain(|_| !gone.next().unwrap_or(false));
}

/// The caption a line got.
pub(crate) fn of(l: &Line) -> Option<String> {
    let at = l.role.len() + 1 + l.key.len();
    let said = l.text.get(at..)?.strip_prefix(" by:")?;
    let mut said = serde_json::Deserializer::from_str(said).into_iter();
    said.next()?.ok()
}

/// Whether the author named it. A placeholder is an example, not a name.
fn named(l: &Line) -> bool {
    let rest = l.text.split(' ').nth(2).unwrap_or_default();
    rest.starts_with('"') || rest.starts_with("title:")
}

fn is_caption(lines: &[Line], t: usize, of: &Line) -> bool {
    lines.get(t).is_some_and(|l| {
        l.kind == LineKind::Text
            && l.role == "text"
            && l.depth == of.depth
            && l.behind == of.behind
            && l.cell.map(|c| c.row) == of.cell.map(|c| c.row)
            && l.text.chars().count() <= LENGTH + "text \"\"".len()
            && l.text["text ".len()..].chars().any(char::is_alphanumeric)
            // A sentence explains.
            && !l.text.ends_with(".\"")
            && !l.text.ends_with("!\"")
    })
}

fn bounds(page: &Page<'_>, l: &Line) -> Option<Rect> {
    let (f, ax) = l.at?;
    let frame = page.frames.get(f)?;
    let mut d = *frame.by_backend.get(&frame.ax[ax].backend_dom_node_id?)?;
    loop {
        match &frame.dom[d].layout {
            Some(l) if l.bounds.w > 0.0 && l.bounds.h > 0.0 => return Some(l.bounds),
            _ => d = frame.dom[d].parent?,
        }
    }
}

fn same_row(a: &Rect, b: &Rect) -> bool {
    let shared = (a.y + a.h).min(b.y + b.h) - a.y.max(b.y);
    shared >= a.h.min(b.h) / 2.0
}

/// How far `a` is to the left or the right of `b`.
fn aside(a: &Rect, b: &Rect) -> f64 {
    let gap = (b.x - (a.x + a.w)).max(a.x - (b.x + b.w));
    if gap < -OVER { f64::INFINITY } else { gap }
}
