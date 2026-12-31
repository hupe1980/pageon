//! Text over a drawing: a viewer paints a page on a canvas and lays its words over it in no
//! colour, so that a person can select them. Whether something is drawn there tells such words
//! from ones the page hides.

use std::cell::{OnceCell, RefCell};
use std::rc::Rc;

use pageon_dom::NodeId;

use crate::boxes::paint::hit::{Painters, painted};
use crate::boxes::tree::{BoxId, Kind};
use crate::{Layout, Rect};

/// What the canvases of a document show.
pub trait Drawings {
    /// The canvases with a picture.
    fn canvases(&self) -> Vec<NodeId>;
    /// Whether a part of a canvas (`x, y, width, height`, as shares of its size) holds more
    /// than one colour. Takes the same time for a part of any size.
    fn drawn(&self, canvas: NodeId, part: [f32; 4]) -> bool;
}

/// Most lines of one element that are looked at; more are taken for hidden.
const MOST_LINES: usize = 64;

/// The drawings, with what a view asks for each of its texts.
pub(crate) struct Looks {
    drawings: Rc<dyn Drawings>,
    /// The canvases a person sees, with their content boxes.
    canvases: OnceCell<Vec<(NodeId, Rect)>>,
    painters: OnceCell<Painters>,
    /// The answers: each element has one for the whole view, also when the looks run out.
    drawn: RefCell<foldhash::HashMap<NodeId, bool>>,
}

impl Layout {
    /// Tells the layout where to look for drawings, for one view: they may change without a
    /// new layout.
    pub fn set_drawings(&self, drawings: Rc<dyn Drawings>) {
        *self.drawings.borrow_mut() = Some(Rc::new(Looks {
            drawings,
            canvases: OnceCell::new(),
            painters: OnceCell::new(),
            drawn: RefCell::default(),
        }));
    }

    /// Whether the text directly in this element is in no colour and lies on a canvas with
    /// something drawn under each of its lines. The drawing may show other words.
    pub fn text_drawn(&self, id: NodeId) -> bool {
        let Some(looks) = self.drawings.borrow().clone() else {
            return false;
        };
        if !self.text_clear(id) {
            return false;
        }
        let known = looks.drawn.borrow().get(&id).copied();
        known.unwrap_or_else(|| {
            let drawn = self.over_a_drawing(id, &looks);
            looks.drawn.borrow_mut().insert(id, drawn);
            drawn
        })
    }

    fn over_a_drawing(&self, id: NodeId, looks: &Looks) -> bool {
        let canvases = looks.canvases.get_or_init(|| {
            let all = looks.drawings.canvases().into_iter();
            all.filter(|&c| {
                self.visibility(c) == crate::Visibility::Visible && !self.out_of_sight(c)
            })
            .filter_map(|c| Some((c, self.content_rect(c)?)))
            .collect()
        });
        if canvases.is_empty() {
            return false;
        }
        let mut lines = Vec::new();
        self.lines_in(id, &mut lines);
        let drawn = |l: &Rect| {
            let at = (l.x + l.width / 2.0, l.y + l.height / 2.0);
            canvases.iter().any(|(c, on)| {
                let part = [
                    (l.x - on.x) / on.width,
                    (l.y - on.y) / on.height,
                    l.width / on.width,
                    l.height / on.height,
                ];
                holds(on, at)
                    && self.left_of(*c, *on, id).is_some_and(|r| holds(&r, at))
                    && looks.drawings.drawn(*c, part)
                    && self.paints_at(*c, at, looks)
            })
        };
        !lines.is_empty() && lines.len() <= MOST_LINES && lines.iter().all(drawn)
    }

    /// What the boxes around a canvas at `r` leave of it. One that scrolls `text` with the
    /// canvas cuts nothing, as a person scrolls to both.
    fn left_of(&self, canvas: NodeId, mut r: Rect, text: NodeId) -> Option<Rect> {
        let around = |id| std::iter::successors(id, |&b: &BoxId| self.tree[b].containing_block());
        let with_text: Vec<BoxId> = around(self.bx(text)).collect();
        let clippers = self.clippers();
        for b in around(self.bx(canvas)).skip(1) {
            let Some(clip) = clippers.get(&b) else {
                continue;
            };
            if (clip.scroll_x || clip.scroll_y) && with_text.contains(&b) {
                // What is further out cuts the box that scrolls, and the text with it.
                break;
            }
            let port = self.tree[b].dom.and_then(|d| self.box_of(d))?;
            if clip.x || clip.scroll_x {
                let x = r.x.max(port.x);
                r.width = (r.x + r.width).min(port.x + port.width) - x;
                r.x = x;
            }
            if clip.y || clip.scroll_y {
                let y = r.y.max(port.y);
                r.height = (r.y + r.height).min(port.y + port.height) - y;
                r.y = y;
            }
        }
        Some(r)
    }

    /// The lines of the text directly in an element, in document coordinates.
    pub(crate) fn lines_in(&self, id: NodeId, out: &mut Vec<Rect>) {
        let mut open: Vec<BoxId> = self.bx(id).into_iter().collect();
        let first = open.first().copied();
        let (sx, sy) = self.viewport_scroll();
        while let Some(b) = open.pop() {
            let n = &self.tree[b];
            match n.kind {
                Kind::Text => {
                    let lines = n.dom.map(|t| self.text_rects(t, 0, u32::MAX));
                    out.extend(
                        lines
                            .into_iter()
                            .flatten()
                            .filter(|r| r.width > 0.0 && r.height > 0.0)
                            .map(|r| Rect {
                                x: r.x + sx,
                                y: r.y + sy,
                                ..r
                            }),
                    );
                }
                Kind::Anonymous => open.extend(&n.children),
                _ if Some(b) == first => open.extend(&n.children),
                _ => {}
            }
        }
    }

    /// Whether canvas `id` is what is painted last at a document point, but for clear boxes.
    fn paints_at(&self, id: NodeId, (x, y): (f32, f32), looks: &Looks) -> bool {
        let Some(b) = self.bx(id) else { return false };
        let tree = self.paint_tree();
        let painters = looks.painters.get_or_init(|| Painters::of(tree));
        painted(tree, x, y, self.viewport_scroll(), b, painters) == Some(b)
    }

    /// The content box of an element, in document coordinates.
    fn content_rect(&self, id: NodeId) -> Option<Rect> {
        let r = self.box_of(id)?;
        let l = self.tree[self.bx(id)?].final_layout();
        let (width, height) = self.content_size(id)?;
        // A transform scales the border box; the content box goes with it.
        let (kx, ky) = (r.width / l.size.width, r.height / l.size.height);
        Some(Rect {
            x: r.x + (l.border.left + l.padding.left) * kx,
            y: r.y + (l.border.top + l.padding.top) * ky,
            width: width * kx,
            height: height * ky,
        })
    }
}

fn holds(r: &Rect, (x, y): (f32, f32)) -> bool {
    x >= r.x && y >= r.y && x < r.x + r.width && y < r.y + r.height
}
