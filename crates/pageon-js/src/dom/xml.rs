//! XML documents: the parser behind `DOMParser` and `responseXML`, and `XMLSerializer` (DOM Parsing): XML serialization of a node, with `xmlns` declarations where
//! an element's namespace differs from its parent's, self-closed empty elements, and escaped
//! text and attribute values.

use html5ever::{QualName, ns};
use pageon_dom::{Attribute, Dom, Namespace, NodeData, NodeId};

use crate::cv::{Cx, Obj, R};
use crate::generated::Iface;
use crate::realm::Slot;

fn uri(ns: Namespace) -> Option<&'static str> {
    Some(match ns {
        Namespace::Html => "http://www.w3.org/1999/xhtml",
        Namespace::Svg => "http://www.w3.org/2000/svg",
        Namespace::MathMl => "http://www.w3.org/1998/Math/MathML",
        Namespace::Xlink => "http://www.w3.org/1999/xlink",
        Namespace::Xml => "http://www.w3.org/XML/1998/namespace",
        Namespace::Xmlns => "http://www.w3.org/2000/xmlns/",
        Namespace::None => return None,
    })
}

const VOID: &[&str] = &[
    "area", "base", "basefont", "bgsound", "br", "col", "embed", "frame", "hr", "img", "input",
    "keygen", "link", "meta", "param", "source", "track", "wbr",
];

fn escape(s: &str, attr: bool, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if attr => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
}

/// Serializes `id` as XML into `out`; `inherited` is the parent element's namespace.
pub(crate) fn serialize(dom: &Dom, id: NodeId, inherited: Option<Namespace>, out: &mut String) {
    let Some(node) = dom.get(id) else { return };
    match &node.data {
        NodeData::Document | NodeData::DocumentFragment | NodeData::ShadowRoot { .. } => {
            for c in dom.children(id) {
                serialize(dom, c, inherited, out);
            }
        }
        NodeData::Doctype {
            name,
            public_id,
            system_id,
        } => {
            out.push_str("<!DOCTYPE ");
            out.push_str(name);
            if !public_id.is_empty() {
                out.push_str(&format!(" PUBLIC \"{public_id}\""));
            }
            if !system_id.is_empty() {
                if public_id.is_empty() {
                    out.push_str(" SYSTEM");
                }
                out.push_str(&format!(" \"{system_id}\""));
            }
            out.push('>');
        }
        NodeData::Text(t) => escape(t, false, out),
        NodeData::Comment(t) => {
            out.push_str("<!--");
            out.push_str(t);
            out.push_str("-->");
        }
        NodeData::ProcessingInstruction { target, data } => {
            out.push_str(&format!("<?{target} {data}?>"));
        }
        NodeData::Element {
            template_contents, ..
        } => {
            let ns = node.namespace().unwrap_or(Namespace::None);
            let local = node.local_name().unwrap_or_default();
            let prefix = match &node.data {
                NodeData::Element { name, .. } => name.prefix.as_ref(),
                _ => None,
            };
            let tag = prefix.map_or_else(|| local.to_string(), |p| format!("{p}:{local}"));
            out.push('<');
            out.push_str(&tag);
            if Some(ns) != inherited
                && !node.attrs().iter().any(|a| a.qualified_name() == "xmlns")
                && let Some(u) = uri(ns)
            {
                out.push_str(&format!(" xmlns=\"{u}\""));
            }
            for a in node.attrs() {
                out.push(' ');
                out.push_str(&a.qualified_name());
                out.push_str("=\"");
                escape(&a.value, true, out);
                out.push('"');
            }
            let kids = template_contents.unwrap_or(id);
            let empty = dom.children(kids).next().is_none();
            if empty && (ns != Namespace::Html || VOID.contains(&local)) {
                out.push_str(if ns == Namespace::Html { " />" } else { "/>" });
                return;
            }
            out.push('>');
            for c in dom.children(kids) {
                serialize(dom, c, Some(ns), out);
            }
            out.push_str(&format!("</{tag}>"));
        }
    }
}

/// Most nodes one XML document may have.
const NODES_MAX: u32 = 1 << 20;
/// Deepest nesting read, as in Chrome.
const DEPTH_MAX: usize = 5000;
/// Most attributes one tag may have: the parser compares each with all before it.
const ATTRIBUTES_MAX: usize = 4096;
/// Most namespace prefixes one document may declare: each declaring element holds all in scope.
const PREFIXES_MAX: usize = 256;
/// Most bytes of declared entities times references to them.
const ENTITIES_MAX: usize = 1 << 20;

/// Refuses XML whose parsing would take far more time or memory than its size: the parser runs
/// to its end, no time limit stops it.
fn bounded(text: &str) -> Result<(), &'static str> {
    // `<` stands in no tag, not even in a quoted value, so each one starts anew.
    for tag in text.split('<').skip(1) {
        if tag.starts_with(['!', '?', '/']) {
            continue;
        }
        let (mut quote, mut attributes) = (None, 0);
        for b in tag.bytes() {
            match (quote, b) {
                (Some(q), _) if q == b => quote = None,
                (Some(_), _) => {}
                (None, b'"' | b'\'') => quote = Some(b),
                (None, b'=') => attributes += 1,
                (None, b'>') => break,
                _ => {}
            }
        }
        if attributes > ATTRIBUTES_MAX {
            return Err("too many attributes");
        }
    }
    let mut prefixes = foldhash::HashSet::default();
    for (at, _) in text.match_indices("xmlns:") {
        let name = &text[at + 6..];
        let end = name.find(|c: char| c == '=' || c.is_ascii_whitespace());
        prefixes.insert(&name[..end.unwrap_or(name.len())]);
        if prefixes.len() > PREFIXES_MAX {
            return Err("too many namespace prefixes");
        }
    }
    if let (Some(first), Some(last)) = (text.find("<!ENTITY"), text.rfind("<!ENTITY")) {
        let end = text[last..].find("]>").map_or(text.len(), |i| last + i);
        let references = text
            .split('&')
            .skip(1)
            .filter(|r| {
                !["#", "amp;", "lt;", "gt;", "quot;", "apos;"]
                    .iter()
                    .any(|p| r.starts_with(p))
            })
            .count();
        if (end - first).saturating_mul(references) > ENTITIES_MAX {
            return Err("entities expand too far");
        }
    }
    Ok(())
}

fn too_deep(doc: &roxmltree::Document<'_>) -> bool {
    let mut open = vec![(doc.root(), 0)];
    while let Some((node, depth)) = open.pop() {
        if depth > DEPTH_MAX {
            return true;
        }
        let inner = node.children().filter(roxmltree::Node::is_element);
        open.extend(inner.map(|c| (c, depth + 1)));
    }
    false
}

/// Parses XML into an inert document. One that is not well-formed holds a `<parsererror>`, as
/// in browsers; entities a document type declares are expanded (within the parser's bounds),
/// external ones are never loaded.
pub(crate) fn parse(cx: &Cx<'_, '_, '_>, text: &str, content_type: &str) -> NodeId {
    let mut dom = cx.dom_mut();
    let doc = dom.create_xml_document(content_type);
    let options = roxmltree::ParsingOptions {
        allow_dtd: true,
        nodes_limit: NODES_MAX,
        entity_resolver: None,
    };
    let parsed = bounded(text).map_err(str::to_string).and_then(|()| {
        roxmltree::Document::parse_with_options(text, options).map_err(|e| e.to_string())
    });
    let parsed = parsed.and_then(|p| match too_deep(&p) {
        true => Err("nested too deep".to_string()),
        false => Ok(p),
    });
    let parsed = match parsed {
        Ok(p) => p,
        Err(e) => {
            let name = QualName::new(None, ns!(html), "parsererror".into());
            let error = super::create_named(&mut dom, name, Vec::new());
            let why = dom.create(NodeData::Text(format!("error: {e}")));
            let _ = dom.append(error, why);
            let _ = dom.append(doc, error);
            return doc;
        }
    };
    let mut made = Vec::new();
    // Nodes still to build, last first, each with the parent it goes into.
    let mut open = vec![(parsed.root(), doc)];
    while let Some((node, parent)) = open.pop() {
        let into = if node.is_element() {
            let el = super::create_named(&mut dom, element_name(&node), attributes(&node));
            let kids = match dom.get(el).map(|n| &n.data) {
                Some(NodeData::Element {
                    template_contents: Some(t),
                    ..
                }) => *t,
                _ => el,
            };
            let _ = dom.append(parent, el);
            made.push(el);
            kids
        } else if node.is_root() {
            parent
        } else {
            let data = if let Some(pi) = node.pi() {
                NodeData::ProcessingInstruction {
                    target: pi.target.into(),
                    data: pi.value.unwrap_or_default().into(),
                }
            } else if node.is_comment() {
                NodeData::Comment(node.text().unwrap_or_default().into())
            } else {
                NodeData::Text(node.text().unwrap_or_default().into())
            };
            let leaf = dom.create(data);
            let _ = dom.append(parent, leaf);
            continue;
        };
        open.extend(node.children().rev().map(|c| (c, into)));
    }
    drop(dom);
    crate::dom::mark_scripts_started(cx, &made);
    doc
}

/// Whether a parsed document is the note that its source was not well-formed.
pub(crate) fn failed(dom: &Dom, doc: NodeId) -> bool {
    dom.children(doc)
        .any(|c| dom.get(c).is_some_and(|n| n.is_html("parsererror")))
}

fn element_name(node: &roxmltree::Node<'_, '_>) -> QualName {
    let source = node.document().input_text();
    let written = source.get(node.range().start + 1..).unwrap_or_default();
    let end = written
        .find(|c: char| c.is_ascii_whitespace() || matches!(c, '>' | '/'))
        .unwrap_or(written.len());
    let prefix = written[..end].split_once(':').map(|(p, _)| p.into());
    let tag = node.tag_name();
    QualName::new(
        prefix,
        tag.namespace().unwrap_or_default().into(),
        tag.name().into(),
    )
}

/// The attributes as written, the namespaces the element declares included.
fn attributes(node: &roxmltree::Node<'_, '_>) -> Vec<Attribute> {
    let source = node.document().input_text();
    let outer = node.parent_element();
    let declared = node.namespaces().filter(|n| {
        n.name() != Some("xml")
            && outer.and_then(|o| o.lookup_namespace_uri(n.name())) != Some(n.uri())
    });
    let mut out: Vec<Attribute> = declared
        .map(|n| {
            let (prefix, local) = match n.name() {
                Some(p) => (Some("xmlns".into()), p),
                None => (None, "xmlns"),
            };
            Attribute::named(QualName::new(prefix, ns!(xmlns), local.into()), n.uri())
        })
        .collect();
    out.extend(node.attributes().map(|a| {
        let prefix = source
            .get(a.range_qname())
            .and_then(|q| q.split_once(':'))
            .map(|(p, _)| p.into());
        let ns = a.namespace().unwrap_or_default();
        Attribute::named(QualName::new(prefix, ns.into(), a.name().into()), a.value())
    }));
    out
}

pub mod xml_serializer {
    use super::*;

    pub fn constructor(cx: &mut Cx<'_, '_, '_>) -> R<Obj> {
        Ok(cx.alloc(Iface::XMLSerializer, Slot::Serializer))
    }

    pub fn serialize_to_string(cx: &mut Cx<'_, '_, '_>, _this: Obj, root: Obj) -> R<String> {
        let id = root.node()?;
        let mut out = String::new();
        serialize(&cx.dom(), id, None, &mut out);
        Ok(out)
    }
}
