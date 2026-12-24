//! pageon's box tree and layout: boxes built from the document and the styler's styles, laid
//! out with Taffy (block, flex, grid, tables) and Parley (inline formatting contexts).

pub(crate) mod construct;
pub(crate) mod inline;
pub(crate) mod layout;
pub(crate) mod list;
pub(crate) mod paint;
pub(crate) mod parley_style;
pub(crate) mod replaced;
pub(crate) mod resolved;
pub(crate) mod table;
pub(crate) mod text_transform;
pub(crate) mod tree;

use style::values::specified::box_::{DisplayInside, DisplayOutside};
use taffy::AvailableSpace;

use self::tree::{BoxId, Kind, Node, Tree};

/// Builds the box tree of `dom` and lays it out at the viewport.
pub(crate) fn lay_out(dom: &pageon_dom::Dom, build: &tree::Build<'_>) -> Tree {
    with_text_contexts(|fonts, layouts| lay_out_with(dom, build, fonts, layouts))
}

fn with_text_contexts<T>(
    f: impl FnOnce(&mut parley::FontContext, &mut parley::LayoutContext<tree::TextBrush>) -> T,
) -> T {
    type Contexts = (parley::FontContext, parley::LayoutContext<tree::TextBrush>);
    thread_local! {
        /// The font and layout contexts, kept between layouts: fonts are registered once and
        /// shaping caches stay warm.
        static CONTEXTS: std::cell::RefCell<Option<Contexts>> = const { std::cell::RefCell::new(None) };
    }
    let (mut fonts, mut layouts) = CONTEXTS
        .with(|c| c.borrow_mut().take())
        .unwrap_or_else(|| (crate::fonts::context(), parley::LayoutContext::new()));
    let result = f(&mut fonts, &mut layouts);
    CONTEXTS.with(|c| *c.borrow_mut() = Some((fonts, layouts)));
    result
}

fn lay_out_with(
    dom: &pageon_dom::Dom,
    build: &tree::Build<'_>,
    fonts: &mut parley::FontContext,
    layouts: &mut parley::LayoutContext<tree::TextBrush>,
) -> Tree {
    let mut tree = Tree::build(dom, build);
    construct::Construct::new(&mut tree, build.styler, fonts, layouts).run();
    let floated = float_dependent(&tree);
    let prev_floated = std::mem::take(&mut tree.floated);
    let kept = take_over(&mut tree, &floated, &prev_floated);
    tree.floated = floated;
    // Layout starts at the root element.
    let root = tree[tree.root()]
        .children
        .iter()
        .copied()
        .find(|&c| tree[c].kind == Kind::Element);
    if let Some(root) = root {
        let available = taffy::Size {
            width: AvailableSpace::Definite(build.viewport.width as f32),
            height: AvailableSpace::Definite(build.viewport.height as f32),
        };
        let mut pass = layout::Pass {
            tree: &mut tree,
            fonts,
            layouts,
        };
        taffy::compute_root_layout(&mut pass, taffy::NodeId::from(root), available);
        restore(pass.tree, kept);
        taffy::round_layout(&mut pass, taffy::NodeId::from(root));
    }
    tree
}

/// Gives each box whose subtree did not change since `prev` (same id and signature) the
/// layout state it had there: Taffy's cache and results, grid details, the out-of-flow boxes
/// it holds, a text control's laid-out text and a legend's overlap. Taffy then answers
/// unchanged subtrees from their caches; their descendants keep their results. A box whose
/// layout depends on floats outside it, now or in `prev`, starts empty (Taffy's cache key
/// has no float context), and so do its layout ancestors: a cached ancestor would never lay it out.
fn take_over(tree: &mut Tree, floats: &[bool], prev_floats: &[bool]) -> Vec<Kept> {
    let mut kept = Vec::new();
    let len = tree.nodes.len();
    let mut keep: Vec<bool> = (0..len)
        .map(|id| {
            let n = &tree.nodes[id];
            n.is_element()
                && n.kind != Kind::Vacant
                && n.sig != 0
                && n.prev_kind == n.kind
                && n.prev_sig == n.sig
                && !floats[id]
                && !prev_floats.get(id).copied().unwrap_or(false)
        })
        .collect();
    for id in 0..len {
        let n = &tree.nodes[id];
        if keep[id] || !n.is_element() || n.kind == Kind::Vacant {
            continue;
        }
        let mut up = n.layout_parent.get();
        while let Some(p) = up.filter(|&p| keep[p]) {
            keep[p] = false;
            up = tree.nodes[p].layout_parent.get();
        }
    }
    for (id, &keep) in keep.iter().enumerate() {
        let n = &mut tree.nodes[id];
        let before = std::mem::replace(&mut n.prev_special, tree::Special::None);
        n.prev_style = None;
        if n.kind == Kind::Vacant {
            continue;
        }
        // Scroll offsets come from the page's; results start empty, as a fresh box's:
        // layout sets them unless an ancestor's final layout comes from the cache
        // ([`restore`]).
        n.layout.scroll = kurbo::Vec2::ZERO;
        n.layout.hit.set(false);
        n.layout.performed = false;
        n.layout.layout = taffy::Layout::new();
        let unrounded = std::mem::replace(&mut n.layout.unrounded, taffy::Layout::new());
        let detailed =
            std::mem::replace(&mut n.detailed_layout_info, taffy::DetailedLayoutInfo::None);
        let hoisted = std::mem::take(n.hoisted_children.get_mut());
        let containing_block = n.oof_containing_block.replace(None);
        if !keep {
            n.layout.clear();
            if n.is_element() {
                tree.stats.fresh += 1;
            }
            continue;
        }
        kept.push(Kept {
            id,
            unrounded,
            detailed,
            hoisted,
            containing_block,
        });
        match (&mut n.special, before) {
            (tree::Special::TextInput(new), tree::Special::TextInput(mut old)) => {
                new.layout = std::mem::take(&mut old.layout);
            }
            (
                tree::Special::Legend { overlap, .. },
                tree::Special::Legend {
                    overlap: before, ..
                },
            ) => *overlap = before,
            // The grid a table's layout computed: paint draws collapsed borders from it.
            (tree::Special::Table(new), tree::Special::Table(old)) => {
                *new.computed_grid_info.borrow_mut() = old.computed_grid_info.take();
            }
            _ => {}
        }
        tree.stats.reused += 1;
    }
    kept
}

/// A taken-over box's results from the previous layout.
struct Kept {
    id: BoxId,
    unrounded: taffy::Layout,
    detailed: taffy::DetailedLayoutInfo<style::Atom>,
    hoisted: Vec<BoxId>,
    containing_block: Option<BoxId>,
}

/// Gives taken-over boxes their previous results back where this layout did not lay them
/// out: below a box whose final layout came from the cache. A box answered from the cache
/// itself keeps what its own layout made (its grid details, the out-of-flow boxes it holds);
/// its place is its parent's to set. Elsewhere a box keeps what this layout gave it, as in a
/// fresh layout (nothing, when layout did not reach it).
fn restore(tree: &mut Tree, kept: Vec<Kept>) {
    if kept.is_empty() {
        return;
    }
    let len = tree.nodes.len();
    // A hoisted out-of-flow box is placed by its containing block: by this layout's when that
    // one laid it out, else by the previous layout's.
    let mut placed_by = vec![None; len];
    for k in &kept {
        placed_by[k.id] = k.containing_block;
    }
    let mut covered = vec![false; len];
    let mut stack = vec![tree.root()];
    while let Some(p) = stack.pop() {
        let below = covered[p] || tree.nodes[p].layout.hit.get();
        for &c in tree.nodes[p].layout_children.borrow().iter().flatten() {
            covered[c] = match (tree.nodes[c].oof_containing_block.get(), placed_by[c]) {
                (Some(_), _) => false,
                (None, Some(cb)) => covered[cb] || tree.nodes[cb].layout.hit.get(),
                (None, None) => below,
            };
            stack.push(c);
        }
    }
    for k in kept {
        let n = &mut tree.nodes[k.id];
        let own = covered[k.id] || n.layout.hit.get();
        if covered[k.id] {
            n.layout.unrounded = k.unrounded;
            n.oof_containing_block.set(k.containing_block);
        }
        if own {
            n.detailed_layout_info = k.detailed;
            *n.hoisted_children.get_mut() = k.hoisted;
        }
    }
}

/// Whether layout lays the box out with block layout or as an inline formatting context:
/// the boxes whose children share a block formatting context (the layout pass's dispatch).
fn block_layout(n: &Node) -> bool {
    n.kind == Kind::Document
        || (n.flags.inline_root && !n.flags.table_root)
        || (!n.flags.table_root
            && matches!(
                layout::taffy_display(n),
                taffy::Display::Block | taffy::Display::FlowRoot
            ))
}

/// Boxes laid out inside a block formatting context they share with floats: Taffy hands
/// them that context (laid out with block layout or inline, in flow, not starting their
/// own), so their layout depends on floats outside their subtree.
fn float_dependent(tree: &Tree) -> Vec<bool> {
    use style::values::computed::Overflow;
    let len = tree.nodes.len();
    // Each box's formatting context: the box that started it.
    let mut context = vec![usize::MAX; len];
    let mut inherits = vec![false; len];
    let mut has_floats = vec![false; len];
    let root = tree.root();
    context[root] = root;
    let mut stack = vec![root];
    while let Some(p) = stack.pop() {
        let parent = &tree.nodes[p];
        let flow_parent = block_layout(parent);
        let children = parent.layout_children.borrow().clone().unwrap_or_default();
        for c in children {
            let n = &tree.nodes[c];
            let starts_own = n.is_out_of_flow()
                || !block_layout(n)
                || (!n.flags.inline_root && layout::taffy_display(n) == taffy::Display::FlowRoot)
                || n.primary_styles().is_none_or(|s| {
                    let b = s.get_box();
                    !matches!(b.overflow_x, Overflow::Visible | Overflow::Clip)
                        || !matches!(b.overflow_y, Overflow::Visible | Overflow::Clip)
                        || !b.contain.is_empty()
                });
            let inherit = flow_parent && !starts_own;
            inherits[c] = inherit;
            context[c] = if inherit { context[p] } else { c };
            if flow_parent
                && n.primary_styles()
                    .is_some_and(|s| s.get_box().float != style::computed_values::float::T::None)
            {
                has_floats[context[p]] = true;
            }
            stack.push(c);
        }
    }
    (0..len)
        .map(|i| inherits[i] && context[i] != usize::MAX && has_floats[context[i]])
        .collect()
}

/// The box a box's location is relative to: its containing block when it is hoisted out of
/// flow, otherwise its parent in the box tree.
pub(crate) fn containing_block(n: &Node) -> Option<BoxId> {
    n.oof_containing_block
        .get()
        .or_else(|| n.layout_parent.get())
}

/// The document position of a box's border box from its unrounded layout.
fn unrounded_position(tree: &Tree, id: BoxId) -> (f32, f32) {
    let mut pos = (0.0, 0.0);
    let mut current = Some(id);
    while let Some(c) = current {
        let n = &tree[c];
        pos.0 += n.unrounded_layout().location.x - n.scroll_offset().x as f32;
        pos.1 += n.unrounded_layout().location.y - n.scroll_offset().y as f32;
        current = containing_block(n);
    }
    pos
}

/// A non-atomic inline element: no box of its own, it is a style span in its inline root's
/// text layout.
pub(crate) fn is_non_atomic_inline(n: &Node) -> bool {
    if !construct::has_element_data(n)
        || n.is_inline_root()
        || (replaced::is_inline_box_element(&n.tag) && n.inline_alt().is_none())
    {
        return false;
    }
    n.primary_styles().is_some_and(|s| {
        let d = s.slow_clone_display();
        d.outside() == DisplayOutside::Inline && d.inside() == DisplayInside::Flow
    })
}

/// The inline root a box is in (itself, if it is one).
pub(crate) fn inline_root_ancestor(tree: &Tree, id: BoxId) -> Option<BoxId> {
    let mut at = id;
    loop {
        if tree[at].is_inline_root() {
            return Some(at);
        }
        at = tree[at].layout_parent.get()?;
    }
}

/// A tall neighbour expands the line, but not a text span's box or hit area.
fn text_bounds(run: &parley::layout::GlyphRun<'_, tree::TextBrush>) -> std::ops::Range<f32> {
    let font = run.run().font_metrics();
    let leading = font.leading.round() / 2.;
    let top = run.baseline() - font.ascent.round() - leading.floor();
    let bottom = run.baseline() + font.descent.round() + leading.ceil();
    top..bottom
}

fn inline_border_box(tree: &Tree, root_id: BoxId, id: BoxId) -> Option<crate::Rect> {
    let inline = tree[root_id].inline_layout.as_ref()?;
    let layout = &inline.layout;
    // Small paragraphs rarely need a second query. Avoid allocating an index for them.
    if layout.styles().len() + layout.inline_boxes().len() <= 16
        || (inline.text.is_empty() && layout.inline_boxes().len() == 0)
    {
        let mut rect = None;
        visit_inline_boxes(tree, root_id, inline, Some(id), |_, r| {
            rect = Some(rect.map_or(r, |a| union_box(a, r)))
        });
        return rect;
    }
    let bounds = inline.span_bounds.get_or_init(|| {
        let mut boxes = foldhash::HashMap::default();
        visit_inline_boxes(tree, root_id, inline, None, |span, r| {
            boxes
                .entry(span)
                .and_modify(|a| *a = union_box(*a, r))
                .or_insert(r);
        });
        boxes
    });
    bounds.get(&id).copied()
}

fn union_box(a: crate::Rect, b: crate::Rect) -> crate::Rect {
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);
    crate::Rect {
        x,
        y,
        width: (a.x + a.width).max(b.x + b.width) - x,
        height: (a.y + a.height).max(b.y + b.height) - y,
    }
}

/// Emit one snapped rectangle per span per line, optionally for just one span.
fn visit_inline_boxes(
    tree: &Tree,
    root_id: BoxId,
    inline: &tree::TextLayout,
    target: Option<BoxId>,
    mut emit: impl FnMut(BoxId, crate::Rect),
) {
    use parley::PositionedLayoutItem;

    let (ox, oy) = unrounded_position(tree, root_id);
    let layout = &inline.layout;
    let scale = layout.scale();
    let root_layout = tree[root_id].unrounded_layout();
    let inset = root_layout.padding + root_layout.border;
    let (origin_x, origin_y) = (inset.left, inset.top + inline.block_offset);
    // An empty line positions descendants without creating a hit target.
    if inline.text.is_empty() && layout.inline_boxes().len() == 0 {
        if let Some(id) = target {
            emit(
                id,
                crate::Rect {
                    x: snap(f64::from(ox) + f64::from(origin_x)),
                    y: snap(f64::from(oy) + f64::from(origin_y)),
                    ..crate::Rect::default()
                },
            );
        }
        return;
    }
    for line in layout.lines() {
        let mut spans = std::collections::HashMap::new();
        let mut single: Option<taffy::Rect<f32>> = None;
        for item in line.items() {
            let (mut at, left, top, right, bottom) = match item {
                PositionedLayoutItem::GlyphRun(run) => {
                    let bounds = text_bounds(&run);
                    (
                        run.style().brush.id,
                        run.offset(),
                        bounds.start,
                        run.offset() + run.advance(),
                        bounds.end,
                    )
                }
                PositionedLayoutItem::InlineBox(b) => {
                    (b.id as BoxId, b.x, b.y, b.x + b.width, b.y + b.height)
                }
            };
            while at != root_id {
                if target.is_none() || target == Some(at) {
                    let rect = if target.is_some() {
                        &mut single
                    } else {
                        spans.entry(at).or_insert(None)
                    };
                    *rect = Some(match *rect {
                        Some(r) => taffy::Rect::<f32> {
                            left: r.left.min(left),
                            top: r.top.min(top),
                            right: r.right.max(right),
                            bottom: r.bottom.max(bottom),
                        },
                        None => taffy::Rect {
                            left,
                            top,
                            right,
                            bottom,
                        },
                    });
                    if target.is_some() {
                        break;
                    }
                }
                let Some(parent) = tree[at].parent else { break };
                at = parent;
            }
        }
        for (span, rect) in spans.into_iter().chain(target.map(|id| (id, single))) {
            let Some(r) = rect else { continue };
            let left = origin_x + r.left / scale;
            let top = origin_y + r.top / scale;
            let right = origin_x + r.right / scale;
            let bottom = origin_y + r.bottom / scale;
            emit(
                span,
                crate::Rect {
                    x: snap(f64::from(ox) + f64::from(left)),
                    y: snap(f64::from(oy) + f64::from(top)),
                    width: snap(f64::from(right - left)),
                    height: snap(f64::from(bottom - top)),
                },
            );
        }
    }
}

/// A geometry value snapped to a 1/64 px grid (accumulated `f32` error is not reported).
fn snap(v: f64) -> f32 {
    ((v * 64.0).round() / 64.0) as f32
}

/// A box's border box in document coordinates, as scripts see it (`getBoundingClientRect` at
/// scroll 0,0): from its unrounded layout, or for a non-atomic inline the union of its line
/// fragments (`None` when it has none).
pub(crate) fn border_box(tree: &Tree, id: BoxId) -> Option<crate::Rect> {
    if is_non_atomic_inline(&tree[id])
        && let Some(root) = inline_root_ancestor(tree, id)
    {
        return inline_border_box(tree, root, id);
    }
    let (x, y) = unrounded_position(tree, id);
    let size = tree[id].unrounded_layout().size;
    Some(crate::Rect {
        x: snap(f64::from(x)),
        y: snap(f64::from(y)),
        width: snap(f64::from(size.width)),
        height: snap(f64::from(size.height)),
    })
}

#[test]
fn dense_spans_match_direct_scans_after_reflow() {
    use crate::{Layout, LayoutOptions, Viewport};
    let html = format!(
        "<main style='padding:3.2px'>{}</main>",
        "<span>Start <b>mixed <small>text</small></b><i></i><button>OK</button> end </span>"
            .repeat(40)
    );
    let dom = pageon_dom::parse_document(&html, Default::default());
    let mut previous = None;
    for width in [801, 193] {
        let layout = Layout::again(
            &dom,
            Viewport { width, height: 600 },
            &[],
            None,
            &LayoutOptions::default(),
            previous,
        );
        let tree = &layout.tree;
        let mut checked = 0;
        for &id in tree.by_dom.values() {
            if !is_non_atomic_inline(&tree[id]) {
                continue;
            }
            let Some(root) = inline_root_ancestor(tree, id) else {
                continue;
            };
            let inline = tree[root].inline_layout.as_ref().unwrap();
            let found = inline_border_box(tree, root, id);
            let mut direct = None;
            visit_inline_boxes(tree, root, inline, Some(id), |_, r| {
                direct = Some(direct.map_or(r, |a| union_box(a, r)))
            });
            assert_eq!(found, direct, "width {width}, box {id}");
            assert!(inline.span_bounds.get().is_some());
            checked += 1;
        }
        assert_eq!(checked, 160);
        previous = Some(layout);
    }
}
