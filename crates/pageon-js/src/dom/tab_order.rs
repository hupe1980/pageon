//! The order in which Tab moves the focus (HTML, "sequential focus navigation"): the flat
//! tree, where a shadow host and a slot keep what is in them together, positive `tabindex`
//! first, and one stop for a group of radio buttons.

use pageon_dom::{Dom, NodeData, NodeId};

use super::html_or_svg_or_math_ml_element::{focusable, takes_focus};
use crate::cv::Cx;

/// How deep shadow trees and slots nest before the rest is left out.
const DEEPEST: usize = 256;

/// Where Tab moves the focus from an element, or Shift+Tab with `back`: after the last stop
/// comes the first.
pub(super) fn next(cx: &Cx<'_, '_, '_>, from: NodeId, back: bool) -> Option<NodeId> {
    let mut order = {
        let dom = cx.dom();
        scope(&dom, dom.root(), from, 0)
    };
    if back {
        order.reverse();
    }
    // Without a focus Tab starts at the first stop, not at the first after `<body>`.
    let unfocused = cx.dom().get(from).is_none_or(|n| n.is_html("body")) && !focusable(cx, from);
    if !unfocused && let Some(at) = order.iter().position(|&n| n == from) {
        order.rotate_left(at);
        order.remove(0);
    }
    order
        .into_iter()
        .find(|&n| stop(&cx.dom(), n, from) && focusable(cx, n))
}

/// Of a group of radio buttons only the checked one is a stop, or any when none is; none is
/// one from within the group.
fn stop(dom: &Dom, id: NodeId, from: NodeId) -> bool {
    if !dom.get(id).is_some_and(|n| n.is_html("input"))
        || pageon_dom::forms::input_type(dom, id) != "radio"
    {
        return true;
    }
    let group = pageon_dom::forms::radio_group(dom, id);
    !group.contains(&from)
        && (pageon_dom::forms::checked(dom, id)
            || !group.iter().any(|&r| pageon_dom::forms::checked(dom, r)))
}

/// The stops in the scope of `owner` (the document, a shadow host or a slot), and `from`
/// where it stands, even if it is none.
fn scope(dom: &Dom, owner: NodeId, from: NodeId, depth: usize) -> Vec<NodeId> {
    if depth > DEEPEST {
        return Vec::new();
    }
    // By `tabindex`; those without a positive one come last.
    let mut found: Vec<(i64, Vec<NodeId>)> = Vec::new();
    let mut open: Vec<NodeId> = inside(dom, owner);
    open.reverse();
    while let Some(id) = open.pop() {
        let Some(n) = dom.get(id).filter(|n| n.local_name().is_some()) else {
            continue;
        };
        let index = n.attr("tabindex").and_then(pageon_dom::parse_integer);
        let key = index.filter(|&i| i > 0).unwrap_or(i64::MAX);
        let skipped = index.is_some_and(|i| i < 0);
        let host = dom.shadow_root(id);
        let own = !skipped && takes_focus(dom, id) && !host.is_some_and(|r| delegates(dom, r));
        let mut stops = Vec::new();
        if own || id == from {
            stops.push(id);
        }
        if host.is_some() || dom.is_slot(id) {
            if !(host.is_some() && skipped) {
                stops.extend(scope(dom, id, from, depth + 1));
            }
        } else {
            let mut below = inside(dom, id);
            below.reverse();
            open.extend(below);
        }
        if !stops.is_empty() {
            found.push((
                if host.is_none() && dom.is_slot(id) {
                    i64::MAX
                } else {
                    key
                },
                stops,
            ));
        }
    }
    found.sort_by_key(|(key, _)| *key);
    found.into_iter().flat_map(|(_, stops)| stops).collect()
}

/// The children in the flat tree.
fn inside(dom: &Dom, id: NodeId) -> Vec<NodeId> {
    if let Some(root) = dom.shadow_root(id) {
        return dom.children(root).collect();
    }
    if dom.is_slot(id) {
        let given = dom.assigned_nodes(id, false);
        if !given.is_empty() {
            return given;
        }
    }
    dom.children(id).collect()
}

fn delegates(dom: &Dom, root: NodeId) -> bool {
    matches!(
        dom.get(root).map(|n| &n.data),
        Some(NodeData::ShadowRoot {
            delegates_focus: true,
            ..
        })
    )
}
