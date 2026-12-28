//! ToUnicode CMaps: how a font's codes split and what text each code stands for.

use std::collections::HashMap;

/// Mappings kept from one CMap; a crafted CMap cannot make more.
const MAX_ENTRIES: usize = 1 << 17;

/// Code space ranges kept: real CMaps have a handful, and each glyph looks through them.
const MAX_SPACE: usize = 256;

/// A parsed ToUnicode CMap.
#[derive(Debug, Default)]
pub(crate) struct CMap {
    /// Code space ranges: low and high bytes of equal length.
    space: Vec<(Vec<u8>, Vec<u8>)>,
    single: HashMap<(u32, u8), String>,
    /// `(low, high, length, first target)`, by length and low: the last UTF-16 unit counts up.
    ranges: Vec<(u32, u32, u8, Vec<u16>)>,
}

#[derive(Debug, PartialEq)]
enum Tok<'a> {
    Hex(Vec<u8>),
    Word(&'a [u8]),
    Open,
    Close,
}

fn tokens(src: &[u8]) -> Vec<Tok<'_>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < src.len() {
        match src[i] {
            b'%' => {
                while i < src.len() && src[i] != b'\n' && src[i] != b'\r' {
                    i += 1;
                }
            }
            b'<' if src.get(i + 1) == Some(&b'<') => i += 2,
            b'>' if src.get(i + 1) == Some(&b'>') => i += 2,
            b'<' => {
                let start = i + 1;
                let end = src[start..]
                    .iter()
                    .position(|&b| b == b'>')
                    .map_or(src.len(), |p| start + p);
                let digits: Vec<u8> = src[start..end]
                    .iter()
                    .filter_map(|&b| (b as char).to_digit(16).map(|d| d as u8))
                    .collect();
                let bytes = digits
                    .chunks(2)
                    .map(|c| (c[0] << 4) | c.get(1).copied().unwrap_or(0))
                    .collect();
                out.push(Tok::Hex(bytes));
                i = end + 1;
            }
            b'[' => {
                out.push(Tok::Open);
                i += 1;
            }
            b']' => {
                out.push(Tok::Close);
                i += 1;
            }
            b'(' => {
                // Literal strings appear only in headers (registry names): skip them.
                let mut depth = 0;
                while i < src.len() {
                    match src[i] {
                        b'\\' => i += 1,
                        b'(' => depth += 1,
                        b')' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    i += 1;
                }
                i += 1;
            }
            b if b.is_ascii_whitespace() => i += 1,
            _ => {
                let start = i;
                while i < src.len()
                    && !src[i].is_ascii_whitespace()
                    && !matches!(src[i], b'<' | b'>' | b'[' | b']' | b'(' | b'%')
                {
                    i += 1;
                }
                if i == start {
                    i += 1;
                } else {
                    out.push(Tok::Word(&src[start..i]));
                }
            }
        }
    }
    out
}

fn code(bytes: &[u8]) -> u32 {
    bytes
        .iter()
        .take(4)
        .fold(0, |a, &b| (a << 8) | u32::from(b))
}

fn utf16(bytes: &[u8]) -> Vec<u16> {
    bytes
        .chunks(2)
        .map(|c| u16::from_be_bytes([c[0], c.get(1).copied().unwrap_or(0)]))
        .collect()
}

impl CMap {
    /// Parses a ToUnicode CMap; whatever is malformed is skipped.
    pub(crate) fn parse(src: &[u8]) -> CMap {
        let toks = tokens(src);
        let mut m = CMap::default();
        let mut i = 0;
        let mut entries = 0usize;
        while i < toks.len() && entries < MAX_ENTRIES {
            match &toks[i] {
                Tok::Word(b"begincodespacerange") => {
                    i += 1;
                    while let (Some(Tok::Hex(lo)), Some(Tok::Hex(hi))) =
                        (toks.get(i), toks.get(i + 1))
                    {
                        if m.space.len() < MAX_SPACE
                            && lo.len() == hi.len()
                            && (1..=4).contains(&lo.len())
                        {
                            m.space.push((lo.clone(), hi.clone()));
                        }
                        i += 2;
                    }
                }
                Tok::Word(b"beginbfchar") => {
                    i += 1;
                    while let (Some(Tok::Hex(src)), Some(Tok::Hex(dst))) =
                        (toks.get(i), toks.get(i + 1))
                    {
                        if (1..=4).contains(&src.len()) {
                            let text = String::from_utf16_lossy(&utf16(dst));
                            m.single.insert((code(src), src.len() as u8), text);
                            entries += 1;
                        }
                        i += 2;
                    }
                }
                Tok::Word(b"beginbfrange") => {
                    i += 1;
                    while let (Some(Tok::Hex(lo)), Some(Tok::Hex(hi))) =
                        (toks.get(i), toks.get(i + 1))
                    {
                        let (lo_c, hi_c, len) = (code(lo), code(hi), lo.len() as u8);
                        i += 2;
                        match toks.get(i) {
                            Some(Tok::Hex(dst)) => {
                                if (1..=4).contains(&len) && lo_c <= hi_c && !dst.is_empty() {
                                    m.ranges.push((lo_c, hi_c, len, utf16(dst)));
                                    entries += 1;
                                }
                                i += 1;
                            }
                            Some(Tok::Open) => {
                                i += 1;
                                let mut c = lo_c;
                                while let Some(Tok::Hex(dst)) = toks.get(i) {
                                    if c <= hi_c && entries < MAX_ENTRIES {
                                        let text = String::from_utf16_lossy(&utf16(dst));
                                        m.single.insert((c, len), text);
                                        entries += 1;
                                    }
                                    c = c.saturating_add(1);
                                    i += 1;
                                }
                                if toks.get(i) == Some(&Tok::Close) {
                                    i += 1;
                                }
                            }
                            _ => {}
                        }
                    }
                }
                _ => i += 1,
            }
        }
        // Stable: of two ranges that start alike the first one named stays first.
        m.ranges.sort_by_key(|(lo, _, len, _)| (*len, *lo));
        m.ranges.dedup_by_key(|(lo, _, len, _)| (*len, *lo));
        m
    }

    /// Whether the CMap maps anything.
    pub(crate) fn is_empty(&self) -> bool {
        self.single.is_empty() && self.ranges.is_empty()
    }

    /// The length of the code that starts `bytes`, by the code space ranges.
    pub(crate) fn code_len(&self, bytes: &[u8]) -> Option<usize> {
        self.space
            .iter()
            .filter(|(lo, hi)| {
                bytes.len() >= lo.len()
                    && lo
                        .iter()
                        .zip(hi)
                        .zip(bytes)
                        .all(|((l, h), b)| (l..=h).contains(&b))
            })
            .map(|(lo, _)| lo.len())
            .min()
    }

    /// The text a code of `len` bytes stands for.
    pub(crate) fn get(&self, code: u32, len: u8) -> Option<String> {
        if let Some(t) = self.single.get(&(code, len)) {
            return Some(t.clone());
        }
        // The nearest ranges that start at or before the code; a sound CMap's do not overlap.
        let after = self
            .ranges
            .partition_point(|(lo, _, l, _)| (*l, *lo) <= (len, code));
        let (lo, _, _, first) = self.ranges[..after]
            .iter()
            .rev()
            .take(8)
            .find(|(_, hi, l, _)| *l == len && code <= *hi)?;
        let mut units = first.clone();
        let last = units.last_mut()?;
        *last = last.wrapping_add((code - lo) as u16);
        Some(String::from_utf16_lossy(&units))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &[u8] = b"/CIDInit /ProcSet findresource begin 12 dict begin begincmap
/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def
1 begincodespacerange <0000> <FFFF> endcodespacerange
2 beginbfchar <0003> <0020> <0011> <D835DC00> endbfchar
2 beginbfrange <0024> <0026> <0041> <0030> <0031> [<0066006C> <0078>] endbfrange
endcmap CMapName currentdict /CMap defineresource pop end end";

    #[test]
    fn chars_ranges_arrays_and_surrogates() {
        let m = CMap::parse(SAMPLE);
        assert_eq!(m.get(3, 2).as_deref(), Some(" "));
        assert_eq!(m.get(0x11, 2).as_deref(), Some("\u{1D400}"));
        assert_eq!(m.get(0x25, 2).as_deref(), Some("B"));
        assert_eq!(m.get(0x26, 2).as_deref(), Some("C"));
        assert_eq!(m.get(0x30, 2).as_deref(), Some("fl"));
        assert_eq!(m.get(0x31, 2).as_deref(), Some("x"));
        assert_eq!(m.get(0x27, 2), None);
        assert_eq!(m.code_len(&[0, 3]), Some(2));
        assert_eq!(m.code_len(&[0]), None);
    }

    #[test]
    fn mixed_code_space_splits_by_range() {
        let m = CMap::parse(
            b"2 begincodespacerange <00> <80> <8140> <9FFC> endcodespacerange
             1 beginbfchar <41> <0041> endbfchar",
        );
        assert_eq!(m.code_len(&[0x41, 0x81]), Some(1));
        assert_eq!(m.code_len(&[0x81, 0x40]), Some(2));
        assert_eq!(m.get(0x41, 1).as_deref(), Some("A"));
    }

    #[test]
    fn garbage_maps_nothing() {
        let m = CMap::parse(b"beginbfrange <FF> endbfrange [[[ <<<< begincodespacerange <0>");
        assert!(m.is_empty());
    }
}
