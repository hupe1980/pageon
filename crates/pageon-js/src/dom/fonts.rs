//! `document.fonts` and `FontFace` (CSS Font Loading): pages lay out with the bundled fonts,
//! which are always loaded, so the set is ready at once and every valid font checks. A font by
//! URL counts as loaded, as one of `@font-face` does. One given as bytes, or one of the computer
//! by name, does not: a page that brings its own glyphs (pdf.js) then draws them another way.

use crate::cv::{self, Cx, Error, Obj, R, Value};
use crate::generated::Iface;
use crate::realm::Slot;

/// A `font` value (`bold 16px Inter`); anything else is a `SyntaxError`, as in Chrome.
fn valid(font: &str) -> R<()> {
    pageon_layout::CanvasFont::parse(font)
        .map(|_| ())
        .ok_or_else(|| {
            Error::dom(
                "SyntaxError",
                format!("Could not resolve '{font}' as a font."),
            )
        })
}

/// `FontFaceSource`: `document.fonts`.
pub mod font_face_source {
    use super::*;

    pub fn get_fonts(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        let fonts = Slot::Fonts(Vec::new());
        Ok(match this.node() {
            Ok(document) => crate::dom::same(cx, document, "fonts", Iface::FontFaceSet, fonts),
            // A worker's.
            Err(_) => crate::dom::window_same(cx, "fonts", Iface::FontFaceSet, fonts),
        })
    }
}

/// A `FontFace`.
#[derive(Debug, Clone)]
pub struct Face {
    family: String,
    style: String,
    weight: String,
    stretch: String,
    unicode_range: String,
    feature_settings: String,
    variation_settings: String,
    display: String,
    ascent_override: String,
    descent_override: String,
    line_gap_override: String,
    /// Why it does not load: the error's name and message.
    error: Option<(&'static str, &'static str)>,
    /// `load()` was called.
    asked: bool,
    /// Its `loaded` promise, once asked for.
    loaded: Option<Value>,
}

/// `FontFace`.
pub mod font_face {
    use super::*;
    use crate::dom::net;
    use crate::generated::FontFaceDescriptors;

    fn face<T>(cx: &mut Cx<'_, '_, '_>, this: Obj, f: impl FnOnce(&mut Face) -> T) -> R<T> {
        match cx.st().slot_mut(this.slab()?) {
            Some(Slot::FontFace(face)) => Ok(f(face)),
            _ => Err(Error::Type("Illegal invocation".into())),
        }
    }

    macro_rules! descriptors {
        ($($field:ident $get:ident $set:ident)*) => {$(
            pub fn $get(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
                face(cx, this, |f| f.$field.clone())
            }
            pub fn $set(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
                face(cx, this, |f| f.$field = v)
            }
        )*};
    }
    descriptors! {
        family get_family set_family
        style get_style set_style
        weight get_weight set_weight
        stretch get_stretch set_stretch
        unicode_range get_unicode_range set_unicode_range
        feature_settings get_feature_settings set_feature_settings
        variation_settings get_variation_settings set_variation_settings
        display get_display set_display
        ascent_override get_ascent_override set_ascent_override
        descent_override get_descent_override set_descent_override
        line_gap_override get_line_gap_override set_line_gap_override
    }

    pub fn constructor(
        cx: &mut Cx<'_, '_, '_>,
        family: String,
        source: Value,
        d: FontFaceDescriptors,
    ) -> R<Obj> {
        let source = cx.local(&source);
        let error = if source.is_array_buffer() || source.is_array_buffer_view() {
            Some((
                "SyntaxError",
                "The font data is not used: text is drawn with the bundled fonts.",
            ))
        } else {
            let source = cv::string(cx, source)?.to_ascii_lowercase();
            if source.contains("url(") {
                None
            } else if source.contains("local(") {
                Some(("NetworkError", "A network error occurred."))
            } else {
                Some((
                    "SyntaxError",
                    "The source provided could not be parsed as a value list.",
                ))
            }
        };
        let face = Face {
            family,
            style: d.style,
            weight: d.weight,
            stretch: d.stretch,
            unicode_range: d.unicode_range,
            feature_settings: d.feature_settings,
            variation_settings: d.variation_settings,
            display: d.display,
            ascent_override: d.ascent_override,
            descent_override: d.descent_override,
            line_gap_override: d.line_gap_override,
            error,
            asked: false,
            loaded: None,
        };
        Ok(cx.alloc(Iface::FontFace, Slot::FontFace(Box::new(face))))
    }

    pub fn get_status(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        let status = face(cx, this, |f| match (&f.error, f.asked) {
            (Some(_), _) => "error",
            (None, true) => "loaded",
            (None, false) => "unloaded",
        })?;
        Ok(status.into())
    }

    pub fn load(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Value> {
        face(cx, this, |f| f.asked = true)?;
        get_loaded(cx, this)
    }

    pub fn get_loaded(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Value> {
        let (loaded, error) = face(cx, this, |f| (f.loaded.clone(), f.error))?;
        if let Some(p) = loaded {
            return Ok(p);
        }
        let result = match error {
            None => Ok(cx.wrap(this).into()),
            Some((name, message)) => {
                Err(cv::error_value(cx, Error::dom(name, message)).ok_or(Error::Terminated)?)
            }
        };
        let (resolver, p) = net::promise(cx)?;
        // A page that never looks at the promise hears of no unhandled rejection.
        if let Ok(p) = v8::Local::<v8::Promise>::try_from(cx.local(&p)) {
            p.mark_as_handled();
        }
        net::settle_promise(cx, &resolver, result);
        face(cx, this, |f| f.loaded = Some(p.clone()))?;
        Ok(p)
    }
}

/// `FontFaceSet`.
pub mod font_face_set {
    use super::*;

    fn fonts<T>(cx: &mut Cx<'_, '_, '_>, this: Obj, f: impl FnOnce(&mut Vec<u32>) -> T) -> R<T> {
        match cx.st().slot_mut(this.slab()?) {
            Some(Slot::Fonts(fonts)) => Ok(f(fonts)),
            _ => Err(Error::Type("Illegal invocation".into())),
        }
    }

    pub fn pairs(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Vec<(Obj, Obj)>> {
        let pair = |id: &u32| (Obj::Slab(*id), Obj::Slab(*id));
        fonts(cx, this, |f| f.iter().map(pair).collect())
    }

    pub fn set_size(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<u32> {
        fonts(cx, this, |f| u32::try_from(f.len()).unwrap_or(u32::MAX))
    }

    pub fn set_has(cx: &mut Cx<'_, '_, '_>, this: Obj, v: Obj) -> R<bool> {
        let v = v.slab()?;
        fonts(cx, this, |f| f.contains(&v))
    }

    pub fn set_add(cx: &mut Cx<'_, '_, '_>, this: Obj, v: Obj) -> R<()> {
        let v = v.slab()?;
        fonts(cx, this, |f| {
            if !f.contains(&v) {
                f.push(v);
            }
        })
    }

    pub fn set_delete(cx: &mut Cx<'_, '_, '_>, this: Obj, v: Obj) -> R<bool> {
        let v = v.slab()?;
        fonts(cx, this, |f| {
            let before = f.len();
            f.retain(|x| *x != v);
            f.len() != before
        })
    }

    pub fn set_clear(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<()> {
        fonts(cx, this, Vec::clear)
    }

    pub fn get_ready(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Value> {
        let set = cx.wrap(this).into();
        crate::dom::net::settled(cx, Ok(set))
    }

    pub fn get_status(_cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<String> {
        Ok("loaded".into())
    }

    pub fn check(_cx: &mut Cx<'_, '_, '_>, _this: Obj, font: String, _text: String) -> R<bool> {
        valid(&font)?;
        Ok(true)
    }

    pub fn load(cx: &mut Cx<'_, '_, '_>, _this: Obj, font: String, _text: String) -> R<Value> {
        match valid(&font) {
            Ok(()) => {
                let none = v8::Array::new(cx.scope, 0).into();
                crate::dom::net::settled(cx, Ok(none))
            }
            Err(e) => crate::dom::net::settled(cx, Err(e)),
        }
    }
}
