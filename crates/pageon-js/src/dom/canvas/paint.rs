//! What shapes are painted with: colours, gradients and patterns.

use std::f32::consts::TAU;
use std::rc::Rc;
use std::sync::Arc;

use kurbo::Affine;
use style::color::{AbsoluteColor, ColorSpace};
use vello_cpu::peniko::{
    self, ColorStop, Extend, GradientKind, ImageQuality, ImageSampler, InterpolationAlphaSpace,
};
use vello_cpu::{Image, ImageSource, PaintType, Pixmap};

use super::image::{Bitmap, Source, source};
use super::*;
use crate::realm::SlabEntry;

/// `fillStyle` and `strokeStyle`. A gradient or pattern is the object itself: a stop added
/// later counts.
#[derive(Debug, Clone, Copy)]
pub(super) enum Style {
    Color(AbsoluteColor),
    /// A `CanvasGradient` or `CanvasPattern`, by its slab entry.
    Object(u32),
}

/// A `CanvasGradient`.
#[derive(Debug, Clone)]
pub struct Gradient {
    line: peniko::Gradient,
    /// Turns a conic one to its start.
    turn: Affine,
}

/// A `CanvasPattern`.
#[derive(Debug, Clone)]
pub struct Pattern {
    bitmap: Rc<Bitmap>,
    repeat: (bool, bool),
    transform: Affine,
}

/// A CSS colour, whatever its notation; `currentcolor` is black, the colour of a canvas
/// without styles.
pub(super) fn parse_color(s: &str) -> Option<AbsoluteColor> {
    thread_local! {
        static ABOUT_BLANK: Option<style::stylesheets::UrlExtraData> =
            url::Url::parse("about:blank").ok().map(Into::into);
    }
    ABOUT_BLANK.with(|url| {
        let context = style::parser::ParserContext::new(
            style::stylesheets::Origin::Author,
            url.as_ref()?,
            None,
            style_traits::ParsingMode::DEFAULT,
            style::context::QuirksMode::NoQuirks,
            Default::default(),
            None,
            None,
            Default::default(),
        );
        let mut input = cssparser::Parser::new(s);
        let c = style::values::specified::Color::parse_and_compute(&context, &mut input, None);
        Some(c.ok()?.resolve_to_absolute(&AbsoluteColor::BLACK))
    })
}

/// A colour as canvas attributes read: `#rrggbb`, `rgba(…)` when not opaque, and other colour
/// spaces as CSS writes them.
pub(super) fn css(c: &AbsoluteColor) -> String {
    use style_traits::ToCss as _;
    if !matches!(
        c.color_space,
        ColorSpace::Srgb | ColorSpace::Hsl | ColorSpace::Hwb
    ) || !c.is_legacy_syntax()
    {
        return c.to_css_string();
    }
    let [r, g, b, a] = *c.to_color_space(ColorSpace::Srgb).raw_components();
    // Opaque in the 8 bits a colour of this notation has.
    if a < 254.5 / 255.0 {
        return c.to_css_string();
    }
    let n = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", n(r), n(g), n(b))
}

/// The colour in sRGB, as the bitmap holds it.
pub(super) fn srgb(c: &AbsoluteColor) -> Color {
    let c = c.to_color_space(ColorSpace::Srgb);
    #[allow(clippy::manual_clamp)] // `clamp` keeps a NaN
    Color::new(c.raw_components().map(|v| v.max(0.0).min(1.0)))
}

/// What one call paints with, and where it lies on the canvas.
#[derive(Debug, Clone)]
pub(super) struct Ink {
    pub paint: PaintType,
    pub transform: Affine,
}

impl From<Color> for Ink {
    fn from(c: Color) -> Self {
        Self {
            paint: c.into(),
            transform: Affine::IDENTITY,
        }
    }
}

impl Ink {
    /// Whether nothing below it can be seen.
    pub(super) fn hides(&self) -> bool {
        match &self.paint {
            PaintType::Solid(c) => c.components[3] >= 1.0,
            PaintType::Gradient(g) => g.stops.iter().all(|s| s.color.components[3] >= 1.0),
            PaintType::Image(_) => false,
        }
    }

    pub(super) fn image(px: Arc<Pixmap>, sampler: ImageSampler, transform: Affine) -> Self {
        let image = ImageSource::Pixmap(px);
        Self {
            paint: Image { image, sampler }.into(),
            transform,
        }
    }

    /// The same, where a repeated picture begins near a canvas of that size and a gradient that
    /// cannot be computed is one colour; `None` when the picture is too small to see.
    pub(super) fn near(&self, size: (u32, u32)) -> Option<Self> {
        let mut out = self.clone();
        if let PaintType::Gradient(g) = &self.paint
            && let Some(color) = pageon_layout::near::plain(g, self.transform, size)
        {
            return Some(color.into());
        }
        if let PaintType::Image(i) = &self.paint
            && let ImageSource::Pixmap(px) = &i.image
        {
            let repeats = (i.sampler.x_extend, i.sampler.y_extend);
            let repeats = (repeats.0 == Extend::Repeat, repeats.1 == Extend::Repeat);
            let tile = (f64::from(px.width()), f64::from(px.height()));
            let by = pageon_layout::near::tiled(self.transform, tile, repeats, size)?;
            out.transform *= Affine::translate(by);
        }
        Some(out)
    }
}

impl Style {
    /// The ink under `transform`; `None` paints nothing.
    pub(super) fn ink(
        &self,
        slab: &[SlabEntry],
        transform: Affine,
        smooth: bool,
        alpha: f32,
    ) -> Option<Ink> {
        match self {
            Self::Color(c) => Some(srgb(c).multiply_alpha(alpha).into()),
            Self::Object(id) => match &slab.get(*id as usize)?.slot {
                Slot::Gradient(g) => g.ink(transform, alpha),
                Slot::Pattern(p) => Some(p.ink(transform, smooth, alpha)),
                _ => None,
            },
        }
    }
}

impl Gradient {
    fn ink(&self, t: Affine, alpha: f32) -> Option<Ink> {
        // Without a length there is nothing to paint.
        let empty = match &self.line.kind {
            GradientKind::Linear(l) => l.start == l.end,
            GradientKind::Radial(r) => {
                (r.start_center, r.start_radius) == (r.end_center, r.end_radius)
            }
            GradientKind::Sweep(_) => false,
        };
        (!empty && !self.line.stops.is_empty()).then(|| Ink {
            paint: self.line.clone().multiply_alpha(alpha).into(),
            transform: t * self.turn,
        })
    }
}

impl Pattern {
    fn ink(&self, t: Affine, smooth: bool, alpha: f32) -> Ink {
        // The frame is outside the picture's own origin.
        let frame = |repeats: bool| if repeats { 0.0 } else { -1.0 };
        let extend = |repeats: bool| if repeats { Extend::Repeat } else { Extend::Pad };
        let sampler = ImageSampler {
            x_extend: extend(self.repeat.0),
            y_extend: extend(self.repeat.1),
            quality: quality(smooth),
            alpha,
        };
        let frame = Affine::translate((frame(self.repeat.0), frame(self.repeat.1)));
        Ink::image(self.bitmap.share(), sampler, t * self.transform * frame)
    }
}

/// How an image is sampled: smoothed unless the page turned that off.
pub(super) fn quality(smooth: bool) -> ImageQuality {
    if smooth {
        ImageQuality::Medium
    } else {
        ImageQuality::Low
    }
}

/// The picture with a transparent pixel around it where it does not repeat, to which its edge
/// fades as browsers draw it; `None` without memory.
fn framed(
    cx: &Cx<'_, '_, '_>,
    bitmap: Rc<Bitmap>,
    (across, down): (bool, bool),
) -> Option<Rc<Bitmap>> {
    if across && down {
        return Some(bitmap);
    }
    let (w, h) = bitmap.size();
    let (x, y) = (i32::from(!across), i32::from(!down));
    let mut out = Bitmap::new(&cx.st().canvases.budget, w + 2 * x as u32, h + 2 * y as u32)?;
    raster::copy(bitmap.pixels(), out.pixels_mut(), (x, y));
    Some(Rc::new(out))
}

/// `CanvasFillStrokeStyles`.
pub mod canvas_fill_stroke_styles {
    use super::*;

    /// What a page assigned: a colour, a gradient or a pattern; `None` changes nothing.
    fn style(cx: &mut Cx<'_, '_, '_>, v: &Value) -> R<Option<Style>> {
        let v = cx.local(v);
        for iface in [Iface::CanvasGradient, Iface::CanvasPattern] {
            if v.is_object()
                && let Ok(o) = cv::obj(cx, v, iface)
            {
                return Ok(Some(Style::Object(o.slab()?)));
            }
        }
        Ok(parse_color(&cv::string(cx, v)?).map(Style::Color))
    }

    fn read(cx: &mut Cx<'_, '_, '_>, s: Style) -> Value {
        match s {
            Style::Color(c) => cv::string_value(cx, &css(&c)),
            Style::Object(id) => {
                let o = cx.wrap(Obj::Slab(id));
                cx.keep(o.into())
            }
        }
    }

    pub fn get_fill_style(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Value> {
        let s = with(cx, this, |c| c.state.fill)?;
        Ok(read(cx, s))
    }

    pub fn set_fill_style(cx: &mut Cx<'_, '_, '_>, this: Obj, v: Value) -> R<()> {
        if let Some(s) = style(cx, &v)? {
            with(cx, this, |c| c.state.fill = s)?;
        }
        Ok(())
    }

    pub fn get_stroke_style(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Value> {
        let s = with(cx, this, |c| c.state.stroke)?;
        Ok(read(cx, s))
    }

    pub fn set_stroke_style(cx: &mut Cx<'_, '_, '_>, this: Obj, v: Value) -> R<()> {
        if let Some(s) = style(cx, &v)? {
            with(cx, this, |c| c.state.stroke = s)?;
        }
        Ok(())
    }

    fn gradient(cx: &mut Cx<'_, '_, '_>, mut line: peniko::Gradient, turn: Affine) -> Obj {
        line.interpolation_alpha_space = InterpolationAlphaSpace::Unpremultiplied;
        cx.alloc(
            Iface::CanvasGradient,
            Slot::Gradient(Box::new(Gradient { line, turn })),
        )
    }

    pub fn create_linear_gradient(
        cx: &mut Cx<'_, '_, '_>,
        _this: Obj,
        x0: f64,
        y0: f64,
        x1: f64,
        y1: f64,
    ) -> R<Obj> {
        let line = peniko::Gradient::new_linear((x0, y0), (x1, y1));
        Ok(gradient(cx, line, Affine::IDENTITY))
    }

    // The arity is the IDL's.
    #[allow(clippy::too_many_arguments)]
    pub fn create_radial_gradient(
        cx: &mut Cx<'_, '_, '_>,
        _this: Obj,
        x0: f64,
        y0: f64,
        r0: f64,
        x1: f64,
        y1: f64,
        r1: f64,
    ) -> R<Obj> {
        if r0 < 0.0 || r1 < 0.0 {
            return Err(Error::dom(
                "IndexSizeError",
                format!("The radius provided ({}) is negative.", r0.min(r1)),
            ));
        }
        let line = peniko::Gradient::new_two_point_radial((x0, y0), r0 as f32, (x1, y1), r1 as f32);
        Ok(gradient(cx, line, Affine::IDENTITY))
    }

    pub fn create_conic_gradient(
        cx: &mut Cx<'_, '_, '_>,
        _this: Obj,
        start: f64,
        x: f64,
        y: f64,
    ) -> R<Obj> {
        let line = peniko::Gradient::new_sweep((x, y), 0.0, TAU);
        Ok(gradient(cx, line, Affine::rotate_about(start, (x, y))))
    }

    /// `null` for an image that has not loaded.
    pub fn create_pattern(
        cx: &mut Cx<'_, '_, '_>,
        _this: Obj,
        image: Value,
        repetition: String,
    ) -> R<Option<Obj>> {
        let repeat = match repetition.as_str() {
            "" | "repeat" => (true, true),
            "repeat-x" => (true, false),
            "repeat-y" => (false, true),
            "no-repeat" => (false, false),
            other => {
                return Err(Error::dom(
                    "SyntaxError",
                    format!(
                        "The provided type ('{other}') is not one of 'repeat', 'no-repeat', 'repeat-x', or 'repeat-y'."
                    ),
                ));
            }
        };
        let bitmap = match source(cx, &image)? {
            Source::Bitmap(b) => b,
            Source::Canvas(t) if size(cx, t).0 == 0 || size(cx, t).1 == 0 => {
                return Err(Error::dom(
                    "InvalidStateError",
                    "The image argument is a canvas element with a width or height of 0.",
                ));
            }
            Source::Canvas(t) => match snapshot(cx, t) {
                Some(b) => b,
                None => return Ok(None),
            },
            Source::NotLoaded => return Ok(None),
        };
        let Some(bitmap) = framed(cx, bitmap, repeat) else {
            return Ok(None);
        };
        let p = Pattern {
            bitmap,
            repeat,
            transform: Affine::IDENTITY,
        };
        Ok(Some(
            cx.alloc(Iface::CanvasPattern, Slot::Pattern(Box::new(p))),
        ))
    }
}

/// `CanvasGradient`.
pub mod canvas_gradient {
    use super::*;

    pub fn add_color_stop(cx: &mut Cx<'_, '_, '_>, this: Obj, offset: f64, color: String) -> R<()> {
        if !(0.0..=1.0).contains(&offset) {
            return Err(Error::dom(
                "IndexSizeError",
                format!("The provided value ({offset}) is outside the range (0.0, 1.0)."),
            ));
        }
        let Some(c) = parse_color(&color) else {
            return Err(Error::dom(
                "SyntaxError",
                format!("The value provided ('{color}') could not be parsed as a color."),
            ));
        };
        if let Some(Slot::Gradient(g)) = cx.st().slot_mut(this.slab()?) {
            let stops = &mut g.line.stops;
            let offset = offset as f32;
            let at = stops.partition_point(|s| s.offset <= offset);
            let color = srgb(&c).into();
            stops.insert(at, ColorStop { offset, color });
        }
        Ok(())
    }
}

/// `CanvasPattern`.
pub mod canvas_pattern {
    use super::*;

    pub fn set_transform(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        transform: crate::generated::DOMMatrix2DInit,
    ) -> R<()> {
        let t = matrix(&transform)?;
        if t.is_finite()
            && let Some(Slot::Pattern(p)) = cx.st().slot_mut(this.slab()?)
        {
            p.transform = t;
        }
        Ok(())
    }
}
