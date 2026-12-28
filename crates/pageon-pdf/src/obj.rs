//! Small helpers over lopdf objects: references followed, numbers and names read leniently.

use lopdf::{Dictionary, Document, Object};

/// `o` with references followed (lopdf bounds the chain).
pub(crate) fn resolve<'a>(doc: &'a Document, o: &'a Object) -> &'a Object {
    doc.dereference(o).map_or(&Object::Null, |(_, o)| o)
}

/// `d[key]`, references followed.
pub(crate) fn get<'a>(doc: &'a Document, d: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
    d.get(key).ok().map(|o| resolve(doc, o))
}

/// A number, integer or real.
pub(crate) fn num(o: &Object) -> Option<f64> {
    match *o {
        Object::Integer(i) => Some(i as f64),
        Object::Real(r) if r.is_finite() => Some(r),
        _ => None,
    }
}

/// `d[key]` as a number.
pub(crate) fn get_num(doc: &Document, d: &Dictionary, key: &[u8]) -> Option<f64> {
    get(doc, d, key).and_then(num)
}

/// A name's bytes.
pub(crate) fn name(o: &Object) -> Option<&[u8]> {
    match o {
        Object::Name(n) => Some(n),
        _ => None,
    }
}

/// A dictionary, or a stream's dictionary.
pub(crate) fn dict<'a>(doc: &'a Document, o: &'a Object) -> Option<&'a Dictionary> {
    match resolve(doc, o) {
        Object::Dictionary(d) => Some(d),
        Object::Stream(s) => Some(&s.dict),
        _ => None,
    }
}

/// `d[key]` as a dictionary.
pub(crate) fn get_dict<'a>(
    doc: &'a Document,
    d: &'a Dictionary,
    key: &[u8],
) -> Option<&'a Dictionary> {
    d.get(key).ok().and_then(|o| dict(doc, o))
}

/// `d[key]` as an array.
pub(crate) fn get_array<'a>(
    doc: &'a Document,
    d: &'a Dictionary,
    key: &[u8],
) -> Option<&'a [Object]> {
    match get(doc, d, key)? {
        Object::Array(a) => Some(a),
        _ => None,
    }
}

/// A stream's decoded bytes, at most `limit` of them.
pub(crate) fn stream_bytes(doc: &Document, o: &Object, limit: usize) -> Option<Vec<u8>> {
    match resolve(doc, o) {
        Object::Stream(s) => {
            if s.dict.get(b"Filter").is_ok() {
                s.decompressed_content_with_limit(limit).ok()
            } else {
                (s.content.len() <= limit).then(|| s.content.clone())
            }
        }
        _ => None,
    }
}

/// The most a stream that failed to decode can have cost: Deflate makes at most 1,032 bytes
/// from one.
pub(crate) fn wasted(doc: &Document, o: &Object, limit: usize) -> usize {
    match resolve(doc, o) {
        Object::Stream(s) => s.content.len().saturating_mul(1032).min(limit),
        _ => 0,
    }
}

/// A rectangle `[x0 y0 x1 y1]`, normalised so `x0 <= x1` and `y0 <= y1`.
pub(crate) fn rect(doc: &Document, o: &Object) -> Option<[f64; 4]> {
    let Object::Array(a) = resolve(doc, o) else {
        return None;
    };
    let v: Vec<f64> = a.iter().filter_map(|o| num(resolve(doc, o))).collect();
    (v.len() == 4).then(|| {
        [
            v[0].min(v[2]),
            v[1].min(v[3]),
            v[0].max(v[2]),
            v[1].max(v[3]),
        ]
    })
}

/// A text string (PDFDocEncoding, UTF-16BE or UTF-8 with their byte order marks).
pub(crate) fn text(o: &Object) -> Option<String> {
    let Object::String(bytes, _) = o else {
        return None;
    };
    let t = if let Some(b) = bytes.strip_prefix(&[0xfe, 0xff]) {
        let units: Vec<u16> = b
            .chunks(2)
            .map(|c| u16::from_be_bytes([c[0], c.get(1).copied().unwrap_or(0)]))
            .collect();
        String::from_utf16_lossy(&units)
    } else if let Some(b) = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]) {
        String::from_utf8_lossy(b).into_owned()
    } else {
        bytes.iter().map(|&b| pdf_doc_char(b)).collect()
    };
    Some(t.replace('\0', ""))
}

/// PDFDocEncoding: Latin-1 except 0x18–0x1F and 0x80–0x9F.
fn pdf_doc_char(b: u8) -> char {
    const HIGH: [char; 32] = [
        '•', '†', '‡', '…', '—', '–', 'ƒ', '⁄', '‹', '›', '−', '‰', '„', '“', '”', '‘', '’', '‚',
        '™', 'ﬁ', 'ﬂ', 'Ł', 'Œ', 'Š', 'Ÿ', 'Ž', 'ı', 'ł', 'œ', 'š', 'ž', '\u{FFFD}',
    ];
    const LOW: [char; 8] = ['˘', 'ˇ', 'ˆ', '˙', '˝', '˛', '˚', '˜'];
    match b {
        0x18..=0x1f => LOW[usize::from(b - 0x18)],
        0x80..=0x9f => HIGH[usize::from(b - 0x80)],
        _ => char::from(b),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_strings_decode() {
        let s = |b: &[u8]| text(&Object::String(b.to_vec(), lopdf::StringFormat::Literal));
        assert_eq!(s(b"\xfe\xff\x00H\x00i").as_deref(), Some("Hi"));
        assert_eq!(s(b"Caf\xe9 \x8dq\x8e \x93").as_deref(), Some("Café “q” ﬁ"));
        assert_eq!(
            s(b"\xef\xbb\xbfgr\xc3\xbc\xc3\x9f").as_deref(),
            Some("grüß")
        );
    }
}
