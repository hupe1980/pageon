//! Canvas 2D: `<canvas>`, `OffscreenCanvas` and their contexts, drawn with tiny-skia and the
//! bundled fonts, 8 bits a channel, sRGB.
//!
//! - `mod`: the elements, the drawing state and its attributes;
//! - `raster`: what draws: shapes, strokes, text, clips, compositing;
//! - `path`: `Path2D` and path building; `style`: colours, gradients, patterns;
//! - `image`: `drawImage`, `ImageBitmap`, `ImageData`, PNG, and the memory all of it may hold.
//!
//! Shadows are not drawn (a screenshot's notes say so), `filter` is absent.

use std::collections::BTreeMap;
use std::rc::Rc;

use kurbo::Affine;
use pageon_dom::NodeId;
use style::color::AbsoluteColor;
use tiny_skia::{BlendMode, FillRule, LineCap, LineJoin};

use super::gone;
use crate::cv::{self, Cx, Error, Obj, R, Value};
use crate::generated::Iface;
use crate::realm::Slot;

mod image;
mod paint;
mod path;
mod raster;

pub use image::{Bitmap, canvas_draw_image, canvas_image_data, image_bitmap, image_data};
pub(crate) use image::{cloned, create_image_bitmap, from_clone};
pub use paint::{Gradient, Pattern, canvas_fill_stroke_styles, canvas_gradient, canvas_pattern};
pub use path::{Path, canvas_path, path2_d};
pub use raster::{canvas_draw_path, canvas_rect, canvas_text, text_metrics};

use image::Budget;
use paint::Style;
use raster::Clip;

/// The deepest `save()`; one past it keeps nothing.
const MAX_SAVED: usize = 1 << 14;

/// What a context draws on: a `<canvas>`, or an `OffscreenCanvas` by its slab entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Target {
    /// A `<canvas>`.
    Element(NodeId),
    /// An `OffscreenCanvas`.
    Offscreen(u32),
}

/// The canvases of a realm that have a context, and the memory their pictures share.
#[derive(Debug, Default)]
pub struct Canvases {
    map: BTreeMap<Target, Canvas>,
    budget: Budget,
}

impl Canvases {
    /// The canvas with that size: one whose size changed starts over.
    fn open(&mut self, t: Target, size: (u32, u32)) -> &mut Canvas {
        let c = self.map.entry(t).or_default();
        if c.size != size {
            c.size = size;
            c.reset();
        }
        c
    }

    /// Takes the canvas out, to draw on it with another in reach; [`Self::put`] returns it.
    fn take(&mut self, t: Target, size: (u32, u32)) -> Canvas {
        std::mem::take(self.open(t, size))
    }

    fn put(&mut self, t: Target, c: Canvas) {
        self.map.insert(t, c);
    }

    fn get(&self, t: Target) -> Option<&Canvas> {
        self.map.get(&t)
    }

    /// The canvas elements with a 2D context.
    pub(crate) fn elements(&self) -> impl Iterator<Item = (NodeId, &Canvas)> {
        self.map.iter().filter_map(|(t, c)| match t {
            Target::Element(n) => Some((*n, c)),
            Target::Offscreen(_) => None,
        })
    }
}

/// A canvas' picture and its context's state.
#[derive(Debug, Default)]
pub struct Canvas {
    size: (u32, u32),
    /// Its context object.
    context: Option<u32>,
    /// `getContext('2d', {alpha: false})`: black where nothing is drawn.
    opaque: bool,
    /// Made by the first call that draws.
    bitmap: Option<Bitmap>,
    /// The picture found no room in the realm's memory: the context counts as lost.
    lost: bool,
    /// Something was drawn with a shadow, which pageon leaves out.
    shadowed: bool,
    path: Path,
    state: State,
    stack: Vec<State>,
}

impl Canvas {
    /// The picture: width, height and premultiplied RGBA; `None` until something is drawn.
    pub(crate) fn picture(&self) -> Option<(u32, u32, &[u8])> {
        self.bitmap.as_ref().map(cloned)
    }

    /// Whether its picture found no memory.
    pub(crate) fn lost(&self) -> bool {
        self.lost
    }

    /// Whether a shadow was left out.
    pub(crate) fn shadowed(&self) -> bool {
        self.shadowed
    }

    /// A blank canvas with a fresh state, as `reset()` and a new size leave it.
    fn reset(&mut self) {
        *self = Self {
            size: self.size,
            context: self.context,
            opaque: self.opaque,
            ..Self::default()
        };
    }

    /// What the canvas shows before anything is drawn.
    fn blank(&self, budget: &Budget) -> Option<Bitmap> {
        let mut b = Bitmap::new(budget, self.size.0, self.size.1)?;
        if self.opaque {
            b.pixels_mut().fill(tiny_skia::Color::BLACK);
        }
        Some(b)
    }

    /// The bitmap to draw on; `None` without area or memory.
    fn bitmap(&mut self, budget: &Budget) -> Option<&mut Bitmap> {
        if self.bitmap.is_none() {
            self.bitmap = self.blank(budget);
            self.lost = self.bitmap.is_none() && self.size.0 > 0 && self.size.1 > 0;
        }
        self.bitmap.as_mut()
    }
}

/// The drawing state (`save`/`restore` keep it).
#[derive(Debug, Clone)]
struct State {
    fill: Style,
    stroke: Style,
    line_width: f64,
    cap: LineCap,
    join: LineJoin,
    miter: f64,
    dash: Vec<f64>,
    dash_offset: f64,
    alpha: f32,
    composite: (BlendMode, &'static str),
    transform: Affine,
    clip: Option<Rc<Clip>>,
    font: pageon_layout::CanvasFont,
    text_align: &'static str,
    text_baseline: &'static str,
    smoothing: bool,
    smoothing_quality: &'static str,
    /// Colour, blur and offset.
    shadow: (AbsoluteColor, f64, f64, f64),
}

impl Default for State {
    fn default() -> Self {
        Self {
            fill: Style::Color(AbsoluteColor::BLACK),
            stroke: Style::Color(AbsoluteColor::BLACK),
            line_width: 1.0,
            cap: LineCap::Butt,
            join: LineJoin::Miter,
            miter: 10.0,
            dash: Vec::new(),
            dash_offset: 0.0,
            alpha: 1.0,
            composite: (BlendMode::SourceOver, "source-over"),
            transform: Affine::IDENTITY,
            clip: None,
            font: pageon_layout::CanvasFont::default(),
            text_align: "start",
            text_baseline: "alphabetic",
            smoothing: true,
            smoothing_quality: "low",
            shadow: (AbsoluteColor::TRANSPARENT_BLACK, 0.0, 0.0, 0.0),
        }
    }
}

/// A canvas' width and height.
fn size(cx: &Cx<'_, '_, '_>, t: Target) -> (u32, u32) {
    match t {
        Target::Element(el) => {
            let dom = cx.dom();
            let n = dom.get(el);
            let side = |a: &str, default: u32| {
                n.and_then(|x| x.attr(a))
                    .and_then(cv::parse_int)
                    .and_then(|v| u32::try_from(v).ok())
                    .unwrap_or(default)
            };
            (side("width", 300), side("height", 150))
        }
        Target::Offscreen(id) => match cx.realm.st.borrow().slot(id) {
            Some(Slot::Offscreen(w, h)) => {
                let side = |v: u64| u32::try_from(v).unwrap_or(u32::MAX);
                (side(*w), side(*h))
            }
            _ => (0, 0),
        },
    }
}

/// What a context draws on.
fn target(cx: &Cx<'_, '_, '_>, context: Obj) -> R<Target> {
    match cx.realm.st.borrow().slot(context.slab()?) {
        Some(Slot::Canvas(t)) => Ok(*t),
        _ => Err(Error::Type("Illegal invocation".into())),
    }
}

/// Runs `f` with a context's canvas.
fn with<T>(cx: &Cx<'_, '_, '_>, context: Obj, f: impl FnOnce(&mut Canvas) -> T) -> R<T> {
    let t = target(cx, context)?;
    let size = size(cx, t);
    let mut st = cx.realm.st.borrow_mut();
    Ok(f(st.canvases.open(t, size)))
}

/// A copy of what a canvas shows; `None` without area or memory.
fn snapshot(cx: &Cx<'_, '_, '_>, t: Target) -> Option<Rc<Bitmap>> {
    let size = size(cx, t);
    let st = cx.realm.st.borrow();
    let budget = st.canvases.budget.clone();
    let blank = Canvas {
        size,
        ..Canvas::default()
    };
    let c = st.canvases.map.get(&t).filter(|c| c.size == size);
    let b = match c.and_then(|c| c.bitmap.as_ref()) {
        Some(b) => b.copy(&budget),
        None => c.unwrap_or(&blank).blank(&budget),
    };
    b.map(Rc::new)
}

fn finite(v: &[f64]) -> bool {
    v.iter().all(|x| x.is_finite())
}

fn affine(t: Affine) -> tiny_skia::Transform {
    let [a, b, c, d, e, f] = t.as_coeffs().map(|v| v as f32);
    tiny_skia::Transform::from_row(a, b, c, d, e, f)
}

/// A matrix given as a dictionary: `a` and `m11` are two names for one member.
fn matrix(m: &crate::generated::DOMMatrix2DInit) -> R<Affine> {
    let one = |short: Option<f64>, long: Option<f64>, default: f64| match (short, long) {
        (Some(a), Some(b)) if a != b && !(a.is_nan() && b.is_nan()) => Err(Error::Type(
            "The members of the matrix do not agree with their other names.".into(),
        )),
        (a, b) => Ok(a.or(b).unwrap_or(default)),
    };
    Ok(Affine::new([
        one(m.a, m.m11, 1.0)?,
        one(m.b, m.m12, 0.0)?,
        one(m.c, m.m21, 0.0)?,
        one(m.d, m.m22, 1.0)?,
        one(m.e, m.m41, 0.0)?,
        one(m.f, m.m42, 0.0)?,
    ]))
}

/// The one name in `all` that is `v`; attributes ignore every other value.
fn name(all: &[&'static str], v: &str) -> Option<&'static str> {
    all.iter().copied().find(|n| *n == v)
}

/// `getContext('2d')`: the canvas' one context.
fn context(cx: &mut Cx<'_, '_, '_>, t: Target, iface: Iface, options: &Value) -> R<Obj> {
    let size = size(cx, t);
    if let Some(id) = cx.st().canvases.open(t, size).context {
        return Ok(Obj::Slab(id));
    }
    let options = cx.local(options);
    let opaque = match v8::Local::<v8::Object>::try_from(options) {
        Ok(o) => {
            let alpha = cv::get(cx, o, "alpha")?;
            !alpha.is_undefined() && !cv::boolean(cx, alpha)
        }
        Err(_) => false,
    };
    let id = cx.st().alloc(iface, Slot::Canvas(t));
    let mut st = cx.st();
    let c = st.canvases.open(t, size);
    c.context = Some(id);
    c.opaque = opaque;
    Ok(Obj::Slab(id))
}

/// Sets a side; also to the size it has, a canvas is blank after that.
fn resized(cx: &Cx<'_, '_, '_>, t: Target) {
    let size = size(cx, t);
    if let Some(c) = cx.st().canvases.map.get_mut(&t) {
        c.size = size;
        c.reset();
    }
}

/// `HTMLCanvasElement`.
pub mod html_canvas_element {
    use super::*;

    fn set(cx: &mut Cx<'_, '_, '_>, this: Obj, side: &str, v: u32) -> R<()> {
        let el = this.node()?;
        cx.dom_mut()
            .set_attr(el, side, &v.to_string())
            .map_err(|_| gone())?;
        resized(cx, Target::Element(el));
        Ok(())
    }

    pub fn get_width(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<u32> {
        Ok(size(cx, Target::Element(this.node()?)).0)
    }

    pub fn set_width(cx: &mut Cx<'_, '_, '_>, this: Obj, v: u32) -> R<()> {
        set(cx, this, "width", v)
    }

    pub fn get_height(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<u32> {
        Ok(size(cx, Target::Element(this.node()?)).1)
    }

    pub fn set_height(cx: &mut Cx<'_, '_, '_>, this: Obj, v: u32) -> R<()> {
        set(cx, this, "height", v)
    }

    /// `"2d"` gives the context; `null` for the types pageon does not have, as HTML says.
    pub fn get_context(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        id: String,
        options: Value,
    ) -> R<Option<Obj>> {
        let t = Target::Element(this.node()?);
        if id != "2d" {
            return Ok(None);
        }
        context(cx, t, Iface::CanvasRenderingContext2D, &options).map(Some)
    }

    /// The picture as a PNG `data:` URL (every type falls back to PNG, as HTML allows); a
    /// canvas without area is `data:,`.
    pub fn to_data_url(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        _type: String,
        _quality: Option<Value>,
    ) -> R<String> {
        use base64::Engine as _;
        let Some(png) = image::png(cx, Target::Element(this.node()?))? else {
            return Ok("data:,".into());
        };
        Ok(format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(png)
        ))
    }

    pub fn to_blob(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        callback: Value,
        _type: String,
        _quality: Option<Value>,
    ) -> R<()> {
        image::to_blob(cx, Target::Element(this.node()?), callback)
    }
}

/// `OffscreenCanvas`.
pub mod offscreen_canvas {
    use super::*;

    pub fn constructor(cx: &mut Cx<'_, '_, '_>, width: u64, height: u64) -> R<Obj> {
        Ok(cx.alloc(Iface::OffscreenCanvas, Slot::Offscreen(width, height)))
    }

    fn sides(cx: &Cx<'_, '_, '_>, this: Obj) -> R<(u64, u64)> {
        match cx.realm.st.borrow().slot(this.slab()?) {
            Some(Slot::Offscreen(w, h)) => Ok((*w, *h)),
            _ => Err(Error::Type("Illegal invocation".into())),
        }
    }

    fn set(cx: &mut Cx<'_, '_, '_>, this: Obj, w: u64, h: u64) -> R<()> {
        let id = this.slab()?;
        if let Some(s) = cx.st().slot_mut(id) {
            *s = Slot::Offscreen(w, h);
        }
        resized(cx, Target::Offscreen(id));
        Ok(())
    }

    pub fn get_width(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<u64> {
        Ok(sides(cx, this)?.0)
    }

    pub fn set_width(cx: &mut Cx<'_, '_, '_>, this: Obj, v: u64) -> R<()> {
        let (_, h) = sides(cx, this)?;
        set(cx, this, v, h)
    }

    pub fn get_height(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<u64> {
        Ok(sides(cx, this)?.1)
    }

    pub fn set_height(cx: &mut Cx<'_, '_, '_>, this: Obj, v: u64) -> R<()> {
        let (w, _) = sides(cx, this)?;
        set(cx, this, w, v)
    }

    pub fn get_context(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        id: String,
        options: Value,
    ) -> R<Option<Obj>> {
        const TYPES: &[&str] = &["2d", "bitmaprenderer", "webgl", "webgl2", "webgpu"];
        sides(cx, this)?;
        match name(TYPES, &id) {
            Some("2d") => {
                let t = Target::Offscreen(this.slab()?);
                let iface = Iface::OffscreenCanvasRenderingContext2D;
                context(cx, t, iface, &options).map(Some)
            }
            Some(_) => Ok(None),
            None => Err(Error::Type(format!(
                "Failed to execute 'getContext' on 'OffscreenCanvas': The provided value '{id}' is not a valid enum value of type OffscreenRenderingContextType."
            ))),
        }
    }

    pub fn transfer_to_image_bitmap(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        image::transfer(cx, Target::Offscreen(this.slab()?))
    }

    pub fn convert_to_blob(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        _options: crate::generated::ImageEncodeOptions,
    ) -> R<Value> {
        image::convert_to_blob(cx, Target::Offscreen(this.slab()?))
    }
}

/// `CanvasRenderingContext2D`.
pub mod canvas_rendering_context2_d {
    use super::*;

    pub fn get_canvas(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        Ok(match target(cx, this)? {
            Target::Element(n) => Obj::Node(n),
            Target::Offscreen(id) => Obj::Slab(id),
        })
    }
}

/// `OffscreenCanvasRenderingContext2D`.
pub mod offscreen_canvas_rendering_context2_d {
    pub use super::canvas_rendering_context2_d::get_canvas;
}

/// `CanvasSettings`.
pub mod canvas_settings {
    use super::*;

    pub fn get_context_attributes(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Value> {
        let alpha = !with(cx, this, |c| c.opaque)?;
        let o = v8::Object::new(cx.scope);
        let no = cv::boolean_value(cx, false);
        for (k, v) in [
            ("alpha", cv::boolean_value(cx, alpha)),
            ("colorSpace", cv::string_value(cx, "srgb")),
            ("colorType", cv::string_value(cx, "unorm8")),
            ("desynchronized", no.clone()),
            ("willReadFrequently", no),
        ] {
            let (k, v) = (cx.str(k), cx.local(&v));
            o.set(cx.scope, k.into(), v);
        }
        Ok(cx.keep(o.into()))
    }
}

/// `CanvasState`.
pub mod canvas_state {
    use super::*;

    pub fn save(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<()> {
        with(cx, this, |c| {
            if c.stack.len() < MAX_SAVED {
                c.stack.push(c.state.clone());
            }
        })
    }

    pub fn restore(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<()> {
        with(cx, this, |c| {
            if let Some(s) = c.stack.pop() {
                c.state = s;
            }
        })
    }

    pub fn reset(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<()> {
        with(cx, this, Canvas::reset)
    }

    /// Whether the picture found no room in the memory all canvases share.
    pub fn is_context_lost(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        with(cx, this, |c| c.lost)
    }
}

/// `CanvasTransform`.
pub mod canvas_transform {
    use super::*;

    fn apply(cx: &Cx<'_, '_, '_>, this: Obj, t: Affine) -> R<()> {
        if !t.is_finite() {
            return Ok(());
        }
        with(cx, this, |c| c.state.transform *= t)
    }

    pub fn scale(cx: &mut Cx<'_, '_, '_>, this: Obj, x: f64, y: f64) -> R<()> {
        apply(cx, this, Affine::scale_non_uniform(x, y))
    }

    pub fn rotate(cx: &mut Cx<'_, '_, '_>, this: Obj, angle: f64) -> R<()> {
        apply(cx, this, Affine::rotate(angle))
    }

    pub fn translate(cx: &mut Cx<'_, '_, '_>, this: Obj, x: f64, y: f64) -> R<()> {
        apply(cx, this, Affine::translate((x, y)))
    }

    // The arity is the IDL's (`transform(a, b, c, d, e, f)`).
    #[allow(clippy::many_single_char_names, clippy::too_many_arguments)]
    pub fn transform(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        a: f64,
        b: f64,
        c: f64,
        d: f64,
        e: f64,
        f: f64,
    ) -> R<()> {
        apply(cx, this, Affine::new([a, b, c, d, e, f]))
    }

    /// The transform as a new `DOMMatrix`.
    pub fn get_transform(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Value> {
        let t = with(cx, this, |c| c.state.transform.as_coeffs())?;
        let global = cx.scope.get_current_context().global(cx.scope);
        let class = cv::get(cx, global, "DOMMatrix")?;
        let class = v8::Local::<v8::Function>::try_from(class)
            .map_err(|_| Error::Type("DOMMatrix is not a constructor".into()))?;
        let list = t.map(|v| v8::Number::new(cx.scope, v).into());
        let list = v8::Array::new_with_elements(cx.scope, &list);
        let m = class
            .new_instance(cx.scope, &[list.into()])
            .ok_or(Error::Terminated)?;
        Ok(cx.keep(m.into()))
    }

    pub fn set_transform(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        transform: crate::generated::DOMMatrix2DInit,
    ) -> R<()> {
        let t = matrix(&transform)?;
        if !t.is_finite() {
            return Ok(());
        }
        with(cx, this, |c| c.state.transform = t)
    }

    #[allow(clippy::many_single_char_names, clippy::too_many_arguments)]
    pub fn set_transform_a_b_c_d_e_f(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        a: f64,
        b: f64,
        c: f64,
        d: f64,
        e: f64,
        f: f64,
    ) -> R<()> {
        let t = Affine::new([a, b, c, d, e, f]);
        if !t.is_finite() {
            return Ok(());
        }
        with(cx, this, |c| c.state.transform = t)
    }

    pub fn reset_transform(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<()> {
        with(cx, this, |c| c.state.transform = Affine::IDENTITY)
    }
}

/// `CanvasCompositing`.
pub mod canvas_compositing {
    use super::*;

    const MODES: &[(BlendMode, &str)] = &[
        (BlendMode::SourceOver, "source-over"),
        (BlendMode::SourceIn, "source-in"),
        (BlendMode::SourceOut, "source-out"),
        (BlendMode::SourceAtop, "source-atop"),
        (BlendMode::DestinationOver, "destination-over"),
        (BlendMode::DestinationIn, "destination-in"),
        (BlendMode::DestinationOut, "destination-out"),
        (BlendMode::DestinationAtop, "destination-atop"),
        (BlendMode::Plus, "lighter"),
        (BlendMode::Source, "copy"),
        (BlendMode::Xor, "xor"),
        (BlendMode::Multiply, "multiply"),
        (BlendMode::Screen, "screen"),
        (BlendMode::Overlay, "overlay"),
        (BlendMode::Darken, "darken"),
        (BlendMode::Lighten, "lighten"),
        (BlendMode::ColorDodge, "color-dodge"),
        (BlendMode::ColorBurn, "color-burn"),
        (BlendMode::HardLight, "hard-light"),
        (BlendMode::SoftLight, "soft-light"),
        (BlendMode::Difference, "difference"),
        (BlendMode::Exclusion, "exclusion"),
        (BlendMode::Hue, "hue"),
        (BlendMode::Saturation, "saturation"),
        (BlendMode::Color, "color"),
        (BlendMode::Luminosity, "luminosity"),
    ];

    pub fn get_global_alpha(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        with(cx, this, |c| f64::from(c.state.alpha))
    }

    pub fn set_global_alpha(cx: &mut Cx<'_, '_, '_>, this: Obj, v: f64) -> R<()> {
        if !(0.0..=1.0).contains(&v) {
            return Ok(()); // out-of-range values are ignored
        }
        with(cx, this, |c| c.state.alpha = v as f32)
    }

    pub fn get_global_composite_operation(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        with(cx, this, |c| c.state.composite.1.to_string())
    }

    pub fn set_global_composite_operation(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        let Some(mode) = MODES.iter().find(|(_, n)| *n == v) else {
            return Ok(());
        };
        with(cx, this, |c| c.state.composite = *mode)
    }
}

/// `CanvasImageSmoothing`.
pub mod canvas_image_smoothing {
    use super::*;

    pub fn get_image_smoothing_enabled(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        with(cx, this, |c| c.state.smoothing)
    }

    pub fn set_image_smoothing_enabled(cx: &mut Cx<'_, '_, '_>, this: Obj, v: bool) -> R<()> {
        with(cx, this, |c| c.state.smoothing = v)
    }

    pub fn get_image_smoothing_quality(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        with(cx, this, |c| c.state.smoothing_quality.to_string())
    }

    /// Kept, and all smoothing is the same.
    pub fn set_image_smoothing_quality(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        let Some(q) = name(&["low", "medium", "high"], &v) else {
            return Ok(());
        };
        with(cx, this, |c| c.state.smoothing_quality = q)
    }
}

/// `CanvasShadowStyles`: kept, and not drawn.
pub mod canvas_shadow_styles {
    use super::*;

    pub fn get_shadow_color(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        with(cx, this, |c| paint::css(&c.state.shadow.0))
    }

    pub fn set_shadow_color(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        let Some(color) = paint::parse_color(&v) else {
            return Ok(());
        };
        with(cx, this, |c| c.state.shadow.0 = color)
    }

    pub fn get_shadow_blur(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        with(cx, this, |c| c.state.shadow.1)
    }

    pub fn set_shadow_blur(cx: &mut Cx<'_, '_, '_>, this: Obj, v: f64) -> R<()> {
        if !v.is_finite() || v < 0.0 {
            return Ok(());
        }
        with(cx, this, |c| c.state.shadow.1 = v)
    }

    pub fn get_shadow_offset_x(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        with(cx, this, |c| c.state.shadow.2)
    }

    pub fn set_shadow_offset_x(cx: &mut Cx<'_, '_, '_>, this: Obj, v: f64) -> R<()> {
        if !v.is_finite() {
            return Ok(());
        }
        with(cx, this, |c| c.state.shadow.2 = v)
    }

    pub fn get_shadow_offset_y(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        with(cx, this, |c| c.state.shadow.3)
    }

    pub fn set_shadow_offset_y(cx: &mut Cx<'_, '_, '_>, this: Obj, v: f64) -> R<()> {
        if !v.is_finite() {
            return Ok(());
        }
        with(cx, this, |c| c.state.shadow.3 = v)
    }
}

/// `CanvasPathDrawingStyles`.
pub mod canvas_path_drawing_styles {
    use super::*;

    pub fn get_line_width(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        with(cx, this, |c| c.state.line_width)
    }

    pub fn set_line_width(cx: &mut Cx<'_, '_, '_>, this: Obj, v: f64) -> R<()> {
        if !v.is_finite() || v <= 0.0 {
            return Ok(());
        }
        with(cx, this, |c| c.state.line_width = v)
    }

    pub fn get_line_cap(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        with(cx, this, |c| {
            match c.state.cap {
                LineCap::Butt => "butt",
                LineCap::Round => "round",
                LineCap::Square => "square",
            }
            .into()
        })
    }

    pub fn set_line_cap(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        let cap = match v.as_str() {
            "butt" => LineCap::Butt,
            "round" => LineCap::Round,
            "square" => LineCap::Square,
            _ => return Ok(()),
        };
        with(cx, this, |c| c.state.cap = cap)
    }

    pub fn get_line_join(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        with(cx, this, |c| {
            match c.state.join {
                LineJoin::Round => "round",
                LineJoin::Bevel => "bevel",
                LineJoin::Miter | LineJoin::MiterClip => "miter",
            }
            .into()
        })
    }

    pub fn set_line_join(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        let join = match v.as_str() {
            "round" => LineJoin::Round,
            "bevel" => LineJoin::Bevel,
            "miter" => LineJoin::Miter,
            _ => return Ok(()),
        };
        with(cx, this, |c| c.state.join = join)
    }

    pub fn get_miter_limit(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        with(cx, this, |c| c.state.miter)
    }

    pub fn set_miter_limit(cx: &mut Cx<'_, '_, '_>, this: Obj, v: f64) -> R<()> {
        if !v.is_finite() || v <= 0.0 {
            return Ok(());
        }
        with(cx, this, |c| c.state.miter = v)
    }

    pub fn get_line_dash(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Vec<f64>> {
        with(cx, this, |c| c.state.dash.clone())
    }

    /// An odd number of lengths counts twice; a list with a negative or not finite one is
    /// ignored.
    pub fn set_line_dash(cx: &mut Cx<'_, '_, '_>, this: Obj, segments: Vec<f64>) -> R<()> {
        if segments.iter().any(|v| !v.is_finite() || *v < 0.0) {
            return Ok(());
        }
        let dash = if segments.len().is_multiple_of(2) {
            segments
        } else {
            segments.repeat(2)
        };
        with(cx, this, |c| c.state.dash = dash)
    }

    pub fn get_line_dash_offset(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        with(cx, this, |c| c.state.dash_offset)
    }

    pub fn set_line_dash_offset(cx: &mut Cx<'_, '_, '_>, this: Obj, v: f64) -> R<()> {
        if !v.is_finite() {
            return Ok(());
        }
        with(cx, this, |c| c.state.dash_offset = v)
    }
}

/// `CanvasTextDrawingStyles`: the font and how text sits on its point.
pub mod canvas_text_drawing_styles {
    use super::*;

    pub fn get_font(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        with(cx, this, |c| c.state.font.css())
    }

    /// An invalid font is ignored, as in browsers.
    pub fn set_font(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        let Some(f) = pageon_layout::CanvasFont::parse(&v) else {
            return Ok(());
        };
        with(cx, this, |c| c.state.font = f)
    }

    pub fn get_text_align(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        with(cx, this, |c| c.state.text_align.to_string())
    }

    pub fn set_text_align(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        const ALL: &[&str] = &["start", "end", "left", "right", "center"];
        let Some(a) = ALL.iter().find(|a| **a == v) else {
            return Ok(());
        };
        with(cx, this, |c| c.state.text_align = a)
    }

    pub fn get_text_baseline(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        with(cx, this, |c| c.state.text_baseline.to_string())
    }

    pub fn set_text_baseline(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        const ALL: &[&str] = &[
            "top",
            "hanging",
            "middle",
            "alphabetic",
            "ideographic",
            "bottom",
        ];
        let Some(b) = ALL.iter().find(|b| **b == v) else {
            return Ok(());
        };
        with(cx, this, |c| c.state.text_baseline = b)
    }
}
