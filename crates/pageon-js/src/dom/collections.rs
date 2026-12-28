//! Collections, token lists, style declarations and rects.

use std::rc::Rc;

use pageon_dom::NodeId;
use pageon_style::Declarations;

use super::{collect, gone};
use crate::cv::{Cx, Error, Obj, R};
use crate::realm::{Coll, Slot};

pub(crate) fn slot(cx: &Cx<'_, '_, '_>, this: Obj) -> R<Slot> {
    let id = this.slab()?;
    cx.realm
        .st
        .borrow()
        .slot(id)
        .cloned()
        .ok_or_else(|| Error::Type("Illegal invocation".into()))
}

/// The nodes of a list or collection object, now.
pub(crate) fn items(cx: &Cx<'_, '_, '_>, this: Obj) -> R<Rc<[NodeId]>> {
    Ok(match slot(cx, this)? {
        Slot::Static(v) => v,
        Slot::ChildNodes(p) => collected(cx, Coll::ChildNodes(p)),
        Slot::Collection(c) => collected(cx, c),
        _ => return Err(Error::Type("Illegal invocation".into())),
    })
}

/// The nodes of a live collection, walked for once per version of the document.
pub(crate) fn collected(cx: &Cx<'_, '_, '_>, c: Coll) -> Rc<[NodeId]> {
    let dom = cx.dom();
    let version = dom.changes();
    if let Some((v, items)) = cx.realm.st.borrow().collections.get(&c)
        && *v == version
    {
        return items.clone();
    }
    let items: Rc<[NodeId]> = collect(&dom, &c).into();
    keep(&mut cx.realm.st.borrow_mut(), c, version, items.clone());
    items
}

fn keep(st: &mut crate::realm::State, c: Coll, version: u64, items: Rc<[NodeId]>) {
    // Bounded: pages make collections without end.
    if st.collections.len() >= 256 {
        st.collections.clear();
    }
    st.collections.insert(c, (version, items));
}

/// Appends `node` to `parent` by `insert`; if that was the only change, the list of `c`, which
/// it ends now, is kept without another walk.
pub(crate) fn append_to(
    cx: &mut Cx<'_, '_, '_>,
    c: Coll,
    node: NodeId,
    insert: impl FnOnce(&mut Cx<'_, '_, '_>) -> R<()>,
) -> R<()> {
    let items = collected(cx, c.clone());
    let version = cx.dom().changes();
    insert(cx)?;
    if cx.dom().changes() == version + 1 {
        let items = items.iter().copied().chain([node]).collect();
        keep(&mut cx.st(), c, version + 1, items);
    }
    Ok(())
}

/// `NodeList`.
pub mod node_list {
    use super::*;

    pub fn get_length(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<u32> {
        Ok(u32::try_from(items(cx, this)?.len()).unwrap_or(u32::MAX))
    }

    pub fn item(cx: &mut Cx<'_, '_, '_>, this: Obj, i: u32) -> R<Option<Obj>> {
        Ok(items(cx, this)?.get(i as usize).copied().map(Obj::Node))
    }
}

/// `HTMLCollection`.
pub mod html_collection {
    use super::*;

    pub fn get_length(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<u32> {
        Ok(u32::try_from(items(cx, this)?.len()).unwrap_or(u32::MAX))
    }

    pub fn item(cx: &mut Cx<'_, '_, '_>, this: Obj, i: u32) -> R<Option<Obj>> {
        Ok(items(cx, this)?.get(i as usize).copied().map(Obj::Node))
    }

    pub fn named_item(cx: &mut Cx<'_, '_, '_>, this: Obj, name: String) -> R<Option<Obj>> {
        if name.is_empty() {
            return Ok(None);
        }
        let all = items(cx, this)?;
        let dom = cx.dom();
        Ok(all
            .iter()
            .copied()
            .find(|&n| {
                dom.get(n).is_some_and(|x| {
                    x.attr("id") == Some(name.as_str()) || x.attr("name") == Some(name.as_str())
                })
            })
            .map(Obj::Node))
    }
}

/// `RadioNodeList`: the controls of a form sharing a name.
pub mod radio_node_list {
    use super::*;

    fn radios(cx: &Cx<'_, '_, '_>, this: Obj) -> R<Vec<NodeId>> {
        let dom = cx.dom();
        Ok(items(cx, this)?
            .iter()
            .copied()
            .filter(|&n| {
                dom.get(n).is_some_and(|x| x.is_html("input"))
                    && pageon_dom::forms::input_type(&dom, n) == "radio"
            })
            .collect())
    }

    /// The checked radio button's value (`on` without a `value`), or empty.
    pub fn get_value(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        for n in radios(cx, this)? {
            if crate::dom::html_input_element::get_checked(cx, Obj::Node(n))? {
                return Ok(cx
                    .dom()
                    .get(n)
                    .and_then(|x| x.attr("value").map(str::to_string))
                    .unwrap_or_else(|| "on".into()));
            }
        }
        Ok(String::new())
    }

    /// Checks the first radio button with that value.
    pub fn set_value(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        for n in radios(cx, this)? {
            let value = cx
                .dom()
                .get(n)
                .and_then(|x| x.attr("value").map(str::to_string))
                .unwrap_or_else(|| "on".into());
            if value == v {
                return crate::dom::html_input_element::set_checked(cx, Obj::Node(n), true);
            }
        }
        Ok(())
    }
}

/// `DOMTokenList` (e.g. `classList`), backed by an attribute.
pub mod dom_token_list {
    use super::*;

    fn parts(cx: &Cx<'_, '_, '_>, this: Obj) -> R<(NodeId, &'static str)> {
        match slot(cx, this)? {
            Slot::TokenList(n, a) => Ok((n, a)),
            _ => Err(Error::Type("Illegal invocation".into())),
        }
    }

    fn tokens(cx: &Cx<'_, '_, '_>, this: Obj) -> R<Vec<String>> {
        let (n, a) = parts(cx, this)?;
        let v = cx
            .dom()
            .get(n)
            .and_then(|x| x.attr(a))
            .unwrap_or_default()
            .to_string();
        let mut seen = std::collections::HashSet::new();
        Ok(v.split_ascii_whitespace()
            .filter(|t| seen.insert(*t))
            .map(str::to_string)
            .collect())
    }

    fn write(cx: &Cx<'_, '_, '_>, this: Obj, tokens: &[String]) -> R<()> {
        let (n, a) = parts(cx, this)?;
        cx.dom_mut()
            .set_attr(n, a, &tokens.join(" "))
            .map_err(|_| gone())
    }

    fn check(token: &str) -> R<()> {
        if token.is_empty() {
            return Err(Error::dom(
                "SyntaxError",
                "The token provided must not be empty.",
            ));
        }
        if token.chars().any(|c| c.is_ascii_whitespace()) {
            return Err(Error::dom(
                "InvalidCharacterError",
                format!("The token provided ('{token}') contains HTML space characters."),
            ));
        }
        Ok(())
    }

    /// Whether pageon knows a token of an attribute whose tokens are defined.
    pub fn supports(cx: &mut Cx<'_, '_, '_>, this: Obj, token: String) -> R<bool> {
        let (n, a) = parts(cx, this)?;
        let dom = cx.dom();
        let tag = dom.get(n).and_then(|x| x.local_name()).unwrap_or_default();
        let known = crate::dom::written::known_tokens(tag, a);
        known.map_or_else(
            || Err(crate::dom::written::no_tokens()),
            |k| Ok(k.iter().any(|t| t.eq_ignore_ascii_case(&token))),
        )
    }

    pub fn get_length(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<u32> {
        Ok(u32::try_from(tokens(cx, this)?.len()).unwrap_or(u32::MAX))
    }

    pub fn item(cx: &mut Cx<'_, '_, '_>, this: Obj, i: u32) -> R<Option<String>> {
        Ok(tokens(cx, this)?.get(i as usize).cloned())
    }

    pub fn contains(cx: &mut Cx<'_, '_, '_>, this: Obj, t: String) -> R<bool> {
        Ok(tokens(cx, this)?.contains(&t))
    }

    pub fn add(cx: &mut Cx<'_, '_, '_>, this: Obj, add: Vec<String>) -> R<()> {
        for t in &add {
            check(t)?;
        }
        let mut list = tokens(cx, this)?;
        for t in add {
            if !list.contains(&t) {
                list.push(t);
            }
        }
        write(cx, this, &list)
    }

    pub fn remove(cx: &mut Cx<'_, '_, '_>, this: Obj, remove: Vec<String>) -> R<()> {
        for t in &remove {
            check(t)?;
        }
        let mut list = tokens(cx, this)?;
        list.retain(|t| !remove.contains(t));
        write(cx, this, &list)
    }

    pub fn toggle(cx: &mut Cx<'_, '_, '_>, this: Obj, t: String, force: Option<bool>) -> R<bool> {
        check(&t)?;
        let mut list = tokens(cx, this)?;
        let has = list.contains(&t);
        let want = force.unwrap_or(!has);
        if want && !has {
            list.push(t);
            write(cx, this, &list)?;
        } else if !want && has {
            list.retain(|x| *x != t);
            write(cx, this, &list)?;
        }
        Ok(want)
    }

    pub fn replace(cx: &mut Cx<'_, '_, '_>, this: Obj, old: String, new: String) -> R<bool> {
        check(&old)?;
        check(&new)?;
        let mut list = tokens(cx, this)?;
        let Some(i) = list.iter().position(|t| *t == old) else {
            return Ok(false);
        };
        if list.contains(&new) {
            list.remove(i);
        } else {
            list[i] = new;
        }
        write(cx, this, &list)?;
        Ok(true)
    }

    pub fn get_value(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        let (n, a) = parts(cx, this)?;
        Ok(cx
            .dom()
            .get(n)
            .and_then(|x| x.attr(a))
            .unwrap_or_default()
            .to_string())
    }

    pub fn set_value(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        let (n, a) = parts(cx, this)?;
        cx.dom_mut().set_attr(n, a, &v).map_err(|_| gone())
    }
}

/// A style declaration's target.
#[derive(Clone, Copy)]
pub(crate) enum Decl {
    Inline(NodeId),
    Computed(NodeId, Option<pageon_style::Pseudo>),
    /// The declarations of a rule: the sheet's slab id and the rule's index.
    Rule(u32, u32),
}

pub(crate) fn decl(cx: &Cx<'_, '_, '_>, this: Obj) -> R<Decl> {
    match slot(cx, this)? {
        Slot::Style(n) => Ok(Decl::Inline(n)),
        Slot::Computed(n, p) => Ok(Decl::Computed(n, p)),
        Slot::RuleStyle(s, i) => Ok(Decl::Rule(s, i)),
        _ => Err(Error::Type("Illegal invocation".into())),
    }
}

/// The declarations of an element's `style` attribute, or of a rule.
fn declared(cx: &mut Cx<'_, '_, '_>, d: Decl) -> R<Rc<Declarations>> {
    match d {
        Decl::Inline(n) => {
            let dom = cx.dom();
            let text = dom.get(n).and_then(|x| x.attr("style")).unwrap_or_default();
            if let Some((of, was, read)) = &cx.st().inline
                && *of == n
                && was == text
            {
                return Ok(read.clone());
            }
            let read = Rc::new(Declarations::parse(text));
            cx.st().inline = Some((n, text.to_owned(), read.clone()));
            Ok(read)
        }
        Decl::Rule(s, i) => super::sheets::declarations(cx, s, i).map(Rc::new),
        Decl::Computed(..) => Ok(Rc::default()),
    }
}

/// Writes changed declarations back.
fn write(cx: &mut Cx<'_, '_, '_>, d: Decl, to: Declarations) -> R<()> {
    match d {
        Decl::Inline(n) => {
            let text = to.css();
            cx.dom_mut()
                .set_attr(n, "style", &text)
                .map_err(|_| gone())?;
            cx.st().inline = Some((n, text, Rc::new(to)));
            Ok(())
        }
        Decl::Rule(s, i) => super::sheets::set_declarations(cx, s, i, &to),
        Decl::Computed(..) => Err(read_only()),
    }
}

fn read_only() -> Error {
    Error::dom(
        "NoModificationAllowedError",
        "Computed styles are read-only.",
    )
}

/// A camelCase or dashed property name as CSS spells it, if it is a property.
pub(crate) fn css_name(name: &str) -> Option<String> {
    let dashed = if name.contains('-') {
        name.to_ascii_lowercase()
    } else {
        // `webkitTransform` and `WebkitTransform` are both `-webkit-transform`.
        let mut s = String::from(if name.starts_with("webkit") { "-" } else { "" });
        for c in name.chars() {
            if c.is_ascii_uppercase() {
                s.push('-');
                s.push(c.to_ascii_lowercase());
            } else {
                s.push(c);
            }
        }
        s
    };
    let dashed = if dashed == "css-float" {
        "float".to_string()
    } else {
        dashed
    };
    let known = |n: &str| style::properties::PropertyId::parse_enabled_for_all_content(n).is_ok();
    if known(&dashed) {
        return Some(dashed);
    }
    // `webkitTransform`: another name of `transform`.
    dashed
        .strip_prefix("-webkit-")
        .filter(|n| known(n))
        .map(str::to_string)
}

/// The token list over a content attribute (`link.relList`, `iframe.sandbox`).
pub(crate) fn tokens(cx: &mut Cx<'_, '_, '_>, this: Obj, attr: &'static str) -> R<Obj> {
    let id = this.node()?;
    let slot = Slot::TokenList(id, attr);
    Ok(super::same(
        cx,
        id,
        attr,
        crate::generated::Iface::DOMTokenList,
        slot,
    ))
}

/// The value of a property of a declaration.
pub(crate) fn property(cx: &mut Cx<'_, '_, '_>, d: Decl, name: &str) -> String {
    match d {
        Decl::Inline(_) | Decl::Rule(..) => {
            declared(cx, d).map(|b| b.value(name)).unwrap_or_default()
        }
        Decl::Computed(n, Some(p)) => {
            let _c = crate::realm::cause("getComputedStyle");
            cx.realm.computed_pseudo(n, p, name).unwrap_or_default()
        }
        Decl::Computed(n, None) if pageon_layout::Layout::needs_boxes(name) => {
            let _c = crate::realm::cause("getComputedStyle (used value)");
            cx.realm.layout().style(n, name).unwrap_or_default()
        }
        Decl::Computed(n, None) => {
            let _c = crate::realm::cause("getComputedStyle");
            cx.realm
                .computed(n, name)
                .or_else(|| cx.realm.styles().style(n, name))
                .unwrap_or_default()
        }
    }
}

/// Sets a property (an empty value removes it). A value that does not parse changes nothing.
pub(crate) fn set_property_value(
    cx: &mut Cx<'_, '_, '_>,
    d: Decl,
    name: &str,
    value: &str,
    important: bool,
) -> R<()> {
    if matches!(d, Decl::Computed(..)) {
        return Err(read_only());
    }
    let mut block = Declarations::clone(&*declared(cx, d)?);
    if block.set(name, value, important) {
        write(cx, d, block)?;
    }
    Ok(())
}

/// `CSSStyleDeclaration`.
pub mod css_style_declaration {
    use super::*;

    pub fn get_css_text(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        let d = decl(cx, this)?;
        Ok(declared(cx, d)?.css())
    }

    pub fn set_css_text(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        let d = decl(cx, this)?;
        write(cx, d, Declarations::parse(&v))
    }

    pub fn get_length(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<u32> {
        let n = match decl(cx, this)? {
            Decl::Computed(..) => pageon_style::longhands().len(),
            d => declared(cx, d)?.len(),
        };
        Ok(u32::try_from(n).unwrap_or(u32::MAX))
    }

    pub fn item(cx: &mut Cx<'_, '_, '_>, this: Obj, i: u32) -> R<String> {
        Ok(match decl(cx, this)? {
            Decl::Computed(..) => pageon_style::longhands()
                .get(i as usize)
                .map(|n| (*n).to_owned()),
            d => declared(cx, d)?.name(i as usize),
        }
        .unwrap_or_default())
    }

    pub fn get_parent_rule(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        Ok(match decl(cx, this)? {
            Decl::Rule(s, i) => Some(crate::dom::sheets::rule(cx, s, i)?),
            _ => None,
        })
    }

    pub fn get_property_value(cx: &mut Cx<'_, '_, '_>, this: Obj, name: String) -> R<String> {
        let d = decl(cx, this)?;
        let name = if name.starts_with("--") {
            name
        } else {
            name.to_ascii_lowercase()
        };
        Ok(property(cx, d, &name))
    }

    pub fn get_property_priority(cx: &mut Cx<'_, '_, '_>, this: Obj, name: String) -> R<String> {
        let d = decl(cx, this)?;
        let important = declared(cx, d)?.important(&name);
        Ok(if important { "important" } else { "" }.into())
    }

    pub fn set_property(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        name: String,
        value: String,
        priority: String,
    ) -> R<()> {
        let d = decl(cx, this)?;
        if !(priority.is_empty() || priority.eq_ignore_ascii_case("important")) {
            return Ok(());
        }
        set_property_value(cx, d, &name, &value, !priority.is_empty())
    }

    pub fn remove_property(cx: &mut Cx<'_, '_, '_>, this: Obj, name: String) -> R<String> {
        let d = decl(cx, this)?;
        let old = property(cx, d, &name);
        set_property_value(cx, d, &name, "", false)?;
        Ok(old)
    }
}

/// `CSSStyleProperties`.
pub mod css_style_properties {
    use super::*;

    pub fn get_css_float(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        let d = decl(cx, this)?;
        Ok(property(cx, d, "float"))
    }

    pub fn set_css_float(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        let d = decl(cx, this)?;
        set_property_value(cx, d, "float", &v, false)
    }
}

fn rect(cx: &Cx<'_, '_, '_>, this: Obj) -> R<[f64; 4]> {
    match slot(cx, this)? {
        Slot::Rect(r) => Ok(r),
        _ => Err(Error::Type("Illegal invocation".into())),
    }
}

/// `DOMRectReadOnly`.
pub mod dom_rect_read_only {
    use super::*;

    pub fn constructor(cx: &mut Cx<'_, '_, '_>, x: f64, y: f64, w: f64, h: f64) -> R<Obj> {
        Ok(cx.alloc(
            crate::generated::Iface::DOMRectReadOnly,
            Slot::Rect([x, y, w, h]),
        ))
    }

    pub fn get_x(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        Ok(rect(cx, this)?[0])
    }

    pub fn get_y(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        Ok(rect(cx, this)?[1])
    }

    pub fn get_width(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        Ok(rect(cx, this)?[2])
    }

    pub fn get_height(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        Ok(rect(cx, this)?[3])
    }

    pub fn get_top(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        let r = rect(cx, this)?;
        Ok(r[1].min(r[1] + r[3]))
    }

    pub fn get_bottom(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        let r = rect(cx, this)?;
        Ok(r[1].max(r[1] + r[3]))
    }

    pub fn get_left(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        let r = rect(cx, this)?;
        Ok(r[0].min(r[0] + r[2]))
    }

    pub fn get_right(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        let r = rect(cx, this)?;
        Ok(r[0].max(r[0] + r[2]))
    }
}

/// `DOMRect`: a rectangle a script made, with settable sides.
pub mod dom_rect {
    pub use super::dom_rect_read_only::{get_height, get_width, get_x, get_y};
    use super::*;

    pub fn constructor(cx: &mut Cx<'_, '_, '_>, x: f64, y: f64, w: f64, h: f64) -> R<Obj> {
        Ok(cx.alloc(crate::generated::Iface::DOMRect, Slot::Rect([x, y, w, h])))
    }

    fn set(cx: &mut Cx<'_, '_, '_>, this: Obj, i: usize, v: f64) -> R<()> {
        let id = this.slab()?;
        match cx.realm.st.borrow_mut().slot_mut(id) {
            Some(Slot::Rect(r)) => {
                r[i] = v;
                Ok(())
            }
            _ => Err(Error::Type("Illegal invocation".into())),
        }
    }

    pub fn set_x(cx: &mut Cx<'_, '_, '_>, this: Obj, v: f64) -> R<()> {
        set(cx, this, 0, v)
    }

    pub fn set_y(cx: &mut Cx<'_, '_, '_>, this: Obj, v: f64) -> R<()> {
        set(cx, this, 1, v)
    }

    pub fn set_width(cx: &mut Cx<'_, '_, '_>, this: Obj, v: f64) -> R<()> {
        set(cx, this, 2, v)
    }

    pub fn set_height(cx: &mut Cx<'_, '_, '_>, this: Obj, v: f64) -> R<()> {
        set(cx, this, 3, v)
    }
}

/// `DOMRectList`.
pub mod dom_rect_list {
    use super::*;

    fn list(cx: &Cx<'_, '_, '_>, this: Obj) -> R<Vec<[f64; 4]>> {
        match slot(cx, this)? {
            Slot::RectList(v) => Ok(v),
            _ => Err(Error::Type("Illegal invocation".into())),
        }
    }

    pub fn get_length(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<u32> {
        Ok(u32::try_from(list(cx, this)?.len()).unwrap_or(0))
    }

    pub fn item(cx: &mut Cx<'_, '_, '_>, this: Obj, i: u32) -> R<Option<Obj>> {
        let r = list(cx, this)?.get(i as usize).copied();
        Ok(r.map(|r| cx.alloc(crate::generated::Iface::DOMRect, Slot::Rect(r))))
    }
}

fn element_of(cx: &Cx<'_, '_, '_>, this: Obj) -> R<NodeId> {
    match slot(cx, this)? {
        Slot::NamedNodeMap(n) => Ok(n),
        _ => Err(Error::Type("Illegal invocation".into())),
    }
}

/// The attribute names of an element, in order.
pub(crate) fn attr_names(cx: &Cx<'_, '_, '_>, el: NodeId) -> Vec<String> {
    cx.dom()
        .get(el)
        .map(|n| {
            n.attrs()
                .iter()
                .map(pageon_dom::Attribute::qualified_name)
                .collect()
        })
        .unwrap_or_default()
}

/// `NamedNodeMap` (`element.attributes`, live).
pub mod named_node_map {
    use super::*;

    fn attr(cx: &mut Cx<'_, '_, '_>, el: NodeId, name: String) -> Obj {
        cx.alloc(crate::generated::Iface::Attr, Slot::Attr(el, name))
    }

    pub fn get_length(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<u32> {
        let el = element_of(cx, this)?;
        Ok(u32::try_from(attr_names(cx, el).len()).unwrap_or(0))
    }

    pub fn item(cx: &mut Cx<'_, '_, '_>, this: Obj, i: u32) -> R<Option<Obj>> {
        let el = element_of(cx, this)?;
        let name = attr_names(cx, el).into_iter().nth(i as usize);
        Ok(name.map(|n| attr(cx, el, n)))
    }

    pub fn get_named_item(cx: &mut Cx<'_, '_, '_>, this: Obj, name: String) -> R<Option<Obj>> {
        let el = element_of(cx, this)?;
        let html = cx
            .dom()
            .get(el)
            .is_some_and(|n| n.namespace() == Some(pageon_dom::Namespace::Html));
        let name = if html {
            name.to_ascii_lowercase()
        } else {
            name
        };
        let found = attr_names(cx, el).into_iter().find(|n| *n == name);
        Ok(found.map(|n| attr(cx, el, n)))
    }

    pub fn get_named_item_ns(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        _ns: Option<String>,
        local: String,
    ) -> R<Option<Obj>> {
        let el = element_of(cx, this)?;
        let found = attr_names(cx, el)
            .into_iter()
            .find(|n| n.rsplit(':').next() == Some(local.as_str()));
        Ok(found.map(|n| attr(cx, el, n)))
    }
}

/// `Attr`.
pub mod attr {
    use super::*;

    fn parts(cx: &Cx<'_, '_, '_>, this: Obj) -> R<(NodeId, String)> {
        match slot(cx, this)? {
            Slot::Attr(n, name) => Ok((n, name)),
            _ => Err(Error::Type("Illegal invocation".into())),
        }
    }

    pub fn get_namespace_uri(_cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<Option<String>> {
        Ok(None)
    }

    pub fn get_prefix(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<String>> {
        let (_, name) = parts(cx, this)?;
        Ok(name.split_once(':').map(|(p, _)| p.to_string()))
    }

    pub fn get_local_name(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        let (_, name) = parts(cx, this)?;
        Ok(name.rsplit(':').next().unwrap_or(&name).to_string())
    }

    pub fn get_name(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        Ok(parts(cx, this)?.1)
    }

    pub fn get_value(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        let (el, name) = parts(cx, this)?;
        let dom = cx.dom();
        Ok(dom
            .get(el)
            .and_then(|n| n.attrs().iter().find(|a| a.qualified_name() == name))
            .map(|a| a.value.clone())
            .unwrap_or_default())
    }

    pub fn set_value(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        let (el, name) = parts(cx, this)?;
        cx.dom_mut().set_attr(el, &name, &v).map_err(|_| gone())
    }

    pub fn get_owner_element(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        Ok(Some(Obj::Node(parts(cx, this)?.0)))
    }

    pub fn get_specified(_cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<bool> {
        Ok(true)
    }
}
