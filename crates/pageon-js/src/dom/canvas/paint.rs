//! What shapes are painted with: colours, gradients and patterns.

use std::rc::Rc;

use kurbo::{Affine, BezPath, Rect as KRect, Shape as _};
use style::color::{AbsoluteColor, ColorSpace};
use tiny_skia::{
    FilterQuality, GradientStop, LinearGradient, Point, RadialGradient, Shader, SpreadMode,
    SweepGradient,
};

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
    line: Line,
    stops: Vec<(f32, tiny_skia::Color)>,
}

#[derive(Debug, Clone, Copy)]
enum Line {
    Linear([f32; 4]),
    /// Two circles: x, y and radius.
    Radial([f32; 6]),
    /// The start angle in degrees, then the centre.
    Conic([f32; 3]),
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
pub(super) fn ink(c: &AbsoluteColor) -> tiny_skia::Color {
    let c = c.to_color_space(ColorSpace::Srgb);
    let [r, g, b, a] = c.raw_components().map(|v| {
        if v.is_finite() {
            v.clamp(0.0, 1.0)
        } else {
            0.0
        }
    });
    tiny_skia::Color::from_rgba(r, g, b, a).unwrap_or(tiny_skia::Color::TRANSPARENT)
}

/// A shader for one drawing call, and the part of the canvas it may touch.
pub(super) struct Ink<'a> {
    pub shader: Shader<'a>,
    /// For a pattern that does not repeat in both directions: where it has pixels.
    pub within: Option<BezPath>,
}

impl Style {
    /// The shader under `transform`; `None` paints nothing.
    pub(super) fn shader<'a>(
        &self,
        slab: &'a [SlabEntry],
        transform: Affine,
        smooth: bool,
        alpha: f32,
    ) -> Option<Ink<'a>> {
        let (mut shader, within) = match self {
            Self::Color(c) => (Shader::SolidColor(ink(c)), None),
            Self::Object(id) => match &slab.get(*id as usize)?.slot {
                Slot::Gradient(g) => (g.shader(affine(transform))?, None),
                Slot::Pattern(p) => p.shader(transform, smooth)?,
                _ => return None,
            },
        };
        shader.apply_opacity(alpha);
        Some(Ink { shader, within })
    }
}

impl Gradient {
    fn shader(&self, t: tiny_skia::Transform) -> Option<Shader<'static>> {
        let stops: Vec<_> = self
            .stops
            .iter()
            .map(|(at, c)| GradientStop::new(*at, *c))
            .collect();
        match self.line {
            // Without a length there is nothing to paint.
            Line::Linear([x0, y0, x1, y1]) if (x0, y0) == (x1, y1) => None,
            Line::Linear([x0, y0, x1, y1]) => LinearGradient::new(
                Point::from_xy(x0, y0),
                Point::from_xy(x1, y1),
                stops,
                SpreadMode::Pad,
                t,
            ),
            Line::Radial([x0, y0, r0, x1, y1, r1]) if (x0, y0, r0) == (x1, y1, r1) => None,
            Line::Radial([x0, y0, r0, x1, y1, r1]) => RadialGradient::new(
                Point::from_xy(x0, y0),
                r0,
                Point::from_xy(x1, y1),
                r1,
                stops,
                SpreadMode::Pad,
                t,
            ),
            Line::Conic([start, x, y]) => SweepGradient::new(
                Point::from_xy(x, y),
                0.0,
                360.0,
                stops,
                SpreadMode::Pad,
                t.pre_concat(tiny_skia::Transform::from_rotate_at(start, x, y)),
            ),
        }
    }
}

impl Pattern {
    fn shader(&self, t: Affine, smooth: bool) -> Option<(Shader<'_>, Option<BezPath>)> {
        // The frame is outside the picture's own origin.
        let frame = |repeats: bool| if repeats { 0.0 } else { -1.0 };
        let t =
            t * self.transform * Affine::translate((frame(self.repeat.0), frame(self.repeat.1)));
        if t.determinant() == 0.0 {
            return None;
        }
        let px = self.bitmap.pixels();
        let spread = match self.repeat {
            (false, false) => SpreadMode::Pad,
            _ => SpreadMode::Repeat,
        };
        // Where it repeats in one direction, a band as wide or high as the picture is painted.
        // "Far" is past any canvas at any scale worth painting, and exact in the rasterizer.
        const FAR: f64 = 1e6;
        let (w, h) = (f64::from(px.width()), f64::from(px.height()));
        let within = match self.repeat {
            (true, true) | (false, false) => None,
            (true, false) => Some(KRect::new(-FAR, 0.0, FAR, h)),
            (false, true) => Some(KRect::new(0.0, -FAR, w, FAR)),
        };
        let within = within.map(|r| t * r.to_path(0.1));
        let quality = quality(smooth, t);
        let shader = tiny_skia::Pattern::new(px.as_ref(), spread, quality, 1.0, affine(t));
        Some((shader, within))
    }
}

/// How an image is sampled: smoothed unless the page turned that off, or its pixels fall on the
/// canvas' own.
pub(super) fn quality(smooth: bool, t: Affine) -> FilterQuality {
    let [a, b, c, d, e, f] = t.as_coeffs();
    let exact = [a, b, c, d] == [1.0, 0.0, 0.0, 1.0] && e.fract() == 0.0 && f.fract() == 0.0;
    if smooth && !exact {
        FilterQuality::Bilinear
    } else {
        FilterQuality::Nearest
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
    let from = bitmap.pixels();
    let (x, y) = (i32::from(!across), i32::from(!down));
    let (w, h) = (from.width() + 2 * x as u32, from.height() + 2 * y as u32);
    let mut out = Bitmap::new(&cx.st().canvases.budget, w, h)?;
    let paint = tiny_skia::PixmapPaint {
        blend_mode: tiny_skia::BlendMode::Source,
        ..Default::default()
    };
    out.pixels_mut()
        .draw_pixmap(x, y, from.as_ref(), &paint, Default::default(), None);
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

    fn gradient(cx: &mut Cx<'_, '_, '_>, line: Line) -> Obj {
        cx.alloc(
            Iface::CanvasGradient,
            Slot::Gradient(Box::new(Gradient {
                line,
                stops: Vec::new(),
            })),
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
        Ok(gradient(
            cx,
            Line::Linear([x0, y0, x1, y1].map(|v| v as f32)),
        ))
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
        let line = Line::Radial([x0, y0, r0, x1, y1, r1].map(|v| v as f32));
        Ok(gradient(cx, line))
    }

    pub fn create_conic_gradient(
        cx: &mut Cx<'_, '_, '_>,
        _this: Obj,
        start: f64,
        x: f64,
        y: f64,
    ) -> R<Obj> {
        let line = Line::Conic([(start.to_degrees() % 360.0) as f32, x as f32, y as f32]);
        Ok(gradient(cx, line))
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
            let at = g.stops.partition_point(|(o, _)| *o <= offset as f32);
            g.stops.insert(at, (offset as f32, ink(&c)));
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
