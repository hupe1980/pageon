//! What of a view fits the budget, and the lines that say what was left out.

use super::*;

/// One line in the place of the empty cells that follow each other: what is written in between
/// stays. A name reaches each of them.
pub(super) fn fold_spare(lines: &[Line]) -> Vec<Line> {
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

#[derive(Default)]
pub(super) struct Omissions<'a> {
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

pub(super) fn assemble(lines: &[Line], keep: &[bool]) -> Vec<Line> {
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

pub(super) fn fix_frames(lines: &[Line], keep: &mut [bool]) {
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
