//! Legacy attributes that style elements (presentational hints), as browsers map them.

use pageon_dom::{Dom, Edge, NodeId, ParseOptions, parse_document};
use pageon_style::Styler;

fn by_id(dom: &Dom, name: &str) -> NodeId {
    dom.traverse(dom.root())
        .find_map(|e| match e {
            Edge::Enter(x) if dom.get(x).and_then(|n| n.attr("id")) == Some(name) => Some(x),
            _ => None,
        })
        .unwrap_or_else(|| panic!("#{name}"))
}

#[test]
fn legacy_attributes_map_to_css() {
    let dom = parse_document(
        r##"<body marginwidth=3 topmargin=4>
        <svg id=s width=20 height="2em"></svg>
        <img id=i border=2 hspace=5 vspace=6 width=30>
        <input id=b type=image width=40 border=1>
        <iframe id=f width=50 hspace=9></iframe>
        <table id=t width=0 bgcolor="#f00"><tr><td id=c width=0 height=7 align=center>x</td></tr></table>
        <p id=h hidden>x</p>"##,
        ParseOptions::default(),
    );
    let mut s = Styler::new(1280.0, 720.0, "about:blank");
    s.restyle_all(&dom);
    let v = |id: &str, p: &str| s.value(&dom, by_id(&dom, id), p).unwrap_or_default();
    let body = dom
        .traverse(dom.root())
        .find_map(|e| match e {
            Edge::Enter(x) if dom.get(x).is_some_and(|n| n.is_html("body")) => Some(x),
            _ => None,
        })
        .unwrap_or_else(|| panic!("body"));
    let b = |p: &str| s.value(&dom, body, p).unwrap_or_default();
    assert_eq!(
        (b("margin-left"), b("margin-right"), b("margin-top")),
        ("3px".into(), "3px".into(), "4px".into())
    );
    assert_eq!(v("s", "width"), "20px");
    assert_eq!(v("s", "height"), "32px", "SVG lengths resolve as CSS (2em)");
    assert_eq!(v("i", "border-top-width"), "2px");
    assert_eq!(v("i", "border-left-style"), "solid");
    assert_eq!(
        (v("i", "margin-left"), v("i", "margin-top")),
        ("5px".into(), "6px".into())
    );
    assert_eq!(v("i", "width"), "30px");
    assert_eq!(
        (v("b", "width"), v("b", "border-top-width")),
        ("40px".into(), "1px".into())
    );
    assert_eq!(v("f", "width"), "50px");
    assert_eq!(v("f", "margin-left"), "0px", "iframe takes no hspace");
    assert_eq!(v("t", "width"), "auto", "table width ignores zero");
    assert_eq!(v("t", "background-color"), "rgb(255, 0, 0)");
    assert_eq!(
        (v("c", "width"), v("c", "height")),
        ("auto".into(), "7px".into())
    );
    assert_eq!(v("c", "text-align"), "-moz-center");
    assert_eq!(v("h", "display"), "none");
}

#[test]
fn table_border_attribute_draws_table_and_cell_borders() {
    let dom = parse_document(
        r#"<table id=t border=3><tr><td id=c>x</td></tr></table>
        <table id=z border=0><tr><td id=zc>x</td></tr></table>
        <table id=e border><tr><td id=ec>x</td></tr></table>
        <p id=w style="word-break:break-word;font-variant-caps:all-small-caps">x</p>"#,
        ParseOptions::default(),
    );
    let mut s = Styler::new(1280.0, 720.0, "about:blank");
    s.restyle_all(&dom);
    let v = |id: &str, p: &str| s.value(&dom, by_id(&dom, id), p).unwrap_or_default();
    assert_eq!(
        (v("t", "border-top-width"), v("t", "border-top-style")),
        ("3px".into(), "outset".into())
    );
    assert_eq!(
        (v("c", "border-left-width"), v("c", "border-left-style")),
        ("1px".into(), "inset".into())
    );
    assert_eq!(v("z", "border-top-style"), "none", "border=0 draws nothing");
    assert_eq!(v("zc", "border-left-style"), "none");
    assert_eq!(
        v("e", "border-top-style"),
        "outset",
        "an empty border counts as 1"
    );
    assert_eq!(v("ec", "border-left-width"), "1px");
    assert_eq!(v("w", "word-break"), "break-word");
    assert_eq!(v("w", "font-variant-caps"), "all-small-caps");
}

/// A document may load the same sheet twice (a library included by two components): each
/// cascades at its own place, and the shared parse cache does not trip the sheet set.
#[test]
fn a_repeated_sheet_cascades_at_each_place() {
    let dom = parse_document(r#"<p id=p>x</p>"#, ParseOptions::default());
    let red = "p{color:red}";
    let blue = "p{color:blue}";
    let mut s = Styler::new(1280.0, 720.0, "about:blank");
    let sheets = [red, blue, red].map(|c| (pageon_style::sheet_hash(c, ""), c, ""));
    s.set_sheets(&sheets);
    s.restyle_all(&dom);
    let color = s.value(&dom, by_id(&dom, "p"), "color").unwrap_or_default();
    assert_eq!(color, "rgb(255, 0, 0)");
}
