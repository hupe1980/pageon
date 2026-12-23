//! Tagged PDFs read in the author's structure order (US2), on PDFs built in the test.

mod common;

use common::{Builder, blocks, read};
use lopdf::{Dictionary, Object, ObjectId, dictionary};

/// Content drawn in an order unlike the reading order, with MCIDs 0–9 and an artifact.
const CONTENT: &str = "\
/P << /MCID 0 >> BDC BT /F1 12 Tf 72 600 Td (Second paragraph) Tj ET EMC
/H1 << /MCID 1 >> BDC BT /F2 20 Tf 72 700 Td (Title) Tj ET EMC
/LBody << /MCID 2 >> BDC BT /F1 12 Tf 90 560 Td (Point one) Tj ET EMC
/Artifact BMC BT /F1 9 Tf 300 30 Td (7) Tj ET EMC
/TD << /MCID 4 >> BDC BT /F1 12 Tf 72 500 Td (A) Tj ET EMC
/TD << /MCID 5 >> BDC BT /F1 12 Tf 200 500 Td (B) Tj ET EMC
/TD << /MCID 6 >> BDC BT /F1 12 Tf 72 480 Td (1) Tj ET EMC
/TD << /MCID 7 >> BDC BT /F1 12 Tf 200 480 Td (2) Tj ET EMC
/Figure << /MCID 8 >> BDC 0 0 1 rg 72 380 100 60 re f EMC
/Span << /MCID 9 >> BDC BT /F1 12 Tf 72 340 Td (xyz) Tj ET EMC
";

struct Tree<'a> {
    b: &'a mut Builder,
    page: ObjectId,
}

impl Tree<'_> {
    fn elem(&mut self, role: &str, kids: Vec<Object>, extra: Dictionary) -> ObjectId {
        let mut d =
            dictionary! { "Type" => "StructElem", "S" => role, "Pg" => self.page, "K" => kids };
        d.extend(&extra);
        self.b.doc.add_object(d)
    }
}

fn tagged(role_map: Option<Dictionary>, broken: bool) -> Vec<u8> {
    let mut b = Builder::new();
    let page = b.page(CONTENT);
    let mut t = Tree { b: &mut b, page };
    let none = Dictionary::new;
    let h1 = t.elem(
        if role_map.is_some() { "Heading1" } else { "H1" },
        vec![1.into()],
        none(),
    );
    let p = t.elem("P", vec![0.into()], none());
    let lbody = t.elem("LBody", vec![2.into()], none());
    let li = t.elem("LI", vec![lbody.into()], none());
    let l = t.elem("L", vec![li.into()], none());
    let cells: Vec<ObjectId> = (4..8)
        .map(|m| t.elem("TD", vec![m.into()], none()))
        .collect();
    let tr1 = t.elem("TR", vec![cells[0].into(), cells[1].into()], none());
    let tr2 = t.elem("TR", vec![cells[2].into(), cells[3].into()], none());
    let table = t.elem("Table", vec![tr1.into(), tr2.into()], none());
    let fig = t.elem(
        "Figure",
        vec![8.into()],
        dictionary! { "Alt" => Object::string_literal("Chart of sales") },
    );
    let span = t.elem(
        "Span",
        vec![9.into()],
        dictionary! { "ActualText" => Object::string_literal("replacement") },
    );
    let p2 = t.elem("P", vec![span.into()], none());
    let doc_elem = t.elem(
        "Document",
        vec![
            h1.into(),
            p.into(),
            l.into(),
            table.into(),
            fig.into(),
            p2.into(),
        ],
        none(),
    );
    if broken && let Ok(Object::Dictionary(d)) = b.doc.get_object_mut(p) {
        // The paragraph lists its own document element as a child: a cycle.
        d.set("K", vec![0.into(), doc_elem.into()]);
    }
    let mut root = dictionary! { "Type" => "StructTreeRoot", "K" => doc_elem };
    if let Some(m) = role_map {
        root.set("RoleMap", m);
    }
    let root = b.doc.add_object(root);
    b.catalog.set("StructTreeRoot", root);
    b.catalog.set("MarkInfo", dictionary! { "Marked" => true });
    b.finish()
}

#[test]
fn structure_order_roles_tables_figures_and_artifacts() {
    let d = read(&tagged(None, false));
    assert!(d.tagged);
    assert_eq!(
        blocks(&d),
        [
            "H1: Title",
            "P: Second paragraph",
            "LI: Point one",
            "TABLE: A | B\n1 | 2",
            "FIG: Chart of sales",
            "P: replacement",
        ]
    );
    let furniture: Vec<String> = d.pages[0].furniture.iter().map(pageon_pdf::plain).collect();
    assert_eq!(furniture, ["7"]);
}

#[test]
fn custom_roles_follow_the_role_map() {
    let d = read(&tagged(Some(dictionary! { "Heading1" => "H1" }), false));
    assert_eq!(blocks(&d)[0], "H1: Title");
}

#[test]
fn a_broken_tree_falls_back_to_the_layout() {
    let d = read(&tagged(None, true));
    assert!(!d.tagged);
    let all = blocks(&d).join("\n");
    for s in ["Title", "Second paragraph", "Point one", "xyz"] {
        assert!(all.contains(s), "{s}: {all}");
    }
    // In layout order, the title (top of the page) comes first.
    assert!(blocks(&d)[0].contains("Title"), "{all}");
}
