//! Bundled fonts only. Liberation supplies the common web families. Script
//! fallback and emoji use the same fixed faces across layout and canvas.

use std::sync::{Arc, OnceLock};

use parley::FontContext;
use parley::fontique::{
    Blob, Collection, CollectionOptions, FamilyId, FontInfoOverride, GenericFamily, Script,
};

macro_rules! font {
    ($file:literal) => {
        (
            $file,
            include_bytes!(concat!("../fonts/", $file)).as_slice(),
        )
    };
}

const LIBERATION: [(&str, &[u8]); 12] = [
    font!("LiberationSans-Regular.ttf"),
    font!("LiberationSans-Bold.ttf"),
    font!("LiberationSans-Italic.ttf"),
    font!("LiberationSans-BoldItalic.ttf"),
    font!("LiberationSerif-Regular.ttf"),
    font!("LiberationSerif-Bold.ttf"),
    font!("LiberationSerif-Italic.ttf"),
    font!("LiberationSerif-BoldItalic.ttf"),
    font!("LiberationMono-Regular.ttf"),
    font!("LiberationMono-Bold.ttf"),
    font!("LiberationMono-Italic.ttf"),
    font!("LiberationMono-BoldItalic.ttf"),
];

/// Web family names served by each Liberation family.
fn aliases(family: &str) -> &'static [&'static str] {
    match family {
        "LiberationSans" => &["Arial", "Helvetica", "Helvetica Neue", "Liberation Sans"],
        "LiberationSerif" => &["Times New Roman", "Times", "Liberation Serif"],
        _ => &["Courier New", "Courier", "Liberation Mono"],
    }
}

/// The list-marker font (family `Bullet`): bullet glyphs (disc, circle, square, disclosure
/// triangles) at the metrics list markers are laid out with.
const BULLET: &[u8] = include_bytes!("../fonts/moz-bullet-font.otf");

const ARABIC: &[u8] = include_bytes!("../fonts/IBMPlexSansArabic-Regular.ttf");
const JAPANESE: &[u8] = include_bytes!("../fonts/MPLUS1p-Regular.ttf");
const EMOJI: &[u8] = include_bytes!("../fonts/NotoEmoji[wght].ttf");

pub(crate) fn svg_fonts() -> impl Iterator<Item = &'static [u8]> {
    LIBERATION
        .into_iter()
        .map(|(_, bytes)| bytes)
        .chain([ARABIC, JAPANESE, EMOJI])
}

/// Reuse the registered collection. Each caller gets its own query and source cache.
pub(crate) fn context() -> FontContext {
    static FONTS: OnceLock<Collection> = OnceLock::new();
    FontContext {
        collection: FONTS.get_or_init(collection).clone(),
        source_cache: Default::default(),
    }
}

fn blob(bytes: &'static [u8]) -> Blob<u8> {
    Blob::new(Arc::new(bytes))
}

fn collection() -> Collection {
    let mut collection = Collection::new(CollectionOptions {
        system_fonts: false,
        ..Default::default()
    });
    let mut families: Vec<(&str, FamilyId)> = Vec::new();
    for (name, bytes) in LIBERATION {
        let blob = blob(bytes);
        let family = name.split('-').next().unwrap_or_default();
        for (id, _) in collection.register_fonts(blob.clone(), None) {
            if !families.iter().any(|(f, _)| *f == family) {
                families.push((family, id));
            }
        }
        for alias in aliases(family) {
            collection.register_fonts(
                blob.clone(),
                Some(FontInfoOverride {
                    family_name: Some(alias),
                    ..FontInfoOverride::default()
                }),
            );
        }
    }
    collection.register_fonts(blob(BULLET), None);
    let id = |f: &str| families.iter().find(|(n, _)| *n == f).map(|(_, id)| *id);
    let (sans, serif, mono) = (
        id("LiberationSans"),
        id("LiberationSerif"),
        id("LiberationMono"),
    );
    for (generic, family) in [
        (GenericFamily::SansSerif, sans),
        (GenericFamily::SystemUi, sans),
        (GenericFamily::UiSansSerif, sans),
        (GenericFamily::Serif, serif),
        (GenericFamily::UiSerif, serif),
        (GenericFamily::Monospace, mono),
        (GenericFamily::UiMonospace, mono),
    ] {
        if let Some(f) = family {
            collection.set_generic_families(generic, std::iter::once(f));
        }
    }
    for (bytes, scripts) in [
        (ARABIC, &[*b"Arab"][..]),
        (JAPANESE, &[*b"Hani", *b"Hira", *b"Kana"][..]),
    ] {
        for (family, _) in collection.register_fonts(blob(bytes), None) {
            for script in scripts {
                collection.set_fallbacks(Script::from_bytes(*script), std::iter::once(family));
            }
        }
    }
    for (family, _) in collection.register_fonts(blob(EMOJI), None) {
        collection.set_generic_families(GenericFamily::Emoji, std::iter::once(family));
    }
    collection
}

#[cfg(test)]
mod tests {
    #[test]
    fn fallback_faces_fit_the_bundle_budget() {
        assert!(
            super::ARABIC.len() + super::JAPANESE.len() + super::EMOJI.len() <= 4 * 1024 * 1024
        );
    }

    #[test]
    fn fallback_shapes_real_glyphs_and_joined_sequences() {
        let mut ctx = super::context();
        let mut layouts = parley::LayoutContext::<()>::new();
        let mut shape = |text: &str| {
            let mut builder = layouts.ranged_builder(&mut ctx, text, 1., true);
            builder.push_default(parley::StyleProperty::FontFamily(
                parley::FontFamily::Source(std::borrow::Cow::Borrowed("Arial")),
            ));
            let mut layout = builder.build(text);
            layout.break_all_lines(None);
            let mut glyphs = Vec::new();
            for line in layout.lines() {
                for item in line.items() {
                    if let parley::PositionedLayoutItem::GlyphRun(run) = item {
                        glyphs.extend(run.positioned_glyphs().map(|g| g.id));
                    }
                }
            }
            assert!(
                !glyphs.is_empty() && !glyphs.contains(&0),
                "{text}: {glyphs:?}"
            );
            glyphs
        };
        assert_eq!(shape("送信する").len(), 4);
        assert_eq!(shape("👩‍💻").len(), 1);
        assert_ne!(shape("👩‍💻"), shape("🚲"));
        assert_ne!(shape("بب"), shape("ب").repeat(2));
        shape("שלום");
    }

    #[test]
    fn the_bullet_font_serves_its_family() {
        let mut ctx = super::context();
        assert!(ctx.collection.family_by_name("Bullet").is_some());
    }
}
