//! What draws: shapes, strokes, text, clips, compositing and shadows. Paths are in canvas space.

use std::cell::{OnceCell, RefCell};

use kurbo::{BezPath, PathEl, Point, Rect, Shape as _, Vec2};
use pageon_layout::near;
use vello_cpu::color::PremulRgba8;
use vello_cpu::peniko::{Compose, ImageQuality, ImageSampler};
use vello_cpu::{
    PaintType, Pixmap, RasterizerSettings, RenderContext, RenderSettings, ResetOptions, Resources,
    TargetInit,
};

use super::image::Held;
use super::paint::Ink;
use super::*;

/// Where drawing may touch the canvas.
#[derive(Debug)]
pub(super) struct Clip {
    bounds: Rect,
    /// All of `bounds` is open: what lies inside needs no mask.
    is_rect: bool,
    /// How open each pixel is, made when first needed; `None` when there is no memory for it.
    mask: OnceCell<Option<(Vec<u8>, Held)>>,
}

impl Clip {
    fn new(path: &BezPath, rule: Fill, size: (u32, u32), budget: &Budget) -> Self {
        if let Some(r) = as_rect(path) {
            return Self::rect(r);
        }
        let Some(mask) = coverage(path, rule, size, budget) else {
            return Self::rect(Rect::ZERO);
        };
        Self {
            bounds: path.control_box(),
            is_rect: false,
            mask: OnceCell::from(Some(mask)),
        }
    }

    fn rect(bounds: Rect) -> Self {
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
                return Rc::new(Self::rect(Rect::ZERO));
            };
            for (a, b) in mine.iter_mut().zip(theirs) {
                *a = part(*a, *b);
            }
            self.is_rect = false;
        }
        self.bounds = bounds;
        Rc::new(self)
    }

    fn mask(&self, size: (u32, u32), budget: &Budget) -> Option<&[u8]> {
        self.mask
            .get_or_init(|| {
                let path = self.bounds.intersect(whole(size)).to_path(0.1);
                coverage(&path, Fill::NonZero, size, budget)
            })
            .as_ref()
            .map(|(m, _)| &m[..])
    }
}

/// `a` of `b`, both out of 255.
fn part(a: u8, b: u8) -> u8 {
    ((u16::from(a) * u16::from(b) + 127) / 255) as u8
}

fn whole(size: (u32, u32)) -> Rect {
    Rect::new(0.0, 0.0, f64::from(size.0), f64::from(size.1))
}

/// How much of each pixel of a canvas a path covers.
fn coverage(
    path: &BezPath,
    rule: Fill,
    size: (u32, u32),
    budget: &Budget,
) -> Option<(Vec<u8>, Held)> {
    let path = near::filled(path, size)?;
    let held = budget.hold(size.0, size.1, 1)?;
    let mut px = Bitmap::new(budget, size.0, size.1)?;
    let black = Ink::from(Color::BLACK);
    render(px.pixels_mut(), Area::of(whole(size))?, |ctx| {
        black.fill(ctx, &path, rule);
    });
    Some((px.pixels().data().iter().map(|p| p.a).collect(), held))
}

/// The rectangle a path is, when it is one with upright sides.
fn as_rect(path: &BezPath) -> Option<Rect> {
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
    (ends && upright && a.is_finite() && c.is_finite()).then(|| Rect::from_points(a, c))
}

/// Whole pixels of a canvas.
#[derive(Clone, Copy)]
struct Area {
    x: u16,
    y: u16,
    w: u16,
    h: u16,
}

impl Area {
    /// The pixels a rectangle on the canvas touches; `None` when there are none.
    fn of(r: Rect) -> Option<Self> {
        let r = r.expand();
        (r.x0 < r.x1 && r.y0 < r.y1).then_some(Self {
            x: r.x0 as u16,
            y: r.y0 as u16,
            w: r.width() as u16,
            h: r.height() as u16,
        })
    }

    fn origin(self) -> Vec2 {
        Vec2::new(f64::from(self.x), f64::from(self.y))
    }

    fn at_origin(self) -> Self {
        Self { x: 0, y: 0, ..self }
    }
}

/// Draws over an area of a picture; `draw` is in the picture's units.
fn render(px: &mut Pixmap, area: Area, draw: impl FnOnce(&mut RenderContext)) {
    thread_local! {
        /// Kept, as a new one costs more than most shapes.
        static CONTEXT: RefCell<(RenderContext, Resources)> = RefCell::new((
            RenderContext::new_with(1, 1, RenderSettings { num_threads: 0, ..Default::default() }),
            Resources::default(),
        ));
    }
    CONTEXT.with_borrow_mut(|(ctx, resources)| {
        ctx.reset_with(ResetOptions {
            size: Some((area.w, area.h)),
            shrink: false,
        });
        ctx.set_transform(Affine::translate(-area.origin()));
        draw(ctx);
        ctx.flush();
        let settings = RasterizerSettings {
            target_init: TargetInit::SrcOver,
            offset: (i32::from(area.x), i32::from(area.y)),
            ..Default::default()
        };
        ctx.render_with(&mut *px, resources, settings);
        // Lets go of the pictures it drew.
        ctx.reset();
    });
}

impl Ink {
    fn fill(&self, ctx: &mut RenderContext, path: &BezPath, rule: Fill) {
        ctx.set_paint(self.paint.clone());
        ctx.set_paint_transform(self.transform);
        match as_rect(path) {
            Some(r) => ctx.fill_rect(&r),
            None => {
                ctx.set_fill_rule(rule);
                ctx.fill_path(path);
            }
        }
    }
}

/// Copies the pixels of one picture to `at` of another, as far as they fit.
pub(super) fn copy(from: &Pixmap, to: &mut Pixmap, at: (i32, i32)) {
    let (fw, tw) = (usize::from(from.width()), usize::from(to.width()));
    let start = |at: i32| at.max(0) as usize;
    let skip = |at: i32| at.min(0).unsigned_abs() as usize;
    let ((x, y), (sx, sy)) = ((start(at.0), start(at.1)), (skip(at.0), skip(at.1)));
    let n = fw.saturating_sub(sx).min(tw.saturating_sub(x));
    if n == 0 {
        return;
    }
    let rows = from.data().chunks_exact(fw).skip(sy);
    for (f, t) in rows.zip(to.data_mut().chunks_exact_mut(tw).skip(y)) {
        t[x..x + n].copy_from_slice(&f[sx..sx + n]);
    }
}

/// The pixels a rectangle covers in full, with none in part; `None` where there are others.
fn block(path: &BezPath, open: Rect) -> Option<Area> {
    let r = as_rect(path)?.intersect(open);
    (r.expand() == r).then(|| Area::of(r))?
}

/// Lays one colour over whole pixels, which needs no rasterizer; without a colour they are cleared.
fn fill_block(px: &mut Pixmap, area: Area, color: Option<Color>) {
    let c = color.unwrap_or(Color::TRANSPARENT).premultiply().to_rgba8();
    let row = usize::from(px.width());
    let (x, w, h) = (
        usize::from(area.x),
        usize::from(area.w),
        usize::from(area.h),
    );
    for row in px
        .data_mut()
        .chunks_exact_mut(row)
        .skip(area.y.into())
        .take(h)
    {
        let to = &mut row[x..x + w];
        if color.is_none() || c.a == 255 {
            to.fill(c);
            continue;
        }
        for p in to {
            let over = |new: u8, old: u8| new + part(old, 255 - c.a);
            *p = PremulRgba8 {
                r: over(c.r, p.r),
                g: over(c.g, p.g),
                b: over(c.b, p.b),
                a: over(c.a, p.a),
            };
        }
    }
}

/// Fills a path on `px`, inside the clip.
fn cover(
    px: &mut Pixmap,
    path: &BezPath,
    rule: Fill,
    ink: &Ink,
    mode: BlendMode,
    clip: Option<&Clip>,
    budget: &Budget,
) {
    let size = (u32::from(px.width()), u32::from(px.height()));
    let mut open = whole(size);
    if let Some(c) = clip {
        open = open.intersect(c.bounds);
    }
    let over = mode == BlendMode::default();
    if let PaintType::Solid(color) = ink.paint
        && clip.is_none_or(|c| c.is_rect)
        && let clear = mode == Compose::DestOut.into()
        && color.components[3] == 1.0
        && (over || clear)
        && let Some(area) = block(path, open)
    {
        return fill_block(px, area, (!clear).then_some(color));
    }
    let Some(path) = near::filled(path, size) else {
        return;
    };
    // These change what is outside of the shape as well.
    let everywhere = matches!(
        mode.compose,
        Compose::Copy | Compose::SrcIn | Compose::SrcOut | Compose::DestIn | Compose::DestAtop
    );
    let touched = if everywhere {
        open
    } else {
        // A line without height still has an edge to draw.
        open.intersect(path.control_box().inflate(1.0, 1.0))
    };
    let Some(area) = Area::of(touched) else {
        return;
    };
    let Some(ink) = &ink.near(size) else { return };
    let sharp = open.expand() == open;
    let mask = match clip {
        Some(c) if !c.is_rect || !(over || sharp) => match c.mask(size, budget) {
            Some(m) => Some(m),
            None => return,
        },
        _ => None,
    };
    if over && mask.is_none() {
        return render(px, area, |ctx| {
            if !sharp {
                ctx.push_clip_rect(&open);
            }
            ink.fill(ctx, &path, rule);
            if !sharp {
                ctx.pop_clip();
            }
        });
    }
    let (w, h) = (u32::from(area.w), u32::from(area.h));
    let (Some(mut before), Some(mut after)) =
        (Bitmap::new(budget, w, h), Bitmap::new(budget, w, h))
    else {
        return;
    };
    let at = (i32::from(area.x), i32::from(area.y));
    copy(px, before.pixels_mut(), (-at.0, -at.1));
    let old = Ink::image(before.share(), ImageSampler::default(), Affine::IDENTITY);
    render(after.pixels_mut(), area.at_origin(), |ctx| {
        ctx.set_transform(Affine::IDENTITY);
        old.fill(ctx, &whole((w, h)).to_path(0.1), Fill::NonZero);
        if !over {
            ctx.push_blend_layer(mode);
        }
        ctx.set_transform(Affine::translate(-area.origin()));
        ink.fill(ctx, &path, rule);
        if !over {
            ctx.pop_layer();
        }
    });
    let Some(mask) = mask else {
        return copy(after.pixels(), px, at);
    };
    let (row, x, n) = (size.0 as usize, usize::from(area.x), usize::from(area.w));
    let masks = mask.chunks_exact(row).skip(usize::from(area.y));
    let old = px.data_as_u8_slice_mut().chunks_exact_mut(row * 4);
    let new = after.pixels().data_as_u8_slice().chunks_exact(n * 4);
    for ((mask, old), new) in masks.zip(old.skip(usize::from(area.y))).zip(new) {
        let old = old[x * 4..(x + n) * 4].as_chunks_mut::<4>().0;
        for ((m, o), n) in mask[x..x + n].iter().zip(old).zip(new.as_chunks::<4>().0) {
            for (o, n) in o.iter_mut().zip(n) {
                let mix = u16::from(*n) * u16::from(*m) + u16::from(*o) * u16::from(255 - m);
                *o = ((mix + 127) / 255) as u8;
            }
        }
    }
}

/// Fills a path on a picture that is not a canvas.
pub(super) fn fill(b: &mut Bitmap, path: &BezPath, ink: &Ink, budget: &Budget) {
    let mode = BlendMode::default();
    cover(b.pixels_mut(), path, Fill::NonZero, ink, mode, None, budget);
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
    /// The outline of a path stroked with this state's pen, which the transform shapes.
    fn line(&self, on_canvas: &BezPath, size: (u32, u32)) -> Option<BezPath> {
        self.line_moved(on_canvas, Vec2::ZERO, size)
    }

    fn line_moved(&self, on_canvas: &BezPath, by: Vec2, size: (u32, u32)) -> Option<BezPath> {
        let back = self.transform.inverse();
        if !back.is_finite() {
            return None;
        }
        let pen = kurbo::Stroke {
            width: self.line_width,
            join: self.join,
            miter_limit: self.miter,
            start_cap: self.cap,
            end_cap: self.cap,
            dash_pattern: self.dash.iter().copied().collect(),
            dash_offset: self.dash_offset,
        };
        // Drawn where the page's units are, and carried to the canvas after.
        let path = lines(back * on_canvas);
        near::stroked(&path, &pen, self.transform.then_translate(by), size)
    }
}

impl Canvas {
    /// Fills a path with `ink`, with the state's clip, compositing and shadow.
    pub(super) fn fill(&mut self, budget: &Budget, path: &BezPath, rule: Fill, ink: &Ink) {
        let mode = self.state.composite.0;
        let clip = self.state.clip.clone();
        let clip = clip.as_deref();
        if clip.is_some_and(|c| c.bounds.is_zero_area()) || !path.is_finite() {
            return;
        }
        let open = clip.map_or(whole(self.size), |c| c.bounds);
        let shadow = self.state.shadow(path, rule, ink, open, self.size, budget);
        let Some(b) = self.bitmap(budget) else { return };
        if let Some((path, rule, ink)) = shadow {
            cover(b.pixels_mut(), &path, rule, &ink, mode, clip, budget);
        }
        cover(b.pixels_mut(), path, rule, ink, mode, clip, budget);
        if ink.hides()
            && mode == BlendMode::default()
            && clip.is_none_or(|c| c.is_rect)
            && let Some(r) = as_rect(path)
        {
            self.words.cover(r.intersect(open), self.size);
        }
    }
}

/// The largest blur a shadow is drawn with, in pixels: past it nothing of one is left to see.
const MAX_BLUR: f64 = 1e5;

impl State {
    /// What to draw below a shape as its shadow, where the canvas is `open`.
    fn shadow(
        &self,
        path: &BezPath,
        rule: Fill,
        ink: &Ink,
        open: Rect,
        size: (u32, u32),
        budget: &Budget,
    ) -> Option<(BezPath, Fill, Ink)> {
        let (color, blur, x, y) = &self.shadow;
        let color = paint::srgb(color);
        if color.components[3] == 0.0 || (*blur, *x, *y) == (0.0, 0.0, 0.0) {
            return None;
        }
        let by = Affine::translate((*x, *y));
        if let (0.0, PaintType::Solid(c)) = (*blur, &ink.paint) {
            let ink = Ink::from(color.multiply_alpha(c.components[3]));
            return Some((by * path, rule, ink));
        }
        // HTML: a Gaussian blur of half that size. A wide one is drawn small and stretched.
        let sigma = drawn_sigma(blur.min(MAX_BLUR) / 2.0);
        let shrink = (sigma / 2.0).max(1.0).log2().floor().exp2();
        let reach = (sigma * 3.0).ceil() + shrink;
        // What can reach the open part, in the shape's place.
        let from = (open.intersect(whole(size)) - Vec2::new(*x, *y))
            .inflate(reach, reach)
            .intersect(path.control_box())
            .inflate(reach, reach)
            .expand();
        if from.is_zero_area() || !(from.width() + from.height()).is_finite() {
            return None;
        }
        let side = |v: f64| (v / shrink).ceil().max(1.0) as u32;
        let (w, h) = (side(from.width()), side(from.height()));
        let small = Affine::scale(1.0 / shrink) * Affine::translate(-from.origin().to_vec2());
        let mut px = Bitmap::new(budget, w, h)?;
        let shape = near::filled(&(small * path), (w, h))?;
        let stretched = Ink {
            transform: small * ink.transform,
            ..ink.clone()
        }
        .near((w, h))?;
        render(px.pixels_mut(), Area::of(whole((w, h)))?, |ctx| {
            stretched.fill(ctx, &shape, rule);
        });
        // Drawing small and stretching blur a little as well: by a quarter of a pixel, squared.
        let mut own = sigma / shrink;
        if shrink > 1.0 {
            own = (own * own - 0.25).sqrt();
        }
        tint(px.pixels_mut(), color, own);
        let back = by * small.inverse();
        let sampler = ImageSampler {
            quality: ImageQuality::Medium,
            ..Default::default()
        };
        let place = back * whole((w, h)).to_path(0.1);
        Some((place, Fill::NonZero, Ink::image(px.share(), sampler, back)))
    }
}

/// The blur browsers draw: from 2 on, three averages of whole pixels, which spread a bit less.
fn drawn_sigma(sigma: f64) -> f64 {
    if sigma < 2.0 {
        return sigma;
    }
    let side = (sigma * 3.0 * std::f64::consts::TAU.sqrt() / 4.0 + 0.5).floor();
    // An even side is centred by a third average that is one longer.
    let last = side + 1.0 - side % 2.0;
    ((2.0 * (side * side - 1.0) + last * last - 1.0) / 12.0).sqrt()
}

/// Turns a picture into its shadow: its alpha, blurred, in one colour.
fn tint(px: &mut Pixmap, color: Color, sigma: f64) {
    let mut alpha: Vec<f32> = px.data().iter().map(|p| f32::from(p.a)).collect();
    if sigma > 0.0 {
        let reach = (sigma * 3.0).ceil() as usize;
        let mut kernel: Vec<f32> = (0..=2 * reach)
            .map(|i| {
                let d = (i as f64 - reach as f64) / sigma;
                (-0.5 * d * d).exp() as f32
            })
            .collect();
        let sum: f32 = kernel.iter().sum();
        kernel.iter_mut().for_each(|k| *k /= sum);
        let w = usize::from(px.width());
        // Along the rows, then down the columns: a step to the next pixel, and to the next row.
        let mut out = vec![0.0_f32; alpha.len()];
        for (from, to) in alpha.chunks_exact(w).zip(out.chunks_exact_mut(w)) {
            blur(from, to, &kernel, 1);
        }
        alpha.fill(0.0);
        blur(&out, &mut alpha, &kernel, w);
    }
    let [r, g, b, a] = color.premultiply().components;
    for (p, alpha) in px.data_mut().iter_mut().zip(alpha) {
        let one = |v: f32| (v * alpha + 0.5) as u8;
        *p = PremulRgba8 {
            r: one(r),
            g: one(g),
            b: one(b),
            a: one(a),
        };
    }
}

/// Adds `from`, spread by a kernel over places `step` apart, to `to`; nothing is beyond the ends.
fn blur(from: &[f32], to: &mut [f32], kernel: &[f32], step: usize) {
    let reach = kernel.len() / 2;
    for (i, k) in kernel.iter().enumerate() {
        let off = i.abs_diff(reach) * step;
        let Some(rest) = from.len().checked_sub(off) else {
            continue;
        };
        let (from, to) = if i < reach {
            (&from[..rest], &mut to[off..])
        } else {
            (&from[off..], &mut to[..rest])
        };
        for (f, t) in from.iter().zip(to) {
            *t += f * k;
        }
    }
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
    Fill(Fill),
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
    let Some(ink) = style.ink(&st.slab, s.transform, s.smoothing, s.alpha) else {
        return Ok(());
    };
    let user;
    let path = match shape {
        Shape::Current => c.path.elements(),
        Shape::User(p) => {
            user = s.transform * p;
            &user
        }
    };
    let (path, rule) = match with {
        // Borrowed from the canvas it is drawn on, which drawing leaves alone.
        With::Fill(rule) => (path.clone(), rule),
        With::Stroke => match s.line(path, size) {
            Some(outline) => (outline, Fill::NonZero),
            None => return Ok(()),
        },
    };
    c.fill(&budget, &path, rule, &ink);
    Ok(())
}

fn rule(v: &str) -> R<Fill> {
    match v {
        "nonzero" => Ok(Fill::NonZero),
        "evenodd" => Ok(Fill::EvenOdd),
        _ => Err(Error::Type(format!(
            "The provided value '{v}' is not a valid enum value of type CanvasFill."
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
            let mode = if c.opaque {
                BlendMode::default()
            } else {
                Compose::DestOut.into()
            };
            let path = c.state.transform * rect(x, y, w, h);
            let clip = c.state.clip.as_deref();
            let ink = Ink::from(Color::BLACK);
            cover(
                b.pixels_mut(),
                &path,
                Fill::NonZero,
                &ink,
                mode,
                clip,
                &budget,
            );
            if let Some(r) = as_rect(&path).filter(|_| clip.is_none_or(|c| c.is_rect)) {
                let open = clip.map_or(whole(c.size), |c| c.bounds);
                c.words.cover(r.intersect(open), c.size);
            }
        })
    }

    pub fn fill_rect(cx: &mut Cx<'_, '_, '_>, this: Obj, x: f64, y: f64, w: f64, h: f64) -> R<()> {
        if !finite(&[x, y, w, h]) {
            return Ok(());
        }
        let path = Shape::User(rect(x, y, w, h));
        draw(cx, this, path, With::Fill(Fill::NonZero))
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

    fn clip_to(cx: &Cx<'_, '_, '_>, this: Obj, path: Option<BezPath>, rule: Fill) -> R<()> {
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

    /// Stroked around the point only, which is then the origin.
    fn on_line(c: &Canvas, path: &BezPath, x: f64, y: f64) -> bool {
        finite(&[x, y])
            && c.state
                .line_moved(path, Vec2::new(-x, -y), (1, 1))
                .is_some_and(|p| p.winding(Point::ZERO) != 0)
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
        draw(cx, this, Shape::User(path), how)?;
        let line = kurbo::Rect::new(
            0.0,
            -f64::from(m.font_ascent),
            width,
            f64::from(m.font_descent),
        );
        with(cx, this, |c| {
            let s = &c.state;
            let open = s.clip.as_deref().map_or(whole(c.size), |c| c.bounds);
            let t = s.transform * t;
            // What is cut off by a clip, drawn with no strength or only erases is not there.
            if s.alpha > 0.0
                && !s.composite.1.starts_with("destination")
                && !t.transform_rect_bbox(line).intersect(open).is_zero_area()
            {
                c.words.add(text, line, t, c.size);
            }
        })
    }

    pub fn fill_text(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        s: String,
        x: f64,
        y: f64,
        max: Option<f64>,
    ) -> R<()> {
        text(cx, this, &s, (x, y), max, With::Fill(Fill::NonZero))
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
