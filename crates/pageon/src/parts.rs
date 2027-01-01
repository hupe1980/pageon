//! A text longer than the budget is read in parts: each ends where a block ends and names the
//! position at which the next begins. Nothing is left out between two parts.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use pageon_agent::Budget;

use crate::Surface;
use crate::markdown::{COLLAPSED, END, HIDDEN, LEFT_OUT, bare};

/// Starts the last line of a part that is not the end.
pub(crate) const MORE: &str = "@more ";

/// The last lines of a view (`@left-out`, `@more`) in the words of the caller. Page text cannot
/// write them.
pub fn worded(mut view: String, surface: Surface) -> String {
    let words: &[(&str, &str)] = match surface {
        Surface::Rust => return view,
        Surface::Cli => &[
            (": from=", ": --from "),
            ("whole_page", "--whole-page"),
            ("options hidden", "options --hidden"),
            (", hidden", ", --hidden"),
        ],
        Surface::Mcp => &[(": from=", ": from "), ("the ax view", "browser_observe")],
        Surface::Python => &[(": from=", ": from_="), ("the ax view", "tab.observe()")],
        Surface::TypeScript => &[
            (": from=", ": from: "),
            ("whole_page", "wholePage"),
            ("the ax view", "tab.observe()"),
        ],
    };
    let mut end = view.len();
    for _ in 0..2 {
        let start = view[..end].rfind('\n').map_or(0, |i| i + 1);
        let line = &view[start..end];
        if !(line.starts_with(MORE) || line.starts_with(LEFT_OUT)) {
            break;
        }
        let said = words
            .iter()
            .fold(line.to_owned(), |l, (a, b)| l.replace(a, b));
        view.replace_range(start..end, &said);
        end = view[..start].trim_end().len();
    }
    view
}

/// A text to read in parts.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Whole {
    /// The line over each part.
    pub header: String,
    pub body: String,
    /// The body is pageon's Markdown: links between NULs, code fences, tables and marks stay
    /// whole. Plain text has none.
    pub markup: bool,
    /// The addresses of the links, by ref.
    pub definitions: Option<HashMap<String, String>>,
    /// Where in the body begins what the page does not show.
    pub hidden_at: Option<usize>,
    /// The line under the first part that counts what the view does not hold.
    pub count: Option<String>,
}

/// A position where a part may end.
#[derive(Clone, Copy)]
struct Cut {
    at: usize,
    /// In a code block: where its opening line starts.
    fence: Option<usize>,
}

impl Whole {
    /// The part at `from`, within `budget`. A position inside a block is moved to its start.
    pub(crate) fn part(&self, budget: Budget, from: usize) -> String {
        if self.body.is_empty() {
            return self.rendered(None);
        }
        let len = self.body.len();
        if from >= len {
            let sep = if self.header.is_empty() { "" } else { "\n\n" };
            return format!(
                "{}{sep}{MORE}nothing is left: the text ends at {len}",
                self.header
            );
        }
        let cuts = self.cuts(budget);
        let first = cuts.partition_point(|c| c.at <= from) - 1;
        let start = cuts[first];
        let fits = |n: usize| {
            let text = self.rendered(Some((start, cuts[n])));
            (budget.count(&text) <= budget.max_tokens).then_some(text)
        };
        // To count a part takes longest, so the first guess is good: the blocks that fit when
        // each is counted alone. From there in growing steps, then halving.
        let mut left = budget.max_tokens.saturating_sub(budget.count(&self.header));
        let alone = cuts[first..].windows(2).take_while(|w| {
            let tokens = budget.count(&self.body[w[0].at..w[1].at]);
            let fit = tokens <= left;
            left = left.saturating_sub(tokens);
            fit
        });
        let mut n = first + alone.count().max(1);
        let (mut low, mut high, mut best) = (first, cuts.len() - 1, None);
        let (mut step, mut over) = (1, false);
        while low < high {
            if let Some(text) = fits(n) {
                (best, low) = (Some(text), n);
            } else {
                (high, over) = (n - 1, true);
            }
            n = match (&best, over) {
                (Some(_), true) => low + (high - low).div_ceil(2),
                (Some(_), false) => (low + step).min(high),
                (None, _) => (high + 1)
                    .saturating_sub(step)
                    .clamp(low + 1, high.max(low + 1)),
            };
            step *= 2;
        }
        let Some(best) = best else {
            // Not even one block: say so, and where to go on.
            let next = cuts[first + 1].at;
            let note = "one block is too long for this budget";
            let text = format!("{}\n\n… {note}\n\n{}", self.header, self.more(next));
            return if budget.count(&text) <= budget.max_tokens {
                text
            } else {
                self.header.clone()
            };
        };
        // A code block is not torn when most of the part comes before it.
        if let Some(open) = cuts[low].fence
            && open > start.at
            && (open - start.at) * 2 >= cuts[low].at - start.at
        {
            let n = cuts.partition_point(|c| c.at <= open) - 1;
            if n > first {
                return self.rendered(Some((start, cuts[n])));
            }
        }
        best
    }

    /// Where parts may end, from 0 to the end of the body.
    fn cuts(&self, budget: Budget) -> Vec<Cut> {
        let width = (budget.max_tokens / 8).clamp(16, 512);
        // A line stays whole unless it would take a quarter of the part, a table row unless it
        // would take half of it.
        let line_most = budget.max_tokens.max(64);
        let row_most = line_most.saturating_mul(2);
        let mut cuts = vec![Cut { at: 0, fence: None }];
        let mut offset = 0;
        let mut open: Option<(usize, &str)> = None;
        // A mark stands with what follows it, a table's head with its first row.
        let marked = self.hidden_at.map(|at| at + 1..at + HIDDEN.len() + 2);
        let mut rows = 0;
        for line in self.body.split_inclusive('\n') {
            let marker = if self.markup { bare(line) } else { "" };
            rows = if marker.starts_with('|') { rows + 1 } else { 0 };
            let end = offset + line.len();
            match open {
                Some((_, fence)) if marker == fence => {
                    open = None;
                    // The closing line belongs to the last line of code.
                    if cuts
                        .last()
                        .is_some_and(|c| c.at == offset && c.fence.is_some())
                    {
                        cuts.pop();
                    }
                }
                Some((at, _)) if line.len() > line_most => {
                    self.within(&mut cuts, offset, line, width, Some(at));
                }
                Some(_) => {}
                None if marker.starts_with("```") => {
                    open = Some((offset, marker));
                    offset = end;
                    continue;
                }
                None if marker.starts_with(COLLAPSED) || marker == HIDDEN => {}
                None if line.len() > if rows > 0 { row_most } else { line_most } => {
                    self.within(&mut cuts, offset, line, width, None);
                }
                None => {}
            }
            offset = end;
            if matches!(rows, 1 | 2) || marked.as_ref().is_some_and(|m| m.contains(&offset)) {
                continue;
            }
            cuts.push(Cut {
                at: offset,
                fence: open.map(|(at, _)| at),
            });
        }
        if cuts.last().is_some_and(|c| c.at < offset) {
            cuts.push(Cut {
                at: offset,
                fence: None,
            });
        }
        cuts
    }

    /// Cuts inside a line, about every `width` bytes: at spaces, never in a link or in inline code.
    fn within(
        &self,
        cuts: &mut Vec<Cut>,
        offset: usize,
        line: &str,
        width: usize,
        fence: Option<usize>,
    ) {
        let plain = !self.markup || fence.is_some();
        let (mut start, mut space) = (0, 0);
        let (mut link, mut escaped, mut code) = (false, false, false);
        for (i, c) in line.char_indices() {
            if !plain {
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
            }
            if c.is_whitespace() {
                space = i;
            }
            if i - start >= width {
                start = if space > start { space } else { i };
                cuts.push(Cut {
                    at: offset + start,
                    fence,
                });
            }
        }
    }

    /// The page text between two cuts, with what it begins and ends inside of said again. All
    /// of it without cuts.
    fn rendered(&self, between: Option<(Cut, Cut)>) -> String {
        let len = self.body.len();
        let (start, end) = between.unwrap_or((
            Cut { at: 0, fence: None },
            Cut {
                at: len,
                fence: None,
            },
        ));
        let text = format!(
            "{}{}{}",
            self.before(start),
            self.body[start.at..end.at].trim_end().trim_start_matches(
                if start.at > 0 && start.fence.is_none() {
                    &['\n', ' '][..]
                } else {
                    &[]
                }
            ),
            self.after(end),
        );
        let mut out = self.header.clone();
        let mut add = |piece: &str| {
            if !piece.is_empty() {
                if !out.is_empty() {
                    out.push_str("\n\n");
                }
                out.push_str(piece);
            }
        };
        if self.markup {
            let (text, urls) = self.addressed(&text);
            add(&text);
            add(&urls);
        } else {
            add(&text);
        }
        if start.at == 0 {
            add(self.count.as_deref().unwrap_or_default());
        }
        if end.at < len {
            add(&self.more(end.at));
        }
        out
    }

    /// `text` without the marks around links, and the addresses of those links.
    fn addressed(&self, text: &str) -> (String, String) {
        let (mut out, mut urls) = (String::with_capacity(text.len()), String::new());
        let mut seen = HashSet::new();
        for (i, token) in text.split('\0').enumerate() {
            out.push_str(token);
            if i % 2 == 1
                && let Some(map) = &self.definitions
                && let Some((_, label)) = token.rsplit_once("][")
                && let Some(r) = label.strip_suffix(']')
                && let Some(url) = map.get(r)
                && seen.insert(r)
            {
                let sep = if urls.is_empty() { "" } else { "\n" };
                let _ = write!(urls, "{sep}[{r}]: {url}");
            }
        }
        (out, urls)
    }

    fn more(&self, at: usize) -> String {
        let len = self.body.len();
        let left = ((len - at) * 100).div_ceil(len);
        format!("{MORE}{left} % of the text is left: from={at}")
    }

    /// The marks and lines a part at `start` begins inside of.
    fn before(&self, start: Cut) -> String {
        let mut out = String::new();
        if start.at == 0 || !self.markup {
            return out;
        }
        let hidden = self.hidden_at.filter(|&h| h < start.at);
        if hidden.is_some() {
            out.push_str(HIDDEN);
            out.push_str("\n\n");
        }
        let open = collapsed_levels(&self.body[hidden.unwrap_or(0)..start.at]);
        out.push_str(&format!("{COLLAPSED}\n").repeat(open));
        if let Some(at) = start.fence {
            out.push_str(&self.fence(at));
            out.push('\n');
        } else if !self.body[..start.at].ends_with('\n') {
            // In the middle of a line, which must not pass for one of the engine's.
            out.push_str("… ");
        } else if bare(self.line_at(start.at)).starts_with('|') {
            out.push_str(&self.table_head(start.at));
        }
        out
    }

    /// What closes a part that ends at `end`.
    fn after(&self, end: Cut) -> String {
        let mut out = String::new();
        if end.at == self.body.len() || !self.markup {
            return out;
        }
        if let Some(at) = end.fence {
            out.push('\n');
            out.push_str(&self.fence(at));
        } else if !self.body[..end.at].ends_with('\n') {
            out.push_str(" …");
        }
        let from = self.hidden_at.filter(|&h| h < end.at).unwrap_or(0);
        out.push_str(&format!("\n{END}").repeat(collapsed_levels(&self.body[from..end.at])));
        out
    }

    fn line_at(&self, at: usize) -> &str {
        self.body[at..].lines().next().unwrap_or_default()
    }

    /// The opening line of the code block at `at`, in the item of a list as one of its lines.
    fn fence(&self, at: usize) -> String {
        let line = self.line_at(at);
        let lead = line.len() - line.trim_start_matches(|c| c != '`').len();
        let lead = line[..lead].chars();
        let lead: String = lead.map(|c| if c == '>' { c } else { ' ' }).collect();
        format!("{lead}{}", line.trim_start_matches(|c| c != '`'))
    }

    /// The head of the table whose row starts at `at`: columns keep their names in every part.
    fn table_head(&self, at: usize) -> String {
        let is_row = |l: &str| bare(l).starts_with('|');
        let rows = self.body[..at].split_inclusive('\n').rev();
        let above: usize = rows.take_while(|l| is_row(l)).map(str::len).sum();
        let mut head = self.body[at - above..at].split_inclusive('\n');
        match (head.next(), head.next()) {
            (Some(names), Some(rule)) if bare(rule).chars().all(|c| "|-: ".contains(c)) => {
                format!("{names}{rule}")
            }
            _ => String::new(),
        }
    }
}

/// How many collapsed parts are open at the end of `body`. A line of code is no mark.
fn collapsed_levels(body: &str) -> usize {
    let (mut levels, mut fence) = (0usize, "");
    for line in body.lines() {
        let mark = bare(line);
        if !fence.is_empty() {
            if mark == fence {
                fence = "";
            }
        } else if mark.starts_with("```") {
            fence = mark;
        } else if mark == END {
            levels = levels.saturating_sub(1);
        } else if mark.starts_with(COLLAPSED) && !line.trim_start().starts_with('-') {
            // An item of a list that is collapsed ends with the item.
            levels += 1;
        }
    }
    levels
}
