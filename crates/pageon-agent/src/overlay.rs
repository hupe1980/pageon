//! What lies over an element, and how a person would go on: its buttons and links.

use crate::page::{FramePage, NodeKey, Page};
use crate::refs::Signature;

/// Most buttons and links named.
pub const MAX_CHOICES: usize = 4;

/// The named buttons and links of what covers the element `key`.
pub(crate) fn choices(
    page: &Page<'_>,
    present: &[(NodeKey, Signature)],
    key: &NodeKey,
) -> Vec<(NodeKey, String)> {
    let Some(frame) = page.frames.iter().find(|f| f.frame_id == key.frame_id) else {
        return Vec::new();
    };
    let Some(&target) = frame.by_backend.get(&key.backend_id) else {
        return Vec::new();
    };
    let Some(top) = frame.dom[target].covered_by else {
        return Vec::new();
    };
    // From what covers outwards, as long as it does not hold the element itself. A button on top
    // stands for the box it is in.
    let is_choice = present.iter().any(|(k, s)| {
        let own = k.frame_id == frame.frame_id && k.backend_id == frame.dom[top].backend_id;
        own && matches!(s.role.as_str(), "button" | "link")
    });
    let parent = frame.dom[top].parent;
    let mut around = parent
        .filter(|&p| is_choice && !within(frame, target, p))
        .or(Some(top));
    while let Some(k) = around.filter(|&k| !within(frame, target, k)) {
        let found = inside(page, present, frame, k);
        if !found.is_empty() {
            return found;
        }
        around = frame.dom[k].parent;
    }
    // A backdrop beside its dialog.
    (0..frame.dom.len())
        .filter(|&i| {
            let n = &frame.dom[i];
            let dialog = matches!(n.attr("role"), Some("dialog" | "alertdialog"))
                || n.name == "dialog"
                || n.attr("aria-modal") == Some("true");
            dialog && !within(frame, target, i)
        })
        .map(|i| inside(page, present, frame, i))
        .find(|c| !c.is_empty())
        .unwrap_or_default()
}

/// Whether node `i` is `root` or inside it.
fn within(frame: &FramePage<'_>, i: usize, root: usize) -> bool {
    let mut at = Some(i);
    while let Some(k) = at {
        if k == root {
            return true;
        }
        at = frame.dom[k].parent;
    }
    false
}

/// The buttons in `root` that a person sees, then those that only fold out more (a consent
/// banner explains each purpose in one), then the links. Those of its frames too: a banner often
/// is one.
fn inside(
    page: &Page<'_>,
    present: &[(NodeKey, Signature)],
    frame: &FramePage<'_>,
    root: usize,
) -> Vec<(NodeKey, String)> {
    let seen = |key: &NodeKey| {
        if key.frame_id == frame.frame_id {
            return frame.by_backend.get(&key.backend_id).is_some_and(|&i| {
                let n = &frame.dom[i];
                n.layout.is_some() && n.covered_by.is_none() && within(frame, i, root)
            });
        }
        // Outwards through the frames around it, up to this one.
        let mut id = key.frame_id.as_str();
        for _ in 0..page.frames.len() {
            let Some(f) = page.frames.iter().find(|f| f.frame_id == id) else {
                return false;
            };
            let Some(parent) = f.parent_frame_id else {
                return false;
            };
            if parent == frame.frame_id {
                let owner = f.owner_backend_id.and_then(|b| frame.by_backend.get(&b));
                return owner.is_some_and(|&i| within(frame, i, root));
            }
            id = parent;
        }
        false
    };
    let folds = |key: &NodeKey| {
        let f = page.frames.iter().find(|f| f.frame_id == key.frame_id);
        f.and_then(|f| f.by_backend.get(&key.backend_id).map(|&i| &f.dom[i]))
            .is_some_and(|n| n.name == "summary" || n.attr("aria-expanded").is_some())
    };
    let mut found: Vec<(NodeKey, String)> = Vec::new();
    for (role, folding) in [("button", false), ("button", true), ("link", false)] {
        for (key, s) in present {
            if found.len() == MAX_CHOICES {
                return found;
            }
            if s.role == role
                && !s.name.is_empty()
                && (role == "link" || folds(key) == folding)
                && seen(key)
            {
                found.push((key.clone(), s.name.clone()));
            }
        }
    }
    found
}
