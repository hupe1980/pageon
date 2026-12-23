//! The structure tree of a tagged PDF: its blocks in the author's order, each pointing at the
//! marked content that draws it.

use std::collections::{HashMap, HashSet};

use lopdf::{Dictionary, Document, Object, ObjectId};

use crate::obj::{get, get_dict, name, resolve, text};

/// Structure elements read at most; a larger tree is not used.
const MAX_NODES: usize = 200_000;

/// Marked content on a page: `(page, MCID)`.
pub(crate) type Mc = (ObjectId, i64);

/// A piece of a block's content.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Seg {
    /// The glyphs of one marked-content sequence.
    Mc(Mc),
    /// `/ActualText` standing for the marked content listed.
    Text(String, Vec<Mc>),
}

/// What a block is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Heading(u8),
    Paragraph,
    Item,
    Figure,
    Table,
}

/// A block of the tree, in order.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Node {
    pub(crate) kind: Kind,
    pub(crate) content: Vec<Seg>,
    /// A figure's or formula's `/Alt`.
    pub(crate) alt: Option<String>,
    /// A table's rows of cells.
    pub(crate) rows: Vec<Vec<Vec<Seg>>>,
}

enum Role {
    Block(Kind),
    TableRow,
    Cell,
    Container,
    Inline,
}

fn role(r: &[u8]) -> Option<Role> {
    use Kind::*;
    Some(match r {
        b"Title" | b"H1" => Role::Block(Heading(1)),
        b"H2" => Role::Block(Heading(2)),
        b"H3" => Role::Block(Heading(3)),
        b"H4" => Role::Block(Heading(4)),
        b"H5" => Role::Block(Heading(5)),
        b"H6" => Role::Block(Heading(6)),
        b"H" => Role::Block(Heading(2)),
        b"P" | b"Caption" | b"Note" | b"FENote" | b"BlockQuote" | b"Code" | b"Index"
        | b"BibEntry" => Role::Block(Paragraph),
        b"LI" | b"TOCI" => Role::Block(Item),
        b"Figure" | b"Formula" => Role::Block(Figure),
        b"Table" => Role::Block(Table),
        b"TR" => Role::TableRow,
        b"TH" | b"TD" => Role::Cell,
        b"Document" | b"DocumentFragment" | b"Part" | b"Art" | b"Sect" | b"Div" | b"Aside"
        | b"L" | b"TOC" | b"NonStruct" | b"Private" | b"THead" | b"TBody" | b"TFoot" | b"Lbl"
        | b"LBody" => Role::Container,
        b"Span" | b"Quote" | b"Link" | b"Annot" | b"Reference" | b"Em" | b"Strong" | b"Sub"
        | b"Ruby" | b"Warichu" | b"RB" | b"RT" | b"RP" | b"WT" | b"WP" | b"Form" => Role::Inline,
        _ => return None,
    })
}

struct Walk<'a> {
    doc: &'a Document,
    role_map: Option<&'a Dictionary>,
    depth_limit: usize,
    seen: HashSet<ObjectId>,
    nodes: usize,
    /// The tree is unusable (a cycle, too deep, too large).
    broken: bool,
    out: Vec<Node>,
}

impl<'a> Walk<'a> {
    fn role_of(&self, d: &Dictionary) -> Option<Role> {
        let mut r = get(self.doc, d, b"S").and_then(name)?;
        for _ in 0..8 {
            if let Some(x) = role(r) {
                return Some(x);
            }
            r = self
                .role_map
                .and_then(|m| get(self.doc, m, r))
                .and_then(name)?;
        }
        None
    }

    /// The struct element dictionaries and content of `/K`, in order.
    fn kids(
        &mut self,
        d: &'a Dictionary,
        page: Option<ObjectId>,
        f: &mut dyn FnMut(&mut Self, Kid<'a>),
    ) {
        let doc = self.doc;
        let page = d
            .get(b"Pg")
            .ok()
            .and_then(|o| o.as_reference().ok())
            .or(page);
        let ks: Vec<&Object> = match d.get(b"K").ok() {
            Some(Object::Array(a)) => a.iter().collect(),
            Some(o) => match resolve(doc, o) {
                Object::Array(a) => a.iter().collect(),
                _ => vec![o],
            },
            None => Vec::new(),
        };
        for k in ks {
            let id = k.as_reference().ok();
            match resolve(doc, k) {
                Object::Integer(mcid) => {
                    if let Some(p) = page {
                        f(self, Kid::Mc((p, *mcid)));
                    }
                }
                Object::Dictionary(kd) => match get(doc, kd, b"Type").and_then(name) {
                    Some(b"MCR") => {
                        let p = kd
                            .get(b"Pg")
                            .ok()
                            .and_then(|o| o.as_reference().ok())
                            .or(page);
                        // Marked content in a form XObject (`/Stm`) is not addressed by MCID
                        // on the page: left to the untagged remainder.
                        if kd.get(b"Stm").is_err()
                            && let (Some(p), Some(Object::Integer(m))) = (p, get(doc, kd, b"MCID"))
                        {
                            f(self, Kid::Mc((p, *m)));
                        }
                    }
                    Some(b"OBJR") => {}
                    _ => {
                        if let Some(id) = id
                            && !self.seen.insert(id)
                        {
                            self.broken = true;
                            continue;
                        }
                        self.nodes += 1;
                        if self.nodes > MAX_NODES {
                            self.broken = true;
                            return;
                        }
                        f(self, Kid::Elem(kd, page));
                    }
                },
                _ => {}
            }
        }
    }

    /// All content under `d`, `/ActualText` standing in for what it covers.
    fn content(
        &mut self,
        d: &'a Dictionary,
        page: Option<ObjectId>,
        depth: usize,
        out: &mut Vec<Seg>,
    ) {
        if depth > self.depth_limit {
            self.broken = true;
            return;
        }
        if let Some(t) = get(self.doc, d, b"ActualText").and_then(text) {
            let mut covered = Vec::new();
            self.content_plain(d, page, depth, &mut covered);
            out.push(Seg::Text(t, covered));
            return;
        }
        self.kids(d, page, &mut |w, k| match k {
            Kid::Mc(mc) => out.push(Seg::Mc(mc)),
            Kid::Elem(e, p) => w.content(e, p, depth + 1, out),
        });
    }

    fn content_plain(
        &mut self,
        d: &'a Dictionary,
        page: Option<ObjectId>,
        depth: usize,
        out: &mut Vec<Mc>,
    ) {
        if depth > self.depth_limit {
            self.broken = true;
            return;
        }
        self.kids(d, page, &mut |w, k| match k {
            Kid::Mc(mc) => out.push(mc),
            Kid::Elem(e, p) => w.content_plain(e, p, depth + 1, out),
        });
    }

    fn rows(
        &mut self,
        d: &'a Dictionary,
        page: Option<ObjectId>,
        depth: usize,
        rows: &mut Vec<Vec<Vec<Seg>>>,
    ) {
        if depth > self.depth_limit {
            self.broken = true;
            return;
        }
        self.kids(d, page, &mut |w, k| {
            let Kid::Elem(e, p) = k else { return };
            match w.role_of(e) {
                Some(Role::TableRow) => {
                    let mut row = Vec::new();
                    w.kids(e, p, &mut |w, k| match k {
                        Kid::Elem(c, cp) => {
                            let mut cell = Vec::new();
                            w.content(c, cp, depth + 2, &mut cell);
                            row.push(cell);
                        }
                        Kid::Mc(mc) => row.push(vec![Seg::Mc(mc)]),
                    });
                    rows.push(row);
                }
                _ => w.rows(e, p, depth + 1, rows),
            }
        });
    }

    fn walk(&mut self, d: &'a Dictionary, page: Option<ObjectId>, depth: usize) {
        if depth > self.depth_limit {
            self.broken = true;
            return;
        }
        // Content sitting directly in a container reads as a paragraph of its own.
        let mut loose: Vec<Seg> = Vec::new();
        self.kids(d, page, &mut |w, k| {
            let (e, p) = match k {
                Kid::Mc(mc) => {
                    loose.push(Seg::Mc(mc));
                    return;
                }
                Kid::Elem(e, p) => (e, p),
            };
            let role = w.role_of(e);
            if matches!(role, Some(Role::Inline)) {
                w.content(e, p, depth + 1, &mut loose);
                return;
            }
            w.flush(&mut loose);
            match role {
                Some(Role::Block(Kind::Table)) => {
                    let mut rows = Vec::new();
                    w.rows(e, p, depth + 1, &mut rows);
                    w.out.push(Node {
                        kind: Kind::Table,
                        content: Vec::new(),
                        alt: None,
                        rows,
                    });
                }
                Some(Role::Block(kind)) => {
                    let mut content = Vec::new();
                    w.content(e, p, depth + 1, &mut content);
                    let alt = (kind == Kind::Figure)
                        .then(|| get(w.doc, e, b"Alt").and_then(text))
                        .flatten()
                        .filter(|a| !a.trim().is_empty());
                    w.out.push(Node {
                        kind,
                        content,
                        alt,
                        rows: Vec::new(),
                    });
                }
                Some(Role::TableRow | Role::Cell) | Some(Role::Container) | None => {
                    w.walk(e, p, depth + 1)
                }
                Some(Role::Inline) => {}
            }
        });
        self.flush(&mut loose);
    }

    fn flush(&mut self, loose: &mut Vec<Seg>) {
        if !loose.is_empty() {
            self.out.push(Node {
                kind: Kind::Paragraph,
                content: std::mem::take(loose),
                alt: None,
                rows: Vec::new(),
            });
        }
    }
}

enum Kid<'a> {
    Mc(Mc),
    Elem(&'a Dictionary, Option<ObjectId>),
}

/// The document's structure blocks in order, or `None` without a usable tree.
pub(crate) fn read(doc: &Document, depth_limit: usize) -> Option<Vec<Node>> {
    let cat = doc.catalog().ok()?;
    let root = get_dict(doc, cat, b"StructTreeRoot")?;
    let mut w = Walk {
        doc,
        role_map: get_dict(doc, root, b"RoleMap"),
        depth_limit,
        seen: HashSet::new(),
        nodes: 0,
        broken: false,
        out: Vec::new(),
    };
    w.walk(root, None, 0);
    (!w.broken && !w.out.is_empty()).then_some(w.out)
}

/// Every marked-content id a block list uses, for coverage checks.
pub(crate) fn used(nodes: &[Node]) -> HashMap<Mc, usize> {
    let mut out = HashMap::new();
    let mut add = |segs: &[Seg], i: usize| {
        for s in segs {
            match s {
                Seg::Mc(mc) => {
                    out.entry(*mc).or_insert(i);
                }
                Seg::Text(_, mcs) => {
                    for mc in mcs {
                        out.entry(*mc).or_insert(i);
                    }
                }
            }
        }
    };
    for (i, n) in nodes.iter().enumerate() {
        add(&n.content, i);
        for row in &n.rows {
            for cell in row {
                add(cell, i);
            }
        }
    }
    out
}
