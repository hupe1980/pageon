//! `document.evaluate` and its objects (DOM §8). The expressions are those of
//! [`pageon_dom::XPath`].

use std::rc::Rc;

use pageon_dom::{NodeData, XPath, XPathError, XPathNode, XPathValue};

use crate::cv::{Cx, Error, Obj, R, Value};
use crate::generated::Iface;
use crate::realm::Slot;

const ANY: u16 = 0;
const NUMBER: u16 = 1;
const STRING: u16 = 2;
const BOOLEAN: u16 = 3;
const UNORDERED_ITERATOR: u16 = 4;
const ORDERED_ITERATOR: u16 = 5;
const UNORDERED_SNAPSHOT: u16 = 6;
const ORDERED_SNAPSHOT: u16 = 7;
const ANY_NODE: u16 = 8;
const FIRST_NODE: u16 = 9;

/// An `XPathResult`.
#[derive(Debug, Clone)]
pub struct ResultData {
    kind: u16,
    value: XPathValue,
    /// The next node of an iterator.
    next: usize,
    /// [`pageon_dom::Dom::node_edits`] when it was made: an iterator ends with a change.
    edits: u64,
}

impl ResultData {
    /// The nodes found.
    pub(crate) fn nodes(&self) -> impl Iterator<Item = pageon_dom::NodeId> + '_ {
        let list = match &self.value {
            XPathValue::Nodes(n) => n.as_slice(),
            _ => &[],
        };
        list.iter().map(|n| n.node)
    }
}

/// Parses an expression and asks the resolver for its prefixes.
fn parse(cx: &mut Cx<'_, '_, '_>, text: &str, resolver: Option<Value>) -> R<XPath> {
    let mut x = XPath::parse(text).map_err(|e| {
        let why = match e {
            XPathError::Syntax(why) => why,
            XPathError::Work => "it is too much work".into(),
        };
        Error::dom(
            "SyntaxError",
            format!("The string '{text}' is not a valid XPath expression: {why}."),
        )
    })?;
    let resolver = resolver.filter(|r| !cx.local(r).is_null_or_undefined());
    let mut urls = Vec::new();
    for p in x.prefixes() {
        let url = match &resolver {
            Some(r) => {
                let p = cx.text(p).into();
                match cx.call_interface(r, "lookupNamespaceURI", p)? {
                    Some(v) if !cx.local(&v).is_null_or_undefined() => {
                        let v = cx.local(&v);
                        Some(crate::cv::string(cx, v)?)
                    }
                    _ => None,
                }
            }
            None => None,
        };
        urls.push(url.ok_or_else(|| {
            Error::dom(
                "NamespaceError",
                format!("The string '{text}' contains unresolvable namespaces."),
            )
        })?);
    }
    x.bind(urls);
    Ok(x)
}

/// The node an expression starts at: an attribute too, but no fragment or doctype.
fn context(cx: &Cx<'_, '_, '_>, node: Obj) -> R<XPathNode> {
    if let Obj::Slab(id) = node
        && let Some(Slot::Attr(el, name)) = cx.st().slot(id)
        && let Some(n) = cx.dom().get(*el)
        && let Some(at) = n.attrs().iter().position(|a| a.qualified_name() == *name)
    {
        return Ok(XPathNode {
            node: *el,
            attr: Some(at),
        });
    }
    let n = node.node()?;
    match cx.dom().get(n).map(|x| &x.data) {
        None
        | Some(
            NodeData::DocumentFragment | NodeData::ShadowRoot { .. } | NodeData::Doctype { .. },
        ) => Err(Error::dom(
            "NotSupportedError",
            "The node provided is not a valid context node type.",
        )),
        Some(_) => Ok(n.into()),
    }
}

fn evaluate(cx: &mut Cx<'_, '_, '_>, x: &XPath, node: Obj, kind: u16) -> R<Obj> {
    let at = context(cx, node)?;
    let value = x.evaluate(&cx.dom(), at).map_err(|_| {
        Error::dom(
            "InvalidStateError",
            "The XPath expression asks for too much work.",
        )
    })?;
    let (kind, value) = {
        let dom = cx.dom();
        match (kind, value) {
            (ANY, v) => {
                let kind = match v {
                    XPathValue::Nodes(_) => UNORDERED_ITERATOR,
                    XPathValue::Number(_) => NUMBER,
                    XPathValue::Text(_) => STRING,
                    XPathValue::Bool(_) => BOOLEAN,
                };
                (kind, v)
            }
            (NUMBER, v) => (kind, XPathValue::Number(v.number(&dom))),
            (STRING, v) => (kind, XPathValue::Text(v.text(&dom))),
            (BOOLEAN, v) => (kind, XPathValue::Bool(v.bool())),
            (UNORDERED_ITERATOR..=FIRST_NODE, v @ XPathValue::Nodes(_)) => (kind, v),
            _ => {
                return Err(Error::Type(
                    "The result is not a node set, and therefore cannot be converted to the desired type."
                        .into(),
                ));
            }
        }
    };
    let edits = cx.dom().node_edits();
    let data = ResultData {
        kind,
        value,
        next: 0,
        edits,
    };
    Ok(cx.alloc(Iface::XPathResult, Slot::XPathResult(Box::new(data))))
}

/// The object of a node of a result.
fn object(cx: &mut Cx<'_, '_, '_>, n: XPathNode) -> Option<Obj> {
    let Some(at) = n.attr else {
        return cx.dom().get(n.node).map(|_| Obj::Node(n.node));
    };
    let name = cx.dom().get(n.node)?.attrs().get(at)?.qualified_name();
    Some(cx.alloc(Iface::Attr, Slot::Attr(n.node, name)))
}

/// What `Document` and `XPathEvaluator` share.
pub mod x_path_evaluator_base {
    use super::*;

    pub fn create_expression(
        cx: &mut Cx<'_, '_, '_>,
        _this: Obj,
        text: String,
        resolver: Option<Value>,
    ) -> R<Obj> {
        let x = parse(cx, &text, resolver)?;
        Ok(cx.alloc(Iface::XPathExpression, Slot::XPathExpression(Rc::new(x))))
    }

    pub fn create_ns_resolver(_cx: &mut Cx<'_, '_, '_>, _this: Obj, node: Obj) -> R<Obj> {
        Ok(node)
    }

    pub fn evaluate(
        cx: &mut Cx<'_, '_, '_>,
        _this: Obj,
        text: String,
        node: Obj,
        resolver: Option<Value>,
        kind: u16,
        _result: Option<Obj>,
    ) -> R<Obj> {
        if let Obj::Foreign(realm, n) = node {
            return crate::dom::adopt::there(cx, realm, |cx| {
                let x = parse(cx, &text, resolver)?;
                super::evaluate(cx, &x, Obj::Node(n), kind)
            });
        }
        let x = parse(cx, &text, resolver)?;
        super::evaluate(cx, &x, node, kind)
    }
}

/// `XPathEvaluator`.
pub mod x_path_evaluator {
    use super::*;

    pub fn constructor(cx: &mut Cx<'_, '_, '_>) -> R<Obj> {
        Ok(cx.alloc(Iface::XPathEvaluator, Slot::XPathEvaluator))
    }
}

/// `XPathExpression`.
pub mod x_path_expression {
    use super::*;

    pub fn evaluate(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        node: Obj,
        kind: u16,
        _result: Option<Obj>,
    ) -> R<Obj> {
        let id = this.slab()?;
        let x = match cx.st().slot(id) {
            Some(Slot::XPathExpression(x)) => x.clone(),
            _ => return Err(Error::Type("Illegal invocation".into())),
        };
        super::evaluate(cx, &x, node, kind)
    }
}

/// `XPathResult`.
pub mod x_path_result {
    use super::*;

    fn with<T>(cx: &Cx<'_, '_, '_>, this: Obj, f: impl FnOnce(&mut ResultData) -> R<T>) -> R<T> {
        let id = this.slab()?;
        match cx.realm.st.borrow_mut().slot_mut(id) {
            Some(Slot::XPathResult(r)) => f(r),
            _ => Err(Error::Type("Illegal invocation".into())),
        }
    }

    fn wrong<T>(what: &str) -> R<T> {
        Err(Error::Type(format!("The result type is not {what}.")))
    }

    fn node(cx: &mut Cx<'_, '_, '_>, n: Option<XPathNode>) -> Option<Obj> {
        n.and_then(|n| object(cx, n))
    }

    pub fn get_result_type(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<u16> {
        with(cx, this, |r| Ok(r.kind))
    }

    pub fn get_number_value(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        with(cx, this, |r| match r.value {
            XPathValue::Number(n) => Ok(n),
            _ => wrong("a number"),
        })
    }

    pub fn get_string_value(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        with(cx, this, |r| match &r.value {
            XPathValue::Text(t) => Ok(t.clone()),
            _ => wrong("a string"),
        })
    }

    pub fn get_boolean_value(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        with(cx, this, |r| match r.value {
            XPathValue::Bool(b) => Ok(b),
            _ => wrong("a boolean"),
        })
    }

    pub fn get_single_node_value(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        let n = with(cx, this, |r| match (&r.value, r.kind) {
            (XPathValue::Nodes(v), ANY_NODE | FIRST_NODE) => Ok(v.first().copied()),
            _ => wrong("a single node"),
        })?;
        Ok(node(cx, n))
    }

    pub fn get_invalid_iterator_state(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        let edits = cx.dom().node_edits();
        with(cx, this, |r| {
            Ok(matches!(r.kind, UNORDERED_ITERATOR | ORDERED_ITERATOR) && r.edits != edits)
        })
    }

    pub fn get_snapshot_length(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<u32> {
        with(cx, this, |r| match (&r.value, r.kind) {
            (XPathValue::Nodes(v), UNORDERED_SNAPSHOT | ORDERED_SNAPSHOT) => {
                Ok(u32::try_from(v.len()).unwrap_or(u32::MAX))
            }
            _ => wrong("a snapshot"),
        })
    }

    pub fn iterate_next(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        let edits = cx.dom().node_edits();
        let n = with(cx, this, |r| match (&r.value, r.kind) {
            (XPathValue::Nodes(_), UNORDERED_ITERATOR | ORDERED_ITERATOR) if r.edits != edits => {
                Err(Error::dom(
                    "InvalidStateError",
                    "The document has mutated since the result was returned.",
                ))
            }
            (XPathValue::Nodes(v), UNORDERED_ITERATOR | ORDERED_ITERATOR) => {
                r.next += 1;
                Ok(v.get(r.next - 1).copied())
            }
            _ => wrong("an iterator"),
        })?;
        Ok(node(cx, n))
    }

    pub fn snapshot_item(cx: &mut Cx<'_, '_, '_>, this: Obj, index: u32) -> R<Option<Obj>> {
        let n = with(cx, this, |r| match (&r.value, r.kind) {
            (XPathValue::Nodes(v), UNORDERED_SNAPSHOT | ORDERED_SNAPSHOT) => {
                Ok(v.get(index as usize).copied())
            }
            _ => wrong("a snapshot"),
        })?;
        Ok(node(cx, n))
    }
}
