//! Every element's border box on every geometry fixture, exactly as recorded in
//! `tests/geometry/boxes.golden` (first recorded from the layout engine pageon replaced). A
//! deliberate layout change re-records it: `PAGEON_BLESS=1 cargo test -p pageon-layout --test
//! boxes`, then review the diff.

use std::fmt::Write as _;

use pageon_dom::{Edge, ParseOptions, parse_document};
use pageon_layout::{Layout, Viewport};

fn snapshot() -> String {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/geometry");
    let mut pages: Vec<_> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{e}"))
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "html"))
        .collect();
    pages.sort();
    let mut out = String::new();
    for page in pages {
        let html = std::fs::read_to_string(&page).unwrap_or_else(|e| panic!("{e}"));
        let dom = parse_document(&html, ParseOptions::default());
        let layout = Layout::new(&dom, Viewport::default(), &[], None);
        let name = page.file_name().unwrap_or_default().to_string_lossy();
        let _ = writeln!(out, "# {name}");
        for e in dom.traverse(dom.root()) {
            let Edge::Enter(id) = e else { continue };
            let Some(tag) = dom.get(id).and_then(|n| n.local_name()) else {
                continue;
            };
            let b = layout.box_of(id).map_or_else(
                || "-".to_string(),
                |r| format!("{:.2} {:.2} {:.2} {:.2}", r.x, r.y, r.width, r.height),
            );
            let _ = writeln!(out, "{tag} {b}");
        }
    }
    out
}

#[test]
fn boxes_match_the_recorded_geometry() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/geometry/boxes.golden");
    let now = snapshot();
    if std::env::var_os("PAGEON_BLESS").is_some() {
        std::fs::write(&path, &now).unwrap_or_else(|e| panic!("{e}"));
        return;
    }
    let golden = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{e}; bless first"));
    let diff: Vec<String> = golden
        .lines()
        .zip(now.lines())
        .enumerate()
        .filter(|(_, (a, b))| a != b)
        .map(|(i, (a, b))| format!("line {}: recorded `{a}`, now `{b}`", i + 1))
        .take(40)
        .collect();
    assert!(
        diff.is_empty() && golden.lines().count() == now.lines().count(),
        "{}",
        diff.join("\n")
    );
}

/// Boxes include CSS transforms, as `getBoundingClientRect` does: the common centering idiom
/// `left: 50%; transform: translateX(-50%)` places a wide hero inside the viewport.
#[test]
fn boxes_include_transforms() {
    let dom = parse_document(
        r#"<body style="margin:0"><div id=hero style="position:absolute;left:50%;top:0;width:1400px;height:100px;transform:translateX(-50%)"><h2 id=h style="margin:0 0 0 auto;width:480px;height:84px">Standfirst</h2></div>
        <div id=s style="position:absolute;left:100px;top:300px;width:100px;height:50px;transform:scale(2)"></div>"#,
        ParseOptions::default(),
    );
    let layout = Layout::new(&dom, Viewport::default(), &[], None);
    let by = |name: &str| {
        let id = dom
            .traverse(dom.root())
            .find_map(|e| match e {
                Edge::Enter(x) if dom.get(x).and_then(|n| n.attr("id")) == Some(name) => Some(x),
                _ => None,
            })
            .unwrap_or_else(|| panic!("#{name}"));
        layout
            .box_of(id)
            .unwrap_or_else(|| panic!("box of #{name}"))
    };
    let hero = by("hero");
    assert_eq!((hero.x, hero.width), (-60.0, 1400.0));
    let h = by("h");
    assert_eq!(
        (h.x, h.width),
        (860.0, 480.0),
        "children move with the transform"
    );
    let s = by("s");
    assert_eq!((s.x, s.y, s.width, s.height), (50.0, 275.0, 200.0, 100.0));
}

/// inline-flex, floated and absolutely positioned flex containers whose content is wider than
/// the space are `max(min-content, min(max-content, space))` wide, as in Chrome (a Netflix
/// footer's fourth link column was laid out past the viewport).
#[test]
fn shrink_to_fit_flex_containers_fit_the_space() {
    let words = "word ".repeat(60);
    for host in [
        "display:inline-flex",
        "display:flex;float:left",
        "display:flex;position:absolute",
    ] {
        let dom = parse_document(
            &format!(
                "<body style='margin:0'><div style='width:500px;position:relative'><div id=f style='{host}'><div>{words}</div></div></div>"
            ),
            ParseOptions::default(),
        );
        let layout = Layout::new(&dom, Viewport::default(), &[], None);
        let f = dom
            .traverse(dom.root())
            .find_map(|e| match e {
                Edge::Enter(x) if dom.get(x).and_then(|n| n.attr("id")) == Some("f") => Some(x),
                _ => None,
            })
            .unwrap_or_else(|| panic!("#f"));
        let b = layout.box_of(f).unwrap_or_else(|| panic!("{host}: no box"));
        assert_eq!(b.width, 500.0, "{host}");
    }
}

/// An image that is not loaded (views load none) and has no size from the page takes a 16×16
/// placeholder, so the link around it keeps a box; one without a source stays empty.
#[test]
fn unloaded_images_keep_a_placeholder() {
    let dom = parse_document(
        r#"<body style="margin:0"><a id=a href="/a"><img id=i alt="Share on Twitter" src="t.svg"></a>
        <a id=b href="/b"><img id=j alt="Block" style="display:block" src="b.svg"></a>
        <a id=c href="/c"><img id=k alt="" src="c.svg"></a><img id=n>
        <div style="width:300px"><img id=w src="w.png" style="width:100%"></div>
        <img id=s alt="Sized" width=40 height=20 src="s.png">"#,
        ParseOptions::default(),
    );
    let layout = Layout::new(&dom, Viewport::default(), &[], None);
    let by = |name: &str| {
        let id = dom
            .traverse(dom.root())
            .find_map(|e| match e {
                Edge::Enter(x) if dom.get(x).and_then(|n| n.attr("id")) == Some(name) => Some(x),
                _ => None,
            })
            .unwrap_or_else(|| panic!("#{name}"));
        let b = layout
            .box_of(id)
            .unwrap_or_else(|| panic!("box of #{name}"));
        (b.width, b.height)
    };
    assert_eq!(by("i"), (16.0, 16.0));
    assert_eq!(by("j"), (16.0, 16.0));
    assert_eq!(by("k"), (16.0, 16.0));
    assert_eq!(by("n"), (0.0, 0.0));
    assert_eq!(by("w"), (300.0, 16.0));
    assert_eq!(by("s"), (40.0, 20.0));
}

/// The root element's `overflow` is the viewport's (CSS Overflow 3 §3.3), as is the body's
/// when the root's is visible: a root 0 px tall around an absolutely positioned body (sspai)
/// clips nothing away.
#[test]
fn root_overflow_belongs_to_the_viewport() {
    for css in [
        ":root{overflow-x:hidden;overflow-y:auto} :root body{position:absolute;margin:0}",
        "body{overflow:hidden;height:0;margin:0}",
    ] {
        let dom = parse_document(
            &format!("<style>{css}</style><p id=t>Text</p>"),
            ParseOptions::default(),
        );
        let layout = Layout::new(&dom, Viewport::default(), &[], None);
        let t = dom
            .traverse(dom.root())
            .find_map(|e| match e {
                Edge::Enter(x) if dom.get(x).and_then(|n| n.attr("id")) == Some("t") => Some(x),
                _ => None,
            })
            .unwrap();
        assert!(!layout.out_of_sight(t), "{css}");
    }
    // Any other box with no area still clips: hidden text stays hidden.
    let dom = parse_document(
        "<style>:root{overflow:hidden}</style><div style='overflow:hidden;height:0'><p id=t>Hidden</p></div>",
        ParseOptions::default(),
    );
    let layout = Layout::new(&dom, Viewport::default(), &[], None);
    let t = dom
        .traverse(dom.root())
        .find_map(|e| match e {
            Edge::Enter(x) if dom.get(x).and_then(|n| n.attr("id")) == Some("t") => Some(x),
            _ => None,
        })
        .unwrap();
    assert!(layout.out_of_sight(t));
    // A body taken out of flow still extends the document: the page scrolls through it.
    let dom = parse_document(
        "<style>:root{overflow-x:hidden;overflow-y:auto} :root body{position:absolute;margin:0}</style>\
         <div style='height:5000px'>Tall</div>",
        ParseOptions::default(),
    );
    let layout = Layout::new(&dom, Viewport::default(), &[], None);
    assert!(
        layout.document_size().1 >= 5000.0,
        "{:?}",
        layout.document_size()
    );
}

/// A border-box limit smaller than the border leaves an empty content box, so the picture is as
/// large as its border; a minimum above the maximum wins.
#[test]
fn border_box_limits_of_pictures_hold_the_border() {
    let dom = parse_document(
        r#"<style>body{margin:0} img{box-sizing:border-box;border:1px solid;display:block}</style>
        <img id=a style="max-width:0" width=40 height=20 src="a.png">
        <img id=b style="max-width:0" src="b.svg" alt="B">
        <img id=c style="min-width:12px;max-width:10px;height:20px;border-width:2px" src="c.png">"#,
        ParseOptions::default(),
    );
    let layout = Layout::new(&dom, Viewport::default(), &[], None);
    let width = |name: &str| {
        let id = dom
            .traverse(dom.root())
            .find_map(|e| match e {
                Edge::Enter(x) if dom.get(x).and_then(|n| n.attr("id")) == Some(name) => Some(x),
                _ => None,
            })
            .unwrap_or_else(|| panic!("#{name}"));
        layout
            .box_of(id)
            .unwrap_or_else(|| panic!("box of #{name}"))
            .width
    };
    assert_eq!(width("a"), 2.0);
    assert_eq!(width("b"), 2.0);
    assert_eq!(width("c"), 12.0);
}

/// A visually hidden caption has a negative outer height; a table that is only measured first,
/// here by a flex container, is still laid out.
#[test]
fn a_visually_hidden_caption_keeps_the_table() {
    let dom = parse_document(
        r#"<style>body{margin:0} caption{height:1px;margin:-1px;overflow:hidden}</style>
        <div style="display:flex;flex-direction:column"><table style="border-spacing:0">
        <caption>Prices</caption><tr><td id=t style="padding:0;width:50px;height:30px"></table></div>"#,
        ParseOptions::default(),
    );
    let layout = Layout::new(&dom, Viewport::default(), &[], None);
    let cell = dom
        .traverse(dom.root())
        .find_map(|e| match e {
            Edge::Enter(x) if dom.get(x).and_then(|n| n.attr("id")) == Some("t") => Some(x),
            _ => None,
        })
        .expect("cell");
    let b = layout.box_of(cell).expect("box of the cell");
    assert_eq!((b.width, b.height), (50.0, 30.0));
}
