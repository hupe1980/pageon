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
