//! What draws: shapes, strokes, text, clips and compositing. Paths are in canvas space.

use std::cell::OnceCell;

use kurbo::{BezPath, PathEl, Point, Rect as KRect, Shape as _};
use tiny_skia::{
    FilterQuality, Mask, Paint, PathSegment, Pixmap, Rect, Shader, SpreadMode, Stroke, StrokeDash,
    Transform,
};

use super::image::Held;
use super::paint::Ink;
use super::*;

/// More dashes than this are drawn as a solid line: no picture tells them apart.
const MAX_DASHES: f64 = 50_000.0;

/// Where drawing may touch the canvas.
#[derive(Debug)]
pub(super) struct Clip {
    bounds: KRect,
    /// All of `bounds` is open: what lies inside needs no mask.
    is_rect: bool,
    /// One byte a pixel, made when first needed; `None` when there is no memory for it.
    mask: OnceCell<Option<(Mask, Held)>>,
}

impl Clip {
    fn new(path: &BezPath, rule: FillRule, size: (u32, u32), budget: &Budget) -> Self {
        if let Some(r) = as_rect(path) {
            return Self::rect(r);
        }
        let clip = Self {
            bounds: path.control_box(),
            is_rect: false,
            mask: OnceCell::new(),
        };
        let mask = path::flat(path, size).and_then(|p| {
            let held = budget.hold(size.0, size.1, 1)?;
            let mut m = Mask::new(size.0, size.1)?;
            m.fill_path(&p, rule, true, Transform::identity());
            Some((m, held))
        });
        if mask.is_none() {
            return Self::rect(KRect::ZERO);
        }
        let _ = clip.mask.set(mask);
        clip
    }

    fn rect(bounds: KRect) -> Self {
        Self {
            bounds,
            is_rect: true,
            mask: OnceCell::new(),
        }
    }

    /// The part open in both.
    fn meet(mut self, other: &Rc<Self>, size: (u32, u32), budget: &Budget) -> Rc<Self> {
        let bounds = self.bounds.intersect(other.bounds);
        if bounds.is_zero_area() || (self.is_rect && other.is_rect) {
            return Rc::new(Self::rect(bounds));
        }
        if self.is_rect && self.bounds.contains_rect(other.bounds) {
            return other.clone();
        }
        if !(other.is_rect && other.bounds.contains_rect(self.bounds)) {
            self.mask(size, budget);
            let (Some(Some((mine, _))), Some(theirs)) =
                (self.mask.get_mut(), other.mask(size, budget))
            else {
                return Rc::new(Self::rect(KRect::ZERO));
            };
            for (a, b) in mine.data_mut().iter_mut().zip(theirs.data()) {
                *a = ((u16::from(*a) * u16::from(*b) + 127) / 255) as u8;
            }
            self.is_rect = false;
        }
        self.bounds = bounds;
        Rc::new(self)
    }

    fn mask(&self, size: (u32, u32), budget: &Budget) -> Option<&Mask> {
        self.mask
            .get_or_init(|| {
                let held = budget.hold(size.0, size.1, 1)?;
                let mut m = Mask::new(size.0, size.1)?;
                let all = KRect::new(0.0, 0.0, f64::from(size.0), f64::from(size.1));
                if let Some(p) = path::raster(&self.bounds.intersect(all).to_path(0.1)) {
                    m.fill_path(&p, FillRule::Winding, true, Transform::identity());
                }
                Some((m, held))
            })
            .as_ref()
            .map(|(m, _)| m)
    }
}

/// The rectangle a path is, when it is one with upright sides.
fn as_rect(path: &BezPath) -> Option<KRect> {
    let (corners, rest) = path.elements().split_at_checked(4)?;
    let [
        PathEl::MoveTo(a),
        PathEl::LineTo(b),
        PathEl::LineTo(c),
        PathEl::LineTo(d),
    ] = *corners
    else {
        return None;
    };
    let ends = match *rest {
        [] | [PathEl::ClosePath] => true,
        [PathEl::LineTo(e)] | [PathEl::LineTo(e), PathEl::ClosePath] => e == a,
        _ => false,
    };
    let upright = (a.y == b.y && b.x == c.x && c.y == d.y && d.x == a.x)
        || (a.x == b.x && b.y == c.y && c.x == d.x && d.y == a.y);
    (ends && upright && a.is_finite() && c.is_finite()).then(|| KRect::from_points(a, c))
}

/// Fills a path on `px`, inside the clip.
fn cover(
    px: &mut Pixmap,
    path: &BezPath,
    rule: FillRule,
    shader: Shader<'_>,
    blend_mode: BlendMode,
    clip: Option<&Clip>,
    budget: &Budget,
) {
    let size = (px.width(), px.height());
    let all = KRect::new(0.0, 0.0, f64::from(size.0), f64::from(size.1));
    let bounds = path.control_box();
    if !path.is_finite() || bounds.intersect(all).is_zero_area() {
        return;
    }
    let mut rect = as_rect(path);
    let mut mask = None;
    if let Some(c) = clip {
        if c.bounds.intersect(bounds).is_zero_area() {
            return;
        }
        if c.is_rect && c.bounds.contains_rect(bounds) {
            // All inside.
        } else if let (true, Some(r)) = (c.is_rect, rect) {
            rect = Some(r.intersect(c.bounds));
        } else {
            mask = c.mask(size, budget);
            if mask.is_none() {
                return;
            }
        }
    }
    let paint = Paint {
        shader,
        blend_mode,
        anti_alias: true,
        ..Paint::default()
    };
    let none = Transform::identity();
    if let Some(r) = rect {
        let r = r.intersect(all);
        let [x0, y0, x1, y1] = [r.x0, r.y0, r.x1, r.y1].map(|v| v as f32);
        if let Some(r) = Rect::from_ltrb(x0, y0, x1, y1) {
            px.fill_rect(r, &paint, none, mask);
        }
    } else if let Some(p) = path::flat(path, size) {
        px.fill_path(&p, &paint, rule, none, mask);
    }
}

/// A line to draw.
enum Line {
    /// Its outline, to fill.
    Outline(BezPath),
    /// Thinner than a pixel: the path itself, and how much of the pixel it covers.
    Hair(tiny_skia::Path, f32),
}

/// A path without lines of no length, which HTML does not draw (a cap would show them).
fn lines(path: BezPath) -> BezPath {
    let mut pen = None;
    path.into_iter()
        .filter(|el| {
            let from = std::mem::replace(&mut pen, el.end_point());
            !matches!(el, PathEl::LineTo(p) if from == Some(*p))
        })
        .collect()
}

impl State {
    /// The stroke of a path with this state's pen, which the transform shapes; always its
    /// outline without a canvas `size`.
    fn line(&self, on_canvas: &BezPath, size: Option<(u32, u32)>) -> Option<Line> {
        let t = self.transform;
        if !t.is_finite() || t.determinant().abs() < f64::MIN_POSITIVE || !on_canvas.is_finite() {
            return None;
        }
        let back = t.inverse();
        if !back.is_finite() {
            return None;
        }
        // Drawn where the page's units are, and carried to the canvas after.
        let path = lines(back * on_canvas);
        let mut p = path::raster(&path)?;
        let to = affine(t);
        let scale = tiny_skia::PathStroker::compute_resolution_scale(&to);
        if let Some(dash) = self.dashes(&path)
            && let Some(dashed) = p.dash(&dash, scale)
        {
            p = dashed;
        }
        let [a, b, c, d, ..] = t.as_coeffs();
        let (x, y) = (self.line_width * a.hypot(b), self.line_width * c.hypot(d));
        if x < 1.0
            && y < 1.0
            && size.is_some_and(|s| path::near(s).contains_rect(on_canvas.control_box()))
        {
            return Some(Line::Hair(p.transform(to)?, ((x + y) / 2.0) as f32));
        }
        let pen = Stroke {
            width: self.line_width as f32,
            miter_limit: self.miter as f32,
            line_cap: self.cap,
            line_join: self.join,
            dash: None,
        };
        let outline = p.stroke(&pen, scale)?;
        Some(Line::Outline(t * from_raster(&outline)))
    }

    /// The dash pattern; `None` for a solid line, also where there would be too many dashes.
    fn dashes(&self, path: &BezPath) -> Option<StrokeDash> {
        let one: f64 = self.dash.iter().sum();
        if self.dash.is_empty() || one <= 0.0 {
            return None;
        }
        // The control polygon is as long as the path or longer.
        let (mut length, mut pen, mut start) = (0.0, Point::ZERO, Point::ZERO);
        let mut to = |from: &mut Point, p: Point| {
            length += from.distance(p);
            *from = p;
        };
        for el in path.elements() {
            match *el {
                PathEl::MoveTo(p) => (pen, start) = (p, p),
                PathEl::LineTo(p) => to(&mut pen, p),
                PathEl::QuadTo(c, p) => {
                    to(&mut pen, c);
                    to(&mut pen, p);
                }
                PathEl::CurveTo(c, d, p) => {
                    to(&mut pen, c);
                    to(&mut pen, d);
                    to(&mut pen, p);
                }
                PathEl::ClosePath => to(&mut pen, start),
            }
        }
        let dashes = length / one * self.dash.len() as f64 / 2.0;
        if !dashes.is_finite() || dashes > MAX_DASHES {
            return None;
        }
        let list = self.dash.iter().map(|v| *v as f32).collect();
        StrokeDash::new(list, (self.dash_offset % one) as f32)
    }
}

impl Canvas {
    /// Fills a path with `ink`, with the state's clip and compositing.
    pub(super) fn fill(&mut self, budget: &Budget, path: &BezPath, rule: FillRule, ink: Ink<'_>) {
        let mode = self.state.composite.0;
        self.composite(budget, mode, ink, |px, shader, mode, clip| {
            cover(px, path, rule, shader, mode, clip, budget);
        });
    }

    fn hair(&mut self, budget: &Budget, path: &tiny_skia::Path, width: f32, ink: Ink<'_>) {
        let cap = self.state.cap;
        let size = self.size;
        let mode = self.state.composite.0;
        self.composite(budget, mode, ink, |px, shader, blend_mode, clip| {
            let b = path.bounds();
            let [x0, y0, x1, y1] = [b.left(), b.top(), b.right(), b.bottom()].map(f64::from);
            let near = KRect::new(x0 - 2.0, y0 - 2.0, x1 + 2.0, y1 + 2.0);
            let mask = match clip {
                Some(c) if c.is_rect && c.bounds.contains_rect(near) => None,
                Some(c) if !c.bounds.overlaps(near) => return,
                Some(c) => match c.mask(size, budget) {
                    Some(m) => Some(m),
                    None => return,
                },
                None => None,
            };
            let paint = Paint {
                shader,
                blend_mode,
                anti_alias: true,
                ..Paint::default()
            };
            let pen = Stroke {
                width,
                line_cap: cap,
                ..Stroke::default()
            };
            px.stroke_path(path, &paint, &pen, Transform::identity(), mask);
        });
    }

    /// Runs `draw` on the bitmap. Modes that change pixels outside the shape as well get the
    /// shape on a layer first, and the layer then goes on all of the canvas.
    fn composite(
        &mut self,
        budget: &Budget,
        mode: BlendMode,
        ink: Ink<'_>,
        draw: impl FnOnce(&mut Pixmap, Shader<'_>, BlendMode, Option<&Clip>),
    ) {
        let size = self.size;
        let outside = self.state.clip.clone();
        if outside.as_ref().is_some_and(|c| c.bounds.is_zero_area()) {
            return;
        }
        if self.bitmap(budget).is_none() {
            return;
        }
        // Where a pattern that does not repeat has pixels.
        let within = ink
            .within
            .map(|p| Clip::new(&p, FillRule::Winding, size, budget));
        let both = match (within, &outside) {
            (Some(w), Some(o)) => Some(w.meet(o, size, budget)),
            (Some(w), None) => Some(Rc::new(w)),
            (None, o) => o.clone(),
        };
        let Some(b) = &mut self.bitmap else { return };
        if !matches!(
            mode,
            BlendMode::Source
                | BlendMode::SourceIn
                | BlendMode::SourceOut
                | BlendMode::DestinationIn
                | BlendMode::DestinationAtop
        ) {
            return draw(b.pixels_mut(), ink.shader, mode, both.as_deref());
        }
        let Some(mut layer) = Bitmap::new(budget, size.0, size.1) else {
            return;
        };
        let px = layer.pixels_mut();
        draw(px, ink.shader, BlendMode::SourceOver, both.as_deref());
        let shader = tiny_skia::Pattern::new(
            layer.pixels().as_ref(),
            SpreadMode::Pad,
            FilterQuality::Nearest,
            1.0,
            Transform::identity(),
        );
        let all = KRect::new(0.0, 0.0, f64::from(size.0), f64::from(size.1)).to_path(0.1);
        let (rule, outside) = (FillRule::Winding, outside.as_deref());
        cover(b.pixels_mut(), &all, rule, shader, mode, outside, budget);
    }
}

fn from_raster(p: &tiny_skia::Path) -> BezPath {
    let f = |p: tiny_skia::Point| Point::new(f64::from(p.x), f64::from(p.y));
    p.segments()
        .map(|s| match s {
            PathSegment::MoveTo(p) => PathEl::MoveTo(f(p)),
            PathSegment::LineTo(p) => PathEl::LineTo(f(p)),
            PathSegment::QuadTo(a, p) => PathEl::QuadTo(f(a), f(p)),
            PathSegment::CubicTo(a, b, p) => PathEl::CurveTo(f(a), f(b), f(p)),
            PathSegment::Close => PathEl::ClosePath,
        })
        .collect()
}

/// What a drawing call draws.
enum Shape {
    /// The context's path.
    Current,
    /// A path in the page's units.
    User(BezPath),
}

/// How it is drawn.
#[derive(Clone, Copy)]
enum With {
    Fill(FillRule),
    Stroke,
}

/// Draws with the state's fill or stroke style.
fn draw(cx: &Cx<'_, '_, '_>, this: Obj, shape: Shape, with: With) -> R<()> {
    let t = target(cx, this)?;
    let size = size(cx, t);
    let mut st = cx.realm.st.borrow_mut();
    let st = &mut *st;
    let budget = st.canvases.budget.clone();
    let c = st.canvases.open(t, size);
    let s = &c.state;
    let style = match with {
        With::Fill(_) => s.fill,
        With::Stroke => s.stroke,
    };
    let Some(ink) = style.shader(&st.slab, s.transform, s.smoothing, s.alpha) else {
        return Ok(());
    };
    let (color, blur, x, y) = s.shadow;
    c.shadowed |= color.alpha > 0.0 && (blur, x, y) != (0.0, 0.0, 0.0);
    let user;
    let path = match shape {
        Shape::Current => c.path.elements(),
        Shape::User(p) => {
            user = s.transform * p;
            &user
        }
    };
    match with {
        With::Fill(rule) => {
            // Borrowed from the canvas it is drawn on, which drawing leaves alone.
            let path = path.clone();
            c.fill(&budget, &path, rule, ink);
        }
        With::Stroke => match s.line(path, Some(size)) {
            Some(Line::Outline(p)) => c.fill(&budget, &p, FillRule::Winding, ink),
            Some(Line::Hair(p, width)) => c.hair(&budget, &p, width, ink),
            None => {}
        },
    }
    Ok(())
}

fn rule(v: &str) -> R<FillRule> {
    match v {
        "nonzero" => Ok(FillRule::Winding),
        "evenodd" => Ok(FillRule::EvenOdd),
        _ => Err(Error::Type(format!(
            "The provided value '{v}' is not a valid enum value of type CanvasFillRule."
        ))),
    }
}

/// `CanvasRect`.
pub mod canvas_rect {
    use super::*;

    /// A path, as a side may be mirrored or zero.
    fn rect(x: f64, y: f64, w: f64, h: f64) -> BezPath {
        let mut p = BezPath::with_capacity(5);
        p.move_to((x, y));
        p.line_to((x + w, y));
        p.line_to((x + w, y + h));
        p.line_to((x, y + h));
        p.close_path();
        p
    }

    pub fn clear_rect(cx: &mut Cx<'_, '_, '_>, this: Obj, x: f64, y: f64, w: f64, h: f64) -> R<()> {
        if !finite(&[x, y, w, h]) {
            return Ok(());
        }
        let budget = cx.st().canvases.budget.clone();
        with(cx, this, |c| {
            // A canvas never drawn on is clear.
            let Some(b) = &mut c.bitmap else { return };
            let (color, mode) = if c.opaque {
                (tiny_skia::Color::BLACK, BlendMode::Source)
            } else {
                (tiny_skia::Color::TRANSPARENT, BlendMode::Clear)
            };
            cover(
                b.pixels_mut(),
                &(c.state.transform * rect(x, y, w, h)),
                FillRule::Winding,
                Shader::SolidColor(color),
                mode,
                c.state.clip.as_deref(),
                &budget,
            );
        })
    }

    pub fn fill_rect(cx: &mut Cx<'_, '_, '_>, this: Obj, x: f64, y: f64, w: f64, h: f64) -> R<()> {
        if !finite(&[x, y, w, h]) {
            return Ok(());
        }
        let path = Shape::User(rect(x, y, w, h));
        draw(cx, this, path, With::Fill(FillRule::Winding))
    }

    pub fn stroke_rect(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
    ) -> R<()> {
        if !finite(&[x, y, w, h]) || (w == 0.0 && h == 0.0) {
            return Ok(());
        }
        draw(cx, this, Shape::User(rect(x, y, w, h)), With::Stroke)
    }
}

/// `CanvasDrawPath`.
pub mod canvas_draw_path {
    use super::*;

    pub fn begin_path(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<()> {
        with(cx, this, |c| c.path = Path::default())
    }

    pub fn fill(cx: &mut Cx<'_, '_, '_>, this: Obj, fill_rule: String) -> R<()> {
        draw(cx, this, Shape::Current, With::Fill(rule(&fill_rule)?))
    }

    pub fn fill_path_fill_rule(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        path: Obj,
        fill_rule: String,
    ) -> R<()> {
        let rule = rule(&fill_rule)?;
        let path = Shape::User(path::of(cx, path)?);
        draw(cx, this, path, With::Fill(rule))
    }

    pub fn stroke(cx: &mut Cx<'_, '_, '_>, this: Obj, path: Option<Obj>) -> R<()> {
        let shape = match path {
            Some(p) => Shape::User(path::of(cx, p)?),
            None => Shape::Current,
        };
        draw(cx, this, shape, With::Stroke)
    }

    fn clip_to(cx: &Cx<'_, '_, '_>, this: Obj, path: Option<BezPath>, rule: FillRule) -> R<()> {
        let budget = cx.st().canvases.budget.clone();
        with(cx, this, |c| {
            let user = path.map(|p| c.state.transform * p);
            let path = user.as_ref().unwrap_or_else(|| c.path.elements());
            let clip = Clip::new(path, rule, c.size, &budget);
            c.state.clip = Some(match &c.state.clip {
                Some(before) => clip.meet(before, c.size, &budget),
                None => Rc::new(clip),
            });
        })
    }

    pub fn clip(cx: &mut Cx<'_, '_, '_>, this: Obj, fill_rule: String) -> R<()> {
        clip_to(cx, this, None, rule(&fill_rule)?)
    }

    pub fn clip_path_fill_rule(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        path: Obj,
        fill_rule: String,
    ) -> R<()> {
        let rule = rule(&fill_rule)?;
        let path = path::of(cx, path)?;
        clip_to(cx, this, Some(path), rule)
    }

    pub fn is_point_in_path(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        x: f64,
        y: f64,
        fill_rule: String,
    ) -> R<bool> {
        let rule = rule(&fill_rule)?;
        with(cx, this, |c| {
            path::contains(c.path.elements(), Point::new(x, y), rule)
        })
    }

    pub fn is_point_in_path_path_x_y_fill_rule(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        path: Obj,
        x: f64,
        y: f64,
        fill_rule: String,
    ) -> R<bool> {
        let rule = rule(&fill_rule)?;
        let path = path::of(cx, path)?;
        with(cx, this, |c| {
            path::contains(&(c.state.transform * path), Point::new(x, y), rule)
        })
    }

    fn on_line(c: &Canvas, path: &BezPath, x: f64, y: f64) -> bool {
        match c.state.line(path, None) {
            Some(Line::Outline(p)) => path::contains(&p, Point::new(x, y), FillRule::Winding),
            _ => false,
        }
    }

    pub fn is_point_in_stroke(cx: &mut Cx<'_, '_, '_>, this: Obj, x: f64, y: f64) -> R<bool> {
        with(cx, this, |c| on_line(c, c.path.elements(), x, y))
    }

    pub fn is_point_in_stroke_path_x_y(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        path: Obj,
        x: f64,
        y: f64,
    ) -> R<bool> {
        let path = path::of(cx, path)?;
        with(cx, this, |c| on_line(c, &(c.state.transform * path), x, y))
    }
}

/// `CanvasText`: measuring and drawing text with the bundled fonts.
pub mod canvas_text {
    use super::*;
    use pageon_layout::Segment;

    pub fn measure_text(cx: &mut Cx<'_, '_, '_>, this: Obj, text: String) -> R<Obj> {
        let font = with(cx, this, |c| c.state.font.clone())?;
        let (m, _) = pageon_layout::canvas_text(&font, &text, false);
        Ok(cx.alloc(Iface::TextMetrics, Slot::TextMetrics(m)))
    }

    /// Where the text's origin goes for its alignment and baseline.
    fn anchor(state: &State, m: &pageon_layout::CanvasTextMetrics) -> kurbo::Vec2 {
        let dx = match state.text_align {
            "center" => -m.width / 2.0,
            "end" | "right" => -m.width,
            _ => 0.0,
        };
        let dy = match state.text_baseline {
            "top" | "hanging" => m.font_ascent,
            "middle" => (m.font_ascent - m.font_descent) / 2.0,
            "bottom" | "ideographic" => -m.font_descent,
            _ => 0.0,
        };
        kurbo::Vec2::new(f64::from(dx), f64::from(dy))
    }

    fn text(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        text: &str,
        at: (f64, f64),
        max: Option<f64>,
        how: With,
    ) -> R<()> {
        if !finite(&[at.0, at.1]) || max.is_some_and(|m| !m.is_finite() || m <= 0.0) {
            return Ok(());
        }
        let font = with(cx, this, |c| c.state.font.clone())?;
        let (m, segments) = pageon_layout::canvas_text(&font, text, true);
        let anchor = with(cx, this, |c| anchor(&c.state, &m))?;
        // `maxWidth`: squeezed to fit.
        let width = f64::from(m.width);
        let squeeze = max.filter(|m| *m < width).map_or(1.0, |m| m / width);
        let t = Affine::translate(at)
            * Affine::scale_non_uniform(squeeze, 1.0)
            * Affine::translate(anchor);
        let p = |x: f32, y: f32| t * Point::new(f64::from(x), f64::from(y));
        let path = segments
            .iter()
            .map(|s| match *s {
                Segment::Move(x, y) => PathEl::MoveTo(p(x, y)),
                Segment::Line(x, y) => PathEl::LineTo(p(x, y)),
                Segment::Quad(a, b, x, y) => PathEl::QuadTo(p(a, b), p(x, y)),
                Segment::Cubic(a, b, c, d, x, y) => PathEl::CurveTo(p(a, b), p(c, d), p(x, y)),
                Segment::Close => PathEl::ClosePath,
            })
            .collect();
        draw(cx, this, Shape::User(path), how)
    }

    pub fn fill_text(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        s: String,
        x: f64,
        y: f64,
        max: Option<f64>,
    ) -> R<()> {
        text(cx, this, &s, (x, y), max, With::Fill(FillRule::Winding))
    }

    pub fn stroke_text(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        s: String,
        x: f64,
        y: f64,
        max: Option<f64>,
    ) -> R<()> {
        text(cx, this, &s, (x, y), max, With::Stroke)
    }
}

/// `TextMetrics`.
pub mod text_metrics {
    use super::*;

    fn m(cx: &Cx<'_, '_, '_>, this: Obj) -> R<pageon_layout::CanvasTextMetrics> {
        match crate::dom::collections::slot(cx, this)? {
            Slot::TextMetrics(m) => Ok(m),
            _ => Err(crate::cv::Error::Type("Illegal invocation".into())),
        }
    }

    pub fn get_width(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        Ok(f64::from(m(cx, this)?.width))
    }
    pub fn get_actual_bounding_box_left(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        Ok(f64::from(m(cx, this)?.actual_left))
    }
    pub fn get_actual_bounding_box_right(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        Ok(f64::from(m(cx, this)?.actual_right))
    }
    pub fn get_font_bounding_box_ascent(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        Ok(f64::from(m(cx, this)?.font_ascent))
    }
    pub fn get_font_bounding_box_descent(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        Ok(f64::from(m(cx, this)?.font_descent))
    }
    pub fn get_actual_bounding_box_ascent(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        Ok(f64::from(m(cx, this)?.actual_ascent))
    }
    pub fn get_actual_bounding_box_descent(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        Ok(f64::from(m(cx, this)?.actual_descent))
    }
    pub fn get_em_height_ascent(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        Ok(f64::from(m(cx, this)?.font_ascent))
    }
    pub fn get_em_height_descent(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        Ok(f64::from(m(cx, this)?.font_descent))
    }
    /// Text is measured from its alphabetic baseline.
    pub fn get_alphabetic_baseline(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        m(cx, this).map(|_| 0.0)
    }
}
