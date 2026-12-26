//! Paths: `Path2D`, the `CanvasPath` mixin and hit tests.
//!
//! A context's path is in canvas space: each point is transformed when it is added, as HTML
//! says. A `Path2D` has no transform.

use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, TAU};

use kurbo::{Affine, BezPath, ParamCurveNearest, PathEl, Point, Shape, Vec2};
use tiny_skia::PathBuilder;

use super::*;

/// The most curves and lines of a path; more are left out.
const MAX_ELEMENTS: usize = 1 << 20;

/// A path under construction.
#[derive(Debug, Clone, Default)]
pub struct Path {
    el: BezPath,
    /// Where the current subpath starts, and where the pen is; `None` before the first point.
    pen: Option<(Point, Point)>,
    /// The subpath was closed: what is added next starts a new one at its first point.
    closed: bool,
}

impl Path {
    pub(super) fn elements(&self) -> &BezPath {
        &self.el
    }

    fn move_to(&mut self, p: Point) {
        self.el.move_to(p);
        self.pen = Some((p, p));
        self.closed = false;
    }

    /// Makes sure there is a subpath to add to, beginning one at `p` if there is none.
    fn begin(&mut self, p: Point) {
        match self.pen {
            None => self.move_to(p),
            Some((start, _)) if self.closed => self.move_to(start),
            Some(_) => {}
        }
    }

    fn at(&mut self, p: Point) {
        if let Some((_, pen)) = &mut self.pen {
            *pen = p;
        }
    }

    fn line_to(&mut self, p: Point) {
        self.begin(p);
        self.el.line_to(p);
        self.at(p);
    }

    fn quad_to(&mut self, c: Point, p: Point) {
        self.begin(c);
        self.el.quad_to(c, p);
        self.at(p);
    }

    fn curve_to(&mut self, a: Point, b: Point, p: Point) {
        self.begin(a);
        self.el.curve_to(a, b, p);
        self.at(p);
    }

    fn close(&mut self) {
        if let Some((start, _)) = self.pen
            && !self.closed
        {
            self.el.close_path();
            self.at(start);
            self.closed = true;
        }
    }

    /// Adds an arc of an ellipse, with a line to its start. Curves of an eighth turn at most,
    /// so the number does not depend on the radius.
    fn arc(&mut self, t: Affine, arc: &kurbo::Arc) {
        let frame = t
            * Affine::translate(arc.center.to_vec2())
            * Affine::rotate(arc.x_rotation)
            * Affine::scale_non_uniform(arc.radii.x, arc.radii.y);
        let n = (arc.sweep_angle.abs() / FRAC_PI_4).ceil().clamp(1.0, 8.0) as u32;
        let step = arc.sweep_angle / f64::from(n);
        let k = 4.0 / 3.0 * (step / 4.0).tan();
        let unit = |a: f64| Vec2::from_angle(a);
        self.line_to(frame * unit(arc.start_angle).to_point());
        for i in 0..n {
            let a = arc.start_angle + step * f64::from(i);
            let (p, q) = (unit(a), unit(a + step));
            self.curve_to(
                frame * (p + k * p.turn_90()).to_point(),
                frame * (q - k * q.turn_90()).to_point(),
                frame * q.to_point(),
            );
        }
    }

    fn append(&mut self, other: &Path, t: Affine) {
        let room = MAX_ELEMENTS.saturating_sub(self.el.elements().len());
        for el in other.el.elements().iter().take(room) {
            match t * *el {
                PathEl::MoveTo(p) => self.move_to(p),
                PathEl::LineTo(p) => self.line_to(p),
                PathEl::QuadTo(c, p) => self.quad_to(c, p),
                PathEl::CurveTo(a, b, p) => self.curve_to(a, b, p),
                PathEl::ClosePath => self.close(),
            }
        }
    }

    /// SVG path data. What stands before an error counts, as SVG says.
    fn from_svg(data: &str) -> Self {
        use svgtypes::PathSegment as S;
        let mut out = Self::default();
        let one = Affine::IDENTITY;
        // The control point a smooth curve mirrors, and whether it was a cubic curve's.
        let mut control: Option<(Point, bool)> = None;
        for s in svgtypes::PathParser::from(data) {
            let Ok(s) = s else { break };
            if out.el.elements().len() >= MAX_ELEMENTS {
                break;
            }
            let pen = out.pen.map_or(Point::ZERO, |p| p.1);
            let from = if s.is_abs() {
                Vec2::ZERO
            } else {
                pen.to_vec2()
            };
            let at = |x: f64, y: f64| Point::new(x, y) + from;
            let mirrored = |cubic: bool| match control {
                Some((c, was)) if was == cubic => pen + (pen - c),
                _ => pen,
            };
            let mut next = None;
            match s {
                S::MoveTo { x, y, .. } => out.move_to(at(x, y)),
                S::LineTo { x, y, .. } => out.line_to(at(x, y)),
                S::HorizontalLineTo { x, .. } => out.line_to(Point::new(x + from.x, pen.y)),
                S::VerticalLineTo { y, .. } => out.line_to(Point::new(pen.x, y + from.y)),
                S::CurveTo {
                    x1,
                    y1,
                    x2,
                    y2,
                    x,
                    y,
                    ..
                } => {
                    next = Some((at(x2, y2), true));
                    out.curve_to(at(x1, y1), at(x2, y2), at(x, y));
                }
                S::SmoothCurveTo { x2, y2, x, y, .. } => {
                    next = Some((at(x2, y2), true));
                    out.curve_to(mirrored(true), at(x2, y2), at(x, y));
                }
                S::Quadratic { x1, y1, x, y, .. } => {
                    next = Some((at(x1, y1), false));
                    out.quad_to(at(x1, y1), at(x, y));
                }
                S::SmoothQuadratic { x, y, .. } => {
                    next = Some((mirrored(false), false));
                    out.quad_to(mirrored(false), at(x, y));
                }
                S::EllipticalArc {
                    rx,
                    ry,
                    x_axis_rotation,
                    large_arc,
                    sweep,
                    x,
                    y,
                    ..
                } => {
                    let svg = kurbo::SvgArc {
                        from: pen,
                        to: at(x, y),
                        radii: Vec2::new(rx, ry),
                        x_rotation: x_axis_rotation.to_radians(),
                        large_arc,
                        sweep,
                    };
                    match kurbo::Arc::from_svg_arc(&svg) {
                        Some(arc) => out.arc(one, &arc),
                        None => out.line_to(at(x, y)),
                    }
                }
                S::ClosePath { .. } => out.close(),
            }
            control = next;
        }
        out
    }
}

/// The path for the rasterizer; `None` when it is empty or not finite.
pub(super) fn raster(path: &BezPath) -> Option<tiny_skia::Path> {
    let mut b = PathBuilder::with_capacity(path.elements().len(), path.elements().len() * 2);
    let f = |p: Point| (p.x as f32, p.y as f32);
    for el in path.elements() {
        match *el {
            PathEl::MoveTo(p) => b.move_to(f(p).0, f(p).1),
            PathEl::LineTo(p) => b.line_to(f(p).0, f(p).1),
            PathEl::QuadTo(c, p) => b.quad_to(f(c).0, f(c).1, f(p).0, f(p).1),
            PathEl::CurveTo(c, d, p) => {
                b.cubic_to(f(c).0, f(c).1, f(d).0, f(d).1, f(p).0, f(p).1);
            }
            PathEl::ClosePath => b.close(),
        }
    }
    b.finish()
}

/// The path to fill on a canvas of that size, as lines near it.
///
/// - Curves are flattened here: the rasterizer's own steps along one are coarse, a third of a
///   pixel off on a circle.
/// - Lines are cut off beyond the canvas: far away, the rasterizer's 32 bit numbers no longer
///   meet at its edge, and it panics.
pub(super) fn flat(path: &BezPath, size: (u32, u32)) -> Option<tiny_skia::Path> {
    let b = path.control_box();
    let far = b.x0.abs().max(b.x1.abs()).max(b.y0.abs()).max(b.y1.abs());
    if !path.is_finite() || far > f64::from(f32::MAX) {
        return None;
    }
    let mut lines = BezPath::with_capacity(path.elements().len() * 4);
    // The number of lines of a curve grows with its size over the error allowed: bounded.
    let error = (b.width().max(b.height()) * 1e-6).max(0.03);
    kurbo::flatten(path, error, |el| lines.push(el));
    let near = near(size);
    if near.contains_rect(b) {
        raster(&lines)
    } else {
        raster(&cut(&lines, near))
    }
}

/// The canvas and what is around it, where the rasterizer is exact.
pub(super) fn near(size: (u32, u32)) -> kurbo::Rect {
    kurbo::Rect::new(0.0, 0.0, f64::from(size.0), f64::from(size.1)).inflate(1000.0, 1000.0)
}

/// Polygons cut to a rectangle, one side after the other. What leaves it runs along its edge,
/// so that the winding inside stays.
fn cut(lines: &BezPath, to: kurbo::Rect) -> BezPath {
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
            let p = Point::new(p.x.clamp(to.x0, to.x1), p.y.clamp(to.y0, to.y1));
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

/// Whether `p` is inside the filled path or on its outline.
pub(super) fn contains(path: &BezPath, p: Point, rule: tiny_skia::FillRule) -> bool {
    if !p.is_finite() || !path.is_finite() || path.is_empty() {
        return false;
    }
    // Filling closes every subpath.
    let mut closed = BezPath::new();
    for el in path.elements() {
        if matches!(el, PathEl::MoveTo(_)) && !closed.is_empty() {
            closed.close_path();
        }
        closed.push(*el);
    }
    closed.close_path();
    let n = closed.winding(p);
    let inside = match rule {
        tiny_skia::FillRule::Winding => n != 0,
        tiny_skia::FillRule::EvenOdd => n % 2 != 0,
    };
    inside
        || closed
            .segments()
            .any(|s| s.nearest(p, 1e-6).distance_sq < 1e-10)
}

/// The path a mixin call adds to, with the transform for its points.
fn edit(cx: &Cx<'_, '_, '_>, this: Obj, f: impl FnOnce(&mut Path, Affine)) -> R<()> {
    let f = |p: &mut Path, t| {
        if p.el.elements().len() < MAX_ELEMENTS {
            f(p, t);
        }
    };
    if let Some(Slot::Path2D(p)) = cx.realm.st.borrow_mut().slot_mut(this.slab()?) {
        f(p, Affine::IDENTITY);
        return Ok(());
    }
    with(cx, this, |c| f(&mut c.path, c.state.transform))
}

/// A `Path2D`'s path.
pub(super) fn of(cx: &Cx<'_, '_, '_>, path: Obj) -> R<BezPath> {
    match cx.realm.st.borrow().slot(path.slab()?) {
        Some(Slot::Path2D(p)) => Ok(p.el.clone()),
        _ => Err(Error::Type("Illegal invocation".into())),
    }
}

/// `Path2D`.
pub mod path2_d {
    use super::*;
    use crate::generated::DOMMatrix2DInit;

    /// `new Path2D()`, of another path or of SVG path data.
    pub fn constructor(cx: &mut Cx<'_, '_, '_>, path: Option<Value>) -> R<Obj> {
        let path = match path {
            None => Path::default(),
            Some(v) => {
                let v = cx.local(&v);
                match cv::obj(cx, v, Iface::Path2D) {
                    Ok(o) => match cx.st().slot(o.slab()?) {
                        Some(Slot::Path2D(p)) => (**p).clone(),
                        _ => Path::default(),
                    },
                    Err(_) => Path::from_svg(&cv::string(cx, v)?),
                }
            }
        };
        Ok(cx.alloc(Iface::Path2D, Slot::Path2D(Box::new(path))))
    }

    pub fn add_path(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        path: Obj,
        transform: DOMMatrix2DInit,
    ) -> R<()> {
        let t = matrix(&transform)?;
        let Some(Slot::Path2D(other)) = cx.st().slot(path.slab()?).cloned() else {
            return Ok(());
        };
        edit(cx, this, |p, _| {
            if t.is_finite() {
                p.append(&other, t);
            }
        })
    }
}

/// `CanvasPath`.
pub mod canvas_path {
    use super::*;

    pub fn close_path(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<()> {
        edit(cx, this, |p, _| p.close())
    }

    pub fn move_to(cx: &mut Cx<'_, '_, '_>, this: Obj, x: f64, y: f64) -> R<()> {
        if !finite(&[x, y]) {
            return Ok(());
        }
        edit(cx, this, |p, t| p.move_to(t * Point::new(x, y)))
    }

    pub fn line_to(cx: &mut Cx<'_, '_, '_>, this: Obj, x: f64, y: f64) -> R<()> {
        if !finite(&[x, y]) {
            return Ok(());
        }
        edit(cx, this, |p, t| p.line_to(t * Point::new(x, y)))
    }

    pub fn quadratic_curve_to(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        cpx: f64,
        cpy: f64,
        x: f64,
        y: f64,
    ) -> R<()> {
        if !finite(&[cpx, cpy, x, y]) {
            return Ok(());
        }
        edit(cx, this, |p, t| {
            p.quad_to(t * Point::new(cpx, cpy), t * Point::new(x, y));
        })
    }

    // The arity is the IDL's, here and below.
    #[allow(clippy::too_many_arguments)]
    pub fn bezier_curve_to(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
        x: f64,
        y: f64,
    ) -> R<()> {
        if !finite(&[x1, y1, x2, y2, x, y]) {
            return Ok(());
        }
        edit(cx, this, |p, t| {
            p.curve_to(
                t * Point::new(x1, y1),
                t * Point::new(x2, y2),
                t * Point::new(x, y),
            );
        })
    }

    fn radius(r: f64) -> R<()> {
        if r < 0.0 {
            return Err(Error::dom(
                "IndexSizeError",
                format!("The radius provided ({r}) is negative."),
            ));
        }
        Ok(())
    }

    /// The arc of the circle of radius `r` that touches both lines at the corner (x1, y1).
    pub fn arc_to(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
        r: f64,
    ) -> R<()> {
        if !finite(&[x1, y1, x2, y2, r]) {
            return Ok(());
        }
        radius(r)?;
        edit(cx, this, |p, t| {
            let (corner, end) = (Point::new(x1, y1), Point::new(x2, y2));
            p.begin(t * corner);
            let pen = p.pen.map_or(corner, |(_, pen)| t.inverse() * pen);
            let (a, b) = (pen - corner, end - corner);
            let (la, lb) = (a.hypot(), b.hypot());
            let (a, b) = (a / la, b / lb);
            let cross = a.cross(b);
            if r == 0.0 || !cross.is_finite() || cross.abs() < 1e-12 {
                return p.line_to(t * corner);
            }
            // Half the angle at the corner: from it to the touching points, and to the centre.
            let half = a.dot(b).clamp(-1.0, 1.0).acos() / 2.0;
            let touch = corner + a * (r / half.tan());
            let center = corner + (a + b).normalize() * (r / half.sin());
            let sweep = (FRAC_PI_2 - half) * 2.0 * -cross.signum();
            let start = (touch - center).atan2();
            p.arc(
                t,
                &kurbo::Arc::new(center, Vec2::new(r, r), start, sweep, 0.0),
            );
        })
    }

    pub fn rect(cx: &mut Cx<'_, '_, '_>, this: Obj, x: f64, y: f64, w: f64, h: f64) -> R<()> {
        if !finite(&[x, y, w, h]) {
            return Ok(());
        }
        edit(cx, this, |p, t| {
            p.move_to(t * Point::new(x, y));
            p.line_to(t * Point::new(x + w, y));
            p.line_to(t * Point::new(x + w, y + h));
            p.line_to(t * Point::new(x, y + h));
            p.close();
        })
    }

    /// One radius: a number, or a point-like object with `x` and `y`. `None` is not finite.
    fn corner(cx: &mut Cx<'_, '_, '_>, v: v8::Local<'_, v8::Value>) -> R<Option<Vec2>> {
        let r = if v.is_null_or_undefined() {
            Vec2::ZERO
        } else if v.is_object() {
            let o = cv::object(cx, v, "DOMPointInit")?;
            let mut side = |k: &str| {
                let v = cv::get(cx, o, k)?;
                if v.is_undefined() {
                    Ok(0.0)
                } else {
                    cv::float(cx, v, false)
                }
            };
            Vec2::new(side("x")?, side("y")?)
        } else {
            let n = cv::float(cx, v, false)?;
            Vec2::new(n, n)
        };
        if r.x < 0.0 || r.y < 0.0 {
            return Err(Error::Range(format!(
                "Radius value {} is negative.",
                r.x.min(r.y)
            )));
        }
        Ok(r.is_finite().then_some(r))
    }

    pub fn round_rect(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        radii: Value,
    ) -> R<()> {
        let v = cx.local(&radii);
        let list = match v8::Local::<v8::Object>::try_from(v) {
            Ok(o) => {
                let k = v8::Symbol::get_iterator(cx.scope);
                o.get(cx.scope, k.into())
                    .is_some_and(|i| !i.is_null_or_undefined())
            }
            Err(_) => false,
        };
        let r: Option<Vec<Vec2>> = if list {
            cv::seq(cx, v, corner)?.into_iter().collect()
        } else {
            corner(cx, v)?.map(|r| vec![r])
        };
        // Upper left, upper right, lower right, lower left, as `border-radius` fills them in.
        let mut r = match r.as_deref() {
            None => return Ok(()),
            Some(&[a]) => [a, a, a, a],
            Some(&[a, b]) => [a, b, a, b],
            Some(&[a, b, c]) => [a, b, c, b],
            Some(&[a, b, c, d]) => [a, b, c, d],
            Some(r) => {
                return Err(Error::Range(format!(
                    "{} radii provided. Between one and four radii are necessary.",
                    r.len()
                )));
            }
        };
        if !finite(&[x, y, w, h]) {
            return Ok(());
        }
        // A negative size draws the rectangle mirrored: the corners change places.
        let (mut x0, mut y0) = (x, y);
        if w < 0.0 {
            x0 += w;
            r = [r[1], r[0], r[3], r[2]];
        }
        if h < 0.0 {
            y0 += h;
            r = [r[3], r[2], r[1], r[0]];
        }
        let (w, h) = (w.abs(), h.abs());
        let fit = [
            (w, r[0].x + r[1].x),
            (h, r[1].y + r[2].y),
            (w, r[2].x + r[3].x),
            (h, r[3].y + r[0].y),
        ]
        .iter()
        .filter(|(_, sum)| *sum > 0.0)
        .fold(1.0_f64, |m, (side, sum)| m.min(side / sum));
        // A corner without width or height is a square one.
        let r = r.map(|r| {
            if r.x * r.y == 0.0 {
                Vec2::ZERO
            } else {
                r * fit
            }
        });
        edit(cx, this, |p, t| {
            let (x1, y1) = (x0 + w, y0 + h);
            p.move_to(t * Point::new(x0 + r[0].x, y0));
            for (i, center) in [
                (1, Point::new(x1 - r[1].x, y0 + r[1].y)),
                (2, Point::new(x1 - r[2].x, y1 - r[2].y)),
                (3, Point::new(x0 + r[3].x, y1 - r[3].y)),
                (0, Point::new(x0 + r[0].x, y0 + r[0].y)),
            ] {
                if r[i] == Vec2::ZERO {
                    p.line_to(t * center);
                } else {
                    let start = f64::from([2, 3, 0, 1][i]) * FRAC_PI_2;
                    p.arc(t, &kurbo::Arc::new(center, r[i], start, FRAC_PI_2, 0.0));
                }
            }
            p.close();
            p.move_to(t * Point::new(x, y));
        })
    }

    /// How far an arc turns: a full turn at most, in its direction.
    fn sweep(start: f64, end: f64, ccw: bool) -> f64 {
        let s = end - start;
        match ccw {
            false if s >= TAU => TAU,
            false if s < 0.0 => s % TAU + TAU,
            true if s <= -TAU => -TAU,
            true if s > 0.0 => s % TAU - TAU,
            _ => s,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn arc(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        x: f64,
        y: f64,
        r: f64,
        start: f64,
        end: f64,
        ccw: bool,
    ) -> R<()> {
        ellipse(cx, this, x, y, r, r, 0.0, start, end, ccw)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn ellipse(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        x: f64,
        y: f64,
        rx: f64,
        ry: f64,
        rotation: f64,
        start: f64,
        end: f64,
        ccw: bool,
    ) -> R<()> {
        if !finite(&[x, y, rx, ry, rotation, start, end]) {
            return Ok(());
        }
        radius(rx)?;
        radius(ry)?;
        let arc = kurbo::Arc::new(
            Point::new(x, y),
            Vec2::new(rx, ry),
            start,
            sweep(start, end, ccw),
            rotation,
        );
        edit(cx, this, |p, t| p.arc(t, &arc))
    }
}
