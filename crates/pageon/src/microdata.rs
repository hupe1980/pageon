//! Items a page states in the attributes of its elements (microdata), as objects in the form
//! of JSON-LD.

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};

use pageon_dom::{Dom, Edge, Node, NodeId};
use serde_json::{Map, Value};
use url::Url;

/// The most items read from a page, nested ones included.
const MAX_ITEMS: usize = 1_000;
/// The deepest nesting of items.
const MAX_DEPTH: usize = 16;
/// The most elements visited for the items of a page: `itemref` can name one many times.
const MAX_VISITS: usize = 100_000;
/// The most text of values in all, in bytes.
const MAX_BYTES: usize = 1024 * 1024;
/// The longest text of an element, in characters: the page itself has the rest.
const MAX_TEXT: usize = 300;

/// Types that name a part of the page, not what the page is about.
const PARTS: &[&str] = &[
    "WPHeader",
    "WPFooter",
    "WPSideBar",
    "SiteNavigationElement",
    "WebPageElement",
];
/// Elements that end a word.
const BREAKS: &[&str] = &["br", "p", "div", "li", "tr", "td", "th", "dt", "dd"];

/// `Product` for `https://schema.org/Product`; other vocabularies keep their address.
pub(crate) fn short(name: &str) -> &str {
    let rest = name
        .strip_prefix("https://")
        .or_else(|| name.strip_prefix("http://"));
    rest.map(|r| r.strip_prefix("www.").unwrap_or(r))
        .and_then(|r| r.strip_prefix("schema.org/"))
        .filter(|r| !r.is_empty())
        .unwrap_or(name)
}

/// The names of the types of an item.
pub(crate) fn types(n: &Node) -> impl Iterator<Item = &str> {
    let types = n.attr("itemscope").and_then(|_| n.attr("itemtype"));
    types.unwrap_or("").split_ascii_whitespace().map(short)
}

/// The items of `dom` that are not a property of another, in the order of the page. `base` is
/// what addresses are resolved against.
pub(crate) fn items(dom: &Dom, base: Option<&Url>) -> Vec<Value> {
    let mut reader = Reader {
        dom,
        base,
        order: OnceCell::new(),
        visits: MAX_VISITS,
        items: MAX_ITEMS,
        bytes: MAX_BYTES,
        inside: Vec::new(),
        out: Vec::new(),
    };
    for e in dom.traverse(dom.root()) {
        let Edge::Enter(id) = e else { continue };
        if dom
            .get(id)
            .is_some_and(|n| n.attr("itemscope").is_some() && n.attr("itemprop").is_none())
            && let Some(item) = reader.item(id)
        {
            reader.out.push(item);
        }
    }
    reader.out
}

struct Reader<'a> {
    dom: &'a Dom,
    base: Option<&'a Url>,
    /// Where each element stands in the page, for items that name others by `itemref`.
    order: OnceCell<HashMap<NodeId, usize>>,
    visits: usize,
    items: usize,
    bytes: usize,
    /// The items around the one being read.
    inside: Vec<NodeId>,
    out: Vec<Value>,
}

impl Reader<'_> {
    /// The object of the item `id`. `None` for one inside itself, past the bounds, without a
    /// property, or for a part of the page: the items in that stand by themselves.
    fn item(&mut self, id: NodeId) -> Option<Value> {
        let n = self.dom.get(id)?;
        if self.items == 0 || self.inside.len() >= MAX_DEPTH || self.inside.contains(&id) {
            return None;
        }
        self.items -= 1;
        self.inside.push(id);
        let mut item = Map::new();
        for p in self.properties(id) {
            let Some(names) = self.dom.get(p).and_then(|n| n.attr("itemprop")) else {
                continue;
            };
            let mut names = names.split_ascii_whitespace().map(short);
            let Some(first) = names.next() else { continue };
            let Some(value) = self.value(p) else { continue };
            // Another name of an address or a text has it too; an item stands there once.
            if let Value::String(s) = &value {
                for name in names {
                    let Some(left) = self.bytes.checked_sub(name.len() + s.len()) else {
                        break;
                    };
                    self.bytes = left;
                    add(&mut item, name, value.clone());
                }
            }
            add(&mut item, first, value);
        }
        self.inside.pop();
        let types: Vec<&str> = types(n).collect();
        if !types.is_empty() && types.iter().all(|t| PARTS.contains(t)) {
            let mut values: Vec<Value> = item.into_iter().map(|(_, v)| v).collect();
            values.reverse();
            while let Some(v) = values.pop() {
                match v {
                    Value::Array(a) => values.extend(a.into_iter().rev()),
                    Value::Object(_) => self.out.push(v),
                    _ => {}
                }
            }
            return None;
        }
        if item.is_empty() {
            return None;
        }
        let mut object = Map::new();
        for t in types {
            add(&mut object, "@type", Value::String(t.to_string()));
        }
        if let Some(address) = n.attr("itemid").and_then(|a| self.address(a)) {
            object.insert("@id".into(), Value::String(address));
        }
        object.append(&mut item);
        Some(Value::Object(object))
    }

    /// The elements that are properties of the item `root`: below it and below those that its
    /// `itemref` names, not past a nested item, in the order of the page.
    fn properties(&mut self, root: NodeId) -> Vec<NodeId> {
        let dom = self.dom;
        let refs = dom.get(root).and_then(|n| n.attr("itemref")).unwrap_or("");
        let refs: Vec<NodeId> = refs
            .split_ascii_whitespace()
            .filter_map(|id| dom.find_by_id(dom.root(), id))
            .collect();
        let mut pending: Vec<NodeId> = refs.iter().rev().copied().collect();
        let children = |id: NodeId, pending: &mut Vec<NodeId>| {
            let at = pending.len();
            pending.extend(dom.children(id).filter(|c| is_element(dom, *c)));
            pending[at..].reverse();
        };
        children(root, &mut pending);
        let mut seen = HashSet::from([root]);
        let mut found = Vec::new();
        while let Some(id) = pending.pop() {
            if self.visits == 0 {
                break;
            }
            self.visits -= 1;
            let Some(n) = dom.get(id) else { continue };
            if !refs.is_empty() && !seen.insert(id) {
                continue;
            }
            if n.attr("itemprop").is_some() {
                found.push(id);
            }
            if n.attr("itemscope").is_none() {
                children(id, &mut pending);
            }
        }
        if !refs.is_empty() {
            let order = self.order.get_or_init(|| {
                let enter = dom.traverse(dom.root()).filter_map(|e| match e {
                    Edge::Enter(id) => Some(id),
                    Edge::Leave(_) => None,
                });
                enter.enumerate().map(|(i, id)| (id, i)).collect()
            });
            found.sort_by_key(|id| order.get(id).copied());
        }
        found
    }

    /// The value the element of a property states; `None` for an empty one. `content` counts on
    /// every element that is not an address, as search engines read it.
    fn value(&mut self, id: NodeId) -> Option<Value> {
        let n = self.dom.get(id)?;
        if n.attr("itemscope").is_some() {
            return self.item(id);
        }
        let attr = |k: &str| n.attr(k).map(str::trim).filter(|v| !v.is_empty());
        let address = match n.local_name().unwrap_or("") {
            "audio" | "embed" | "iframe" | "img" | "source" | "track" | "video" => "src",
            "a" | "area" | "link" => "href",
            "object" => "data",
            _ => "",
        };
        let stated = match attr(address).filter(|_| !address.is_empty()) {
            Some(a) => Some(self.address(a)?),
            None => attr("content")
                .or_else(|| match n.local_name() {
                    Some("data" | "meter") => attr("value"),
                    Some("time") => attr("datetime"),
                    _ => None,
                })
                .map(crate::data::cut),
        };
        let value = stated.unwrap_or_else(|| self.text(id));
        self.bytes = self.bytes.checked_sub(value.len())?;
        (!value.is_empty()).then_some(Value::String(value))
    }

    /// `address` resolved; `None` for one that holds its content, such as a placeholder.
    fn address(&self, address: &str) -> Option<String> {
        let address = address.trim();
        let url = match self.base {
            Some(base) => base.join(address),
            None => Url::parse(address),
        };
        let url = url.ok().filter(|u| u.scheme() != "data")?;
        Some(crate::data::cut(url.as_str()))
    }

    /// The text of an element on one line, cut to [`MAX_TEXT`].
    fn text(&mut self, id: NodeId) -> String {
        let mut words = String::new();
        let mut chars = 0;
        let mut skip = None;
        let mut space = false;
        for e in self.dom.traverse(id) {
            if chars > MAX_TEXT || self.visits == 0 {
                break;
            }
            let (Edge::Enter(at) | Edge::Leave(at)) = e;
            let Some(n) = self.dom.get(at) else { continue };
            if let Some(tag) = n.local_name() {
                if skip == Some(at) {
                    skip = None;
                } else if skip.is_none() && matches!(tag, "script" | "style" | "template") {
                    skip = Some(at);
                }
                space |= BREAKS.contains(&tag);
            }
            let (Edge::Enter(_), None, pageon_dom::NodeData::Text(t)) = (e, skip, &n.data) else {
                continue;
            };
            self.visits -= 1;
            for c in t.chars() {
                if c.is_whitespace() {
                    space = true;
                    continue;
                }
                if space && !words.is_empty() {
                    words.push(' ');
                    chars += 1;
                }
                space = false;
                words.push(c);
                chars += 1;
                if chars > MAX_TEXT {
                    break;
                }
            }
        }
        if chars > MAX_TEXT {
            words = words.chars().take(MAX_TEXT - 1).collect();
            words.push('…');
        }
        words
    }
}

fn is_element(dom: &Dom, id: NodeId) -> bool {
    dom.get(id).is_some_and(|n| n.local_name().is_some())
}

/// Adds a value; a name that repeats gets a list.
fn add(object: &mut Map<String, Value>, name: &str, value: Value) {
    match object.get_mut(name) {
        None => {
            object.insert(name.to_string(), value);
        }
        Some(Value::Array(a)) => a.push(value),
        Some(first) => {
            let list = vec![first.take(), value];
            *first = Value::Array(list);
        }
    }
}
