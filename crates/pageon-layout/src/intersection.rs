//! The geometry of Intersection Observer (W3C): margins, the root's rectangle, and what is
//! left of a target after every box between it and the root has clipped it.

use pageon_dom::NodeId;

use crate::boxes::{self, tree::Node};
use crate::{Layout, Rect, Visibility};

/// One side of a [`Margin`].
#[derive(Debug, Clone, Copy, PartialEq)]
enum Side {
    Px(f64),
    Percent(f64),
}

/// A `rootMargin` or `scrollMargin`: how far each side of a box moves outward (top, right,
/// bottom, left).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Margin([Side; 4]);

impl Default for Margin {
    fn default() -> Self {
        Self([Side::Px(0.0); 4])
    }
}

impl Side {
    fn parse(token: &str) -> Option<Self> {
        let unit = token.find(|c: char| c == '%' || c.is_ascii_alphabetic())?;
        let (number, unit) = token.split_at(unit);
        if !number.ends_with(|c: char| c.is_ascii_digit()) {
            return None;
        }
        let v = number.parse::<f64>().ok().filter(|v| v.is_finite())?;
        // CSS absolute lengths, in px.
        let px = match unit.to_ascii_lowercase().as_str() {
            "%" => return Some(Self::Percent(v)),
            "px" => 1.0,
            "in" => 96.0,
            "cm" => 96.0 / 2.54,
            "mm" => 96.0 / 25.4,
            "q" => 96.0 / 101.6,
            "pt" => 96.0 / 72.0,
            "pc" => 16.0,
            _ => return None,
        };
        Some(Self::Px(v * px))
    }

    fn of(self, length: f64) -> f64 {
        match self {
            Self::Px(v) => v,
            Self::Percent(p) => p / 100.0 * length,
        }
    }
}

impl std::fmt::Display for Side {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Px(v) => write!(f, "{v}px"),
            Self::Percent(v) => write!(f, "{v}%"),
        }
    }
}

impl std::fmt::Display for Margin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let [t, r, b, l] = self.0;
        write!(f, "{t} {r} {b} {l}")
    }
}

impl Margin {
    /// One to four absolute lengths or percentages, expanded as CSS `margin` (none: zero);
    /// `None` for anything else.
    pub fn parse(text: &str) -> Option<Self> {
        let sides = text
            .split_ascii_whitespace()
            .map(Side::parse)
            .collect::<Option<Vec<_>>>()?;
        Some(Self(match sides[..] {
            [] => return Some(Self::default()),
            [a] => [a; 4],
            [a, b] => [a, b, a, b],
            [a, b, c] => [a, b, c, b],
            [a, b, c, d] => [a, b, c, d],
            _ => return None,
        }))
    }

    /// The box with its sides moved. Percentages are of the box's height at the top and bottom
    /// and of its width at the sides, as browsers do (the draft's text says width for all).
    fn grow(&self, b: Bounds) -> Bounds {
        let [t, r, bottom, l] = self.0;
        let (w, h) = (b.x1 - b.x0, b.y1 - b.y0);
        Bounds {
            x0: b.x0 - l.of(w),
            y0: b.y0 - t.of(h),
            x1: b.x1 + r.of(w),
            y1: b.y1 + bottom.of(h),
        }
    }
}

/// A box by its edges in viewport coordinates. In `f64`, an edge's sum and difference are exact
/// for layout's values, so an uncut target keeps exactly its area.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Bounds {
    /// Left edge.
    pub x0: f64,
    /// Top edge.
    pub y0: f64,
    /// Right edge.
    pub x1: f64,
    /// Bottom edge.
    pub y1: f64,
}

impl From<Rect> for Bounds {
    fn from(r: Rect) -> Self {
        let (x0, y0) = (f64::from(r.x), f64::from(r.y));
        Self {
            x0,
            y0,
            x1: x0 + f64::from(r.width),
            y1: y0 + f64::from(r.height),
        }
    }
}

impl Bounds {
    /// Its area.
    pub fn area(&self) -> f64 {
        (self.x1 - self.x0) * (self.y1 - self.y0)
    }

    /// Cut by `o` on the given axes; `None` when they do not even touch.
    fn cut(self, o: Self, x: bool, y: bool) -> Option<Self> {
        let mut r = self;
        if x {
            r.x0 = r.x0.max(o.x0);
            r.x1 = r.x1.min(o.x1);
        }
        if y {
            r.y0 = r.y0.max(o.y0);
            r.y1 = r.y1.min(o.y1);
        }
        (r.x1 >= r.x0 && r.y1 >= r.y0).then_some(r)
    }
}

/// How a target lies in an observer's root.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Intersection {
    /// The target's box.
    pub target: Bounds,
    /// What of it the root shows; `None` when they do not touch.
    pub visible: Option<Bounds>,
}

impl Layout {
    /// An observer's root rectangle grown by its `rootMargin`: the viewport, or an element's
    /// box (its padding box when it clips its content). `None` for a root that has no box.
    pub fn root_bounds(&self, root: Option<NodeId>, margin: &Margin) -> Option<Bounds> {
        let bounds = match root {
            None => Bounds {
                x0: 0.0,
                y0: 0.0,
                x1: f64::from(self.viewport.width),
                y1: f64::from(self.viewport.height),
            },
            Some(id) => {
                if self.css_visibility(id) == Visibility::NotRendered {
                    return None;
                }
                let n = &self.tree[self.bx(id)?];
                let clips = self.clip_of(n).is_some_and(|c| c.cuts_x() || c.cuts_y());
                if clips {
                    self.padding_bounds(id, n)?
                } else {
                    self.client_rect(id)?.into()
                }
            }
        };
        Some(margin.grow(bounds))
    }

    fn padding_bounds(&self, id: NodeId, n: &Node) -> Option<Bounds> {
        let b = Bounds::from(self.client_rect(id)?);
        let border = n.unrounded_layout().border;
        Some(Bounds {
            x0: b.x0 + f64::from(border.left),
            y0: b.y0 + f64::from(border.top),
            x1: b.x1 - f64::from(border.right),
            y1: b.y1 - f64::from(border.bottom),
        })
    }

    /// A target against a root (`bounds`: its [`Self::root_bounds`]): the target's box, cut by
    /// every box that clips or scrolls on its chain of containing blocks and then by the root.
    /// `scroll` grows the scrolling boxes. `None` when the target has no box or is not inside
    /// the root.
    pub fn intersection(
        &self,
        root: Option<NodeId>,
        bounds: Bounds,
        scroll: &Margin,
        target: NodeId,
    ) -> Option<Intersection> {
        if self.css_visibility(target) == Visibility::NotRendered {
            return None;
        }
        let target_box = Bounds::from(self.client_rect(target)?);
        self.cut(root, bounds, scroll, target, target_box)
    }

    /// [`Self::intersection`] with the box of the target.
    pub(crate) fn cut(
        &self,
        root: Option<NodeId>,
        bounds: Bounds,
        scroll: &Margin,
        target: NodeId,
        target_box: Bounds,
    ) -> Option<Intersection> {
        let root = match root {
            Some(r) => Some(self.bx(r)?),
            None => None,
        };
        let mut visible = Some(target_box);
        let mut inside = root.is_none();
        let mut at = if self.is_shape(target) {
            self.svg_box_of(target)
        } else {
            boxes::containing_block(&self.tree[self.bx(self.on_image(target))?])
        };
        while let Some(b) = at {
            if root == Some(b) {
                inside = true;
                break;
            }
            let n = &self.tree[b];
            if let Some(v) = visible
                && let Some(clip) = self.clip_of(n)
            {
                visible = if clip.all {
                    None
                } else {
                    match n.dom.and_then(|id| self.padding_bounds(id, n)) {
                        Some(p) => {
                            let p = if clip.scrolls { scroll.grow(p) } else { p };
                            v.cut(p, clip.cuts_x(), clip.cuts_y())
                        }
                        None => visible,
                    }
                };
            }
            at = boxes::containing_block(n);
        }
        inside.then(|| Intersection {
            target: target_box,
            visible: visible.and_then(|v| v.cut(bounds, true, true)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn margins_are_lengths_and_percentages() {
        for (text, out) in [
            ("", "0px 0px 0px 0px"),
            (" ", "0px 0px 0px 0px"),
            ("10px", "10px 10px 10px 10px"),
            ("10% 20px", "10% 20px 10% 20px"),
            ("-1px 2PX +3.5px", "-1px 2px 3.5px 2px"),
            ("1in 1pc 3pt .5px", "96px 16px 4px 0.5px"),
        ] {
            let m = Margin::parse(text).map(|m| m.to_string());
            assert_eq!(m.as_deref(), Some(out), "{text:?}");
        }
        for text in [
            "1",
            "0",
            "2em",
            "auto",
            "calc(1px + 2px)",
            "1px !important",
            "1px,1px",
            "px",
            "%",
            "1px 1px 1px 1px 1px",
            "infpx",
            "nan%",
            "1e999px",
            "1.px",
            "ünpx",
        ] {
            assert_eq!(Margin::parse(text), None, "{text:?}");
        }
    }
}
