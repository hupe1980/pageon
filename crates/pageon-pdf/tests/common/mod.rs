//! PDFs built in test code with lopdf's writer: pages, fonts, form XObjects, marked content.

#![allow(dead_code)]

use lopdf::{Dictionary, Document, Object, ObjectId, Stream, dictionary};
use pageon_pdf::{Block, Limits};

/// A PDF under construction: US Letter pages sharing one resource dictionary with `F1`
/// (Helvetica, WinAnsi) and `F2` (Helvetica-Bold).
pub struct Builder {
    pub doc: Document,
    pages_id: ObjectId,
    res_id: ObjectId,
    pub pages: Vec<ObjectId>,
    pub fonts: Dictionary,
    pub xobjects: Dictionary,
    pub properties: Dictionary,
    pub states: Dictionary,
    pub catalog: Dictionary,
}

impl Builder {
    pub fn new() -> Builder {
        let mut doc = Document::with_version("1.7");
        let pages_id = doc.new_object_id();
        let res_id = doc.new_object_id();
        let f1 = doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica", "Encoding" => "WinAnsiEncoding",
        });
        let f2 = doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica-Bold", "Encoding" => "WinAnsiEncoding",
        });
        Builder {
            doc,
            pages_id,
            res_id,
            pages: Vec::new(),
            fonts: dictionary! { "F1" => f1, "F2" => f2 },
            xobjects: Dictionary::new(),
            properties: Dictionary::new(),
            states: Dictionary::new(),
            catalog: Dictionary::new(),
        }
    }

    /// Adds a font under `key`.
    pub fn font(&mut self, key: &str, font: Dictionary) {
        let id = self.doc.add_object(font);
        self.fonts.set(key, id);
    }

    /// Adds a form XObject under `key`.
    pub fn form(&mut self, key: &str, dict: Dictionary, content: &str) -> ObjectId {
        let mut d = dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(), 0.into(), 612.into(), 792.into()] };
        d.extend(&dict);
        let id = self
            .doc
            .add_object(Stream::new(d, content.as_bytes().to_vec()));
        self.xobjects.set(key, id);
        id
    }

    /// Adds a page drawing `content`.
    pub fn page(&mut self, content: &str) -> ObjectId {
        self.page_with(content, Dictionary::new())
    }

    /// Adds a page with extra page dictionary entries.
    pub fn page_with(&mut self, content: &str, extra: Dictionary) -> ObjectId {
        let c = self
            .doc
            .add_object(Stream::new(Dictionary::new(), content.as_bytes().to_vec()));
        let mut d = dictionary! {
            "Type" => "Page",
            "Parent" => self.pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "Resources" => self.res_id,
            "Contents" => c,
        };
        d.extend(&extra);
        let id = self.doc.add_object(d);
        self.pages.push(id);
        id
    }

    pub fn finish(mut self) -> Vec<u8> {
        let res = dictionary! {
            "Font" => Object::Dictionary(self.fonts),
            "XObject" => Object::Dictionary(self.xobjects),
            "Properties" => Object::Dictionary(self.properties),
            "ExtGState" => self.states.clone(),
        };
        self.doc
            .objects
            .insert(self.res_id, Object::Dictionary(res));
        let kids: Vec<Object> = self.pages.iter().map(|id| (*id).into()).collect();
        let n = kids.len() as i64;
        self.doc.objects.insert(
            self.pages_id,
            Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => n }),
        );
        let mut cat = dictionary! { "Type" => "Catalog", "Pages" => self.pages_id };
        cat.extend(&self.catalog);
        let cat = self.doc.add_object(cat);
        self.doc.trailer.set("Root", cat);
        let mut out = Vec::new();
        self.doc.save_to(&mut out).expect("written");
        out
    }
}

/// A line of text with `F1` at `size` at `(x, y)`.
pub fn text(x: f64, y: f64, size: f64, s: &str) -> String {
    format!("BT /F1 {size} Tf {x} {y} Td ({s}) Tj ET\n")
}

/// Reads with default limits.
pub fn read(bytes: &[u8]) -> pageon_pdf::Document {
    pageon_pdf::read(bytes, &Limits::default()).unwrap_or_else(|e| panic!("{e}"))
}

/// Each block of every page as `KIND: text`.
pub fn blocks(doc: &pageon_pdf::Document) -> Vec<String> {
    doc.pages
        .iter()
        .flat_map(|p| &p.blocks)
        .map(|b| {
            let kind = match b {
                Block::Heading(n, _) => format!("H{n}"),
                Block::Paragraph(_) => "P".into(),
                Block::Item(_) => "LI".into(),
                Block::Table(_) => "TABLE".into(),
                Block::Figure(_) => "FIG".into(),
                Block::Hidden(_) => "HIDDEN".into(),
            };
            format!("{kind}: {}", b.text())
        })
        .collect()
}

/// Every visible block's text, joined.
pub fn visible(doc: &pageon_pdf::Document) -> String {
    doc.pages
        .iter()
        .flat_map(|p| &p.blocks)
        .filter(|b| !matches!(b, Block::Hidden(_)))
        .map(Block::text)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Every hidden block's text, joined.
pub fn hidden(doc: &pageon_pdf::Document) -> String {
    doc.pages
        .iter()
        .flat_map(|p| &p.blocks)
        .filter(|b| matches!(b, Block::Hidden(_)))
        .map(Block::text)
        .collect::<Vec<_>>()
        .join("\n")
}
