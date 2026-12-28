//! What is on the page is where Chromium has it: links in transformed boxes, menus that leave a
//! clipped box, stacking contexts, controls. Expected numbers are Chromium 160's.

use pageon_dom::{Dom, Edge, NodeId, ParseOptions, parse_document};
use pageon_layout::{Layout, Viewport};

fn find(dom: &Dom, id: &str) -> NodeId {
    dom.traverse(dom.root())
        .find_map(|e| match e {
            Edge::Enter(n) if dom.get(n).and_then(|x| x.attr("id")) == Some(id) => Some(n),
            _ => None,
        })
        .unwrap_or_else(|| panic!("#{id} missing"))
}

struct Page(Dom, Layout);

impl Page {
    fn new(html: &str) -> Self {
        let html = format!("<!doctype html><style>body{{margin:0}}</style>{html}");
        let dom = parse_document(&html, ParseOptions::default());
        let layout = Layout::new(&dom, Viewport::default(), &[], None);
        assert!(layout.error().is_none(), "{:?}", layout.error());
        Self(dom, layout)
    }

    /// Left, top, width and height of the box in the window.
    fn at(&self, id: &str) -> [i32; 4] {
        let r = self
            .1
            .client_rect(find(&self.0, id))
            .unwrap_or_else(|| panic!("#{id} has no box"));
        [r.x, r.y, r.width, r.height].map(|v| v.round() as i32)
    }

    fn seen(&self, id: &str) -> bool {
        !self.1.out_of_sight(find(&self.0, id))
    }

    fn covered(&self, id: &str) -> bool {
        self.1.covered_by(find(&self.0, id)).is_some()
    }
}

#[test]
fn links_move_with_a_transformed_carousel() {
    let slide = |id| format!("<div style='width:300px'><a id={id} href=#>Slide</a></div>");
    let p = Page::new(&format!(
        "<div style='width:300px;overflow:hidden'>
         <div style='display:flex;width:900px;transform:translateX(-300px)'>{}{}{}</div></div>",
        slide("a"),
        slide("b"),
        slide("c")
    ));
    assert_eq!(["a", "b", "c"].map(|i| p.at(i)[0]), [-300, 0, 300]);
    assert_eq!(["a", "b", "c"].map(|i| p.seen(i)), [false, true, false]);
    assert!(!p.covered("b"));
}

#[test]
fn a_menu_is_clipped_by_its_containing_block_only() {
    let p = Page::new(
        "<div style='position:relative'><div style='overflow:hidden;height:30px'>
         <div style='position:absolute;top:40px'><a id=menu href=#>Open</a></div></div></div>
         <div style='position:relative;overflow:hidden;height:30px'>
         <div style='overflow:hidden;height:10px'>
         <a id=cut href=# style='position:absolute;top:40px'>Cut</a>
         <a id=kept href=# style='position:absolute;top:12px'>Kept</a></div></div>",
    );
    assert_eq!(
        ["menu", "cut", "kept"].map(|i| p.seen(i)),
        [true, false, true]
    );
}

#[test]
fn a_z_index_stays_in_its_stacking_context() {
    for wrap in [
        "isolation:isolate",
        "opacity:.99",
        "position:relative;z-index:0",
    ] {
        let p = Page::new(&format!(
            "<div style='{wrap}'><header style='position:fixed;z-index:50;inset:0 auto auto 0;
             width:300px;height:60px'><button id=low>Head</button></header>
             <div style='height:300px'></div></div>
             <div style='position:fixed;z-index:1;top:0;left:0;width:300px;height:60px;background:#fff'>
             <button id=high>Dialog</button></div>"
        ));
        assert!(p.covered("low") && !p.covered("high"), "{wrap}");
    }
}

#[test]
fn a_context_reaches_as_far_as_its_boxes() {
    let p = Page::new(
        "<div style='opacity:.9;padding-top:40px;height:50px'>
         <div style='position:absolute;top:200px;left:100px'><button id=far>Far</button></div></div>
         <div style='height:2000px'></div>",
    );
    assert_eq!(p.at("far")[..2], [100, 200]);
    assert!(!p.covered("far"));
    p.1.set_viewport_scroll(0.0, 50.0);
    assert_eq!(p.at("far")[..2], [100, 150]);
    assert!(!p.covered("far"));
}

#[test]
fn a_fixed_box_in_a_transformed_one_scrolls_with_it() {
    let p = Page::new(
        "<div style='height:100px'></div><div style='transform:translate(50px,20px);height:200px'>
         <div style='position:fixed;left:10px;top:10px'><button id=b>In</button></div></div>
         <div style='height:3000px'></div>",
    );
    assert_eq!(p.at("b")[..2], [60, 130]);
    p.1.set_viewport_scroll(0.0, 60.0);
    assert_eq!(p.at("b")[..2], [60, 70]);
    assert!(!p.covered("b"));
}

#[test]
fn controls_have_chromes_sizes() {
    let kinds = [
        ("date", [124, 21]),
        ("time", [77, 24]),
        ("month", [154, 21]),
        ("datetime-local", [184, 21]),
        ("week", [146, 21]),
        ("range", [129, 16]),
        ("color", [50, 27]),
        ("NUMBER", [153, 21]),
        ("phone", [153, 21]),
    ];
    let html: String = kinds
        .iter()
        .map(|(k, _)| format!("<div><input id={k} type={k}></div>"))
        .collect();
    let p = Page::new(&html);
    for (k, size) in kinds {
        assert_eq!(p.at(k)[2..], size, "{k}");
    }
    // The text around a control does not space it; a label it lacks is the browser's.
    let p = Page::new(
        "<body style='font:20px/40px Arial;letter-spacing:9px;text-transform:uppercase'>
         <button id=b>Go</button><input id=s type=SUBMIT>",
    );
    assert_eq!(p.at("b")[2..], [34, 21]);
    let [_, _, width, height] = p.at("s");
    assert!(
        (57..=59).contains(&width) && height == 21,
        "{width} {height}"
    );
}

#[test]
fn table_parts_behind_display_contents_are_there() {
    let p = Page::new(
        "<table style='border-spacing:0'><tr style='display:contents'><td id=a>A</td><td id=b>B</td></tr></table>
         <table style='border-spacing:0'><tbody style='display:contents'><tr><td id=c>C</td></tr></tbody></table>",
    );
    for id in ["a", "b", "c"] {
        assert!(p.at(id)[2] > 5 && p.at(id)[3] > 10, "{id}: {:?}", p.at(id));
    }
    assert!(p.at("b")[0] > p.at("a")[0] && p.at("b")[1] == p.at("a")[1]);
}

/// A closed side menu: its own width past the edge, but for a rounding error.
#[test]
fn a_fixed_menu_moved_out_by_its_width_is_not_seen() {
    let page = Page::new(
        "<nav style='position:fixed;right:0;top:0;width:259.19px;transform:translateX(259.188px)'>
         <div style='overflow:auto;height:100px'><a id=a href=x>Themes</a></div></nav>
         <nav style='position:fixed;right:0;top:0;width:259.19px;transform:translateX(200px)'>
         <a id=b href=x>Open</a></nav>",
    );
    assert!(!page.seen("a"));
    assert!(page.seen("b"));
}
