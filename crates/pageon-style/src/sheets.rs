//! Author style sheets: which of a new list are those of the old one.

use super::*;

/// One author sheet: what it was matched by, and its parsed chunks in cascade order (the
/// sheet, then rules appended to it later).
pub(super) struct Author {
    /// [`sheet_hash`] of its text and media.
    pub(super) hash: u64,
    /// Its text's length and [`text_hash`], and its first bytes: a later text that starts with
    /// it grew at its end.
    pub(super) len: usize,
    text: u64,
    head: [u8; 16],
    media: String,
    /// Its text ends between rules (outside any block, comment or string) and declares no
    /// namespace: rules appended to it parse alike in a sheet of their own.
    open: bool,
    pub(super) chunks: Vec<DocumentStyleSheet>,
}

impl Author {
    pub(super) fn new(hash: u64, css: &str, media: &str) -> Self {
        let mut a = Self {
            hash,
            len: 0,
            text: 0,
            head: [0; 16],
            media: media.to_string(),
            open: false,
            chunks: Vec::new(),
        };
        a.grown(hash, css);
        a
    }

    /// Takes `css` as its text now.
    pub(super) fn grown(&mut self, hash: u64, css: &str) {
        self.hash = hash;
        self.len = css.len();
        self.text = text_hash(css);
        self.head = [0; 16];
        let n = css.len().min(16);
        self.head[..n].copy_from_slice(&css.as_bytes()[..n]);
        self.open = ends_between_rules(css) && !has_at_rule(css, "@namespace");
    }

    /// `css` is this sheet's text with rules appended.
    fn grew_into(&self, css: &str, media: &str) -> bool {
        self.open
            && self.chunks.len() < 32
            && self.len < css.len()
            && media == self.media
            && css.as_bytes()[..self.len.min(16)] == self.head[..self.len.min(16)]
            && css.is_char_boundary(self.len)
            && text_hash(&css[..self.len]) == self.text
            && !["@import", "@charset", "@namespace"]
                .iter()
                .any(|r| has_at_rule(&css[self.len..], r))
    }
}

/// `css` names the at-rule `name` (ASCII case-insensitive).
pub(super) fn has_at_rule(css: &str, name: &str) -> bool {
    css.match_indices('@').any(|(i, _)| {
        css.as_bytes()
            .get(i..i + name.len())
            .is_some_and(|w| w.eq_ignore_ascii_case(name.as_bytes()))
    })
}

/// `css` ends outside any block, comment or string.
pub(super) fn ends_between_rules(css: &str) -> bool {
    let b = css.as_bytes();
    let (mut depth, mut i) = (0i64, 0);
    while i < b.len() {
        match b[i] {
            b'{' => depth += 1,
            b'}' => depth -= 1,
            b'\\' => i += 1,
            b'/' if b.get(i + 1) == Some(&b'*') => match css[i + 2..].find("*/") {
                Some(end) => i += end + 3,
                None => return false,
            },
            q @ (b'"' | b'\'') => {
                i += 1;
                while i < b.len() && b[i] != q {
                    if b[i] == b'\\' {
                        i += 1;
                    } else if b[i] == b'\n' {
                        break;
                    }
                    i += 1;
                }
                if i >= b.len() {
                    return false;
                }
            }
            _ => {}
        }
        if depth < 0 {
            return false;
        }
        i += 1;
    }
    depth == 0
}

/// The last sheets matched in order to the new ones (the most matches, a sheet that stayed
/// before one that grew): `(old, new, stayed)`. Equal sheets at both ends pair up directly, so
/// a change among hundreds of sheets compares only those around it.
pub(super) fn matched(old: &[Author], new: &[(u64, &str, &str)]) -> Vec<(usize, usize, bool)> {
    let same = |(a, s): &(&Author, &(u64, &str, &str))| a.hash == s.0;
    let head = old.iter().zip(new).take_while(same).count();
    let (rest, more) = (&old[head..], &new[head..]);
    let tail = rest
        .iter()
        .rev()
        .zip(more.iter().rev())
        .take_while(same)
        .count();
    let (n, m) = (rest.len(), more.len());
    let mut out: Vec<_> = (0..head).map(|i| (i, i, true)).collect();
    out.extend(
        matched_between(&rest[..n - tail], &more[..m - tail])
            .into_iter()
            .map(|(i, j, exact)| (head + i, head + j, exact)),
    );
    out.extend((0..tail).map(|k| (old.len() - tail + k, new.len() - tail + k, true)));
    out
}

/// [`matched`] for lists that differ at both ends, by dynamic programming.
pub(super) fn matched_between(
    old: &[Author],
    new: &[(u64, &str, &str)],
) -> Vec<(usize, usize, bool)> {
    let (n, m) = (old.len(), new.len());
    let rel = |i: usize, j: usize| -> u32 {
        let (h, css, media) = new[j];
        if old[i].hash == h {
            2
        } else if old[i].grew_into(css, media) {
            1
        } else {
            0
        }
    };
    let mut r = vec![0u32; n * m];
    for i in 0..n {
        for j in 0..m {
            r[i * m + j] = rel(i, j);
        }
    }
    // best[i][j]: the most weight matching old[i..] to new[j..].
    let mut best = vec![0u32; (n + 1) * (m + 1)];
    let at = |i: usize, j: usize| i * (m + 1) + j;
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            let w = r[i * m + j];
            let take = if w > 0 { w + best[at(i + 1, j + 1)] } else { 0 };
            best[at(i, j)] = take.max(best[at(i + 1, j)]).max(best[at(i, j + 1)]);
        }
    }
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        let w = r[i * m + j];
        if w > 0 && best[at(i, j)] == w + best[at(i + 1, j + 1)] {
            out.push((i, j, w == 2));
            i += 1;
            j += 1;
        } else if best[at(i + 1, j)] >= best[at(i, j + 1)] {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

/// The hash [`Styler::set_sheets`] compares: the text's [`text_hash`], and the media list's when
/// there is one.
pub fn sheet_hash(css: &str, media: &str) -> u64 {
    let h = text_hash(css);
    if media.trim().is_empty() {
        h
    } else {
        h ^ text_hash(media).rotate_left(17)
    }
}

#[cfg(test)]
mod sheet_matching {
    use super::*;

    /// Pairing equal ends directly loses nothing against comparing every pair: on random lists
    /// with moved, repeated, changed and grown sheets the matches weigh the same, in order.
    #[test]
    fn equal_ends_pair_as_well_as_a_full_comparison() {
        let pool: Vec<String> = (0..4)
            .flat_map(|i| [format!("a{i}{{}}"), format!("a{i}{{}}b{{}}")])
            .collect();
        let weight = |pairs: &[(usize, usize, bool)]| -> usize {
            pairs.iter().map(|p| if p.2 { 2 } else { 1 }).sum()
        };
        let mut seed = 7u64;
        let mut below = |n: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) as usize % n
        };
        for _ in 0..3000 {
            let old: Vec<usize> = (0..below(7)).map(|_| below(pool.len())).collect();
            let mut new = old.clone();
            for _ in 0..below(4) {
                let at = below(new.len() + 1);
                match below(3) {
                    0 if at < new.len() => drop(new.remove(at)),
                    1 if at < new.len() => new[at] = below(pool.len()),
                    _ => new.insert(at, below(pool.len())),
                }
            }
            let old: Vec<Author> = old
                .iter()
                .map(|&i| Author::new(sheet_hash(&pool[i], ""), &pool[i], ""))
                .collect();
            let new: Vec<(u64, &str, &str)> = new
                .iter()
                .map(|&i| (sheet_hash(&pool[i], ""), pool[i].as_str(), ""))
                .collect();
            let pairs = matched(&old, &new);
            assert_eq!(weight(&pairs), weight(&matched_between(&old, &new)));
            assert!(pairs.windows(2).all(|w| w[0].0 < w[1].0 && w[0].1 < w[1].1));
        }
    }
}
