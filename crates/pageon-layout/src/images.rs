//! Images on demand: a layout built with [`Images`] records the image URLs the
//! document asks for (`<img>`, CSS backgrounds) and applies the ones already decoded. Decoding
//! happens here, in whatever process lays out (the caged content process), never in the
//! broker. SVG images are rasterized with the bundled fonts only (never host fonts).

use std::collections::HashMap;
use std::io::Cursor;
use std::sync::Arc;

/// Largest image side accepted, in pixels.
pub const MAX_SIDE: u32 = 16_384;
/// Largest decoded image accepted, in bytes (RGBA).
pub const MAX_BYTES: u64 = 64 << 20;

/// One decoded image (straight RGBA8), or why it could not be used.
#[derive(Clone)]
pub(crate) enum Decoded {
    Raster {
        width: u32,
        height: u32,
        rgba: Arc<Vec<u8>>,
    },
    Failed(String),
}

/// Decoded images by absolute URL, kept per tab and handed to every later layout. Cloning
/// is cheap (the map is shared until the next insert).
#[derive(Clone, Default)]
pub struct Images {
    map: std::sync::Arc<HashMap<String, Decoded>>,
    /// Counts inserts: a layout that saw another generation looks at every image again.
    generation: u64,
}

impl std::fmt::Debug for Images {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Images")
            .field("count", &self.map.len())
            .finish_non_exhaustive()
    }
}

impl Images {
    /// No images.
    pub fn new() -> Self {
        Self::default()
    }

    /// Decodes `bytes` (PNG, JPEG, GIF's first frame, WebP or SVG) for `url`. Returns the
    /// natural size, or why it failed; a failure is remembered so the URL is not fetched again.
    pub fn insert(&mut self, url: &str, bytes: &[u8]) -> Result<(u32, u32), String> {
        let decoded = decode(bytes);
        let out = match &decoded {
            Decoded::Raster { width, height, .. } => Ok((*width, *height)),
            Decoded::Failed(why) => Err(why.clone()),
        };
        std::sync::Arc::make_mut(&mut self.map).insert(url.to_string(), decoded);
        self.generation += 1;
        out
    }

    /// Remembers that `url` could not be loaded.
    pub fn fail(&mut self, url: &str, why: &str) {
        std::sync::Arc::make_mut(&mut self.map)
            .insert(url.to_string(), Decoded::Failed(why.to_string()));
        self.generation += 1;
    }

    /// Whether `url` has been loaded or has failed.
    pub fn contains(&self, url: &str) -> bool {
        self.map.contains_key(url)
    }

    /// Changes with every insert.
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    /// Number of URLs known (loaded or failed).
    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// Whether no URL is known.
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Why `url` failed, if it did.
    pub fn failure(&self, url: &str) -> Option<&str> {
        match self.map.get(url)? {
            Decoded::Failed(why) => Some(why),
            Decoded::Raster { .. } => None,
        }
    }

    pub(crate) fn get(&self, url: &str) -> Option<&Decoded> {
        self.map.get(url)
    }
}

/// Decodes a picture (PNG, JPEG, GIF's first frame, WebP, JPEG XL or SVG) within the same limits:
/// width, height and straight RGBA.
pub fn decode_image(bytes: &[u8]) -> Result<(u32, u32, Arc<Vec<u8>>), String> {
    match decode(bytes) {
        Decoded::Raster {
            width,
            height,
            rgba,
        } => Ok((width, height, rgba)),
        Decoded::Failed(why) => Err(why),
    }
}

fn decode(bytes: &[u8]) -> Decoded {
    let raster = || -> Result<Decoded, String> {
        if is_jxl(bytes) {
            return jxl(bytes);
        }
        let mut reader = image::ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .map_err(|e| e.to_string())?;
        if reader.format().is_none() {
            return Err("unknown image format".into());
        }
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(MAX_SIDE);
        limits.max_image_height = Some(MAX_SIDE);
        limits.max_alloc = Some(MAX_BYTES);
        reader.limits(limits);
        let img = reader.decode().map_err(|e| e.to_string())?;
        let (width, height) = (img.width(), img.height());
        Ok(Decoded::Raster {
            width,
            height,
            rgba: Arc::new(img.into_rgba8().into_raw()),
        })
    };
    match raster() {
        Ok(d) => d,
        Err(_) if looks_like_svg(bytes) => svg(bytes).unwrap_or_else(Decoded::Failed),
        Err(why) => Decoded::Failed(why),
    }
}

/// A JPEG XL codestream or container.
fn is_jxl(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xff, 0x0a]) || bytes.starts_with(b"\0\0\0\x0cJXL \r\n\x87\n")
}

/// Decodes JPEG XL on this thread, refusing images over the raster limits before decoding.
fn jxl(bytes: &[u8]) -> Result<Decoded, String> {
    use image::ImageDecoder as _;
    let d = jxl_oxide::integration::JxlDecoder::with_thread_pool(
        Cursor::new(bytes),
        jxl_oxide::JxlThreadPool::none(),
    )
    .map_err(|e| e.to_string())?;
    let (width, height) = d.dimensions();
    if width > MAX_SIDE || height > MAX_SIDE || u64::from(width) * u64::from(height) * 4 > MAX_BYTES
    {
        return Err(format!("JPEG XL image too large ({width}×{height})"));
    }
    let img = image::DynamicImage::from_decoder(d).map_err(|e| e.to_string())?;
    Ok(Decoded::Raster {
        width,
        height,
        rgba: Arc::new(img.into_rgba8().into_raw()),
    })
}

fn looks_like_svg(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(1024)];
    String::from_utf8_lossy(head).contains("<svg")
}

fn svg_options() -> &'static resvg::usvg::Options {
    static OPTIONS: std::sync::OnceLock<resvg::usvg::Options> = std::sync::OnceLock::new();
    OPTIONS.get_or_init(|| resvg::usvg::Options {
        font_family: "Liberation Serif".into(),
        ..resvg::usvg::Options::default()
    })
}

/// The bundled fonts, loaded when SVG text first needs one.
fn svg_fonts() -> &'static resvg::usvg::FontdbResolver {
    static FONTS: std::sync::OnceLock<resvg::usvg::FontdbResolver> = std::sync::OnceLock::new();
    FONTS.get_or_init(|| {
        resvg::usvg::FontdbResolver::new(|| {
            let mut db = resvg::usvg::fontdb::Database::new();
            for bytes in crate::fonts::svg_fonts() {
                db.load_font_source(resvg::usvg::fontdb::Source::Binary(Arc::new(bytes)));
            }
            db.set_sans_serif_family("Liberation Sans");
            db.set_serif_family("Liberation Serif");
            db.set_monospace_family("Liberation Mono");
            db
        })
    })
}

/// Parses SVG markup with the bundled fonts.
pub(crate) fn parse_svg(bytes: &[u8]) -> Result<resvg::usvg::Tree, String> {
    let resolvers = resvg::usvg::Resolvers {
        // Nested `<image href>`s resolve `data:` URLs only, never paths: an image from the web
        // must not read local files.
        image_href: resvg::usvg::ImageHrefResolver {
            resolve_string: Box::new(|_, _, _| None),
            ..resvg::usvg::ImageHrefResolver::default()
        },
        font: svg_fonts(),
    };
    resvg::usvg::Tree::from_data(bytes, svg_options(), &resolvers).map_err(|e| e.to_string())
}

/// Straight RGBA from premultiplied.
pub(crate) fn straight(width: u32, height: u32, rgba: &[u8]) -> Decoded {
    let mut rgba = rgba.to_vec();
    for p in rgba.as_chunks_mut::<4>().0 {
        let a = u32::from(p[3]);
        if a != 0 && a != 255 {
            for c in &mut p[..3] {
                *c = ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    Decoded::Raster {
        width,
        height,
        rgba: Arc::new(rgba),
    }
}

/// Draws an SVG on `width`×`height` pixels; `None` when the rasterizer fails on it (it panics
/// on some shapes far outside the picture), so the rest of the page is still painted.
pub(crate) fn draw_svg(
    tree: &resvg::usvg::Tree,
    t: resvg::tiny_skia::Transform,
    width: u32,
    height: u32,
) -> Option<Decoded> {
    let mut pixmap = resvg::tiny_skia::Pixmap::new(width, height)?;
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        resvg::render(tree, t, &mut pixmap.as_mut());
    }))
    .ok()?;
    Some(straight(width, height, pixmap.data()))
}

/// Rasterizes an SVG at its natural size (default 300×150, as an `<img>` without sizes).
fn svg(bytes: &[u8]) -> Result<Decoded, String> {
    let tree = parse_svg(bytes)?;
    let size = tree.size();
    let (w, h) = (size.width().ceil() as u32, size.height().ceil() as u32);
    let (w, h) = if w == 0 || h == 0 { (300, 150) } else { (w, h) };
    if w > MAX_SIDE || h > MAX_SIDE || u64::from(w) * u64::from(h) * 4 > MAX_BYTES {
        return Err(format!("SVG too large ({w}×{h})"));
    }
    let t = resvg::tiny_skia::Transform::from_scale(
        w as f32 / size.width().max(1.0),
        h as f32 / size.height().max(1.0),
    );
    draw_svg(&tree, t, w, h).ok_or_else(|| "SVG that cannot be drawn".into())
}
