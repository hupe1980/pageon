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

/// The cost of an image in `o200k` models (OpenAI's published high-detail rule): fit within
/// 2048×2048, then scale down so the shorter side is at most 768 px; 85 tokens plus 170 per
/// 512 px tile.
pub fn image_tokens(width: u32, height: u32) -> usize {
    let (mut w, mut h) = (f64::from(width.max(1)), f64::from(height.max(1)));
    let fit = (2048.0 / w.max(h)).min(1.0);
    w *= fit;
    h *= fit;
    let short = (768.0 / w.min(h)).min(1.0);
    w *= short;
    h *= short;
    let tiles = (w / 512.0).ceil() * (h / 512.0).ceil();
    85 + 170 * tiles as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn o200k_costs() {
        assert_eq!(image_tokens(1024, 1024), 765); // OpenAI's documented example
        assert_eq!(image_tokens(2048, 4096), 1105); // ditto
        assert_eq!(image_tokens(1280, 720), 1105);
        assert_eq!(image_tokens(512, 512), 255);
    }
}
