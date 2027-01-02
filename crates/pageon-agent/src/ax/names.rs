//! What a control is called: its text, its picture, the card around it.

use super::*;

/// What a person sees or hears here that is no text: a picture, `canvas`, video or audio.
/// Decoration (`alt=""`) has no line, nor has what stands beside its text in one element.
pub(super) fn media(
    frame: &crate::page::FramePage,
    role: &str,
    name: &str,
    node: &AxNode,
    dom: Option<usize>,
    children: &[usize],
) -> Option<&'static str> {
    let d = dom?;
    let n = &frame.dom[d];
    let word = match n.name.as_str() {
        "video" => "video",
        "audio" => "audio",
        "canvas" => "canvas",
        _ if role == "image" && !ignored(node) => "image",
        _ => return None,
    };
    let bounds = n.layout.as_ref()?.bounds;
    if n.attr("aria-hidden") == Some("true") || !text_below(frame, children, Read::Shown).is_empty()
    {
        return None;
    }
    // A drawing in the page without a name is mostly a logo or an ornament.
    let large = bounds.w.min(bounds.h) >= PICTURE && n.name != "svg";
    (!name.is_empty() || large || word == "audio").then_some(word)
}

/// The name of a picture, a player or something to click. Players, canvases and plain elements
/// have no role that takes a name, but pages label them all the same.
pub(super) fn media_name(
    frame: &crate::page::FramePage,
    dom: Option<usize>,
    name: String,
) -> String {
    let label = dom.and_then(|d| frame.dom[d].attr("aria-label"));
    match label.map(normalize) {
        Some(label) if name.is_empty() => label,
        _ => name,
    }
}

/// The languages of the captions and subtitles that a player names, at most six.
pub(super) fn captions<'n>(frame: &'n crate::page::FramePage, d: usize) -> Vec<&'n str> {
    let mut out = Vec::new();
    for n in frame.dom.iter().skip(d + 1).take(24) {
        if n.parent.is_none_or(|p| p < d) || out.len() == 6 {
            break;
        }
        let kind = n.attr("kind").unwrap_or("subtitles");
        if n.name != "track" || !matches!(kind, "captions" | "subtitles") {
            continue;
        }
        let language = n.attr("srclang").unwrap_or_default();
        let clean = |b: u8| b.is_ascii_alphanumeric() || b == b'-';
        let known = (1..=12).contains(&language.len()) && language.bytes().all(clean);
        let language = if known { language } else { "yes" };
        if !out.contains(&language) {
            out.push(language);
        }
    }
    out
}

/// `~~text~~` when a line goes through it.
pub(super) fn strike(frame: &crate::page::FramePage, dom: Option<usize>, text: String) -> String {
    if dom.is_some_and(|d| frame.dom[d].struck) {
        format!("~~{text}~~")
    } else {
        text
    }
}

/// A name with `~~` around the parts a line goes through.
pub(super) fn strike_in(
    frame: &crate::page::FramePage,
    children: &[usize],
    mut name: String,
) -> String {
    if !frame.struck {
        return name;
    }
    let mut from = 0;
    let mut open: Vec<(usize, u32)> = children.iter().rev().map(|&c| (c, 0)).collect();
    while let Some((c, depth)) = open.pop() {
        let n = &frame.ax[c];
        if role_of(n) == "StaticText" {
            let struck = n
                .backend_dom_node_id
                .and_then(|b| frame.by_backend.get(&b))
                .is_some_and(|&d| frame.dom[d].struck);
            let text = name_of(n);
            if struck
                && !text.is_empty()
                && let Some(at) = name.get(from..).and_then(|rest| rest.find(&text))
            {
                let at = from + at;
                name.replace_range(at..at + text.len(), &format!("~~{text}~~"));
                from = at + text.len() + 4;
            }
        } else if depth < 8 {
            let kids = n.child_ids.iter().rev();
            let kids = kids.filter_map(|k| frame.ax_by_id.get(k.as_str()));
            open.extend(kids.map(|&k| (k, depth + 1)));
        }
    }
    name
}

/// What the markup says about the control of `node`, which has no name.
pub(crate) fn hint_at(frame: &crate::page::FramePage, node: &AxNode, role: &str) -> Option<String> {
    let backend = node.backend_dom_node_id?;
    let dom = *frame.by_backend.get(&backend)?;
    let single = !CONTAINER.contains(&role);
    single.then(|| crate::hints::hint(frame, dom)).flatten()
}

/// What opens a tree item by itself: an element without text that listens for clicks.
pub(super) fn arrow_of(frame: &crate::page::FramePage, children: &[usize]) -> Option<usize> {
    children.iter().copied().find(|&c| {
        let n = &frame.ax[c];
        let dom = n
            .backend_dom_node_id
            .and_then(|b| frame.by_backend.get(&b).copied());
        let drawn =
            |d: usize| frame.dom[d].clickable && visibility(frame, d) == Visibility::Visible;
        GENERIC.contains(&role_of(n).as_str())
            && dom.is_some_and(drawn)
            && descendant_text(frame, &[c]).is_empty()
    })
}

/// The outermost controls and groups of controls below `children`, the content of a control
/// named `name`. A control with the same name as the one around it is left out: one line and
/// one ref do for a button in a link.
pub(super) fn held(
    frame: &crate::page::FramePage,
    outer: &str,
    name: &str,
    children: &[usize],
) -> Vec<usize> {
    // The text of a group is part of other names.
    let grouped = outer == "treeitem" || outer.starts_with("menuitem");
    let mut out = Vec::new();
    let mut open: Vec<usize> = children.iter().rev().copied().collect();
    while let Some(c) = open.pop() {
        let n = &frame.ax[c];
        let role = role_of(n);
        let group = role == "group" && grouped || CONTAINER.contains(&role.as_str());
        if !ignored(n) && (group || LEAF.contains(&role.as_str())) {
            // What can be ticked has a state of its own.
            let ticked = matches!(role.as_str(), "checkbox" | "radio" | "switch");
            let same = !group && !ticked && name_of(n) == name && !name.is_empty();
            if !same {
                out.push(c);
            }
            continue;
        }
        let kids = n.child_ids.iter().rev();
        open.extend(kids.filter_map(|k| frame.ax_by_id.get(k.as_str()).copied()));
    }
    out
}

/// The name an author gave a card; its text follows below.
pub(super) fn name_of_card(frame: &crate::page::FramePage, dom: Option<usize>) -> String {
    dom.and_then(|d| frame.dom[d].attr("aria-label"))
        .map(normalize)
        .unwrap_or_default()
}

/// Whether a person sees none of the text in `children`, or, without text, not `dom` itself.
pub(super) fn unseen(
    frame: &crate::page::FramePage,
    dom: Option<usize>,
    children: &[usize],
) -> bool {
    let mut text = false;
    let mut open = children.to_vec();
    while let Some(c) = open.pop() {
        let n = &frame.ax[c];
        if role_of(n) == "StaticText" {
            let shown = n
                .backend_dom_node_id
                .and_then(|b| frame.by_backend.get(&b))
                .is_none_or(|&d| visibility(frame, d) == Visibility::Visible);
            if shown {
                return false;
            }
            text = true;
        }
        let kids = n.child_ids.iter();
        open.extend(kids.filter_map(|k| frame.ax_by_id.get(k.as_str()).copied()));
    }
    text || dom.is_some_and(|d| visibility(frame, d) == Visibility::Hidden)
}

/// Whether hidden text could tell or ask something: a mark for the clipboard has no words.
pub(super) fn tells(text: &str) -> bool {
    text.chars().any(char::is_alphanumeric)
}

/// Roles that hold what belongs together: one entry of a table or a list.
pub(super) const ENTRY: [&str; 4] = ["row", "listitem", "article", "treeitem"];
/// Most characters of an entry's text that `find` reads.
pub(super) const MAX_ENTRY: usize = 300;

/// The nearest table row, list item or article around the node at `ax`.
pub(crate) fn entry_around(frame: &crate::page::FramePage, ax: usize) -> Option<usize> {
    let mut at = ax;
    for _ in 0..64 {
        let parent = frame.ax[at].parent_id.as_deref()?;
        at = *frame.ax_by_id.get(parent)?;
        if ENTRY.contains(&role_of(&frame.ax[at]).as_str()) {
            return Some(at);
        }
    }
    None
}

/// The name of the nearest labelled group (a fieldset with a legend) around the node at `ax`.
pub(crate) fn group_around(frame: &crate::page::FramePage, ax: usize) -> Option<String> {
    let mut at = ax;
    for _ in 0..64 {
        let parent = frame.ax[at].parent_id.as_deref()?;
        at = *frame.ax_by_id.get(parent)?;
        let n = &frame.ax[at];
        if matches!(role_of(n).as_str(), "group" | "radiogroup") {
            let name = normalize(&name_of(n));
            if !name.is_empty() {
                return Some(crate::quote::clip(&name, MAX_ENTRY));
            }
        }
    }
    None
}

/// The text a person sees in the entry at `ax`, without its buttons and the options of its
/// fields, which every entry repeats.
pub(crate) fn entry_text(frame: &crate::page::FramePage, ax: usize) -> String {
    let mut out = String::new();
    let mut open = vec![ax];
    while let Some(i) = open.pop() {
        let n = &frame.ax[i];
        let role = role_of(n);
        if role == "StaticText" {
            let shown = n
                .backend_dom_node_id
                .and_then(|b| frame.by_backend.get(&b))
                .is_none_or(|&d| visibility(frame, d) == Visibility::Visible);
            if shown {
                if !out.is_empty() && !prop_true(n, RUNS_ON) {
                    out.push(' ');
                }
                out.push_str(&name_of(n));
                if out.len() > 4 * MAX_ENTRY {
                    break;
                }
            }
        } else if !matches!(role.as_str(), "button" | "combobox" | "listbox") {
            let kids = n.child_ids.iter().rev();
            open.extend(kids.filter_map(|k| frame.ax_by_id.get(k.as_str()).copied()));
        }
    }
    crate::quote::clip(&normalize(&out), MAX_ENTRY)
}

pub(super) fn descendant_text(frame: &crate::page::FramePage, children: &[usize]) -> String {
    text_below(frame, children, Read::Text)
}

/// What a clickable element is called without a name of its own: the text and the names of the
/// pictures that a person sees in it, else, for an icon, the text for screen readers.
pub(super) fn content_name(frame: &crate::page::FramePage, children: &[usize]) -> String {
    let seen = text_below(frame, children, Read::Seen);
    if seen.is_empty() {
        return descendant_text(frame, children);
    }
    seen
}

/// The paragraphs of the editor `node`: the blocks that hold text a person sees, with that
/// text, and whether some of it is in none of them.
pub(super) fn paragraphs(
    frame: &crate::page::FramePage,
    node: &AxNode,
    children: &[usize],
) -> (Vec<(usize, String)>, bool) {
    let mut out = Vec::new();
    for &c in children {
        paragraphs_in(frame, c, 0, &mut out);
    }
    // The value is what a person sees of it.
    let value = node.value.as_ref().and_then(|v| v.as_text());
    let value = normalize(&value.unwrap_or_default());
    let (mut rest, mut loose) = (value.as_str(), false);
    out.retain(|(_, text)| {
        let Some(i) = rest.find(text.as_str()) else {
            return false;
        };
        loose |= !rest[..i].trim().is_empty();
        rest = &rest[i + text.len()..];
        true
    });
    (out, loose || !rest.trim().is_empty())
}

/// The paragraphs of an editor (with their text) and the elements it holds in the order of the
/// page, and whether each is inside of a paragraph.
pub(super) fn in_order<'a>(
    frame: &crate::page::FramePage,
    children: &[usize],
    lines: &'a [(usize, String)],
    held: &[usize],
) -> Vec<(usize, Option<&'a str>, bool)> {
    if held.is_empty() {
        return lines
            .iter()
            .map(|(ax, t)| (*ax, Some(&**t), false))
            .collect();
    }
    let mut out = Vec::new();
    let mut open: Vec<(usize, bool)> = children.iter().rev().map(|&c| (c, false)).collect();
    while let Some((c, inside)) = open.pop() {
        if held.contains(&c) {
            out.push((c, None, inside));
            continue;
        }
        let line = lines.iter().find(|(ax, _)| *ax == c);
        if let Some((_, text)) = line {
            out.push((c, Some(text.as_str()), inside));
        }
        let kids = frame.ax[c].child_ids.iter().rev();
        let kids = kids.filter_map(|k| frame.ax_by_id.get(k.as_str()).copied());
        open.extend(kids.map(|k| (k, inside || line.is_some())));
    }
    out
}

/// Adds the paragraphs at `ax` to `out` and gives the text that is in none.
fn paragraphs_in(
    frame: &crate::page::FramePage,
    ax: usize,
    depth: u32,
    out: &mut Vec<(usize, String)>,
) -> String {
    let node = &frame.ax[ax];
    let dom = node
        .backend_dom_node_id
        .and_then(|b| frame.by_backend.get(&b).copied());
    if role_of(node) == "StaticText" {
        let gap = if prop_true(node, RUNS_ON) { "" } else { " " };
        return if dom.is_some_and(|d| visibility(frame, d) == Visibility::Visible) {
            format!("{gap}{}", name_of(node))
        } else {
            String::new()
        };
    }
    if depth > MOST_NESTED {
        return String::new();
    }
    let at = out.len();
    let kids = node.child_ids.iter();
    let text = kids
        .filter_map(|k| frame.ax_by_id.get(k.as_str()))
        .fold(String::new(), |t, &k| {
            t + &paragraphs_in(frame, k, depth + 1, out)
        });
    let block = dom.is_some_and(|d| {
        let layout = frame.dom[d].layout.as_ref();
        layout.is_some_and(|l| !l.display.starts_with("inline"))
    });
    if block && !text.trim().is_empty() {
        out.insert(at, (ax, normalize(&text)));
        return String::new();
    }
    text
}

/// What a line of an editor is besides a paragraph.
pub(super) fn kind_of_line(frame: &crate::page::FramePage, d: usize) -> &'static str {
    let tag = |d: usize| frame.dom[d].name.as_str();
    match (tag(d), frame.dom[d].parent.map(tag)) {
        ("li", _) | (_, Some("li")) => " item",
        ("h1" | "h2" | "h3" | "h4" | "h5" | "h6", _) => " heading",
        _ => "",
    }
}

/// What [`text_below`] reads.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Read {
    /// All text.
    Text,
    /// Text without what is not rendered (the `<title>` of a shape).
    Shown,
    /// Text and the names of pictures, each where a person sees it.
    Seen,
}

pub(super) fn text_below(frame: &crate::page::FramePage, children: &[usize], read: Read) -> String {
    let mut out = String::new();
    let generated = |out: &mut String, n: &AxNode, side: &str| {
        if let Some(t) = prop(n, side).and_then(|v| v.as_str()) {
            out.push(' ');
            out.push_str(t);
        }
    };
    let picture = |n: &AxNode| {
        read == Read::Seen && role_of(n) == "image" && !ignored(n) && !name_of(n).is_empty()
    };
    let seen = |n: &AxNode| {
        n.backend_dom_node_id
            .and_then(|b| frame.by_backend.get(&b))
            .is_none_or(|&d| visibility(frame, d) == Visibility::Visible)
    };
    // The nodes to read. One with `true` was read: what a stylesheet puts after it is next.
    let start = children.iter().rev();
    let mut open: Vec<(usize, u32, bool)> = start.map(|&c| (c, 0, false)).collect();
    while let Some((c, depth, end)) = open.pop() {
        let n = &frame.ax[c];
        if end {
            generated(&mut out, n, GENERATED[1]);
        } else if role_of(n) == "StaticText" || picture(n) {
            if read == Read::Seen && !seen(n) {
                continue;
            }
            if !out.is_empty() && !prop_true(n, RUNS_ON) {
                out.push(' ');
            }
            out.push_str(&name_of(n));
            // Enough for the caller to see that it is too long, in any script.
            if out.len() > 4 * MAX_NAME {
                break;
            }
        } else if depth < 8 && !(read == Read::Shown && not_rendered(n)) {
            generated(&mut out, n, GENERATED[0]);
            open.push((c, depth, true));
            let kids = n.child_ids.iter().rev();
            let kids = kids.filter_map(|k| frame.ax_by_id.get(k.as_str()));
            open.extend(kids.map(|&k| (k, depth + 1, false)));
        }
    }
    normalize(&out)
}
