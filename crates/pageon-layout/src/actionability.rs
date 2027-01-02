//! Visibility, viewport, cover and hit-testing: the facts behind safe acting.

use pageon_dom::NodeId;

use crate::boxes::tree::Kind;
use crate::{BoxId, Layout, Rect};

/// How a node presents to a sighted user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    /// No box (`display:none`, not mirrored, or outside the layout tree).
    NotRendered,
    /// Rendered but not perceivable: `visibility:hidden`, effective opacity 0, or zero area.
    Hidden,
    /// Rendered and perceivable.
    Visible,
}

/// Where input for an element lands, at the current scroll positions.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Reach {
    /// On it, at this point of the viewport.
    At(f32, f32),
    /// On this element, painted over all of it.
    Covered(NodeId),
    /// Behind it: `pointer-events: none`.
    NoPointer,
    /// Nowhere: no part of it is in the viewport.
    OutOfView,
}

/// How an element clips (itself or its content).
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Clip {
    /// `overflow-x` hidden or clip: content is cut at the box horizontally.
    pub(crate) x: bool,
    /// `overflow-y` hidden or clip.
    pub(crate) y: bool,
    /// `clip`, `clip-path` or `filter` that leaves nothing: the element itself, and all in it.
    pub(crate) all: bool,
    /// `overflow-x` auto or scroll: a person scrolls any of the content into the box.
    pub(crate) scroll_x: bool,
    /// `overflow-y` auto or scroll.
    pub(crate) scroll_y: bool,
    /// A scroll container: `overflow` other than `visible` and `clip`.
    pub(crate) scrolls: bool,
}

impl Clip {
    /// Content outside the box is not shown horizontally (scrolling may show it).
    pub(crate) fn cuts_x(&self) -> bool {
        self.x || self.scroll_x
    }

    /// Content outside the box is not shown vertically.
    pub(crate) fn cuts_y(&self) -> bool {
        self.y || self.scroll_y
    }
}

impl Layout {
    /// How a box clips; `None` when it does not.
    pub(crate) fn clip_of(&self, n: &crate::boxes::tree::Node) -> Option<Clip> {
        use style::values::computed::Overflow;
        if n.kind != Kind::Element {
            return None;
        }
        let cut = |o: Overflow| matches!(o, Overflow::Hidden | Overflow::Clip);
        let scroll = |o: Overflow| matches!(o, Overflow::Auto | Overflow::Scroll);
        // Typed reads: serializing every element's overflow and clip to strings took a fifth
        // of capture on long pages.
        let s = n.primary_styles()?;
        let b = s.get_box();
        let (mut ox, mut oy) = (b.overflow_x, b.overflow_y);
        // The root element's overflow (and the body's, when the root's is visible) applies to
        // the viewport, not to its own box (CSS Overflow 3 §3.3): a root 0 px tall around an
        // absolutely positioned body hides nothing. Inline boxes and `display: contents` do
        // not clip (`overflow` does not apply to them).
        if (ox, oy) != (Overflow::Visible, Overflow::Visible)
            && (crate::boxes::paint::propagates_overflow(&self.tree, n)
                || b.display.is_contents()
                || crate::boxes::is_non_atomic_inline(n))
        {
            (ox, oy) = (Overflow::Visible, Overflow::Visible);
        }
        let c = Clip {
            x: cut(ox),
            y: cut(oy),
            all: self.leaves_nothing(n, s),
            scroll_x: scroll(ox),
            scroll_y: scroll(oy),
            scrolls: ox == Overflow::Hidden || scroll(ox) || scroll(oy),
        };
        (c.x || c.y || c.all || c.scroll_x || c.scroll_y).then_some(c)
    }

    pub(crate) fn clippers(&self) -> &foldhash::HashMap<BoxId, Clip> {
        self.clippers.get_or_init(|| {
            self.tree
                .nodes
                .iter()
                .filter_map(|n| Some((n.id, self.clip_of(n)?)))
                .collect()
        })
    }

    /// Whether something inside the element is placed by a box around it, so that the
    /// element's `overflow` does not clip it: a fixed header in a collapsed wrapper.
    pub fn lets_out(&self, id: NodeId) -> bool {
        let out = self.lets_out.get_or_init(|| {
            let mut out = foldhash::HashSet::default();
            for n in &self.tree.nodes {
                let by = n.oof_containing_block.get();
                if by.is_none() && !self.fixed.contains(&n.id) {
                    continue;
                }
                let mut cur = n.parent;
                while let Some(c) = cur
                    && by != Some(c)
                {
                    out.insert(c);
                    cur = self.tree[c].parent;
                }
            }
            out
        });
        self.boxes && self.bx(id).is_some_and(|b| out.contains(&b))
    }

    /// Whether the element's own `clip`, `clip-path` or `filter` leaves nothing to see.
    fn leaves_nothing(
        &self,
        n: &crate::boxes::tree::Node,
        s: &style::properties::ComputedValues,
    ) -> bool {
        use style::computed_values::position::T as Position;
        use style::values::computed::LengthOrAuto;
        use style::values::computed::basic_shape::ClipPath;
        use style::values::generics::ClipRectOrAuto;
        use style::values::generics::effects::GenericFilter;
        let effects = s.get_effects();
        if !effects.filter.0.is_empty() {
            let shown: f32 = effects
                .filter
                .0
                .iter()
                .map(|f| match f {
                    GenericFilter::Opacity(o) => o.0,
                    _ => 1.0,
                })
                .product();
            if shown <= 0.01 {
                return true;
            }
        }
        let size = || {
            n.dom
                .and_then(|id| self.raw_box(id))
                .map_or((0.0, 0.0), |r| (r.width, r.height))
        };
        // `clip` applies to absolutely positioned boxes only.
        if let ClipRectOrAuto::Rect(r) = &effects.clip
            && matches!(
                s.slow_clone_position(),
                Position::Absolute | Position::Fixed
            )
        {
            let (w, h) = size();
            let at = |v: &LengthOrAuto, auto: f32| match v {
                LengthOrAuto::Auto => auto,
                LengthOrAuto::LengthPercentage(l) => l.px(),
            };
            if at(&r.right, w) - at(&r.left, 0.0) < 1.0 || at(&r.bottom, h) - at(&r.top, 0.0) < 1.0
            {
                return true;
            }
        }
        let clip_path = s.slow_clone_clip_path();
        if matches!(clip_path, ClipPath::None) {
            return false;
        }
        let (w, h) = size();
        crate::boxes::paint::render::clip_path::shape_leaves_nothing(
            &clip_path,
            f64::from(w),
            f64::from(h),
        )
    }

    /// Whether scrolling a box reaches only what lies right of (or below) its start: not in
    /// right-to-left boxes, vertical writing modes and reversed flex containers.
    fn scrolls_from_start(&self, b: BoxId) -> (bool, bool) {
        use style::computed_values::{direction, flex_direction, writing_mode};
        let Some(s) = self.tree[b].primary_styles() else {
            return (true, true);
        };
        let plain = s.slow_clone_writing_mode() == writing_mode::T::HorizontalTb;
        let flex = s.slow_clone_flex_direction();
        (
            plain
                && s.slow_clone_direction() == direction::T::Ltr
                && flex != flex_direction::T::RowReverse,
            plain && flex != flex_direction::T::ColumnReverse,
        )
    }

    /// Whether the page scrolls right and down only (see [`Self::scrolls_from_start`]): the
    /// root decides, or the body for it.
    fn page_scrolls_from_start(&self) -> (bool, bool) {
        let Some(root) = crate::boxes::paint::root_element(&self.tree) else {
            return (true, true);
        };
        self.tree[root]
            .children
            .iter()
            .filter(|&&c| self.tree[c].tag == html5ever::local_name!("body"))
            .chain([&root])
            .map(|&b| self.scrolls_from_start(b))
            .fold((true, true), |a, b| (a.0 && b.0, a.1 && b.1))
    }

    /// Whether a person cannot bring the element's box into sight: `clip`, `clip-path` or
    /// `filter` on it or around it leaves nothing, clipping ancestors (`overflow` hidden or
    /// clip) leave less than 1 px², or it lies where no scrolling reaches (left of or above
    /// the page or its scroll container, or a fixed box outside the viewport). What a scroll
    /// container hides does not count (a person can scroll to it). Boxes with no area of their
    /// own (`display: contents`) are where the box around them is.
    ///
    /// [`Self::visibility`] says whether the element is rendered at all; a person sees what
    /// both let through.
    pub fn out_of_sight(&self, id: NodeId) -> bool {
        let id = self.on_image(id);
        let Some(b) = self.bx(id) else {
            return false;
        };
        if !self.boxes {
            return self.out_of_sight_by_style(b);
        }
        let clippers = self.clippers();
        let Some(mut r) = self
            .box_of(id)
            .filter(|r| r.width >= 1.0 && r.height >= 1.0)
        else {
            return self.around_out_of_sight(b);
        };
        let mut cur = Some(b);
        let mut fixed = None;
        // The `overflow` of the boxes between an absolute box and its containing block does not
        // clip it.
        let mut inside = None;
        while let Some(c) = cur {
            if inside == Some(c) {
                inside = None;
            }
            if let Some(clip) = clippers.get(&c) {
                if clip.all {
                    return true;
                }
                // A fixed box is not clipped by its ancestors' overflow.
                if fixed.is_none()
                    && inside.is_none()
                    && c != b
                    && let Some(port) = self.tree[c].dom.and_then(|p| self.box_of(p))
                {
                    // Inside a scroll container, the content scrolls into its box: what the
                    // clippers further out cut is that box, not the content's place. Content
                    // before the container's start is out of reach.
                    if clip.scroll_x || clip.scroll_y {
                        let at = self.tree[c].layout.scroll;
                        let (from_left, from_top) = self.scrolls_from_start(c);
                        if (clip.scroll_x && from_left && r.x + r.width + at.x as f32 <= port.x)
                            || (clip.scroll_y && from_top && r.y + r.height + at.y as f32 <= port.y)
                        {
                            return true;
                        }
                    }
                    if clip.scroll_x {
                        r.x = port.x;
                        r.width = port.width;
                    }
                    if clip.scroll_y {
                        r.y = port.y;
                        r.height = port.height;
                    }
                    if clip.x {
                        let (x0, x1) = (r.x.max(port.x), (r.x + r.width).min(port.x + port.width));
                        r.x = x0;
                        r.width = x1 - x0;
                    }
                    if clip.y {
                        let (y0, y1) =
                            (r.y.max(port.y), (r.y + r.height).min(port.y + port.height));
                        r.y = y0;
                        r.height = y1 - y0;
                    }
                    if r.width < 1.0 || r.height < 1.0 {
                        return true;
                    }
                }
            }
            if fixed.is_none() && self.fixed.contains(&c) {
                fixed = Some(c);
            }
            inside = inside.or(self.tree[c].oof_containing_block.get());
            cur = self.tree[c].parent;
        }
        if let Some(f) = fixed {
            let view = self.viewport_rect();
            // A menu moved out by its own width overlaps by a rounding error.
            let outside = |r: &Rect| {
                r.intersect(&view)
                    .is_none_or(|v| v.width < 1.0 || v.height < 1.0)
            };
            let before = r.x + r.width <= view.x || r.y + r.height <= view.y;
            return outside(&r)
                && (before
                    || self.tree[f]
                        .dom
                        .and_then(|d| self.box_of(d))
                        .is_some_and(|p| outside(&p)));
        }
        // Only a box before the page's start asks how the page scrolls.
        if r.x + r.width > 0.0 && r.y + r.height > 0.0 {
            return false;
        }
        let (from_left, from_top) = self.page_scrolls_from_start();
        (from_left && r.x + r.width <= 0.0) || (from_top && r.y + r.height <= 0.0)
    }

    /// [`Self::out_of_sight`] of a box with no area (`display: contents`, an empty inline): it
    /// is where the box around it is, unless it is taken out of the flow.
    fn around_out_of_sight(&self, b: BoxId) -> bool {
        let mut cur = b;
        loop {
            let n = &self.tree[cur];
            if n.oof_containing_block.get().is_some() || self.fixed.contains(&cur) {
                return false;
            }
            let Some(p) = n.parent else { return false };
            cur = p;
            let Some(dom) = self.tree[p].dom else {
                continue;
            };
            if self
                .box_of(dom)
                .is_some_and(|r| r.width >= 1.0 && r.height >= 1.0)
            {
                return self.out_of_sight(dom);
            }
            if self.clippers().get(&p).is_some_and(|c| c.all || c.x || c.y) {
                return true;
            }
        }
    }

    /// [`Self::out_of_sight`] when the page has no layout, only styles: a box taken out of the
    /// flow may be anywhere, so it is not said to be seen; nor is what a box of no size cuts.
    fn out_of_sight_by_style(&self, b: BoxId) -> bool {
        use style::computed_values::position::T as Position;
        use style::values::computed::{Length, LengthPercentage, MaxSize, Overflow, Size};
        std::iter::successors(Some(b), |&c| self.tree[c].parent)
            .filter_map(|c| Some((&self.tree[c], self.tree[c].primary_styles()?)))
            .any(|(n, s)| {
                let cuts = s.get_box().overflow_y != Overflow::Visible;
                // Computed sizes: nothing is laid out, so there are no used ones.
                let small = |l: &LengthPercentage| {
                    l.percentage_relative_to(Length::new(1000.0)).px() <= 1.0
                };
                let size = s.get_position();
                let small = [&size.width, &size.height]
                    .iter()
                    .any(|v| matches!(v, Size::LengthPercentage(l) if small(&l.0)))
                    || matches!(&size.max_height, MaxSize::LengthPercentage(l) if small(&l.0));
                matches!(
                    s.slow_clone_position(),
                    Position::Absolute | Position::Fixed
                ) || self.leaves_nothing(n, s)
                    || (cuts && small)
            })
    }

    /// Whether text directly in this element is painted in no colour at all. A transparent
    /// colour over a background clipped to the text (`background-clip: text`) paints it, as
    /// does a shadow.
    pub fn text_clear(&self, id: NodeId) -> bool {
        use style::computed_values::background_clip::single_value::T as Clip;
        let Some(b) = self.bx(id) else {
            return false;
        };
        let Some(s) = self.tree[b].primary_styles() else {
            return false;
        };
        let text = s.get_inherited_text();
        let color = text
            ._webkit_text_fill_color
            .resolve_to_absolute(&text.color);
        if color.alpha > 0.01 || !text.text_shadow.0.is_empty() {
            return false;
        }
        !std::iter::successors(Some(b), |&c| self.tree[c].parent)
            .filter_map(|c| self.tree[c].primary_styles())
            .any(|s| {
                s.get_background()
                    .background_clip
                    .0
                    .iter()
                    .any(|c| matches!(c, Clip::Text | Clip::BorderAreaText))
            })
    }

    /// CSS display and visibility for element snapshots. This ignores opacity
    /// and area, which do not hide an element from assistive technology.
    /// Use [`Self::visibility`] for interactions.
    pub fn css_visibility(&self, id: NodeId) -> Visibility {
        let id = self.on_image(id);
        self.bx(id)
            .map_or(Visibility::NotRendered, |b| self.box_css_visibility(b))
    }

    fn box_css_visibility(&self, b: BoxId) -> Visibility {
        let node = &self.tree[b];
        let is_element = node.is_element();
        // display:none on the node or an ancestor: no box. Computed values are read directly
        // (not serialized): this runs for every node, over every ancestor.
        let mut cur = Some(b);
        while let Some(c) = cur {
            let n = &self.tree[c];
            if n.is_element()
                && n.primary_styles()
                    .is_none_or(|s| s.get_box().display.is_none())
            {
                return Visibility::NotRendered;
            }
            cur = n.parent;
        }
        if is_element
            && let Some(st) = node.primary_styles()
            && !matches!(
                st.slow_clone_visibility(),
                style::computed_values::visibility::T::Visible
            )
        {
            return Visibility::Hidden;
        }
        Visibility::Visible
    }

    /// Whether a node is rendered and perceivable.
    pub fn visibility(&self, id: NodeId) -> Visibility {
        let id = self.on_image(id);
        let Some(b) = self.bx(id) else {
            return Visibility::NotRendered;
        };
        let css = self.box_css_visibility(b);
        if css != Visibility::Visible {
            return css;
        }
        let node = &self.tree[b];
        if !node.is_element() {
            // Text follows its element.
            return node
                .parent
                .and_then(|p| self.tree[p].dom)
                .map_or(Visibility::Hidden, |p| self.visibility(p));
        }
        // Effective opacity: the product over the node and its ancestors.
        let opacity: f32 = std::iter::successors(Some(b), |&c| self.tree[c].parent)
            .filter_map(|c| self.tree[c].primary_styles())
            .map(|st| st.get_effects().opacity)
            .product();
        if opacity <= 0.01 {
            return Visibility::Hidden;
        }
        // Styles without a layout: no box has an area to judge.
        if !self.boxes {
            return Visibility::Visible;
        }
        // Rendered with no fragments (an empty inline, `display: contents`): hidden.
        let rect = if node.in_svg {
            self.shape_ink(id)
        } else {
            self.box_of(id)
        };
        let Some(rect) = rect else {
            return Visibility::Hidden;
        };
        // The root's (and a body's propagated) overflow is the viewport's: content past
        // a box with no area of its own is still on the page.
        if rect.area() < 1.0 && !crate::boxes::paint::propagates_overflow(&self.tree, node) {
            return Visibility::Hidden;
        }
        Visibility::Visible
    }

    /// Whether the node's box intersects the viewport at its scroll position.
    pub fn in_viewport(&self, id: NodeId) -> bool {
        self.box_of(id)
            .and_then(|r| r.intersect(&self.viewport_rect()))
            .is_some()
    }

    /// The viewport in document coordinates.
    pub fn viewport_rect(&self) -> Rect {
        let (x, y) = self.viewport_scroll();
        Rect {
            x,
            y,
            width: self.viewport.width as f32,
            height: self.viewport.height as f32,
        }
    }

    /// The root element.
    fn root_element(&self) -> Option<NodeId> {
        crate::boxes::paint::root_element(&self.tree).and_then(|b| self.tree[b].dom)
    }

    /// The topmost element at a viewport point (`None` outside the viewport).
    pub fn element_at(&self, x: f32, y: f32) -> Option<NodeId> {
        let (w, h) = (self.viewport.width as f32, self.viewport.height as f32);
        if !(0.0..=w).contains(&x) || !(0.0..=h).contains(&y) {
            return None;
        }
        // Over no box: the root element, as `elementFromPoint` answers.
        let (sx, sy) = self.viewport_scroll();
        self.hit(x + sx, y + sy).or_else(|| self.root_element())
    }

    /// The hit test at document point `x, y`, as the nearest element.
    fn hit(&self, x: f32, y: f32) -> Option<NodeId> {
        let mut b = crate::boxes::paint::hit::hit(self.paint_tree(), x, y, self.viewport_scroll())?;
        loop {
            let n = &self.tree[b];
            if n.kind == Kind::Element
                && let Some(id) = n.dom
            {
                return Some(self.area_at(id, x, y).unwrap_or(id));
            }
            b = n.parent?;
        }
    }

    /// Where input for the node lands: the centre of its part in the viewport if the node, what
    /// is in it or its `<label>` is on top there, else another point of that part.
    pub fn reach(&self, id: NodeId) -> Reach {
        let none = crate::Margin::default();
        let shape = self.is_shape(id);
        let part = self
            .root_bounds(None, &none)
            .and_then(|view| {
                let found = if shape {
                    // With its stroke: a line has no box without it.
                    let mut ink = self.shape_ink(id)?;
                    if !self.is_fixed(id) {
                        let (sx, sy) = self.viewport_scroll();
                        ink.x -= sx;
                        ink.y -= sy;
                    }
                    self.cut(None, view, &none, id, ink.into())
                } else {
                    self.intersection(None, view, &none, id)
                };
                found?.visible
            })
            .filter(|p| p.area() > 0.0);
        let Some(part) = part else {
            return Reach::OutOfView;
        };
        // The centre, then a grid: a part of the node may be free, and a link in two lines is
        // not at its centre.
        const STEPS: [f64; 5] = [0.5, 0.1, 0.3, 0.7, 0.9];
        let points = STEPS
            .iter()
            .flat_map(|fy| STEPS.iter().map(move |fx| (fx, fy)));
        let mut points = points.map(|(fx, fy)| {
            (
                (part.x0 + (part.x1 - part.x0) * fx) as f32,
                (part.y0 + (part.y1 - part.y0) * fy) as f32,
            )
        });
        // A ring, a region of a map or a slanted line is seldom in the middle of its box.
        let middle = points.next();
        let own = if shape {
            self.shape_points(id)
        } else {
            Vec::new()
        };
        let (mut around, mut over) = (None, None);
        for (x, y) in middle.into_iter().chain(own).chain(points) {
            let Some(top) = self.element_at(x, y) else {
                continue;
            };
            if self.related(id, top) || self.in_label_of(id, top) || self.in_box_of(id, top) {
                return Reach::At(x, y);
            }
            if !self.related(top, id) {
                over.get_or_insert(top);
            } else if !shape || self.is_text(top) {
                around.get_or_insert((x, y));
            }
            // Else beside a shape: the SVG or a group around it.
        }
        if self.ignores_pointer(id) || (shape && around.is_none() && over.is_none()) {
            return Reach::NoPointer;
        }
        match (around, over) {
            // Boxes the hit test does not know (`display: contents`, a part of an SVG's text).
            (Some((x, y)), _) => Reach::At(x, y),
            (None, Some(top)) => Reach::Covered(top),
            (None, None) => Reach::OutOfView,
        }
    }

    /// The element painted over all of the node's part in the viewport.
    pub fn covered_by(&self, id: NodeId) -> Option<NodeId> {
        match self.reach(id) {
            Reach::Covered(by) => Some(by),
            _ => None,
        }
    }

    fn ignores_pointer(&self, id: NodeId) -> bool {
        use style::computed_values::pointer_events::T as PointerEvents;
        self.bx(id)
            .and_then(|b| self.tree[b].primary_styles())
            .is_some_and(|s| s.slow_clone_pointer_events() == PointerEvents::None)
    }

    fn is_text(&self, id: NodeId) -> bool {
        self.bx(id).is_some_and(|b| &*self.tree[b].tag == "text")
    }

    /// Whether `a` is `b` or an ancestor of `b` (in the flat tree).
    fn related(&self, a: NodeId, b: NodeId) -> bool {
        let (Some(a), Some(b)) = (self.bx(a), self.bx(b)) else {
            return false;
        };
        std::iter::successors(Some(b), |&c| self.tree[c].parent).any(|c| c == a)
    }

    /// Whether `top` lies in the box drawn around the combobox `id`, as the value shown over its
    /// transparent field does: a click on it is one on the combobox.
    fn in_box_of(&self, id: NodeId, top: NodeId) -> bool {
        /// How much wider than the field its box is on each side: a margin and an arrow.
        const ROOM: f32 = 40.0;
        let (Some(b), Some(field)) = (self.bx(id), self.client_rect(id)) else {
            return false;
        };
        if self.tree[b].attr(&html5ever::local_name!("role")) != Some("combobox") {
            return false;
        }
        let close = |r: crate::Rect| {
            r.x >= field.x - ROOM
                && r.y >= field.y - ROOM
                && r.x + r.width <= field.x + field.width + ROOM
                && r.y + r.height <= field.y + field.height + ROOM
        };
        std::iter::successors(self.tree[b].parent, |&p| self.tree[p].parent)
            .take(4)
            .filter_map(|p| self.tree[p].dom)
            .take_while(|&p| self.client_rect(p).is_some_and(close))
            .any(|p| self.related(p, top))
    }

    /// Whether `top` lies inside the `<label>` associated with control `id`.
    fn in_label_of(&self, id: NodeId, top: NodeId) -> bool {
        let Some(b) = self.bx(id) else {
            return false;
        };
        let control_id = self.tree[b].attr(&html5ever::local_name!("id"));
        // The wrapping label, or a label[for=id] anywhere: walk up from `top`.
        let mut cur = self.bx(top);
        while let Some(c) = cur {
            let n = &self.tree[c];
            if n.is(&html5ever::local_name!("label")) {
                if n.dom.is_some_and(|l| self.related(l, id)) {
                    return true;
                }
                if let (Some(f), Some(cid)) = (n.attr(&html5ever::local_name!("for")), control_id)
                    && f == cid
                {
                    return true;
                }
            }
            cur = n.parent;
        }
        false
    }
}
