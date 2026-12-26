//! How much an SVG becomes once its references are followed, found out before usvg follows them.
//!
//! usvg walks clip paths, masks and markers as often as they are used, so forty small ones that
//! each use the one before twice never end; and it draws round shapes with as many curves as their
//! radius asks for, millions for the largest number.

use foldhash::HashMap;
use usvg::roxmltree::{Document, Node, NodeId};

/// Elements an SVG may become.
const MAX_ELEMENTS: u64 = 1_000_000;
/// How deep elements and references may go, on a stack that is not endless.
const MAX_DEPTH: u32 = 200;
/// Radii up to here take a hundred curves or so.
const MAX_ROUND: f64 = 1e10;

/// Whether an SVG stays within what can be parsed and drawn.
pub(crate) fn is_bounded(doc: &Document<'_>) -> bool {
    let mut count = Count {
        ids: HashMap::default(),
        rules: Vec::new(),
        known: HashMap::default(),
    };
    for node in doc.descendants().filter(Node::is_element) {
        if let Some(id) = node.attribute("id") {
            count.ids.entry(id).or_insert(node);
        }
        if node.has_tag_name("style") || node.tag_name().name() == "style" {
            for rule in node.text().unwrap_or_default().split('}') {
                if let Some((selector, body)) = rule.split_once('{')
                    && body.contains("url(")
                {
                    count.rules.push((selector, body));
                }
            }
        }
        // Percentages are of the outer sizes.
        let round = match node.tag_name().name() {
            "circle" | "ellipse" | "rect" | "svg" | "symbol" => {
                &["r", "rx", "ry", "width", "height", "viewBox"][..]
            }
            _ => &[],
        };
        if node.attribute("d").is_some_and(has_endless_arc)
            || round
                .iter()
                .any(|a| node.attribute(*a).is_some_and(is_huge))
        {
            return false;
        }
    }
    count.of(doc.root_element(), 0) <= MAX_ELEMENTS
}

/// Path data with an arc and a number no picture needs. It need not be a radius: one too small
/// grows until it reaches from the pen to the end of the arc.
fn has_endless_arc(d: &str) -> bool {
    d.contains(['a', 'A']) && is_huge(d)
}

/// Whether one of the numbers in an attribute is one no picture needs.
fn is_huge(numbers: &str) -> bool {
    let bytes = numbers.as_bytes();
    let (mut from, mut dot, mut exponent) = (0, false, false);
    let huge = |n: &[u8]| {
        // The unit `em` starts like an exponent.
        std::str::from_utf8(n).is_ok_and(|n| {
            let n = n.trim_end_matches(['e', 'E']);
            n.parse().is_ok_and(|v: f64| v.abs() > MAX_ROUND)
        })
    };
    for (i, &c) in bytes.iter().enumerate() {
        // Numbers need nothing between them where a sign or a second dot starts the next one.
        let starts = match c {
            b'0'..=b'9' => false,
            b'e' | b'E' if from < i && !exponent => {
                exponent = true;
                false
            }
            b'+' | b'-' => !(i > from && matches!(bytes[i - 1], b'e' | b'E')),
            b'.' => std::mem::replace(&mut dot, true) || exponent,
            _ => true,
        };
        if starts {
            if huge(&bytes[from..i]) {
                return true;
            }
            from = i + usize::from(!matches!(c, b'+' | b'-' | b'.'));
            (dot, exponent) = (c == b'.', false);
        }
    }
    huge(&bytes[from..])
}

struct Count<'a, 'x> {
    ids: HashMap<&'a str, Node<'a, 'x>>,
    /// Style rules with references: selector and declarations.
    rules: Vec<(&'a str, &'a str)>,
    /// `None` while it is being counted: a circle is cut there, as usvg does.
    known: HashMap<NodeId, Option<u64>>,
}

impl<'a, 'x> Count<'a, 'x> {
    /// The elements one becomes, with all it holds and refers to.
    fn of(&mut self, node: Node<'a, 'x>, depth: u32) -> u64 {
        if depth > MAX_DEPTH {
            return u64::MAX;
        }
        if let Some(known) = self.known.get(&node.id()) {
            return known.unwrap_or(0);
        }
        self.known.insert(node.id(), None);
        let mut sum = 1_u64;
        for child in node.children().filter(Node::is_element) {
            sum = sum.saturating_add(self.of(child, depth + 1));
        }
        for a in node.attributes() {
            if a.name() == "href"
                && let Some(id) = a.value().trim().strip_prefix('#')
            {
                sum = sum.saturating_add(self.refers(id, depth));
            } else {
                // A marker is drawn at each point.
                let times = if a.name().starts_with("marker") {
                    let points = node.attribute("d").or_else(|| node.attribute("points"));
                    points.map_or(1, |p| p.len() as u64 / 2 + 1)
                } else {
                    1
                };
                sum = sum.saturating_add(self.urls(a.value(), depth).saturating_mul(times));
            }
        }
        for (selector, body) in self.rules.clone() {
            if selects(selector, node) {
                sum = sum.saturating_add(self.urls(body, depth));
            }
        }
        self.known.insert(node.id(), Some(sum));
        sum
    }

    /// What all `url(#id)` in a value become.
    fn urls(&mut self, value: &'a str, depth: u32) -> u64 {
        value
            .split("url(")
            .skip(1)
            .filter_map(|u| {
                let id = u.split(')').next()?.trim().trim_matches(['"', '\'']);
                id.trim().strip_prefix('#')
            })
            .fold(0, |sum, id| sum.saturating_add(self.refers(id, depth)))
    }

    fn refers(&mut self, id: &str, depth: u32) -> u64 {
        let target = self.ids.get(id).copied();
        target.map_or(0, |n| self.of(n, depth + 1))
    }
}

/// Whether a selector may mean the element: it names its tag, id or a class of it, or all.
fn selects(selector: &str, node: Node<'_, '_>) -> bool {
    let class = node.attribute("class").unwrap_or_default();
    selector.contains(['*', '['])
        || selector
            .split(|c: char| !(c.is_alphanumeric() || matches!(c, '-' | '_')))
            .filter(|name| !name.is_empty())
            .any(|name| {
                name == node.tag_name().name()
                    || node.attribute("id") == Some(name)
                    || class.split_whitespace().any(|c| c == name)
            })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounded(content: &str) -> bool {
        let svg = format!("<svg>{content}</svg>");
        is_bounded(&Document::parse(&svg).unwrap_or_else(|e| panic!("{e}")))
    }

    #[test]
    fn what_never_ends_is_found_first() {
        let doubling = |rule: &dyn Fn(usize) -> String| -> String {
            (1..40)
                .map(|i| {
                    let of = rule(i - 1);
                    format!(r#"<clipPath id="c{i}"><path {of}/><path {of}/></clipPath>"#)
                })
                .collect()
        };
        let start =
            r#"<path clip-path="url(#c39)"/><clipPath id="c0"><path d="M0 0h9v9"/></clipPath>"#;
        let by_attribute = doubling(&|i| format!(r#"clip-path="url(#c{i})""#));
        assert!(!bounded(&format!("{start}{by_attribute}")));
        let classes: String = (0..40)
            .map(|i| format!(".k{i}{{clip-path:url('#c{i}')}}"))
            .collect();
        let by_class = doubling(&|i| format!(r#"class="a k{i}""#));
        assert!(!bounded(&format!(
            "<style>{classes}</style>{start}{by_class}"
        )));
        let d = "M0 0".repeat(10_000);
        let many = "<path/>".repeat(100);
        assert!(!bounded(&format!(
            r##"<marker id="m">{many}</marker><path d="{d}" marker-mid="url(#m)"/>"##
        )));
        let deep = format!("{}{}", "<g>".repeat(300), "</g>".repeat(300));
        assert!(!bounded(&deep));
        for d in ["M0 0A1e37 1 0 0 0 5 5", "M100000000000 0a1 1 0 0 0 5 5"] {
            assert!(!bounded(&format!(r#"<path d="{d}"/>"#)), "{d}");
        }
        for round in [r#"circle r="1e37""#, r#"rect rx="5" width="99999999999em""#] {
            assert!(!bounded(&format!("<{round}/>")), "{round}");
        }
    }

    #[test]
    fn numbers_are_told_apart() {
        for d in ["1e11", "a5-1e11", "1e-5.2e12-1", "ü1e11", ".5.5e12"] {
            assert!(is_huge(d), "{d}");
        }
        for d in [
            "1e-14-5",
            "0.12345678901234-5.3",
            "1.123456789012.5",
            "",
            "e",
            "1e-30.123456789012",
            "ü",
        ] {
            assert!(!is_huge(d), "{d}");
        }
    }

    #[test]
    fn what_real_ones_do_is_fine() {
        for svg in [
            // Circles end.
            r##"<g id="a"><use href="#b"/></g><g id="b"><use href="#a"/></g>"##,
            r#"<style>.a,.b{clip-path:url(#c)}.b{mask:url(#m)}</style><g class="a b"/><clipPath id="c" class="a"/><mask id="m"/>"#,
            r#"<path d="M8 0a8 8 0 1 0 0 16A8 8 0 0 0 8 0m3.857 6.191-2.71 2.647a.5.5 0 0 1-.708.004L6.6 7.02.94.034-1.25.034"/>"#,
            r#"<path d="M0 0L1e30 5"/>"#,
            r#"<path d="M2.4e-14-160.5A160.5 160.5 0 0 1 139-80.25L0.123456789012-3"/>"#,
        ] {
            assert!(bounded(svg), "{svg}");
        }
        let icons = r##"<symbol id="i"><path d="M0 0h1"/></symbol>"##.to_string()
            + &r##"<use href="#i"/>"##.repeat(5000);
        assert!(bounded(&icons));
    }
}
