//! The content stream interpreter: graphics and text state, form XObjects, marked content.
//! It turns a page into glyphs placed on the page as a reader sees it (y up, origin at the
//! page box's lower left, `/Rotate` applied).

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, Document, Object, ObjectId};

use crate::font::Font;
use crate::model::{Cut, Limits};
use crate::obj::{dict, get, get_dict, name, num, rect, resolve, stream_bytes, text, wasted};

/// An affine matrix `[a b c d e f]`.
pub(crate) type Matrix = [f64; 6];

const IDENTITY: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// `m` then `n`.
pub(crate) fn mul(m: &Matrix, n: &Matrix) -> Matrix {
    [
        m[0] * n[0] + m[1] * n[2],
        m[0] * n[1] + m[1] * n[3],
        m[2] * n[0] + m[3] * n[2],
        m[2] * n[1] + m[3] * n[3],
        m[4] * n[0] + m[5] * n[2] + n[4],
        m[4] * n[1] + m[5] * n[3] + n[5],
    ]
}

pub(crate) fn apply(m: &Matrix, x: f64, y: f64) -> (f64, f64) {
    (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
}

/// One shown glyph.
#[derive(Debug, Clone)]
pub(crate) struct Glyph {
    /// Left and right edge, baseline, and size in page units.
    pub(crate) x0: f64,
    pub(crate) x1: f64,
    pub(crate) y: f64,
    pub(crate) size: f64,
    pub(crate) text: Rc<str>,
    pub(crate) bold: bool,
    /// Not shown: invisible mode, microscopic, off the page, white on nothing, hidden layer.
    pub(crate) hidden: bool,
    /// Not on a horizontal baseline.
    pub(crate) rotated: bool,
    /// The innermost marked-content id, with the page's index.
    pub(crate) mcid: Option<i64>,
    /// Inside an `/Artifact` sequence.
    pub(crate) artifact: bool,
}

/// A page's glyphs and what the reader needs besides.
#[derive(Debug, Default)]
pub(crate) struct PageGlyphs {
    pub(crate) glyphs: Vec<Glyph>,
    pub(crate) width: f64,
    pub(crate) height: f64,
    pub(crate) cut: Option<Cut>,
    /// Link annotations: their rectangle on the page and target.
    pub(crate) links: Vec<([f64; 4], String)>,
}

#[derive(Clone)]
struct GState {
    ctm: Matrix,
    font: Option<Rc<Font>>,
    size: f64,
    char_spacing: f64,
    word_spacing: f64,
    scale: f64,
    leading: f64,
    rise: f64,
    mode: i64,
    fill_white: bool,
    stroke_white: bool,
    /// Fully transparent (`/ca 0`, `/CA 0`).
    fill_clear: bool,
    stroke_clear: bool,
    /// The box the clip paths leave.
    clip: Option<[f64; 4]>,
}

struct Marked {
    mcid: Option<i64>,
    artifact: bool,
    hidden: bool,
    actual: Option<String>,
    start: usize,
}

/// Painted areas kept exactly, for each page.
const PAINTED: usize = 4096;
/// Cells on a side of the grid that keeps the rest.
const GRID: usize = 64;

/// Interprets the pages of one document; fonts are shared across pages.
pub(crate) struct Interp<'a> {
    doc: &'a Document,
    limits: &'a Limits,
    fonts: HashMap<usize, Rc<Font>>,
    /// Optional content groups that are off by default.
    off: HashSet<ObjectId>,
}

/// One page's interpretation.
struct Run<'a, 'b> {
    it: &'b mut Interp<'a>,
    base: Matrix,
    width: f64,
    height: f64,
    out: Vec<Glyph>,
    ops: usize,
    bytes: usize,
    cut: Option<Cut>,
    /// Painted areas (filled paths not white, images, shadings) for white-text checks.
    painted: Vec<[f64; 4]>,
    /// Where areas past [`PAINTED`] fell, on a grid over the page.
    later: Vec<bool>,
    path: Option<[f64; 4]>,
    /// The path is a clip from the next painting operator on (`W`).
    clips: bool,
    marked: Vec<Marked>,
    forms: Vec<ObjectId>,
}

/// The nearest inherited page attribute.
fn inherited<'a>(doc: &'a Document, page: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
    let mut d = page;
    for _ in 0..32 {
        if let Some(o) = get(doc, d, key) {
            return Some(o);
        }
        d = get_dict(doc, d, b"Parent")?;
    }
    None
}

fn is_white(c: &[f64]) -> bool {
    match c.len() {
        1 | 3 => c.iter().all(|v| *v >= 0.98),
        4 => c.iter().all(|v| *v <= 0.02),
        _ => false,
    }
}

fn operand_nums(ops: &[Object]) -> Vec<f64> {
    ops.iter().filter_map(num).collect()
}

impl<'a> Interp<'a> {
    pub(crate) fn new(doc: &'a Document, limits: &'a Limits) -> Interp<'a> {
        let off = doc
            .catalog()
            .ok()
            .and_then(|c| get_dict(doc, c, b"OCProperties"))
            .and_then(|p| get_dict(doc, p, b"D"))
            .and_then(|d| match get(doc, d, b"OFF") {
                Some(Object::Array(a)) => {
                    Some(a.iter().filter_map(|o| o.as_reference().ok()).collect())
                }
                _ => None,
            })
            .unwrap_or_default();
        Interp {
            doc,
            limits,
            fonts: HashMap::new(),
            off,
        }
    }

    /// Reads one page's glyphs and links.
    pub(crate) fn page(&mut self, id: ObjectId) -> PageGlyphs {
        let doc = self.doc;
        let Ok(page) = doc.get_dictionary(id) else {
            return PageGlyphs {
                cut: Some(Cut::Malformed),
                ..PageGlyphs::default()
            };
        };
        let bx = inherited(doc, page, b"CropBox")
            .and_then(|o| rect(doc, o))
            .or_else(|| inherited(doc, page, b"MediaBox").and_then(|o| rect(doc, o)))
            .unwrap_or([0.0, 0.0, 612.0, 792.0]);
        let (w, h) = (bx[2] - bx[0], bx[3] - bx[1]);
        let rotate = inherited(doc, page, b"Rotate")
            .and_then(num)
            .map_or(0, |r| ((r as i64 % 360) + 360) % 360);
        let shift = [1.0, 0.0, 0.0, 1.0, -bx[0], -bx[1]];
        let (turn, width, height) = match rotate {
            90 => ([0.0, -1.0, 1.0, 0.0, 0.0, w], h, w),
            180 => ([-1.0, 0.0, 0.0, -1.0, w, h], w, h),
            270 => ([0.0, 1.0, -1.0, 0.0, h, 0.0], h, w),
            _ => (IDENTITY, w, h),
        };
        let base = mul(&shift, &turn);
        let resources = inherited(doc, page, b"Resources").and_then(|o| dict(doc, o));
        let mut run = Run {
            it: self,
            base,
            width,
            height,
            out: Vec::new(),
            ops: 0,
            bytes: 0,
            cut: None,
            painted: Vec::new(),
            later: Vec::new(),
            path: None,
            clips: false,
            marked: Vec::new(),
            forms: Vec::new(),
        };
        let mut content = Vec::new();
        let streams: Vec<&Object> = match page.get(b"Contents").ok().map(|o| resolve(doc, o)) {
            Some(Object::Array(a)) => a.iter().collect(),
            Some(o) => vec![o],
            None => Vec::new(),
        };
        for s in streams {
            let left = run.it.limits.content_bytes.saturating_sub(run.bytes);
            match stream_bytes(doc, s, left) {
                Some(b) => {
                    run.bytes += b.len() + 1;
                    content.extend_from_slice(&b);
                    content.push(b'\n');
                }
                None if matches!(resolve(doc, s), Object::Stream(_)) => {
                    run.bytes += wasted(doc, s, left);
                    run.cut.get_or_insert(Cut::ContentBytes);
                }
                None => {}
            }
        }
        let mut gs = GState {
            ctm: IDENTITY,
            font: None,
            size: 0.0,
            char_spacing: 0.0,
            word_spacing: 0.0,
            scale: 1.0,
            leading: 0.0,
            rise: 0.0,
            mode: 0,
            fill_white: false,
            stroke_white: false,
            fill_clear: false,
            stroke_clear: false,
            clip: None,
        };
        run.content(&content, resources, &mut gs);
        let links = links(doc, page, &base);
        PageGlyphs {
            glyphs: run.out,
            width,
            height,
            cut: run.cut,
            links,
        }
    }

    fn font(&mut self, resources: Option<&Dictionary>, key: &[u8]) -> Option<Rc<Font>> {
        let doc = self.doc;
        let o = resources
            .and_then(|r| get_dict(doc, r, b"Font"))
            .and_then(|f| f.get(key).ok())?;
        let k = match o {
            Object::Reference((n, g)) => (*n as usize) << 16 | *g as usize,
            o => std::ptr::from_ref(o) as usize,
        };
        if let Some(f) = self.fonts.get(&k) {
            return Some(f.clone());
        }
        let d = dict(doc, o)?;
        let f = Rc::new(Font::new(doc, d));
        self.fonts.insert(k, f.clone());
        Some(f)
    }
}

/// Link annotations with an `http(s)` URI, their rectangles on the page.
fn links(doc: &Document, page: &Dictionary, base: &Matrix) -> Vec<([f64; 4], String)> {
    let mut out = Vec::new();
    let Some(Object::Array(annots)) = get(doc, page, b"Annots") else {
        return out;
    };
    for a in annots.iter().take(2000) {
        let Some(a) = dict(doc, a) else { continue };
        if get(doc, a, b"Subtype").and_then(name) != Some(b"Link") {
            continue;
        }
        let Some(uri) = get_dict(doc, a, b"A")
            .and_then(|act| get(doc, act, b"URI"))
            .and_then(|u| match u {
                Object::String(b, _) => Some(String::from_utf8_lossy(b).trim().to_string()),
                _ => None,
            })
        else {
            continue;
        };
        let Some(r) = a.get(b"Rect").ok().and_then(|o| rect(doc, o)) else {
            continue;
        };
        if !crate::safe_link(&uri) {
            continue;
        }
        let (x0, y0) = apply(base, r[0], r[1]);
        let (x1, y1) = apply(base, r[2], r[3]);
        out.push(([x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)], uri));
    }
    out
}

impl Run<'_, '_> {
    fn content(&mut self, bytes: &[u8], resources: Option<&Dictionary>, gs: &mut GState) {
        let mut stack: Vec<GState> = Vec::new();
        let mut tm = IDENTITY;
        let mut tlm = IDENTITY;
        for op in Content::decode_iter(bytes) {
            if self.cut.is_some_and(|c| c != Cut::ContentBytes) {
                return;
            }
            self.ops += 1;
            if self.ops > self.it.limits.operators {
                self.cut = Some(Cut::Operators);
                return;
            }
            let Ok(Operation { operator, operands }) = op else {
                self.cut.get_or_insert(Cut::Malformed);
                return;
            };
            let n = operand_nums(&operands);
            match operator.as_str() {
                "q" => {
                    if stack.len() < 256 {
                        stack.push(gs.clone());
                    }
                }
                "Q" => {
                    if let Some(s) = stack.pop() {
                        *gs = s;
                    }
                }
                "cm" if n.len() == 6 => {
                    gs.ctm = mul(&[n[0], n[1], n[2], n[3], n[4], n[5]], &gs.ctm);
                }
                "BT" => {
                    tm = IDENTITY;
                    tlm = IDENTITY;
                }
                "Tf" => {
                    gs.font = operands
                        .first()
                        .and_then(name)
                        .and_then(|k| self.it.font(resources, k));
                    gs.size = n.first().copied().unwrap_or(0.0);
                }
                "Tc" => gs.char_spacing = n.first().copied().unwrap_or(0.0),
                "Tw" => gs.word_spacing = n.first().copied().unwrap_or(0.0),
                "Tz" => gs.scale = n.first().copied().unwrap_or(100.0) / 100.0,
                "TL" => gs.leading = n.first().copied().unwrap_or(0.0),
                "Ts" => gs.rise = n.first().copied().unwrap_or(0.0),
                "Tr" => gs.mode = n.first().copied().unwrap_or(0.0) as i64,
                "Td" | "TD" if n.len() == 2 => {
                    if operator == "TD" {
                        gs.leading = -n[1];
                    }
                    tlm = mul(&[1.0, 0.0, 0.0, 1.0, n[0], n[1]], &tlm);
                    tm = tlm;
                }
                "Tm" if n.len() == 6 => {
                    tlm = [n[0], n[1], n[2], n[3], n[4], n[5]];
                    tm = tlm;
                }
                "T*" => {
                    tlm = mul(&[1.0, 0.0, 0.0, 1.0, 0.0, -gs.leading], &tlm);
                    tm = tlm;
                }
                "Tj" | "'" | "\"" => {
                    if operator != "Tj" {
                        if operator == "\"" && n.len() >= 2 {
                            gs.word_spacing = n[0];
                            gs.char_spacing = n[1];
                        }
                        tlm = mul(&[1.0, 0.0, 0.0, 1.0, 0.0, -gs.leading], &tlm);
                        tm = tlm;
                    }
                    if let Some(Object::String(s, _)) = operands.last() {
                        self.show(s, gs, &mut tm);
                    }
                }
                "TJ" => {
                    if let Some(Object::Array(parts)) = operands.first() {
                        for p in parts {
                            match p {
                                Object::String(s, _) => self.show(s, gs, &mut tm),
                                p => {
                                    if let Some(adj) = num(p) {
                                        let tx = -adj / 1000.0 * gs.size * gs.scale;
                                        tm = mul(&[1.0, 0.0, 0.0, 1.0, tx, 0.0], &tm);
                                    }
                                }
                            }
                        }
                    }
                }
                "g" | "rg" | "k" => gs.fill_white = is_white(&n),
                "G" | "RG" | "K" => gs.stroke_white = is_white(&n),
                "sc" | "scn" => gs.fill_white = is_white(&n) && operands.len() == n.len(),
                "SC" | "SCN" => gs.stroke_white = is_white(&n) && operands.len() == n.len(),
                "cs" => gs.fill_white = false,
                "CS" => gs.stroke_white = false,
                "re" if n.len() == 4 => {
                    let pts = [
                        (n[0], n[1]),
                        (n[0] + n[2], n[1]),
                        (n[0], n[1] + n[3]),
                        (n[0] + n[2], n[1] + n[3]),
                    ];
                    for (x, y) in pts {
                        self.extend_path(gs, x, y);
                    }
                }
                "m" | "l" if n.len() == 2 => self.extend_path(gs, n[0], n[1]),
                "c" | "v" | "y" if n.len() >= 4 => {
                    for p in n.chunks(2) {
                        if let [x, y] = p {
                            self.extend_path(gs, *x, *y);
                        }
                    }
                }
                "gs" => self.ext_state(resources, operands.first().and_then(name), gs),
                "W" | "W*" => self.clips = true,
                "f" | "F" | "f*" | "B" | "B*" | "b" | "b*" => {
                    if let Some(r) = self.end_path(gs)
                        && !gs.fill_white
                        && !gs.fill_clear
                    {
                        self.paint(r);
                    }
                }
                "n" | "S" | "s" => {
                    self.end_path(gs);
                }
                "sh" => self.paint([0.0, 0.0, self.width, self.height]),
                "BI" => self.paint_unit(gs),
                "Do" => {
                    if let Some(k) = operands.first().and_then(name) {
                        self.xobject(resources, k, gs);
                    }
                }
                "BMC" | "BDC" => self.begin_marked(&operator, &operands, resources),
                "EMC" => self.end_marked(),
                _ => {}
            }
        }
    }

    fn extend_path(&mut self, gs: &GState, x: f64, y: f64) {
        let (x, y) = apply(&mul(&gs.ctm, &self.base), x, y);
        let r = self.path.get_or_insert([x, y, x, y]);
        *r = [r[0].min(x), r[1].min(y), r[2].max(x), r[3].max(y)];
    }

    /// Ends the path, clipping with it when `W` came before.
    fn end_path(&mut self, gs: &mut GState) -> Option<[f64; 4]> {
        let path = self.path.take();
        if std::mem::take(&mut self.clips)
            && let Some(r) = path
        {
            gs.clip = Some(gs.clip.map_or(r, |c| {
                [
                    c[0].max(r[0]),
                    c[1].max(r[1]),
                    c[2].min(r[2]),
                    c[3].min(r[3]),
                ]
            }));
        }
        path
    }

    /// An `ExtGState`'s alphas.
    fn ext_state(&self, resources: Option<&Dictionary>, key: Option<&[u8]>, gs: &mut GState) {
        let doc = self.it.doc;
        let state = key.and_then(|k| {
            resources
                .and_then(|r| get_dict(doc, r, b"ExtGState"))
                .and_then(|x| get_dict(doc, x, k))
        });
        let alpha = |k: &[u8]| state.and_then(|d| get(doc, d, k)).and_then(num);
        if let Some(a) = alpha(b"ca") {
            gs.fill_clear = a <= 0.02;
        }
        if let Some(a) = alpha(b"CA") {
            gs.stroke_clear = a <= 0.02;
        }
    }

    fn paint(&mut self, r: [f64; 4]) {
        if self.painted.len() < PAINTED {
            self.painted.push(r);
            return;
        }
        // Past the bound the areas are kept coarsely.
        self.later.resize(GRID * GRID, false);
        let cell = |v: f64, size: f64| ((v / size.max(1.0) * GRID as f64) as usize).min(GRID - 1);
        for y in cell(r[1], self.height)..=cell(r[3], self.height) {
            for x in cell(r[0], self.width)..=cell(r[2], self.width) {
                self.later[y * GRID + x] = true;
            }
        }
    }

    /// Whether anything was painted at a point of the page.
    fn is_painted(&self, x: f64, y: f64) -> bool {
        let inside = |r: &[f64; 4]| x >= r[0] && x <= r[2] && y >= r[1] && y <= r[3];
        let cell = |v: f64, size: f64| ((v / size.max(1.0) * GRID as f64) as usize).min(GRID - 1);
        self.later
            .get(cell(y, self.height) * GRID + cell(x, self.width))
            .is_some_and(|&p| p)
            || self.painted.iter().any(inside)
    }

    fn paint_unit(&mut self, gs: &GState) {
        let m = mul(&gs.ctm, &self.base);
        let pts = [
            apply(&m, 0.0, 0.0),
            apply(&m, 1.0, 0.0),
            apply(&m, 0.0, 1.0),
            apply(&m, 1.0, 1.0),
        ];
        let (xs, ys): (Vec<f64>, Vec<f64>) = pts.into_iter().unzip();
        let min = |v: &[f64]| v.iter().copied().fold(f64::INFINITY, f64::min);
        let max = |v: &[f64]| v.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        self.paint([min(&xs), min(&ys), max(&xs), max(&ys)]);
    }

    fn xobject(&mut self, resources: Option<&Dictionary>, key: &[u8], gs: &mut GState) {
        let doc = self.it.doc;
        let Some(o) = resources
            .and_then(|r| get_dict(doc, r, b"XObject"))
            .and_then(|x| x.get(key).ok())
        else {
            return;
        };
        let id = o.as_reference().ok();
        let Object::Stream(s) = resolve(doc, o) else {
            return;
        };
        match get(doc, &s.dict, b"Subtype").and_then(name) {
            Some(b"Image") => self.paint_unit(gs),
            Some(b"Form") => {
                if self.forms.len() >= self.it.limits.xobject_depth {
                    self.cut = Some(Cut::Depth);
                    return;
                }
                if id.is_some_and(|id| self.forms.contains(&id)) {
                    return;
                }
                let left = self.it.limits.content_bytes.saturating_sub(self.bytes);
                let Some(bytes) = stream_bytes(doc, resolve(doc, o), left) else {
                    // Tried once, it counts: a form drawn again and again costs no more.
                    self.bytes += wasted(doc, o, left);
                    self.cut.get_or_insert(Cut::ContentBytes);
                    return;
                };
                self.bytes += bytes.len().max(1);
                let mut inner = gs.clone();
                if let Some(Object::Array(m)) = get(doc, &s.dict, b"Matrix") {
                    let m: Vec<f64> = m.iter().filter_map(|o| num(resolve(doc, o))).collect();
                    if m.len() == 6 {
                        inner.ctm = mul(&[m[0], m[1], m[2], m[3], m[4], m[5]], &inner.ctm);
                    }
                }
                let res = get_dict(doc, &s.dict, b"Resources").or(resources);
                self.forms.push(id.unwrap_or((0, 0)));
                let depth = self.marked.len();
                self.content(&bytes, res, &mut inner);
                // Marked content left open inside the form ends with it.
                while self.marked.len() > depth {
                    self.end_marked();
                }
                self.forms.pop();
            }
            _ => {}
        }
    }

    fn begin_marked(&mut self, op: &str, operands: &[Object], resources: Option<&Dictionary>) {
        let doc = self.it.doc;
        let tag = operands.first().and_then(name).unwrap_or_default();
        let (props, props_id) = match operands.get(1) {
            Some(Object::Dictionary(d)) if op == "BDC" => (Some(d), None),
            Some(Object::Name(k)) if op == "BDC" => {
                let o = resources
                    .and_then(|r| get_dict(doc, r, b"Properties"))
                    .and_then(|p| p.get(k).ok());
                (
                    o.and_then(|o| dict(doc, o)),
                    o.and_then(|o| o.as_reference().ok()),
                )
            }
            _ => (None, None),
        };
        let off = tag == b"OC" && props_id.is_some_and(|id| self.it.off.contains(&id));
        let mcid = props
            .and_then(|p| p.get(b"MCID").ok())
            .and_then(|o| match resolve(doc, o) {
                Object::Integer(i) => Some(*i),
                _ => None,
            });
        let actual = props
            .and_then(|p| get(doc, p, b"ActualText"))
            .and_then(text);
        if self.marked.len() < 256 {
            self.marked.push(Marked {
                mcid,
                artifact: tag == b"Artifact",
                hidden: off,
                actual,
                start: self.out.len(),
            });
        }
    }

    fn end_marked(&mut self) {
        let Some(m) = self.marked.pop() else { return };
        let Some(actual) = m.actual else { return };
        let covered = &self.out[m.start.min(self.out.len())..];
        // `/ActualText` replaces the glyphs it covers and takes their visibility; with
        // nothing covered it is not shown text.
        let Some(first) = covered.first().cloned() else {
            return;
        };
        let x0 = covered.iter().map(|g| g.x0).fold(f64::INFINITY, f64::min);
        let x1 = covered
            .iter()
            .map(|g| g.x1)
            .fold(f64::NEG_INFINITY, f64::max);
        let hidden = covered.iter().all(|g| g.hidden);
        self.out.truncate(m.start);
        self.out.push(Glyph {
            x0,
            x1,
            text: Rc::from(actual),
            hidden,
            ..first
        });
    }

    fn show(&mut self, s: &[u8], gs: &GState, tm: &mut Matrix) {
        let Some(font) = gs.font.clone() else {
            return;
        };
        let doc_hidden = self.marked.iter().any(|m| m.hidden);
        let artifact = self.marked.iter().any(|m| m.artifact);
        let mcid = self.marked.iter().rev().find_map(|m| m.mcid);
        let invisible = match gs.mode {
            3 | 7 => true,
            1 | 5 => gs.stroke_clear,
            2 | 6 => gs.fill_clear && gs.stroke_clear,
            _ => gs.fill_clear,
        };
        let white = match gs.mode {
            1 | 5 => gs.stroke_white,
            2 | 6 => gs.fill_white && gs.stroke_white,
            _ => gs.fill_white,
        };
        font.codes(s, |code| {
            if self.cut.is_some_and(|c| c != Cut::ContentBytes) {
                return;
            }
            let m = mul(&mul(tm, &gs.ctm), &self.base);
            let trm = mul(&[gs.size * gs.scale, 0.0, 0.0, gs.size, 0.0, gs.rise], &m);
            let (x0, y0) = apply(&trm, 0.0, 0.0);
            let (x1, y1) = apply(&trm, code.width, 0.0);
            let size = gs.size.abs() * m[2].hypot(m[3]);
            let rotated = m[1].abs() > m[0].abs() * 0.2 || m[0] <= 0.0;
            let tx = (code.width * gs.size
                + gs.char_spacing
                + if code.space { gs.word_spacing } else { 0.0 })
                * gs.scale;
            *tm = mul(&[1.0, 0.0, 0.0, 1.0, tx, 0.0], tm);
            let Some(text) = code.text else { return };
            if self.out.len() >= self.it.limits.glyphs {
                self.cut = Some(Cut::Glyphs);
                return;
            }
            let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0 + size * 0.3);
            let off_page = cx < 0.0 || cx > self.width || cy < 0.0 || cy > self.height;
            let on_nothing = white && !self.is_painted(cx, cy);
            // A clip drawn tightly around the text leaves it visible.
            let clipped = gs.clip.is_some_and(|c| {
                x1.max(x0) < c[0] || x0.min(x1) > c[2] || y0 + size < c[1] || y0 - size > c[3]
            });
            let (gx0, gx1, gy) = if rotated {
                (
                    x0.min(x1),
                    x0.max(x1).max(x0.min(x1) + size * 0.5),
                    y0.min(y1),
                )
            } else {
                (x0, x1.max(x0), y0)
            };
            self.out.push(Glyph {
                x0: gx0,
                x1: gx1,
                y: gy,
                size,
                text,
                bold: font.bold || gs.mode == 2,
                hidden: invisible || doc_hidden || size < 1.0 || off_page || on_nothing || clipped,
                rotated,
                mcid,
                artifact,
            });
        });
    }
}
