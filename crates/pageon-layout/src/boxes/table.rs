//! Adapted from Blitz (blitz-dom `layout/table.rs`, MIT OR Apache-2.0).
//!
//! Tables laid out on Taffy's grid: cells are grid items, rows and columns grid tracks.

use std::cell::RefCell;
use std::rc::Rc;

use html5ever::local_name;
use style::Atom;
use style::computed_values::border_collapse::T as BorderCollapse;
use style::computed_values::table_layout::T as TableLayout;
use style::properties::style_structs::Border;
use style::servo_arc::Arc as ServoArc;
use style::typed_om::NumericBaseType;
use style::values::computed::calc::CalcPercentageLeaf;
use style::values::computed::length_percentage::{
    CalcLengthPercentage, CalcNode, ComputedLeaf, Unpacked as UnpackedLengthPercentage,
};
use style::values::computed::table::CaptionSide;
use style::values::computed::{BorderStyle, Length, LengthPercentage};
use style::values::generics::Optional;
use style::values::specified::box_::{DisplayInside, DisplayOutside};
use style_traits::values::specified::AllowedNumericType;
use taffy::{
    DetailedGridInfo, LayoutPartialTree as _, ResolveOrZero, TrackSizingFunction, style_helpers,
};

use super::layout::{Pass, resolve_calc_value};
use super::tree::{BoxId, Kind, Tree};

/// A table's grid as Taffy sees it: the table's cells as its children.
pub(crate) struct TableTreeWrapper<'a, 'p> {
    pub(crate) pass: &'a mut Pass<'p>,
    pub(crate) ctx: Rc<TableContext>,
}

/// A table's grid: its cells, rows and columns. Not `Clone`: `style` may hold pointers into
/// `calc_values`.
pub(crate) struct TableContext {
    pub(crate) style: taffy::Style<Atom>,
    pub(crate) cells: Vec<TableCell>,
    /// In-flow captions belong to the wrapper, outside the row tracks.
    pub(crate) captions: Vec<BoxId>,
    /// Absolutely positioned boxes among the table's row groups and rows: no part of the grid.
    pub(crate) oof_children: Vec<(BoxId, taffy::Position)>,
    pub(crate) rows: Vec<TableRow>,
    pub(crate) columns: Vec<TableColumn>,
    pub(crate) computed_grid_info: RefCell<Option<DetailedGridInfo<Atom>>>,
    pub(crate) border_style: Option<ServoArc<Border>>,
    pub(crate) border_collapse: BorderCollapse,
    /// Storage for the `calc()` track sizes made here: Taffy holds pointers to them.
    #[allow(dead_code)]
    calc_values: Vec<LengthPercentage>,
}

#[derive(Debug, Clone)]
pub(crate) struct TableCell {
    pub(crate) node_id: BoxId,
    /// The row (index into `TableContext::rows`) the cell starts in.
    pub(crate) row: u16,
    /// The column the cell starts in.
    pub(crate) column: u16,
    style: taffy::Style<Atom>,
}

/// The most columns a table is laid out with: page-given spans add up, and the grid counts
/// its lines in 16 bits.
const MAX_COLUMNS: u16 = 10_000;

/// The most rows a table is laid out with (as [`MAX_COLUMNS`]); the rows past them share the
/// last one.
const MAX_ROWS: u16 = 32_000;

/// A `span`, `colspan` or `rowspan` as HTML reads it: a non-negative integer (what follows the digits
/// is ignored), at least 1 and at most `max`.
fn span(value: Option<&str>, max: u16) -> u16 {
    let v = value.unwrap_or_default().trim_ascii_start();
    let v = v.strip_prefix('+').unwrap_or(v);
    let digits = &v[..v.bytes().take_while(u8::is_ascii_digit).count()];
    if digits.is_empty() {
        return 1;
    }
    // Only too many digits fail to parse.
    digits.parse::<u16>().unwrap_or(max).clamp(1, max)
}

/// The column the next cell goes in, as Taffy's dense auto-placement places it (skipping
/// columns still taken by row-spanning cells of earlier rows).
#[derive(Debug, Default)]
struct ColumnCursor {
    col: u16,
    num_columns: u16,
    /// Per column, how many more rows a row-spanning cell takes it.
    rowspans: Vec<u16>,
}

impl ColumnCursor {
    fn start_row(&mut self) {
        self.col = 0;
        for remaining in &mut self.rowspans {
            *remaining = remaining.saturating_sub(1);
        }
    }

    fn next_free(&mut self) -> u16 {
        while self.rowspans.get(self.col as usize).is_some_and(|r| *r > 0) {
            self.col += 1;
        }
        // Cells past the last column share it.
        self.col = self.col.min(MAX_COLUMNS - 1);
        self.col
    }

    fn place(&mut self, colspan: u16, rowspan: u16) {
        let end = self.col.saturating_add(colspan).min(MAX_COLUMNS);
        if self.rowspans.len() < end as usize {
            self.rowspans.resize(end as usize, 0);
        }
        for remaining in &mut self.rowspans[self.col as usize..end as usize] {
            *remaining = rowspan.saturating_sub(1);
        }
        self.col = end;
        self.num_columns = self.num_columns.max(end);
    }
}

#[derive(Debug, Clone)]
pub(crate) struct TableColumn {
    pub(crate) node_id: BoxId,
    /// The column group it is in.
    pub(crate) group: Option<BoxId>,
}

#[derive(Debug, Clone)]
pub(crate) struct TableRow {
    pub(crate) node_id: BoxId,
    /// The row group it is in.
    pub(crate) group: Option<BoxId>,
    /// The row's `height`, when a length.
    pub(crate) height: Option<f32>,
    /// The row, or a cell starting and ending in it, has a length `height`: such rows get no
    /// excess table height while unconstrained rows can take it.
    pub(crate) is_constrained: bool,
}

/// The used width of a border side (a `none`/`hidden` border has none).
fn side_width(width: app_units::Au, style: BorderStyle) -> f32 {
    if style.none_or_hidden() {
        0.0
    } else {
        width.to_f32_px()
    }
}

/// A `calc(<percent> + <length>)` track, its value kept in `calc_values`.
fn percent_plus_length(
    calc_values: &mut Vec<LengthPercentage>,
    percent: f32,
    length: f32,
) -> TrackSizingFunction {
    let node = CalcNode::Sum(
        vec![
            CalcNode::Leaf(ComputedLeaf::Percentage(CalcPercentageLeaf::new(
                percent,
                Optional::Some(NumericBaseType::Length),
            ))),
            CalcNode::Leaf(ComputedLeaf::Length(Length::new(length))),
        ]
        .into(),
    );
    let value = LengthPercentage::new_calc(node, AllowedNumericType::NonNegative);
    let dim = match value.unpack() {
        UnpackedLengthPercentage::Calc(calc) => {
            let ptr = calc as *const CalcLengthPercentage as *const ();
            // SAFETY: the pointer is to the heap allocation `value` owns, kept alive in
            // `calc_values` for as long as the table context (and its style) exists; Taffy
            // hands it back to `resolve_calc_value`, which reads it as that type.
            #[allow(unsafe_code)]
            unsafe {
                taffy::Dimension::from_raw(taffy::CompactLength::calc(taffy::CalcHandle::from_ptr(
                    ptr,
                )))
            }
        }
        UnpackedLengthPercentage::Length(len) => style_helpers::length(len.px()),
        UnpackedLengthPercentage::Percentage(p) => style_helpers::percent(p.0),
    };
    calc_values.push(value);
    dim.into()
}

fn table_taffy_style(style: &style::properties::ComputedValues) -> taffy::Style<Atom> {
    stylo_taffy::to_taffy_style_in(style, style::logical_geometry::WritingMode::empty())
}

/// The grid of the table `root`, and its layout children (cells, then out-of-flow boxes).
pub(crate) fn build_table_context(tree: &Tree, root: BoxId) -> (TableContext, Vec<BoxId>) {
    let mut cells: Vec<TableCell> = Vec::new();
    let mut captions = Vec::new();
    let mut oof_children: Vec<(BoxId, taffy::Position)> = Vec::new();
    let mut rows: Vec<TableRow> = Vec::new();
    let mut row = 0u16;
    let mut cursor = ColumnCursor::default();

    let children = tree[root].children.clone();
    let Some(stylo_styles) = tree[root].primary_styles() else {
        panic!("a table without style");
    };
    let mut style = table_taffy_style(stylo_styles);
    style.item_is_table = true;
    // Dense row flow: each cell takes the first free column of its row, so cells of later rows
    // fill columns freed by row-spanning cells.
    style.grid_auto_flow = taffy::GridAutoFlow::RowDense;
    style.grid_auto_columns = Vec::new();
    style.grid_auto_rows = Vec::new();

    // The fixed table layout needs a width.
    let is_fixed = match stylo_styles.slow_clone_table_layout() {
        TableLayout::Fixed => !style.size.width.is_auto(),
        TableLayout::Auto => false,
    };
    let border_collapse = stylo_styles.slow_clone_border_collapse();
    let border_spacing = stylo_styles.slow_clone_border_spacing().0;

    let mut columns: Vec<TableColumn> = Vec::new();
    let mut column_sizes: Vec<TrackSizingFunction> = Vec::new();
    for &c in &children {
        collect_columns(tree, c, &mut columns, &mut column_sizes);
    }
    // Percentage column widths apply in the fixed layout only.
    if !is_fixed {
        for column in &mut column_sizes {
            if column.max.into_raw().tag() == taffy::CompactLength::PERCENT_TAG {
                *column = style_helpers::auto();
            }
        }
    }
    let mut first_cell_border: Option<ServoArc<Border>> = None;
    // Percentage widths on first-row cells: (column, percentage, padding + border).
    let mut percent_columns: Vec<(u16, f32, f32)> = Vec::new();
    let mut calc_values: Vec<LengthPercentage> = Vec::new();
    // Header groups first, footer groups last.
    let row_group_order = |c: BoxId| -> u8 {
        match tree[c]
            .primary_styles()
            .map(|s| s.slow_clone_display().inside())
        {
            Some(DisplayInside::TableHeaderGroup) => 0,
            Some(DisplayInside::TableFooterGroup) => 2,
            _ => 1,
        }
    };
    let mut cx = Cells {
        is_fixed,
        border_collapse,
        row: &mut row,
        cursor: &mut cursor,
        cells: &mut cells,
        captions: &mut captions,
        definite_width: !style.size.width.is_auto(),
        oof_children: &mut oof_children,
        rows: &mut rows,
        columns: &mut column_sizes,
        first_cell_border: &mut first_cell_border,
        percent_columns: &mut percent_columns,
    };
    for order in 0..3 {
        for &c in &children {
            if row_group_order(c) == order {
                collect_table_cells(tree, c, &mut cx);
            }
        }
    }
    let remaining_column = if is_fixed {
        style_helpers::minmax(style_helpers::length(0.0), style_helpers::fr(1.0))
    } else {
        style_helpers::auto()
    };
    // Trailing `<col>` columns without cells or a definite width are dropped (no spacing).
    while column_sizes.len() > cursor.num_columns as usize
        && column_sizes
            .last()
            .is_some_and(|c| c.min.into_raw().tag() == taffy::CompactLength::AUTO_TAG)
    {
        column_sizes.pop();
        columns.pop();
    }
    let num_columns = cursor.num_columns.max(column_sizes.len() as u16);
    column_sizes.resize(num_columns as usize, remaining_column);
    if is_fixed {
        // Percentages resolve against the content width less the spacing between columns;
        // Taffy resolves them against the inner width, so that spacing is folded in as
        // `calc(N% - N * spacing)`.
        let spacing_x = match border_collapse {
            BorderCollapse::Separate => border_spacing.width.px(),
            BorderCollapse::Collapse => 0.0,
        };
        let inner_spacing = spacing_x * num_columns.saturating_sub(1) as f32;
        let mut percent_track = |percent: f32, extra: f32| -> TrackSizingFunction {
            let extra = extra - percent * inner_spacing;
            if extra == 0.0 {
                style_helpers::percent(percent)
            } else {
                percent_plus_length(&mut calc_values, percent, extra)
            }
        };
        for column in &mut column_sizes {
            if column.max.is_auto() {
                *column = remaining_column;
            } else if column.max.into_raw().tag() == taffy::CompactLength::PERCENT_TAG {
                *column = percent_track(column.max.into_raw().value(), 0.0);
            }
        }
        // A cell's percentage width is of its content box: its padding and border are added.
        for (col, percent, extra) in percent_columns {
            if let Some(column) = column_sizes.get_mut(col as usize) {
                *column = percent_track(percent, extra);
            }
        }
    }

    style.grid_template_columns = column_sizes.into_iter().map(Into::into).collect();
    // A row's `height` is a minimum. Excess table height goes to unconstrained rows if any
    // (so constrained rows are `max-content` at most then), else to all rows.
    let has_unconstrained_rows = rows.iter().any(|r| !r.is_constrained);
    style.grid_template_rows = rows
        .iter()
        .map(|r| {
            let min = match r.height {
                Some(h) => style_helpers::length(h),
                None => style_helpers::auto(),
            };
            let max = if r.is_constrained && has_unconstrained_rows {
                style_helpers::max_content()
            } else {
                style_helpers::auto()
            };
            style_helpers::minmax(min, max)
        })
        .collect();

    style.gap = match border_collapse {
        BorderCollapse::Separate => {
            // Separated borders: `border-spacing` also lies between the table's border and the
            // outer cells.
            let spacing_x = border_spacing.width.px();
            let spacing_y = border_spacing.height.px();
            let padding = style.padding.resolve_or_zero(None, resolve_calc_value);
            style.padding = taffy::Rect {
                left: style_helpers::length(padding.left + spacing_x),
                right: style_helpers::length(padding.right + spacing_x),
                top: style_helpers::length(padding.top + spacing_y),
                bottom: style_helpers::length(padding.bottom + spacing_y),
            };
            taffy::Size {
                width: style_helpers::length(spacing_x),
                height: style_helpers::length(spacing_y),
            }
        }
        BorderCollapse::Collapse => first_cell_border
            .as_ref()
            .map(|border| {
                let x = side_width(border.border_left_width.0, border.border_left_style).max(
                    side_width(border.border_right_width.0, border.border_right_style),
                );
                let y = side_width(border.border_top_width.0, border.border_top_style).max(
                    side_width(border.border_bottom_width.0, border.border_bottom_style),
                );
                taffy::Size {
                    width: style_helpers::length(x),
                    height: style_helpers::length(y),
                }
            })
            .unwrap_or(taffy::Size::ZERO.map(style_helpers::length)),
    };
    if border_collapse == BorderCollapse::Collapse {
        style.border = taffy::Rect {
            left: style.gap.width,
            right: style.gap.width,
            top: style.gap.height,
            bottom: style.gap.height,
        };
    }

    // Stable order on each side lets us position every caption in one pass.
    captions.sort_by_key(|&id| bottom_caption(tree, id));
    let layout_children = cells
        .iter()
        .map(|c| c.node_id)
        .chain(captions.iter().copied())
        .chain(oof_children.iter().map(|(id, _)| *id))
        .collect();
    (
        TableContext {
            style,
            cells,
            captions,
            oof_children,
            rows,
            columns,
            computed_grid_info: RefCell::new(None),
            border_collapse,
            border_style: first_cell_border,
            calc_values,
        },
        layout_children,
    )
}

/// `<col>` (and `display: table-column`) boxes with their widths, which win over cell widths
/// in the fixed layout; columns without one are `auto`.
fn collect_columns(
    tree: &Tree,
    id: BoxId,
    columns: &mut Vec<TableColumn>,
    column_sizes: &mut Vec<TrackSizingFunction>,
) {
    let n = &tree[id];
    if n.kind != Kind::Element {
        return;
    }
    let Some(display) = n.display_style() else {
        return;
    };
    match display.inside() {
        DisplayInside::TableColumnGroup => {
            let first = columns.len();
            for &c in &n.children {
                collect_columns(tree, c, columns, column_sizes);
            }
            for column in &mut columns[first..] {
                column.group.get_or_insert(id);
            }
        }
        DisplayInside::TableColumn => {
            let Some(s) = n.primary_styles() else { return };
            let style = table_taffy_style(s);
            let span = usize::from(span(n.attr(&local_name!("span")), 1000))
                .min(usize::from(MAX_COLUMNS).saturating_sub(columns.len()));
            let column: TrackSizingFunction = match style.size.width.tag() {
                taffy::CompactLength::LENGTH_TAG => {
                    // A definite `max-width` clamps it; zero is `auto`.
                    let mut width = style.size.width.value();
                    if style.max_size.width.into_raw().tag() == taffy::CompactLength::LENGTH_TAG {
                        width = width.min(style.max_size.width.into_raw().value());
                    }
                    if width > 0.0 {
                        style_helpers::length(width)
                    } else {
                        style_helpers::auto()
                    }
                }
                taffy::CompactLength::PERCENT_TAG => {
                    style_helpers::percent(style.size.width.value())
                }
                // `calc()` widths on columns are `auto`, as in browsers.
                _ => style_helpers::auto(),
            };
            // A definite `min-width` is a floor.
            let column = match style.min_size.width.into_raw().tag() {
                taffy::CompactLength::LENGTH_TAG if column.max.is_auto() => style_helpers::minmax(
                    style_helpers::length(style.min_size.width.into_raw().value()),
                    style_helpers::auto(),
                ),
                _ => column,
            };
            for _ in 0..span {
                columns.push(TableColumn {
                    node_id: id,
                    group: None,
                });
                column_sizes.push(column);
            }
        }
        _ => {}
    }
}

/// What collecting a table's cells builds up.
struct Cells<'a> {
    is_fixed: bool,
    border_collapse: BorderCollapse,
    row: &'a mut u16,
    cursor: &'a mut ColumnCursor,
    cells: &'a mut Vec<TableCell>,
    captions: &'a mut Vec<BoxId>,
    definite_width: bool,
    oof_children: &'a mut Vec<(BoxId, taffy::Position)>,
    rows: &'a mut Vec<TableRow>,
    columns: &'a mut Vec<TrackSizingFunction>,
    first_cell_border: &'a mut Option<ServoArc<Border>>,
    percent_columns: &'a mut Vec<(u16, f32, f32)>,
}

fn collect_table_cells(tree: &Tree, id: BoxId, cx: &mut Cells<'_>) {
    let n = &tree[id];
    // Anonymous rows and cells (construction's §17.2.1 fix-up) are table parts too.
    if !matches!(n.kind, Kind::Element | Kind::Anonymous) {
        return;
    }
    let Some(display) = n.display_style() else {
        return;
    };
    if display.outside() == DisplayOutside::None {
        return;
    }
    let Some(stylo_style) = n.primary_styles() else {
        return;
    };
    // Absolutely positioned boxes are laid out by their containing block, not the grid.
    let position = stylo_style.slow_clone_position();
    if position.is_absolutely_positioned() {
        cx.oof_children
            .push((id, stylo_taffy::convert::position(position)));
        return;
    }
    if display.outside() == DisplayOutside::TableCaption {
        cx.captions.push(id);
        return;
    }
    match display.inside() {
        DisplayInside::TableRowGroup
        | DisplayInside::TableHeaderGroup
        | DisplayInside::TableFooterGroup => {
            let first_row = cx.rows.len();
            for &c in &n.children {
                collect_table_cells(tree, c, cx);
            }
            for row in &mut cx.rows[first_row..] {
                row.group.get_or_insert(id);
            }
        }
        DisplayInside::TableRow => {
            cx.cursor.start_row();
            if *cx.row == MAX_ROWS {
                for &c in &n.children {
                    collect_table_cells(tree, c, cx);
                }
                return;
            }
            *cx.row += 1;
            let height = {
                let h = stylo_taffy::convert::dimension(&stylo_style.slow_clone_height());
                (h.tag() == taffy::CompactLength::LENGTH_TAG).then(|| h.value())
            };
            cx.rows.push(TableRow {
                node_id: id,
                group: None,
                height,
                is_constrained: height.is_some(),
            });
            for &c in &n.children {
                collect_table_cells(tree, c, cx);
            }
        }
        DisplayInside::TableCell => {
            let colspan = span(n.attr(&local_name!("colspan")), 1000);
            let rowspan = span(n.attr(&local_name!("rowspan")), 65534);
            let mut style = table_taffy_style(stylo_style);
            let col = cx.cursor.next_free();
            // Collapsed borders are laid out as gutters between the cells (the table's gap).
            if cx.border_collapse == BorderCollapse::Collapse {
                style.border = taffy::Rect::ZERO.map(style_helpers::length);
            }
            if cx.first_cell_border.is_none() {
                *cx.first_cell_border = Some(stylo_style.clone_border());
            }
            // In the fixed layout cell contents do not size the columns.
            if cx.is_fixed {
                style.min_size.width = style_helpers::length(0.0);
            }
            // `<col>` widths win over cell widths.
            let col_needs_width =
                (col as usize) >= cx.columns.len() || cx.columns[col as usize].max.is_auto();
            if *cx.row == 1 && col_needs_width {
                let pb = |style: &taffy::Style<Atom>| {
                    let padding = style.padding.resolve_or_zero(None, resolve_calc_value);
                    let border = style.border.resolve_or_zero(None, resolve_calc_value);
                    padding.left + padding.right + border.left + border.right
                };
                let column: TrackSizingFunction = match style.size.width.tag() {
                    taffy::CompactLength::LENGTH_TAG => {
                        let len = style.size.width.value();
                        match style.box_sizing {
                            taffy::BoxSizing::ContentBox => style_helpers::length(len + pb(&style)),
                            taffy::BoxSizing::BorderBox => style_helpers::length(len),
                        }
                    }
                    taffy::CompactLength::PERCENT_TAG => {
                        if cx.is_fixed {
                            let extra = match style.box_sizing {
                                taffy::BoxSizing::ContentBox => pb(&style),
                                taffy::BoxSizing::BorderBox => 0.0,
                            };
                            // Resolved once the column count is known.
                            cx.percent_columns
                                .push((col, style.size.width.value(), extra));
                            style_helpers::percent(style.size.width.value())
                        } else if cx.definite_width && colspan == 1 {
                            // Preserve the cell's intrinsic minimum when the content is wider.
                            style_helpers::minmax(
                                style_helpers::auto(),
                                style_helpers::percent(style.size.width.value()),
                            )
                        } else {
                            style_helpers::auto()
                        }
                    }
                    taffy::CompactLength::AUTO_TAG => style_helpers::auto(),
                    // Otherwise a `calc()`: Taffy resolves it against the table's inner width.
                    _ => style.size.width.into(),
                };
                if (col as usize) < cx.columns.len() {
                    if !column.max.is_auto() {
                        cx.columns[col as usize] = column;
                    }
                } else {
                    cx.columns.resize(col as usize, style_helpers::auto());
                    cx.columns.push(column);
                }
            }
            // Margins do not apply to table-internal boxes.
            style.margin = taffy::Rect::ZERO.map(style_helpers::length);
            // Taffy places the column (dense row flow skips columns taken by row spans).
            style.grid_column = taffy::Line {
                start: if *cx.row == MAX_ROWS {
                    style_helpers::line(col as i16 + 1)
                } else {
                    style_helpers::auto()
                },
                end: style_helpers::span(colspan.min(MAX_COLUMNS - col)),
            };
            style.grid_row = taffy::Line {
                start: style_helpers::line(*cx.row as i16),
                end: style_helpers::span(rowspan.min(MAX_ROWS + 1 - *cx.row)),
            };
            if rowspan == 1
                && style.size.height.tag() == taffy::CompactLength::LENGTH_TAG
                && let Some(row) = cx.rows.last_mut()
            {
                row.is_constrained = true;
            }
            style.size.width = style_helpers::auto();
            cx.cells.push(TableCell {
                node_id: id,
                row: cx.row.saturating_sub(1),
                column: col,
                style,
            });
            cx.cursor.place(colspan, rowspan);
        }
        // Captions are laid out separately from the cell grid.
        _ => {}
    }
}

pub(crate) struct RangeIter(std::ops::Range<usize>);

impl Iterator for RangeIter {
    type Item = taffy::NodeId;

    fn next(&mut self) -> Option<Self::Item> {
        self.0.next().map(taffy::NodeId::from)
    }
}

impl taffy::TraversePartialTree for TableTreeWrapper<'_, '_> {
    type ChildIter<'a>
        = RangeIter
    where
        Self: 'a;

    fn child_ids(&self, _node_id: taffy::NodeId) -> Self::ChildIter<'_> {
        RangeIter(0..self.ctx.cells.len())
    }

    fn child_count(&self, _node_id: taffy::NodeId) -> usize {
        self.ctx.cells.len()
    }

    fn get_child_id(&self, _node_id: taffy::NodeId, index: usize) -> taffy::NodeId {
        index.into()
    }
}

impl taffy::TraverseTree for TableTreeWrapper<'_, '_> {}

impl taffy::LayoutPartialTree for TableTreeWrapper<'_, '_> {
    type CoreContainerStyle<'a>
        = &'a taffy::Style<Atom>
    where
        Self: 'a;

    type CustomIdent = Atom;

    fn get_core_container_style(&self, _node_id: taffy::NodeId) -> &taffy::Style<Atom> {
        &self.ctx.style
    }

    fn resolve_calc_value(&self, calc: taffy::CalcHandle, parent_size: f32) -> f32 {
        resolve_calc_value(calc, parent_size)
    }

    fn set_unrounded_layout(&mut self, node_id: taffy::NodeId, layout: &taffy::Layout) {
        let id = taffy::NodeId::from(self.ctx.cells[usize::from(node_id)].node_id);
        self.pass.set_unrounded_layout(id, layout);
    }

    fn compute_child_layout(
        &mut self,
        node_id: taffy::NodeId,
        inputs: taffy::tree::LayoutInput,
    ) -> taffy::LayoutOutput {
        let id = taffy::NodeId::from(self.ctx.cells[usize::from(node_id)].node_id);
        self.pass.compute_child_layout(id, inputs)
    }
}

impl taffy::LayoutGridContainer for TableTreeWrapper<'_, '_> {
    type GridContainerStyle<'a>
        = &'a taffy::Style<Atom>
    where
        Self: 'a;

    type GridItemStyle<'a>
        = &'a taffy::Style<Atom>
    where
        Self: 'a;

    fn get_grid_container_style(&self, node_id: taffy::NodeId) -> Self::GridContainerStyle<'_> {
        self.get_core_container_style(node_id)
    }

    fn get_grid_child_style(&self, child_node_id: taffy::NodeId) -> Self::GridItemStyle<'_> {
        &self.ctx.cells[usize::from(child_node_id)].style
    }

    fn set_detailed_grid_info(&mut self, _node_id: taffy::NodeId, info: DetailedGridInfo<Atom>) {
        *self.ctx.computed_grid_info.borrow_mut() = Some(info);
    }
}

fn bottom_caption(tree: &Tree, id: BoxId) -> bool {
    tree[id]
        .primary_styles()
        .is_some_and(|s| s.slow_clone_caption_side() == CaptionSide::Bottom)
}

impl TableTreeWrapper<'_, '_> {
    pub(crate) fn layout_table(
        &mut self,
        id: taffy::NodeId,
        mut inputs: taffy::LayoutInput,
    ) -> (taffy::LayoutOutput, f32) {
        use taffy::prelude::TaffyMinContent;
        use taffy::{LayoutInput, RunMode, Size, compute_grid_layout};
        if self.ctx.captions.is_empty() {
            return (compute_grid_layout(self, id, inputs), 0.);
        }
        // The wrapper's measured height includes captions, the grid's does not.
        inputs.known_dimensions.height = None;
        let mut grid = compute_grid_layout(self, id, inputs);
        if inputs.known_dimensions.width.is_none() && self.ctx.style.size.width.is_auto() {
            // A short row or an empty table must still fit its longest caption word.
            let mut min_width = 0.0_f32;
            for &caption in &self.ctx.captions {
                let size = self
                    .pass
                    .compute_child_layout(
                        caption.into(),
                        LayoutInput {
                            run_mode: RunMode::ComputeSize,
                            available_space: Size::MIN_CONTENT,
                            known_dimensions: Size::NONE,
                            parent_size: Size::NONE,
                            ..inputs
                        },
                    )
                    .size;
                min_width = min_width.max(size.width);
            }
            if min_width > grid.size.width {
                inputs.known_dimensions.width = Some(min_width);
                grid = compute_grid_layout(self, id, inputs);
            }
        }
        let top = self.layout_captions(inputs, &mut grid);
        (grid, top)
    }

    /// Stack captions against the grid's used width. Keep track positions in sync
    /// with the cells because collapsed borders paint directly from those tracks.
    fn layout_captions(
        &mut self,
        inputs: taffy::LayoutInput,
        grid: &mut taffy::LayoutOutput,
    ) -> f32 {
        use taffy::{AvailableSpace, CoreStyle as _, ResolveOrZero as _, RunMode, Size};
        let perform = inputs.run_mode == RunMode::PerformLayout;
        let mut top = 0.0;
        let mut bottom = 0.0;
        let mut candidates = std::mem::take(&mut grid.oof_candidates);
        for &id in &self.ctx.captions {
            let node = &self.pass.tree[id];
            let below = bottom_caption(self.pass.tree, id);
            let width = grid.size.width;
            let style = node.layout_style();
            let margin = style
                .margin()
                .resolve_or_zero(Some(width), resolve_calc_value);
            let border = style
                .border()
                .resolve_or_zero(Some(width), resolve_calc_value);
            let padding = style
                .padding()
                .resolve_or_zero(Some(width), resolve_calc_value);
            let available = (width - margin.horizontal_axis_sum()).max(0.);
            let mut output = self.pass.compute_child_layout(
                id.into(),
                taffy::LayoutInput {
                    known_dimensions: Size {
                        width: style.size().width.is_auto().then_some(available),
                        height: None,
                    },
                    parent_size: Size {
                        width: Some(width),
                        height: None,
                    },
                    available_space: Size {
                        width: AvailableSpace::Definite(available),
                        height: AvailableSpace::MaxContent,
                    },
                    sizing_mode: taffy::SizingMode::InherentSize,
                    axis: taffy::RequestedAxis::Both,
                    vertical_margins_are_collapsible: taffy::Line::FALSE,
                    ..inputs
                },
            );
            let y = if below {
                top + grid.size.height + bottom
            } else {
                top
            };
            if perform {
                self.pass.tree[id].layout.placed = true;
                self.pass.tree.book.touched.borrow_mut().push(id);
                let layout = &mut self.pass.tree[id].layout.unrounded;
                layout.location = taffy::Point {
                    x: margin.left,
                    y: y + margin.top,
                };
                layout.size = output.size;
                layout.margin = margin;
                layout.border = border;
                layout.padding = padding;
                layout.scrollable_overflow_rect = output.scrollable_overflow_rect;
                output.oof_candidates.translate(layout.location);
                grid.oof_candidates.append(&mut output.oof_candidates);
            }
            let height = output.size.height + margin.vertical_axis_sum();
            if below {
                bottom += height;
            } else {
                top += height;
            }
        }
        if perform && top != 0. {
            for cell in &self.ctx.cells {
                self.pass.tree[cell.node_id].layout.unrounded.location.y += top;
            }
            if let Some(info) = self.ctx.computed_grid_info.borrow_mut().as_mut() {
                for pos in &mut info.rows.positions {
                    pos.start += top;
                    pos.end += top;
                }
            }
        }
        candidates.translate(taffy::Point { x: 0., y: top });
        grid.oof_candidates.append(&mut candidates);
        // The negative margins of a visually hidden caption take height away.
        grid.size.height = (grid.size.height + top + bottom).max(0.0);
        let mut overflow = grid.scrollable_overflow_rect.rect();
        overflow.bottom = (overflow.bottom + top + bottom).max(0.0);
        grid.scrollable_overflow_rect =
            taffy::ScrollableOverflow::new(overflow, grid.scrollable_overflow_rect.is_reversed());
        for baseline in [&mut grid.baselines.first, &mut grid.baselines.last]
            .into_iter()
            .flatten()
        {
            *baseline += top;
        }
        top
    }
}
