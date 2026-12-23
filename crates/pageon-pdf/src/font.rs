//! Fonts: how a string's bytes split into codes, the text each code stands for, its width.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use lopdf::{Dictionary, Document, Object};

use crate::cmap::CMap;
use crate::data;
use crate::obj::{dict, get, get_array, get_dict, get_num, name, num, resolve, stream_bytes};

/// Embedded font programs and CMap streams are read up to this size.
const MAX_FONT_BYTES: usize = 16 << 20;

/// A font as the content stream uses it.
#[derive(Debug)]
pub(crate) struct Font {
    /// Type0: codes are CIDs, widths come from `/W`.
    composite: bool,
    to_unicode: Option<CMap>,
    /// An embedded encoding CMap, for its code space ranges.
    encoding_cmap: Option<CMap>,
    /// A predefined `Uni…-UCS2`/`UTF16` encoding: the code is the text.
    unicode_codes: bool,
    /// Simple fonts: the text and width of each code.
    simple: Vec<(Option<Rc<str>>, f64)>,
    /// Composite fonts: `(first, last, width)` from `/W`, and `/DW`.
    widths: Vec<(u32, u32, f64)>,
    default_width: f64,
    /// Composite fonts without ToUnicode: CID to glyph, glyph to text (embedded TrueType).
    cid_to_gid: Option<Vec<u16>>,
    gid_text: HashMap<u16, Rc<str>>,
    cache: RefCell<HashMap<u32, Option<Rc<str>>>>,
    /// Bold or heavier.
    pub(crate) bold: bool,
}

/// One code of a shown string.
pub(crate) struct Code {
    /// The text the code stands for, if known.
    pub(crate) text: Option<Rc<str>>,
    /// Horizontal advance in text space (glyph units already scaled).
    pub(crate) width: f64,
    /// A single-byte code 32: word spacing applies.
    pub(crate) space: bool,
}

/// The text a glyph name stands for: the Adobe Glyph List, `uniXXXX`, `uXXXX[XX]`, `a_b`
/// ligatures, `name.suffix` variants and a few TeX names.
pub(crate) fn name_text(n: &str, zapf: bool) -> Option<String> {
    fn lookup(table: &[(&str, u32)], n: &str) -> Option<char> {
        let i = table.binary_search_by(|(k, _)| (*k).cmp(n)).ok()?;
        char::from_u32(table[i].1)
    }
    if n.is_empty() || n == ".notdef" {
        return None;
    }
    if zapf && let Some(c) = lookup(data::ZAPF, n) {
        return Some(c.to_string());
    }
    if let Some(c) = lookup(data::AGL, n) {
        return Some(c.to_string());
    }
    const EXTRA: [(&str, &str); 8] = [
        ("angbracketleft", "\u{27E8}"),
        ("angbracketright", "\u{27E9}"),
        ("circlecopyrt", "\u{A9}"),
        ("dotlessj", "\u{237}"),
        ("visiblespace", "\u{2423}"),
        ("nbspace", "\u{A0}"),
        ("sfthyphen", "\u{AD}"),
        ("st", "st"),
    ];
    if let Some((_, t)) = EXTRA.iter().find(|(k, _)| *k == n) {
        return Some((*t).to_string());
    }
    let hex = |s: &str| u32::from_str_radix(s, 16).ok().and_then(char::from_u32);
    if let Some(h) = n.strip_prefix("uni")
        && h.len() >= 4
        && h.len() % 4 == 0
        && h.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_lowercase())
    {
        return h
            .as_bytes()
            .chunks(4)
            .map(|c| std::str::from_utf8(c).ok().and_then(hex))
            .collect();
    }
    if let Some(h) = n.strip_prefix('u')
        && (4..=6).contains(&h.len())
        && h.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return hex(h).map(String::from);
    }
    if let Some((base, _)) = n.split_once('.')
        && !base.is_empty()
    {
        return name_text(base, zapf);
    }
    if n.contains('_') {
        return n.split('_').map(|p| name_text(p, zapf)).collect();
    }
    None
}

/// The base-14 font a font name stands for (subset tags and common aliases followed).
fn core14(base: &str) -> Option<&'static [(&'static str, u16)]> {
    let b = base
        .split_once('+')
        .map_or(base, |(tag, rest)| if tag.len() == 6 { rest } else { base });
    let l = b.to_ascii_lowercase().replace([' ', ',', '-'], "");
    let bold = l.contains("bold") || l.contains("black") || l.contains("heavy");
    let italic = l.contains("italic") || l.contains("oblique");
    let name = if l.starts_with("symbol") {
        "Symbol".to_string()
    } else if l.contains("dingbats") {
        "ZapfDingbats".to_string()
    } else {
        let (family, plain, b, i, bi) = if l.starts_with("helvetica") || l.starts_with("arial") {
            ("Helvetica", "", "-Bold", "-Oblique", "-BoldOblique")
        } else if l.starts_with("times") {
            ("Times", "-Roman", "-Bold", "-Italic", "-BoldItalic")
        } else if l.starts_with("courier") {
            ("Courier", "", "-Bold", "-Oblique", "-BoldOblique")
        } else {
            return None;
        };
        let style = match (bold, italic) {
            (false, false) => plain,
            (true, false) => b,
            (false, true) => i,
            (true, true) => bi,
        };
        format!("{family}{style}")
    };
    data::CORE14
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, w)| *w)
}

fn base_encoding(n: &[u8]) -> Option<&'static [&'static str; 256]> {
    Some(match n {
        b"StandardEncoding" => &data::STANDARD,
        b"MacRomanEncoding" => &data::MAC_ROMAN,
        b"WinAnsiEncoding" => &data::WIN_ANSI,
        b"MacExpertEncoding" => &data::MAC_EXPERT,
        _ => return None,
    })
}

/// Text for each glyph of an embedded TrueType/OpenType font: its cmap reversed, then its
/// glyph names.
fn embedded_text(program: &[u8]) -> HashMap<u16, Rc<str>> {
    use skrifa::MetadataProvider;
    let mut out = HashMap::new();
    let Ok(f) = skrifa::FontRef::new(program) else {
        return out;
    };
    for (cp, gid) in f.charmap().mappings() {
        let Ok(g) = u16::try_from(gid.to_u32()) else {
            continue;
        };
        // Symbol cmaps map into the private use area: those are not text.
        if let Some(c) = char::from_u32(cp).filter(|c| !('\u{E000}'..='\u{F8FF}').contains(c)) {
            out.entry(g).or_insert_with(|| Rc::from(c.to_string()));
        }
    }
    for (gid, n) in f.glyph_names().iter().take(1 << 16) {
        if n.is_synthesized() {
            continue;
        }
        if let Ok(g) = u16::try_from(gid.to_u32())
            && !out.contains_key(&g)
            && let Some(t) = name_text(n.as_str(), false)
        {
            out.insert(g, Rc::from(t));
        }
    }
    out
}

/// The built-in encoding of an embedded Type 1 program (`/FontFile`): the `dup CODE /name put`
/// entries of its cleartext `/Encoding` array; `None` when it uses `StandardEncoding` or has none.
fn type1_encoding(program: &[u8]) -> Option<Vec<(usize, String)>> {
    // The cleartext part ends where the encrypted one starts.
    let clear = program
        .windows(5)
        .position(|w| w == b"eexec")
        .map_or(program, |i| &program[..i]);
    let at = clear.windows(9).position(|w| w == b"/Encoding")?;
    let mut words = clear[at + 9..]
        .split(|b| b.is_ascii_whitespace())
        .filter(|w| !w.is_empty());
    let mut out = Vec::new();
    let mut prev: [&[u8]; 3] = [b"", b"", b""];
    for w in words.by_ref().take(256 * 4 + 16) {
        if w == b"StandardEncoding" && out.is_empty() {
            return None;
        }
        if w == b"def" {
            break;
        }
        if w == b"put"
            && prev[0] == b"dup"
            && let Some(name) = prev[2].strip_prefix(b"/")
            && let Some(code) = std::str::from_utf8(prev[1])
                .ok()
                .and_then(|c| c.parse().ok())
            && code < 256
        {
            out.push((code, String::from_utf8_lossy(name).into_owned()));
        }
        prev = [prev[1], prev[2], w];
    }
    (!out.is_empty()).then_some(out)
}

/// Whether a font is bold: by name, `/FontWeight` or the force-bold flag.
fn is_bold(doc: &Document, fd: Option<&Dictionary>, base: &str) -> bool {
    let l = base.to_ascii_lowercase();
    ["bold", "black", "heavy", "semibold", "demi", "cmbx"]
        .iter()
        .any(|k| l.contains(k))
        // URW's Times: NimbusRomNo9L-Medi is its bold (not a "Medium" weight).
        || (l.contains("-medi") && !l.contains("medium"))
        || fd.is_some_and(|fd| {
            let flags = get_num(doc, fd, b"Flags").unwrap_or(0.0) as i64;
            flags & (1 << 18) != 0 || get_num(doc, fd, b"FontWeight").is_some_and(|w| w >= 600.0)
        })
}

impl Font {
    /// Reads a font dictionary; never fails (an unusable font reads as codes without text).
    pub(crate) fn new(doc: &Document, d: &Dictionary) -> Font {
        let subtype = get(doc, d, b"Subtype").and_then(name).unwrap_or_default();
        let base = get(doc, d, b"BaseFont")
            .and_then(name)
            .map(|n| String::from_utf8_lossy(n).into_owned())
            .unwrap_or_default();
        let to_unicode = d
            .get(b"ToUnicode")
            .ok()
            .and_then(|o| stream_bytes(doc, o, MAX_FONT_BYTES))
            .map(|b| CMap::parse(&b))
            .filter(|m| !m.is_empty());
        let mut f = Font {
            composite: subtype == b"Type0",
            to_unicode,
            encoding_cmap: None,
            unicode_codes: false,
            simple: Vec::new(),
            widths: Vec::new(),
            default_width: 1.0,
            cid_to_gid: None,
            gid_text: HashMap::new(),
            cache: RefCell::new(HashMap::new()),
            bold: false,
        };
        if f.composite {
            f.composite_init(doc, d, &base);
        } else {
            f.simple_init(doc, d, subtype, &base);
        }
        f
    }

    fn simple_init(&mut self, doc: &Document, d: &Dictionary, subtype: &[u8], base: &str) {
        let fd = get_dict(doc, d, b"FontDescriptor");
        self.bold = is_bold(doc, fd, base);
        let core = core14(base);
        let lower = base.to_ascii_lowercase();
        let zapf = lower.contains("dingbats");
        // Glyph names by code: the base encoding, then `/Differences`.
        let builtin: &[&str; 256] = if lower.contains("symbol") && core.is_some() {
            &data::SYMBOL
        } else if zapf {
            &data::ZAPF_DINGBATS
        } else {
            &data::STANDARD
        };
        let mut names: Vec<String> = builtin.iter().map(|s| (*s).to_string()).collect();
        // Whether a code's name came from the font dictionary rather than the default.
        let mut explicit = [false; 256];
        let enc = d.get(b"Encoding").ok().map(|o| resolve(doc, o));
        // Without a base encoding, an embedded Type 1 program's own encoding is the base (TeX's
        // math fonts draw braces and arrows through it).
        let has_base = match enc {
            Some(Object::Name(_)) => true,
            Some(Object::Dictionary(e)) => e.has(b"BaseEncoding"),
            _ => false,
        };
        if !has_base
            && let Some(own) = fd
                .and_then(|fd| fd.get(b"FontFile").ok())
                .and_then(|o| stream_bytes(doc, o, MAX_FONT_BYTES))
                .and_then(|p| type1_encoding(&p))
        {
            names = vec![String::new(); 256];
            for (code, n) in own {
                names[code] = n;
                explicit[code] = true;
            }
        }
        match enc {
            Some(Object::Name(n)) => {
                if let Some(b) = base_encoding(n) {
                    names = b.iter().map(|s| (*s).to_string()).collect();
                    explicit = [true; 256];
                }
            }
            Some(Object::Dictionary(e)) => {
                if let Some(b) = get(doc, e, b"BaseEncoding")
                    .and_then(name)
                    .and_then(base_encoding)
                {
                    names = b.iter().map(|s| (*s).to_string()).collect();
                    explicit = [true; 256];
                }
                let mut code = 0usize;
                for o in get_array(doc, e, b"Differences").unwrap_or_default() {
                    match resolve(doc, o) {
                        Object::Integer(c) => code = usize::try_from(*c).unwrap_or(256),
                        Object::Name(n) => {
                            if code < 256 {
                                names[code] = String::from_utf8_lossy(n).into_owned();
                                explicit[code] = true;
                            }
                            code += 1;
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        // Widths: `/Widths` from `/FirstChar`, else the core-14 metrics; Type3 glyph space
        // through its font matrix.
        let scale = if subtype == b"Type3" {
            get_array(doc, d, b"FontMatrix")
                .and_then(|m| m.first())
                .and_then(|o| num(resolve(doc, o)))
                .unwrap_or(0.001)
        } else {
            0.001
        };
        let first = get_num(doc, d, b"FirstChar").unwrap_or(0.0).max(0.0) as usize;
        let missing = fd
            .and_then(|fd| get_num(doc, fd, b"MissingWidth"))
            .unwrap_or(0.0);
        let widths = get_array(doc, d, b"Widths");
        // An embedded TrueType/OpenType program: its own cmap tells what a code without an
        // explicit name draws.
        let program = fd
            .and_then(|fd| fd.get(b"FontFile2").or_else(|_| fd.get(b"FontFile3")).ok())
            .and_then(|o| stream_bytes(doc, o, MAX_FONT_BYTES));
        let program = program.as_deref();
        let font = program.and_then(|p| skrifa::FontRef::new(p).ok());
        let mut glyph_text: Option<HashMap<u16, Rc<str>>> = None;
        let mut from_program = |code: u32| -> Option<String> {
            use skrifa::MetadataProvider;
            let cmap = font.as_ref()?.charmap();
            let g = cmap.map(0xF000 + code).or_else(|| cmap.map(code))?;
            let g = u16::try_from(g.to_u32()).ok()?;
            let table =
                glyph_text.get_or_insert_with(|| program.map(embedded_text).unwrap_or_default());
            table.get(&g).map(|t| t.to_string())
        };
        let to_unicode = self.to_unicode.as_ref();
        self.simple = (0..256)
            .map(|code| {
                let named = || name_text(&names[code], zapf);
                let text = to_unicode
                    .and_then(|m| m.get(code as u32, 1))
                    .or_else(|| if explicit[code] { named() } else { None })
                    .or_else(|| from_program(code as u32))
                    .or_else(named)
                    .map(Rc::from);
                let w = match widths {
                    Some(w) => code
                        .checked_sub(first)
                        .and_then(|i| w.get(i))
                        .and_then(|o| num(resolve(doc, o)))
                        .unwrap_or(missing),
                    None => core
                        .and_then(|c| {
                            let n = names[code].as_str();
                            c.binary_search_by(|(k, _)| (*k).cmp(n))
                                .ok()
                                .map(|i| f64::from(c[i].1))
                        })
                        .unwrap_or(if core.is_some() { 0.0 } else { 500.0 }),
                };
                (text, w * scale)
            })
            .collect();
    }

    fn composite_init(&mut self, doc: &Document, d: &Dictionary, base: &str) {
        match d.get(b"Encoding").ok().map(|o| resolve(doc, o)) {
            Some(Object::Name(n)) => {
                let n = String::from_utf8_lossy(n);
                self.unicode_codes =
                    n.starts_with("Uni") && (n.contains("UCS2") || n.contains("UTF16"));
            }
            Some(Object::Stream(s)) => {
                let bytes = if s.dict.get(b"Filter").is_ok() {
                    s.decompressed_content_with_limit(MAX_FONT_BYTES)
                        .unwrap_or_default()
                } else {
                    s.content.clone()
                };
                self.encoding_cmap = Some(CMap::parse(&bytes));
            }
            _ => {}
        }
        let Some(cid) = get_array(doc, d, b"DescendantFonts")
            .and_then(|a| a.first())
            .and_then(|o| dict(doc, o))
        else {
            return;
        };
        let fd = get_dict(doc, cid, b"FontDescriptor");
        self.bold = is_bold(doc, fd, base);
        self.default_width = get_num(doc, cid, b"DW").unwrap_or(1000.0) * 0.001;
        let w = get_array(doc, cid, b"W").unwrap_or_default();
        let mut i = 0;
        while i < w.len() && self.widths.len() < 1 << 16 {
            let Some(first) = num(resolve(doc, &w[i])) else {
                break;
            };
            let first = first.max(0.0) as u32;
            match w.get(i + 1).map(|o| resolve(doc, o)) {
                Some(Object::Array(ws)) => {
                    for (k, o) in ws.iter().enumerate().take(1 << 16) {
                        if let Some(v) = num(resolve(doc, o)) {
                            let c = first.saturating_add(k as u32);
                            self.widths.push((c, c, v * 0.001));
                        }
                    }
                    i += 2;
                }
                Some(o) => {
                    let last = num(o).unwrap_or(0.0).max(0.0) as u32;
                    let v = w
                        .get(i + 2)
                        .and_then(|o| num(resolve(doc, o)))
                        .unwrap_or(0.0);
                    self.widths.push((first, last, v * 0.001));
                    i += 3;
                }
                None => break,
            }
        }
        self.widths.sort_by_key(|(a, _, _)| *a);
        if self.to_unicode.is_some() || self.unicode_codes {
            return;
        }
        // No ToUnicode: the embedded TrueType font's own cmap and names.
        if let Some(p) = fd
            .and_then(|fd| fd.get(b"FontFile2").or_else(|_| fd.get(b"FontFile3")).ok())
            .and_then(|o| stream_bytes(doc, o, MAX_FONT_BYTES))
        {
            self.gid_text = embedded_text(&p);
            if let Some(m) = cid.get(b"CIDToGIDMap").ok().filter(|o| name(o).is_none())
                && let Some(b) = stream_bytes(doc, m, 1 << 17)
            {
                self.cid_to_gid = Some(
                    b.chunks(2)
                        .map(|c| u16::from_be_bytes([c[0], c.get(1).copied().unwrap_or(0)]))
                        .collect(),
                );
            }
        }
    }

    fn composite_width(&self, code: u32) -> f64 {
        let i = self.widths.partition_point(|(a, _, _)| *a <= code);
        self.widths[..i]
            .iter()
            .rev()
            .take(64)
            .find(|(a, b, _)| (a..=b).contains(&&code))
            .map_or(self.default_width, |(_, _, w)| *w)
    }

    fn composite_text(&self, code: u32, len: u8) -> Option<Rc<str>> {
        if let Some(t) = self.cache.borrow().get(&code) {
            return t.clone();
        }
        let t = if let Some(m) = &self.to_unicode {
            m.get(code, len).map(Rc::from)
        } else if self.unicode_codes {
            char::from_u32(code).map(|c| Rc::from(c.to_string()))
        } else {
            let gid = match &self.cid_to_gid {
                Some(map) => map.get(code as usize).copied(),
                None => u16::try_from(code).ok(),
            };
            gid.and_then(|g| self.gid_text.get(&g).cloned())
        };
        if self.cache.borrow().len() < 1 << 16 {
            self.cache.borrow_mut().insert(code, t.clone());
        }
        t
    }

    /// Splits `bytes` into codes.
    pub(crate) fn codes(&self, bytes: &[u8], mut f: impl FnMut(Code)) {
        let mut i = 0;
        while i < bytes.len() {
            let rest = &bytes[i..];
            if !self.composite {
                let (text, width) = &self.simple[usize::from(rest[0])];
                f(Code {
                    text: text.clone(),
                    width: *width,
                    space: rest[0] == b' ',
                });
                i += 1;
                continue;
            }
            let len = self
                .encoding_cmap
                .as_ref()
                .and_then(|m| m.code_len(rest))
                .or_else(|| self.to_unicode.as_ref().and_then(|m| m.code_len(rest)))
                .unwrap_or(2)
                .min(rest.len());
            let code = rest[..len]
                .iter()
                .fold(0u32, |a, &b| (a << 8) | u32::from(b));
            f(Code {
                text: self.composite_text(code, len as u8),
                width: self.composite_width(code),
                space: len == 1 && code == 32,
            });
            i += len;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glyph_names_read_as_text() {
        let t = |n: &str| name_text(n, false);
        assert_eq!(t("A").as_deref(), Some("A"));
        assert_eq!(t("quotedblleft").as_deref(), Some("\u{201C}"));
        assert_eq!(t("fi").as_deref(), Some("\u{FB01}"));
        assert_eq!(t("uni00410042").as_deref(), Some("AB"));
        assert_eq!(t("u1D400").as_deref(), Some("\u{1D400}"));
        assert_eq!(t("f_f_i").as_deref(), Some("ffi"));
        assert_eq!(t("a.sc").as_deref(), Some("a"));
        assert_eq!(t("one.oldstyle").as_deref(), Some("1"));
        assert_eq!(t("g123"), None);
        assert_eq!(t(".notdef"), None);
        assert_eq!(name_text("a12", true).as_deref(), Some("\u{261E}"));
    }

    #[test]
    fn type1_programs_name_their_own_encoding() {
        let p = b"%!PS-AdobeFont-1.0: CMSY10\n/Encoding 256 array\n0 1 255 {1 index exch /.notdef put} for\n\
dup 102 /braceleft put\ndup 103 /braceright put\nreadonly def\ncurrentfile eexec \x80dup 1 /x put";
        let enc = type1_encoding(p).unwrap();
        assert_eq!(
            enc,
            vec![
                (102, "braceleft".to_string()),
                (103, "braceright".to_string())
            ]
        );
        assert_eq!(type1_encoding(b"/Encoding StandardEncoding def"), None);
        assert_eq!(type1_encoding(b"no encoding here"), None);
    }

    #[test]
    fn core14_names_and_aliases() {
        let w = |base: &str, g: &str| {
            core14(base).and_then(|c| c.iter().find(|(n, _)| *n == g).map(|(_, w)| *w))
        };
        assert_eq!(w("Helvetica", "a"), Some(556));
        assert_eq!(w("ABCDEF+Arial-BoldMT", "a"), Some(556));
        assert_eq!(w("Times-Roman", "space"), Some(250));
        assert_eq!(w("TimesNewRomanPS-ItalicMT", "space"), Some(250));
        assert_eq!(w("CourierNew", "W"), Some(600));
        assert!(core14("Calibri").is_none());
    }
}
