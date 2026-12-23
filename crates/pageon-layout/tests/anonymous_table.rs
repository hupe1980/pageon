//! CSS 2.1 §17.2.1 anonymous table objects: what a `display: table` box cannot hold directly is
//! wrapped in an anonymous row and cell, so it is laid out (documentation sites wrap their
//! tables in `display: table` scroll containers).

use pageon_dom::{ParseOptions, parse_document};
use pageon_layout::{Layout, Viewport};

fn size(html: &str, id: &str) -> (f32, f32) {
    let dom = parse_document(html, ParseOptions::default());
    let layout = Layout::new(&dom, Viewport::default(), &[], None);
    let node = dom
        .traverse(dom.root())
        .find_map(|e| match e {
            pageon_dom::Edge::Enter(n) if dom.get(n).and_then(|n| n.attr("id")) == Some(id) => {
                Some(n)
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("no #{id}"));
    layout
        .box_of(node)
        .map_or((0.0, 0.0), |r| (r.width, r.height))
}

#[test]
fn a_table_box_lays_out_its_text_and_a_table_inside_it() {
    let html = r#"<!doctype html><body>
        <div id="text" style="display:table">some text</div>
        <div id="outer" style="display:table"><table id="inner"><tr><td id="cell">x</td></tr></table></div>
        <div style="display:table"><div id="block">a block</div><span id="inline">and inline</span></div>
        <table><tr><td>a</td>stray text<div id="stray">in a row</div></tr></table>"#;
    for id in ["text", "outer", "inner", "cell", "block", "inline", "stray"] {
        let (w, h) = size(html, id);
        assert!(w > 0.0 && h > 0.0, "#{id} is {w}×{h}");
    }
}
