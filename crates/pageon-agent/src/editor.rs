//! Editors that draw their own lines (Monaco, Ace, CodeMirror 5): a field nobody sees takes the
//! keys, and boxes beside it show the text.

use foldhash::HashMap;

use crate::page::{DomNode, Layout};

/// What such editors are made of, by DOM index.
#[derive(Debug, Clone, Default)]
pub struct Editors {
    /// The fields that take the keys.
    fields: Vec<usize>,
    /// The lines a person clicks to put the caret there, in order.
    lines: Vec<usize>,
    /// What stands to the left of a line, and the line: its number, if it is one.
    beside: Vec<(usize, usize)>,
}

/// How far around a field its text is looked for.
const AROUND: usize = 6;
/// The height of a line of text, in pixels.
const LINE: std::ops::RangeInclusive<f64> = 8.0..=60.0;

impl Editors {
    /// Parents come before their children in `dom`.
    pub(crate) fn of(dom: &[DomNode<'_>]) -> Self {
        let unseen: Vec<usize> = (0..dom.len())
            .filter(|&d| takes_keys(&dom[d]) && unseen(dom, d))
            .collect();
        if unseen.is_empty() {
            return Self::default();
        }
        // A page sets the cursor for text over the text of an editor.
        let mut text: Vec<bool> = dom.iter().map(|n| for_text(n) && !takes_keys(n)).collect();
        for d in (0..dom.len()).rev() {
            if let Some(p) = dom[d].parent.filter(|_| text[d]) {
                text[p] = true;
            }
        }
        let mut boxes = vec![None; dom.len()];
        let mut fields = Vec::new();
        for d in unseen {
            let holder = std::iter::successors(dom[d].parent, |&p| dom[p].parent)
                .take(AROUND)
                .find(|&p| dom[p].layout.as_ref().is_some_and(is_box));
            if let Some(p) = holder.filter(|&p| text[p] && !is_page(&dom[p])) {
                fields.push(d);
                boxes[p] = Some(p);
            }
        }
        if fields.is_empty() {
            return Self::default();
        }
        let mut filled = vec![false; dom.len()];
        let mut blocks = vec![false; dom.len()];
        for (d, n) in dom.iter().enumerate() {
            let Some(p) = n.parent else { continue };
            boxes[d] = boxes[d].or(boxes[p]);
            filled[p] = true;
            blocks[p] |= n.node_type == 1 && n.layout.as_ref().is_some_and(is_block);
        }
        let mut lines: Vec<usize> = (0..dom.len())
            .filter(|&d| {
                let n = &dom[d];
                boxes[d].is_some()
                    && !blocks[d]
                    && n.node_type == 1
                    && !takes_keys(n)
                    && for_text(n)
                    && n.layout
                        .as_ref()
                        .is_some_and(|l| is_block(l) && LINE.contains(&l.bounds.h) && !thin(l))
            })
            .collect();
        // Numbers stand beside their lines: where the last box of each row starts.
        let row = |d: usize| {
            let l = dom[d].layout.as_ref()?;
            Some(((boxes[d]?, l.bounds.y.round() as i64), l.bounds))
        };
        let mut last: HashMap<(usize, i64), f64> = HashMap::default();
        for (at, r) in lines.iter().filter_map(|&d| row(d)) {
            let x = last.entry(at).or_insert(r.x);
            *x = x.max(r.x);
        }
        lines.retain(|&d| {
            filled[d] && row(d).is_some_and(|(at, r)| last.get(&at).is_some_and(|&x| x < r.x + r.w))
        });
        let line_at: HashMap<(usize, i64), (usize, f64)> = lines
            .iter()
            .filter_map(|&d| row(d).map(|(at, r)| (at, (d, r.x))))
            .collect();
        let beside = (0..dom.len())
            .filter(|&d| filled[d] && !blocks[d] && lines.binary_search(&d).is_err())
            .filter_map(|d| {
                let (at, r) = row(d)?;
                let &(line, x) = line_at.get(&at)?;
                (d < line && r.x + r.w <= x + 1.0).then_some((d, line))
            })
            .collect();
        Self {
            fields,
            lines,
            beside,
        }
    }

    /// Whether the keys of an editor go to this field.
    pub(crate) fn field(&self, d: usize) -> bool {
        self.fields.binary_search(&d).is_ok()
    }

    /// The line that a text stands to the left of.
    pub(crate) fn line_right_of(&self, dom: &[DomNode<'_>], text: usize) -> Option<usize> {
        if self.beside.is_empty() {
            return None;
        }
        std::iter::successors(dom[text].parent, |&p| dom[p].parent)
            .take(2)
            .find_map(|p| {
                let at = self.beside.binary_search_by_key(&p, |&(d, _)| d).ok()?;
                Some(self.beside[at].1)
            })
    }

    /// Whether this is a line of an editor.
    pub(crate) fn line(&self, d: usize) -> bool {
        self.lines.binary_search(&d).is_ok()
    }
}

fn takes_keys(n: &DomNode<'_>) -> bool {
    n.name == "textarea"
        || n.attr("contenteditable")
            .is_some_and(|v| !v.eq_ignore_ascii_case("false"))
}

fn for_text(n: &DomNode<'_>) -> bool {
    n.layout.as_ref().is_some_and(|l| l.cursor == "text")
}

fn is_block(l: &Layout<'_>) -> bool {
    !l.display.starts_with("inline")
}

fn is_page(n: &DomNode<'_>) -> bool {
    matches!(n.name.as_str(), "body" | "html")
}

/// A box a person can see text in.
fn is_box(l: &Layout<'_>) -> bool {
    l.bounds.w >= 60.0 && l.bounds.h >= 20.0 && l.opacity > 0.01 && l.visibility == "visible"
}

/// Whether a person sees nothing of a field that is there: it is transparent or a few pixels
/// wide, or what holds it is (a field cut off by that is said to be hidden).
fn unseen(dom: &[DomNode<'_>], d: usize) -> bool {
    let gone = |l: &Layout<'_>| l.opacity <= 0.01 || thin(l);
    let of = |i: usize| dom[i].layout.as_ref();
    of(d).is_some_and(|l| {
        l.visibility == "visible" && gone(l) || dom[d].parent.and_then(of).is_some_and(gone)
    })
}

/// As wide as a caret.
fn thin(l: &Layout<'_>) -> bool {
    l.bounds.w <= 5.0 || l.bounds.h <= 5.0
}
