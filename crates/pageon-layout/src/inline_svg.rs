//! Inline `<svg>`: the element's subtree is written out as SVG markup and parsed by usvg,
//! then rasterized at its box size when painted. `<use href="#id">` targets defined elsewhere
//! in the document (icon sprite sheets) are copied in, and the element's CSS `color` becomes
//! the SVG's `currentColor`. Layout keeps only the markup; usvg parses it the first time the
//! box is painted. Like SVG images, text uses the bundled fonts only and nested images resolve
//! `data:` URLs only.

use std::cell::{Cell, OnceCell};
use std::fmt::Write as _;
use std::rc::Rc;

use pageon_dom::{Dom, Edge, Namespace, NodeData, NodeId};

use crate::boxes::tree::redact;
use crate::images::Decoded;

/// Elements written out per `<svg>`; a bigger subtree is not painted.
const MAX_ELEMENTS: usize = 20_000;
/// Markup written out per `<svg>`.
const MAX_MARKUP: usize = 2 << 20;
/// Rasterized at twice the CSS size, so it stays sharp in 2× screenshots.
const SUPERSAMPLE: f64 = 2.0;

/// An inline SVG: its markup, parsed when first painted.
pub(crate) struct InlineSvg {
    markup: String,
    tree: OnceCell<Option<resvg::usvg::Tree>>,
    failed: Cell<bool>,
}

impl InlineSvg {
    /// The `<svg>` element `svg` as markup; `root` sets attributes of the root element from
    /// its computed style (`color`, and `fill` and `stroke` set by page CSS), `secrets` are
    /// masked in attribute values and text, `find` finds an element by id.
    pub(crate) fn new(
        dom: &Dom,
        svg: NodeId,
        root: &[(&str, String)],
        secrets: &[String],
        find: &mut dyn FnMut(&str) -> Option<NodeId>,
    ) -> Option<Rc<Self>> {
        Some(Rc::new(Self {
            markup: markup(dom, svg, root, secrets, find)?,
            tree: OnceCell::new(),
            failed: Cell::new(false),
        }))
    }

    /// Whether the rasterizer failed on it.
    pub(crate) fn failed(&self) -> bool {
        self.failed.get()
    }

    /// Rasterized for a content box of `width`×`height` CSS px, fitted inside it and centred
    /// (the default `preserveAspectRatio`), at [`SUPERSAMPLE`]× that size. Returns the image
    /// and the factor to draw it at.
    pub(crate) fn raster(&self, width: f64, height: f64) -> Option<(Decoded, f64)> {
        if !(width >= 1.0 && height >= 1.0) {
            return None;
        }
        // Stay within the image limits: lower the factor for a big box.
        let max = f64::from(crate::images::MAX_SIDE);
        let budget = (crate::images::MAX_BYTES as f64 / 4.0 / (width * height)).sqrt();
        let k = SUPERSAMPLE.min(max / width).min(max / height).min(budget);
        let (w, h) = ((width * k).ceil() as u32, (height * k).ceil() as u32);
        let tree = self
            .tree
            .get_or_init(|| crate::images::parse_svg(self.markup.as_bytes()).ok())
            .as_ref()?;
        let size = tree.size();
        let (sw, sh) = (f64::from(size.width()), f64::from(size.height()));
        if sw <= 0.0 || sh <= 0.0 {
            return None;
        }
        let s = (width * k / sw).min(height * k / sh);
        let (dx, dy) = ((width * k - sw * s) / 2.0, (height * k - sh * s) / 2.0);
        let t = resvg::tiny_skia::Transform::from_row(
            s as f32, 0.0, 0.0, s as f32, dx as f32, dy as f32,
        );
        let drawn = crate::images::draw_svg(tree, t, w.max(1), h.max(1));
        self.failed.set(drawn.is_none());
        Some((drawn?, 1.0 / k))
    }
}

/// Root attributes from the `<svg>` element's computed style: `color` (for `currentColor`),
/// and `fill` and `stroke` where page CSS set them (they win over the element's attributes).
pub(crate) fn root_attrs(style: &style::properties::ComputedValues) -> Vec<(&'static str, String)> {
    use style::values::generics::svg::SVGPaintKind;

    use crate::boxes::paint::color::ToColorColor as _;
    let current = style.get_inherited_text().color;
    let css = |c: &style::color::AbsoluteColor| {
        let [r, g, b, a] = c.as_srgb_color().components;
        format!(
            "rgba({},{},{},{a})",
            (r * 255.0).round(),
            (g * 255.0).round(),
            (b * 255.0).round()
        )
    };
    let paint = |p: &style::values::computed::SVGPaint| match &p.kind {
        SVGPaintKind::None => Some("none".to_string()),
        SVGPaintKind::Color(c) => Some(css(&c.resolve_to_absolute(&current))),
        _ => None,
    };
    let svg = style.get_inherited_svg();
    let mut out = vec![("color", css(&current))];
    // Their initial values (black and none) need no attribute.
    if let Some(v) = paint(&svg.fill).filter(|v| v != "rgba(0,0,0,1)") {
        out.push(("fill", v));
    }
    if let Some(v) = paint(&svg.stroke).filter(|v| v != "none") {
        out.push(("stroke", v));
    }
    out
}

/// The `<svg>` subtree as standalone SVG markup, with `<use>` targets from the rest of the
/// document in a `<defs>`.
fn markup(
    dom: &Dom,
    svg: NodeId,
    root: &[(&str, String)],
    secrets: &[String],
    find: &mut dyn FnMut(&str) -> Option<NodeId>,
) -> Option<String> {
    let mut out = String::new();
    let mut count = 0;
    let mut ids = Vec::new();
    let mut refs = Vec::new();
    write_tree(
        dom, svg, &mut out, &mut count, &mut ids, &mut refs, secrets, root,
    )?;
    // Copy in what `<use>` names but the subtree lacks, following those copies' own `<use>`s.
    let mut defs = String::new();
    let mut seen = 0;
    while seen < refs.len() {
        let want = refs[seen].clone();
        seen += 1;
        if ids.contains(&want) {
            continue;
        }
        let Some(target) = find(&want) else {
            continue;
        };
        write_tree(
            dom,
            target,
            &mut defs,
            &mut count,
            &mut ids,
            &mut refs,
            secrets,
            &[],
        )?;
    }
    if !defs.is_empty() {
        // Before the closing tag of the root element.
        let end = out.rfind("</svg>")?;
        out.insert_str(end, &format!("<defs>{defs}</defs>"));
    }
    (out.len() <= MAX_MARKUP).then_some(out)
}

#[allow(clippy::too_many_arguments)]
fn write_tree(
    dom: &Dom,
    root: NodeId,
    out: &mut String,
    count: &mut usize,
    ids: &mut Vec<String>,
    refs: &mut Vec<String>,
    secrets: &[String],
    root_attrs: &[(&str, String)],
) -> Option<()> {
    for edge in dom.traverse(root) {
        match edge {
            Edge::Enter(n) => {
                let node = dom.get(n)?;
                match &node.data {
                    NodeData::Element { name, attrs, .. } => {
                        if node.namespace() != Some(Namespace::Svg) {
                            // HTML inside `<foreignObject>`: usvg draws none of it.
                            continue;
                        }
                        *count += 1;
                        if *count > MAX_ELEMENTS || out.len() > MAX_MARKUP {
                            return None;
                        }
                        let _ = write!(out, "<{}", name.local);
                        let overrides = if n == root { root_attrs } else { &[] };
                        if n == root {
                            out.push_str(
                                " xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\"",
                            );
                        }
                        for (k, v) in overrides {
                            let _ = write!(out, " {k}=\"");
                            push_escaped(out, v);
                            out.push('"');
                        }
                        for a in attrs {
                            let local = a.local_name();
                            let prefix = match a.namespace() {
                                Namespace::Xlink => "xlink:",
                                Namespace::None => "",
                                // xmlns declarations are written above; others usvg ignores.
                                _ => continue,
                            };
                            if overrides.iter().any(|(k, _)| *k == local) {
                                continue;
                            }
                            if local == "id" {
                                ids.push(a.value.clone());
                            }
                            if local == "href"
                                && let Some(id) = a.value.trim().strip_prefix('#')
                            {
                                refs.push(id.to_string());
                            }
                            out.push(' ');
                            out.push_str(prefix);
                            out.push_str(local);
                            out.push_str("=\"");
                            push_escaped(out, &redact(&a.value, secrets));
                            out.push('"');
                        }
                        out.push('>');
                    }
                    NodeData::Text(t) => push_escaped(out, &redact(t, secrets)),
                    _ => {}
                }
            }
            Edge::Leave(n) => {
                if let Some(x) = dom.get(n)
                    && x.namespace() == Some(Namespace::Svg)
                {
                    let _ = write!(out, "</{}>", x.local_name().unwrap_or_default());
                }
            }
        }
    }
    Some(())
}

/// Appends `s` as XML attribute value or character data: whole runs that need no escape.
fn push_escaped(out: &mut String, s: &str) {
    let mut from = 0;
    for (i, b) in s.bytes().enumerate() {
        let with = match b {
            b'&' => "&amp;",
            b'<' => "&lt;",
            b'>' => "&gt;",
            b'"' => "&quot;",
            // Not allowed in XML 1.0.
            0..0x20 if !matches!(b, b'\t' | b'\n' | b'\r') => "",
            _ => continue,
        };
        // Every matched byte is ASCII, so both cuts are character boundaries.
        out.push_str(&s[from..i]);
        out.push_str(with);
        from = i + 1;
    }
    out.push_str(&s[from..]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_whole_runs() {
        for (text, want) in [
            ("", ""),
            ("M0 0h24v24", "M0 0h24v24"),
            ("<é&\"ü>", "&lt;é&amp;&quot;ü&gt;"),
            ("a\u{1}b\tc\u{b}", "ab\tc"),
        ] {
            let mut out = "x".to_string();
            push_escaped(&mut out, text);
            assert_eq!(out, format!("x{want}"), "{text:?}");
        }
    }

    fn svg_of(html: &str) -> (Dom, NodeId) {
        let dom = pageon_dom::parse_document(html, pageon_dom::ParseOptions::default());
        let svg = dom
            .traverse(dom.root())
            .find_map(|e| match e {
                Edge::Enter(n) if dom.get(n).and_then(|x| x.local_name()) == Some("svg") => Some(n),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no svg"));
        (dom, svg)
    }

    fn new(dom: &Dom, svg: NodeId, secrets: &[String]) -> Option<Rc<InlineSvg>> {
        InlineSvg::new(dom, svg, &[], secrets, &mut |_| None)
    }

    #[test]
    fn secrets_are_masked_and_markup_is_escaped() {
        let (dom, svg) = svg_of(
            r#"<svg><text x="1" y="9" data-x="hunter2&quot;>">hunter2 &lt;b&gt; &amp;</text></svg>"#,
        );
        let s = new(&dom, svg, &["hunter2".to_string()]).expect("svg");
        assert!(!s.markup.contains("hunter2"), "{}", s.markup);
        assert!(
            s.markup.contains(r#"data-x="•••••••&quot;&gt;""#),
            "{}",
            s.markup
        );
        assert!(s.markup.contains("••••••• &lt;b&gt; &amp;"), "{}", s.markup);
        assert!(crate::images::parse_svg(s.markup.as_bytes()).is_ok());
    }

    #[test]
    fn oversized_subtrees_and_boxes_are_bounded() {
        let many = format!("<svg>{}</svg>", "<g></g>".repeat(MAX_ELEMENTS + 1));
        let (dom, svg) = svg_of(&many);
        assert!(new(&dom, svg, &[]).is_none());
        let (dom, svg) = svg_of(r#"<svg viewBox="0 0 1 1"><rect width="1" height="1"/></svg>"#);
        let s = new(&dom, svg, &[]).expect("svg");
        // Layout keeps markup only: nothing is parsed until the box is painted.
        assert!(s.tree.get().is_none());
        // A box far beyond the image limits is drawn at a lower resolution, within them.
        let (img, k) = s.raster(100_000.0, 100_000.0).expect("raster");
        let crate::images::Decoded::Raster { width, height, .. } = img else {
            panic!("failed")
        };
        assert!(u64::from(width) * u64::from(height) * 4 <= crate::images::MAX_BYTES);
        assert!(width <= crate::images::MAX_SIDE && k > 1.0, "{width} {k}");
    }

    #[test]
    fn nested_images_never_read_files() {
        let dir = std::env::temp_dir().join(format!("pageon-svg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{e}"));
        let png = dir.join("red.png");
        image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 0, 0, 255]))
            .save(&png)
            .unwrap_or_else(|e| panic!("{e}"));
        for href in [
            format!("file://{}", png.display()),
            png.display().to_string(),
        ] {
            let (dom, svg) = svg_of(&format!(
                r#"<svg width="4" height="4"><image href="{href}" width="4" height="4"/></svg>"#
            ));
            let s = new(&dom, svg, &[]).expect("svg");
            let (img, _) = s.raster(4.0, 4.0).expect("raster");
            let crate::images::Decoded::Raster { rgba, .. } = img else {
                panic!("failed")
            };
            assert!(rgba.chunks(4).all(|p| p[3] == 0), "{href} was drawn");
        }
    }
}
