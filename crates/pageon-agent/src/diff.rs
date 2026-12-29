//! Structured diffs between observations. Applying a diff to the
//! previous observation reproduces the next one exactly.

use std::collections::{HashMap, HashSet};

use crate::ax::Line;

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
    let anchor = |after: &Option<String>| match after {
        None => "^".to_string(),
        Some(k) if k.starts_with('e') => k.clone(),
        Some(_) => "·".to_string(),
    };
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
    let (mut refs, mut left_out) = (Vec::new(), 0);
    // Refs by what covers them now; `None`: nothing does any more.
    let mut covers: Vec<(Option<&str>, Vec<&str>)> = Vec::new();
    for op in ops {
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
        out.push('\n');
        match op {
            Op::Add { line, after } => {
                out.push_str(&format!("+ {} after:{}", line.text, anchor(after)))
            }
            Op::Remove { key } => {
                let text = texts.get(key.as_str()).copied().unwrap_or(key);
                if key.starts_with('e') {
                    out.push_str(&format!("- {key}"));
                } else {
                    out.push_str(&format!("- {text}"));
                }
            }
            Op::Change { line } => out.push_str(&format!("~ {}", line.text)),
        }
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
