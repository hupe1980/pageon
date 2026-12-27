//! The address of a site's own search, for pages that show no box for it.

use pageon_dom::{Dom, Edge, Node, NodeId};
use pageon_layout::{Layout, Visibility};
use serde_json::Value;
use url::Url;

/// Longer addresses carry tokens or tracking; they are not named.
const MAX_ADDRESS: usize = 120;
/// Longer structured data is not parsed for it with every look.
const MAX_JSON: usize = 64 * 1024;
/// Names that sites give the field for the words of a search.
const FIELDS: &[&str] = &[
    "q",
    "s",
    "k",
    "wd",
    "kw",
    "query",
    "search",
    "keyword",
    "keywords",
    "term",
    "searchterm",
    "search_query",
    "searchtext",
    "text",
];
/// How a box for a search is labelled.
const LABELS: &[&str] = &[
    "search",
    "suche",
    "recherch",
    "buscar",
    "busca",
    "pesquis",
    "cerca",
    "zoek",
    "sök",
    "szukaj",
    "поиск",
    "搜索",
    "搜尋",
    "検索",
    "검색",
];

/// The address to append the words of a search to, `/find?q=`: relative at the page's own
/// origin. `None` when a box for a search is visible, or when the page states no plain address
/// of its own site: a form sent by `GET`, else a `SearchAction` of its structured data.
pub(crate) fn address(dom: &Dom, layout: &Layout, page: &str) -> Option<String> {
    let page = Url::parse(page).ok()?;
    let base = dom.base_url(&page);
    let (mut form, mut stated) = (None, None);
    for e in dom.traverse(dom.root()) {
        let Edge::Enter(id) = e else { continue };
        let Some(n) = dom.get(id) else { continue };
        if n.is_html("input") || n.is_html("textarea") {
            let Some(certain) = search_field(dom, id, n) else {
                continue;
            };
            if is_shown(layout, id) {
                return None;
            }
            if certain && form.is_none() {
                form = form_address(dom, id, n, &base).and_then(|u| confined(&u, &page));
            }
        } else if stated.is_none() && crate::data::is_json_ld(n) {
            let text = crate::data::raw_text(dom, id);
            if text.len() <= MAX_JSON
                && text.contains("SearchAction")
                && let Ok(v) = serde_json::from_str(&text)
            {
                stated = action_address(&v, &base).and_then(|u| confined(&u, &page));
            }
        }
    }
    form.or(stated)
}

/// Whether `n` takes the words of a search: `Some(true)` by its type, role or name,
/// `Some(false)` by its label only.
fn search_field(dom: &Dom, id: NodeId, n: &Node) -> Option<bool> {
    let kind = n
        .attr("type")
        .filter(|_| n.is_html("input"))
        .unwrap_or("text")
        .to_ascii_lowercase();
    if kind == "search" {
        return Some(true);
    }
    if [
        "hidden",
        "checkbox",
        "radio",
        "submit",
        "button",
        "image",
        "file",
        "password",
        "email",
        "tel",
        "number",
        "date",
        "time",
        "color",
        "range",
        "reset",
        "url",
        "month",
        "week",
        "datetime-local",
    ]
    .contains(&kind.as_str())
    {
        return None;
    }
    let is = |v: Option<&str>, a: &str| v.is_some_and(|v| v.eq_ignore_ascii_case(a));
    let named = n
        .attr("name")
        .is_some_and(|v| FIELDS.iter().any(|f| v.eq_ignore_ascii_case(f)));
    if named
        || is(n.attr("role"), "searchbox")
        || dom
            .ancestors(id)
            .filter_map(|a| dom.get(a))
            .any(|a| a.is_html("search") || is(a.attr("role"), "search"))
    {
        return Some(true);
    }
    ["placeholder", "aria-label", "title"]
        .iter()
        .filter_map(|a| n.attr(a))
        .any(|v| {
            let v = v.to_lowercase();
            LABELS.iter().any(|l| v.contains(l))
        })
        .then_some(false)
}

/// Whether a person sees the field somewhere on the page.
fn is_shown(layout: &Layout, id: NodeId) -> bool {
    layout.visibility(id) == Visibility::Visible
        && layout
            .box_of(id)
            .is_none_or(|b| b.x + b.width > 0.0 && b.y + b.height > 0.0)
}

/// The address that the form of `field` would open: its hidden fields, then the words.
fn form_address(dom: &Dom, field: NodeId, n: &Node, base: &Url) -> Option<Url> {
    let words = n.attr("name").filter(|v| !v.is_empty())?;
    let form = dom
        .ancestors(field)
        .find(|a| dom.get(*a).is_some_and(|a| a.is_html("form")))?;
    let f = dom.get(form)?;
    if !f
        .attr("method")
        .is_none_or(|m| !m.eq_ignore_ascii_case("post") && !m.eq_ignore_ascii_case("dialog"))
    {
        return None;
    }
    // Without an action, a script answers the form more often than the page does.
    let mut url = base.join(f.attr("action")?.trim()).ok()?;
    let hidden = dom.traverse(form).filter_map(|e| {
        let Edge::Enter(id) = e else { return None };
        let n = dom.get(id)?;
        let is_hidden = n.is_html("input")
            && n.attr("type")
                .is_some_and(|t| t.eq_ignore_ascii_case("hidden"))
            && n.attr("disabled").is_none();
        let name = n.attr("name").filter(|v| is_hidden && !v.is_empty())?;
        Some((name, n.attr("value").unwrap_or_default()))
    });
    url.set_fragment(None);
    url.query_pairs_mut()
        .clear()
        .extend_pairs(hidden)
        .append_pair(words, "");
    Some(url)
}

/// The address of the first `SearchAction` in `v` that ends with the words.
fn action_address(v: &Value, base: &Url) -> Option<Url> {
    match v {
        Value::Array(list) => list.iter().find_map(|v| action_address(v, base)),
        Value::Object(o) => {
            let is_action = match o.get("@type") {
                Some(Value::String(t)) => t == "SearchAction",
                Some(Value::Array(t)) => t.iter().any(|t| t == "SearchAction"),
                _ => false,
            };
            if !is_action {
                return o.values().find_map(|v| action_address(v, base));
            }
            let targets = match o.get("target")? {
                Value::Array(list) => list.as_slice(),
                one => std::slice::from_ref(one),
            };
            targets.iter().find_map(|t| {
                let template = t.as_str().or_else(|| t.get("urlTemplate")?.as_str())?;
                let (address, slot) = template.trim().split_once('{')?;
                let ends = slot.find('}') == Some(slot.len() - 1);
                ends.then(|| base.join(address).ok()).flatten()
            })
        }
        _ => None,
    }
}

/// `url` as the header names it, when it is an address of the page's site and short.
fn confined(url: &Url, page: &Url) -> Option<String> {
    if !matches!(url.scheme(), "http" | "https")
        || pageon_net::site::site(url) != pageon_net::site::site(page)
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    let shown = if url.origin() == page.origin() {
        &url[url::Position::BeforePath..]
    } else {
        url.as_str()
    };
    (shown.len() <= MAX_ADDRESS).then(|| shown.to_owned())
}
