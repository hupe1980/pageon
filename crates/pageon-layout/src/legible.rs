//! Whether text stands out from what is painted behind it. White words on white are as hidden
//! as transparent ones, while white words on a photo are what a person reads: a colour is
//! compared only with a backdrop that is known.

use pageon_dom::NodeId;
use style::color::{AbsoluteColor, ColorSpace};
use style::properties::ComputedValues;

use crate::boxes::containing_block;
use crate::boxes::paint::hit::{Painters, painted};
use crate::boxes::tree::{BoxId, Special};
use crate::{Layout, Rect};

/// Below this contrast nobody sees that there is text. White on `#f5f5f5` has 1.09, on `#eee`
/// 1.16; a light grey `#ddd` on white has 1.36.
const LOST: f32 = 1.2;
/// Contrast from which the exact backdrop is not looked for.
const CLEAR: f32 = 1.5;
/// Below this font size (px) nobody reads a text.
const TINY: f32 = 4.0;
/// Up to this opacity a box is not painted.
const UNSEEN: f32 = 0.01;
/// Most lines of one element that are looked at; the first ones speak for the rest.
const MOST_LINES: usize = 64;

/// What was found out about the texts of a layout, for one position of the viewport.
#[derive(Default)]
pub(crate) struct Contrasts {
    scroll: (f32, f32),
    painters: Option<std::rc::Rc<Painters>>,
    known: foldhash::HashMap<NodeId, Option<f32>>,
}

/// What lies behind a point.
enum Behind {
    Color([f32; 3]),
    /// A picture, a gradient, a half-transparent colour or a page around the frame.
    Unknown,
}

impl Layout {
    /// Tells the layout that its document lies in a frame: where it paints nothing, the page
    /// around it shows.
    pub fn set_framed(&self) {
        self.framed.set(true);
    }

    /// Whether no one sees text directly in this element: painted in no colour and not over a
    /// drawing that may show it ([`Self::text_drawn`]), in the colour of what lies behind it, or
    /// in letters too small to read.
    pub fn text_unpainted(&self, id: NodeId) -> bool {
        if self.text_clear(id) {
            return !self.text_drawn(id);
        }
        self.text_tiny(id) || self.text_contrast(id).is_some_and(|c| c < LOST)
    }

    /// Whether text directly in this element is too small for a person to read.
    pub fn text_tiny(&self, id: NodeId) -> bool {
        self.bx(id)
            .and_then(|b| self.tree[b].primary_styles())
            .is_some_and(|s| s.slow_clone_font_size().used_size().px() < TINY)
    }

    /// The WCAG 2 contrast ratio of the text directly in this element with what is painted
    /// behind it, if it is below 1.5 and the backdrop is certain: `None` for text that stands
    /// out, or lies over a picture or a gradient.
    pub fn text_contrast(&self, id: NodeId) -> Option<f32> {
        let b = self.bx(id)?;
        let s = self.tree[b].primary_styles()?;
        let text = s.get_inherited_text();
        if !text.text_shadow.0.is_empty() {
            return None;
        }
        let color = text
            ._webkit_text_fill_color
            .resolve_to_absolute(&text.color);
        let scroll = self.viewport_scroll();
        {
            let mut all = self.contrasts.borrow_mut();
            if all.scroll != scroll {
                *all = Contrasts {
                    scroll,
                    painters: all.painters.take(),
                    ..Contrasts::default()
                };
            }
            if let Some(known) = all.known.get(&id) {
                return *known;
            }
        }
        let found = self.low_contrast(id, b, color);
        self.contrasts.borrow_mut().known.insert(id, found);
        found
    }

    fn low_contrast(&self, id: NodeId, b: BoxId, color: AbsoluteColor) -> Option<f32> {
        // Most text differs from the nearest background around it, which costs no geometry.
        let (on, alpha) = self.around(b)?;
        let quick = contrast(color, alpha, on);
        if quick >= CLEAR && !self.moved_away(id, b) {
            return None;
        }
        if !self.boxes {
            return (quick < CLEAR).then_some(quick);
        }
        let mut lines = Vec::new();
        self.lines_in(id, &mut lines);
        lines.truncate(MOST_LINES);
        if lines.is_empty() {
            return None;
        }
        let mut worst: f32 = 1.0;
        for l in &lines {
            for x in points(l) {
                let c = match self.behind(b, (x, l.y + l.height / 2.0)) {
                    Some((Behind::Color(on), alpha)) => contrast(color, alpha, on),
                    Some((Behind::Unknown, _)) => return None,
                    // Too much to look at: the background around the text decides.
                    None => quick,
                };
                if c >= CLEAR {
                    return None;
                }
                worst = worst.max(c);
            }
        }
        Some(worst)
    }

    /// The colour of the nearest background around a box, and what the opacities in front of
    /// it leave of the text. `None` where styles do not tell the colours.
    fn around(&self, b: BoxId) -> Option<([f32; 3], f32)> {
        let ground = self.ground(b);
        let alpha = self.faded(b, ground)?;
        match ground.and_then(|g| own_background(self.tree[g].primary_styles()?)) {
            Some(Behind::Color(on)) => Some((on, alpha)),
            Some(Behind::Unknown) => None,
            None => (!self.framed.get()).then_some(([1.0; 3], alpha)),
        }
    }

    /// The nearest box around `b`, or itself, that paints a background.
    fn ground(&self, b: BoxId) -> Option<BoxId> {
        std::iter::successors(Some(b), |&c| self.tree[c].parent).find(|&c| {
            self.tree[c]
                .primary_styles()
                .is_some_and(|s| own_background(s).is_some())
        })
    }

    /// What the opacities of a box and the ones around it, up to `until`, leave of its text.
    /// `None` where a filter or a picture changes the colours on the way. A box that is not
    /// painted at all says nothing about colours: [`Self::visibility`] knows it, and a page that
    /// waits for a script to fade it in is read as it will look.
    fn faded(&self, b: BoxId, until: Option<BoxId>) -> Option<f32> {
        use style::computed_values::mix_blend_mode::T as Blend;
        let mut alpha = 1.0;
        for c in std::iter::successors(Some(b), |&c| self.tree[c].parent) {
            let n = &self.tree[c];
            let Some(s) = n.primary_styles() else {
                continue;
            };
            let effects = s.get_effects();
            // An SVG paints its text with `fill`.
            if !matches!(n.special, Special::None)
                || !effects.filter.0.is_empty()
                || effects.mix_blend_mode != Blend::Normal
            {
                return None;
            }
            if until == Some(c) {
                break;
            }
            if effects.opacity > UNSEEN {
                alpha *= effects.opacity;
            }
        }
        Some(alpha)
    }

    /// Whether the text may lie elsewhere than on the backgrounds around it.
    fn moved_away(&self, id: NodeId, b: BoxId) -> bool {
        if !self.boxes {
            return false;
        }
        let Some(ground) = self.ground(b).filter(|&g| g != b) else {
            return false;
        };
        let on = self.tree[ground].dom.and_then(|d| self.box_of(d));
        let (Some(on), Some(r)) = (on, self.box_of(id)) else {
            return false;
        };
        r.width > 0.0 && on.intersect(&r).is_none()
    }

    /// What is painted at a document point behind the text of box `b`, and what the opacities
    /// in front of it leave of the text. `None` once too many boxes were looked at.
    fn behind(&self, b: BoxId, (x, y): (f32, f32)) -> Option<(Behind, f32)> {
        let tree = self.paint_tree();
        let painters = std::rc::Rc::clone(
            self.contrasts
                .borrow_mut()
                .painters
                .get_or_insert_with(|| std::rc::Rc::new(Painters::of(tree))),
        );
        let at = |x, y| painted(tree, x, y, self.viewport_scroll(), b, &painters);
        let mut found = at(x, y);
        // Text scrolled out of a box comes to lie on what is behind that box.
        if let Some((cut, r)) = self.cut_by(b, (x, y)) {
            let inside = |f: Option<BoxId>| {
                std::iter::successors(f, |&c| self.tree[c].parent).any(|c| c == cut)
            };
            if !inside(found) {
                let near = |v: f32, from: f32, size: f32| {
                    let edge = (size / 2.0).min(1.0);
                    v.clamp(from + edge, from + size - edge)
                };
                found = at(near(x, r.x, r.width), near(y, r.y, r.height));
                if inside(found) {
                    found = self.ground(cut);
                }
            }
        }
        if painters.spent() {
            return None;
        }
        let Some(alpha) = self.faded(b, found) else {
            return Some((Behind::Unknown, 1.0));
        };
        let on = match found {
            Some(p) if !matches!(tree[p].special, Special::None) => Behind::Unknown,
            Some(p) if matches!(&*tree[p].tag, "canvas" | "video") => Behind::Unknown,
            Some(p) => tree[p]
                .primary_styles()
                .and_then(|s| own_background(s))
                .unwrap_or(Behind::Unknown),
            None => self.canvas_color(b),
        };
        Some((on, alpha))
    }

    /// The innermost box around `b` that does not show the document point because its content
    /// is cut there, and where that box is.
    fn cut_by(&self, b: BoxId, (x, y): (f32, f32)) -> Option<(BoxId, Rect)> {
        let clippers = self.clippers();
        std::iter::successors(containing_block(&self.tree[b]), |&c| {
            containing_block(&self.tree[c])
        })
        .find_map(|c| {
            let clip = clippers.get(&c)?;
            let r = self.box_of(self.tree[c].dom?)?;
            let cut = clip.cuts_x() && !(r.x..=r.x + r.width).contains(&x)
                || clip.cuts_y() && !(r.y..=r.y + r.height).contains(&y);
            cut.then_some((c, r))
        })
    }

    /// What shows where no box paints: the background of the root element or the body, which
    /// covers the canvas, else white.
    fn canvas_color(&self, b: BoxId) -> Behind {
        let mut up: Vec<BoxId> = std::iter::successors(Some(b), |&c| self.tree[c].parent)
            .filter(|&c| matches!(&*self.tree[c].tag, "html" | "body"))
            .collect();
        up.reverse();
        up.into_iter()
            .find_map(|c| own_background(self.tree[c].primary_styles()?))
            .unwrap_or(if self.framed.get() {
                Behind::Unknown
            } else {
                Behind::Color([1.0; 3])
            })
    }
}

/// Three points of a line: text that is partly on something else is not lost.
fn points(l: &Rect) -> [f32; 3] {
    let edge = (l.width / 4.0).min(2.0);
    [l.x + edge, l.x + l.width / 2.0, l.x + l.width - edge]
}

/// What a box paints as its background. `None`: nothing.
fn own_background(s: &ComputedValues) -> Option<Behind> {
    use style::computed_values::background_clip::single_value::T as Clip;
    use style::values::generics::image::GenericImage;
    let back = s.get_background();
    let color = back
        .background_color
        .resolve_to_absolute(&s.get_inherited_text().color);
    let picture = |i| !matches!(i, &GenericImage::None);
    let to_text = |c: &Clip| matches!(c, Clip::Text | Clip::BorderAreaText);
    if back.background_image.0.iter().any(picture) {
        return Some(Behind::Unknown);
    }
    if color.alpha <= 0.01 {
        return None;
    }
    if color.alpha < 0.99 || back.background_clip.0.iter().any(to_text) {
        return Some(Behind::Unknown);
    }
    let [r, g, b, _] = srgb(color);
    Some(Behind::Color([r, g, b]))
}

fn srgb(c: AbsoluteColor) -> [f32; 4] {
    c.to_color_space(ColorSpace::Srgb)
        .raw_components()
        .map(|v| v.clamp(0.0, 1.0))
}

/// The WCAG 2 contrast ratio of a colour, thinned by `alpha`, with an opaque backdrop.
fn contrast(color: AbsoluteColor, alpha: f32, on: [f32; 3]) -> f32 {
    let [r, g, b, a] = srgb(color);
    let a = a * alpha;
    let seen = [
        r * a + on[0] * (1.0 - a),
        g * a + on[1] * (1.0 - a),
        b * a + on[2] * (1.0 - a),
    ];
    let (x, y) = (luminance(seen), luminance(on));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

fn luminance(c: [f32; 3]) -> f32 {
    let [r, g, b] = c.map(|v| {
        if v <= 0.039_28 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contrast_is_that_of_wcag() {
        let grey = |v: f32| {
            AbsoluteColor::srgb_legacy((v * 255.0) as u8, (v * 255.0) as u8, (v * 255.0) as u8, 1.0)
        };
        assert!((contrast(grey(0.0), 1.0, [1.0; 3]) - 21.0).abs() < 0.01);
        assert!((contrast(grey(0.0), 0.0, [1.0; 3]) - 1.0).abs() < 0.01);
        let on = |v: f32| contrast(grey(1.0), 1.0, [v / 255.0; 3]);
        assert!(on(245.0) < LOST && on(238.0) < LOST, "{}", on(238.0));
        assert!(on(221.0) > LOST && on(170.0) > CLEAR);
    }
}
