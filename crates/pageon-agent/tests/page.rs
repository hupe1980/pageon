//! Frame owners are local to the parent document.
use pageon_agent::{Capture, capture::DocRef, page::Page};

fn nested() -> Capture {
    let mut capture = Capture::load(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/corpus/checkout.capture.json.gz"
    ))
    .unwrap();
    let mut child = capture.frames[0].clone();
    let mut doc = capture.snapshots[0].documents[0].clone();
    doc.nodes = Default::default();
    doc.nodes.backend_node_id.push(7);
    doc.layout = Default::default();
    doc.layout.node_index.push(0);
    child.ax_nodes.clear();
    capture.frames.clear();
    capture.snapshots[0].documents.clear();
    for (i, x) in [100., 20., 3.].into_iter().enumerate() {
        child.frame_id = format!("F{i}");
        child.parent_frame_id = i.checked_sub(1).map(|p| format!("F{p}"));
        child.owner_backend_node_id = (i != 0).then_some(7);
        child.document = Some(DocRef {
            snapshot: 0,
            document: i,
        });
        doc.layout.bounds = vec![vec![x, x * 2., 10., 10.]];
        capture.frames.push(child.clone());
        capture.snapshots[0].documents.push(doc.clone());
    }
    capture
}

#[test]
fn nested_offsets_count_each_owner_once() {
    let mut c = nested();
    for idx in [2, 1] {
        let page = Page::build(&c);
        let b = page.frames[idx].dom[0].layout.as_ref().unwrap().bounds;
        assert_eq!((b.x, b.y), (123., 246.));
        c.frames.swap(1, 2);
    }
}

#[test]
fn repeated_owner_ids_are_scoped_to_the_parent() {
    let mut c = nested();
    c.frames.swap(1, 2);
    let page = Page::build(&c);
    assert_eq!(page.child_frame(0, 7), Some(2));
    assert_eq!(page.child_frame(2, 7), Some(1));
    assert_eq!(page.child_frame(1, 7), None);
}

#[test]
fn missing_parent_never_borrows_an_unrelated_owner() {
    let mut c = nested();
    c.frames[2].parent_frame_id = Some("missing".into());
    let page = Page::build(&c);
    assert_eq!(page.child_frame(1, 7), None);
    assert_eq!(page.frames[2].dom[0].layout.as_ref().unwrap().bounds.x, 3.);
}

#[test]
fn page_shares_the_capture_tree_and_styles() {
    let c = Capture::load(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/corpus/checkout.capture.json.gz"
    ))
    .unwrap();
    let page = Page::build(&c);
    let frame = &page.frames[0];
    assert!(!frame.ax.is_empty());
    assert!(std::ptr::eq(frame.ax, c.frames[0].ax_nodes.as_slice()));
    let style = frame
        .dom
        .iter()
        .filter_map(|n| n.layout.as_ref())
        .map(|l| l.display)
        .find(|s| !s.is_empty())
        .unwrap();
    assert!(
        c.snapshots[0]
            .strings
            .iter()
            .any(|s| std::ptr::eq(style, s.as_str()))
    );
}
