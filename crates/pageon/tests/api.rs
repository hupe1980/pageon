//! The public API and its dump goldens.

mod common;

use pageon::{Dump, NodeKind};

#[test]
fn walk_and_inspect() {
    let doc = pageon::parse(common::ARTICLE, "https://a.test/");
    let html = doc
        .children(doc.root())
        .find(|&c| doc.node(c).and_then(|n| n.local_name()) == Some("html"));
    let html = html.unwrap_or_else(|| panic!("no html"));
    let names: Vec<&str> = doc
        .children(html)
        .filter_map(|c| doc.node(c)?.local_name())
        .collect();
    assert_eq!(names, ["head", "body"]);
    assert_eq!(
        doc.node(doc.root()).map(|n| n.kind()),
        Some(NodeKind::Document)
    );
    assert_eq!(doc.mode(), pageon::QuirksMode::NoQuirks);
}

#[test]
fn removed_nodes_never_resolve() {
    let mut doc = pageon::parse(common::ARTICLE, "https://a.test/");
    let main = doc
        .dom()
        .traverse(doc.root())
        .find_map(|e| match e {
            pageon_dom::Edge::Enter(id)
                if doc.node(id).and_then(|n| n.local_name()) == Some("main") =>
            {
                Some(id)
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("no main"));
    doc.dom_mut().remove(main).unwrap_or_else(|e| panic!("{e}"));
    assert!(doc.node(main).is_none());
    // Reuse the freed storage: the old handle must still not resolve.
    for _ in 0..50 {
        doc.dom_mut()
            .create(pageon_dom::NodeData::Comment("x".into()));
    }
    assert!(doc.node(main).is_none());
}

#[test]
fn dump_goldens() {
    let deep = format!(
        "<!DOCTYPE html>{}deep{}",
        "<div>".repeat(5000),
        "</div>".repeat(5000)
    );
    let form = "<!DOCTYPE html><form action=\"/login\"><label>Email <input type=email name=email></label>\
<select name=c><option>DE<option selected>FR</select><button type=submit>Sign in</button><textarea>a\n  b</textarea></form>";
    for (name, html) in [
        ("article", common::ARTICLE.to_string()),
        ("form", form.to_string()),
        ("deep", deep),
    ] {
        let doc = pageon::parse(&html, "https://a.test/");
        let text = doc.dump(Dump::Text);
        let tree = doc.dump(Dump::Tree);
        if name == "deep" {
            assert_eq!(text, "deep");
            assert_eq!(tree.lines().count(), 5003);
            continue;
        }
        insta::assert_snapshot!(format!("{name}-text"), text);
        insta::assert_snapshot!(format!("{name}-tree"), tree);
    }
}

#[test]
fn a_document_layout_is_shared_until_the_page_changes() {
    let mut doc = pageon::parse(
        "<!DOCTYPE html><div id=box style='width:100px;height:10px'></div>",
        "https://a.test/",
    );
    let find = |doc: &pageon::Document| {
        let dom = doc.dom();
        dom.traverse(dom.root())
            .find_map(|e| match e {
                pageon_dom::Edge::Enter(id)
                    if dom.get(id).and_then(|n| n.attr("id")) == Some("box") =>
                {
                    Some(id)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("no #box"))
    };
    let id = find(&doc);
    let vp = pageon::Viewport::default();
    let a = doc.layout(vp);
    let b = doc.layout(vp);
    assert!(std::rc::Rc::ptr_eq(&a, &b), "unchanged: the same layout");
    assert_eq!(a.box_of(id).map(|r| r.width), Some(100.0));
    let _ = doc
        .dom_mut()
        .set_attr(id, "style", "width:300px;height:10px");
    let c = doc.layout(vp);
    assert!(!std::rc::Rc::ptr_eq(&a, &c), "changed: laid out again");
    assert_eq!(c.box_of(id).map(|r| r.width), Some(300.0));
    let d = doc.layout(pageon::Viewport {
        width: 800,
        height: 600,
    });
    assert!(
        !std::rc::Rc::ptr_eq(&c, &d),
        "another viewport: laid out again"
    );
}

#[test]
fn capture_title_tracks_the_first_document_title() {
    let vp = pageon::Viewport::default();
    let mut doc = pageon::parse(
        "<title>  A\n &amp; B </title><title>Next</title><p>Body</p>",
        "https://a.test/",
    );
    let first = doc.capture(vp);
    assert_eq!(first.title, "A & B");
    let title = doc
        .dom()
        .traverse(doc.root())
        .find_map(|edge| match edge {
            pageon_dom::Edge::Enter(id)
                if doc.dom().get(id).is_some_and(|n| n.is_html("title")) =>
            {
                Some(id)
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing title"));
    doc.dom_mut()
        .remove(title)
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(doc.capture(vp).title, "Next");
    assert_eq!(first.title, "A & B");
}

#[test]
fn capture_title_excludes_shadow_and_child_documents() {
    let vp = pageon::Viewport::default();
    let doc = pageon::parse(
        "<x-card><template shadowrootmode=open><title>Shadow</title></template></x-card><title>Outer</title>",
        "https://a.test/",
    );
    assert!(doc.dom().has_shadow());
    assert_eq!(doc.capture(vp).title, "Outer");
    let child = pageon::parse(
        "<iframe srcdoc='<title>Child</title>'></iframe>",
        "https://a.test/",
    )
    .capture(vp);
    assert_eq!(child.frames.len(), 2);
    assert!(child.title.is_empty());
}

#[test]
fn capture_title_preserves_the_accessible_name_byte_limit() {
    let html = format!("<title>{}🌍</title>", "a".repeat(65535));
    let doc = pageon::parse(&html, "https://a.test/");
    let capture = doc.capture(pageon::Viewport::default());
    assert_eq!(capture.title, "a".repeat(65535));
}
