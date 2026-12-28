//! Strings of a page that are no Unicode: JavaScript lets a string hold half a surrogate pair,
//! and pages keep such strings (compressed data in `localStorage`). The store and its file hold
//! UTF-8, so a half is written as two characters, the first of which no text uses.

/// A code point that is never a character (Unicode §23.7).
const MARK: char = '\u{FDD0}';
/// Where the 2,048 halves are, in the area for private use.
const HALVES: u32 = 0xE000;

/// Writes any string as UTF-8.
pub(crate) fn encode(units: &[u16]) -> String {
    let mut out = String::with_capacity(units.len());
    for c in char::decode_utf16(units.iter().copied()) {
        match c {
            Ok(MARK) => out.extend([MARK, MARK]),
            Ok(c) => out.push(c),
            Err(half) => {
                let at = HALVES + (u32::from(half.unpaired_surrogate()) - 0xD800);
                out.push(MARK);
                out.extend(char::from_u32(at));
            }
        }
    }
    out
}

/// Reads what [`encode`] wrote; `None` when the text stands for itself.
pub(crate) fn decode(text: &str) -> Option<Vec<u16>> {
    if !text.contains(MARK) {
        return None;
    }
    let mut out = Vec::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        let c = match (c, c == MARK) {
            (_, true) => match chars.next() {
                Some(n) if (HALVES..HALVES + 0x800).contains(&u32::from(n)) => {
                    out.push(u16::try_from(u32::from(n) - HALVES + 0xD800).unwrap_or(0xFFFD));
                    continue;
                }
                Some(n) => n,
                None => MARK,
            },
            (c, false) => c,
        };
        out.extend_from_slice(c.encode_utf16(&mut [0; 2]));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_string_comes_back() {
        for units in [
            vec![0xD800, 0x78],
            vec![0xDFFF],
            vec![0xDC00, 0xD83D, 0xDE00, 0xD83D],
            vec![0xFDD0, 0xE001, 0xFDD0, 0xD800],
            vec![0xE001],
        ] {
            let text = encode(&units);
            let back = decode(&text).unwrap_or_else(|| text.encode_utf16().collect());
            assert_eq!(back, units, "{text:?}");
        }
        assert_eq!(encode(&[0x61, 0xE9]), "aé");
        assert_eq!(decode("aé"), None);
    }
}
