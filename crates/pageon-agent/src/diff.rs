//! Structured diffs between observations. Applying a diff to the
//! previous observation reproduces the next one exactly.

use std::collections::{HashMap, HashSet};

use crate::ax::{Line, row_text};
use crate::quote::{clip, quote};

/// One diff operation.
#[derive(Debug, Clone, PartialEq)]
pub enum Op {
    /// Insert `line` after the line keyed `after` (`None` = at the start).
    Add {
        /// The new line.
        line: Line,
        /// Key of the preceding line.
        after: Option<String>,
    },
    /// Remove the line with this key.
    Remove {
        /// Key.
        key: String,
    },
    /// Replace the line with the same key.
    Change {
        /// The new line.
        line: Line,
    },
}

/// Computes the operations turning `old` into `new`. Keys must be unique within each list.
pub fn diff(old: &[Line], new: &[Line]) -> Vec<Op> {
    let old_pos: HashMap<&str, usize> = old
        .iter()
        .enumerate()
        .map(|(i, l)| (l.key.as_str(), i))
        .collect();
    // Common lines in new order, and the longest run that keeps old order (kept in place).
    let common: Vec<(usize, usize)> = new
        .iter()
        .enumerate()
        .filter_map(|(j, l)| old_pos.get(l.key.as_str()).map(|&i| (j, i)))
        .collect();
    let stay: HashSet<usize> = lis(&common.iter().map(|&(_, i)| i).collect::<Vec<_>>())
        .into_iter()
        .map(|k| common[k].0)
        .collect();
    // Gone lines and moved ones, which are added again at their new place.
    let kept: HashSet<&str> = stay.iter().map(|&j| new[j].key.as_str()).collect();
    let mut ops: Vec<Op> = old
        .iter()
        .filter(|l| !kept.contains(l.key.as_str()))
        .map(|l| Op::Remove { key: l.key.clone() })
        .collect();
    for (j, l) in new.iter().enumerate() {
        let after = (j > 0).then(|| new[j - 1].key.clone());
        if stay.contains(&j) {
            let o = &old[old_pos[l.key.as_str()]];
            if o.text != l.text || o.depth != l.depth || o.kind != l.kind {
                ops.push(Op::Change { line: l.clone() });
            }
        } else {
            ops.push(Op::Add {
                line: l.clone(),
                after,
            });
        }
    }
    ops
}

/// Applies `ops` to `old`.
pub fn apply(old: &[Line], ops: &[Op]) -> Vec<Line> {
    let mut out: Vec<Line> = old.to_vec();
    for op in ops {
        match op {
            Op::Remove { key } => out.retain(|l| &l.key != key),
            Op::Change { line } => {
                if let Some(l) = out.iter_mut().find(|l| l.key == line.key) {
                    *l = line.clone();
                }
            }
            Op::Add { line, after } => {
                let at = match after {
                    None => 0,
                    Some(k) => out
                        .iter()
                        .position(|l| &l.key == k)
                        .map_or(out.len(), |p| p + 1),
                };
                out.insert(at, line.clone());
            }
        }
    }
    out
}

/// Most refs named in the line of what the budget left out.
const MAX_LEFT_OUT: usize = 12;
/// Most characters of an old text, and of a text that stands for a place.
const MAX_WAS: usize = 80;
const MAX_PLACE: usize = 24;

/// The page text of a line without its quotes and escapes.
fn said(line: &str) -> Option<String> {
    let from = &line[line.find('"')?..];
    let mut texts = serde_json::Deserializer::from_str(from).into_iter::<String>();
    texts.next()?.ok()
}

/// ` was:"…"`: what a line without a ref said before. Of a long text, the part around the
/// first difference.
fn was(old: &str, new: &str) -> Option<String> {
    let (old, new) = (said(old)?, said(new)?);
    if old == new {
        return None;
    }
    let mut from = 0;
    if old.chars().count() > MAX_WAS {
        let same = old.chars().zip(new.chars()).take_while(|(a, b)| a == b);
        from = same.count().saturating_sub(MAX_PLACE / 2);
    }
    let part: String = old.chars().skip(from).collect();
    let cut = if from > 0 { "…" } else { "" };
    let part = format!("{cut}{}", clip(&part, MAX_WAS));
    Some(format!(" was:{}", quote(&part)))
}

/// Names places in a page for the agent.
struct Places<'a> {
    page: &'a [Line],
    /// How often each text is on the page.
    texts: HashMap<&'a str, usize>,
}

impl<'a> Places<'a> {
    fn new(page: &'a [Line]) -> Self {
        let mut texts = HashMap::new();
        for l in page {
            *texts.entry(l.text.as_str()).or_insert(0) += 1;
        }
        Self { page, texts }
    }

    /// The nearest line at `at` or before it that an agent can tell from the others: its ref,
    /// or a text that is on the page once.
    fn at(&self, at: usize) -> Option<String> {
        self.page[..=at].iter().rev().find_map(|l| {
            if l.key.starts_with('e') {
                return Some(l.key.clone());
            }
            let own = self.texts.get(l.text.as_str()) == Some(&1);
            let text = said(&l.text).filter(|t| own && !t.is_empty())?;
            Some(quote(&clip(&text, MAX_PLACE)))
        })
    }

    fn after(&self, key: &str) -> String {
        let at = self.page.iter().position(|l| l.key == key);
        at.and_then(|i| self.at(i)).unwrap_or_else(|| "^".into())
    }

    fn before(&self, key: &str) -> String {
        let at = self.page.iter().position(|l| l.key == key);
        let at = at.and_then(|i| i.checked_sub(1));
        at.and_then(|i| self.at(i)).unwrap_or_else(|| "^".into())
    }
}

/// Renders a diff for the agent (`@diff v<a>→v<b>` with `+`, `-` and `~` lines). `page` is
/// every line of the new page: a line that is there, and only did not fit, is not said to be
/// gone, and the last line names it. Nor are the lines with the keys `behind` gone: a layer is
/// over them, and has its own line.
pub fn render(
    (from, to): (u64, u64),
    ops: &[Op],
    old: &[Line],
    page: &[Line],
    behind: &HashSet<String>,
) -> String {
    let mut out = format!("@diff v{from}→v{to}");
    if ops.is_empty() {
        out.push_str(" no change");
        return out;
    }
    let places = std::cell::LazyCell::new(|| Places::new(page));
    // The key of the line written last, when it is one that was added.
    let mut last: Option<&str> = None;
    let there: HashSet<&str> = page.iter().map(|l| l.key.as_str()).collect();
    let added: HashSet<&str> = ops
        .iter()
        .filter_map(|op| match op {
            Op::Add { line, .. } => Some(line.key.as_str()),
            _ => None,
        })
        .collect();
    let texts: HashMap<&str, &str> = old
        .iter()
        .map(|l| (l.key.as_str(), l.text.as_str()))
        .collect();
    let focus_moved = ops.iter().any(|op| match op {
        Op::Add { line, .. } | Op::Change { line } => unfocused(&line.text).is_some(),
        Op::Remove { .. } => false,
    });
    let removed: HashSet<&str> = ops
        .iter()
        .filter_map(|op| match op {
            Op::Remove { key } => Some(key.as_str()),
            _ => None,
        })
        .collect();
    let new_rows = rows(page);
    // Rows that went as a whole.
    let mut gone_rows = rows(old);
    gone_rows.retain(|_, row| {
        let gone = |l: &Line| {
            let key = l.key.as_str();
            removed.contains(key) && !there.contains(key) && !behind.contains(key)
        };
        row.iter().all(gone)
    });
    let old_rows: HashMap<&str, (usize, usize)> = old
        .iter()
        .filter_map(|l| Some((l.key.as_str(), l.cell?.row)))
        .collect();
    // The line written last names refs that went.
    let mut naming = false;
    // Lines of a row that was written as a whole.
    let mut written = 0;
    let (mut refs, mut left_out) = (Vec::new(), 0);
    // Refs by what covers them now; `None`: nothing does any more.
    let mut covers: Vec<(Option<&str>, Vec<&str>)> = Vec::new();
    for (i, op) in ops.iter().enumerate() {
        if written > 0 {
            written -= 1;
            continue;
        }
        if let Op::Remove { key } = op
            && behind.contains(key.strip_prefix("in:").unwrap_or(key))
        {
            continue;
        }
        if let Op::Change { line } = op
            && line.key.starts_with('e')
            && let Some(before) = texts.get(line.key.as_str())
            && *before != line.text
        {
            let ((was, _), (is, cover)) = (uncovered(before), uncovered(&line.text));
            if was == is {
                match covers.iter_mut().find(|c| c.0 == cover) {
                    Some((_, refs)) => refs.push(&line.key),
                    None => covers.push((cover, vec![&line.key])),
                }
                continue;
            }
        }
        // Another line says that it has the focus now.
        if let Op::Change { line } = op
            && focus_moved
            && texts
                .get(line.key.as_str())
                .copied()
                .and_then(unfocused)
                .as_deref()
                == Some(line.text.as_str())
        {
            continue;
        }
        if let Op::Remove { key } = op
            && there.contains(key.as_str())
            && !added.contains(key.as_str())
        {
            left_out += 1;
            if key.starts_with('e') && refs.len() < MAX_LEFT_OUT {
                refs.push(key.as_str());
            }
            continue;
        }
        if let Op::Remove { key } = op {
            let row = old_rows.get(key.as_str());
            let row = row.and_then(|id| gone_rows.get(id));
            let is_ref = key.starts_with('e');
            let text = match row {
                _ if is_ref => key.clone(),
                // Its refs, or one line, say that it went.
                Some(row) if row.iter().any(|l| l.key.starts_with('e')) => continue,
                Some(row) if row[0].key != *key => continue,
                Some(row) => row_text(row),
                None => texts.get(key.as_str()).copied().unwrap_or(key).to_string(),
            };
            out.push_str(if is_ref && naming { " " } else { "\n- " });
            out.push_str(&text);
            naming = is_ref;
            last = None;
            continue;
        }
        naming = false;
        out.push('\n');
        let mut end = op;
        match op {
            Op::Add { line, after } => {
                let row = line.cell.and_then(|c| new_rows.get(&c.row));
                let row = row.filter(|row| {
                    ops[i..].len() >= row.len()
                        && ops[i..]
                            .iter()
                            .zip(row.iter())
                            .all(|(op, l)| matches!(op, Op::Add { line, .. } if line.key == l.key))
                });
                match row {
                    Some(row) => {
                        written = row.len() - 1;
                        end = &ops[i + written];
                        out.push_str(&format!("+ {}", row_text(row)));
                    }
                    None => out.push_str(&format!("+ {}", line.text)),
                }
                match after {
                    None => out.push_str(" after:^"),
                    // It follows the line above.
                    Some(k) if last == Some(k) => {}
                    Some(k) if k.starts_with('e') => out.push_str(&format!(" after:{k}")),
                    Some(k) => out.push_str(&format!(" after:{}", places.after(k))),
                }
            }
            Op::Remove { .. } => {}
            Op::Change { line } => {
                out.push_str(&format!("~ {}", line.text));
                if !line.key.starts_with('e')
                    && let Some(old) = texts.get(line.key.as_str())
                    && let Some(was) = was(old, &line.text)
                {
                    out.push_str(&format!("{was} after:{}", places.before(&line.key)));
                }
            }
        }
        last = match end {
            Op::Add { line, .. } => Some(line.key.as_str()),
            _ => None,
        };
    }
    for (cover, refs) in covers {
        out.push_str(&format!("\n@{}:", cover.unwrap_or("uncovered")));
        for r in refs.iter().take(MAX_LEFT_OUT) {
            out.push(' ');
            out.push_str(r);
        }
        if refs.len() > MAX_LEFT_OUT {
            out.push_str(&format!(" +{}", refs.len() - MAX_LEFT_OUT));
        }
    }
    if left_out > 0 {
        out.push_str("\n@left-out by the budget, still on the page:");
        for r in &refs {
            out.push(' ');
            out.push_str(r);
        }
        match (refs.len(), left_out - refs.len()) {
            (_, 0) => {}
            (0, more) => out.push_str(&format!(" {more} line(s)")),
            (_, more) => out.push_str(&format!(" +{more}")),
        }
    }
    out
}

/// The rows of a page that are one line each.
fn rows(page: &[Line]) -> HashMap<(usize, usize), &[Line]> {
    let mut out = HashMap::new();
    let id = |l: &Line| l.cell.map(|c| c.row);
    for row in page.chunk_by(|a, b| a.cell.is_some() && id(a) == id(b)) {
        if let Some(id) = id(&row[0]) {
            out.insert(id, row);
        }
    }
    out
}

/// In how many places of the page `ops` add or change lines: lines that follow each other are
/// one place.
pub(crate) fn places(new: &[Line], ops: &[Op]) -> usize {
    let touched: HashSet<&str> = ops
        .iter()
        .filter_map(|op| match op {
            Op::Add { line, .. } | Op::Change { line } => Some(line.key.as_str()),
            Op::Remove { .. } => None,
        })
        .collect();
    let on: Vec<bool> = new
        .iter()
        .map(|l| touched.contains(l.key.as_str()))
        .collect();
    on.iter()
        .enumerate()
        .filter(|&(i, &on_here)| on_here && (i == 0 || !on[i - 1]))
        .count()
}

/// The text of a line without its focus; `None` when it has none. A name is quoted, so page
/// text cannot say it.
fn unfocused(text: &str) -> Option<String> {
    let (before, after) = text.rsplit_once(" focused")?;
    let own = (after.is_empty() || after.starts_with(' ')) && !after.contains('"');
    own.then(|| format!("{before}{after}"))
}

/// The text of a line without what covers it, and that (`covered`, `covered-by:e5`). A name is
/// quoted, so page text cannot say it.
fn uncovered(text: &str) -> (String, Option<&str>) {
    let Some((before, after)) = text.rsplit_once(" covered") else {
        return (text.to_string(), None);
    };
    let end = after.find(' ').unwrap_or(after.len());
    let own = after.is_empty() || after.starts_with(' ') || after.starts_with("-by:e");
    if !own || after.contains('"') {
        return (text.to_string(), None);
    }
    let from = before.len() + 1;
    let cover = &text[from..from + "covered".len() + end];
    (format!("{before}{}", &after[end..]), Some(cover))
}

/// Longest increasing subsequence; returns indexes into `xs`.
fn lis(xs: &[usize]) -> Vec<usize> {
    let mut tails: Vec<usize> = Vec::new();
    let mut prev = vec![usize::MAX; xs.len()];
    for (i, &x) in xs.iter().enumerate() {
        let p = tails.partition_point(|&t| xs[t] < x);
        if p > 0 {
            prev[i] = tails[p - 1];
        }
        if p == tails.len() {
            tails.push(i);
        } else {
            tails[p] = i;
        }
    }
    let mut out = Vec::new();
    let mut k = tails.last().copied().unwrap_or(usize::MAX);
    while k != usize::MAX {
        out.push(k);
        k = prev[k];
    }
    out.reverse();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ax::LineKind;

    fn l(key: &str, text: &str) -> Line {
        let mut line = Line::test_default();
        line.key = key.into();
        line.kind = LineKind::Element;
        line.role = "button".into();
        line.priority = 2;
        line.text = text.into();
        line
    }

    #[test]
    fn apply_reproduces_new() {
        let old = vec![l("e1", "a"), l("e2", "b"), l("e3", "c"), l("t:x", "t")];
        let new = vec![l("e3", "c"), l("e1", "a!"), l("e4", "d"), l("t:x", "t")];
        let ops = diff(&old, &new);
        assert_eq!(apply(&old, &ops), new);
        assert!(!render((1, 2), &ops, &old, &new, &HashSet::new()).is_empty());
    }

    #[test]
    fn a_line_without_a_ref_says_what_it_was_and_where() {
        let text = |k: &str, t: &str| l(k, &format!("text {}", quote(t)));
        let row = |n: u32, state: &str| {
            [
                text(&format!("t:n{n}"), &format!("Order {n}")),
                text(&format!("t:s{n}"), state),
            ]
        };
        let old = [row(1, "Open"), row(2, "Open"), row(3, "Open")].concat();
        let mut new = [row(1, "Open"), row(2, "Sent"), row(3, "Open")].concat();
        new.push(text("t:a", "Open"));
        new.push(text("t:b", "a \"quote\" after:e1"));
        let none = HashSet::new();
        let ops = diff(&old, &new);
        assert_eq!(
            render((1, 2), &ops, &old, &new, &none),
            "@diff v1→v2\n\
             ~ text \"Sent\" was:\"Open\" after:\"Order 2\"\n\
             + text \"Open\" after:\"Order 3\"\n\
             + text \"a \\\"quote\\\" after:e1\""
        );
        // Of a long text, what is around the difference.
        let long = |w: &str| format!("{}{w}{}", "x".repeat(200), "y".repeat(200));
        let (old, new) = ([text("t:l", &long("one"))], [text("t:l", &long("two"))]);
        let d = render((1, 2), &diff(&old, &new), &old, &new, &none);
        let was = d.split(" was:").nth(1).expect("the old text");
        assert!(was.starts_with("\"…xxxxx") && was.contains("xone"), "{d}");
        assert!(was.chars().count() < 100, "{d}");
        assert!(d.ends_with(" after:^"), "{d}");
    }

    #[test]
    fn what_did_not_fit_is_not_gone() {
        let old = vec![l("e1", "a"), l("e2", "b"), l("e3", "c"), l("t:x", "t")];
        let page = vec![l("e4", "d"), l("e1", "a"), l("e3", "c"), l("t:x", "t")];
        let fitted = &page[..2];
        let out = render((1, 2), &diff(&old, fitted), &old, &page, &HashSet::new());
        assert!(out.contains("\n- e2"), "{out}");
        assert!(!out.contains("- e3"), "{out}");
        assert!(
            out.ends_with("@left-out by the budget, still on the page: e3 +1"),
            "{out}"
        );
        // A line that moved is told by both of its lines.
        let swapped = vec![l("e2", "b"), l("e1", "a")];
        let out = render(
            (1, 2),
            &diff(&old[..2], &swapped),
            &old[..2],
            &swapped,
            &HashSet::new(),
        );
        assert!(!out.contains("@left-out") && out.contains("\n- e"), "{out}");
    }

    #[test]
    fn a_moved_focus_is_one_line() {
        let page = |a: &str, b: &str| {
            vec![
                l("e1", &format!("textbox e1 \"One\"{a}")),
                l("e2", &format!("textbox e2 \"Two\"{b}")),
            ]
        };
        let (first, second) = (page(" focused", ""), page("", " focused"));
        let told =
            |old: &[Line], new: &[Line]| render((1, 2), &diff(old, new), old, new, &HashSet::new());
        assert_eq!(
            told(&first, &second),
            "@diff v1→v2\n~ textbox e2 \"Two\" focused"
        );
        // A focus that is only lost is told, and so is anything else that changed.
        assert!(told(&first, &page("", "")).contains("~ textbox e1 \"One\""));
        let typed = page(" value:\"x\"", " focused");
        assert_eq!(told(&first, &typed).lines().count(), 3);
        // A name that reads so is a name.
        assert_eq!(unfocused("button e3 \"Not focused\""), None);
    }

    #[test]
    fn no_change_is_empty() {
        let old = vec![l("e1", "a")];
        assert!(diff(&old, &old).is_empty());
        assert_eq!(
            render((3, 3), &[], &old, &old, &HashSet::new()),
            "@diff v3→v3 no change"
        );
    }
}
