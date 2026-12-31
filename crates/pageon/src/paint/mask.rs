//! Masks: what `mask: true` paints over in a screenshot. These are third-party frames
//! (the provenance tier the text views mark), and text a person cannot read but a vision
//! model would (contrast below 1.5:1 against its background, or a font size below 4 px): the
//! injection vectors in pixels.

use pageon_dom::{Edge, NodeData};
use pageon_layout::{Layout, Rect, Visibility};

use crate::Document;

/// The boxes to mask (top-level CSS px), and how many frames and texts they are.
pub(crate) struct Masks {
    pub(crate) boxes: Vec<Rect>,
    pub(crate) frames: usize,
    pub(crate) texts: usize,
}

impl Masks {
    /// The note for the image, if anything was masked.
    pub(crate) fn note(&self) -> Option<String> {
        if self.frames + self.texts == 0 {
            return None;
        }
        let plural =
            |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        Some(format!(
            "masked: {}, {}",
            plural(self.frames, "third-party frame", "third-party frames"),
            plural(self.texts, "unreadable text", "unreadable texts")
        ))
    }
}

pub(crate) fn find(doc: &Document, l: &Layout) -> Masks {
    let mut m = Masks {
        boxes: Vec::new(),
        frames: 0,
        texts: 0,
    };
    let top = crate::frames::origin_of(&doc.final_url);
    for f in &doc.frames {
        if f.origin != top
            && let Some(b) = l.box_of(f.owner)
            && b.area() > 0.0
        {
            m.boxes.push(b);
            m.frames += 1;
        }
    }
    let mut seen = std::collections::HashSet::new();
    for e in doc.dom.traverse(doc.dom.root()) {
        let Edge::Enter(id) = e else { continue };
        let Some(NodeData::Text(t)) = doc.dom.get(id).map(|n| &n.data) else {
            continue;
        };
        if t.trim().is_empty() {
            continue;
        }
        let Some(p) = doc.dom.parent(id) else {
            continue;
        };
        if !seen.insert(p) || l.visibility(p) != Visibility::Visible {
            continue;
        }
        if (l.text_tiny(p) || l.text_contrast(p).is_some())
            && let Some(b) = l.box_of(p)
            && b.area() > 0.0
        {
            m.boxes.push(b);
            m.texts += 1;
        }
    }
    m
}
