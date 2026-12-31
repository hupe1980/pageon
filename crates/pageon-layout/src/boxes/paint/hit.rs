//! Adapted from Blitz (blitz-dom `src/node/node.rs` `Node::hit_inner` and `src/document.rs`
//! `BaseDocument::hit`, MIT OR Apache-2.0).
//!
//! Hit testing on the paint tree: the painter's order from the top down, cut where the painter
//! cuts. Needs [`super::prepare`] to have run after layout.

use kurbo::{Point, Rect, Shape as _, Vec2};
use parley::layout::Cluster;
use style::computed_values::pointer_events::T as PointerEvents;

use super::super::tree::{BoxId, Kind, Node, Special, Tree};
use super::LAYOUT_SCALE;
use super::paint_tree::Lifted;
use super::render::clip_path::{clip_path_shape, css_clip_rect};
use super::render::create_css_rect;

/// The box at document coordinates (CSS px), with the viewport scrolled to `scroll`.
pub(crate) fn hit(tree: &Tree, x: f32, y: f32, scroll: (f32, f32)) -> Option<BoxId> {
    let test = Test {
        tree,
        scroll: Vec2::new(f64::from(scroll.0), f64::from(scroll.1)),
        under: None,
    };
    test.at(
        super::root_element(tree)?,
        Point::new(f64::from(x), f64::from(y)),
    )
}

/// The box that paints last at document coordinates, but for text: a box without a picture or
/// a background is looked through. The boxes around `under` do not cut
/// ([`Layout::text_drawn`](crate::Layout::text_drawn) knows what they leave of it).
pub(crate) fn painted(
    tree: &Tree,
    x: f32,
    y: f32,
    scroll: (f32, f32),
    under: BoxId,
    painters: &Painters,
) -> Option<BoxId> {
    let around = std::iter::successors(tree[under].parent, |&b| tree[b].parent).collect();
    let test = Test {
        tree,
        scroll: Vec2::new(f64::from(scroll.0), f64::from(scroll.1)),
        under: Some((around, painters)),
    };
    let found = test.at(
        super::root_element(tree)?,
        Point::new(f64::from(x), f64::from(y)),
    );
    found.filter(|_| painters.left.get() > 0)
}

/// The boxes that paint a picture or a background, or have one in them that does, and how
/// many of them [`painted`] may still visit: a page chooses how many it has.
pub(crate) struct Painters {
    paint: Vec<bool>,
    left: std::cell::Cell<u32>,
}

impl Painters {
    pub(crate) fn of(tree: &Tree) -> Self {
        /// About a second of looking.
        const MOST: u32 = 4_000_000;
        let mut paint = vec![false; tree.nodes.len()];
        for id in 0..paint.len() {
            let mut open = if paints(tree, id) { vec![id] } else { continue };
            while let Some(b) = open.pop() {
                if !std::mem::replace(&mut paint[b], true) {
                    open.extend(tree[b].parent);
                    open.extend(tree[b].layout_parent.get());
                }
            }
        }
        Self {
            paint,
            left: std::cell::Cell::new(MOST),
        }
    }

    /// Whether [`painted`] has no visits left.
    pub(crate) fn spent(&self) -> bool {
        self.left.get() == 0
    }

    /// Whether to visit a box.
    fn visit(&self, id: BoxId) -> bool {
        let left = self.left.get();
        if left == 0 || !self.paint.get(id).is_some_and(|p| *p) {
            return false;
        }
        self.left.set(left - 1);
        true
    }
}

struct Test<'a> {
    tree: &'a Tree,
    scroll: Vec2,
    /// Looks for what is painted, not for what takes the pointer: the boxes around the one
    /// asked for, which do not cut, and the ones that paint.
    under: Option<(Vec<BoxId>, &'a Painters)>,
}

impl Test<'_> {
    /// The topmost box at `p` (relative to the content of the box's containing block) among
    /// `id` and what it paints.
    fn at(&self, id: BoxId, p: Point) -> Option<BoxId> {
        if self.under.as_ref().is_some_and(|(_, p)| !p.visit(id)) {
            return None;
        }
        let node = &self.tree[id];
        let layout = node.final_layout();
        let mut p = p - node.position();
        if let Some(t) = node.transform.get() {
            p = t.inverse() * p;
        }
        let border_box = Rect::new(
            0.0,
            0.0,
            f64::from(layout.size.width),
            f64::from(layout.size.height),
        );
        let inside = border_box.contains(p);
        let content = p + node.scroll_offset();
        let whole = self.under.as_ref().is_some_and(|(u, _)| u.contains(&id));
        // Lifted boxes may be anywhere (a fixed one is not where it was laid out).
        let lifted = node.stacking_context.get();
        if !inside
            && !whole
            && lifted.is_none()
            && !node.scrollable_overflow.get().contains(content)
        {
            return None;
        }
        if self.cut_away(node, p) {
            return None;
        }
        if whole
            || super::clip_rect(self.tree, node).is_none_or(|c| c.contains(p) && within(node, p))
        {
            let found = lifted
                .and_then(|l| self.lifted(l.above(), id, content))
                .or_else(|| {
                    let children = node.paint_children.borrow();
                    let mut children = children.iter().flatten().rev();
                    children.find_map(|&c| self.at(c, content))
                })
                .or_else(|| self.text(node, content).filter(|_| self.under.is_none()))
                .or_else(|| self.lifted(lifted?.below(), id, content));
            if found.is_some() {
                return found;
            }
        }
        if !inside || !within(node, p) {
            return None;
        }
        if self.under.is_some() {
            return paints(self.tree, id).then_some(id);
        }
        self.shape(node, p)
            .or_else(|| takes_pointer(self.tree, id).then_some(id))
    }

    /// The topmost shape at `p`, in the border box of an inline SVG.
    fn shape(&self, node: &Node, p: Point) -> Option<BoxId> {
        let Special::Svg(svg) = &node.special else {
            return None;
        };
        let content = super::super::content_box(node);
        if !content.contains(p) {
            return None;
        }
        let of = |n| self.tree.by_dom.get(n);
        let takes = |n| of(n).is_some_and(|b| takes_pointer(self.tree, b));
        svg.shapes((content.width(), content.height()))?
            .hit(p - content.origin().to_vec2(), &takes)
            .and_then(of)
    }

    fn lifted(&self, boxes: &[Lifted], root: BoxId, p: Point) -> Option<BoxId> {
        boxes.iter().rev().find_map(|l| {
            if (self.under.as_ref()).is_some_and(|(_, p)| !p.paint[l.node_id]) {
                return None;
            }
            let place = l.place(self.tree, root, self.scroll);
            // The bounds are cut by the boxes in between, which do not count here.
            if self.under.is_none()
                && (!place.bounds.contains(p) || place.clip.is_some_and(|c| !c.contains(p)))
            {
                return None;
            }
            let offset = Vec2::new(f64::from(place.offset.x), f64::from(place.offset.y));
            self.at(l.node_id, p - offset)
        })
    }

    /// Whether the box's `clip` or `clip-path` leaves nothing at `p`.
    fn cut_away(&self, node: &Node, p: Point) -> bool {
        use style::values::computed::basic_shape::ClipPath;
        use style::values::generics::ClipRectOrAuto;
        let Some(s) = node.primary_styles() else {
            return false;
        };
        let clip = matches!(s.get_effects().clip, ClipRectOrAuto::Rect(_));
        let path = !matches!(s.get_svg().clip_path, ClipPath::None);
        if !clip && !path {
            return false;
        }
        let frame = create_css_rect(s, node.final_layout(), LAYOUT_SCALE, 0.0);
        css_clip_rect(s, &frame, LAYOUT_SCALE).is_some_and(|r| !r.contains(p))
            || clip_path_shape(s, &frame, LAYOUT_SCALE).is_some_and(|c| !c.contains(p))
    }

    /// The box whose text is at `p`, in an inline root.
    fn text(&self, node: &Node, p: Point) -> Option<BoxId> {
        if !node.is_inline_root() {
            return None;
        }
        let text = node.inline_layout.as_ref()?;
        let l = node.final_layout();
        let x = p.x as f32 - l.padding.left - l.border.left;
        let y = p.y as f32 - l.padding.top - l.border.top - text.block_offset;
        let layout = &text.layout;
        let (x, y) = (x * layout.scale(), y * layout.scale());
        let (cluster, _side) = Cluster::from_point_exact(layout, x, y)?;
        let id = cluster.style().brush.id;
        // Parley answers with the nearest line. Exclude what is above and below the text, using
        // the same bounds as client rects.
        let on_it = || {
            cluster.line().items().any(|item| {
                let parley::PositionedLayoutItem::GlyphRun(run) = item else {
                    return false;
                };
                run.style_index() == cluster.style_index()
                    && run.run().index() == cluster.run().index()
                    && super::super::text_bounds(&run).contains(&y)
            })
        };
        (takes_pointer(self.tree, id) && on_it()).then_some(id)
    }
}

/// Whether the box itself paints a picture or a background.
fn paints(tree: &Tree, id: BoxId) -> bool {
    use style::values::generics::image::GenericImage;
    let node = &tree[id];
    let picture =
        !matches!(node.special, Special::None) || matches!(&*node.tag, "canvas" | "video");
    let Some(s) = node.primary_styles().filter(|_| !super::unseen(tree, id)) else {
        return false;
    };
    let color = s.get_inherited_text().color;
    let back = s.get_background();
    picture
        || back.background_color.resolve_to_absolute(&color).alpha > 0.01
        || back
            .background_image
            .0
            .iter()
            .any(|i| !matches!(i, GenericImage::None))
}

/// Whether the box itself can be hit: seen, with `pointer-events` and not inert. A box inside
/// may differ.
fn takes_pointer(tree: &Tree, id: BoxId) -> bool {
    !super::unseen(tree, id)
        && !inert(tree, id)
        && tree
            .nodes
            .get(id)
            .and_then(Node::primary_styles)
            .is_none_or(|s| s.slow_clone_pointer_events() != PointerEvents::None)
}

/// `pageon_dom::Dom::inert`, for a box.
fn inert(tree: &Tree, id: BoxId) -> bool {
    let name = html5ever::LocalName::from("inert");
    let any = || tree.nodes.iter().any(|n| n.attr(&name).is_some());
    if tree.modal.is_none() && !tree.has_inert.get_or_init(any) {
        return false;
    }
    for b in std::iter::successors(Some(id), |&b| tree[b].parent) {
        let n = &tree[b];
        if n.kind == Kind::Element && n.attr(&name).is_some() {
            return true;
        }
        if n.dom.is_some() && n.dom == tree.modal {
            return false;
        }
    }
    tree.modal.is_some()
}

/// Whether `p`, in the border box, is inside its rounded corners.
fn within(node: &Node, p: Point) -> bool {
    let Some(s) = node.primary_styles() else {
        return true;
    };
    let b = s.get_border();
    let corners = [
        &b.border_top_left_radius,
        &b.border_top_right_radius,
        &b.border_bottom_right_radius,
        &b.border_bottom_left_radius,
    ];
    if corners
        .iter()
        .all(|c| c.0.width.0.to_length().is_some_and(|l| l.px() == 0.0))
    {
        return true;
    }
    create_css_rect(s, node.final_layout(), LAYOUT_SCALE, 0.0)
        .border_box_shape()
        .contains(p)
}
