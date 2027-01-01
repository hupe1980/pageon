//! Tables: which cells are one row, where a cell is in its table, and empty cells.

use super::*;

/// The place of a line in a table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Cell {
    /// The row's accessibility node (frame, index).
    pub(crate) row: (usize, usize),
    pub(super) column: u16,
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
pub(super) const MAX_ROW: usize = 40;

/// Lets go of the rows that are more than texts and controls side by side: a table that
/// arranges a page is listed line by line.
pub(super) fn keep_rows(lines: &mut [Line]) {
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
pub(super) fn units(lines: &[Line]) -> Vec<std::ops::Range<usize>> {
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

pub(super) fn in_row(line: &Line, cell: Cell) -> bool {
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

/// A grid whose cells a person can use, unlike those of a table.
pub(super) struct Grid {
    /// It says that nothing can be entered.
    pub(super) readonly: bool,
    /// What its column headers say, by position.
    columns: Vec<String>,
    /// How many empty cells it had so far.
    pub(super) empty: usize,
    /// The row looked at last: its node, its cells and its header.
    row: (usize, Vec<usize>, String),
}

/// Empty cells of a grid that are lines of their own.
pub(super) const MAX_EMPTY: usize = 30;

impl Grid {
    pub(super) fn of(frame: &crate::page::FramePage, ax: usize) -> Self {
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
    pub(super) fn place(&mut self, frame: &crate::page::FramePage, ax: usize) -> String {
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
pub(super) const CELLS: [&str; 4] = ["gridcell", "cell", "columnheader", "rowheader"];

/// Most columns a cell spans, as in HTML.
pub(super) const MAX_SPAN: usize = 1000;

/// The place of each cell of the table at `ax`. A cell that spans rows takes its place in each.
pub(super) fn places_in(
    frame: &crate::page::FramePage,
    f: usize,
    ax: usize,
) -> HashMap<usize, Cell> {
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
