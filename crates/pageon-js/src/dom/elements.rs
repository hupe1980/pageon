//! Element, HTMLElement and the element mixins.

use pageon_dom::{NodeData, NodeId};

use super::{detach, gone, insert, parse_fragment_into};
use crate::cv::{Cx, Error, Obj, R, Value};
use crate::generated::{FocusOptions, Iface, ScrollToOptions};
use crate::realm::{Coll, Slot};

fn is_html(cx: &Cx<'_, '_, '_>, id: NodeId) -> bool {
    cx.dom()
        .get(id)
        .is_some_and(|n| n.namespace() == Some(pageon_dom::Namespace::Html))
}

/// Attribute names are lowercased on HTML elements (HTML documents).
fn attr_name(cx: &Cx<'_, '_, '_>, id: NodeId, name: &str) -> String {
    if is_html(cx, id) {
        name.to_ascii_lowercase()
    } else {
        name.to_string()
    }
}

pub(super) fn valid_name(name: &str) -> R<()> {
    let bad = name.is_empty()
        || name
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '>' | '/' | '=' | '<' | '\0'));
    if bad {
        return Err(Error::dom(
            "InvalidCharacterError",
            format!("'{name}' is not a valid attribute name."),
        ));
    }
    Ok(())
}

/// The box of an element, if it has one.
/// An element's border box relative to the viewport (`getBoundingClientRect`).
pub(crate) fn rect(cx: &Cx<'_, '_, '_>, id: NodeId) -> Option<pageon_layout::Rect> {
    let layout = cx.realm.layout();
    layout.client_rect(id)
}

/// An element's border box where nothing is scrolled or transformed.
fn offset_box(cx: &Cx<'_, '_, '_>, id: NodeId) -> Option<pageon_layout::Rect> {
    cx.realm.layout().offset_box(id)
}

/// Whether an element is shown without a box of its own (`display: contents`).
fn boxless(layout: &pageon_layout::Layout, id: NodeId) -> bool {
    layout.style(id, "display").as_deref() == Some("contents")
}

/// A computed style length in px.
pub(crate) fn px(cx: &Cx<'_, '_, '_>, id: NodeId, prop: &str) -> f64 {
    let layout = cx.realm.layout();
    layout
        .style(id, prop)
        .and_then(|v| v.trim_end_matches("px").parse::<f64>().ok())
        .unwrap_or(0.0)
}

/// `Element`.
pub mod element {
    use super::*;

    pub use crate::dom::shadow::element_shadow::{attach_shadow, get_shadow_root};

    pub fn get_slot(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        let id = this.node()?;
        Ok(cx
            .dom()
            .get(id)
            .and_then(|n| n.attr("slot").map(str::to_string))
            .unwrap_or_default())
    }

    pub fn set_slot(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        let id = this.node()?;
        cx.dom_mut()
            .set_attr(id, "slot", &v)
            .map_err(|_| Error::Type("Illegal invocation".into()))
    }

    /// `tagName` of a node: uppercase for HTML elements.
    pub fn tag_name(n: &pageon_dom::Node) -> String {
        let NodeData::Element { name, .. } = &n.data else {
            return String::new();
        };
        let q = match &name.prefix {
            Some(p) => format!("{}:{}", p, name.local),
            None => name.local.to_string(),
        };
        if n.namespace() == Some(pageon_dom::Namespace::Html) {
            q.to_ascii_uppercase()
        } else {
            q
        }
    }

    pub fn get_namespace_uri(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<String>> {
        let dom = cx.dom();
        let ns = dom.get(this.node()?).map(|n| n.namespace_url());
        Ok(ns.filter(|u| !u.is_empty()).map(str::to_string))
    }

    pub fn get_prefix(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<String>> {
        Ok(match cx.dom().get(this.node()?).map(|n| &n.data) {
            Some(NodeData::Element { name, .. }) => name.prefix.as_ref().map(ToString::to_string),
            _ => None,
        })
    }

    pub fn get_local_name(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        Ok(cx
            .dom()
            .get(this.node()?)
            .and_then(|n| n.local_name())
            .unwrap_or_default()
            .to_string())
    }

    pub fn get_tag_name(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        Ok(cx.dom().get(this.node()?).map(tag_name).unwrap_or_default())
    }

    pub fn get_id(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        Ok(cx
            .dom()
            .get(this.node()?)
            .and_then(|n| n.attr("id"))
            .unwrap_or_default()
            .to_string())
    }

    pub fn set_id(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        cx.dom_mut()
            .set_attr(this.node()?, "id", &v)
            .map_err(|_| gone())
    }

    pub fn get_class_name(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        Ok(cx
            .dom()
            .get(this.node()?)
            .and_then(|n| n.attr("class"))
            .unwrap_or_default()
            .to_string())
    }

    pub fn set_class_name(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        cx.dom_mut()
            .set_attr(this.node()?, "class", &v)
            .map_err(|_| gone())
    }

    pub fn get_class_list(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        let id = this.node()?;
        Ok(super::super::same(
            cx,
            id,
            "classList",
            Iface::DOMTokenList,
            Slot::TokenList(id, "class"),
        ))
    }

    pub fn get_part(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        let id = this.node()?;
        let slot = Slot::TokenList(id, "part");
        Ok(super::super::same(
            cx,
            id,
            "part",
            Iface::DOMTokenList,
            slot,
        ))
    }

    pub fn set_pointer_capture(cx: &mut Cx<'_, '_, '_>, this: Obj, pointer: i32) -> R<()> {
        crate::dom::pointer::set(cx, this.node()?, pointer)
    }

    pub fn release_pointer_capture(cx: &mut Cx<'_, '_, '_>, this: Obj, pointer: i32) -> R<()> {
        crate::dom::pointer::release(cx, this.node()?, pointer)
    }

    pub fn has_pointer_capture(cx: &mut Cx<'_, '_, '_>, this: Obj, pointer: i32) -> R<bool> {
        Ok(crate::dom::pointer::has(cx, this.node()?, pointer))
    }

    pub fn get_html(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        options: crate::generated::GetHTMLOptions,
    ) -> R<String> {
        crate::dom::shadow::html_of(cx, this.node()?, options)
    }

    /// `innerHTML = html` that also attaches the shadow roots written in it.
    pub fn set_html_unsafe(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        html: String,
        _options: crate::cv::Value,
    ) -> R<()> {
        set_inner_html(cx, this, html)?;
        crate::dom::shadow::attach_written(cx, this.node()?)
    }

    pub fn get_attributes(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        let id = this.node()?;
        Ok(super::super::same(
            cx,
            id,
            "attributes",
            Iface::NamedNodeMap,
            Slot::NamedNodeMap(id),
        ))
    }

    pub fn has_attributes(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        Ok(cx
            .dom()
            .get(this.node()?)
            .is_some_and(|n| !n.attrs().is_empty()))
    }

    pub fn get_attribute_names(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Vec<String>> {
        Ok(cx
            .dom()
            .get(this.node()?)
            .map(|n| {
                n.attrs()
                    .iter()
                    .map(pageon_dom::Attribute::qualified_name)
                    .collect()
            })
            .unwrap_or_default())
    }

    pub fn get_attribute(cx: &mut Cx<'_, '_, '_>, this: Obj, name: String) -> R<Option<String>> {
        let id = this.node()?;
        let name = attr_name(cx, id, &name);
        let dom = cx.dom();
        Ok(dom
            .get(id)
            .and_then(|n| n.attrs().iter().find(|a| a.qualified_name() == name))
            .map(|a| a.value.clone()))
    }

    pub fn get_attribute_ns(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        ns: Option<String>,
        local: String,
    ) -> R<Option<String>> {
        Ok(cx
            .dom()
            .get(this.node()?)
            .and_then(|n| n.attr_ns(ns.as_deref().unwrap_or_default(), &local))
            .map(str::to_string))
    }

    pub fn set_attribute(cx: &mut Cx<'_, '_, '_>, this: Obj, name: String, value: String) -> R<()> {
        valid_name(&name)?;
        let id = this.node()?;
        let name = attr_name(cx, id, &name);
        cx.dom_mut().set_attr(id, &name, &value).map_err(|_| gone())
    }

    pub fn set_attribute_ns(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        ns: Option<String>,
        name: String,
        value: String,
    ) -> R<()> {
        valid_name(&name)?;
        let name = super::super::documents::qualified(ns.as_deref(), &name);
        cx.dom_mut()
            .set_attr_named(this.node()?, name, &value)
            .map_err(|_| gone())
    }

    /// `getAttributeNode(name)`: the attribute as an `Attr`, or `null`.
    pub fn get_attribute_node(cx: &mut Cx<'_, '_, '_>, this: Obj, name: String) -> R<Option<Obj>> {
        let id = this.node()?;
        let name = attr_name(cx, id, &name);
        let present = cx.dom().get(id).is_some_and(|n| n.attr(&name).is_some());
        Ok(present.then(|| super::super::attrs::node(cx, id, name)))
    }

    pub fn get_attribute_node_ns(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        ns: Option<String>,
        local: String,
    ) -> R<Option<Obj>> {
        let id = this.node()?;
        let ns = ns.unwrap_or_default();
        let name = cx.dom().get(id).and_then(|n| {
            let mut all = n.attrs().iter();
            all.find(|a| a.local_name() == local && super::super::attrs::ns_of(a) == ns)
                .map(pageon_dom::Attribute::qualified_name)
        });
        Ok(name.map(|n| super::super::attrs::node(cx, id, n)))
    }

    /// `setAttributeNode(attr)`: the attribute it replaces, if any.
    pub fn set_attribute_node(cx: &mut Cx<'_, '_, '_>, this: Obj, attr: Obj) -> R<Option<Obj>> {
        super::super::attrs::give(cx, attr, this.node()?)
    }

    pub fn set_attribute_node_ns(cx: &mut Cx<'_, '_, '_>, this: Obj, attr: Obj) -> R<Option<Obj>> {
        set_attribute_node(cx, this, attr)
    }

    /// `removeAttributeNode(attr)`: removes the attribute `attr` names from this element
    /// (sanitizers such as DOMPurify remove attributes this way).
    pub fn remove_attribute_node(cx: &mut Cx<'_, '_, '_>, this: Obj, attr: Obj) -> R<Obj> {
        let id = this.node()?;
        let (owner, name) = super::super::attrs::of(cx, attr).ok_or_else(|| Error::Type("Failed to execute 'removeAttributeNode' on 'Element': parameter 1 is not of type 'Attr'.".into()))?;
        if owner != id {
            return Err(Error::dom(
                "NotFoundError",
                "Failed to execute 'removeAttributeNode' on 'Element': The node provided is owned by another element.",
            ));
        }
        super::super::attrs::take(cx, attr, id, &name)?;
        Ok(attr)
    }

    pub fn remove_attribute(cx: &mut Cx<'_, '_, '_>, this: Obj, name: String) -> R<()> {
        let id = this.node()?;
        let name = attr_name(cx, id, &name);
        cx.dom_mut().remove_attr(id, &name).map_err(|_| gone())
    }

    pub fn remove_attribute_ns(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        ns: Option<String>,
        local: String,
    ) -> R<()> {
        cx.dom_mut()
            .remove_attr_ns(this.node()?, ns.as_deref().unwrap_or_default(), &local)
            .map_err(|_| gone())
    }

    pub fn toggle_attribute(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        name: String,
        force: Option<bool>,
    ) -> R<bool> {
        valid_name(&name)?;
        let id = this.node()?;
        let name = attr_name(cx, id, &name);
        let has = cx.dom().get(id).is_some_and(|n| n.attr(&name).is_some());
        let want = force.unwrap_or(!has);
        if want && !has {
            cx.dom_mut().set_attr(id, &name, "").map_err(|_| gone())?;
        } else if !want && has {
            cx.dom_mut().remove_attr(id, &name).map_err(|_| gone())?;
        }
        Ok(want)
    }

    pub fn has_attribute(cx: &mut Cx<'_, '_, '_>, this: Obj, name: String) -> R<bool> {
        let id = this.node()?;
        let name = attr_name(cx, id, &name);
        Ok(cx
            .dom()
            .get(id)
            .is_some_and(|n| n.attrs().iter().any(|a| a.qualified_name() == name)))
    }

    pub fn has_attribute_ns(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        ns: Option<String>,
        local: String,
    ) -> R<bool> {
        Ok(cx.dom().get(this.node()?).is_some_and(|n| {
            n.attr_ns(ns.as_deref().unwrap_or_default(), &local)
                .is_some()
        }))
    }

    pub fn closest(cx: &mut Cx<'_, '_, '_>, this: Obj, selector: String) -> R<Option<Obj>> {
        let s = crate::select::parse(&selector)?;
        let (modals, defined) = super::super::sel_ctx(cx, &selector);
        let ctx = pageon_style::Page {
            top_layer: &modals,
            defined: &defined,
            linked: &[],
        };
        Ok(s.closest(&cx.dom(), this.node()?, ctx).map(Obj::Node))
    }

    pub fn matches(cx: &mut Cx<'_, '_, '_>, this: Obj, selector: String) -> R<bool> {
        let s = crate::select::parse(&selector)?;
        let (modals, defined) = super::super::sel_ctx(cx, &selector);
        let ctx = pageon_style::Page {
            top_layer: &modals,
            defined: &defined,
            linked: &[],
        };
        let id = this.node()?;
        Ok(s.matches(&cx.dom(), id, id, ctx))
    }

    pub fn webkit_matches_selector(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        selector: String,
    ) -> R<bool> {
        matches(cx, this, selector)
    }

    pub fn get_elements_by_tag_name(cx: &mut Cx<'_, '_, '_>, this: Obj, name: String) -> R<Obj> {
        Ok(cx.alloc(
            Iface::HTMLCollection,
            Slot::Collection(Coll::Tag(this.node()?, name)),
        ))
    }

    pub fn get_elements_by_tag_name_ns(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        ns: Option<String>,
        local: String,
    ) -> R<Obj> {
        Ok(cx.alloc(
            Iface::HTMLCollection,
            Slot::Collection(Coll::TagNs(this.node()?, ns, local)),
        ))
    }

    pub fn get_elements_by_class_name(cx: &mut Cx<'_, '_, '_>, this: Obj, names: String) -> R<Obj> {
        let classes = names.split_ascii_whitespace().map(str::to_string).collect();
        Ok(cx.alloc(
            Iface::HTMLCollection,
            Slot::Collection(Coll::Class(this.node()?, classes)),
        ))
    }

    fn adjacent(cx: &Cx<'_, '_, '_>, id: NodeId, position: &str, node: NodeId) -> R<bool> {
        let dom = cx.dom();
        let (parent, before) = match position.to_ascii_lowercase().as_str() {
            "beforebegin" => (dom.parent(id), Some(id)),
            "afterbegin" => (Some(id), dom.first_child(id)),
            "beforeend" => (Some(id), None),
            "afterend" => (dom.parent(id), dom.next_sibling(id)),
            _ => {
                return Err(Error::dom(
                    "SyntaxError",
                    format!("'{position}' is not a valid position."),
                ));
            }
        };
        drop(dom);
        let Some(parent) = parent else {
            return Ok(false);
        };
        insert(cx, parent, node, before.filter(|&b| b != node))?;
        Ok(true)
    }

    pub fn insert_adjacent_element(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        position: String,
        el: Obj,
    ) -> R<Option<Obj>> {
        let new = super::super::adopt::node(cx, el)?;
        Ok(adjacent(cx, this.node()?, &position, new)?.then_some(el))
    }

    pub fn insert_adjacent_text(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        position: String,
        text: String,
    ) -> R<()> {
        let t = cx.dom_mut().create(NodeData::Text(text));
        adjacent(cx, this.node()?, &position, t).map(|_| ())
    }

    pub fn insert_adjacent_html(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        position: String,
        html: String,
    ) -> R<()> {
        let id = this.node()?;
        let context_el = match position.to_ascii_lowercase().as_str() {
            "beforebegin" | "afterend" => cx.dom().parent(id).unwrap_or(id),
            _ => id,
        };
        let (local, svg) = context_of(cx, context_el);
        let nodes = parse_fragment_into(cx, &local, svg, &html);
        let frag = cx.dom_mut().create(NodeData::DocumentFragment);
        for n in nodes {
            cx.dom_mut().append(frag, n).map_err(|_| gone())?;
        }
        adjacent(cx, id, &position, frag).map(|_| ())
    }

    pub(crate) fn context_of(cx: &Cx<'_, '_, '_>, id: NodeId) -> (String, bool) {
        let dom = cx.dom();
        let n = dom.get(id);
        let local = n.and_then(|n| n.local_name()).unwrap_or("body").to_string();
        let svg = n.is_some_and(|n| n.namespace() == Some(pageon_dom::Namespace::Svg));
        (local, svg)
    }

    pub fn get_inner_html(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        Ok(cx.dom().inner_html(this.node()?))
    }

    pub fn set_inner_html(cx: &mut Cx<'_, '_, '_>, this: Obj, html: String) -> R<()> {
        let id = this.node()?;
        let holder = match cx.dom().get(id).map(|n| &n.data) {
            Some(NodeData::Element {
                template_contents: Some(t),
                ..
            }) => *t,
            _ => id,
        };
        let (local, svg) = context_of(cx, id);
        let nodes = parse_fragment_into(cx, &local, svg, &html);
        let kids: Vec<NodeId> = cx.dom().children(holder).collect();
        for k in kids {
            detach(cx, k)?;
        }
        for n in nodes {
            insert(cx, holder, n, None)?;
        }
        Ok(())
    }

    pub fn get_outer_html(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        Ok(cx.dom().to_html(this.node()?))
    }

    pub fn set_outer_html(cx: &mut Cx<'_, '_, '_>, this: Obj, html: String) -> R<()> {
        let id = this.node()?;
        let Some(parent) = cx.dom().parent(id) else {
            return Ok(());
        };
        if parent == cx.dom().root() {
            return Err(Error::dom(
                "NoModificationAllowedError",
                "The element's parent is the document.",
            ));
        }
        let (local, svg) = context_of(cx, parent);
        let nodes = parse_fragment_into(cx, &local, svg, &html);
        let next = cx.dom().next_sibling(id);
        detach(cx, id)?;
        for n in nodes {
            insert(cx, parent, n, next)?;
        }
        Ok(())
    }

    fn rect_obj(cx: &mut Cx<'_, '_, '_>, r: Option<pageon_layout::Rect>) -> Obj {
        let r = r.map_or([0.0; 4], |r| {
            [
                f64::from(r.x),
                f64::from(r.y),
                f64::from(r.width),
                f64::from(r.height),
            ]
        });
        cx.alloc(Iface::DOMRect, Slot::Rect(r))
    }

    /// `checkVisibility(options)` (CSSOM View): false without a box (`display: none`, or in
    /// such a subtree); then, if asked, false for an opacity of 0 on the element or an ancestor,
    /// or a `visibility` other than `visible`.
    pub fn check_visibility(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        o: crate::generated::CheckVisibilityOptions,
    ) -> R<bool> {
        let _c = crate::realm::cause("checkVisibility");
        let id = this.node()?;
        let layout = cx.realm.layout();
        if layout.visibility(id) == pageon_layout::Visibility::NotRendered || boxless(&layout, id) {
            return Ok(false);
        }
        if o.check_opacity || o.opacity_property {
            let dom = cx.dom();
            let transparent = std::iter::once(id).chain(dom.ancestors(id)).any(|n| {
                layout
                    .style(n, "opacity")
                    .and_then(|v| v.parse::<f32>().ok())
                    .is_some_and(|v| v == 0.0)
            });
            if transparent {
                return Ok(false);
            }
        }
        let hidden = (o.check_visibility_css || o.visibility_property)
            && layout
                .style(id, "visibility")
                .is_some_and(|v| v != "visible");
        Ok(!hidden)
    }

    /// A promise resolved at once: every scroll is instant.
    fn done(cx: &mut Cx<'_, '_, '_>) -> R<Value> {
        let r = v8::PromiseResolver::new(cx.scope).ok_or(Error::Terminated)?;
        let undefined = v8::undefined(cx.scope).into();
        r.resolve(cx.scope, undefined);
        let p = r.get_promise(cx.scope);
        Ok(cx.keep(p.into()))
    }

    /// `scrollIntoView(arg)`: `true` (or nothing) aligns the top, `false` the bottom;
    /// options choose `block` and `inline` (`start`, `center`, `end`, `nearest`).
    pub fn scroll_into_view(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        arg: crate::cv::OrBool<crate::generated::ScrollIntoViewOptions>,
    ) -> R<Value> {
        let _c = crate::realm::cause("scrollIntoView");
        let id = this.node()?;
        let (block, inline) = match &arg {
            crate::cv::OrBool::Bool(false) => ("end".to_string(), "nearest".to_string()),
            crate::cv::OrBool::Bool(true) => ("start".to_string(), "nearest".to_string()),
            crate::cv::OrBool::Dict(o) => (o.block.clone(), o.inline.clone()),
        };
        crate::dom::scroll::into_view(cx, id, &block, &inline, false);
        done(cx)
    }

    fn to(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        x: Option<f64>,
        y: Option<f64>,
        by: bool,
    ) -> R<Value> {
        let _c = crate::realm::cause("scrollTo");
        let id = this.node()?;
        let s = crate::dom::scroll::scroller_of(cx, id);
        let (ox, oy) = crate::dom::scroll::offset(cx, s);
        let (base_x, base_y) = if by { (ox, oy) } else { (0.0, 0.0) };
        let tx = x.map_or(ox, |v| base_x + finite(v));
        let ty = y.map_or(oy, |v| base_y + finite(v));
        crate::dom::scroll::set(cx, s, tx, ty);
        done(cx)
    }

    pub fn scroll(cx: &mut Cx<'_, '_, '_>, this: Obj, o: ScrollToOptions) -> R<Value> {
        to(cx, this, o.left, o.top, false)
    }

    pub fn scroll_x_y(cx: &mut Cx<'_, '_, '_>, this: Obj, x: f64, y: f64) -> R<Value> {
        to(cx, this, Some(x), Some(y), false)
    }

    pub fn scroll_to(cx: &mut Cx<'_, '_, '_>, this: Obj, o: ScrollToOptions) -> R<Value> {
        to(cx, this, o.left, o.top, false)
    }

    pub fn scroll_to_x_y(cx: &mut Cx<'_, '_, '_>, this: Obj, x: f64, y: f64) -> R<Value> {
        to(cx, this, Some(x), Some(y), false)
    }

    pub fn scroll_by(cx: &mut Cx<'_, '_, '_>, this: Obj, o: ScrollToOptions) -> R<Value> {
        to(cx, this, o.left, o.top, true)
    }

    pub fn scroll_by_x_y(cx: &mut Cx<'_, '_, '_>, this: Obj, x: f64, y: f64) -> R<Value> {
        to(cx, this, Some(x), Some(y), true)
    }

    pub fn get_bounding_client_rect(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        let _c = crate::realm::cause("getBoundingClientRect");
        let r = rect(cx, this.node()?);
        Ok(rect_obj(cx, r))
    }

    pub fn get_client_rects(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        let _c = crate::realm::cause("getClientRects");
        let id = this.node()?;
        let rs = cx.realm.layout().client_rects(id);
        Ok(crate::dom::ranges::rect_list(cx, &rs))
    }

    fn is_root_element(cx: &Cx<'_, '_, '_>, id: NodeId) -> bool {
        let dom = cx.dom();
        dom.parent(id) == Some(dom.root())
    }

    fn viewport(cx: &Cx<'_, '_, '_>) -> (i32, i32) {
        cx.realm.fit_window();
        let v = cx.st().viewport;
        (
            i32::try_from(v.width).unwrap_or(0),
            i32::try_from(v.height).unwrap_or(0),
        )
    }

    pub fn get_client_width(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<i32> {
        let _c = crate::realm::cause("clientWidth");
        let id = this.node()?;
        if is_root_element(cx, id) {
            return Ok(viewport(cx).0);
        }
        let Some(r) = offset_box(cx, id) else {
            return Ok(0);
        };
        Ok(
            (f64::from(r.width)
                - px(cx, id, "border-left-width")
                - px(cx, id, "border-right-width"))
            .max(0.0) as i32,
        )
    }

    pub fn get_client_height(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<i32> {
        let _c = crate::realm::cause("clientHeight");
        let id = this.node()?;
        if is_root_element(cx, id) {
            return Ok(viewport(cx).1);
        }
        let Some(r) = offset_box(cx, id) else {
            return Ok(0);
        };
        Ok((f64::from(r.height)
            - px(cx, id, "border-top-width")
            - px(cx, id, "border-bottom-width"))
        .max(0.0) as i32)
    }

    pub fn get_client_top(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<i32> {
        Ok(border_inset(cx, this.node()?, "border-top-width"))
    }

    pub fn get_client_left(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<i32> {
        Ok(border_inset(cx, this.node()?, "border-left-width"))
    }

    /// `clientTop`/`clientLeft`: the border's width, from the styles alone (border widths do
    /// not depend on layout, so no layout runs); 0 for an element without a box or with an
    /// inline one, as in browsers.
    fn border_inset(cx: &Cx<'_, '_, '_>, id: NodeId, prop: &str) -> i32 {
        let _c = crate::realm::cause("clientTop");
        let width = cx.realm.with_styles(|dom, styler| {
            if !styler.rendered(dom, id) {
                return None;
            }
            let display = styler.value(dom, id, "display")?;
            if matches!(&*display, "contents" | "inline") {
                return None;
            }
            let width = styler.value(dom, id, prop)?;
            width.trim_end_matches("px").parse::<f64>().ok()
        });
        width.flatten().map_or(0, |v| v as i32)
    }

    /// The content size: the client size plus how far it scrolls (the document's size for the
    /// document element).
    pub fn get_scroll_width(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<i32> {
        let _c = crate::realm::cause("scrollWidth");
        let id = this.node()?;
        let s = crate::dom::scroll::scroller_of(cx, id);
        let (mx, _) = crate::dom::scroll::range(cx, s);
        Ok(get_client_width(cx, this)? + mx.round() as i32)
    }

    pub fn get_scroll_height(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<i32> {
        let _c = crate::realm::cause("scrollHeight");
        let id = this.node()?;
        let s = crate::dom::scroll::scroller_of(cx, id);
        let (_, my) = crate::dom::scroll::range(cx, s);
        Ok(get_client_height(cx, this)? + my.round() as i32)
    }

    pub fn get_scroll_top(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        let _c = crate::realm::cause("scrollTop");
        let s = crate::dom::scroll::scroller_of(cx, this.node()?);
        Ok(crate::dom::scroll::offset(cx, s).1)
    }

    pub fn set_scroll_top(cx: &mut Cx<'_, '_, '_>, this: Obj, v: f64) -> R<()> {
        let _c = crate::realm::cause("scrollTop=");
        let s = crate::dom::scroll::scroller_of(cx, this.node()?);
        let (x, _) = crate::dom::scroll::offset(cx, s);
        crate::dom::scroll::set(cx, s, x, finite(v));
        Ok(())
    }

    pub fn get_scroll_left(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        let _c = crate::realm::cause("scrollLeft");
        let s = crate::dom::scroll::scroller_of(cx, this.node()?);
        Ok(crate::dom::scroll::offset(cx, s).0)
    }

    pub fn set_scroll_left(cx: &mut Cx<'_, '_, '_>, this: Obj, v: f64) -> R<()> {
        let _c = crate::realm::cause("scrollLeft=");
        let s = crate::dom::scroll::scroller_of(cx, this.node()?);
        let (_, y) = crate::dom::scroll::offset(cx, s);
        crate::dom::scroll::set(cx, s, finite(v), y);
        Ok(())
    }

    /// Non-finite scroll values are 0 (CSSOM View's "normalize non-finite values").
    fn finite(v: f64) -> f64 {
        if v.is_finite() { v } else { 0.0 }
    }
}

/// The `ElementCSSInlineStyle` mixin.
pub mod element_css_inline_style {
    use super::*;

    pub fn get_style(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        let id = this.node()?;
        Ok(super::super::same(
            cx,
            id,
            "style",
            Iface::CSSStyleProperties,
            Slot::Style(id),
        ))
    }
}

/// `HTMLElement`.
pub mod html_element {
    use super::*;

    /// `attachInternals()`.
    pub fn attach_internals(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        crate::dom::internals::attach(cx, this.node()?)
    }

    pub fn get_inner_text(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        Ok(crate::dom::inner_text::read(cx, this.node()?))
    }

    pub fn set_inner_text(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        let id = this.node()?;
        if !v.contains(['\n', '\r']) {
            return super::super::node::replace_with_text(cx, id, &v);
        }
        // Lines are text nodes with a `<br>` between them.
        super::super::node::replace_with_text(cx, id, "")?;
        let v = v.replace("\r\n", "\n");
        let mut added = Vec::new();
        for (i, line) in v.split(['\n', '\r']).enumerate() {
            if i > 0 {
                added.push(crate::dom::editing::new_element(cx, "br"));
            }
            if !line.is_empty() {
                let text = NodeData::Text(line.to_string());
                added.push(cx.dom_mut().create(text));
            }
        }
        for &n in &added {
            cx.dom_mut().append(id, n).map_err(|_| gone())?;
        }
        crate::modules::inserted(cx, &added);
        Ok(())
    }

    pub fn get_hidden(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Value>> {
        let v = cx
            .dom()
            .get(this.node()?)
            .and_then(|n| n.attr("hidden").map(str::to_string));
        let js: v8::Local<v8::Value> = match v {
            Some(s) if s.eq_ignore_ascii_case("until-found") => cx.str("until-found").into(),
            Some(_) => v8::Boolean::new(cx.scope, true).into(),
            None => v8::Boolean::new(cx.scope, false).into(),
        };
        Ok(Some(cx.keep(js)))
    }

    pub fn set_hidden(cx: &mut Cx<'_, '_, '_>, this: Obj, v: Option<Value>) -> R<()> {
        let id = this.node()?;
        let on = v.is_some_and(|v| {
            let l = cx.local(&v);
            l.boolean_value(cx.scope)
        });
        if on {
            cx.dom_mut().set_attr(id, "hidden", "")
        } else {
            cx.dom_mut().remove_attr(id, "hidden")
        }
        .map_err(|_| gone())
    }

    pub fn click(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<()> {
        crate::dom::event_target::click(cx, this.node()?)
    }

    fn attr_of(cx: &Cx<'_, '_, '_>, id: NodeId, name: &str) -> Option<String> {
        cx.dom()
            .get(id)
            .and_then(|n| n.attr(name).map(str::to_ascii_lowercase))
    }

    /// `dir`: `ltr`, `rtl`, `auto` or empty.
    pub fn get_dir(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        Ok(match attr_of(cx, this.node()?, "dir").as_deref() {
            Some(v @ ("ltr" | "rtl" | "auto")) => v.to_string(),
            _ => String::new(),
        })
    }

    pub fn set_dir(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        cx.dom_mut()
            .set_attr(this.node()?, "dir", &v)
            .map_err(|_| gone())
    }

    /// `draggable`: the attribute, else true for images and links.
    pub fn get_draggable(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        let id = this.node()?;
        Ok(match attr_of(cx, id, "draggable").as_deref() {
            Some("true") => true,
            Some("false") => false,
            _ => cx
                .dom()
                .get(id)
                .is_some_and(|n| n.is_html("img") || (n.is_html("a") && n.attr("href").is_some())),
        })
    }

    pub fn set_draggable(cx: &mut Cx<'_, '_, '_>, this: Obj, v: bool) -> R<()> {
        cx.dom_mut()
            .set_attr(this.node()?, "draggable", if v { "true" } else { "false" })
            .map_err(|_| gone())
    }

    /// The nearest `attr` on the element or an ancestor: `Some(true)` for `on`/empty values,
    /// `Some(false)` for `off`, `None` when none says.
    fn inherited(
        cx: &Cx<'_, '_, '_>,
        id: NodeId,
        attr: &str,
        on: &[&str],
        off: &str,
    ) -> Option<bool> {
        let dom = cx.dom();
        let mut cur = Some(id);
        while let Some(c) = cur {
            if let Some(v) = dom.get(c).and_then(|n| n.attr(attr)) {
                let v = v.to_ascii_lowercase();
                if on.contains(&v.as_str()) {
                    return Some(true);
                }
                if v == off {
                    return Some(false);
                }
            }
            cur = dom.parent(c);
        }
        None
    }

    /// `spellcheck`: inherited, true by default (as in Chrome).
    pub fn get_spellcheck(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        Ok(inherited(cx, this.node()?, "spellcheck", &["", "true"], "false").unwrap_or(true))
    }

    pub fn set_spellcheck(cx: &mut Cx<'_, '_, '_>, this: Obj, v: bool) -> R<()> {
        cx.dom_mut()
            .set_attr(this.node()?, "spellcheck", if v { "true" } else { "false" })
            .map_err(|_| gone())
    }

    /// `translate`: inherited, true by default.
    pub fn get_translate(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        Ok(inherited(cx, this.node()?, "translate", &["", "yes"], "no").unwrap_or(true))
    }

    pub fn set_translate(cx: &mut Cx<'_, '_, '_>, this: Obj, v: bool) -> R<()> {
        cx.dom_mut()
            .set_attr(this.node()?, "translate", if v { "yes" } else { "no" })
            .map_err(|_| gone())
    }

    /// `popover`: `auto`, `manual`, `hint`, or null without the attribute.
    pub fn get_popover(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<String>> {
        Ok(crate::dom::popover::state(cx, this.node()?).map(str::to_string))
    }

    pub fn set_popover(cx: &mut Cx<'_, '_, '_>, this: Obj, v: Option<String>) -> R<()> {
        let id = this.node()?;
        match v {
            Some(v) => cx.dom_mut().set_attr(id, "popover", &v),
            None => cx.dom_mut().remove_attr(id, "popover"),
        }
        .map_err(|_| gone())
    }

    pub fn show_popover(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        options: crate::generated::ShowPopoverOptions,
    ) -> R<()> {
        let source = options.source.and_then(|o| o.node().ok());
        crate::dom::popover::show(cx, this.node()?, true, source)
    }

    pub fn hide_popover(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<()> {
        let id = this.node()?;
        if crate::dom::popover::state(cx, id).is_none() {
            return Err(crate::cv::Error::dom(
                "NotSupportedError",
                "The element is not a popover.",
            ));
        }
        crate::dom::popover::hide(cx, id, None)
    }

    /// `outerText`: reads as `innerText`.
    pub fn get_outer_text(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        get_inner_text(cx, this)
    }

    /// Setting `outerText` replaces the element with a text node.
    pub fn set_outer_text(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        let id = this.node()?;
        let Some(parent) = cx.dom().parent(id) else {
            return Err(crate::cv::Error::Dom(
                "NoModificationAllowedError",
                "the element has no parent".into(),
            ));
        };
        let t = cx.dom_mut().create(pageon_dom::NodeData::Text(v));
        cx.dom_mut()
            .insert_before(parent, t, id)
            .map_err(|_| gone())?;
        crate::dom::detach(cx, id)
    }

    /// The nearest positioned ancestor, or the body.
    fn offset_parent(cx: &Cx<'_, '_, '_>, id: NodeId) -> Option<NodeId> {
        let layout = cx.realm.layout();
        if layout.visibility(id) == pageon_layout::Visibility::NotRendered || boxless(&layout, id) {
            return None;
        }
        let dom = cx.dom();
        if dom.get(id).is_some_and(|n| n.is_html("body")) {
            return None;
        }
        // A box fixed to the viewport has none; what holds a fixed box is one.
        let fixed = layout.style(id, "position").is_some_and(|p| p == "fixed");
        let mut cur = dom.parent(id);
        while let Some(c) = cur {
            let Some(n) = dom.get(c) else { break };
            let holds = || {
                ["transform", "filter", "perspective"]
                    .iter()
                    .any(|p| layout.style(c, p).is_some_and(|v| v != "none"))
            };
            if fixed {
                if holds() {
                    return Some(c);
                }
                cur = dom.parent(c);
                continue;
            }
            if n.is_html("body") {
                return Some(c);
            }
            if super::super::is_element(&dom, c) {
                let pos = layout.style(c, "position").unwrap_or_default();
                if pos != "static" && !pos.is_empty()
                    || n.is_html("td")
                    || n.is_html("th")
                    || n.is_html("table")
                    || holds()
                {
                    return Some(c);
                }
            }
            cur = dom.parent(c);
        }
        None
    }

    pub fn get_offset_parent(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        let _c = crate::realm::cause("offsetParent");
        Ok(offset_parent(cx, this.node()?).map(Obj::Node))
    }

    /// Relative to the padding box of the offset parent, whatever is scrolled or transformed;
    /// a body that is not positioned stands for the document.
    fn offset(cx: &Cx<'_, '_, '_>, id: NodeId) -> (f64, f64) {
        let layout = cx.realm.layout();
        let body = |id: NodeId| cx.dom().get(id).is_some_and(|n| n.is_html("body"));
        let Some(r) = layout.offset_box(id).filter(|_| !body(id)) else {
            return (0.0, 0.0);
        };
        let positioned = |p| layout.style(p, "position").is_some_and(|v| v != "static");
        match offset_parent(cx, id).filter(|&p| !body(p) || positioned(p)) {
            Some(p) => {
                let pr = layout.offset_box(p).unwrap_or_default();
                let border = |side| if body(p) { 0.0 } else { px(cx, p, side) };
                (
                    f64::from(r.x - pr.x) - border("border-left-width"),
                    f64::from(r.y - pr.y) - border("border-top-width"),
                )
            }
            None => (f64::from(r.x), f64::from(r.y)),
        }
    }

    pub fn get_offset_top(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<i32> {
        let _c = crate::realm::cause("offsetTop");
        Ok(offset(cx, this.node()?).1.round() as i32)
    }

    pub fn get_offset_left(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<i32> {
        let _c = crate::realm::cause("offsetLeft");
        Ok(offset(cx, this.node()?).0.round() as i32)
    }

    pub fn get_offset_width(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<i32> {
        let _c = crate::realm::cause("offsetWidth");
        Ok(offset_box(cx, this.node()?).map_or(0, |r| r.width.round() as i32))
    }

    pub fn get_offset_height(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<i32> {
        let _c = crate::realm::cause("offsetHeight");
        Ok(offset_box(cx, this.node()?).map_or(0, |r| r.height.round() as i32))
    }
}

/// The `HTMLOrSVGOrMathMLElement` mixin.
pub mod html_or_svg_or_math_ml_element {
    use super::*;

    pub fn get_dataset(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        let id = this.node()?;
        Ok(super::super::same(
            cx,
            id,
            "dataset",
            Iface::DOMStringMap,
            Slot::DataSet(id),
        ))
    }

    /// Whether an element can take the focus.
    pub(crate) fn takes_focus(dom: &pageon_dom::Dom, id: NodeId) -> bool {
        let Some(n) = dom.get(id) else { return false };
        if pageon_dom::forms::disabled(dom, id)
            || n.is_html("input")
                && n.attr("type")
                    .is_some_and(|t| t.eq_ignore_ascii_case("hidden"))
        {
            return false;
        }
        n.attr("tabindex")
            .and_then(pageon_dom::parse_integer)
            .is_some()
            || crate::dom::editing::editing_host(dom, id) == Some(id)
            // A link in an editor is text to edit.
            || n.link().is_some() && crate::dom::editing::editing_host(dom, id).is_none()
            || ["button", "input", "select", "textarea", "iframe"]
                .iter()
                .any(|t| n.is_html(t))
            || opens_details(dom, id)
    }

    /// Whether it is the `<summary>` of a `<details>`: the first one in it.
    fn opens_details(dom: &pageon_dom::Dom, id: NodeId) -> bool {
        let is = |n: NodeId, name: &str| dom.get(n).is_some_and(|n| n.is_html(name));
        is(id, "summary")
            && dom.parent(id).is_some_and(|d| {
                is(d, "details") && dom.children(d).find(|&c| is(c, "summary")) == Some(id)
            })
    }

    /// `tabIndex` without the attribute: by the kind of element, even when it is disabled or
    /// has no address.
    fn default_tab_index(dom: &pageon_dom::Dom, id: NodeId) -> i32 {
        let zero = dom.get(id).is_some_and(|n| {
            n.local_name() == Some("a")
                || [
                    "button", "input", "select", "textarea", "iframe", "frame", "object",
                ]
                .iter()
                .any(|t| n.is_html(t))
        });
        if zero || takes_focus(dom, id) { 0 } else { -1 }
    }

    pub(crate) fn focusable(cx: &Cx<'_, '_, '_>, id: NodeId) -> bool {
        let takes = takes_focus(&cx.dom(), id);
        takes && reachable(cx, id)
    }

    /// Whether the focus may be somewhere at all: not in inert content, nor in what is not
    /// shown.
    pub(crate) fn reachable(cx: &Cx<'_, '_, '_>, id: NodeId) -> bool {
        let modal = cx.st().modals.last().copied();
        if !cx.dom().is_connected(id) || cx.dom().inert(id, modal) {
            return false;
        }
        cx.realm
            .with_styles(|dom, styler| crate::dom::inner_text::shown(dom, styler, id))
            .unwrap_or(true)
    }

    /// Leaves a rendering update due when the element with the focus can have it no more. Asked
    /// once the page is at rest: styles are computed once, and nothing waits for a frame
    /// unless the focus moves.
    pub(crate) fn look_at_focus(cx: &Cx<'_, '_, '_>) -> bool {
        {
            let mut st = cx.st();
            if st.focus_seen == st.mutations {
                return false;
            }
            st.focus_seen = st.mutations;
        }
        let focused = cx.dom().focused();
        let lost = focused.is_some_and(|f| !focusable(cx, f));
        if lost {
            crate::dom::intersection::defer(cx);
        }
        lost
    }

    /// The focus leaves an element that can have it no more, in a rendering update.
    pub(crate) fn fix_focus(cx: &mut Cx<'_, '_, '_>) -> R<bool> {
        let Some(f) = cx.dom().focused() else {
            return Ok(false);
        };
        if focusable(cx, f) {
            return Ok(false);
        }
        crate::dom::event_target::move_focus(cx, None)?;
        Ok(true)
    }

    pub fn get_tab_index(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<i32> {
        let id = this.node()?;
        let v = cx
            .dom()
            .get(id)
            .and_then(|n| n.attr("tabindex"))
            .and_then(pageon_dom::parse_integer);
        Ok(v.map_or_else(
            || default_tab_index(&cx.dom(), id),
            |v| v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
        ))
    }

    pub fn focus(cx: &mut Cx<'_, '_, '_>, this: Obj, _o: FocusOptions) -> R<()> {
        take_focus(cx, this.node()?)
    }

    /// Gives an element the focus, if it can take it.
    pub(crate) fn take_focus(cx: &mut Cx<'_, '_, '_>, mut id: NodeId) -> R<()> {
        // `delegatesFocus`: the host focuses the first focusable element of its shadow tree.
        let delegate = {
            let dom = cx.dom();
            dom.shadow_root(id).filter(|&r| {
                matches!(
                    dom.get(r).map(|n| &n.data),
                    Some(NodeData::ShadowRoot {
                        delegates_focus: true,
                        ..
                    })
                )
            })
        };
        if let Some(root) = delegate {
            let inner: Vec<NodeId> = cx
                .dom()
                .traverse(root)
                .filter_map(|e| match e {
                    pageon_dom::Edge::Enter(n) if n != root => Some(n),
                    _ => None,
                })
                .collect();
            if let Some(f) = inner.into_iter().find(|&n| focusable(cx, n)) {
                id = f;
            }
        }
        if !focusable(cx, id) {
            return Ok(());
        }
        crate::dom::event_target::move_focus(cx, Some(id))
    }

    pub fn blur(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<()> {
        let id = this.node()?;
        if cx.dom().focused() == Some(id) {
            crate::dom::event_target::move_focus(cx, None)?;
        }
        Ok(())
    }
}
