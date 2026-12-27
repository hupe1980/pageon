//! Popovers: hidden until open, then laid out above the page.

use pageon_dom::{Dom, Edge, NodeId, ParseOptions, parse_document};
use pageon_layout::{Layout, Viewport};

fn by_id(dom: &Dom, id: &str) -> NodeId {
    dom.traverse(dom.root())
        .find_map(|e| match e {
            Edge::Enter(n) if dom.get(n).and_then(|x| x.attr("id")) == Some(id) => Some(n),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no #{id}"))
}

#[test]
fn open_popovers_render_and_closed_ones_do_not() {
    let mut dom = parse_document(
        r#"<body style="margin:0"><p>page</p><div id=menu popover>Menu</div></body>"#,
        ParseOptions::default(),
    );
    let menu = by_id(&dom, "menu");
    let vp = Viewport {
        width: 800,
        height: 600,
    };
    let closed = Layout::new(&dom, vp, &[], None);
    assert!(
        closed.box_of(menu).is_none_or(|r| r.width == 0.0),
        "a closed popover rendered"
    );
    dom.set_popover_open(menu, true);
    let open = Layout::new(&dom, vp, &[], None);
    let r = open
        .box_of(menu)
        .unwrap_or_else(|| panic!("an open popover did not render"));
    assert!(r.width > 0.0 && r.height > 0.0, "{r:?}");
    // Centred in the viewport.
    assert!((r.x + r.width / 2.0 - 400.0).abs() < 2.0, "{r:?}");
}

/// Anchor positioning is not laid out: its values are dropped as unknown, the declaration before
/// them holds, and `@supports` says no. One that got through would leave the page without boxes.
#[test]
fn anchor_values_are_unknown() {
    for value in [
        "top: anchor(bottom)",
        "top: calc(anchor(--a bottom) + 4px)",
        "left: anchor-size(width)",
        "width: anchor-size(--a width)",
        "max-height: anchor-size(height)",
        "margin-top: anchor-size(height)",
    ] {
        let html = format!(
            "<style>#pop {{ position: absolute; top: 40px; left: 7px; width: 90px; {value} }}
             @supports (anchor-name: --a) {{ #pop {{ display: none }} }}</style>
             <button style='anchor-name: --a'>Menu</button><div id=pop>pop</div>"
        );
        let dom = parse_document(&html, ParseOptions::default());
        let layout = Layout::new(&dom, Viewport::default(), &[], None);
        assert_eq!(layout.error(), None, "{value}");
        let pop = by_id(&dom, "pop");
        let r = layout
            .box_of(pop)
            .unwrap_or_else(|| panic!("{value}: no box"));
        assert_eq!((r.x, r.y, r.width), (7.0, 40.0, 90.0), "{value}");
    }
}
