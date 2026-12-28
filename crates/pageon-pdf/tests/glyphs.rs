//! Every shown word, mapped to the right characters (US1), and hidden text kept hidden
//! (SR-002), on PDFs built in the test.

mod common;

use common::{Builder, blocks, hidden, read, text, visible};
use lopdf::{Object, Stream, dictionary};
use pageon_pdf::{Cut, Limits};

#[test]
fn text_in_form_xobjects_is_read_with_their_matrix() {
    let mut b = Builder::new();
    b.form(
        "Fm1",
        dictionary! { "Matrix" => vec![1.into(), 0.into(), 0.into(), 1.into(), 0.into(), (-100).into()] },
        "BT /F1 12 Tf 72 700 Td (Inside the figure) Tj ET",
    );
    b.page(&(text(72.0, 700.0, 12.0, "Body text") + "/Fm1 Do\n"));
    let d = read(&b.finish());
    assert_eq!(blocks(&d), ["P: Body text", "P: Inside the figure"]);
}

#[test]
fn a_form_that_draws_itself_ends_and_deep_nesting_is_cut() {
    let mut b = Builder::new();
    let id = b.form(
        "Self",
        dictionary! {},
        "BT /F1 12 Tf 72 600 Td (Once) Tj ET /Self Do",
    );
    // The form's own resources name itself.
    let res = dictionary! { "Font" => b.fonts.clone(), "XObject" => dictionary! { "Self" => id } };
    if let Ok(Object::Stream(s)) = b.doc.get_object_mut(id) {
        s.dict.set("Resources", res);
    }
    // A chain deeper than the bound.
    let mut next = None;
    for i in (0..20).rev() {
        let content = match next {
            Some(_) => format!("/D{} Do", i + 1),
            None => "BT /F1 12 Tf 72 500 Td (Deepest) Tj ET".to_string(),
        };
        let mut xo = dictionary! {};
        if let Some(n) = next {
            xo.set(format!("D{}", i + 1), n);
        }
        let d = dictionary! {
            "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "Resources" => dictionary! { "Font" => b.fonts.clone(), "XObject" => xo },
        };
        next = Some(b.doc.add_object(Stream::new(d, content.into_bytes())));
    }
    b.xobjects.set("D0", next.unwrap());
    b.page("/Self Do");
    b.page("/D0 Do");
    let d = read(&b.finish());
    assert_eq!(visible(&d).matches("Once").count(), 1, "{:?}", blocks(&d));
    assert_eq!(d.pages[1].cut, Some(Cut::Depth));
    assert!(!visible(&d).contains("Deepest"));
}

fn type0(to_unicode: Option<&str>, encoding: &str) -> (Builder, lopdf::Dictionary) {
    let mut b = Builder::new();
    let cid = b.doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "CIDFontType2", "BaseFont" => "ABCDEF+Noto",
        "CIDSystemInfo" => dictionary! { "Registry" => Object::string_literal("Adobe"), "Ordering" => Object::string_literal("Identity"), "Supplement" => 0 },
        "W" => vec![1.into(), vec![600.into(), 300.into(), 250.into()].into()],
        "DW" => 1000,
    });
    let mut f = dictionary! {
        "Type" => "Font", "Subtype" => "Type0", "BaseFont" => "ABCDEF+Noto", "Encoding" => encoding,
        "DescendantFonts" => vec![cid.into()],
    };
    if let Some(cmap) = to_unicode {
        let id = b
            .doc
            .add_object(Stream::new(dictionary! {}, cmap.as_bytes().to_vec()));
        f.set("ToUnicode", id);
    }
    (b, f)
}

#[test]
fn identity_h_reads_through_to_unicode_and_ucs2_reads_its_codes() {
    let cmap = "begincmap 1 begincodespacerange <0000> <FFFF> endcodespacerange \
                3 beginbfchar <0001> <0048> <0002> <0069> <0003> <0020> endbfchar endcmap";
    let (mut b, f) = type0(Some(cmap), "Identity-H");
    b.font("F3", f);
    b.page("BT /F3 12 Tf 72 700 Td <000100020003000100020002> Tj ET");
    assert_eq!(visible(&read(&b.finish())), "Hi Hii");

    let (mut b, f) = type0(None, "UniGB-UCS2-H");
    b.font("F3", f);
    b.page("BT /F3 12 Tf 72 700 Td <004800E90020> Tj ET");
    assert_eq!(visible(&read(&b.finish())), "Hé");
}

#[test]
fn differences_names_read_as_text() {
    let mut b = Builder::new();
    b.font(
        "F3",
        dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "XYZABC+CMR10",
            "FirstChar" => 65, "Widths" => vec![500.into(); 6],
            "Encoding" => dictionary! { "Type" => "Encoding", "Differences" => vec![
                65.into(), "uni00E9".into(), "f_i".into(), "a.sc".into(), "quotedblleft".into(), "fi".into(), "g17".into(),
            ]},
        },
    );
    b.page("BT /F3 12 Tf 72 700 Td (ABCDEF) Tj ET");
    // `fi` is spelled out; an unnamed glyph (`g17`) has no text.
    assert_eq!(visible(&read(&b.finish())), "éfia\u{201C}fi");
}

#[test]
fn tj_gaps_make_word_spaces_and_kerning_does_not() {
    let mut b = Builder::new();
    b.page("BT /F1 12 Tf 72 700 Td [(Hello) -300 (world) 20 (s) ( ) (W) 30 (ord)] TJ ET");
    assert_eq!(visible(&read(&b.finish())), "Hello worlds Word");
}

#[test]
fn hidden_text_stays_hidden() {
    let mut b = Builder::new();
    let ocg = b.doc.add_object(
        dictionary! { "Type" => "OCG", "Name" => Object::string_literal("Hidden layer") },
    );
    b.properties.set("OC1", ocg);
    b.catalog.set(
        "OCProperties",
        dictionary! { "OCGs" => vec![ocg.into()], "D" => dictionary! { "OFF" => vec![ocg.into()] } },
    );
    let content = [
        text(72.0, 700.0, 12.0, "Shown"),
        "q BT 3 Tr /F1 12 Tf 72 680 Td (Invisible mode) Tj ET Q\n".into(),
        text(72.0, 660.0, 0.5, "Microscopic"),
        text(-900.0, 640.0, 12.0, "Off the page"),
        "1 g BT /F1 12 Tf 72 620 Td (White on nothing) Tj ET 0 g\n".into(),
        "0 0 0.5 rg 60 590 300 30 re f 1 g BT /F1 12 Tf 72 600 Td (White on blue) Tj ET 0 g\n".into(),
        "/OC /OC1 BDC BT /F1 12 Tf 72 560 Td (In a hidden layer) Tj ET EMC\n".into(),
        "/Span << /ActualText (Secret words) >> BDC q BT 3 Tr /F1 12 Tf 72 540 Td (x) Tj ET Q EMC\n".into(),
        "/Span << /ActualText (Visible words) >> BDC BT /F1 12 Tf 72 520 Td (V1s1ble) Tj ET EMC\n".into(),
    ]
    .concat();
    b.page(&content);
    let d = read(&b.finish());
    let (v, h) = (visible(&d), hidden(&d));
    for s in ["Shown", "White on blue", "Visible words"] {
        assert!(v.contains(s), "{s} visible: {:?}", blocks(&d));
    }
    for s in [
        "Invisible mode",
        "Microscopic",
        "Off the page",
        "White on nothing",
        "In a hidden layer",
        "Secret words",
    ] {
        assert!(!v.contains(s), "{s} not visible: {:?}", blocks(&d));
        assert!(h.contains(s), "{s} kept as hidden: {:?}", blocks(&d));
    }
    assert!(!v.contains("V1s1ble"), "ActualText replaces what it covers");
}

/// Transparent text, text outside a clip and white text on a page with thousands of fills.
#[test]
fn text_nobody_can_see_is_hidden() {
    let mut b = Builder::new();
    b.states.set("Clear", dictionary! { "ca" => 0 });
    let content = [
        "q /Clear gs ".into(),
        text(72.0, 700.0, 12.0, "Transparent"),
        "Q q 300 300 50 50 re W n ".into(),
        text(72.0, 680.0, 12.0, "Outside the clip"),
        "Q q 60 650 300 30 re W n ".into(),
        text(72.0, 660.0, 12.0, "Inside the clip"),
        "Q 0 0 0.5 rg ".into(),
        "10 10 1 1 re f ".repeat(5000),
        "60 590 300 30 re f 1 g ".into(),
        text(72.0, 600.0, 12.0, "White on blue"),
        text(72.0, 400.0, 12.0, "White on nothing"),
    ]
    .concat();
    b.page(&content);
    let d = read(&b.finish());
    for s in ["Inside the clip", "White on blue"] {
        assert!(visible(&d).contains(s), "{s}: {:?}", blocks(&d));
    }
    for s in ["Transparent", "Outside the clip", "White on nothing"] {
        assert!(
            !visible(&d).contains(s) && hidden(&d).contains(s),
            "{s}: {:?}",
            blocks(&d)
        );
    }
}

/// A form too large to read is unpacked once, however often a page draws it.
#[test]
fn a_form_past_the_limit_is_tried_once() {
    let mut b = Builder::new();
    let id = b.form("Big", dictionary! {}, &" ".repeat(2 << 20));
    if let Ok(Object::Stream(s)) = b.doc.get_object_mut(id) {
        s.compress().unwrap();
        assert!(s.content.len() < 10_000);
    }
    b.page(&(text(72.0, 700.0, 12.0, "Before") + &"/Big Do ".repeat(100_000)));
    let limits = Limits {
        content_bytes: 1 << 20,
        ..Limits::default()
    };
    #[allow(clippy::disallowed_methods)] // the time is what is tested
    let start = std::time::Instant::now();
    let d = pageon_pdf::read(&b.finish(), &limits).unwrap();
    assert_eq!(d.pages[0].cut, Some(Cut::ContentBytes));
    assert!(visible(&d).contains("Before"));
    assert!(start.elapsed().as_secs() < 10, "{:?}", start.elapsed());
}

#[test]
fn operator_floods_are_cut() {
    let mut b = Builder::new();
    b.page(&(text(72.0, 700.0, 12.0, "Before the flood") + &"q Q ".repeat(5000)));
    let limits = Limits {
        operators: 1000,
        ..Limits::default()
    };
    let d = pageon_pdf::read(&b.finish(), &limits).unwrap();
    assert_eq!(d.pages[0].cut, Some(Cut::Operators));
    assert!(common::visible(&d).contains("Before the flood"));
}

#[test]
fn only_http_links_are_kept() {
    let mut b = Builder::new();
    let link = |b: &mut Builder, uri: &str, y: i64| {
        b.doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Link",
            "Rect" => vec![70.into(), y.into(), 300.into(), (y + 14).into()],
            "A" => dictionary! { "S" => "URI", "URI" => Object::string_literal(uri) },
        })
    };
    let a = link(&mut b, "https://shop.example/x", 698);
    let j = link(&mut b, "javascript:alert(1)", 678);
    let f = link(&mut b, "file:///etc/passwd", 658);
    b.page_with(
        &[
            text(72.0, 700.0, 12.0, "Shop"),
            text(72.0, 680.0, 12.0, "Script"),
            text(72.0, 660.0, 12.0, "File"),
        ]
        .concat(),
        dictionary! { "Annots" => vec![a.into(), j.into(), f.into()] },
    );
    let d = read(&b.finish());
    let runs: Vec<_> = d.pages[0]
        .blocks
        .iter()
        .flat_map(|b| match b {
            pageon_pdf::Block::Paragraph(t) => t.clone(),
            _ => Vec::new(),
        })
        .collect();
    let links: Vec<_> = runs.iter().filter_map(|r| r.link.as_deref()).collect();
    assert_eq!(links, ["https://shop.example/x"]);
    assert!(visible(&d).contains("Script") && visible(&d).contains("File"));
}

#[test]
fn rotated_pages_read_upright() {
    let mut b = Builder::new();
    b.page_with(
        // A landscape page: text drawn turned so it reads upright once the page is rotated.
        "BT /F1 12 Tf 0 1 -1 0 300 72 Tm (First line) Tj 0 1 -1 0 316 72 Tm (Second line) Tj ET",
        dictionary! { "Rotate" => 90 },
    );
    assert_eq!(blocks(&read(&b.finish())), ["P: First line Second line"]);
}
