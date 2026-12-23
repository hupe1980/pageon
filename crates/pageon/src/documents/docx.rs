//! Word documents (`.docx`, Office Open XML) read as pages: headings from paragraph styles,
//! paragraphs, list items, tables and hyperlinks, as escaped HTML. Tracked deletions, comments,
//! headers, footers and embedded objects are left out.

use super::{escape, page, safe_target};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::Read as _;

/// Most bytes one part of the package may inflate to (a ZIP bomb stops here).
const MAX_PART: u64 = 64 << 20;

/// A part of a ZIP archive: its method, compressed bytes and uncompressed size.
type Entry<'a> = (u16, &'a [u8], u64);

/// The parts of a ZIP archive by name.
fn entries(zip: &[u8]) -> Result<HashMap<String, Entry<'_>>, String> {
    let u16_at = |i: usize| zip.get(i..i + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    let u32_at = |i: usize| {
        zip.get(i..i + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    let bad = || "the document is not a readable ZIP package".to_string();
    // The end-of-central-directory record: within the last 64 KiB plus its 22 bytes.
    let floor = zip.len().saturating_sub(22 + 0xFFFF);
    let eocd = (floor..zip.len().saturating_sub(21))
        .rev()
        .find(|&i| u32_at(i) == Some(0x0605_4b50))
        .ok_or_else(bad)?;
    let count = usize::from(u16_at(eocd + 10).ok_or_else(bad)?);
    let mut at = u32_at(eocd + 16).ok_or_else(bad)? as usize;
    let mut out = HashMap::new();
    for _ in 0..count {
        if u32_at(at) != Some(0x0201_4b50) {
            return Err(bad());
        }
        let method = u16_at(at + 10).ok_or_else(bad)?;
        let compressed = u32_at(at + 20).ok_or_else(bad)? as usize;
        let size = u64::from(u32_at(at + 24).ok_or_else(bad)?);
        let name_len = usize::from(u16_at(at + 28).ok_or_else(bad)?);
        let extra = usize::from(u16_at(at + 30).ok_or_else(bad)?);
        let comment = usize::from(u16_at(at + 32).ok_or_else(bad)?);
        let local = u32_at(at + 42).ok_or_else(bad)? as usize;
        let name = zip.get(at + 46..at + 46 + name_len).ok_or_else(bad)?;
        let name = String::from_utf8_lossy(name).into_owned();
        // The local header repeats the name and has its own extra field.
        if u32_at(local) != Some(0x0403_4b50) {
            return Err(bad());
        }
        let skip = 30
            + usize::from(u16_at(local + 26).ok_or_else(bad)?)
            + usize::from(u16_at(local + 28).ok_or_else(bad)?);
        let data = zip
            .get(local + skip..local + skip + compressed)
            .ok_or_else(bad)?;
        out.insert(name, (method, data, size));
        at += 46 + name_len + extra + comment;
    }
    Ok(out)
}

/// One part of the package as text (`None`: absent or unreadable).
fn part(parts: &HashMap<String, Entry<'_>>, name: &str) -> Option<String> {
    let &(method, data, size) = parts.get(name)?;
    let mut bytes = Vec::with_capacity(size.min(MAX_PART) as usize);
    match method {
        0 => bytes.extend_from_slice(data),
        8 => {
            flate2::read::DeflateDecoder::new(data)
                .take(MAX_PART)
                .read_to_end(&mut bytes)
                .ok()?;
        }
        _ => return None,
    }
    String::from_utf8(bytes).ok()
}

/// Whether bytes are a Word package (a ZIP holding `word/document.xml`).
pub(crate) fn is_docx(bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK\x03\x04")
        && entries(bytes).is_ok_and(|e| e.contains_key("word/document.xml"))
}

type Node<'a, 'i> = roxmltree::Node<'a, 'i>;

fn named<'a, 'i>(n: Node<'a, 'i>, name: &str) -> impl Iterator<Item = Node<'a, 'i>> {
    n.children()
        .filter(move |c| c.is_element() && c.tag_name().name() == name)
}

fn val<'a>(n: Node<'a, '_>) -> Option<&'a str> {
    n.attributes()
        .find(|a| a.name() == "val")
        .map(|a| a.value())
}

/// Heading level of a paragraph style, by its name (`heading 2`, `Title`) or outline level.
fn style_levels(styles: Option<&str>) -> HashMap<String, usize> {
    let mut out = HashMap::new();
    let Some(doc) = styles.and_then(|s| roxmltree::Document::parse(s).ok()) else {
        return out;
    };
    for s in named(doc.root_element(), "style") {
        let Some(id) = s
            .attributes()
            .find(|a| a.name() == "styleId")
            .map(|a| a.value())
        else {
            continue;
        };
        let name = named(s, "name")
            .next()
            .and_then(val)
            .unwrap_or_default()
            .to_ascii_lowercase();
        let outline = named(s, "pPr")
            .next()
            .and_then(|p| named(p, "outlineLvl").next())
            .and_then(val)
            .and_then(|v| v.parse::<usize>().ok())
            .map(|l| l + 1);
        let level = if name == "title" {
            Some(1)
        } else if let Some(n) = name.strip_prefix("heading ") {
            n.trim().parse().ok()
        } else {
            outline
        };
        if let Some(l) = level.filter(|l| (1..=6).contains(l)) {
            out.insert(id.to_string(), l);
        }
    }
    out
}

struct Reader {
    links: HashMap<String, String>,
    levels: HashMap<String, usize>,
    title: Option<String>,
    /// A drop cap's letter, which Word keeps in a framed paragraph of its own.
    drop: String,
}

impl Reader {
    /// A paragraph's runs as inline HTML: text, tabs, breaks and hyperlinks.
    fn inline(&self, n: Node, out: &mut String) {
        for c in n.children().filter(|c| c.is_element()) {
            match c.tag_name().name() {
                "t" => escape(out, c.text().unwrap_or_default()),
                "tab" => out.push(' '),
                "br" | "cr" => out.push_str("<br>"),
                "noBreakHyphen" => out.push('-'),
                // Deleted text, field codes, drawings and comments are not read.
                "del" | "instrText" | "drawing" | "pict" | "object" | "commentReference" => {}
                "hyperlink" => {
                    let target = c
                        .attributes()
                        .find(|a| a.name() == "id")
                        .and_then(|a| self.links.get(a.value()))
                        .filter(|t| safe_target(t));
                    match target {
                        Some(t) => {
                            out.push_str("<a href=\"");
                            escape(out, t);
                            out.push_str("\">");
                            self.inline(c, out);
                            out.push_str("</a>");
                        }
                        None => self.inline(c, out),
                    }
                }
                _ => self.inline(c, out),
            }
        }
    }

    fn table(&mut self, t: Node, out: &mut String) {
        out.push_str("<table>");
        for row in named(t, "tr") {
            out.push_str("<tr>");
            for cell in named(row, "tc") {
                out.push_str("<td>");
                let mut first = true;
                for p in cell.children().filter(|c| c.is_element()) {
                    match p.tag_name().name() {
                        "p" => {
                            if !first {
                                out.push_str("<br>");
                            }
                            first = false;
                            self.inline(p, out);
                        }
                        "tbl" => self.table(p, out),
                        _ => {}
                    }
                }
                out.push_str("</td>");
            }
            out.push_str("</tr>");
        }
        out.push_str("</table>");
    }

    fn blocks(&mut self, n: Node, out: &mut String, list: &mut bool) {
        for c in n.children().filter(|c| c.is_element()) {
            match c.tag_name().name() {
                "p" => {
                    let props = named(c, "pPr").next();
                    let style = props.and_then(|p| named(p, "pStyle").next()).and_then(val);
                    let item = props.is_some_and(|p| named(p, "numPr").next().is_some());
                    let level = style.and_then(|s| self.levels.get(s)).copied();
                    let mut text = std::mem::take(&mut self.drop);
                    self.inline(c, &mut text);
                    if text.trim().is_empty() {
                        continue;
                    }
                    let dropped = props
                        .and_then(|p| named(p, "framePr").next())
                        .and_then(|f| f.attributes().find(|a| a.name() == "dropCap"))
                        .is_some_and(|a| a.value() != "none");
                    if dropped {
                        self.drop = text;
                        continue;
                    }
                    if *list && (level.is_some() || !item) {
                        out.push_str("</ul>");
                        *list = false;
                    }
                    if let Some(l) = level {
                        if self.title.is_none() {
                            let mut plain = String::new();
                            for t in c.descendants().filter(|d| d.tag_name().name() == "t") {
                                plain.push_str(t.text().unwrap_or_default());
                            }
                            self.title = Some(plain);
                        }
                        let _ = write!(out, "<h{l}>{text}</h{l}>");
                    } else if item {
                        if !*list {
                            out.push_str("<ul>");
                            *list = true;
                        }
                        let _ = write!(out, "<li>{text}</li>");
                    } else {
                        let _ = write!(out, "<p>{text}</p>");
                    }
                }
                "tbl" => {
                    if *list {
                        out.push_str("</ul>");
                        *list = false;
                    }
                    self.table(c, out);
                }
                // Content controls and tracked insertions hold ordinary blocks.
                "sdt" | "sdtContent" | "ins" | "customXml" => self.blocks(c, out, list),
                _ => {}
            }
        }
    }
}

/// A Word document as a page.
pub(crate) fn docx(bytes: &[u8]) -> Result<String, String> {
    let parts = entries(bytes)?;
    let document =
        part(&parts, "word/document.xml").ok_or("the package has no readable word/document.xml")?;
    let doc = roxmltree::Document::parse(&document)
        .map_err(|e| format!("the document cannot be read ({e})"))?;
    let mut links = HashMap::new();
    if let Some(rels) = part(&parts, "word/_rels/document.xml.rels")
        && let Ok(r) = roxmltree::Document::parse(&rels)
    {
        for rel in named(r.root_element(), "Relationship") {
            if let (Some(id), Some(target)) = (rel.attribute("Id"), rel.attribute("Target")) {
                links.insert(id.to_string(), target.to_string());
            }
        }
    }
    let core_title = part(&parts, "docProps/core.xml").and_then(|c| {
        let d = roxmltree::Document::parse(&c).ok()?;
        let t = d
            .descendants()
            .find(|n| n.tag_name().name() == "title")?
            .text()?
            .trim()
            .to_string();
        (!t.is_empty()).then_some(t)
    });
    let mut reader = Reader {
        links,
        levels: style_levels(part(&parts, "word/styles.xml").as_deref()),
        title: None,
        drop: String::new(),
    };
    let mut body = String::new();
    let mut list = false;
    if let Some(b) = named(doc.root_element(), "body").next() {
        reader.blocks(b, &mut body, &mut list);
    }
    if list {
        body.push_str("</ul>");
    }
    let title = core_title.or(reader.title).unwrap_or_default();
    Ok(page(&title, &body))
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    /// A stored (uncompressed) and a deflated part in one ZIP.
    fn zip(parts: &[(&str, &str)]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (i, (name, text)) in parts.iter().enumerate() {
            let deflate = i % 2 == 1;
            let data = if deflate {
                let mut e =
                    flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
                e.write_all(text.as_bytes()).unwrap();
                e.finish().unwrap()
            } else {
                text.as_bytes().to_vec()
            };
            let offset = out.len() as u32;
            let method: u16 = if deflate { 8 } else { 0 };
            out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            out.extend_from_slice(&[20, 0, 0, 0]);
            out.extend_from_slice(&method.to_le_bytes());
            out.extend_from_slice(&[0; 8]);
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(text.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&[0, 0]);
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(&data);
            central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            central.extend_from_slice(&[20, 0, 20, 0, 0, 0]);
            central.extend_from_slice(&method.to_le_bytes());
            central.extend_from_slice(&[0; 8]);
            central.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(text.len() as u32).to_le_bytes());
            central.extend_from_slice(&(name.len() as u16).to_le_bytes());
            central.extend_from_slice(&[0; 12]);
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(name.as_bytes());
        }
        let at = out.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&(parts.len() as u16).to_le_bytes());
        out.extend_from_slice(&(parts.len() as u16).to_le_bytes());
        out.extend_from_slice(&(central.len() as u32).to_le_bytes());
        out.extend_from_slice(&at.to_le_bytes());
        out.extend_from_slice(&[0, 0]);
        out
    }

    const W: &str = "xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"";

    #[test]
    fn a_word_document_reads_as_headings_lists_tables_and_links() {
        let document = format!(
            "<w:document {W}><w:body>\
             <w:p><w:pPr><w:pStyle w:val=\"Heading1\"/></w:pPr><w:r><w:t>Release &amp; notes</w:t></w:r></w:p>\
             <w:p><w:r><w:t xml:space=\"preserve\">See </w:t></w:r><w:hyperlink r:id=\"rId9\"><w:r><w:t>the site</w:t></w:r></w:hyperlink><w:r><w:t>.</w:t></w:r></w:p>\
             <w:p><w:pPr><w:numPr><w:ilvl w:val=\"0\"/></w:numPr></w:pPr><w:r><w:t>one</w:t></w:r></w:p>\
             <w:p><w:pPr><w:numPr><w:ilvl w:val=\"0\"/></w:numPr></w:pPr><w:r><w:t>two</w:t></w:r></w:p>\
             <w:p><w:r><w:t>kept</w:t></w:r><w:del><w:r><w:delText>gone</w:delText></w:r></w:del><w:hyperlink r:id=\"rId10\"><w:r><w:t> run</w:t></w:r></w:hyperlink></w:p>\
             <w:p><w:pPr><w:framePr w:dropCap=\"drop\" w:lines=\"3\"/></w:pPr><w:r><w:t>D</w:t></w:r></w:p>\
             <w:p><w:r><w:t>rop caps</w:t></w:r></w:p>\
             <w:tbl><w:tr><w:tc><w:p><w:r><w:t>a</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>b&lt;</w:t></w:r></w:p></w:tc></w:tr></w:tbl>\
             </w:body></w:document>"
        );
        let styles = format!(
            "<w:styles {W}><w:style w:type=\"paragraph\" w:styleId=\"Heading1\"><w:name w:val=\"heading 1\"/></w:style></w:styles>"
        );
        let rels = "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
             <Relationship Id=\"rId9\" Type=\"hyperlink\" Target=\"https://example.com/x\" TargetMode=\"External\"/>\
             <Relationship Id=\"rId10\" Type=\"hyperlink\" Target=\"javascript:alert(1)\" TargetMode=\"External\"/>\
             </Relationships>";
        let bytes = zip(&[
            ("[Content_Types].xml", "<Types/>"),
            ("word/document.xml", &document),
            ("word/styles.xml", &styles),
            ("word/_rels/document.xml.rels", rels),
        ]);
        assert!(super::is_docx(&bytes));
        let html = super::docx(&bytes).unwrap();
        for want in [
            "<title>Release &amp; notes</title>",
            "<h1>Release &amp; notes</h1>",
            "<p>See <a href=\"https://example.com/x\">the site</a>.</p>",
            "<ul><li>one</li><li>two</li></ul>",
            "<p>kept run</p>",
            "<p>Drop caps</p>",
            "<table><tr><td>a</td><td>b&lt;</td></tr></table>",
        ] {
            assert!(html.contains(want), "{want}: {html}");
        }
        assert!(
            !html.contains("gone") && !html.contains("javascript"),
            "{html}"
        );
    }

    #[test]
    fn other_archives_and_garbage_are_not_word_documents() {
        assert!(!super::is_docx(&zip(&[("a.txt", "hi")])));
        assert!(!super::is_docx(b"PK\x03\x04garbage"));
        assert!(super::docx(b"not a zip").is_err());
    }
}
