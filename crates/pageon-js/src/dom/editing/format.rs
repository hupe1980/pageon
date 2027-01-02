//! Bold, italic and underline in editable content, by key and by `execCommand`.

use html5ever::ns;
use pageon_dom::{Boundary, Dom, Edge, NodeId, Position};

use super::{Kind, editing_host, history, host_selection, input_event, is_block, tag};
use crate::cv::{Cx, R};
use crate::dom::ranges::is_text;
use crate::dom::selecting::{current, select};

/// The element a format is made of, and another that means the same.
fn elements(kind: Kind) -> [&'static str; 2] {
    match kind {
        Kind::FormatBold => ["b", "strong"],
        Kind::FormatItalic => ["i", "em"],
        _ => ["u", "ins"],
    }
}

/// The command of a format key or of `execCommand`.
pub(crate) fn named(command: &str) -> Option<Kind> {
    Some(match command {
        "b" | "bold" => Kind::FormatBold,
        "i" | "italic" => Kind::FormatItalic,
        "u" | "underline" => Kind::FormatUnderline,
        _ => return None,
    })
}

/// The nearest element at or above `n` inside `host` that gives it the format.
fn giver(dom: &Dom, n: NodeId, host: NodeId, kind: Kind) -> Option<NodeId> {
    std::iter::successors(dom.parent(n), |&p| dom.parent(p))
        .take_while(|&p| p != host)
        .find(|&p| tag(dom, p).is_some_and(|t| elements(kind).contains(&t.as_str())))
}

/// The texts of `host` with a part between `s` and `e`. Spaces between blocks are none.
fn texts(dom: &Dom, host: NodeId, s: Boundary, e: Boundary) -> Vec<NodeId> {
    let after = |a: Boundary, b: Boundary| dom.compare_points(a, b) == Some(Position::After);
    dom.traverse(host)
        .filter_map(|edge| match edge {
            Edge::Enter(n) if is_text(dom, n) => Some(n),
            _ => None,
        })
        .filter(|&n| {
            after(Boundary::new(n, dom.node_length(n)), s) && after(e, Boundary::new(n, 0))
        })
        .filter(|&n| {
            let between = dom.character_data(n).is_some_and(|t| t.trim().is_empty())
                && dom
                    .parent(n)
                    .is_some_and(|p| dom.children(p).any(|c| is_block(dom, c)));
            !between
        })
        .collect()
}

/// `queryCommandState`: whether all that is selected has the format.
pub(super) fn state(cx: &Cx<'_, '_, '_>, kind: Kind) -> bool {
    let Some((s, e, _, _)) = current(cx) else {
        return false;
    };
    let dom = cx.dom();
    let Some(host) = editing_host(&dom, s.node) else {
        return false;
    };
    if s == e {
        return giver(&dom, s.node, host, kind).is_some();
    }
    let all = texts(&dom, host, s, e);
    !all.is_empty() && all.iter().all(|&n| giver(&dom, n, host, kind).is_some())
}

/// Gives the selection the format, or takes it away when all of it has it.
pub(crate) fn format(cx: &mut Cx<'_, '_, '_>, el: NodeId, kind: Kind, scripted: bool) -> R<bool> {
    let host = {
        let dom = cx.dom();
        editing_host(&dom, el).filter(|&h| {
            !dom.get(h)
                .and_then(|n| n.attr("contenteditable"))
                .is_some_and(|v| v.eq_ignore_ascii_case("plaintext-only"))
        })
    };
    let Some(host) = host else { return Ok(false) };
    let target = host_selection(cx, host);
    if !scripted && !input_event(cx, host, "beforeinput", kind, None, vec![target])? {
        return Ok(false);
    }
    if cx.dom().get(host).is_none() {
        return Ok(false);
    }
    let (s, e) = host_selection(cx, host);
    let all = texts(&cx.dom(), host, s, e);
    let (Some(&first), Some(&last)) = (all.first(), all.last()) else {
        return Ok(false);
    };
    let on = !all
        .iter()
        .all(|&n| giver(&cx.dom(), n, host, kind).is_some());
    let watch = history::watch(cx, host);
    let (first, last) = cut_out(cx, first, last, s, e);
    let to = Boundary::new(last, cx.dom().node_length(last));
    let chosen = texts(&cx.dom(), host, Boundary::new(first, 0), to);
    for n in chosen {
        if on {
            give(cx, n, host, kind)?;
            continue;
        }
        loop {
            let around = giver(&cx.dom(), n, host, kind);
            let Some(around) = around else { break };
            take(cx, n, around)?;
        }
    }
    let now = (
        Boundary::new(first, 0),
        Boundary::new(last, cx.dom().node_length(last)),
    );
    select(cx, now.0, now.1);
    history::editor(cx, host, watch, (s, e), now, kind);
    input_event(cx, host, "input", kind, None, Vec::new())?;
    Ok(true)
}

/// Splits the first and the last text where the selection begins and ends: the texts that are
/// selected whole then.
fn cut_out(
    cx: &Cx<'_, '_, '_>,
    first: NodeId,
    last: NodeId,
    s: Boundary,
    e: Boundary,
) -> (NodeId, NodeId) {
    let mut dom = cx.dom_mut();
    if e.node == last && e.offset < dom.node_length(last) {
        let _ = dom.split_text(last, e.offset);
    }
    if s.node == first && s.offset > 0 {
        let tail = dom.split_text(first, s.offset).unwrap_or(first);
        return (tail, if last == first { tail } else { last });
    }
    (first, last)
}

/// Puts a text into an element of the format, joined with one beside it.
fn give(cx: &Cx<'_, '_, '_>, n: NodeId, host: NodeId, kind: Kind) -> R<()> {
    if giver(&cx.dom(), n, host, kind).is_some() {
        return Ok(());
    }
    let Some(parent) = cx.dom().parent(n) else {
        return Ok(());
    };
    let plain = |x: Option<NodeId>| {
        let dom = cx.dom();
        x.filter(|&x| {
            tag(&dom, x).as_deref() == Some(elements(kind)[0])
                && dom.get(x).is_some_and(|x| x.attrs().is_empty())
        })
    };
    let beside = cx.dom().prev_sibling(n);
    let into = match plain(beside) {
        Some(before) => before,
        None => {
            let new = crate::dom::create_element(&mut cx.dom_mut(), ns!(html), elements(kind)[0]);
            crate::dom::insert(cx, parent, new, Some(n))?;
            new
        }
    };
    crate::dom::insert(cx, into, n, None)?;
    let beside = cx.dom().next_sibling(into);
    if let Some(after) = plain(beside) {
        let kids: Vec<NodeId> = cx.dom().children(after).collect();
        for k in kids {
            crate::dom::insert(cx, into, k, None)?;
        }
        crate::dom::detach(cx, after)?;
    }
    Ok(())
}

/// Takes the element `of` away around the text `n`: what stands beside it keeps it.
fn take(cx: &Cx<'_, '_, '_>, n: NodeId, of: NodeId) -> R<()> {
    let mut inner = n;
    while inner != of {
        let Some(outer) = cx.dom().parent(inner) else {
            return Ok(());
        };
        let kids: Vec<NodeId> = cx.dom().children(outer).collect();
        let at = kids.iter().position(|&k| k == inner).unwrap_or(0);
        let Some(around) = cx.dom().parent(outer) else {
            return Ok(());
        };
        let after = cx.dom().next_sibling(outer);
        for (part, before) in [(&kids[..at], Some(outer)), (&kids[at + 1..], after)] {
            if part.is_empty() {
                continue;
            }
            let copy = cx.dom_mut().copy(None, outer, false);
            let Some(copy) = copy else { continue };
            for &k in part {
                crate::dom::insert(cx, copy, k, None)?;
            }
            crate::dom::insert(cx, around, copy, before)?;
        }
        inner = outer;
    }
    let Some(around) = cx.dom().parent(of) else {
        return Ok(());
    };
    let kids: Vec<NodeId> = cx.dom().children(of).collect();
    for k in kids {
        crate::dom::insert(cx, around, k, Some(of))?;
    }
    crate::dom::detach(cx, of)
}
