//! Adapted from Blitz (blitz-dom `src/layout/paint_tree.rs`, MIT OR Apache-2.0).
//!
//! The order boxes are painted in (CSS 2.1 Appendix E), as the painter and the hit test follow
//! it: which boxes each box paints itself (`Node::paint_children`) and which descendants are
//! lifted to it (`Node::stacking_context`), positioned boxes to their stacking context and
//! floats to the nearest box painted as a whole.

use style::values::computed::Float;
use style::values::specified::box_::DisplayInside;
use taffy::Point;

use super::super::tree::{BoxId, Tree};
use super::FAR;

/// Where a lifted box is painted among the content of the box it is lifted to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Level {
    /// A negative `z-index`: under the content.
    Below(i32),
    /// A float: over the blocks.
    Float,
    /// Positioned (`auto` is 0) or a stacking context: over everything in flow.
    Over(i32),
}

/// A box painted by an ancestor other than its parent.
#[derive(Debug)]
pub(crate) struct Lifted {
    pub(crate) node_id: BoxId,
    pub(crate) level: Level,
    place: std::cell::Cell<Option<Place>>,
}

/// Where a lifted box is, in the content coordinates of the box it is lifted to.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Place {
    /// The offset to the box, without its own `final_layout().location`.
    pub(crate) offset: Point<f32>,
    /// What the boxes in between leave of it.
    pub(crate) clip: Option<kurbo::Rect>,
    /// What it and its content may cover.
    pub(crate) bounds: kurbo::Rect,
    /// It stays with the viewport ([`Place::scrolled`]).
    fixed: bool,
}

impl Place {
    /// The place at a scroll position of the viewport.
    fn scrolled(mut self, scroll: kurbo::Vec2) -> Self {
        if self.fixed {
            self.offset.x += scroll.x as f32;
            self.offset.y += scroll.y as f32;
            self.bounds = self.bounds + scroll;
        }
        self
    }
}

impl Lifted {
    /// The place of the box, seen from `root`, the box it is lifted to, with the viewport
    /// scrolled to `scroll`.
    pub(crate) fn place(&self, tree: &Tree, root: BoxId, scroll: kurbo::Vec2) -> Place {
        let p = self.place.get().unwrap_or_else(|| {
            let p = place(tree, root, self.node_id);
            self.place.set(Some(p));
            p
        });
        p.scrolled(scroll)
    }
}

/// The boxes lifted to a box, in paint order.
#[derive(Debug)]
pub(crate) struct StackingContext {
    pub(crate) children: Vec<Lifted>,
    /// A box in it is laid out by a containing block outside: it may be anywhere.
    pub(super) open: bool,
}

const EVERYWHERE: kurbo::Rect = kurbo::Rect::new(-FAR, -FAR, FAR, FAR);

impl StackingContext {
    pub(crate) fn below(&self) -> &[Lifted] {
        &self.children[..self.split()]
    }

    pub(crate) fn above(&self) -> &[Lifted] {
        &self.children[self.split()..]
    }

    fn split(&self) -> usize {
        self.children.partition_point(|c| c.level < Level::Float)
    }

    /// Forgets the places: a sticky box moved.
    pub(crate) fn moved(&self) {
        for c in &self.children {
            c.place.set(None);
        }
    }
}

/// Walks `Node::containing_block` (the containing block of boxes out of flow, otherwise the
/// layout parent, which every box has, anonymous ones included).
fn place(tree: &Tree, root: BoxId, id: BoxId) -> Place {
    let child = &tree[id];
    let mut offset = kurbo::Vec2::ZERO;
    let mut clip: Option<kurbo::Rect> = None;
    let mut current = child.containing_block();
    // A fixed box in the root element stays with the viewport; one in a transformed ancestor
    // scrolls with it.
    let fixed = child.taffy_position() == taffy::Position::Fixed
        && super::super::fixed_to_viewport(tree, child);
    // Lifted to a context inside its containing block ([`contexts_inside`]): nothing in between
    // clips or transforms.
    if let Some(cb) = current
        && !std::iter::successors(current, |&c| tree[c].containing_block()).any(|c| c == root)
    {
        let mut offset = kurbo::Vec2::ZERO;
        let mut at = Some(root);
        while let Some(c) = at.filter(|&c| c != cb) {
            offset -= tree[c].position() - tree[c].scroll_offset();
            at = tree[c].containing_block();
        }
        return Place {
            offset: Point {
                x: offset.x as f32,
                y: offset.y as f32,
            },
            clip: None,
            bounds: EVERYWHERE,
            fixed,
        };
    }
    while let Some(c) = current.filter(|&c| c != root) {
        let Some(node) = tree.nodes.get(c) else {
            break;
        };
        let scroll = node.scroll_offset();
        clip = clip.map(|r| r - scroll);
        if let Some(own) = super::clip_rect(tree, node) {
            clip = Some(clip.map_or(own, |r| r.intersect(own)));
        }
        let at = node.position();
        clip = clip.map(|r| r + at);
        offset += at - scroll;
        current = node.containing_block();
    }
    let mut covers = child.scrollable_overflow.get();
    if let Some(t) = child.transform.get() {
        covers = t.transform_rect_bbox(covers);
    }
    let mut bounds = covers + offset + child.position();
    if child.stacking_context.get().is_some_and(|s| s.open) {
        bounds = EVERYWHERE;
    }
    if let Some(c) = clip {
        bounds = bounds.intersect(c);
    }
    Place {
        offset: Point {
            x: offset.x as f32,
            y: offset.y as f32,
        },
        clip,
        bounds,
        fixed,
    }
}

/// The boxes out of flow with a stacking context between them and their containing block: they
/// are painted with that context, whatever their `z-index` is outside it. Left to the containing
/// block when a box in between clips, scrolls or is fixed, which does not concern them.
fn contexts_inside(tree: &Tree) -> foldhash::HashSet<BoxId> {
    let item = |c: BoxId| {
        let parent = tree[c].layout_parent.get();
        parent
            .and_then(|p| tree[p].used_display())
            .is_some_and(|d| matches!(d.inside(), DisplayInside::Flex | DisplayInside::Grid))
    };
    let mut found = foldhash::HashSet::default();
    for n in &tree.nodes {
        for &c in n.hoisted_children.borrow().iter() {
            if c >= tree.nodes.len() {
                continue;
            }
            let mut between = std::iter::successors(tree[c].layout_parent.get(), |&b| {
                tree[b].layout_parent.get()
            })
            .take_while(|&b| b != n.id)
            .skip_while(|&b| !tree[b].is_stacking_context_root(item(b)))
            .peekable();
            if between.peek().is_some()
                && between.all(|b| {
                    super::clip_rect(tree, &tree[b]).is_none()
                        && tree[b].scroll_offset() == kurbo::Vec2::ZERO
                        && tree[b].taffy_position() != taffy::Position::Fixed
                })
            {
                found.insert(c);
            }
        }
    }
    found
}

/// Builds the paint order of the tree rooted at `root` from the laid-out box tree.
pub(crate) fn build_paint_tree(tree: &Tree, root: BoxId) {
    // The order of the document: boxes out of flow are visited from their containing blocks.
    let mut order = vec![0u32; tree.nodes.len()];
    let mut open = vec![root];
    let mut n = 0;
    while let Some(id) = open.pop() {
        n += 1;
        order[id] = n;
        if let Some(children) = &*tree[id].layout_children.borrow() {
            open.extend(children.iter().rev());
        }
    }
    build(tree, &(order, contexts_inside(tree)), root, None, None);
}

/// `over` and `floats` take the positioned boxes and the floats of the subtree; `None` when
/// `id` keeps its own.
fn build(
    tree: &Tree,
    order: &(Vec<u32>, foldhash::HashSet<BoxId>),
    id: BoxId,
    over: Option<&mut Vec<Lifted>>,
    floats: Option<&mut Vec<Lifted>>,
) {
    let Some(display) = tree[id].used_display() else {
        return;
    };
    let is_context = over.is_none();
    let mut own = (Vec::new(), Vec::new());
    let over = over.unwrap_or(&mut own.0);
    let floats = floats.unwrap_or(&mut own.1);
    // `layout_children` stay borrowed: a box is built once.
    if let Some(children) = &*tree[id].layout_children.borrow() {
        let items = matches!(display.inside(), DisplayInside::Flex | DisplayInside::Grid);
        // A box out of flow belongs to its containing block, which lists it.
        let here = |c: &BoxId| {
            tree[*c]
                .oof_containing_block
                .get()
                .is_none_or(|cb| cb == id || order.1.contains(c))
        };
        let hoisted = tree[id].hoisted_children.borrow();
        let hoisted = hoisted.iter().copied().filter(|&c| {
            tree.nodes
                .get(c)
                .is_some_and(|n| n.layout_parent.get() != Some(id) && !order.1.contains(&c))
        });
        let mut in_flow: Vec<BoxId> = Vec::with_capacity(children.len());
        for (c, item) in children
            .iter()
            .copied()
            .filter(here)
            .map(|c| (c, items))
            .chain(hoisted.map(|c| (c, false)))
        {
            let node = &tree[c];
            let Some(style) = node.primary_styles() else {
                in_flow.push(c);
                build(tree, order, c, Some(&mut *over), Some(&mut *floats));
                continue;
            };
            let positioned = node.taffy_position() != taffy::Position::Static;
            let context = node.is_stacking_context_root(item);
            let level = if positioned || context {
                match node.z_index() {
                    _ if !positioned && !item => Some(Level::Over(0)),
                    z if z < 0 => Some(Level::Below(z)),
                    z => Some(Level::Over(z)),
                }
            } else {
                (!item && style.slow_clone_float() != Float::None).then_some(Level::Float)
            };
            match level {
                None => in_flow.push(c),
                Some(level) => {
                    let list = if level == Level::Float {
                        &mut *floats
                    } else {
                        &mut *over
                    };
                    list.push(Lifted {
                        node_id: c,
                        level,
                        place: std::cell::Cell::new(None),
                    });
                }
            }
            // Painted as a whole, its floats with it.
            let whole = level.is_some() || item || tree[id].is_inline_root();
            build(
                tree,
                order,
                c,
                (!context).then_some(&mut *over),
                (!whole).then_some(&mut *floats),
            );
        }
        if items {
            in_flow.sort_by_cached_key(|&c| {
                tree[c].primary_styles().map_or(0, |s| s.slow_clone_order())
            });
        }
        *tree[id].paint_children.borrow_mut() = Some(in_flow);
    }
    let (mut children, floats) = own;
    children.extend(floats);
    if is_context || !children.is_empty() {
        children.sort_by_key(|c: &Lifted| (c.level, order.0[c.node_id]));
        let open = children.iter().any(|c| {
            (is_context && order.1.contains(&c.node_id))
                || tree[c.node_id]
                    .stacking_context
                    .get()
                    .is_some_and(|s| s.open)
        });
        let _ = tree[id]
            .stacking_context
            .set(Box::new(StackingContext { children, open }));
    }
}
