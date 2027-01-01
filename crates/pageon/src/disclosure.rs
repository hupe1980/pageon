//! What a click would open: the content of closed menus, accordions and `<details>` that is in
//! the page already. A person sees the control and knows; the views say it (D131).

use std::collections::HashSet;

use pageon_dom::{Dom, Edge, NodeData, NodeId};
use pageon_layout::Layout;

/// Most items named for a control, and characters of one.
const ITEMS: usize = 100;
const LETTERS: usize = 80;
/// Most nodes read for the items of a page.
const NODES: usize = 50_000;

/// A collapsed control that is shown, or one with a menu that the pointer opens.
pub(crate) struct Closed {
    pub(crate) control: NodeId,
    /// The hidden elements (or text of a `<details>`) it opens.
    pub(crate) content: Vec<NodeId>,
}

/// The collapsed controls of the page with what each opens, in the order of the page. An
/// element belongs to the first control that opens it.
pub(crate) fn closed(dom: &Dom, layout: &Layout) -> Vec<Closed> {
    let mut taken = HashSet::new();
    let mut out = Vec::new();
    for e in dom.traverse(dom.root()) {
        let Edge::Enter(control) = e else { continue };
        let details = closed_details(dom, control);
        // What a field suggests depends on what is typed: the list it keeps is that of before.
        let suggests =
            |n: &pageon_dom::Node| matches!(n.attr("aria-autocomplete"), Some("list" | "both"));
        let collapsed = || {
            dom.get(control)
                .is_some_and(|n| n.attr("aria-expanded") == Some("false") && !suggests(n))
        };
        if !(details.is_some() || collapsed()) || !crate::markdown::shown(layout, control) {
            continue;
        }
        let mut content = match details {
            Some(d) => rest(dom, d, control),
            None => opened_by(dom, layout, control),
        };
        content.retain(|&c| taken.insert(c));
        if !content.is_empty() {
            out.push(Closed { control, content });
        }
    }
    out
}

/// The closed `<details>` whose summary `id` is.
fn closed_details(dom: &Dom, id: NodeId) -> Option<NodeId> {
    dom.get(id).filter(|n| n.is_html("summary"))?;
    let up = dom.parent(id)?;
    let closed = dom
        .get(up)
        .is_some_and(|n| n.is_html("details") && n.attr("open").is_none());
    let first = || dom.children(up).find(|&c| is(dom, c, &["summary"]));
    (closed && first() == Some(id)).then_some(up)
}

/// What a closed `<details>` hides: all but its summary.
fn rest(dom: &Dom, details: NodeId, summary: NodeId) -> Vec<NodeId> {
    dom.children(details)
        .filter(|&c| c != summary && has_text(dom, c))
        .collect()
}

/// The hidden elements that `aria-controls` names, else the one right after the control or
/// what wraps it.
fn opened_by(dom: &Dom, layout: &Layout, control: NodeId) -> Vec<NodeId> {
    let hidden = |id: NodeId| {
        !crate::markdown::seen(layout, dom, id) && !dom.is_inclusive_ancestor(id, control)
    };
    let named: Vec<NodeId> = dom
        .get(control)
        .and_then(|n| n.attr("aria-controls"))
        .unwrap_or_default()
        .split_whitespace()
        .take(8)
        .filter_map(|id| dom.find_by_id(dom.root(), id))
        .collect();
    if !named.is_empty() {
        return named
            .into_iter()
            .filter(|&id| hidden(id) && has_text(dom, id))
            .collect();
    }
    let mut at = control;
    for _ in 0..4 {
        let next = std::iter::successors(dom.next_sibling(at), |&n| dom.next_sibling(n))
            .find(|&n| matches!(dom.get(n).map(|n| &n.data), Some(NodeData::Element { .. })));
        if let Some(next) = next {
            let content = hidden(next) && !is(dom, next, &["span", "li"]) && has_text(dom, next);
            return if content { vec![next] } else { Vec::new() };
        }
        let Some(up) = dom.parent(at) else { break };
        // Past these the next element is another item or another part of the page.
        if is(
            dom,
            up,
            &[
                "li", "nav", "header", "main", "section", "article", "aside", "body",
            ],
        ) {
            break;
        }
        at = up;
    }
    Vec::new()
}

fn is(dom: &Dom, id: NodeId, tags: &[&str]) -> bool {
    dom.get(id)
        .is_some_and(|n| tags.iter().any(|t| n.is_html(t)))
}

/// Elements that hold no text a person reads.
fn mute(dom: &Dom, id: NodeId) -> bool {
    is(dom, id, &["script", "style", "template", "head"]) || dom.mutes(id)
}

fn has_text(dom: &Dom, id: NodeId) -> bool {
    !text(dom, id, 1, &mut { NODES }).is_empty()
}

/// The first `most` characters of the text in `id`, on one line.
fn text(dom: &Dom, id: NodeId, most: usize, nodes: &mut usize) -> String {
    let mut out = String::new();
    let mut inside = None;
    let mut length = 0;
    for e in dom.traverse(id) {
        match e {
            Edge::Enter(n) if inside.is_none() => {
                if *nodes == 0 || length >= most {
                    break;
                }
                *nodes -= 1;
                if mute(dom, n) {
                    inside = Some(n);
                } else if let Some(NodeData::Text(t)) = dom.get(n).map(|n| &n.data) {
                    for word in t.split_whitespace() {
                        if length >= most {
                            break;
                        }
                        if length > 0 {
                            out.push(' ');
                            length += 1;
                        }
                        let word: String = word.chars().take(most - length.min(most)).collect();
                        length += word.chars().count();
                        out.push_str(&word);
                    }
                }
            }
            Edge::Leave(n) if inside == Some(n) => inside = None,
            _ => {}
        }
    }
    out
}

/// Names what controls open, within one allowance for the page.
pub(crate) struct Items {
    nodes: usize,
}

impl Items {
    pub(crate) fn new() -> Self {
        Self { nodes: NODES }
    }

    /// The names of the links, buttons and fields in `content`, else the start of its text.
    pub(crate) fn of(&mut self, dom: &Dom, content: &[NodeId]) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for &root in content {
            let mut inside = None;
            for e in dom.traverse(root) {
                match e {
                    Edge::Enter(n) if inside.is_none() => {
                        if self.nodes == 0 || out.len() == ITEMS {
                            break;
                        }
                        self.nodes -= 1;
                        if mute(dom, n) {
                            inside = Some(n);
                        } else if control(dom, n) {
                            inside = Some(n);
                            let name = name(dom, n, &mut self.nodes);
                            if !name.is_empty() && !out.contains(&name) {
                                out.push(name);
                            }
                        }
                    }
                    Edge::Leave(n) if inside == Some(n) => inside = None,
                    _ => {}
                }
            }
        }
        if out.is_empty() {
            let mut start = String::new();
            for &c in content {
                let room = LETTERS.saturating_sub(start.chars().count() + 1);
                let more = text(dom, c, room, &mut self.nodes);
                if !start.is_empty() && !more.is_empty() {
                    start.push(' ');
                }
                start.push_str(&more);
            }
            if !start.is_empty() {
                out.push(start);
            }
        }
        out
    }
}

/// What a person calls the control: its label, text, title or picture.
pub(crate) fn name(dom: &Dom, id: NodeId, nodes: &mut usize) -> String {
    let short = |s: &str| {
        let line = s.split_whitespace().collect::<Vec<_>>().join(" ");
        line.chars().take(LETTERS).collect::<String>()
    };
    let attr = |id, names: &[&str]| {
        let n = dom.get(id)?;
        names
            .iter()
            .filter_map(|a| n.attr(a))
            .map(short)
            .find(|s| !s.is_empty())
    };
    if let Some(name) = attr(id, &["aria-label"]) {
        return name;
    }
    let own = text(dom, id, LETTERS, nodes);
    if !own.is_empty() && !is(dom, id, &["select", "textarea"]) {
        return own;
    }
    let picture = || {
        dom.traverse(id).take(40).find_map(|e| match e {
            Edge::Enter(n) if is(dom, n, &["img"]) => attr(n, &["alt"]),
            _ => None,
        })
    };
    attr(id, &["title", "placeholder", "value"])
        .or_else(picture)
        .unwrap_or_default()
}

fn control(dom: &Dom, id: NodeId) -> bool {
    let Some(n) = dom.get(id) else { return false };
    if n.is_html("input") {
        return n.attr("type") != Some("hidden");
    }
    n.is_html("a") && n.attr("href").is_some()
        || is(dom, id, &["button", "select", "textarea", "summary"])
        || n.attr("role").is_some_and(|r| {
            r.starts_with("menuitem") || matches!(r, "link" | "button" | "option" | "tab")
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The items of each control that opens something, by the control's text.
    fn read(html: &str) -> Vec<(String, Vec<String>)> {
        let doc = crate::parse(html, "https://shop.test/");
        let layout = doc.layout();
        let dom = doc.dom();
        let mut items = Items::new();
        closed(dom, &layout)
            .iter()
            .map(|c| {
                let name = text(dom, c.control, LETTERS, &mut { 99 });
                (name, items.of(dom, &c.content))
            })
            .collect()
    }

    fn one(html: &str) -> Vec<String> {
        read(html).pop().map(|(_, items)| items).unwrap_or_default()
    }

    #[test]
    fn a_control_opens_what_it_names_or_what_follows_it() {
        let menu = r#"<ul hidden id=m><li><a href="/l">Lamps</a><li><a href="/c" aria-label="Chairs"><img></a><li><a href="/p"><img alt=Pots></a></ul>"#;
        let want = ["Lamps", "Chairs", "Pots"];
        for html in [
            format!("<button aria-expanded=false aria-controls=m>Shop</button><p>x</p>{menu}"),
            format!("<button aria-expanded=false>Shop</button>{menu}"),
            format!("<div><h2><button aria-expanded=false>Shop</button></h2>{menu}</div>"),
            format!("<details><summary>Shop</summary>{menu}</details>"),
        ] {
            assert_eq!(one(&html), want, "{html}");
        }
        assert_eq!(
            one("<details><summary>Returns</summary>Within <b>30 days</b>.</details>"),
            ["Within 30 days ."],
            "text right in it counts"
        );
        assert_eq!(
            one(
                "<h3><button aria-expanded=false>A</button></h3><div hidden><p>Within 30\n days.</div>"
            ),
            ["Within 30 days."]
        );
    }

    #[test]
    fn a_control_claims_nothing_else() {
        for html in [
            // Shown, itself, its parent, nothing.
            "<button aria-expanded=false aria-controls=m>A</button><p id=m>seen</p>",
            "<button id=m aria-expanded=false aria-controls=m>A</button>",
            "<div id=m><button aria-expanded=false aria-controls=m>A</button></div>",
            "<button aria-expanded=false aria-controls=none>A</button><p>seen</p><p hidden>x</p>",
            "<ul><li><button aria-expanded=false>A</button><li hidden>x</ul>",
            // Not shown itself, open, or no text in it.
            "<button hidden aria-expanded=false aria-controls=m>A</button><p hidden id=m>x</p>",
            "<button aria-expanded=true aria-controls=m>A</button><p hidden id=m>x</p>",
            "<details open><summary>A</summary>x</details>",
            "<button aria-expanded=false aria-controls=m>A</button><p hidden id=m><script>x</script></p>",
        ] {
            assert!(read(html).is_empty(), "{html}: {:?}", read(html));
        }
        let twice = "<button aria-expanded=false aria-controls=m>A</button>
            <button aria-expanded=false aria-controls=m>B</button><p hidden id=m>x</p>";
        assert_eq!(read(twice), [("A".into(), vec!["x".into()])]);
    }

    #[test]
    fn endless_content_is_named_within_limits() {
        let long = "x".repeat(10_000);
        let links: String = (0..2000)
            .map(|i| format!("<a href=#>{i} {long}</a>"))
            .collect();
        let html = format!(
            "<button aria-expanded=false aria-controls=m>A</button><div hidden id=m>{links}</div>"
        );
        let items = one(&html);
        assert_eq!(items.len(), ITEMS);
        assert!(items.iter().all(|i| i.chars().count() == LETTERS));
    }
}
