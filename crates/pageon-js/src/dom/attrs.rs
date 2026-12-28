//! Attributes as nodes.
//!
//! An `Attr` names an attribute of an element. One that belongs to no element has a holder of
//! its own, an element no script can reach or make.

use html5ever::QualName;
use pageon_dom::{Attribute, NodeId};

use super::gone;
use crate::cv::{Cx, Error, Obj, R};
use crate::generated::Iface;
use crate::realm::Slot;

/// The local name of a holder: no valid element name.
const HOLDER: &str = "#attribute";

/// The element and the name of an attribute, if the object is one.
pub(crate) fn of(cx: &Cx<'_, '_, '_>, this: Obj) -> Option<(NodeId, String)> {
    let Obj::Slab(id) = this else { return None };
    match cx.st().slot(id) {
        Some(Slot::Attr(el, name)) => Some((*el, name.clone())),
        _ => None,
    }
}

/// The URL of an attribute's namespace (empty: none).
pub(crate) fn ns_of(a: &Attribute) -> &str {
    &a.qual_name().ns
}

fn parts(cx: &Cx<'_, '_, '_>, this: Obj) -> R<(NodeId, String)> {
    of(cx, this).ok_or_else(|| Error::Type("Illegal invocation".into()))
}

/// The attribute itself, while its element has it.
fn read(cx: &Cx<'_, '_, '_>, el: NodeId, name: &str) -> Option<Attribute> {
    let dom = cx.dom();
    let attrs = dom.get(el)?.attrs();
    attrs.iter().find(|a| a.qualified_name() == name).cloned()
}

fn is_holder(cx: &Cx<'_, '_, '_>, el: NodeId) -> bool {
    cx.dom().get(el).and_then(|n| n.local_name()) == Some(HOLDER)
}

/// The attribute `name` of an element.
pub(crate) fn node(cx: &mut Cx<'_, '_, '_>, el: NodeId, name: String) -> Obj {
    cx.alloc(Iface::Attr, Slot::Attr(el, name))
}

/// A holder with this attribute.
fn hold(cx: &Cx<'_, '_, '_>, attr: Attribute) -> NodeId {
    let name = QualName::new(None, html5ever::ns!(), HOLDER.into());
    super::create_named(&mut cx.dom_mut(), name, vec![attr])
}

/// An attribute of no element.
pub(crate) fn create(cx: &mut Cx<'_, '_, '_>, name: QualName) -> Obj {
    let attr = Attribute::named(name, "");
    let name = attr.qualified_name();
    let el = hold(cx, attr);
    node(cx, el, name)
}

/// A copy, of no element.
pub(crate) fn copy(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
    let (el, name) = parts(cx, this)?;
    let attr = read(cx, el, &name).unwrap_or_else(|| Attribute::new(&name, ""));
    let el = hold(cx, attr);
    Ok(node(cx, el, name))
}

/// Whether two attributes have the same name and value.
pub(crate) fn equal(cx: &Cx<'_, '_, '_>, a: Obj, b: Obj) -> bool {
    let get = |o| of(cx, o).and_then(|(el, name)| read(cx, el, &name));
    matches!((get(a), get(b)), (Some(a), Some(b))
        if a.value == b.value && a.local_name() == b.local_name() && ns_of(&a) == ns_of(&b))
}

/// Points an `Attr` at another element.
fn point(cx: &Cx<'_, '_, '_>, this: Obj, el: NodeId) -> R<()> {
    let id = this.slab()?;
    if let Some(Slot::Attr(at, _)) = cx.realm.st.borrow_mut().slot_mut(id) {
        *at = el;
    }
    Ok(())
}

/// Takes the attribute from its element: `this` keeps its name and value.
pub(crate) fn take(cx: &Cx<'_, '_, '_>, this: Obj, el: NodeId, name: &str) -> R<()> {
    let Some(attr) = read(cx, el, name) else {
        return Ok(());
    };
    let (ns, local) = (ns_of(&attr).to_string(), attr.local_name().to_string());
    let holder = hold(cx, attr);
    cx.dom_mut()
        .remove_attr_ns(el, &ns, &local)
        .map_err(|_| gone())?;
    point(cx, this, holder)
}

/// Gives the attribute to an element: the one it had by that name, of no element now.
pub(crate) fn give(cx: &mut Cx<'_, '_, '_>, this: Obj, el: NodeId) -> R<Option<Obj>> {
    let (from, name) =
        of(cx, this).ok_or_else(|| Error::Type("The parameter is not of type 'Attr'.".into()))?;
    if from == el {
        return Ok(Some(this));
    }
    if !is_holder(cx, from) {
        return Err(Error::dom(
            "InUseAttributeError",
            "The node provided is an attribute node that is already an attribute of another Element; attribute nodes must be explicitly cloned.",
        ));
    }
    let attr = read(cx, from, &name).ok_or_else(gone)?;
    let old = {
        let dom = cx.dom();
        dom.get(el).and_then(|n| {
            let same =
                |a: &&Attribute| a.local_name() == attr.local_name() && ns_of(a) == ns_of(&attr);
            n.attrs().iter().find(same).cloned()
        })
    };
    let old = old.map(|old| {
        let name = old.qualified_name();
        let at = hold(cx, old);
        node(cx, at, name)
    });
    cx.dom_mut()
        .set_attr_named(el, attr.qual_name().clone(), &attr.value)
        .map_err(|_| gone())?;
    point(cx, this, el)?;
    Ok(old)
}

/// The namespace a prefix has at an element (`None`: the default one).
pub(crate) fn namespace(cx: &Cx<'_, '_, '_>, at: NodeId, prefix: Option<&str>) -> Option<String> {
    match prefix {
        Some("xml") => return Some(html5ever::ns!(xml).to_string()),
        Some("xmlns") => return Some(html5ever::ns!(xmlns).to_string()),
        _ => {}
    }
    let dom = cx.dom();
    let mut next = Some(at);
    while let Some(n) = next.and_then(|id| dom.get(id)) {
        let pageon_dom::NodeData::Element { name, attrs, .. } = &n.data else {
            return None;
        };
        if !name.ns.is_empty() && name.prefix.as_deref() == prefix {
            return Some(name.ns.to_string());
        }
        let declares = |a: &&Attribute| {
            let q = a.qual_name();
            q.ns == html5ever::ns!(xmlns)
                && match prefix {
                    Some(p) => q.prefix.as_deref() == Some("xmlns") && *q.local == *p,
                    None => q.prefix.is_none() && &*q.local == "xmlns",
                }
        };
        if let Some(a) = attrs.iter().find(declares) {
            return Some(a.value.clone()).filter(|v| !v.is_empty());
        }
        next = next.and_then(|id| dom.parent(id));
    }
    None
}

/// The prefix a namespace has at an element.
pub(crate) fn prefix(cx: &Cx<'_, '_, '_>, at: NodeId, ns: &str) -> Option<String> {
    let dom = cx.dom();
    let mut next = Some(at);
    while let Some(n) = next.and_then(|id| dom.get(id)) {
        let pageon_dom::NodeData::Element { name, attrs, .. } = &n.data else {
            return None;
        };
        if *name.ns == *ns
            && let Some(p) = &name.prefix
        {
            return Some(p.to_string());
        }
        let declares =
            |a: &&Attribute| a.qual_name().prefix.as_deref() == Some("xmlns") && a.value == ns;
        if let Some(a) = attrs.iter().find(declares) {
            return Some(a.local_name().to_string());
        }
        next = next.and_then(|id| dom.parent(id));
    }
    None
}

/// `Attr`.
pub mod attr {
    use super::*;

    pub fn get_namespace_uri(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<String>> {
        let (el, name) = parts(cx, this)?;
        Ok(read(cx, el, &name)
            .map(|a| ns_of(&a).to_string())
            .filter(|u| !u.is_empty()))
    }

    pub fn get_prefix(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<String>> {
        let (el, name) = parts(cx, this)?;
        Ok(
            read(cx, el, &name)
                .and_then(|a| a.qual_name().prefix.as_ref().map(ToString::to_string)),
        )
    }

    pub fn get_local_name(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        let (el, name) = parts(cx, this)?;
        Ok(read(cx, el, &name).map_or(name, |a| a.local_name().to_string()))
    }

    pub fn get_name(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        Ok(parts(cx, this)?.1)
    }

    pub fn get_value(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        let (el, name) = parts(cx, this)?;
        Ok(read(cx, el, &name).map(|a| a.value).unwrap_or_default())
    }

    pub fn set_value(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        let (el, name) = parts(cx, this)?;
        match read(cx, el, &name) {
            Some(a) => cx
                .dom_mut()
                .set_attr_named(el, a.qual_name().clone(), &v)
                .map_err(|_| gone()),
            None => Ok(()),
        }
    }

    pub fn get_owner_element(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        let el = parts(cx, this)?.0;
        Ok((!is_holder(cx, el)).then_some(Obj::Node(el)))
    }

    pub fn get_specified(_cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<bool> {
        Ok(true)
    }
}
