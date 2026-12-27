//! Where the shapes of an inline SVG are, and which one is at a point: answered from the tree that
//! is painted, in the coordinates of the SVG's content box.

use std::cell::OnceCell;
use std::rc::Rc;

use foldhash::HashMap;
use kurbo::{
    Affine, BezPath, ParamCurve as _, ParamCurveArclen as _, ParamCurveNearest as _, Point, Rect,
    Shape as _,
};
use pageon_dom::NodeId;
use usvg::{ClipPath, Group, Node};

use crate::boxes::tree::{BoxId, Special};
use crate::inline_svg::{GIVEN, Name};
use crate::svg::{affine, bounds, outline, pen};
use crate::{Layout, boxes};

/// `pointer-events` of a shape (SVG 2 §15.6).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Events {
    /// `auto`, `visiblePainted`.
    #[default]
    VisiblePainted,
    VisibleFill,
    VisibleStroke,
    Visible,
    Painted,
    Fill,
    Stroke,
    All,
    BoundingBox,
    None,
}

impl Events {
    /// The value an element sets in its `style` or attribute; the cascade knows only `none`.
    pub(crate) fn of(node: &pageon_dom::Node) -> Option<Self> {
        let in_style = |s: &str| {
            s.split(';')
                .filter_map(|d| d.split_once(':'))
                .filter(|(k, _)| k.trim().eq_ignore_ascii_case("pointer-events"))
                .filter_map(|(_, v)| Self::parse(v.split('!').next()?))
                .next_back()
        };
        node.attr("style")
            .and_then(in_style)
            .or_else(|| Self::parse(node.attr("pointer-events")?))
    }

    fn parse(value: &str) -> Option<Self> {
        Some(match value.trim().to_ascii_lowercase().as_str() {
            "auto" | "visiblepainted" => Self::VisiblePainted,
            "visiblefill" => Self::VisibleFill,
            "visiblestroke" => Self::VisibleStroke,
            "visible" => Self::Visible,
            "painted" => Self::Painted,
            "fill" => Self::Fill,
            "stroke" => Self::Stroke,
            "all" => Self::All,
            "bounding-box" => Self::BoundingBox,
            "none" => Self::None,
            _ => return None,
        })
    }

    /// Whether the fill and the stroke of a path can be hit.
    fn parts(self, path: &usvg::Path) -> (bool, bool) {
        let (fill, stroke) = (path.fill().is_some(), path.stroke().is_some());
        // A path without paint counts as not visible in the tree.
        let shown = path.is_visible() || (!fill && !stroke);
        match self {
            Self::VisiblePainted => (shown && fill, shown && stroke),
            Self::VisibleFill => (shown, false),
            Self::VisibleStroke => (false, shown),
            Self::Visible => (shown, shown),
            Self::Painted => (fill, stroke),
            Self::Fill => (true, false),
            Self::Stroke => (false, true),
            Self::All => (true, true),
            Self::BoundingBox | Self::None => (false, false),
        }
    }
}

/// How the parsed tree keeps an element.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// A `<g>`, by its id.
    Group,
    /// A `<use>`, by its id; what is in it are copies without one.
    Copies,
    /// A shape, an image or a `<text>`, by its id.
    Leaf,
    /// A `<text>`.
    Text,
    /// A part of a `<text>`: nothing of its own.
    TextPart,
    /// Not itself: an `<a>` or nested `<svg>` is what is in it; the rest is not rendered.
    Gone,
}

impl Kind {
    pub(crate) fn of(tag: &str, parent: Option<Self>) -> Self {
        let in_text = matches!(parent, Some(Self::Text | Self::TextPart));
        match tag {
            "tspan" | "textPath" | "tref" | "a" if in_text => Self::TextPart,
            "g" => Self::Group,
            "use" => Self::Copies,
            "text" => Self::Text,
            "path" | "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon" | "image" => {
                Self::Leaf
            }
            _ => Self::Gone,
        }
    }
}

/// Where an element of an SVG is.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Place {
    /// Its box in its own coordinates, without strokes (`getBBox`).
    pub(crate) own: Rect,
    /// From its own coordinates to those of the content box.
    pub(crate) t: Affine,
    /// What it covers of the content box, with strokes.
    pub(crate) ink: Rect,
    /// Something of it is painted or takes the pointer.
    pub(crate) seen: bool,
}

/// A parsed inline SVG.
pub(crate) struct Shapes {
    tree: usvg::Tree,
    names: Rc<Vec<Name>>,
    /// From the root's own coordinates to those of the content box.
    view: Affine,
    by_id: OnceCell<HashMap<String, usize>>,
    places: OnceCell<HashMap<NodeId, Place>>,
}

impl Shapes {
    pub(crate) fn new(tree: usvg::Tree, names: Rc<Vec<Name>>, view: Affine) -> Self {
        Self {
            tree,
            names,
            view,
            by_id: OnceCell::new(),
            places: OnceCell::new(),
        }
    }

    pub(crate) fn view(&self) -> Affine {
        self.view
    }

    pub(crate) fn tree(&self) -> &usvg::Tree {
        &self.tree
    }

    /// The index of the element with an id of the markup.
    fn named(&self, id: &str) -> Option<usize> {
        if let Some(i) = id.strip_prefix(GIVEN).and_then(|i| i.parse::<usize>().ok())
            && self.names.get(i).is_some_and(|n| n.id.is_none())
        {
            return Some(i);
        }
        let by_id = self.by_id.get_or_init(|| {
            let ids = self.names.iter().enumerate();
            ids.filter_map(|(i, n)| Some((n.id.clone()?, i))).collect()
        });
        by_id.get(id).copied()
    }

    /// Where an element is; `None` when it is not rendered.
    pub(crate) fn place(&self, node: NodeId) -> Option<&Place> {
        self.places.get_or_init(|| self.find_places()).get(&node)
    }

    fn find_places(&self) -> HashMap<NodeId, Place> {
        let mut at: Vec<Option<Place>> = vec![None; self.names.len()];
        self.measure(self.tree.root(), Affine::IDENTITY, None, &mut at);
        let mut children: Vec<Vec<usize>> = vec![Vec::new(); at.len()];
        for (i, n) in self.names.iter().enumerate() {
            if let Some(p) = n.parent {
                children[p].push(i);
            }
        }
        // Children before what is around them.
        for p in (0..at.len()).rev() {
            let name = &self.names[p];
            if name.kind == Kind::Copies {
                // The tree moves the copies by `x` and `y`; for scripts that is part of the box.
                if let Some(place) = &mut at[p] {
                    place.t *= Affine::translate(-name.offset);
                    place.own = place.own + name.offset;
                }
            } else if name.kind == Kind::Gone {
                at[p] = self.around(p, &at, &children[p]);
            }
        }
        for i in 0..at.len() {
            if let Some(p) = self.names[i].parent
                && self.names[i].kind == Kind::TextPart
            {
                at[i] = at[p];
            }
        }
        let names = self.names.iter();
        names
            .zip(at)
            .filter_map(|(n, p)| Some((n.node, p?)))
            .collect()
    }

    /// Where the root, a nested `<svg>` or an `<a>` is: what is in it, in its coordinates.
    fn around(&self, p: usize, at: &[Option<Place>], children: &[usize]) -> Option<Place> {
        let up = || {
            std::iter::successors(self.names[p].parent, |&a| self.names[a].parent)
                .find(|&a| self.names[a].kind == Kind::Group)
                .and_then(|a| at[a])
                .map_or(self.view, |a| a.t)
        };
        let t = if self.names[p].parent.is_none() {
            self.view
        } else {
            // A child without a transform has the coordinates of what is around it.
            let still = children.iter().filter(|&&c| !self.names[c].moved);
            still.filter_map(|&c| at[c]).next().map_or_else(up, |c| c.t)
        };
        let inside = children.iter().filter_map(|&c| at[c]).map(|c| Place {
            own: (t.inverse() * c.t).transform_rect_bbox(c.own),
            t,
            ..c
        });
        inside.reduce(|a, b| a.with(&b))
    }

    /// Notes where the named elements in a group are, and answers where the group is, in its own
    /// coordinates. `copies` is the `<use>` around it.
    fn measure(
        &self,
        group: &Group,
        around: Affine,
        copies: Option<usize>,
        at: &mut [Option<Place>],
    ) -> Option<Place> {
        let t = around * affine(group.transform());
        let name = self.named(group.id());
        let copies = copies.or(name.filter(|&n| self.names[n].kind == Kind::Copies));
        let mut all: Option<Place> = None;
        for child in group.children() {
            let place = if let Node::Group(g) = child {
                self.measure(g, t, copies, at).map(|p| Place {
                    own: affine(g.transform()).transform_rect_bbox(p.own),
                    t,
                    ..p
                })
            } else {
                let name = self.named(child.id());
                // One without a name that is no copy is a marker: not of the box.
                let Some(of) = name.or(copies) else {
                    continue;
                };
                let place = leaf(child, t, self.names[of].events);
                if let (Some(n), Some(_)) = (name, place) {
                    at[n] = place;
                }
                place
            };
            if let Some(p) = place {
                all = Some(all.map_or(p, |a| a.with(&p)));
            }
        }
        if let (Some(n), Some(_)) = (name, all) {
            at[n] = all;
        }
        all
    }

    /// The topmost element at a point, of those that `takes` lets take the pointer.
    pub(crate) fn hit(&self, p: Point, takes: &dyn Fn(NodeId) -> bool) -> Option<NodeId> {
        self.hit_in(self.tree.root(), p, None, takes)
    }

    fn hit_in(
        &self,
        group: &Group,
        p: Point,
        copies: Option<usize>,
        takes: &dyn Fn(NodeId) -> bool,
    ) -> Option<NodeId> {
        let p = into(group.transform(), p)?;
        if group.clip_path().is_some_and(|c| !clip_contains(c, p)) {
            return None;
        }
        let copies = copies.or_else(|| {
            let name = self.named(group.id())?;
            (self.names[name].kind == Kind::Copies).then_some(name)
        });
        group.children().iter().rev().find_map(|child| {
            if let Node::Group(g) = child {
                return self.hit_in(g, p, copies, takes);
            }
            let name = &self.names[copies.or_else(|| self.named(child.id()))?];
            (is_on(child, p, name.events) && takes(name.node)).then_some(name.node)
        })
    }

    /// Points on what is painted of an element, for one that is not at the middle of its box.
    pub(crate) fn points(&self, node: NodeId) -> Vec<Point> {
        let mut out = Vec::new();
        let Some(of) = self.names.iter().position(|n| n.node == node) else {
            return out;
        };
        self.points_in(self.tree.root(), Affine::IDENTITY, of, false, &mut out);
        out
    }

    fn points_in(&self, group: &Group, t: Affine, of: usize, inside: bool, out: &mut Vec<Point>) {
        let t = t * affine(group.transform());
        // An element of the page in `of`, found by its name; copies are where their group is.
        let is_in = |id: &str| {
            let name = self.named(id);
            std::iter::successors(name, |&n| self.names[n].parent).any(|n| n == of)
        };
        let inside = inside || is_in(group.id());
        for child in group.children() {
            if out.len() >= MAX_POINTS {
                return;
            }
            match child {
                Node::Group(g) => self.points_in(g, t, of, inside, out),
                _ if !inside && !is_in(child.id()) => {}
                Node::Path(path) => out.extend(points_on(path).into_iter().map(|p| t * p)),
                Node::Text(text) => out.push(t * bounds(text.bounding_box()).center()),
                Node::Image(image) => out.push(t * bounds(image.bounding_box()).center()),
            }
        }
    }

    /// The outline of a shape in its own coordinates.
    pub(crate) fn outline(&self, node: NodeId) -> Option<(BezPath, kurbo::Stroke, bool)> {
        let of = self.names.iter().position(|n| n.node == node)?;
        fn find<'a>(s: &Shapes, group: &'a Group, of: usize) -> Option<&'a usvg::Path> {
            group.children().iter().find_map(|c| match c {
                Node::Group(g) => find(s, g, of),
                Node::Path(p) if s.named(p.id()) == Some(of) => Some(&**p),
                _ => None,
            })
        }
        let path = find(self, self.tree.root(), of)?;
        let even_odd = path
            .fill()
            .is_some_and(|f| f.rule() == usvg::FillRule::EvenOdd);
        let pen = path.stroke().map_or_else(|| kurbo::Stroke::new(1.0), pen);
        Some((outline(path), pen, even_odd))
    }
}

impl Place {
    /// Both, in the coordinates of the first.
    fn with(&self, other: &Self) -> Self {
        Self {
            own: self.own.union(other.own),
            t: self.t,
            ink: self.ink.union(other.ink),
            seen: self.seen || other.seen,
        }
    }
}

/// Points tried on one element.
const MAX_POINTS: usize = 24;

fn leaf(node: &Node, t: Affine, events: Events) -> Option<Place> {
    let (own, line, seen) = match node {
        Node::Path(p) => {
            let (fill, stroke) = events.parts(p);
            let seen = p.is_visible() || fill || stroke || events == Events::BoundingBox;
            (bounds(p.bounding_box()?), half_line(p), seen)
        }
        Node::Text(text) => (bounds(text.bounding_box()), 0.0, true),
        Node::Image(i) => (bounds(i.bounding_box()), 0.0, i.is_visible()),
        Node::Group(_) => return None,
    };
    Some(Place {
        own,
        t,
        ink: t.transform_rect_bbox(own.inflate(line, line)),
        seen,
    })
}

/// How a `viewBox` lies in a box of this size, by `preserveAspectRatio`.
pub(crate) fn view_transform(view: Option<&str>, aspect: &str, size: (f64, f64)) -> Affine {
    let numbers: Option<Vec<f64>> = view.and_then(|v| {
        v.split([',', ' ', '\t', '\n', '\r'])
            .filter(|n| !n.is_empty())
            .map(|n| n.parse().ok())
            .collect()
    });
    let Some(&[x, y, w, h]) = numbers
        .as_deref()
        .filter(|n| n.len() == 4 && n[2] > 0.0 && n[3] > 0.0)
    else {
        return Affine::IDENTITY;
    };
    let (mut sx, mut sy) = (size.0 / w, size.1 / h);
    let at = |start: &str, end: &str| match () {
        () if aspect.contains(start) => 0.0,
        () if aspect.contains(end) => 1.0,
        () => 0.5,
    };
    if !aspect.contains("none") {
        sx = if aspect.contains("slice") {
            sx.max(sy)
        } else {
            sx.min(sy)
        };
        sy = sx;
    }
    Affine::translate((
        (size.0 - w * sx) * at("xMin", "xMax"),
        (size.1 - h * sy) * at("YMin", "YMax"),
    )) * Affine::scale_non_uniform(sx, sy)
        * Affine::translate((-x, -y))
}

/// How far a path's stroke reaches from its outline.
fn half_line(path: &usvg::Path) -> f64 {
    path.stroke()
        .map_or(0.0, |s| f64::from(s.width().get()) / 2.0)
}

/// `p` in the coordinates of what has the transform; `None` when that has no area.
fn into(t: usvg::Transform, p: Point) -> Option<Point> {
    let p = affine(t).inverse() * p;
    p.is_finite().then_some(p)
}

fn is_on(node: &Node, p: Point, events: Events) -> bool {
    if events == Events::None {
        return false;
    }
    match node {
        Node::Path(path) => {
            let Some(own) = path.bounding_box().map(bounds) else {
                return false;
            };
            if events == Events::BoundingBox {
                return own.contains(p);
            }
            let line = half_line(path);
            // One pixel more: a box without a height contains nothing.
            if !own.inflate(line + 1.0, line + 1.0).contains(p) {
                return false;
            }
            let (fill, stroke) = events.parts(path);
            (fill && fills(path, p)) || (stroke && is_near(&outline(path), p, line))
        }
        Node::Text(text) => bounds(text.bounding_box()).contains(p),
        Node::Image(image) => image.is_visible() && bounds(image.bounding_box()).contains(p),
        Node::Group(_) => false,
    }
}

fn fills(path: &usvg::Path, p: Point) -> bool {
    let winding = winding(&outline(path), p);
    match path.fill().map(usvg::Fill::rule) {
        Some(usvg::FillRule::EvenOdd) => winding % 2 != 0,
        _ => winding != 0,
    }
}

/// Whether a stroke this far around the outline is at `p`.
pub(crate) fn is_near(outline: &BezPath, p: Point, reach: f64) -> bool {
    reach > 0.0
        && outline
            .segments()
            .any(|s| s.nearest(p, 0.1).distance_sq <= reach * reach)
}

fn clip_contains(clip: &ClipPath, p: Point) -> bool {
    fn any(group: &Group, p: Point) -> bool {
        let Some(p) = into(group.transform(), p) else {
            return false;
        };
        group.clip_path().is_none_or(|c| clip_contains(c, p))
            && group.children().iter().any(|c| match c {
                Node::Group(g) => any(g, p),
                Node::Path(path) => fills(path, p),
                Node::Text(text) => bounds(text.bounding_box()).contains(p),
                Node::Image(_) => false,
            })
    }
    clip.clip_path().is_none_or(|c| clip_contains(c, p))
        && into(clip.transform(), p).is_some_and(|p| any(clip.root(), p))
}

/// Points inside a filled path, and on the line of one that is not.
fn points_on(path: &usvg::Path) -> Vec<Point> {
    const ROWS: [f64; 3] = [0.5, 0.25, 0.75];
    const COLUMNS: u32 = 32;
    let line = outline(path);
    let mut out = Vec::new();
    if let Some(own) = path.bounding_box().map(bounds) {
        for row in ROWS {
            let y = own.y0 + own.height() * row;
            let x = |i: u32| own.x0 + own.width() * (f64::from(i) + 0.5) / f64::from(COLUMNS);
            // The middle of the widest part in this row.
            let mut best = (0, 0);
            let mut from = 0;
            for i in 0..=COLUMNS {
                if i == COLUMNS || !fills(path, Point::new(x(i), y)) {
                    if i - from > best.1 - best.0 {
                        best = (from, i);
                    }
                    from = i + 1;
                }
            }
            if best.1 > best.0 {
                out.push(Point::new((x(best.0) + x(best.1 - 1)) / 2.0, y));
            }
        }
    }
    let segments: Vec<_> = line.segments().collect();
    let step = segments.len().div_ceil(4).max(1);
    out.extend(segments.iter().step_by(step).map(|s| s.eval(0.5)));
    out
}

/// The winding number of a filled outline around a point: filling closes what is left open.
fn winding(path: &BezPath, p: Point) -> i32 {
    let mut closed = BezPath::new();
    for el in path {
        if matches!(el, kurbo::PathEl::MoveTo(_)) && !closed.is_empty() {
            closed.close_path();
        }
        closed.push(el);
    }
    if !closed.is_empty() {
        closed.close_path();
    }
    closed.winding(p)
}

/// An SVG element's geometry for scripts, in its own coordinates.
#[derive(Debug, Clone)]
pub struct Outline {
    path: BezPath,
    line: f64,
    even_odd: bool,
}

impl Outline {
    /// `getTotalLength`.
    pub fn length(&self) -> f64 {
        self.path.segments().map(|s| s.arclen(ACCURACY)).sum()
    }

    /// The outline a `d` attribute draws, as a hairline.
    pub fn of_path(d: &str) -> Option<Self> {
        let path = BezPath::from_svg(d).ok()?;
        Some(Self {
            path,
            line: 0.5,
            even_odd: false,
        })
    }

    /// `getPointAtLength`, at an end for a length outside; `None` for an empty path.
    pub fn at_length(&self, length: f64) -> Option<(f64, f64)> {
        let mut left = length.max(0.0);
        let mut end = match self.path.elements().first()? {
            kurbo::PathEl::MoveTo(p) => *p,
            _ => Point::ZERO,
        };
        for s in self.path.segments() {
            let of = s.arclen(ACCURACY);
            if left <= of {
                let p = s.eval(s.inv_arclen(left, ACCURACY));
                return Some((p.x, p.y));
            }
            left -= of;
            end = s.end();
        }
        Some((end.x, end.y))
    }

    /// `isPointInFill`.
    pub fn fills(&self, x: f64, y: f64) -> bool {
        let winding = winding(&self.path, Point::new(x, y));
        if self.even_odd {
            winding % 2 != 0
        } else {
            winding != 0
        }
    }

    /// `isPointInStroke`.
    pub fn strokes(&self, x: f64, y: f64) -> bool {
        is_near(&self.path, Point::new(x, y), self.line)
    }
}

/// Of lengths along a path.
const ACCURACY: f64 = 1e-3;

impl Layout {
    /// The inline SVG an element is in, its shapes, and where its content box is in the document.
    fn svg_around(&self, id: NodeId) -> Option<(BoxId, Rc<Shapes>, Affine)> {
        let own = self.bx(id)?;
        let svg = if self.tree[own].in_svg {
            let up = std::iter::successors(self.tree[own].parent, |&b| self.tree[b].parent);
            up.into_iter().find(|&b| !self.tree[b].in_svg)?
        } else {
            own
        };
        let Special::Svg(s) = &self.tree[svg].special else {
            return None;
        };
        let content = boxes::content_box(&self.tree[svg]);
        let shapes = s.shapes((content.width(), content.height()))?;
        let t = boxes::to_document(self.transformed_tree(), svg)
            * Affine::translate(content.origin().to_vec2());
        Some((svg, shapes, t))
    }

    /// Whether an element is inside an inline SVG.
    pub(crate) fn is_shape(&self, id: NodeId) -> bool {
        self.bx(id).is_some_and(|b| self.tree[b].in_svg)
    }

    /// The box of the `<svg>` around a shape.
    pub(crate) fn svg_box_of(&self, id: NodeId) -> Option<BoxId> {
        self.svg_around(id).map(|(b, ..)| b)
    }

    /// The box of a shape in the document, as `getBoundingClientRect` has it: without strokes.
    pub(crate) fn shape_box(&self, id: NodeId) -> Option<crate::Rect> {
        let (_, shapes, t) = self.svg_around(id)?;
        let place = shapes.place(id)?;
        Some(snapped((t * place.t).transform_rect_bbox(place.own)))
    }

    /// What a shape covers in the document, strokes included; `None` when nothing of it is
    /// painted or takes the pointer.
    pub(crate) fn shape_ink(&self, id: NodeId) -> Option<crate::Rect> {
        let (_, shapes, t) = self.svg_around(id)?;
        let place = shapes.place(id).filter(|p| p.seen)?;
        Some(snapped(t.transform_rect_bbox(place.ink)))
    }

    /// Points of the viewport on what is painted of a shape.
    pub(crate) fn shape_points(&self, id: NodeId) -> Vec<(f32, f32)> {
        let Some((_, shapes, t)) = self.svg_around(id) else {
            return Vec::new();
        };
        let (mut sx, mut sy) = self.viewport_scroll();
        if self.is_fixed(id) {
            (sx, sy) = (0.0, 0.0);
        }
        let points = shapes.points(id).into_iter().map(|p| t * p);
        points.map(|p| (p.x as f32 - sx, p.y as f32 - sy)).collect()
    }

    /// `getBBox`: x, y, width and height of an SVG element in its own coordinates.
    pub fn svg_bounds(&self, id: NodeId) -> Option<[f64; 4]> {
        let (_, shapes, _) = self.svg_around(id)?;
        let r = shapes.place(id)?.own;
        Some([r.x0, r.y0, r.width(), r.height()])
    }

    /// From an SVG element's own coordinates to those of the outermost `<svg>`'s content box
    /// (`getCTM`), or of the viewport (`getScreenCTM`), as `a` to `f`.
    pub fn svg_matrix(&self, id: NodeId, screen: bool) -> Option<[f64; 6]> {
        let (_, shapes, t) = self.svg_around(id)?;
        let own = match shapes.place(id) {
            Some(p) if self.is_shape(id) => p.t,
            _ => shapes.view(),
        };
        if !screen {
            return Some(own.as_coeffs());
        }
        let (sx, sy) = if self.is_fixed(id) {
            (0.0, 0.0)
        } else {
            self.viewport_scroll()
        };
        let by = kurbo::Vec2::new(-f64::from(sx), -f64::from(sy));
        Some((Affine::translate(by) * t * own).as_coeffs())
    }

    /// The outline of an SVG shape.
    pub fn svg_outline(&self, id: NodeId) -> Option<Outline> {
        let (_, shapes, _) = self.svg_around(id)?;
        let (path, pen, even_odd) = shapes.outline(id)?;
        Some(Outline {
            path,
            line: pen.width / 2.0,
            even_odd,
        })
    }
}

fn snapped(r: Rect) -> crate::Rect {
    crate::Rect {
        x: boxes::snap(r.x0),
        y: boxes::snap(r.y0),
        width: boxes::snap(r.width()),
        height: boxes::snap(r.height()),
    }
}
