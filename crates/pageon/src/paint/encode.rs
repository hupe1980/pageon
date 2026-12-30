//! Encoding (PNG, JPEG), image token costs and `data:` URLs.

use image::ImageEncoder as _;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use pageon_layout::Pixmap;

use super::Format;

/// PNG preserves RGBA. Painted pages are opaque, so JPEG uses RGB.
pub(crate) fn encode(px: &Pixmap, format: Format) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    match format {
        Format::Png => {
            // On tall pages, predict from the pixel to the left instead of
            // evaluating every filter on thousands of rows.
            let filter = if px.height > 4096 {
                FilterType::Sub
            } else {
                FilterType::Adaptive
            };
            PngEncoder::new_with_quality(&mut out, CompressionType::Fast, filter).write_image(
                &px.data,
                px.width,
                px.height,
                image::ExtendedColorType::Rgba8,
            )
        }
        Format::Jpeg { quality } => {
            let rgb: Vec<u8> = px
                .data
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|p| [p[0], p[1], p[2]])
                .collect();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality.clamp(1, 100))
                .write_image(&rgb, px.width, px.height, image::ExtendedColorType::Rgb8)
        }
    }
    .map_err(|e| e.to_string())?;
    Ok(out)
}

/// The cost of an image in `o200k` models (OpenAI's published rule for GPT-5.4 and later): fit
/// within 2048×2048, then 1.2 tokens per patch of 32 px, for at most 2,500 patches.
pub fn image_tokens(width: u32, height: u32) -> usize {
    let (w, h) = (f64::from(width.max(1)), f64::from(height.max(1)));
    let fit = (2048.0 / w.max(h)).min(1.0);
    let patches = (w * fit / 32.0).ceil() * (h * fit / 32.0).ceil();
    (patches.min(2500.0) * 1.2).ceil() as usize
}

/// Longest side of a picture that every current vision model takes as it is.
const FIT_SIDE: f32 = 1568.0;
/// Most patches of 28 px that every current vision model takes as they are.
const FIT_PATCHES: f32 = 1568.0;
/// Smallest scale of a picture.
pub(super) const MIN_SCALE: f32 = 0.25;
/// A part of a page is enlarged until its long side has this many pixels.
const PART_SIDE: f32 = 640.0;

fn fits(width: f32, height: f32, scale: f32) -> bool {
    let (w, h) = ((width * scale).round(), (height * scale).round());
    w.max(h) <= FIT_SIDE && (w / 28.0).ceil() * (h / 28.0).ceil() <= FIT_PATCHES
}

/// The scale, and the height shown, at which `width`×`height` CSS px reach a model as they were
/// painted. A vendor makes larger pictures smaller without a word, and every point of them then
/// means another place. `part` is a part of a page, which is enlarged when it is small.
pub(super) fn fit(width: f32, height: f32, part: bool) -> (f32, f32) {
    let mut scale = if part {
        (PART_SIDE / width.max(height)).clamp(1.0, 2.0)
    } else {
        1.0
    };
    while scale > MIN_SCALE && !fits(width, height, scale) {
        scale = (scale - 0.01).max(MIN_SCALE);
    }
    let mut shown = height;
    while shown > 28.0 && !fits(width, shown, scale) {
        shown = (shown - 28.0).max(28.0);
    }
    (scale, shown)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn o200k_costs() {
        assert_eq!(image_tokens(1024, 1024), 1229);
        assert_eq!(image_tokens(1280, 720), 1104);
        assert_eq!(image_tokens(427, 240), 135);
        assert_eq!(image_tokens(8000, 8000), 3000);
    }
}
