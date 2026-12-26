//! `position: sticky` (CSS Positioned Layout 3 §3.4): how far a box moves from its place in the
//! flow to stay in its scroll container, within its containing block. Worked out after layout,
//! and again when the viewport scrolls; no layout depends on it.

use kurbo::{Rect, Vec2};
use style::computed_values::position::T as Position;
use style::values::computed::{Length, Overflow};
use style::values::generics::position::GenericInset;
use style::values::specified::box_::{DisplayInside, DisplayOutside};

use super::tree::{BoxId, Node, Tree};

/// Places the boxes `sticky` (outer ones first). Whether any moved.
pub(crate) fn place(tree: &Tree, sticky: &[BoxId], viewport: (f64, f64), scroll: Vec2) -> bool {
    let mut moved = false;
    for &id in sticky {
        let boxes = placed(tree, id);
        let before: Vec<Vec2> = boxes.iter().map(|&b| tree[b].shift.take()).collect();
        let shift = shift(tree, id, &boxes, viewport, scroll).unwrap_or_default();
        for (&b, old) in boxes.iter().zip(before) {
            tree[b].shift.set(shift);
            moved |= old != shift;
        }
    }
    moved
}

/// The boxes layout places for `id`: itself, or the cells of a table row or row group.
fn placed(tree: &Tree, id: BoxId) -> Vec<BoxId> {
    let display = |b: BoxId| tree[b].primary_styles().map(|s| s.get_box().display);
    let internal = |b: BoxId| {
        display(b).is_some_and(|d| {
            d.outside() == DisplayOutside::InternalTable && d.inside() != DisplayInside::TableCell
        })
    };
    if !internal(id) {
        return vec![id];
    }
    let (mut cells, mut open) = (Vec::new(), vec![id]);
    while let Some(b) = open.pop() {
        for &c in &tree[b].children {
            if internal(c) {
                open.push(c);
            } else if tree[c].is_element() {
                cells.push(c);
            }
        }
    }
    cells
}

/// The padding box, relative to the border box.
fn padding_box(n: &Node) -> Rect {
    let l = n.unrounded_layout();
    let b = l.border.map(f64::from);
    let (w, h) = (f64::from(l.size.width), f64::from(l.size.height));
    Rect::new(b.left, b.top, w - b.right, h - b.bottom)
}

fn shift(
    tree: &Tree,
    id: BoxId,
    boxes: &[BoxId],
    viewport: (f64, f64),
    scroll: Vec2,
) -> Option<Vec2> {
    let place = |b: BoxId| {
        let l = tree[b].unrounded_layout();
        Rect::from_origin_size(
            (f64::from(l.location.x), f64::from(l.location.y)),
            (f64::from(l.size.width), f64::from(l.size.height)),
        )
    };
    let mut own = boxes.iter().map(|&b| place(b)).reduce(|a, b| a.union(b))?;
    let parent = super::containing_block(&tree[*boxes.first()?])?;
    // The containing block is the parent's content box; for a scroll container, all it scrolls.
    let mut around = {
        let l = tree[parent].unrounded_layout();
        let p = l.padding.map(f64::from);
        let mut r = padding_box(&tree[parent]);
        if scrolls(tree, &tree[parent]) {
            let o = l.scrollable_overflow_rect.rect();
            r.x1 = r.x1.max(f64::from(o.right));
            r.y1 = r.y1.max(f64::from(o.bottom));
        }
        Rect::new(r.x0 + p.left, r.y0 + p.top, r.x1 - p.right, r.y1 - p.bottom)
    };
    let mut port = Rect::from_origin_size(scroll.to_point(), viewport);
    let mut at = Some(parent);
    while let Some(b) = at {
        let n = &tree[b];
        if scrolls(tree, n) {
            port = padding_box(n) + n.scroll_offset();
            break;
        }
        let by = place(b).origin().to_vec2() + n.shift.get();
        own = own + by;
        around = around + by;
        if n.primary_styles()
            .is_some_and(|s| s.slow_clone_position() == Position::Fixed)
        {
            port = Rect::from_origin_size((0.0, 0.0), viewport);
        }
        at = super::containing_block(n);
    }
    let style = tree[id].primary_styles()?;
    let insets = style.get_position();
    let used = |v: &style::values::computed::Inset, whole: f64| match v {
        GenericInset::LengthPercentage(l) => {
            Some(f64::from(l.resolve(Length::new(whole as f32)).px()))
        }
        _ => None,
    };
    let margin = tree[id].unrounded_layout().margin.map(f64::from);
    Some(Vec2::new(
        along(
            (own.x0, own.x1),
            (around.x0 + margin.left, around.x1 - margin.right),
            (
                used(&insets.left, port.width()).map(|v| port.x0 + v),
                used(&insets.right, port.width()).map(|v| port.x1 - v),
            ),
        ),
        along(
            (own.y0, own.y1),
            (around.y0 + margin.top, around.y1 - margin.bottom),
            (
                used(&insets.top, port.height()).map(|v| port.y0 + v),
                used(&insets.bottom, port.height()).map(|v| port.y1 - v),
            ),
        ),
    ))
}

/// The movement along one axis that keeps `own` between the edges of `port`, as far as `around`
/// lets it. The start wins.
fn along(own: (f64, f64), around: (f64, f64), port: (Option<f64>, Option<f64>)) -> f64 {
    let mut by = 0.0;
    if let Some(end) = port.1 {
        by = (end - own.1).min(0.0).max((around.0 - own.0).min(0.0));
    }
    if let Some(start) = port.0 {
        by += (start - own.0 - by)
            .max(0.0)
            .min((around.1 - own.1 - by).max(0.0));
    }
    by
}

/// Whether sticky boxes in `n` stick to it.
fn scrolls(tree: &Tree, n: &Node) -> bool {
    let holds = |o: Overflow| !matches!(o, Overflow::Visible | Overflow::Clip);
    n.primary_styles()
        .is_some_and(|s| holds(s.get_box().overflow_x) || holds(s.get_box().overflow_y))
        && !super::is_non_atomic_inline(n)
        && !super::paint::propagates_overflow(tree, n)
}
