//! Attributes a script writes whose value is more than the text of a content attribute.

use pageon_dom::NodeId;

use super::{document_base, gone, node, text_content};
use crate::cv::{Cx, Error, Obj, R};

fn attr(cx: &Cx<'_, '_, '_>, id: NodeId, name: &str) -> Option<String> {
    cx.dom().get(id)?.attr(name).map(str::to_owned)
}

/// A number in a content attribute, if it is one.
fn number(cx: &Cx<'_, '_, '_>, this: Obj, name: &str) -> R<Option<f64>> {
    let text = attr(cx, this.node()?, name);
    Ok(text
        .and_then(|t| t.trim().parse::<f64>().ok())
        .filter(|n| n.is_finite()))
}

/// `formAction`: the address the button sends its form to; without one, the document's.
pub(crate) mod form_action {
    use super::*;

    pub fn get_form_action(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        let base = document_base(cx);
        let written = attr(cx, this.node()?, "formaction").filter(|v| !v.trim().is_empty());
        Ok(match written {
            Some(v) => base
                .and_then(|b| b.join(v.trim()).ok())
                .map_or(v, String::from),
            None => cx.st().url.clone(),
        })
    }
}

/// `HTMLProgressElement`.
pub mod html_progress_element {
    use super::*;

    pub fn get_max(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        Ok(number(cx, this, "max")?.filter(|n| *n > 0.0).unwrap_or(1.0))
    }

    /// A number that is not positive is ignored.
    pub fn set_max(cx: &mut Cx<'_, '_, '_>, this: Obj, v: f64) -> R<()> {
        if v <= 0.0 {
            return Ok(());
        }
        cx.dom_mut()
            .set_attr(this.node()?, "max", &v.to_string())
            .map_err(|_| gone())
    }

    pub fn get_value(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        let max = get_max(cx, this)?;
        Ok(number(cx, this, "value")?.unwrap_or(0.0).clamp(0.0, max))
    }

    /// The share that is done; -1 while it is unknown.
    pub fn get_position(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        if attr(cx, this.node()?, "value").is_none() {
            return Ok(-1.0);
        }
        Ok(get_value(cx, this)? / get_max(cx, this)?)
    }
}

/// `HTMLMeterElement`: each value lies between those around it (HTML §4.10.14).
pub mod html_meter_element {
    use super::*;

    pub fn get_min(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        Ok(number(cx, this, "min")?.unwrap_or(0.0))
    }

    pub fn get_max(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        let min = get_min(cx, this)?;
        Ok(number(cx, this, "max")?.unwrap_or(1.0).max(min))
    }

    fn within(cx: &mut Cx<'_, '_, '_>, this: Obj, name: &str, or: f64) -> R<f64> {
        let (min, max) = (get_min(cx, this)?, get_max(cx, this)?);
        Ok(number(cx, this, name)?.unwrap_or(or).clamp(min, max))
    }

    pub fn get_value(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        within(cx, this, "value", 0.0)
    }

    pub fn get_low(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        let min = get_min(cx, this)?;
        within(cx, this, "low", min)
    }

    pub fn get_high(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        let max = get_max(cx, this)?;
        Ok(within(cx, this, "high", max)?.max(get_low(cx, this)?))
    }

    pub fn get_optimum(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        let middle = f64::midpoint(get_min(cx, this)?, get_max(cx, this)?);
        within(cx, this, "optimum", middle)
    }
}

/// `HTMLOutputElement`: its value is its text; the default waits for a reset.
pub(crate) mod output {
    use super::*;

    pub fn get_value(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        Ok(text_content(&cx.dom(), this.node()?))
    }

    pub fn set_value(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        let id = this.node()?;
        let was = get_default_value(cx, this)?;
        cx.st().output_defaults.entry(id).or_insert(was);
        node::replace_with_text(cx, id, &v)
    }

    pub fn get_default_value(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        let id = this.node()?;
        let kept = cx.st().output_defaults.get(&id).cloned();
        Ok(kept.unwrap_or_else(|| text_content(&cx.dom(), id)))
    }

    pub fn set_default_value(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        let id = this.node()?;
        if let Some(kept) = cx.st().output_defaults.get_mut(&id) {
            *kept = v;
            return Ok(());
        }
        node::replace_with_text(cx, id, &v)
    }

    /// Resetting the form gives the default back.
    pub(crate) fn reset(cx: &mut Cx<'_, '_, '_>, id: NodeId) -> R<()> {
        let kept = cx.st().output_defaults.remove(&id);
        kept.map_or(Ok(()), |v| node::replace_with_text(cx, id, &v))
    }
}

/// `HTMLStyleElement`: `disabled` is that of its sheet; without a sheet, writing does nothing.
pub mod html_style_element {
    use super::*;
    use crate::dom::{sheets, style_sheet};

    pub fn get_disabled(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        let sheet = sheets::sheet_for(cx, this.node()?)?;
        sheet.map_or(Ok(false), |s| style_sheet::get_disabled(cx, s))
    }

    pub fn set_disabled(cx: &mut Cx<'_, '_, '_>, this: Obj, v: bool) -> R<()> {
        let sheet = sheets::sheet_for(cx, this.node()?)?;
        sheet.map_or(Ok(()), |s| style_sheet::set_disabled(cx, s, v))
    }
}

/// `HTMLTitleElement`.
pub mod html_title_element {
    use super::*;

    pub fn get_text(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        Ok(text_content(&cx.dom(), this.node()?))
    }

    pub fn set_text(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        node::replace_with_text(cx, this.node()?, &v)
    }
}

/// `HTMLBaseElement`: resolved against the address of the document, not against itself.
pub mod html_base_element {
    use super::*;

    pub fn get_href(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        let v = attr(cx, this.node()?, "href").unwrap_or_default();
        let url = ::url::Url::parse(&cx.st().url).ok();
        Ok(url
            .and_then(|u| u.join(v.trim()).ok())
            .map_or(v, String::from))
    }
}

/// The width or height of an image: as it is shown, else as the attribute says.
pub(crate) fn image_side(cx: &mut Cx<'_, '_, '_>, this: Obj, name: &str) -> R<u32> {
    let shown = match name {
        "width" => super::html_element::get_offset_width(cx, this)?,
        _ => super::html_element::get_offset_height(cx, this)?,
    };
    if shown > 0 {
        return Ok(shown.unsigned_abs());
    }
    let written = attr(cx, this.node()?, name).and_then(|v| pageon_dom::parse_integer(&v));
    if let Some(n) = written.and_then(|n| u32::try_from(n).ok()) {
        return Ok(n);
    }
    let (w, h) = super::images::natural_size(cx, this.node()?)?;
    Ok(if name == "width" { w } else { h })
}

/// The tokens an attribute of the page may hold and pageon knows (`relList.supports("preload")`).
pub(crate) fn known_tokens(tag: &str, attr: &str) -> Option<&'static [&'static str]> {
    match (tag, attr) {
        ("link", "rel") => Some(&[
            "alternate",
            "canonical",
            "icon",
            "manifest",
            "modulepreload",
            "next",
            "preload",
            "stylesheet",
        ]),
        ("a" | "area" | "form", "rel") => Some(&["noopener", "noreferrer", "opener"]),
        ("iframe", "sandbox") => Some(&[
            "allow-downloads",
            "allow-forms",
            "allow-modals",
            "allow-popups",
            "allow-popups-to-escape-sandbox",
            "allow-same-origin",
            "allow-scripts",
            "allow-top-navigation",
        ]),
        _ => None,
    }
}

/// An unknown attribute has no list of tokens (DOM §7.1).
pub(crate) fn no_tokens() -> Error {
    Error::Type("DOMTokenList has no supported tokens.".into())
}
