//! Pictures: bitmaps and what they may hold together, `drawImage`, `ImageBitmap`,
//! `createImageBitmap`, PNG, and pixels read and written (`ImageData`).

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use kurbo::{Affine, Rect as KRect, Shape as _};
use vello_cpu::Pixmap;
use vello_cpu::peniko::ImageSampler;

use super::*;

/// The most bytes all bitmaps, layers and clips of a realm hold together.
const MAX_BYTES: usize = 256 << 20;
/// The longest side of a bitmap: the rasterizer counts in 16 bits, and by 256 pixels.
const MAX_SIDE: u32 = 65_280;

/// The bytes a realm's bitmaps hold.
#[derive(Debug, Clone, Default)]
pub struct Budget(Rc<Cell<usize>>);

/// A share of the budget, given back when dropped.
#[derive(Debug)]
pub(super) struct Held {
    budget: Budget,
    bytes: usize,
}

impl Budget {
    /// `None` when the realm would hold too much.
    pub(super) fn hold(&self, w: u32, h: u32, depth: usize) -> Option<Held> {
        let bytes = (w as usize).checked_mul(h as usize)?.checked_mul(depth)?;
        let total = self
            .0
            .get()
            .checked_add(bytes)
            .filter(|t| *t <= MAX_BYTES)?;
        self.0.set(total);
        Some(Held {
            budget: self.clone(),
            bytes,
        })
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        let b = &self.budget.0;
        b.set(b.get().saturating_sub(self.bytes));
    }
}

/// Premultiplied RGBA pixels.
#[derive(Debug)]
pub struct Bitmap {
    /// Shared while it is painted with.
    px: Arc<Pixmap>,
    _held: Held,
}

impl Bitmap {
    /// A transparent one; `None` without area, with too long a side or past the budget.
    pub(super) fn new(budget: &Budget, w: u32, h: u32) -> Option<Self> {
        if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
            return None;
        }
        let held = budget.hold(w, h, 4)?;
        Some(Self {
            px: Arc::new(Pixmap::new(w as u16, h as u16)),
            _held: held,
        })
    }

    pub(super) fn copy(&self, budget: &Budget) -> Option<Self> {
        let (w, h) = self.size();
        let held = budget.hold(w, h, 4)?;
        Some(Self {
            px: Arc::new(Pixmap::clone(&self.px)),
            _held: held,
        })
    }

    pub(super) fn size(&self) -> (u32, u32) {
        (u32::from(self.px.width()), u32::from(self.px.height()))
    }

    pub(super) fn pixels(&self) -> &Pixmap {
        &self.px
    }

    pub(super) fn pixels_mut(&mut self) -> &mut Pixmap {
        Arc::make_mut(&mut self.px)
    }

    /// The pixels to paint with.
    pub(super) fn share(&self) -> Arc<Pixmap> {
        self.px.clone()
    }

    fn data(&self) -> &[u8] {
        self.px.data_as_u8_slice()
    }

    /// Straight RGBA into this bitmap, which has that size.
    fn premultiplied(mut self, rgba: &[u8]) -> Self {
        let to = self.pixels_mut().data_as_u8_slice_mut();
        for (f, t) in rgba
            .as_chunks::<4>()
            .0
            .iter()
            .zip(to.as_chunks_mut::<4>().0)
        {
            *t = premultiply(*f);
        }
        self
    }

    /// Premultiplied pixels into this bitmap; `None` when it has another size.
    fn with_pixels(mut self, rgba: &[u8]) -> Option<Self> {
        let to = self.pixels_mut().data_as_u8_slice_mut();
        (to.len() == rgba.len()).then(|| to.copy_from_slice(rgba))?;
        Some(self)
    }

    fn png(&self) -> R<Vec<u8>> {
        Pixmap::clone(&self.px)
            .into_png()
            .map_err(|e| Error::Type(format!("cannot encode the canvas: {e}")))
    }
}

fn premultiply([r, g, b, a]: [u8; 4]) -> [u8; 4] {
    if a == 255 {
        return [r, g, b, a];
    }
    let pre = |v: u8| ((u32::from(v) * u32::from(a) + 127) / 255) as u8;
    [pre(r), pre(g), pre(b), a]
}

/// What an image argument is.
pub(super) enum Source {
    Canvas(Target),
    Bitmap(Rc<Bitmap>),
    /// An image or video element: pageon does not load those for scripts.
    NotLoaded,
}

pub(super) fn source(cx: &mut Cx<'_, '_, '_>, v: &Value) -> R<Source> {
    let v = cx.local(v);
    match cv::unwrap_any(cx, v).map(|(o, _)| o) {
        Some(Obj::Node(n)) => {
            let name = cx
                .dom()
                .get(n)
                .and_then(|n| n.local_name().map(str::to_string));
            match name.as_deref() {
                Some("canvas") => return Ok(Source::Canvas(Target::Element(n))),
                Some("img" | "image" | "video") => return Ok(Source::NotLoaded),
                _ => {}
            }
        }
        Some(Obj::Slab(id)) => match cx.st().slot(id) {
            Some(Slot::Offscreen(..)) => return Ok(Source::Canvas(Target::Offscreen(id))),
            Some(Slot::ImageBitmap(Some(b))) => return Ok(Source::Bitmap(b.clone())),
            Some(Slot::ImageBitmap(None)) => {
                return Err(invalid("The image source is detached."));
            }
            _ => {}
        },
        _ => {}
    }
    Err(Error::Type(
        "The provided value is not of type '(CSSImageValue or HTMLCanvasElement or HTMLImageElement or HTMLVideoElement or ImageBitmap or OffscreenCanvas or SVGImageElement or VideoFrame)'.".into(),
    ))
}

fn invalid(why: &str) -> Error {
    Error::dom("InvalidStateError", why)
}

/// A PNG as a blob.
fn blob(cx: &mut Cx<'_, '_, '_>, png: Vec<u8>) -> Value {
    let b = crate::dom::blobs::BlobData {
        bytes: png.into(),
        content_type: "image/png".into(),
        file: None,
    };
    let o = crate::dom::blobs::wrap(cx, Rc::new(b));
    let o = cx.wrap(o);
    cx.keep(o.into())
}

/// The canvas as PNG (every type falls back to it, as HTML allows); `None` without area.
pub(super) fn png(cx: &Cx<'_, '_, '_>, t: Target) -> R<Option<Vec<u8>>> {
    let (w, h) = size(cx, t);
    if w == 0 || h == 0 {
        return Ok(None);
    }
    let st = cx.realm.st.borrow();
    if let Some(b) = st.canvases.get(t).and_then(|c| c.bitmap.as_ref()) {
        return b.png().map(Some);
    }
    // Never drawn on.
    let blank = Bitmap::new(&st.canvases.budget, w, h)
        .ok_or_else(|| Error::Range("canvas too large".into()))?;
    blank.png().map(Some)
}

/// `toBlob`'s callback, in a task of its own (arguments: the callback and what it gets).
fn hand_over(scope: &mut v8::PinScope, args: v8::FunctionCallbackArguments, _rv: v8::ReturnValue) {
    if let Ok(f) = v8::Local::<v8::Function>::try_from(args.get(0)) {
        let this = v8::undefined(scope).into();
        f.call(scope, this, &[args.get(1)]);
    }
}

pub(super) fn to_blob(cx: &mut Cx<'_, '_, '_>, t: Target, callback: Value) -> R<()> {
    let picture = match png(cx, t)? {
        Some(p) => blob(cx, p),
        None => cv::null(cx),
    };
    cx.task(hand_over, vec![callback, picture])
}

pub(super) fn convert_to_blob(cx: &mut Cx<'_, '_, '_>, t: Target) -> R<Value> {
    let picture = match png(cx, t) {
        Ok(Some(p)) => Ok(blob(cx, p)),
        Ok(None) => Err(Error::dom(
            "IndexSizeError",
            "The offscreen canvas has no area.",
        )),
        Err(e) => Err(e),
    };
    promised(cx, picture)
}

/// A promise already settled with `r`.
fn promised(cx: &mut Cx<'_, '_, '_>, r: R<Value>) -> R<Value> {
    let (resolver, promise) = crate::dom::net::promise(cx)?;
    let r = match r {
        Ok(v) => Ok(cx.local(&v)),
        Err(e) => Err(cv::error_value(cx, e).ok_or(Error::Terminated)?),
    };
    crate::dom::net::settle_promise(cx, &resolver, r);
    Ok(promise)
}

/// The ink that puts the part `from` of a picture on `to`, under `t`.
fn place(b: &Bitmap, from: KRect, to: KRect, t: Affine, smooth: bool, alpha: f32) -> paint::Ink {
    let map = t
        * Affine::translate((to.x0, to.y0))
        * Affine::scale_non_uniform(to.width() / from.width(), to.height() / from.height())
        * Affine::translate((-from.x0, -from.y0));
    let sampler = ImageSampler {
        quality: paint::quality(smooth),
        alpha,
        ..Default::default()
    };
    paint::Ink::image(b.share(), sampler, map)
}

/// Whether a picture has no clear part, by at most 32 rows of 32 pixels.
fn filled(b: &Bitmap) -> bool {
    let (w, h) = b.size();
    let steps = |n: u32| (0..n.min(32)).map(move |i| (i * n / n.min(32)) as usize);
    steps(h).all(|y| {
        steps(w).all(|x| {
            let alpha = b.data().get((y * w as usize + x) * 4 + 3);
            alpha == Some(&255)
        })
    })
}

/// A rectangle given by a corner and a size that may be negative.
fn rect(x: f64, y: f64, w: f64, h: f64) -> KRect {
    KRect::new(x, y, x + w, y + h).abs()
}

/// `CanvasDrawImage`.
pub mod canvas_draw_image {
    use super::*;

    /// All three forms: `(image, dx, dy)`, `(image, dx, dy, dw, dh)` and
    /// `(image, sx, sy, sw, sh, dx, dy, dw, dh)`.
    // The arity is the IDL's.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_image(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        image: Value,
        a: f64,
        b: f64,
        c: Option<f64>,
        d: Option<f64>,
        e: Option<f64>,
        f: Option<f64>,
        g: Option<f64>,
        h: Option<f64>,
    ) -> R<()> {
        let target = target(cx, this)?;
        let source = source(cx, &image)?;
        let numbers = [Some(a), Some(b), c, d, e, f, g, h];
        let given = numbers.iter().flatten().count();
        if !matches!(given, 2 | 4 | 8) {
            return Err(Error::Type(
                "Failed to execute 'drawImage': Valid arities are: [3, 5, 9].".into(),
            ));
        }
        if !numbers.iter().flatten().all(|v| v.is_finite()) {
            return Ok(());
        }
        let (sw, sh) = match &source {
            Source::Canvas(t) => size(cx, *t),
            Source::Bitmap(b) => b.size(),
            Source::NotLoaded => return Ok(()),
        };
        if sw == 0 || sh == 0 {
            return Err(invalid(
                "The image argument is a canvas element with a width or height of 0.",
            ));
        }
        let whole = KRect::new(0.0, 0.0, f64::from(sw), f64::from(sh));
        let (from, to) = match (c, d, e, f, g, h) {
            (Some(sw), Some(sh), Some(dx), Some(dy), Some(dw), Some(dh)) => {
                (rect(a, b, sw, sh), rect(dx, dy, dw, dh))
            }
            (Some(dw), Some(dh), ..) => (whole, rect(a, b, dw, dh)),
            _ => (whole, rect(a, b, whole.x1, whole.y1)),
        };
        // The part of the source outside the image is cut off, and the target with it.
        let cut = from.intersect(whole);
        if cut.is_zero_area() || to.is_zero_area() {
            return Ok(());
        }
        let (kx, ky) = (to.width() / from.width(), to.height() / from.height());
        let to = KRect::new(
            to.x0 + (cut.x0 - from.x0) * kx,
            to.y0 + (cut.y0 - from.y0) * ky,
            to.x0 + (cut.x1 - from.x0) * kx,
            to.y0 + (cut.y1 - from.y0) * ky,
        );
        let size = size(cx, target);
        let mut st = cx.realm.st.borrow_mut();
        let budget = st.canvases.budget.clone();
        // Taken out of the map while the source, which may be another canvas in it, is read.
        let mut canvas = st.canvases.take(target, size);
        let own;
        let picture = match &source {
            Source::Bitmap(b) => Some(&**b),
            Source::Canvas(t) if *t == target => {
                own = canvas.bitmap.as_ref().and_then(|b| b.copy(&budget));
                own.as_ref()
            }
            Source::Canvas(t) => st.canvases.get(*t).and_then(|c| c.bitmap.as_ref()),
            Source::NotLoaded => None,
        };
        // Smoothing must not reach past the part that is drawn: it gets a picture of its own.
        let part = picture.filter(|_| cut != whole).and_then(|p| {
            let at = cut.expand();
            let mut part = Bitmap::new(&budget, at.width() as u32, at.height() as u32)?;
            let to = (-at.x0 as i32, -at.y0 as i32);
            raster::copy(p.pixels(), part.pixels_mut(), to);
            Some((part, at.origin().to_vec2()))
        });
        let (picture, from) = match &part {
            Some((p, at)) => (Some(p), cut - *at),
            None if cut != whole => (None, cut),
            None => (picture, cut),
        };
        if let Some(p) = picture {
            let s = &canvas.state;
            let t = s.transform;
            let ink = place(p, from, to, t, s.smoothing, s.alpha);
            let words = match &source {
                Source::Canvas(s) if *s == target => canvas.words.now(),
                Source::Canvas(s) => st.canvases.get(*s).map_or(Vec::new(), |c| c.words.now()),
                _ => Vec::new(),
            };
            let over = s.alpha >= 1.0 && s.clip.is_none() && filled(p);
            canvas.fill(&budget, &(t * to.to_path(0.1)), Fill::NonZero, &ink);
            if over {
                canvas.words.cover(t.transform_rect_bbox(to), size);
            }
            let (kx, ky) = (to.width() / cut.width(), to.height() / cut.height());
            let t = t
                * Affine::translate((to.x0, to.y0))
                * Affine::scale_non_uniform(kx, ky)
                * Affine::translate((-cut.x0, -cut.y0));
            canvas.words.bring(words, cut, t, size);
        }
        st.canvases.put(target, canvas);
        Ok(())
    }
}

/// `ImageBitmap`.
pub mod image_bitmap {
    use super::*;

    fn size(cx: &Cx<'_, '_, '_>, this: Obj) -> R<(u32, u32)> {
        match cx.realm.st.borrow().slot(this.slab()?) {
            Some(Slot::ImageBitmap(Some(b))) => Ok(b.size()),
            Some(Slot::ImageBitmap(None)) => Ok((0, 0)),
            _ => Err(Error::Type("Illegal invocation".into())),
        }
    }

    pub fn get_width(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<u32> {
        Ok(size(cx, this)?.0)
    }

    pub fn get_height(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<u32> {
        Ok(size(cx, this)?.1)
    }

    /// Gives the pixels back; the object is left without size.
    pub fn close(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<()> {
        if let Some(Slot::ImageBitmap(b)) = cx.st().slot_mut(this.slab()?) {
            *b = None;
        }
        Ok(())
    }
}

/// `transferToImageBitmap`: the pixels change hands, and the canvas is blank again.
pub(super) fn transfer(cx: &mut Cx<'_, '_, '_>, t: Target) -> R<Obj> {
    let (w, h) = size(cx, t);
    let (taken, budget) = {
        let mut st = cx.st();
        let budget = st.canvases.budget.clone();
        let Some(c) = st.canvases.map.get_mut(&t) else {
            return Err(invalid(
                "Cannot transfer an ImageBitmap from an OffscreenCanvas with no context",
            ));
        };
        (c.bitmap.take(), budget)
    };
    let b = taken
        .or_else(|| Bitmap::new(&budget, w, h))
        .ok_or_else(|| {
            invalid("The canvas has no area, or the page's pictures hold too much memory.")
        })?;
    Ok(cx.alloc(Iface::ImageBitmap, Slot::ImageBitmap(Some(Rc::new(b)))))
}

/// The pixels of an `ImageBitmap` for a clone: width, height and premultiplied RGBA.
pub(crate) fn cloned(b: &Bitmap) -> (u32, u32, &[u8]) {
    let (w, h) = b.size();
    (w, h, b.data())
}

/// An `ImageBitmap` of cloned pixels.
pub(crate) fn from_clone(cx: &Cx<'_, '_, '_>, w: u32, h: u32, data: &[u8]) -> Option<Slot> {
    let b = Bitmap::new(&cx.st().canvases.budget, w, h)?.with_pixels(data)?;
    Some(Slot::ImageBitmap(Some(Rc::new(b))))
}

/// The pixels of an `ImageData` for a clone.
pub(crate) fn image_data_bytes(cx: &mut Cx<'_, '_, '_>, data: &Value) -> Option<Vec<u8>> {
    let (.., array) = image_data_of(cx, data).ok()?;
    let view = v8::Local::<v8::ArrayBufferView>::try_from(array).ok()?;
    let mut out = vec![0; view.byte_length()];
    view.copy_contents(&mut out);
    Some(out)
}

/// An `ImageData` of cloned pixels.
pub(crate) fn image_data_clone(
    cx: &mut Cx<'_, '_, '_>,
    w: u32,
    h: u32,
    data: &[u8],
) -> Option<Value> {
    let fits = image_data_len(w, h).is_ok_and(|n| n == data.len());
    fits.then(|| image_data_from(cx, w, h, data.to_vec()).ok())?
}

/// `createImageBitmap`: a canvas, an `ImageBitmap`, an `ImageData` or a blob with a picture,
/// or a part of one.
pub(crate) fn create_image_bitmap(
    cx: &mut Cx<'_, '_, '_>,
    image: &Value,
    part: Option<[i32; 4]>,
    options: &crate::generated::ImageBitmapOptions,
) -> R<Value> {
    let made = bitmap(cx, image, part, options).map(|b| {
        let o = cx.alloc(Iface::ImageBitmap, Slot::ImageBitmap(Some(Rc::new(b))));
        let o = cx.wrap(o);
        cx.keep(o.into())
    });
    promised(cx, made)
}

fn bitmap(
    cx: &mut Cx<'_, '_, '_>,
    image: &Value,
    part: Option<[i32; 4]>,
    options: &crate::generated::ImageBitmapOptions,
) -> R<Bitmap> {
    let full = || invalid("The page's pictures hold too much memory.");
    let v = cx.local(image);
    let budget = cx.st().canvases.budget.clone();
    let picture = if cv::unwrap_obj(cx, v, Iface::ImageData).is_ok() {
        let (w, h, array) = image_data_of(cx, image)?;
        let rgba = array_bytes(array, w, h)?;
        Rc::new(
            Bitmap::new(&budget, w, h)
                .ok_or_else(full)?
                .premultiplied(&rgba),
        )
    } else if let Ok(o) = cv::obj(cx, v, Iface::Blob) {
        let b = crate::dom::blobs::blob_of(cx, o)?;
        let (w, h, rgba) = pageon_layout::decode_image(&b.bytes)
            .map_err(|_| invalid("The source image could not be decoded."))?;
        Rc::new(
            Bitmap::new(&budget, w, h)
                .ok_or_else(full)?
                .with_pixels(&rgba)
                .ok_or_else(full)?,
        )
    } else {
        match source(cx, image)? {
            Source::Bitmap(b) => b,
            Source::Canvas(t) => {
                let (w, h) = size(cx, t);
                if w == 0 || h == 0 {
                    return Err(invalid("The source image width or height is 0."));
                }
                snapshot(cx, t).ok_or_else(full)?
            }
            Source::NotLoaded => {
                return Err(invalid(
                    "The provided element is an image that has not loaded.",
                ));
            }
        }
    };
    let (w, h) = picture.size();
    let from = match part {
        Some([_, _, w, h]) if w == 0 || h == 0 => {
            return Err(Error::Range(format!(
                "The crop rect {} is 0.",
                if w == 0 { "width" } else { "height" }
            )));
        }
        Some(p) => {
            let [x, y, w, h] = p.map(f64::from);
            rect(x, y, w, h)
        }
        None => KRect::new(0.0, 0.0, f64::from(w), f64::from(h)),
    };
    if options.resize_width == Some(0) || options.resize_height == Some(0) {
        return Err(invalid("The resize dimension is 0."));
    }
    // One given side keeps the proportions.
    let (fw, fh) = (from.width(), from.height());
    let (tw, th) = match (options.resize_width, options.resize_height) {
        (None, None) => (fw, fh),
        (Some(w), None) => (f64::from(w), (f64::from(w) * fh / fw).ceil()),
        (None, Some(h)) => ((f64::from(h) * fw / fh).ceil(), f64::from(h)),
        (Some(w), Some(h)) => (f64::from(w), f64::from(h)),
    };
    let mut out = Bitmap::new(&budget, tw as u32, th as u32).ok_or_else(full)?;
    let flip = if options.image_orientation == "flipY" {
        Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, th])
    } else {
        Affine::IDENTITY
    };
    let whole = KRect::new(0.0, 0.0, f64::from(w), f64::from(h));
    let cut = from.intersect(whole);
    if !cut.is_zero_area() {
        let (kx, ky) = (tw / fw, th / fh);
        let to = KRect::new(
            (cut.x0 - from.x0) * kx,
            (cut.y0 - from.y0) * ky,
            (cut.x1 - from.x0) * kx,
            (cut.y1 - from.y0) * ky,
        );
        let smooth = options.resize_quality != "pixelated";
        let ink = place(&picture, cut, to, flip, smooth, 1.0);
        raster::fill(&mut out, &(flip * to.to_path(0.1)), &ink, &budget);
    }
    Ok(out)
}

/// The bytes of an `ImageData`'s array.
fn array_bytes(array: v8::Local<'_, v8::Value>, w: u32, h: u32) -> R<Vec<u8>> {
    // A detached or resized buffer no longer holds the image.
    let detached = || invalid("The source data has been detached.");
    let view = v8::Local::<v8::ArrayBufferView>::try_from(array).map_err(|_| detached())?;
    if image_data_len(w, h).ok() != Some(view.byte_length()) {
        return Err(detached());
    }
    let mut out = vec![0u8; view.byte_length()];
    if view.copy_contents(&mut out) != out.len() {
        return Err(detached());
    }
    Ok(out)
}

// ---- ImageData ----------------------------------------------------------------------------

/// The longest side of an `ImageData`, in pixels.
const MAX_IMAGE_DATA_SIDE: u32 = 16_384;
/// The most pixel bytes (`width * height * 4`) an `ImageData` holds.
const MAX_IMAGE_DATA_BYTES: usize = 64 << 20;

/// The byte length of a `w`×`h` `ImageData`, checked before anything is allocated:
/// `IndexSizeError` without area, `RangeError` beyond the limit.
fn image_data_len(w: u32, h: u32) -> R<usize> {
    if w == 0 || h == 0 {
        return Err(Error::dom(
            "IndexSizeError",
            "The source width or height is zero.",
        ));
    }
    usize::try_from(w)
        .ok()
        .zip(usize::try_from(h).ok())
        .and_then(|(w, h)| w.checked_mul(h)?.checked_mul(4))
        .filter(|n| {
            w <= MAX_IMAGE_DATA_SIDE && h <= MAX_IMAGE_DATA_SIDE && *n <= MAX_IMAGE_DATA_BYTES
        })
        .ok_or_else(|| {
            Error::Range(format!(
                "An ImageData of {w}×{h} pixels is larger than the limit ({MAX_IMAGE_DATA_SIDE} pixels a side, {} MiB).",
                MAX_IMAGE_DATA_BYTES >> 20
            ))
        })
}

/// Where an `ImageData` wrapper keeps its `Uint8ClampedArray`.
fn pixels_key<'s>(cx: &Cx<'_, 's, '_>) -> v8::Local<'s, v8::Private> {
    let name = v8::String::new(cx.scope, "pageon.imageData");
    v8::Private::for_api(cx.scope, name)
}

/// An `ImageData` of `w`×`h` over `array` (a `Uint8ClampedArray` of `w * h * 4` bytes).
///
/// Unlike every other platform object, an `ImageData` is held by script alone: its wrapper
/// is not kept in the realm's slab and its array is a private property of the wrapper, so
/// both are collected with the last script reference. It is megabytes an object and pages
/// make one a frame (`getImageData` in an animation), which a realm cannot keep for its
/// life; and the isolate is a shared one, where V8 has no weak handles to keep it by. The
/// slab holds only the size, one entry for all objects of that size.
fn image_data(
    cx: &mut Cx<'_, '_, '_>,
    w: u32,
    h: u32,
    array: v8::Local<'_, v8::Value>,
) -> R<Value> {
    let size = cx.st().image_size(w, h);
    let o = cx.instance(Iface::ImageData, size, 0);
    let key = pixels_key(cx);
    o.set_private(cx.scope, key, array)
        .ok_or(Error::Terminated)?;
    Ok(cx.keep(o.into()))
}

/// An `ImageData` over `bytes` (`w * h * 4` of them), which become its array.
fn image_data_from(cx: &mut Cx<'_, '_, '_>, w: u32, h: u32, bytes: Vec<u8>) -> R<Value> {
    let len = bytes.len();
    let store = v8::ArrayBuffer::new_backing_store_from_vec(bytes).make_shared();
    let ab = v8::ArrayBuffer::with_backing_store(cx.scope, &store);
    let array = v8::Uint8ClampedArray::new(cx.scope, ab, 0, len).ok_or(Error::Terminated)?;
    image_data(cx, w, h, array.into())
}

/// A zeroed (transparent black) `ImageData`.
fn blank_image_data(cx: &mut Cx<'_, '_, '_>, w: u32, h: u32) -> R<Value> {
    let len = image_data_len(w, h)?;
    image_data_from(cx, w, h, vec![0; len])
}

/// An `ImageData`'s width, height and array.
fn image_data_of<'s>(
    cx: &mut Cx<'_, 's, '_>,
    this: &Value,
) -> R<(u32, u32, v8::Local<'s, v8::Value>)> {
    let illegal = || Error::Type("Illegal invocation".into());
    let local = cx.local(this);
    let size = cv::unwrap_obj(cx, local, Iface::ImageData)?;
    let Slot::ImageData(w, h) = crate::dom::collections::slot(cx, size)? else {
        return Err(illegal());
    };
    let key = pixels_key(cx);
    let array = v8::Local::<v8::Object>::try_from(local)
        .ok()
        .and_then(|o| o.get_private(cx.scope, key))
        .filter(|a| a.is_array_buffer_view())
        .ok_or_else(illegal)?;
    Ok((w, h, array))
}

/// Whether the canvas has pixels: with a zero `width` or `height` it has none (the bitmap
/// kept for it is a placeholder).
fn has_area(cx: &Cx<'_, '_, '_>, this: Obj) -> R<bool> {
    let (w, h) = size(cx, target(cx, this)?);
    Ok(w > 0 && h > 0)
}

/// `CanvasImageData`: pixels read and written as straight RGBA; the bitmap is premultiplied.
pub mod canvas_image_data {
    use super::*;
    use crate::generated::ImageDataSettings;

    pub fn create_image_data(
        cx: &mut Cx<'_, '_, '_>,
        _this: Obj,
        sw: i32,
        sh: i32,
        _settings: ImageDataSettings,
    ) -> R<Value> {
        blank_image_data(cx, sw.unsigned_abs(), sh.unsigned_abs())
    }

    /// `createImageData(imageData)`: a blank one of the same size.
    pub fn create_image_data_image_data(
        cx: &mut Cx<'_, '_, '_>,
        _this: Obj,
        image_data: Value,
    ) -> R<Value> {
        let (w, h, _) = image_data_of(cx, &image_data)?;
        blank_image_data(cx, w, h)
    }

    pub fn get_image_data(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        sx: i32,
        sy: i32,
        sw: i32,
        sh: i32,
        _settings: ImageDataSettings,
    ) -> R<Value> {
        let (w, h) = (sw.unsigned_abs(), sh.unsigned_abs());
        let len = image_data_len(w, h)?;
        // A negative size extends the rectangle the other way.
        let x0 = i64::from(sx) + i64::from(sw.min(0));
        let y0 = i64::from(sy) + i64::from(sh.min(0));
        let mut out = vec![0u8; len];
        if !has_area(cx, this)? {
            return image_data_from(cx, w, h, out);
        }
        with(cx, this, |c| {
            let Some(p) = &c.bitmap else { return };
            let (cw, ch) = (i64::from(p.size().0), i64::from(p.size().1));
            let src = p.data();
            // The part of the rectangle on the canvas, in canvas coordinates; the rest
            // stays transparent black.
            let (left, right) = (x0.max(0), (x0 + i64::from(w)).min(cw));
            let (top, bottom) = (y0.max(0), (y0 + i64::from(h)).min(ch));
            if left >= right || top >= bottom {
                return;
            }
            let n = ((right - left) * 4) as usize;
            for y in top..bottom {
                let s = ((y * cw + left) * 4) as usize;
                let d = (((y - y0) * i64::from(w) + (left - x0)) * 4) as usize;
                let (Some(from), Some(to)) = (src.get(s..s + n), out.get_mut(d..d + n)) else {
                    return;
                };
                for (f, t) in from
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(to.as_chunks_mut::<4>().0)
                {
                    let a = u32::from(f[3]);
                    if a == 255 {
                        t.copy_from_slice(f);
                    } else if a != 0 {
                        let un = |v: u8| ((u32::from(v) * 255 + a / 2) / a).min(255) as u8;
                        t.copy_from_slice(&[un(f[0]), un(f[1]), un(f[2]), f[3]]);
                    }
                }
            }
        })?;
        image_data_from(cx, w, h, out)
    }

    /// `putImageData`: replaces pixels, whatever the transform, alpha and compositing; the
    /// dirty rectangle (all of the image when absent) limits what is written.
    #[allow(clippy::too_many_arguments)]
    pub fn put_image_data(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        image_data: Value,
        dx: i32,
        dy: i32,
        dirty_x: Option<i32>,
        dirty_y: Option<i32>,
        dirty_width: Option<i32>,
        dirty_height: Option<i32>,
    ) -> R<()> {
        let (w, h, array) = image_data_of(cx, &image_data)?;
        let (iw, ih) = (i64::from(w), i64::from(h));
        let (mut x, mut y, mut dw, mut dh) = match (dirty_x, dirty_y, dirty_width, dirty_height) {
            (None, None, None, None) => (0, 0, iw, ih),
            (Some(x), Some(y), Some(w), Some(h)) => {
                (i64::from(x), i64::from(y), i64::from(w), i64::from(h))
            }
            _ => {
                return Err(Error::Type(
                    "Failed to execute 'putImageData' on 'CanvasRenderingContext2D': Valid arities are: [3, 7].".into(),
                ));
            }
        };
        let src = array_bytes(array, w, h)?;
        if dw < 0 {
            x += dw;
            dw = -dw;
        }
        if dh < 0 {
            y += dh;
            dh = -dh;
        }
        if x < 0 {
            dw += x;
            x = 0;
        }
        if y < 0 {
            dh += y;
            y = 0;
        }
        dw = dw.min(iw - x);
        dh = dh.min(ih - y);
        if dw <= 0 || dh <= 0 || !has_area(cx, this)? {
            return Ok(());
        }
        let budget = cx.st().canvases.budget.clone();
        with(cx, this, |c| {
            let Some(p) = c.bitmap(&budget) else { return };
            let size = p.size();
            let (cw, ch) = (i64::from(size.0), i64::from(size.1));
            let dst = p.pixels_mut().data_as_u8_slice_mut();
            // The dirty rectangle's part on the canvas, in image coordinates.
            let (dx, dy) = (i64::from(dx), i64::from(dy));
            let (left, right) = (x.max(-dx), (x + dw).min(cw - dx));
            let (top, bottom) = (y.max(-dy), (y + dh).min(ch - dy));
            if left >= right || top >= bottom {
                return;
            }
            let at = |x: i64, y: i64| ((x + dx) as f64, (y + dy) as f64);
            let over = KRect::from_points(at(left, top), at(right, bottom));
            let n = ((right - left) * 4) as usize;
            for row in top..bottom {
                let s = ((row * iw + left) * 4) as usize;
                let d = (((row + dy) * cw + left + dx) * 4) as usize;
                let (Some(from), Some(to)) = (src.get(s..s + n), dst.get_mut(d..d + n)) else {
                    return;
                };
                for (f, t) in from
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(to.as_chunks_mut::<4>().0)
                {
                    *t = premultiply(*f);
                }
            }
            c.words.cover(over, size);
        })
    }
}

/// `ImageData`.
pub mod image_data {
    use super::*;
    use crate::generated::ImageDataSettings;

    pub fn constructor(
        cx: &mut Cx<'_, '_, '_>,
        sw: u32,
        sh: u32,
        _settings: ImageDataSettings,
    ) -> R<Value> {
        blank_image_data(cx, sw, sh)
    }

    /// `new ImageData(data, sw[, sh])`: the object keeps that very array.
    pub fn constructor_data_sw_sh_settings(
        cx: &mut Cx<'_, '_, '_>,
        data: Value,
        sw: u32,
        sh: Option<u32>,
        _settings: ImageDataSettings,
    ) -> R<Value> {
        let local = cx.local(&data);
        let Ok(array) = v8::Local::<v8::Uint8ClampedArray>::try_from(local) else {
            return Err(Error::Type(
                "Failed to construct 'ImageData': parameter 1 is not of type 'Uint8ClampedArray'."
                    .into(),
            ));
        };
        let len = array.byte_length();
        if len == 0 || len % 4 != 0 {
            return Err(Error::dom(
                "InvalidStateError",
                "The input data length is not a non-zero multiple of 4.",
            ));
        }
        let pixels = len / 4;
        let width = usize::try_from(sw).unwrap_or(usize::MAX);
        if width == 0 {
            return Err(Error::dom("IndexSizeError", "The source width is zero."));
        }
        if pixels % width != 0 {
            return Err(Error::dom(
                "IndexSizeError",
                "The input data length is not a multiple of (4 * width).",
            ));
        }
        let height = u32::try_from(pixels / width).unwrap_or(u32::MAX);
        if sh.is_some_and(|sh| sh != height) {
            return Err(Error::dom(
                "IndexSizeError",
                "The input data length is not equal to (4 * width * height).",
            ));
        }
        image_data_len(sw, height)?;
        image_data(cx, sw, height, local)
    }

    pub fn get_width(cx: &mut Cx<'_, '_, '_>, this: Value) -> R<u32> {
        Ok(image_data_of(cx, &this)?.0)
    }

    pub fn get_height(cx: &mut Cx<'_, '_, '_>, this: Value) -> R<u32> {
        Ok(image_data_of(cx, &this)?.1)
    }

    /// The same array on every read.
    pub fn get_data(cx: &mut Cx<'_, '_, '_>, this: Value) -> R<Value> {
        let array = image_data_of(cx, &this)?.2;
        Ok(cx.keep(array))
    }

    pub fn get_color_space(_cx: &mut Cx<'_, '_, '_>, _this: Value) -> R<String> {
        Ok("srgb".into())
    }
}
