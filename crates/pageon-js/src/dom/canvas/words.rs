//! What a page wrote on a canvas: a log of words and of what was laid over them, gone through
//! when somebody looks. Drawing only adds to it.

use kurbo::{Affine, Rect};

/// Most entries of a log. What is covered goes first, then the oldest words.
const MAX_ENTRIES: usize = 8192;
/// Most bytes of a text that are kept.
const MAX_TEXT: usize = 1024;
/// A cover with a side shorter than this hides no word.
const MIN_COVER: f64 = 4.0;

/// A text on a canvas, where it is.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Word {
    pub(crate) text: String,
    /// Its line box, in pixels of the canvas.
    pub(crate) at: Rect,
    /// It does not run from left to right, as the title of an axis.
    pub(crate) turned: bool,
}

#[derive(Debug)]
enum Entry {
    Word(Word),
    Cover(Rect),
}

/// The log of a canvas.
#[derive(Debug, Default)]
pub(super) struct Words(Vec<Entry>);

impl Words {
    /// A text was drawn in `line`, its box before `t` is applied.
    pub(super) fn add(&mut self, text: &str, line: Rect, t: Affine, size: (u32, u32)) {
        let at = t.transform_rect_bbox(line);
        let whole = Rect::new(0.0, 0.0, f64::from(size.0), f64::from(size.1));
        if text.trim().is_empty() || !at.is_finite() || at.intersect(whole).is_zero_area() {
            return;
        }
        let [a, b, ..] = t.as_coeffs();
        self.push(Entry::Word(Word {
            text: text[..text.floor_char_boundary(MAX_TEXT)].to_string(),
            at,
            turned: b.abs() > a.abs() * 0.1 || a < 0.0,
        }));
    }

    /// A part was cleared or painted over.
    pub(super) fn cover(&mut self, r: Rect, size: (u32, u32)) {
        if self.0.is_empty() || r.width().min(r.height()) < MIN_COVER {
            return;
        }
        if r.contains_rect(Rect::new(0.0, 0.0, f64::from(size.0), f64::from(size.1))) {
            self.0.clear();
        } else {
            self.push(Entry::Cover(r));
        }
    }

    /// The words of `part` come along where `t` puts them.
    pub(super) fn bring(&mut self, words: Vec<Word>, part: Rect, t: Affine, size: (u32, u32)) {
        for w in words.iter().filter(|w| part.contains(w.at.center())) {
            self.add(&w.text, w.at, t, size);
            if let Some(Entry::Word(new)) = self.0.last_mut() {
                new.turned |= w.turned;
            }
        }
    }

    fn push(&mut self, e: Entry) {
        if self.0.len() >= MAX_ENTRIES {
            let mut left = self.now();
            left.drain(..left.len().saturating_sub(MAX_ENTRIES / 2));
            self.0 = left.into_iter().map(Entry::Word).collect();
        }
        self.0.push(e);
    }

    /// The words that nothing was laid over since, in the order they were drawn. One drawn
    /// twice at a place, as with an outline, is there once.
    pub(super) fn now(&self) -> Vec<Word> {
        let mut covers: Vec<Rect> = Vec::new();
        let mut seen = foldhash::HashSet::default();
        let mut out = Vec::new();
        for e in self.0.iter().rev() {
            match e {
                Entry::Cover(r) => covers.push(*r),
                Entry::Word(w) => {
                    let (x, y) = (w.at.width() * 0.2, w.at.height() * 0.2);
                    let core = w.at.inset((-x, -y));
                    let place = (w.at.x0.round() as i64, w.at.y0.round() as i64);
                    if !covers.iter().any(|c| c.contains_rect(core))
                        && seen.insert((w.text.as_str(), place))
                    {
                        out.push(w.clone());
                    }
                }
            }
        }
        out.reverse();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (u32, u32) = (200, 100);

    fn at(x: f64, y: f64) -> Rect {
        Rect::new(x, y, x + 40.0, y + 10.0)
    }

    fn texts(w: &Words) -> Vec<String> {
        w.now().into_iter().map(|w| w.text).collect()
    }

    #[test]
    fn a_cover_takes_what_lies_below_it() {
        let mut w = Words::default();
        w.add("a", at(0.0, 0.0), Affine::IDENTITY, SIZE);
        w.add("b", at(0.0, 50.0), Affine::IDENTITY, SIZE);
        w.add("off", at(0.0, 200.0), Affine::IDENTITY, SIZE);
        w.cover(Rect::new(0.0, 0.0, 200.0, 2.0), SIZE);
        w.cover(Rect::new(0.0, 40.0, 200.0, 100.0), SIZE);
        w.add("c", at(0.0, 50.0), Affine::IDENTITY, SIZE);
        w.add("c", at(0.0, 50.0), Affine::IDENTITY, SIZE);
        assert_eq!(texts(&w), ["a", "c"]);
        // Another canvas takes a part of it along, twice as large.
        let mut other = Words::default();
        other.bring(w.now(), at(0.0, 50.0), Affine::scale(2.0), (400, 200));
        assert_eq!(other.now()[0].at, Rect::new(0.0, 100.0, 80.0, 120.0));
        w.cover(Rect::new(0.0, 0.0, 200.0, 100.0), SIZE);
        assert!(w.0.is_empty());
    }

    #[test]
    fn the_log_is_bounded() {
        let mut w = Words::default();
        for i in 0..3 * MAX_ENTRIES {
            let n = i % 20;
            w.cover(at(0.0, n as f64 * 5.0), SIZE);
            w.add(
                &i.to_string(),
                at(0.0, n as f64 * 5.0),
                Affine::IDENTITY,
                SIZE,
            );
            assert!(w.0.len() <= MAX_ENTRIES);
        }
        assert!(texts(&w).contains(&(3 * MAX_ENTRIES - 1).to_string()));
        for i in 0..2 * MAX_ENTRIES {
            w.add(&i.to_string(), at(0.0, 0.0), Affine::IDENTITY, SIZE);
        }
        assert!(w.0.len() <= MAX_ENTRIES);
        // A page that draws each frame keeps one of them.
        w.cover(Rect::new(0.0, 0.0, 200.0, 100.0), SIZE);
        w.add(&"ä".repeat(MAX_TEXT), at(0.0, 0.0), Affine::IDENTITY, SIZE);
        assert_eq!(w.0.len(), 1);
        assert_eq!(texts(&w)[0].len(), MAX_TEXT);
    }
}
