//! `innerText` as the HTML standard defines it: the text as rendered, from computed styles.

use pageon_dom::{Dom, Edge, NodeData, NodeId};
use pageon_style::Styler;
use style::computed_values::visibility::T as Visibility;
use style::computed_values::white_space_collapse::T as Collapse;
use style::properties::ComputedValues;
use style::values::computed::{Display, TextTransform};
use style::values::specified::box_::{DisplayInside, DisplayOutside};

use crate::cv::Cx;

/// Elements whose children are not what they show.
const REPLACED: &[&str] = &[
    "audio", "canvas", "iframe", "img", "input", "meter", "noscript", "object", "progress",
    "textarea", "video",
];

/// The `innerText` of an element: its text content when it is not rendered.
pub(crate) fn read(cx: &Cx<'_, '_, '_>, id: NodeId) -> String {
    let rendered = cx
        .realm
        .with_styles(|dom, styler| rendered(dom, styler, id));
    rendered
        .flatten()
        .unwrap_or_else(|| super::text_content(&cx.dom(), id))
}

#[derive(Default)]
struct Out {
    text: String,
    /// Line breaks due before the next text.
    breaks: usize,
    /// A collapsed space due before the next text of the line.
    space: bool,
}

impl Out {
    /// A block's edge: at least `n` breaks, none at the start.
    fn block(&mut self, n: usize) {
        self.breaks = self.breaks.max(n);
        self.space = false;
    }

    /// Writes the breaks and the space that are due.
    fn flush(&mut self) {
        if !self.text.is_empty() {
            self.text.extend(std::iter::repeat_n('\n', self.breaks));
        }
        let mid_line = !self.text.is_empty() && !self.text.ends_with(['\n', '\t']);
        if self.space && mid_line {
            self.text.push(' ');
        }
        (self.breaks, self.space) = (0, false);
    }

    fn separator(&mut self, c: char) {
        self.space = false;
        self.flush();
        self.text.push(c);
    }

    fn text(&mut self, data: &str, style: &ComputedValues) {
        let collapse = style.slow_clone_white_space_collapse();
        if matches!(collapse, Collapse::Preserve | Collapse::BreakSpaces) {
            if !data.is_empty() {
                self.flush();
                self.text.push_str(&transformed(data, style));
            }
            return;
        }
        let data = transformed(data, style);
        let mut rest = data.as_str();
        while let Some(c) = rest.chars().next() {
            if c == '\n' && collapse == Collapse::PreserveBreaks {
                self.separator('\n');
                rest = &rest[1..];
            } else if matches!(c, ' ' | '\n' | '\t' | '\r') {
                self.space |= self.breaks == 0;
                rest = &rest[1..];
            } else {
                let end = rest.find([' ', '\n', '\t', '\r']).unwrap_or(rest.len());
                self.flush();
                self.text.push_str(&rest[..end]);
                rest = &rest[end..];
            }
        }
    }
}

fn transformed(data: &str, style: &ComputedValues) -> String {
    let t = style.slow_clone_text_transform();
    if t.contains(TextTransform::UPPERCASE) {
        data.to_uppercase()
    } else if t.contains(TextTransform::LOWERCASE) {
        data.to_lowercase()
    } else if t.contains(TextTransform::CAPITALIZE) {
        let mut out = String::with_capacity(data.len());
        let mut start = true;
        for c in data.chars() {
            if start && c.is_alphanumeric() {
                out.extend(c.to_uppercase());
            } else {
                out.push(c);
            }
            start = c.is_whitespace() || (start && !c.is_alphanumeric());
        }
        out
    } else {
        data.to_string()
    }
}

fn display(style: &ComputedValues) -> Display {
    style.slow_clone_display()
}

/// Whether the element's own children are shown.
fn shows_children(dom: &Dom, id: NodeId) -> bool {
    dom.get(id)
        .is_some_and(|n| !REPLACED.iter().any(|t| n.is_html(t)))
}

/// The content of a closed `<details>`, all but its first summary.
fn in_closed_details(dom: &Dom, id: NodeId) -> bool {
    let Some(p) = dom.parent(id) else {
        return false;
    };
    dom.get(p)
        .is_some_and(|n| n.is_html("details") && n.attr("open").is_none())
        && dom
            .children(p)
            .find(|&c| dom.get(c).is_some_and(|n| n.is_html("summary")))
            != Some(id)
}

/// Whether an element is on the page to see: it may be scrolled away, or have no size.
pub(super) fn shown(dom: &Dom, styler: &Styler, id: NodeId) -> bool {
    let seen = styler.style(dom, id).is_some_and(|s| {
        let d = display(&s);
        !d.is_none() && !d.is_contents() && s.slow_clone_visibility() == Visibility::Visible
    });
    // The areas of an image map have no box.
    let area = dom.get(id).is_some_and(|n| n.is_html("area"));
    (seen || area)
        && !std::iter::once(id)
            .chain(dom.flat_ancestors(id))
            .any(|n| in_closed_details(dom, n))
}

/// Whether another box of this kind follows among the siblings.
fn followed(dom: &Dom, styler: &Styler, id: NodeId, inside: DisplayInside) -> bool {
    let mut next = dom.next_sibling(id);
    while let Some(n) = next {
        if styler
            .style(dom, n)
            .is_some_and(|s| display(&s).inside() == inside)
        {
            return true;
        }
        next = dom.next_sibling(n);
    }
    false
}

fn rendered(dom: &Dom, styler: &Styler, root: NodeId) -> Option<String> {
    if display(&*styler.style(dom, root)?).is_none() {
        return None;
    }
    let mut out = Out::default();
    // The styles of the open elements, `None` below one that shows nothing.
    let mut open: Vec<Option<_>> = Vec::new();
    for edge in dom.traverse(root) {
        match edge {
            Edge::Enter(id) => match dom.get(id).map(|n| &n.data) {
                Some(NodeData::Element { .. }) => {
                    let hidden = open.last().is_some_and(Option::is_none)
                        || (id != root && in_closed_details(dom, id));
                    let style = (!hidden)
                        .then(|| styler.style(dom, id))
                        .flatten()
                        .filter(|s| !display(s).is_none());
                    let node = dom.get(id)?;
                    if let Some(s) = &style {
                        if node.is_html("br") && s.slow_clone_visibility() == Visibility::Visible {
                            out.separator('\n');
                        } else if id != root {
                            out.block_edge(node.is_html("p"), display(s));
                        }
                    }
                    let shown = style.is_some() && shows_children(dom, id);
                    // A replaced element is content of its line: the space before it stays.
                    open.push(style.filter(|_| shown));
                }
                Some(NodeData::Text(t)) => {
                    if let Some(Some(s)) = open.last()
                        && s.slow_clone_visibility() == Visibility::Visible
                        && !in_closed_details(dom, id)
                    {
                        out.text(t, s);
                    }
                }
                _ => {}
            },
            Edge::Leave(id) => {
                let Some(node) = dom.get(id).filter(|n| n.local_name().is_some()) else {
                    continue;
                };
                let Some(Some(s)) = open.pop() else { continue };
                if id == root {
                    continue;
                }
                let d = display(&s);
                match d.inside() {
                    DisplayInside::TableCell => {
                        if followed(dom, styler, id, DisplayInside::TableCell) {
                            out.separator('\t');
                        }
                    }
                    DisplayInside::TableRow => out.block(1),
                    _ => out.block_edge(node.is_html("p"), d),
                }
            }
        }
    }
    Some(out.text)
}

impl Out {
    fn block_edge(&mut self, paragraph: bool, d: Display) {
        if paragraph {
            self.block(2);
        } else if d.outside() == DisplayOutside::Block
            || d.outside() == DisplayOutside::TableCaption
        {
            self.block(1);
        }
    }
}
