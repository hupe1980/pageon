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
pub(crate) mod sticky;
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
    take_over(&mut tree, &floated, &prev_floated);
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
        icb_overflow(pass.tree, root);
        forget_unreached(pass.tree);
        round(pass.tree, root);
    }
    tree
}

/// Adds the `position: absolute` boxes the initial containing block holds (no positioned
/// ancestor: an absolutely positioned body, a banner at `top: 3000px`) to the root's
/// scrollable overflow, so the page scrolls through them as in Chrome. Taffy places them
/// without counting them. `position: fixed` boxes stay with the viewport. So does what
/// overflows a body whose `overflow` is the viewport's: Taffy takes that body for a scroll
/// container of its own.
fn icb_overflow(tree: &mut Tree, root: BoxId) {
    let hoisted = tree[root].hoisted_children.borrow().clone();
    let mut grown = tree[root].layout.unrounded.scrollable_overflow_rect.rect();
    for h in hoisted {
        let fixed = tree[h]
            .primary_styles()
            .is_some_and(|s| s.slow_clone_position() == style::computed_values::position::T::Fixed);
        if fixed {
            continue;
        }
        let l = &tree[h].layout.unrounded;
        let o = l.scrollable_overflow_rect.rect();
        grown.right = grown.right.max(l.location.x + l.size.width.max(o.right));
        grown.bottom = grown.bottom.max(l.location.y + l.size.height.max(o.bottom));
    }
    let body = tree[root].children.iter().copied().find(|&c| {
        tree[c].tag == html5ever::local_name!("body") && paint::propagates_overflow(tree, &tree[c])
    });
    if let Some(b) = body
        && let Some(style) = tree[b].primary_styles()
    {
        use style::values::computed::Overflow;
        let scrolls = |o: Overflow| matches!(o, Overflow::Auto | Overflow::Scroll);
        let l = &tree[b].layout.unrounded;
        let o = l.scrollable_overflow_rect.rect();
        if scrolls(style.get_box().overflow_x) {
            grown.right = grown.right.max(l.location.x + o.right);
        }
        if scrolls(style.get_box().overflow_y) {
            grown.bottom = grown.bottom.max(l.location.y + o.bottom);
        }
    }
    let l = &mut tree[root].layout.unrounded;
    l.scrollable_overflow_rect =
        taffy::ScrollableOverflow::new(grown, l.scrollable_overflow_rect.is_reversed());
}

/// Gives each box whose subtree did not change since `prev` (same id and signature) the
/// layout state it had there, by leaving it in place: Taffy's cache and results, grid details,
/// the out-of-flow boxes it holds, a text control's laid-out text and a legend's overlap.
/// Taffy then answers unchanged subtrees from their caches, and their descendants keep their
/// results; a kept box Taffy lays out again gets new ones (Taffy sets the results of every
/// box it places, and a box's hoisted boxes as it lays the box out). Other boxes start empty.
/// A box whose layout depends on floats outside it, now or in `prev`, starts empty (Taffy's
/// cache key has no float context), and so do its layout ancestors: a cached ancestor would
/// never lay it out.
#[inline(never)]
fn take_over(tree: &mut Tree, floats: &[bool], prev_floats: &[bool]) {
    let len = tree.nodes.len();
    // What the previous layout set for itself only (scroll offsets come from the page's).
    for id in std::mem::take(tree.book.touched.get_mut()) {
        if let Some(n) = tree.nodes.get_mut(id) {
            n.layout.scroll = kurbo::Vec2::ZERO;
            n.layout.hit.set(false);
            n.layout.performed = false;
            n.layout.placed = false;
        }
    }
    // Boxes that start empty: placed boxes other than elements whose subtree is as before,
    // boxes beside floats now or before, and the layout ancestors of the elements among
    // them. Adopted boxes are as before.
    let mut empty = vec![false; len];
    let mut starts: Vec<BoxId> = Vec::new();
    let mut placed_elements = 0;
    for &id in &tree.book.placed {
        let n = &tree.nodes[id];
        if n.kind == Kind::Vacant {
            continue;
        }
        placed_elements += usize::from(n.is_element());
        let same = n.is_element() && n.sig != 0 && n.prev_kind == n.kind && n.prev_sig == n.sig;
        if !same {
            empty[id] = true;
            starts.push(id);
        }
    }
    for id in 0..len {
        if (floats[id] || prev_floats.get(id).copied().unwrap_or(false))
            && !empty[id]
            && tree.nodes[id].kind != Kind::Vacant
        {
            empty[id] = true;
            starts.push(id);
        }
    }
    for i in 0..starts.len() {
        if !tree.nodes[starts[i]].is_element() {
            continue;
        }
        let mut up = tree.nodes[starts[i]].layout_parent.get();
        while let Some(p) = up.filter(|&p| !empty[p]) {
            empty[p] = true;
            starts.push(p);
            up = tree.nodes[p].layout_parent.get();
        }
    }
    let mut fresh = 0;
    for &id in &starts {
        let n = &mut tree.nodes[id];
        n.layout.clear();
        n.layout.layout = taffy::Layout::new();
        n.layout.rounded_at = None;
        n.layout.unrounded = taffy::Layout::new();
        n.detailed_layout_info = taffy::DetailedLayoutInfo::None;
        n.hoisted_children.get_mut().clear();
        n.oof_containing_block.set(None);
        fresh += usize::from(n.is_element());
    }
    // A placed box keeps nothing of the previous build's but what layout reads back.
    for &id in &tree.book.placed {
        let n = &mut tree.nodes[id];
        let before = std::mem::replace(&mut n.prev_special, tree::Special::None);
        n.prev_style = None;
        if n.kind == Kind::Vacant || empty[id] {
            continue;
        }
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
    }
    tree.stats.fresh += fresh;
    tree.stats.reused += (placed_elements + tree.book.adopted_elements).saturating_sub(fresh);
}

/// Kept boxes this layout did not reach lose what the previous layout gave them, as in a
/// fresh layout: a box under one laid out now that did not place it (a box moved under an
/// `<svg>`, whose children are not laid out), and the boxes under it this layout did not
/// place. Boxes under a box answered from the cache were not placed either and keep theirs.
#[inline(never)]
fn forget_unreached(tree: &mut Tree) {
    const UNKNOWN: u8 = 0;
    const KEEP: u8 = 1;
    const FORGET: u8 = 2;
    let laid_out = |n: &Node| (n.layout.performed || n.layout.placed) && !n.layout.hit.get();
    // Only placed boxes, boxes that lost their layout parent and boxes held by boxes laid out
    // now can be unreached first.
    let mut candidates = tree.book.placed.clone();
    candidates.extend_from_slice(&tree.book.orphans);
    for &id in tree.book.touched.borrow().iter() {
        let n = &tree.nodes[id];
        if laid_out(n) {
            candidates.extend(n.layout_children.borrow().iter().flatten().copied());
            candidates.extend(n.hoisted_children.borrow().iter().copied());
        }
    }
    let len = tree.nodes.len();
    let mut state = vec![UNKNOWN; len];
    let mut chain = Vec::new();
    let mut forgotten = Vec::new();
    for id in candidates {
        // Up the containing boxes to one whose state is known or follows from its own.
        let mut c = id;
        let found = loop {
            if state[c] != UNKNOWN {
                break state[c];
            }
            let n = &tree.nodes[c];
            if n.kind == Kind::Vacant || n.layout.placed {
                state[c] = KEEP;
                break KEEP;
            }
            chain.push(c);
            let Some(p) = containing_block(n).filter(|&p| p != c && chain.len() <= len) else {
                break FORGET;
            };
            let l = &tree.nodes[p];
            if l.layout.hit.get() {
                // Below a box answered from the cache: not laid out, keeps its results.
                break KEEP;
            }
            if laid_out(l) {
                break FORGET;
            }
            c = p;
        };
        for c in chain.drain(..) {
            state[c] = found;
            if found == FORGET {
                forgotten.push(c);
            }
        }
    }
    // And what is under an unreached box, unless placed.
    let mut i = 0;
    while i < forgotten.len() {
        let n = &tree.nodes[forgotten[i]];
        let under: Vec<BoxId> = n
            .layout_children
            .borrow()
            .iter()
            .flatten()
            .chain(n.hoisted_children.borrow().iter())
            .copied()
            .collect();
        for c in under {
            if state[c] == UNKNOWN && !tree.nodes[c].layout.placed {
                state[c] = FORGET;
                forgotten.push(c);
            }
        }
        i += 1;
    }
    for id in forgotten {
        let n = &mut tree.nodes[id];
        n.layout.unrounded = taffy::Layout::new();
        n.layout.layout = taffy::Layout::new();
        n.layout.rounded_at = None;
        n.detailed_layout_info = taffy::DetailedLayoutInfo::None;
        n.oof_containing_block.set(None);
        n.hoisted_children.get_mut().clear();
    }
}

/// Rounds the layout to whole pixels as Taffy's `round_layout` does (edges from document
/// positions, so that adjacent boxes meet), but only where something was laid out or moved: a
/// box this layout did not lay out (answered from the cache, or below one) at the document
/// position of the last rounding keeps its subtree's rounded results.
#[inline(never)]
fn round(tree: &mut Tree, root: BoxId) {
    fn r(v: f32) -> f32 {
        (v + 0.5).floor()
    }
    let mut stack = vec![(root, 0.0f32, 0.0f32)];
    while let Some((id, parent_x, parent_y)) = stack.pop() {
        let n = &mut tree.nodes[id];
        let u = n.layout.unrounded;
        let (x, y) = (parent_x + u.location.x, parent_y + u.location.y);
        let mut l = u;
        l.location.x = r(x) - r(parent_x);
        l.location.y = r(y) - r(parent_y);
        l.size.width = r(x + u.size.width) - r(x);
        l.size.height = r(y + u.size.height) - r(y);
        l.scrollbar_size.width = r(u.scrollbar_size.width);
        l.scrollbar_size.height = r(u.scrollbar_size.height);
        l.border.left = r(x + u.border.left) - r(x);
        l.border.right = r(x + u.size.width) - r(x + u.size.width - u.border.right);
        l.border.top = r(y + u.border.top) - r(y);
        l.border.bottom = r(y + u.size.height) - r(y + u.size.height - u.border.bottom);
        l.padding.left = r(x + u.padding.left) - r(x);
        l.padding.right = r(x + u.size.width) - r(x + u.size.width - u.padding.right);
        l.padding.top = r(y + u.padding.top) - r(y);
        l.padding.bottom = r(y + u.size.height) - r(y + u.size.height - u.padding.bottom);
        let overflow = u.scrollable_overflow_rect;
        let edge = |offset: f32, e: f32| {
            let rounded = r(offset + e) - r(offset);
            // Left and top keep -0.0 (the overflow packs right and bottom signs itself).
            if rounded == 0.0 {
                rounded.copysign(e)
            } else {
                rounded
            }
        };
        let o = overflow.rect();
        l.scrollable_overflow_rect = taffy::ScrollableOverflow::new(
            taffy::Rect {
                left: edge(x, o.left),
                right: edge(x, o.right),
                top: edge(y, o.top),
                bottom: edge(y, o.bottom),
            },
            overflow.is_reversed(),
        );
        n.layout.layout = l;
        let laid_out = n.layout.performed || (n.layout.placed && !n.layout.hit.get());
        let still = !laid_out && n.layout.rounded_at == Some((x, y));
        n.layout.rounded_at = Some((x, y));
        if still {
            continue;
        }
        // In-flow children here; out-of-flow ones from the box whose hoisted boxes they are.
        let first = stack.len();
        for &c in n.layout_children.get_mut().iter().flatten() {
            stack.push((c, x, y));
        }
        let mut i = first;
        while i < stack.len() {
            if tree.nodes[stack[i].0].is_out_of_flow() {
                stack.swap_remove(i);
            } else {
                i += 1;
            }
        }
        for &h in tree.nodes[id].hoisted_children.get_mut().iter() {
            stack.push((h, x, y));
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
#[inline(never)]
fn float_dependent(tree: &Tree) -> Vec<bool> {
    use style::values::computed::Overflow;
    let len = tree.nodes.len();
    // No float anywhere: nothing is laid out beside one.
    if !tree.nodes[tree.root()].floats_below {
        return vec![false; len];
    }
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
        let children = parent.layout_children.borrow();
        for &c in children.iter().flatten() {
            let n = &tree.nodes[c];
            let starts_own = n.is_out_of_flow()
                || !block_layout(n)
                || n.size_container().is_some()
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
            // A box starting its own context with no float below: nothing in it is beside one.
            if inherit || n.floats_below {
                stack.push(c);
            }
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
        let by = n.shift.get() - n.scroll_offset();
        pos.0 += n.unrounded_layout().location.x + by.x as f32;
        pos.1 += n.unrounded_layout().location.y + by.y as f32;
        current = containing_block(n);
    }
    pos
}

/// The border box's bounding box in document coordinates when it or a containing block is
/// transformed (as `getBoundingClientRect`); `None` when none is (the plain sum of offsets).
fn transformed_box(tree: &Tree, id: BoxId) -> Option<kurbo::Rect> {
    let chain = || std::iter::successors(Some(id), |&c| containing_block(&tree[c]));
    if chain().all(|c| tree[c].transform.get().is_none()) {
        return None;
    }
    let size = tree[id].unrounded_layout().size;
    let mut r = kurbo::Rect::new(0.0, 0.0, f64::from(size.width), f64::from(size.height));
    for c in chain() {
        let n = &tree[c];
        if let Some(t) = n.transform.get() {
            r = t.transform_rect_bbox(r);
        }
        let at = n.unrounded_layout().location;
        r = r + kurbo::Vec2::new(f64::from(at.x), f64::from(at.y)) + n.shift.get()
            - n.scroll_offset();
    }
    Some(r)
}

/// From a box's border box to the document.
pub(crate) fn to_document(tree: &Tree, id: BoxId) -> kurbo::Affine {
    std::iter::successors(Some(id), |&c| containing_block(&tree[c])).fold(
        kurbo::Affine::IDENTITY,
        |a, c| {
            let n = &tree[c];
            let at = n.unrounded_layout().location;
            let by = kurbo::Vec2::new(f64::from(at.x), f64::from(at.y)) + n.shift.get()
                - n.scroll_offset();
            kurbo::Affine::translate(by) * n.transform.get().unwrap_or_default() * a
        },
    )
}

/// The content box in the coordinates of the border box, as laid out.
pub(crate) fn content_box(n: &Node) -> kurbo::Rect {
    let l = n.unrounded_layout();
    let inset = |a: f32, b: f32| f64::from(a) + f64::from(b);
    kurbo::Rect::new(
        inset(l.border.left, l.padding.left),
        inset(l.border.top, l.padding.top),
        f64::from(l.size.width) - inset(l.border.right, l.padding.right),
        f64::from(l.size.height) - inset(l.border.bottom, l.padding.bottom),
    )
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
    let mut bounds = inline.span_bounds.borrow_mut();
    let bounds = bounds.get_or_insert_with(|| {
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
pub(crate) fn snap(v: f64) -> f32 {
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
    let size = tree[id].unrounded_layout().size;
    if let Some(r) = transformed_box(tree, id) {
        return Some(crate::Rect {
            x: snap(r.x0),
            y: snap(r.y0),
            width: snap(r.width()),
            height: snap(r.height()),
        });
    }
    let (x, y) = unrounded_position(tree, id);
    Some(crate::Rect {
        x: snap(f64::from(x)),
        y: snap(f64::from(y)),
        width: snap(f64::from(size.width)),
        height: snap(f64::from(size.height)),
    })
}

/// A box's border box in the document where nothing is scrolled or transformed: what
/// `offsetTop` and `offsetWidth` are made from.
pub(crate) fn offset_box(tree: &Tree, id: BoxId) -> Option<crate::Rect> {
    let position = |b: BoxId| {
        std::iter::successors(Some(b), |&c| containing_block(&tree[c])).fold(
            kurbo::Vec2::ZERO,
            |p, c| {
                let at = tree[c].unrounded_layout().location;
                p + kurbo::Vec2::new(f64::from(at.x), f64::from(at.y)) + tree[c].shift.get()
            },
        )
    };
    if is_non_atomic_inline(&tree[id])
        && let Some(root) = inline_root_ancestor(tree, id)
    {
        let r = inline_border_box(tree, root, id)?;
        let (x, y) = unrounded_position(tree, root);
        let p = position(root);
        return Some(crate::Rect {
            x: r.x - x + p.x as f32,
            y: r.y - y + p.y as f32,
            ..r
        });
    }
    let p = position(id);
    let size = tree[id].unrounded_layout().size;
    Some(crate::Rect {
        x: snap(p.x),
        y: snap(p.y),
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
        for id in tree.by_dom.values() {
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
            assert!(inline.span_bounds.borrow().is_some());
            checked += 1;
        }
        assert_eq!(checked, 160);
        previous = Some(layout);
    }
}
