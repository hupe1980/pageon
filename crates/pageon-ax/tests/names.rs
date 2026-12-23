//! Accessible names checked against Chrome: every `data-expectedlabel` in
//! `tests/fixtures/accname.html` is the name Chrome 159 computes (the fixture's title says how it
//! was checked); pageon must match all of them.

use pageon_ax::Tree;
use pageon_dom::{Edge, ParseOptions, parse_document};
use pageon_layout::{Layout, Viewport};

#[test]
fn names_match_chrome() {
    let html = include_str!("fixtures/accname.html");
    let dom = parse_document(html, ParseOptions::default());
    let layout = Layout::new(&dom, Viewport::default(), &[], None);
    let tree = Tree::build(&dom, Some(&layout));
    let mut misses = Vec::new();
    let mut n = 0;
    for e in dom.traverse(dom.root()) {
        let Edge::Enter(id) = e else { continue };
        let Some(want) = dom.get(id).and_then(|x| x.attr("data-expectedlabel")) else {
            continue;
        };
        n += 1;
        let got = tree
            .name(id)
            .unwrap_or_default()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if got != want {
            misses.push(format!("got {got:?}, want {want:?}"));
        }
    }
    assert_eq!(n, 17);
    assert!(misses.is_empty(), "{}", misses.join("\n"));
}
