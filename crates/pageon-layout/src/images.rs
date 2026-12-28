//! Images on demand: a layout built with [`Images`] records the image URLs the
//! document asks for (`<img>`, CSS backgrounds) and applies the ones already decoded. Decoding
//! happens here, in whatever process lays out (the caged content process), never in the
//! broker. SVG images stay shapes, with the bundled fonts only (never host fonts).

use std::collections::HashMap;
use std::io::Cursor;
use std::sync::Arc;

use peniko::{Blob, ImageAlphaType, ImageData, ImageFormat};

/// Largest image side accepted, in pixels.
pub const MAX_SIDE: u32 = 16_384;
/// Largest decoded image accepted, in bytes (RGBA).
pub const MAX_BYTES: u64 = 64 << 20;

/// One decoded image, or why it could not be used.
#[derive(Clone)]
pub(crate) enum Decoded {
    Raster(ImageData),
    /// An SVG and its natural size.
    Svg {
        tree: Arc<usvg::Tree>,
        width: u32,
        height: u32,
    },
    Failed(String),
}

impl Decoded {
    /// The natural size in pixels; none when it failed.
    pub(crate) fn size(&self) -> (u32, u32) {
        match self {
            Self::Raster(i) => (i.width, i.height),
            Self::Svg { width, height, .. } => (*width, *height),
            Self::Failed(_) => (0, 0),
        }
    }
}

/// RGBA pixels as a picture to paint.
pub(crate) fn pixels(
    width: u32,
    height: u32,
    rgba: Vec<u8>,
    alpha_type: ImageAlphaType,
) -> ImageData {
    ImageData {
        data: Blob::new(Arc::new(rgba)),
        format: ImageFormat::Rgba8,
        alpha_type,
        width,
        height,
    }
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
            Decoded::Failed(why) => Err(why.clone()),
            d => Ok(d.size()),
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
            _ => None,
        }
    }

    pub(crate) fn get(&self, url: &str) -> Option<&Decoded> {
        self.map.get(url)
    }
}

/// Decodes a picture (PNG, JPEG, GIF's first frame, WebP, JPEG XL or SVG at its natural size)
/// within the same limits: width, height and premultiplied RGBA.
pub fn decode_image(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    let decoded = decode(bytes);
    let (width, height) = decoded.size();
    match decoded {
        Decoded::Raster(image) => {
            let mut rgba = image.data.data().to_vec();
            for p in rgba.as_chunks_mut::<4>().0 {
                let a = u32::from(p[3]);
                if a != 255 {
                    for c in &mut p[..3] {
                        *c = ((u32::from(*c) * a + 127) / 255) as u8;
                    }
                }
            }
            Ok((width, height, rgba))
        }
        Decoded::Svg { tree, .. } => {
            if width > MAX_SIDE
                || height > MAX_SIDE
                || u64::from(width) * u64::from(height) * 4 > MAX_BYTES
            {
                return Err(format!("SVG too large ({width}×{height})"));
            }
            let rgba = crate::svg::raster(&tree, width, height)
                .ok_or_else(|| "SVG that cannot be drawn".to_string())?;
            Ok((width, height, rgba))
        }
        Decoded::Failed(why) => Err(why),
    }
}

/// Whether the bytes begin like a picture [`decode_image`] reads. Decodes nothing.
pub fn is_image(bytes: &[u8]) -> bool {
    is_jxl(bytes) || image::guess_format(bytes).is_ok() || looks_like_svg(bytes)
}

/// The natural size of a picture, from its header.
pub fn image_size(bytes: &[u8]) -> Option<(u32, u32)> {
    use image::ImageDecoder as _;
    if is_jxl(bytes) {
        return jxl_decoder(bytes).ok().map(|d| d.dimensions());
    }
    let reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    if reader.format().is_none() && looks_like_svg(bytes) {
        // Parsing draws nothing.
        return Some(decode(bytes).size()).filter(|&(w, h)| w > 0 && h > 0);
    }
    reader.into_dimensions().ok()
}

pub(crate) fn decode(bytes: &[u8]) -> Decoded {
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
        let rgba = img.into_rgba8().into_raw();
        let alpha = ImageAlphaType::Alpha;
        Ok(Decoded::Raster(pixels(width, height, rgba, alpha)))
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

type JxlDecoder<'a> = jxl_oxide::integration::JxlDecoder<Cursor<&'a [u8]>>;

/// Reads the header of a JPEG XL image, to decode on this thread.
fn jxl_decoder(bytes: &[u8]) -> Result<JxlDecoder<'_>, String> {
    JxlDecoder::with_thread_pool(Cursor::new(bytes), jxl_oxide::JxlThreadPool::none())
        .map_err(|e| e.to_string())
}

/// Decodes JPEG XL, refusing images over the raster limits before decoding.
fn jxl(bytes: &[u8]) -> Result<Decoded, String> {
    use image::ImageDecoder as _;
    let d = jxl_decoder(bytes)?;
    let (width, height) = d.dimensions();
    if width > MAX_SIDE || height > MAX_SIDE || u64::from(width) * u64::from(height) * 4 > MAX_BYTES
    {
        return Err(format!("JPEG XL image too large ({width}×{height})"));
    }
    let img = image::DynamicImage::from_decoder(d).map_err(|e| e.to_string())?;
    let rgba = img.into_rgba8().into_raw();
    let alpha = ImageAlphaType::Alpha;
    Ok(Decoded::Raster(pixels(width, height, rgba, alpha)))
}

fn looks_like_svg(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(1024)];
    String::from_utf8_lossy(head).contains("<svg")
}

fn svg_options() -> &'static usvg::Options {
    static OPTIONS: std::sync::OnceLock<usvg::Options> = std::sync::OnceLock::new();
    OPTIONS.get_or_init(|| usvg::Options {
        font_family: "Liberation Serif".into(),
        ..usvg::Options::default()
    })
}

/// The bundled fonts, loaded when SVG text first needs one.
fn svg_fonts() -> &'static usvg::FontdbResolver {
    static FONTS: std::sync::OnceLock<usvg::FontdbResolver> = std::sync::OnceLock::new();
    FONTS.get_or_init(|| {
        usvg::FontdbResolver::new(|| {
            let mut db = usvg::fontdb::Database::new();
            for bytes in crate::fonts::svg_fonts() {
                db.load_font_source(usvg::fontdb::Source::Binary(Arc::new(bytes)));
            }
            db.set_sans_serif_family("Liberation Sans");
            db.set_serif_family("Liberation Serif");
            db.set_monospace_family("Liberation Mono");
            db
        })
    })
}

/// Why an SVG is not drawn.
#[derive(Debug)]
pub(crate) enum SvgError {
    /// It has no size: there is nothing to draw.
    Empty,
    Bad(String),
}

impl From<usvg::Error> for SvgError {
    fn from(e: usvg::Error) -> Self {
        match e {
            usvg::Error::InvalidSize => Self::Empty,
            e => Self::Bad(e.to_string()),
        }
    }
}

/// Parses SVG markup with the bundled fonts.
pub(crate) fn parse_svg(bytes: &[u8]) -> Result<usvg::Tree, SvgError> {
    let default = usvg::ImageHrefResolver::default_data_resolver();
    let resolvers = usvg::Resolvers {
        // Nested `<image href>`s resolve `data:` URLs only, never paths: an image from the web
        // must not read local files.
        image_href: usvg::ImageHrefResolver {
            resolve_string: Box::new(|_, _, _| None),
            resolve_data: Box::new(move |mime, data, options, resolvers| {
                let fine = !looks_like_svg(&data) || bounded(&data).is_ok_and(|(_, fine)| fine);
                fine.then(|| default(mime, data, options, resolvers))?
            }),
        },
        font: svg_fonts(),
    };
    let (doc, true) = bounded(bytes)? else {
        return Err(SvgError::Bad("SVG that never ends".into()));
    };
    // It panics for some strokes with the largest numbers.
    let parse = || usvg::Tree::from_xmltree(&doc, svg_options(), &resolvers);
    let tree = std::panic::catch_unwind(std::panic::AssertUnwindSafe(parse))
        .map_err(|_| SvgError::Bad("SVG that cannot be measured".into()))?;
    Ok(tree?)
}

/// The SVG as XML, and whether it can be parsed further.
fn bounded(bytes: &[u8]) -> Result<(usvg::roxmltree::Document<'_>, bool), usvg::Error> {
    let text = std::str::from_utf8(bytes).map_err(|_| usvg::Error::NotAnUtf8Str)?;
    let options = usvg::roxmltree::ParsingOptions {
        allow_dtd: true,
        ..Default::default()
    };
    let doc = usvg::roxmltree::Document::parse_with_options(text, options)
        .map_err(usvg::Error::ParsingFailed)?;
    let fine = crate::svg_size::is_bounded(&doc);
    Ok((doc, fine))
}

/// An SVG and its natural size (300×150 for one that is less than a pixel).
fn svg(bytes: &[u8]) -> Result<Decoded, String> {
    let tree = parse_svg(bytes).map_err(|e| match e {
        SvgError::Empty => "SVG without a size".into(),
        SvgError::Bad(why) => why,
    })?;
    let size = tree.size();
    let (w, h) = (size.width().ceil() as u32, size.height().ceil() as u32);
    let (width, height) = if w == 0 || h == 0 { (300, 150) } else { (w, h) };
    Ok(Decoded::Svg {
        tree: Arc::new(tree),
        width,
        height,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A header that says 60,000 × 60,000 pixels, and nearly no data.
    #[test]
    fn a_size_is_read_without_the_pixels() {
        const BOMB: &[u8] = &[
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0xea, 0x60, 0x00, 0x00, 0xea, 0x60, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x80, 0xd2, 0x75, 0x42, 0x00, 0x00, 0x00, 0x08, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9c, 0x03, 0x00, 0x00, 0x00, 0x00, 0x01, 0x48, 0x06, 0x89, 0xd2,
        ];
        assert!(is_image(BOMB));
        assert_eq!(image_size(BOMB), Some((60_000, 60_000)));
        assert!(decode_image(BOMB).is_err());
        assert_eq!(image_size(b"no picture"), None);
        assert!(!is_image(b"no picture"));
    }
}
