//! Inline `<svg>`: the element's subtree is written out as SVG markup, parsed by usvg and drawn
//! as shapes. `<use href="#id">` targets defined elsewhere in the document (icon sprite sheets)
//! are copied in, and the element's CSS `color` becomes the SVG's `currentColor`. Layout keeps
//! only the markup; usvg parses it the first time the SVG is painted, measured or hit. Like SVG
//! images, text uses the bundled fonts only and nested images resolve `data:` URLs only.

use std::borrow::Cow;
use std::cell::RefCell;
use std::fmt::Write as _;
use std::rc::Rc;

use anyrender::PaintScene;
use foldhash::HashSet;
use kurbo::{Affine, Rect, Vec2};
use pageon_dom::{Dom, Edge, Namespace, NodeData, NodeId};

use crate::boxes::tree::redact;
use crate::images::SvgError;
use crate::svg::Picture;
use crate::svg_shapes::{Events, Kind, Shapes, view_transform};

/// Elements written out per `<svg>`; a bigger subtree is not painted.
const MAX_ELEMENTS: usize = 20_000;
/// Markup written out per `<svg>`.
const MAX_MARKUP: usize = 2 << 20;
/// An inline SVG: its markup, parsed when first needed.
pub(crate) struct InlineSvg {
    /// `None`: too much of it.
    markup: Option<Markup>,
    /// Parsed at the size of the content box, which decides percentages and the view box.
    parsed: RefCell<Option<Parsed>>,
}

type Size = (f64, f64);
type Parsed = (Size, Result<Rc<Shapes>, SvgError>);

/// An `<svg>` subtree as markup.
#[derive(PartialEq)]
struct Markup {
    text: String,
    /// Where the size goes: among the attributes of the root.
    size: usize,
    names: Rc<Vec<Name>>,
    /// The root's `viewBox` and `preserveAspectRatio`.
    view: (Option<String>, String),
}

/// An element of the markup.
#[derive(PartialEq)]
pub(crate) struct Name {
    /// The page's `id`; the others are written as [`GIVEN`] and their index.
    pub(crate) id: Option<String>,
    pub(crate) node: NodeId,
    /// The index of the element around it.
    pub(crate) parent: Option<usize>,
    pub(crate) events: Events,
    pub(crate) kind: Kind,
    /// It has coordinates of its own: by a `transform`, or as a nested `<svg>`.
    pub(crate) moved: bool,
    /// `x` and `y` of a `<use>`.
    pub(crate) offset: Vec2,
}

/// How ids start that the page did not give.
pub(crate) const GIVEN: &str = "pageon~";

impl InlineSvg {
    /// The `<svg>` element `svg` as markup; `root` sets attributes of the root element from
    /// its computed style (`color`, and `fill` and `stroke` set by page CSS), `secrets` are
    /// masked in attribute values and text, `find` finds an element by id. `before` is kept
    /// when nothing changed, with what was parsed.
    pub(crate) fn new(
        dom: &Dom,
        svg: NodeId,
        root: &[(&str, String)],
        secrets: &[String],
        find: &mut dyn FnMut(&str) -> Option<NodeId>,
        before: Option<&Rc<Self>>,
    ) -> Rc<Self> {
        let markup = markup(dom, svg, root, secrets, find);
        match before {
            Some(b) if b.markup == markup => Rc::clone(b),
            _ => Rc::new(Self {
                markup,
                parsed: RefCell::new(None),
            }),
        }
    }

    /// Its shapes in a content box of this size. `Ok(None)`: a box without an area.
    fn parse(&self, (width, height): Size) -> Result<Option<Rc<Shapes>>, ()> {
        if !(width > 0.0 && height > 0.0) {
            return Ok(None);
        }
        let Some(m) = &self.markup else {
            return Err(());
        };
        let mut parsed = self.parsed.borrow_mut();
        let fits = parsed.as_ref().is_some_and(|(s, _)| *s == (width, height));
        if !fits {
            let size = format!(" width=\"{width}\" height=\"{height}\"");
            let text = [&m.text[..m.size], &size, &m.text[m.size..]].concat();
            let shapes = crate::images::parse_svg(text.as_bytes()).map(|t| {
                let view = view_transform(m.view.0.as_deref(), &m.view.1, (width, height));
                Rc::new(Shapes::new(t, m.names.clone(), view))
            });
            *parsed = Some(((width, height), shapes));
        }
        match parsed.as_ref().map(|(_, r)| r) {
            Some(Ok(shapes)) => Ok(Some(Rc::clone(shapes))),
            // No area: a browser draws nothing as well.
            Some(Err(SvgError::Empty)) => Ok(None),
            _ => Err(()),
        }
    }

    /// Its shapes, to measure and hit; none when they cannot be known.
    pub(crate) fn shapes(&self, size: Size) -> Option<Rc<Shapes>> {
        self.parse(size).ok().flatten()
    }

    /// Draws it in its content box, which layout gave `size`.
    pub(crate) fn draw(
        &self,
        scene: &mut impl PaintScene,
        picture: &Picture,
        t: Affine,
        content: Rect,
        size: Size,
    ) {
        if !picture.sees(t, content) {
            return;
        }
        match self.parse(size) {
            Ok(Some(shapes)) => {
                // The painter's box is in pixels of the output, on whole ones.
                let at = Affine::translate(content.origin().to_vec2())
                    * Affine::scale_non_uniform(
                        content.width() / size.0,
                        content.height() / size.1,
                    );
                picture.draw(scene, shapes.tree(), t * at, t, content);
            }
            Ok(None) => {}
            Err(()) => picture.lose(),
        }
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
) -> Option<Markup> {
    let mut w = Writer {
        dom,
        secrets,
        size: 0,
        ids: HashSet::default(),
        names: Vec::new(),
        refs: Vec::new(),
    };
    let mut out = String::new();
    w.tree(svg, &mut out, Some(root))?;
    // Copy in what `<use>` names but the subtree lacks, following those copies' own `<use>`s.
    let mut defs = String::new();
    let mut seen = 0;
    while seen < w.refs.len() {
        let want = w.refs[seen].clone();
        seen += 1;
        if w.ids.contains(&want) {
            continue;
        }
        let Some(target) = find(&want) else {
            continue;
        };
        w.tree(target, &mut defs, None)?;
    }
    if !defs.is_empty() {
        // Before the closing tag of the root element.
        let end = out.rfind("</svg>")?;
        out.insert_str(end, &format!("<defs>{defs}</defs>"));
    }
    let attr = |name| Some(dom.get(svg)?.attr(name)?.to_string());
    (out.len() <= MAX_MARKUP).then_some(Markup {
        text: out,
        size: w.size,
        names: Rc::new(w.names),
        view: (
            attr("viewBox"),
            attr("preserveAspectRatio").unwrap_or_default(),
        ),
    })
}

struct Writer<'a> {
    dom: &'a Dom,
    secrets: &'a [String],
    /// See [`Markup::size`].
    size: usize,
    ids: HashSet<String>,
    names: Vec<Name>,
    /// Ids that `<use>` names.
    refs: Vec<String>,
}

impl Writer<'_> {
    /// Writes a subtree; `outer` are the attributes of the root of all.
    fn tree(
        &mut self,
        root: NodeId,
        out: &mut String,
        outer: Option<&[(&str, String)]>,
    ) -> Option<()> {
        let mut around: Vec<usize> = Vec::new();
        for edge in self.dom.traverse(root) {
            match edge {
                Edge::Enter(n) => {
                    let node = self.dom.get(n)?;
                    match &node.data {
                        NodeData::Element { name, attrs, .. } => {
                            if node.namespace() != Some(Namespace::Svg) {
                                // HTML inside `<foreignObject>`: usvg draws none of it.
                                continue;
                            }
                            let parent = around.last().copied();
                            let id =
                                self.element(&name.local, attrs, out, outer.filter(|_| n == root))?;
                            // `pointer-events` is inherited.
                            let events = Events::of(node)
                                .or_else(|| Some(self.names.get(parent?)?.events))
                                .unwrap_or_default();
                            let kind = Kind::of(&name.local, parent.map(|p| self.names[p].kind));
                            around.push(self.names.len());
                            self.names.push(Name {
                                id,
                                node: n,
                                parent,
                                events,
                                kind,
                                moved: &*name.local == "svg" || node.attr("transform").is_some(),
                                offset: if kind == Kind::Copies {
                                    Vec2::new(number(node, "x"), number(node, "y"))
                                } else {
                                    Vec2::ZERO
                                },
                            });
                        }
                        NodeData::Text(t) => push_escaped(out, &redact(t, self.secrets)),
                        _ => {}
                    }
                }
                Edge::Leave(n) => {
                    if let Some(x) = self.dom.get(n)
                        && x.namespace() == Some(Namespace::Svg)
                    {
                        around.pop();
                        let _ = write!(out, "</{}>", x.local_name().unwrap_or_default());
                    }
                }
            }
        }
        Some(())
    }

    /// Writes a start tag. Every element gets an id, so that its shape is found again. The
    /// first element with an id of the page keeps it, as references find that one; it is returned.
    fn element(
        &mut self,
        local: &str,
        attrs: &[pageon_dom::Attribute],
        out: &mut String,
        outer: Option<&[(&str, String)]>,
    ) -> Option<Option<String>> {
        if self.names.len() >= MAX_ELEMENTS || out.len() > MAX_MARKUP {
            return None;
        }
        let _ = write!(out, "<{local}");
        if let Some(overrides) = outer {
            out.push_str(
                " xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\"",
            );
            for (k, v) in overrides {
                attribute(out, k, v);
            }
            self.size = out.len();
        }
        let mut id = None;
        for a in attrs {
            let local = a.local_name();
            let prefix = match a.namespace() {
                Namespace::Xlink => "xlink:",
                Namespace::None => "",
                // xmlns declarations are written above; others usvg ignores.
                _ => continue,
            };
            let given = |o: &[(&str, String)]| {
                matches!(local, "width" | "height") || o.iter().any(|(k, _)| *k == local)
            };
            if outer.is_some_and(given) {
                continue;
            }
            if local == "id" {
                id = Some(redact(&a.value, self.secrets))
                    .filter(|v| !v.is_empty() && !self.ids.contains(&**v));
                continue;
            }
            if local == "href"
                && let Some(id) = a.value.trim().strip_prefix('#')
            {
                self.refs.push(id.to_string());
            }
            out.push(' ');
            out.push_str(prefix);
            out.push_str(local);
            out.push_str("=\"");
            push_escaped(out, &redact(&a.value, self.secrets));
            out.push('"');
        }
        let id = id.map(Cow::into_owned);
        match &id {
            Some(id) => {
                attribute(out, "id", id);
                self.ids.insert(id.clone());
            }
            None => {
                let _ = write!(out, " id=\"{GIVEN}{}\"", self.names.len());
            }
        }
        out.push('>');
        Some(id)
    }
}

/// A length of an attribute in user units; 0 for one in other units.
fn number(node: &pageon_dom::Node, name: &str) -> f64 {
    let value = node.attr(name).unwrap_or_default().trim();
    let value = value.strip_suffix("px").unwrap_or(value);
    value
        .parse()
        .ok()
        .filter(|v: &f64| v.is_finite())
        .unwrap_or(0.0)
}

fn attribute(out: &mut String, name: &str, value: &str) {
    let _ = write!(out, " {name}=\"");
    push_escaped(out, value);
    out.push('"');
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

    fn new(dom: &Dom, svg: NodeId, secrets: &[String]) -> Rc<InlineSvg> {
        InlineSvg::new(dom, svg, &[], secrets, &mut |_| None, None)
    }

    #[test]
    fn secrets_are_masked_and_markup_is_escaped() {
        let (dom, svg) = svg_of(
            r#"<svg><text x="1" y="9" data-x="hunter2&quot;>">hunter2 &lt;b&gt; &amp;</text></svg>"#,
        );
        let s = new(&dom, svg, &["hunter2".to_string()]);
        let markup = &s.markup.as_ref().expect("markup").text;
        assert!(!markup.contains("hunter2"), "{markup}");
        assert!(markup.contains(r#"data-x="•••••••&quot;&gt;""#), "{markup}");
        assert!(markup.contains("••••••• &lt;b&gt; &amp;"), "{markup}");
        assert!(crate::images::parse_svg(markup.as_bytes()).is_ok());
    }

    /// The pixels of an SVG drawn on `side`×`side`, and how many were not drawn in full.
    fn draw(svg: &InlineSvg, side: u32) -> (Vec<u8>, usize) {
        use anyrender::ImageRenderer as _;
        let picture = Picture::new((side, side), 1.0);
        let mut out = Vec::new();
        let content = Rect::new(0.0, 0.0, f64::from(side), f64::from(side));
        anyrender_vello_cpu::VelloCpuImageRenderer::new(side, side).render_to_vec(
            |scene| {
                svg.draw(
                    scene,
                    &picture,
                    Affine::IDENTITY,
                    content,
                    (side.into(), side.into()),
                )
            },
            &mut out,
        );
        (out, picture.lost())
    }

    #[test]
    fn oversized_subtrees_are_left_out_and_counted() {
        let many = format!("<svg>{}</svg>", "<g></g>".repeat(MAX_ELEMENTS + 1));
        let (dom, svg) = svg_of(&many);
        assert_eq!(draw(&new(&dom, svg, &[]), 4).1, 1);
        let (dom, svg) = svg_of(r#"<svg viewBox="0 0 1 1"><rect width="1" height="1"/></svg>"#);
        let s = new(&dom, svg, &[]);
        // Layout keeps markup only: nothing is parsed until the box is painted.
        assert!(s.parsed.borrow().is_none());
        let (rgba, lost) = draw(&s, 4);
        assert!(lost == 0 && rgba.chunks(4).all(|p| p == [0, 0, 0, 255]));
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
            let (rgba, _) = draw(&new(&dom, svg, &[]), 4);
            assert!(rgba.chunks(4).all(|p| p[3] == 0), "{href} was drawn");
        }
    }
}
