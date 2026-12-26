//! What reaches the rasterizer stays near the picture.
//!
//! A page chooses its sizes freely, and the rasterizer assumes a screen: curves far bigger than
//! one take it seconds, and its 32 bit numbers no longer meet at the picture's edge. So shapes
//! that go far beyond the picture become lines cut off around it, in 64 bits.

use std::sync::Arc;

use anyrender::{
    AntiAliasing, BoxShadowKind, Filter, Glyph, GlyphPixelSnap, MaskMode, NonUniformRoundedRect,
    NormalizedCoord, PaintRef, PaintScene, RenderContext,
};
use kurbo::{
    Affine, BezPath, CubicBez, ParamCurve, PathEl, PathSeg, Point, Rect, Shape, Stroke, StrokeOpts,
    Vec2,
};
use peniko::{BlendMode, Color, Extend, Fill, FontData, StyleRef};

/// More dashes, dots or waves than this are drawn as a solid line: no picture tells them apart.
pub(crate) const MAX_MARKS: f64 = 50_000.0;
/// Shapes within this distance are drawn as they are.
const FAR: f64 = 1e6;
/// How far off a curve its lines may be, in pixels.
const ERROR: f64 = 0.03;

/// The picture and what is around it.
fn around(size: (u32, u32)) -> Rect {
    Rect::new(0.0, 0.0, f64::from(size.0), f64::from(size.1)).inflate(1000.0, 1000.0)
}

/// The error allowed inside an area: the number of lines of a curve grows with the area over
/// the error, and so stays bounded.
fn error(area: Rect) -> f64 {
    (area.width().max(area.height()) * 1e-6).max(ERROR)
}

/// The path as lines, close to its curves inside `area` of what `t` maps it to. A piece whose
/// control points all lie on one side of the area is one line, which leaves the area as it was.
fn lines(path: &BezPath, t: Affine, area: Rect) -> BezPath {
    let mut out = BezPath::with_capacity(path.elements().len() * 2);
    let [xx, yx, xy, yy, ..] = t.as_coeffs();
    let steepest = xx.abs().max(yx.abs()).max(xy.abs()).max(yy.abs());
    let mut at = Point::ZERO;
    let mut start = Point::ZERO;
    for el in path.elements() {
        let curve = match *el {
            PathEl::MoveTo(p) => {
                (at, start) = (p, p);
                out.move_to(p);
                continue;
            }
            PathEl::LineTo(p) => {
                at = p;
                out.line_to(p);
                continue;
            }
            PathEl::ClosePath => {
                at = start;
                out.close_path();
                continue;
            }
            PathEl::QuadTo(a, p) => PathSeg::Quad(kurbo::QuadBez::new(at, a, p)).to_cubic(),
            PathEl::CurveTo(a, b, p) => CubicBez::new(at, a, b, p),
        };
        let farthest = [curve.p0, curve.p1, curve.p2, curve.p3]
            .iter()
            .fold(0.0_f64, |m, p| m.max(p.x.abs()).max(p.y.abs()));
        // Past that, halves differ by rounding only.
        let rounding = (farthest * steepest).max(farthest) * 1e-12;
        halve(curve, t, area, error(area).max(rounding), 50, &mut out);
        at = curve.p3;
    }
    out
}

fn halve(curve: CubicBez, t: Affine, area: Rect, error: f64, depth: u8, out: &mut BezPath) {
    let CubicBez { p0, p1, p2, p3 } = t * curve;
    let beside = |v: [f64; 4], low: f64, high: f64| {
        v.iter().all(|&v| v < low) || v.iter().all(|&v| v > high)
    };
    let missed = beside([p0.x, p1.x, p2.x, p3.x], area.x0, area.x1)
        || beside([p0.y, p1.y, p2.y, p3.y], area.y0, area.y1);
    // A cubic is no farther from its chord than an eighth of its largest second derivative.
    // By its longer side, as squares of large numbers are infinite.
    let bend = |a: Point, b: Point, c: Point| {
        let d = (a - b) - (b - c);
        d.x.abs().max(d.y.abs())
    };
    let bend = bend(p0, p1, p2).max(bend(p1, p2, p3));
    if missed || depth == 0 || !bend.is_finite() || bend <= error {
        out.line_to(curve.p3);
    } else {
        let (a, b) = curve.subdivide();
        halve(a, t, area, error, depth - 1, out);
        halve(b, t, area, error, depth - 1, out);
    }
}

fn is_far(b: Rect) -> bool {
    !(b.x0 >= -FAR && b.y0 >= -FAR && b.x1 <= FAR && b.y1 <= FAR)
}

/// A path to fill on a picture of that size, as lines near it; `None` when it is not finite.
pub fn filled(path: &BezPath, size: (u32, u32)) -> Option<BezPath> {
    if !path.is_finite() {
        return None;
    }
    let b = path.control_box();
    if !(b.width() + b.height()).is_finite() {
        return None;
    }
    let around = around(size);
    let lines = lines(path, Affine::IDENTITY, around);
    Some(if around.contains_rect(b) {
        lines
    } else {
        cut_polygons(&lines, around)
    })
}

/// The outline of a path stroked in its own units and carried to a picture of that size by
/// `t`, which shapes the pen as well; `None` when there is nothing to draw.
pub fn stroked(path: &BezPath, pen: &Stroke, t: Affine, size: (u32, u32)) -> Option<BezPath> {
    let back = t.inverse();
    if !t.is_finite() || !back.is_finite() || !path.is_finite() || !pen.width.is_finite() {
        return None;
    }
    let reach = pen.width * pen.miter_limit.clamp(1.0, 1e3);
    let whole = t.transform_rect_bbox(path.control_box().inflate(reach, reach));
    if !(whole.width() + whole.height()).is_finite() {
        return None;
    }
    let [a, b, c, d, ..] = t.as_coeffs();
    let scale = a.hypot(b).max(c.hypot(d));
    // Where the middle of the pen may be to reach the picture.
    let area = around(size).inflate(reach * scale, reach * scale);
    // A transform that stretches one way only makes the other side's error tiny: bounded, too.
    let own = path.control_box().inflate(reach, reach);
    let tolerance = (error(area) / scale).max(own.width().max(own.height()) * 1e-8);
    let mut line = pen.clone();
    line.dash_pattern.clear();
    let mut changed;
    let mut path = path;
    if let Some((offset, dashes)) = dashes(path, pen) {
        // As lines, whose length needs no search.
        let all = lines(path, t, whole);
        changed = kurbo::dash(all.iter(), offset, dashes).collect::<BezPath>();
        path = &changed;
    }
    if is_far(whole) {
        let near = back.transform_rect_bbox(around(size)).inflate(reach, reach);
        changed = cut_lines(&lines(path, t, area), near);
        path = &changed;
    }
    if path.is_empty() {
        return None;
    }
    Some(t * kurbo::stroke(path.iter(), &line, &StrokeOpts::default(), tolerance))
}

/// How far to move a tile that repeats and that `map` puts on a picture of that size, so that it
/// looks the same and begins near: the rasterizer counts pixels in 32 bits. `None` when the tiles are too small to see.
pub fn tiled(
    map: Affine,
    tile: (f64, f64),
    repeats: (bool, bool),
    size: (u32, u32),
) -> Option<Vec2> {
    let seen = |map: Affine| map.inverse().transform_rect_bbox(around(size));
    let from = seen(map);
    let start = |repeats: bool, at: f64, side: f64| {
        if repeats {
            (at / side).floor() * side
        } else {
            0.0
        }
    };
    let by = Vec2::new(
        start(repeats.0, from.x0, tile.0),
        start(repeats.1, from.y0, tile.1),
    );
    let now = seen(map * Affine::translate(by));
    // That many pixels of the tile are exact, and more in one picture are noise.
    let is_near = |repeats: bool, from: f64, to: f64| !repeats || (from >= -FAR && to <= FAR);
    (is_near(repeats.0, now.x0, now.x1) && is_near(repeats.1, now.y0, now.y1)).then_some(by)
}

/// The dash pattern; `None` for a solid line, also where there would be too many dashes.
fn dashes<'a>(path: &BezPath, pen: &'a Stroke) -> Option<(f64, &'a [f64])> {
    let one: f64 = pen.dash_pattern.iter().sum();
    if one <= 0.0 || !one.is_finite() {
        return None;
    }
    // The control polygon is as long as the path or longer.
    let (mut length, mut pen_at, mut start) = (0.0, Point::ZERO, Point::ZERO);
    let mut to = |p: Point, at: &mut Point| {
        length += at.distance(p);
        *at = p;
    };
    for el in path.elements() {
        match *el {
            PathEl::MoveTo(p) => (pen_at, start) = (p, p),
            PathEl::LineTo(p) => to(p, &mut pen_at),
            PathEl::QuadTo(a, p) => [a, p].into_iter().for_each(|p| to(p, &mut pen_at)),
            PathEl::CurveTo(a, b, p) => [a, b, p].into_iter().for_each(|p| to(p, &mut pen_at)),
            PathEl::ClosePath => to(start, &mut pen_at),
        }
    }
    let count = length / one * pen.dash_pattern.len() as f64 / 2.0;
    (count <= MAX_MARKS).then_some((pen.dash_offset % one, &pen.dash_pattern))
}

/// Polygons cut to a rectangle, one side after the other. What leaves it runs along its edge,
/// so that the winding inside stays.
fn cut_polygons(lines: &BezPath, to: Rect) -> BezPath {
    let mut out = BezPath::new();
    let mut polygon: Vec<Point> = Vec::new();
    let mut finish = |polygon: &mut Vec<Point>| {
        type Axis = fn(Point) -> f64;
        let sides: [(Axis, f64, f64); 4] = [
            (|p| p.x, to.x0, 1.0),
            (|p| p.x, to.x1, -1.0),
            (|p| p.y, to.y0, 1.0),
            (|p| p.y, to.y1, -1.0),
        ];
        for (axis, edge, inward) in sides {
            let inside = |p: Point| (axis(p) - edge) * inward >= 0.0;
            let Some(mut from) = polygon.last().copied() else {
                break;
            };
            let mut kept = Vec::with_capacity(polygon.len() + 4);
            for &p in polygon.iter() {
                if inside(p) != inside(from) {
                    let t = (edge - axis(from)) / (axis(p) - axis(from));
                    kept.push(from.lerp(p, t));
                }
                if inside(p) {
                    kept.push(p);
                }
                from = p;
            }
            *polygon = kept;
        }
        for (i, p) in polygon.drain(..).enumerate() {
            // Rounding left the point where the line met the edge a hair outside.
            let p = clamp(p, to);
            out.push(if i == 0 {
                PathEl::MoveTo(p)
            } else {
                PathEl::LineTo(p)
            });
        }
        if !matches!(out.elements().last(), None | Some(PathEl::ClosePath)) {
            out.close_path();
        }
    };
    for el in lines.elements() {
        match *el {
            PathEl::MoveTo(p) => {
                finish(&mut polygon);
                polygon.push(p);
            }
            PathEl::LineTo(p) => polygon.push(p),
            // The polygon is closed anyway; what follows starts at its first point.
            PathEl::ClosePath => {
                let start = polygon.first().copied();
                finish(&mut polygon);
                polygon.extend(start);
            }
            PathEl::QuadTo(..) | PathEl::CurveTo(..) => {}
        }
    }
    finish(&mut polygon);
    out
}

fn clamp(p: Point, to: Rect) -> Point {
    Point::new(p.x.clamp(to.x0, to.x1), p.y.clamp(to.y0, to.y1))
}

/// The parts of lines inside a rectangle.
fn cut_lines(lines: &BezPath, to: Rect) -> BezPath {
    let mut out = BezPath::new();
    let (mut start, mut at) = (Point::ZERO, Point::ZERO);
    // Where the last part ended, if it goes on.
    let mut pen = None;
    for el in lines.elements() {
        let p = match *el {
            PathEl::MoveTo(p) => {
                (start, at, pen) = (p, p, None);
                continue;
            }
            PathEl::LineTo(p) => p,
            PathEl::ClosePath => start,
            PathEl::QuadTo(..) | PathEl::CurveTo(..) => continue,
        };
        // The part of the line inside, by where it crosses the four sides (Liang and Barsky).
        let (d, mut t0, mut t1) = (p - at, 0.0_f64, 1.0_f64);
        for (from, step, low, high) in [(at.x, d.x, to.x0, to.x1), (at.y, d.y, to.y0, to.y1)] {
            if step == 0.0 {
                if from < low || from > high {
                    t1 = -1.0;
                }
            } else {
                let (a, b) = ((low - from) / step, (high - from) / step);
                (t0, t1) = (t0.max(a.min(b)), t1.min(a.max(b)));
            }
        }
        if t0 <= t1 {
            let from = if t0 > 0.0 {
                clamp(at.lerp(p, t0), to)
            } else {
                at
            };
            let end = if t1 < 1.0 {
                clamp(at.lerp(p, t1), to)
            } else {
                p
            };
            if pen != Some(from) {
                out.move_to(from);
            }
            out.line_to(end);
            pen = (t1 >= 1.0).then_some(p);
        } else {
            pen = None;
        }
        at = p;
    }
    out
}

/// The transform of a paint, with repeated tiles near the picture.
fn paint_transform(
    brush: &PaintRef<'_>,
    t: Affine,
    brush_transform: Option<Affine>,
    size: (u32, u32),
) -> Option<Affine> {
    let own = brush_transform.unwrap_or_default();
    let PaintRef::Image(i) = brush else {
        return Some(own);
    };
    let repeats = (i.sampler.x_extend, i.sampler.y_extend);
    let repeats = (repeats.0 != Extend::Pad, repeats.1 != Extend::Pad);
    let tile = (f64::from(i.image.width), f64::from(i.image.height));
    Some(own * Affine::translate(tiled(t * own, tile, repeats, size)?))
}

/// A scene that takes shapes of any size and passes on only what is near the picture.
pub(crate) struct Near<'s, S> {
    scene: &'s mut S,
    size: (u32, u32),
}

impl<'s, S: PaintScene> Near<'s, S> {
    pub(crate) fn new(scene: &'s mut S, size: (u32, u32)) -> Self {
        Self { scene, size }
    }

    /// The part of the shape near the picture, as lines in the picture's units; `None` for a
    /// rectangle that is not far.
    fn cut(&self, t: Affine, shape: &impl Shape) -> Option<BezPath> {
        let path = if let Some(r) = shape.as_rect() {
            if !is_far(t.transform_rect_bbox(r)) {
                return None;
            }
            // A side may be as far as it likes.
            let v = |v: f64| v.clamp(-1e30, 1e30);
            t * Rect::new(v(r.x0), v(r.y0), v(r.x1), v(r.y1)).to_path(ERROR)
        } else {
            t * path_of(t, shape)
        };
        Some(filled(&path, self.size).unwrap_or_default())
    }
}

/// A shape's own path, or one close to it.
fn path_of(t: Affine, shape: &impl Shape) -> BezPath {
    if let Some(path) = shape.as_path_slice() {
        return BezPath::from_vec(path.to_vec());
    }
    let b = t.transform_rect_bbox(shape.bounding_box());
    let [xx, yx, xy, yy, ..] = t.as_coeffs();
    let error = ERROR.max(b.width().max(b.height()) * 1e-9);
    shape.to_path(error / xx.hypot(yx).max(xy.hypot(yy)))
}

impl<S: PaintScene> RenderContext for Near<'_, S> {}

impl<S: PaintScene> PaintScene for Near<'_, S> {
    fn reset(&mut self) {
        self.scene.reset();
    }

    fn push_layer(
        &mut self,
        fill: Fill,
        blend: impl Into<BlendMode>,
        alpha: f32,
        t: Affine,
        clip: &impl Shape,
        filter: Option<Arc<Filter>>,
        backdrop: Option<Arc<Filter>>,
    ) {
        match self.cut(t, clip) {
            // A filter is in the units of the layer.
            Some(p) if filter.is_none() && backdrop.is_none() => {
                self.scene
                    .push_layer(fill, blend, alpha, Affine::IDENTITY, &p, None, None);
            }
            Some(p) if !around(self.size).contains_rect(p.control_box()) => {
                let all = t.inverse().transform_rect_bbox(around(self.size));
                self.scene
                    .push_layer(fill, blend, alpha, t, &all, filter, backdrop);
            }
            _ => self
                .scene
                .push_layer(fill, blend, alpha, t, clip, filter, backdrop),
        }
    }

    fn push_clip_layer(&mut self, fill: Fill, t: Affine, clip: &impl Shape) {
        match self.cut(t, clip) {
            Some(p) => self.scene.push_clip_layer(fill, Affine::IDENTITY, &p),
            None => self.scene.push_clip_layer(fill, t, clip),
        }
    }

    fn push_mask_layer(&mut self, fill: Fill, mode: MaskMode, t: Affine, clip: &impl Shape) {
        match self.cut(t, clip) {
            Some(p) => self.scene.push_mask_layer(fill, mode, Affine::IDENTITY, &p),
            None => self.scene.push_mask_layer(fill, mode, t, clip),
        }
    }

    fn pop_layer(&mut self) {
        self.scene.pop_layer();
    }

    fn stroke<'a>(
        &mut self,
        pen: &Stroke,
        t: Affine,
        brush: impl Into<PaintRef<'a>>,
        brush_transform: Option<Affine>,
        shape: &impl Shape,
        aa: AntiAliasing,
    ) {
        if let Some(outline) =
            stroked(&path_of(t, shape), pen, t, self.size).and_then(|p| filled(&p, self.size))
        {
            let brush = brush.into();
            let Some(own) = paint_transform(&brush, t, brush_transform, self.size) else {
                return;
            };
            let (one, brush_transform) = (Affine::IDENTITY, Some(t * own));
            self.scene
                .fill(Fill::NonZero, one, brush, brush_transform, &outline, aa);
        }
    }

    fn fill<'a>(
        &mut self,
        fill: Fill,
        t: Affine,
        brush: impl Into<PaintRef<'a>>,
        brush_transform: Option<Affine>,
        shape: &impl Shape,
        aa: AntiAliasing,
    ) {
        let brush = brush.into();
        let Some(own) = paint_transform(&brush, t, brush_transform, self.size) else {
            return;
        };
        match self.cut(t, shape) {
            Some(p) => {
                self.scene
                    .fill(fill, Affine::IDENTITY, brush, Some(t * own), &p, aa);
            }
            None => self.scene.fill(fill, t, brush, Some(own), shape, aa),
        }
    }

    fn draw_glyphs<'a, 'b: 'a>(
        &'b mut self,
        font: &'a FontData,
        font_size: f32,
        pixel_snap: GlyphPixelSnap,
        normalized_coords: &'a [NormalizedCoord],
        embolden: Vec2,
        style: impl Into<StyleRef<'a>>,
        brush: impl Into<PaintRef<'a>>,
        brush_alpha: f32,
        transform: Affine,
        glyph_transform: Option<Affine>,
        glyphs: impl Iterator<Item = Glyph> + Clone,
        aa: AntiAliasing,
    ) {
        self.scene.draw_glyphs(
            font,
            font_size,
            pixel_snap,
            normalized_coords,
            embolden,
            style,
            brush,
            brush_alpha,
            transform,
            glyph_transform,
            glyphs,
            aa,
        );
    }

    fn draw_box_shadow(
        &mut self,
        transform: Affine,
        box_shape: &NonUniformRoundedRect,
        offset: Vec2,
        spread: f64,
        std_dev: f64,
        color: Color,
        kind: BoxShadowKind,
    ) {
        self.scene
            .draw_box_shadow(transform, box_shape, offset, spread, std_dev, color, kind);
    }
}
