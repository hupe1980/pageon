//! Visibility, viewport, cover and hit-testing verdicts on constructed pages.

use pageon_dom::{Dom, Edge, NodeId, ParseOptions, parse_document};
use pageon_layout::{Layout, Viewport, Visibility};

fn find(dom: &Dom, id: &str) -> NodeId {
    dom.traverse(dom.root())
        .find_map(|e| match e {
            Edge::Enter(n) if dom.get(n).and_then(|x| x.attr("id")) == Some(id) => Some(n),
            _ => None,
        })
        .unwrap_or_else(|| panic!("#{id} missing"))
}

fn find_tag(dom: &Dom, tag: &str) -> NodeId {
    dom.traverse(dom.root())
        .find_map(|e| match e {
            Edge::Enter(n) if dom.get(n).is_some_and(|x| x.is_html(tag)) => Some(n),
            _ => None,
        })
        .unwrap_or_else(|| panic!("<{tag}> missing"))
}

fn page(html: &str) -> (Dom, Layout) {
    let dom = parse_document(html, ParseOptions::default());
    let layout = Layout::new(&dom, Viewport::default(), &[], None);
    assert!(layout.error().is_none(), "{:?}", layout.error());
    (dom, layout)
}

#[test]
fn modal_overlay_covers_content() {
    let (dom, l) = page(
        r#"<button id="behind">Subscribe</button>
        <div id="overlay" style="position:fixed;inset:0;background:rgba(0,0,0,.5)">
          <div id="dialog" style="margin:100px auto;width:300px;background:#fff">Cookies <button id="ok">Accept</button></div>
        </div>"#,
    );
    let by = l
        .covered_by(find(&dom, "behind"))
        .unwrap_or_else(|| panic!("not covered"));
    assert_eq!(dom.get(by).and_then(|n| n.attr("id")), Some("overlay"));
    assert_eq!(
        l.covered_by(find(&dom, "ok")),
        None,
        "the dialog's own button is on top"
    );
}

#[test]
fn hidden_states() {
    let (dom, l) = page(
        r#"<input id="op" style="opacity:0"><input id="zero" style="width:0;height:0;border:0;padding:0">
        <p id="none" style="display:none">x <span id="inside">y</span></p><p id="vh" style="visibility:hidden">z</p>
        <div style="opacity:0"><button id="ancestor">a</button></div><p id="ok">visible</p>"#,
    );
    for id in ["op", "zero", "ancestor", "ok"] {
        assert_eq!(l.css_visibility(find(&dom, id)), Visibility::Visible);
    }
    assert_eq!(
        l.css_visibility(find(&dom, "inside")),
        Visibility::NotRendered
    );
    assert_eq!(l.css_visibility(find(&dom, "vh")), Visibility::Hidden);
    assert_eq!(l.visibility(find(&dom, "op")), Visibility::Hidden);
    assert_eq!(l.visibility(find(&dom, "zero")), Visibility::Hidden);
    assert_eq!(l.visibility(find(&dom, "none")), Visibility::NotRendered);
    assert_eq!(l.visibility(find(&dom, "inside")), Visibility::NotRendered);
    assert_eq!(l.visibility(find(&dom, "vh")), Visibility::Hidden);
    assert_eq!(l.visibility(find(&dom, "ancestor")), Visibility::Hidden);
    assert_eq!(l.visibility(find(&dom, "ok")), Visibility::Visible);
}

#[test]
fn labelled_custom_checkbox_is_not_covered() {
    let (dom, l) = page(
        r#"<label><input id="cb" type="checkbox" style="position:absolute;opacity:0">
        <span style="display:inline-block;padding:4px;border:1px solid">I accept</span></label>"#,
    );
    assert_eq!(l.covered_by(find(&dom, "cb")), None);
}

#[test]
fn hit_testing_and_viewport() {
    let (dom, l) = page(
        r#"<a id="link" href="/x" style="display:block;width:200px;height:40px">Go</a><div style="height:3000px"></div><p id="far">far</p>"#,
    );
    let link = find(&dom, "link");
    let b = l.box_of(link).unwrap_or_else(|| panic!("no box"));
    assert_eq!(l.element_at(b.x + 5.0, b.y + 5.0), Some(link));
    assert!(l.in_viewport(link));
    assert!(!l.in_viewport(find(&dom, "far")));
    assert_eq!(l.style(link, "display").as_deref(), Some("block"));
}

#[test]
fn text_is_hit_only_where_it_is() {
    // The hidden panel makes the bar's overflow reach the button below its text.
    let (dom, l) = page(
        r#"<body style="margin:0"><div id="bar" style="position:relative;width:40px;height:30px">menu
            <div style="position:absolute;top:100%;width:200px;height:300px;visibility:hidden">panel</div></div>
        <button id="b" style="position:absolute;top:100px;left:10px;z-index:-1">b</button>"#,
    );
    assert_eq!(l.element_at(20.0, 60.0), Some(find_tag(&dom, "html")));
    assert_eq!(l.element_at(10.0, 10.0), Some(find(&dom, "bar")));
    assert_eq!(l.covered_by(find(&dom, "b")), None);
}

#[test]
fn every_pointer_events_value_but_none_takes_the_pointer() {
    let (dom, l) = page(
        r#"<div style="pointer-events:none"><button id="off">a</button>
        <button id="all" style="pointer-events:all">b</button></div>"#,
    );
    let (off, all) = (find(&dom, "off"), find(&dom, "all"));
    assert_eq!(l.reach(off), pageon_layout::Reach::NoPointer);
    assert!(matches!(l.reach(all), pageon_layout::Reach::At(..)));
}

#[test]
fn stylesheets_apply_and_layout_is_deterministic() {
    let dom = parse_document(
        r#"<link id="css" rel="stylesheet" href="s.css"><p id="p">x</p>"#,
        ParseOptions::default(),
    );
    let sheet = pageon_layout::Stylesheet::new(find(&dom, "css"), "#p { margin-left: 77px }");
    let a = Layout::new(
        &dom,
        Viewport::default(),
        std::slice::from_ref(&sheet),
        Some("https://a.test/"),
    );
    assert_eq!(a.box_of(find(&dom, "p")).map(|r| r.x), Some(85.0));
    for _ in 0..20 {
        let b = Layout::new(
            &dom,
            Viewport::default(),
            std::slice::from_ref(&sheet),
            Some("https://a.test/"),
        );
        assert_eq!(a.box_of(find(&dom, "p")), b.box_of(find(&dom, "p")));
    }
}

#[test]
fn captions_reserve_space_outside_the_grid() {
    for side in ["top", "bottom"] {
        let (dom, l) = page(&format!(
            r#"<table id="orders" style="width:160px;border-collapse:collapse">
        <caption id="cap" style="caption-side:{side}">Orders needing confirmation today</caption>
        <tr><td><button id="first">Order A</button></td></tr>
        <tr><td><button id="last">Order B</button></td></tr>
        </table><table><tr><td id="after">After</td></tr></table>"#
        ));
        let rect = |id| l.box_of(find(&dom, id)).unwrap();
        let cap = rect("cap");
        assert!(
            cap.height > 18.0 && cap.width == rect("orders").width,
            "{side} {cap:?}"
        );
        if side == "top" {
            assert!(cap.y + cap.height <= rect("first").y);
        } else {
            assert!(cap.y >= rect("last").y + rect("last").height);
        }
        for id in ["first", "last"] {
            let b = rect(id);
            assert_eq!(
                l.element_at(b.x + b.width / 2., b.y + b.height / 2.),
                Some(find(&dom, id))
            );
        }
        assert!(rect("after").y >= rect("orders").y + rect("orders").height);
    }
}

#[test]
fn empty_and_hidden_captions_add_no_rows() {
    let (dom, l) = page(
        r#"<table id="empty" style="width:100px;border-collapse:collapse"><caption></caption></table>
        <table><caption hidden>Hidden title</caption><tr><td id="row">Visible</td></tr></table>"#,
    );
    assert_eq!(l.box_of(find(&dom, "empty")).unwrap().height, 0.);
    assert!(l.box_of(find(&dom, "row")).unwrap().y < 15.);
}

#[test]
fn wrapped_form_rechecks_cover_after_scrolling() {
    let (dom, l) = page(
        r#"<div style="height:900px"></div>
        <form style="width:160px"><label>Label that wraps around the control <input></label>
        <input type=radio id=last></form>
        <div style="height:0;overflow:hidden"><input id=clipped></div>
        <div id=bar style="position:fixed;top:0;left:0;width:100%;height:60px;z-index:5"></div>
        <div style="height:1000px"></div>"#,
    );
    let last = find(&dom, "last");
    assert!(l.out_of_sight(find(&dom, "clipped")));
    let doc = l.box_of(last).unwrap();
    l.set_viewport_scroll(0., doc.y - 10.);
    assert_eq!(l.covered_by(last), Some(find(&dom, "bar")));
    l.set_viewport_scroll(0., doc.y - 100.);
    let b = l.client_rect(last).unwrap();
    assert_eq!(l.covered_by(last), None);
    assert_eq!(
        l.element_at(b.x + b.width / 2., b.y + b.height / 2.),
        Some(last)
    );
}

#[test]
fn text_fields_share_their_text_baseline_with_wrapping_labels() {
    let (dom, l) = page(
        r#"<form style="width:180px"><label>Name on the delivery address <input id=field></label>
        <div id=next><input type=email></div></form>"#,
    );
    let field = l.box_of(find(&dom, "field")).unwrap();
    let next = l.box_of(find(&dom, "next")).unwrap();
    assert!(
        (next.y - field.y - field.height).abs() <= 1.,
        "{field:?} {next:?}"
    );
}

#[test]
fn intrinsic_caption_width_and_percentage_cells() {
    let (dom, l) = page(
        r#"<table><caption id="cap">Outstanding</caption></table>
        <table style="width:500px;border-collapse:collapse"><tr>
        <td id="share" style="width:30%">fixed</td><td>auto</td></tr></table>"#,
    );
    assert!(l.box_of(find(&dom, "cap")).unwrap().width > 40.);
    let width = l.box_of(find(&dom, "share")).unwrap().width;
    assert!((width - 150.).abs() < 2., "{width}");
}

#[test]
fn collapsed_rows_charge_each_shared_border_once() {
    let (dom, l) = page(
        r#"<table style="border-collapse:collapse"><tr><td id="one" style="border:4px solid;line-height:20px;padding:0">A</td></tr>
        <tr><td id="two" style="border:4px solid;line-height:20px;padding:0">B</td></tr></table>"#,
    );
    let first = l.box_of(find(&dom, "one")).unwrap();
    let last = l.box_of(find(&dom, "two")).unwrap();
    assert_eq!(last.y - first.y, 24.);
}

#[test]
fn positioned_fields_do_not_split_a_signup_row() {
    let row = |field: &str| {
        page(&format!(
            "<main><h1>Signup</h1><input>{field}<button id=go>Join</button><p id=end>End</p></main>"
        ))
    };
    let (control, reference) = row("");
    for field in [
        "<input id=trap style='position:absolute;opacity:0;left:0;top:0'>",
        "<span style='display:contents'><input id=trap style='position:fixed;opacity:0;left:0;top:0'></span>",
        "<input id=trap type=hidden>",
    ] {
        let (dom, layout) = row(field);
        for id in ["go", "end"] {
            assert_eq!(
                layout.box_of(find(&dom, id)),
                reference.box_of(find(&control, id)),
                "{field} moved {id}"
            );
        }
        let go = find(&dom, "go");
        let b = layout
            .box_of(go)
            .unwrap_or_else(|| panic!("missing button"));
        assert_eq!(
            layout.element_at(b.x + b.width / 2., b.y + b.height / 2.),
            Some(go)
        );
        assert!(matches!(
            layout.visibility(find(&dom, "trap")),
            Visibility::Hidden | Visibility::NotRendered
        ));
    }
}

#[test]
fn fieldset_legend_fits_its_content_and_keeps_its_button() {
    let (dom, layout) = page(
        r#"<fieldset id=set style="width:120px;min-width:0">
        <legend hidden>Hidden</legend><legend style="position:absolute;left:500px">Outside</legend>
        <legend id=title><button id=join>Join</button></legend>
        <legend id=other>Other</legend></fieldset>"#,
    );
    let bounds = |id| {
        layout
            .box_of(find(&dom, id))
            .unwrap_or_else(|| panic!("missing {id}"))
    };
    let (set, title, button, other) = (
        bounds("set"),
        bounds("title"),
        bounds("join"),
        bounds("other"),
    );
    assert!((title.width - button.width - 4.).abs() < 1., "{title:?}");
    assert_eq!(title.y, set.y);
    assert!(other.y >= title.y + title.height && other.width > title.width);
    assert_eq!(
        layout.element_at(button.x + button.width / 2., button.y + button.height / 2.),
        Some(find(&dom, "join"))
    );
}

#[test]
fn fieldset_legends_wrap_and_respect_author_widths() {
    for (style, width) in [("", 120.), ("width:80px;padding:0", 80.)] {
        let (dom, layout) = page(&format!(
            r#"<fieldset style="width:120px;min-width:0"><legend id=title style="{style}">Use the same address for billing and shipping</legend><input id=next></fieldset>"#
        ));
        let title = layout.box_of(find(&dom, "title")).unwrap();
        let next = layout.box_of(find(&dom, "next")).unwrap();
        assert!(
            (title.width - width).abs() < 1. && title.height >= 54.,
            "{title:?}"
        );
        assert!(
            (next.y - title.y - title.height - 5.6).abs() < 1.,
            "{title:?} {next:?}"
        );
    }
}

#[test]
fn empty_inline_hosts_keep_their_position_without_a_hit_target() {
    let (dom, layout) = page(
        r#"<!doctype html><main id=main><h1 id=heading>Settings</h1><x-open id=a></x-open><x-closed id=b></x-closed></main><button id=next>Continue</button>"#,
    );
    let bounds = |id| {
        layout
            .box_of(find(&dom, id))
            .unwrap_or_else(|| panic!("missing {id}"))
    };
    let next = bounds("next");
    assert_eq!(bounds("main"), bounds("heading"));
    for id in ["a", "b"] {
        let r = bounds(id);
        assert_eq!((r.x, r.y), (next.x, next.y));
        assert_eq!((r.width, r.height), (0., 0.));
        assert_eq!(layout.visibility(find(&dom, id)), Visibility::Hidden);
        assert!(!layout.in_viewport(find(&dom, id)));
    }
    assert_eq!(
        layout.element_at(next.x + 2., next.y + 2.),
        Some(find(&dom, "next"))
    );
}

#[test]
fn empty_inline_content_preserves_the_containers_size() {
    let (dom, layout) = page(
        r#"<div id=box style="width:160px;height:40px"><span id=empty></span></div><div id=min style="min-height:35px"><span></span></div>"#,
    );
    let r = layout.box_of(find(&dom, "box")).unwrap();
    assert_eq!((r.width, r.height), (160., 40.));
    assert_eq!(layout.box_of(find(&dom, "min")).unwrap().height, 35.);
    assert_eq!(layout.visibility(find(&dom, "empty")), Visibility::Hidden);
}

#[test]
fn inline_alternative_uses_text_only_without_a_source() {
    for (attrs, width, height) in [
        ("alt=x", 24., 18.),
        ("alt=Photo src=''", 53.34375, 18.),
        ("alt=''", 40., 30.),
        ("", 40., 30.),
        ("alt=x src=pending.png", 40., 30.),
        ("alt=x srcset='photo.png 1x'", 40., 30.),
    ] {
        let (dom, layout) = page(&format!(
            "<!doctype html><p><img id=photo width=40 height=30 {attrs}><button id=go>Next</button></p>"
        ));
        let id = find(&dom, "photo");
        let r = layout.box_of(id).unwrap();
        assert!(
            (r.width - width).abs() <= 2. && (r.height - height).abs() <= 2.,
            "{attrs} {r:?}"
        );
        assert_eq!(
            layout.element_at(r.x + r.width / 2., r.y + r.height / 2.),
            Some(id),
            "{attrs}"
        );
        let button = layout.box_of(find(&dom, "go")).unwrap();
        assert!(
            (button.x - r.x - r.width).abs() < 1.,
            "{attrs} {r:?} {button:?}"
        );
    }
}

#[test]
fn mixed_size_spans_keep_their_own_vertical_bounds() {
    let (dom, layout) = page(
        r#"<p><span id=big style="font-size:24px">big</span> and <small id=small>small</small></p>"#,
    );
    let big = layout.box_of(find(&dom, "big")).unwrap();
    let small = layout.box_of(find(&dom, "small")).unwrap();
    assert!(
        (big.height - 28.).abs() <= 1. && (small.height - 15.).abs() <= 1.,
        "{big:?} {small:?}"
    );
    assert!(small.y > big.y && small.y + small.height <= big.y + big.height);
    let id = find(&dom, "small");
    assert_ne!(layout.element_at(small.x + 3., big.y + 1.), Some(id));
    assert_eq!(layout.element_at(small.x + 3., small.y + 3.), Some(id));
}
#[test]
fn round_corners_are_not_hit() {
    let (dom, l) = page(
        r#"<body style="margin:0"><div id=a style="border-radius:20px;width:100px;height:100px"></div>"#,
    );
    let a = Some(find(&dom, "a"));
    for (x, y) in [(50., 50.), (8., 8.), (1., 50.), (50., 99.), (99., 21.)] {
        assert_eq!(l.element_at(x, y), a, "{x},{y}");
    }
    for (x, y) in [(2., 2.), (98., 2.), (98., 98.), (3., 97.)] {
        assert_ne!(l.element_at(x, y), a, "{x},{y}");
    }
}

/// What is inert is seen but not hit; a modal dialog is not inert itself, wherever it is.
#[test]
fn the_pointer_goes_through_what_is_inert() {
    let html = r#"<style>*{margin:0}</style><button id="under" style="position:absolute;top:0;left:0;width:200px;height:50px">Go</button>
        <div id="over" inert style="position:fixed;inset:0">over<dialog id="d" open style="top:100px;width:200px;height:50px">x</dialog></div>"#;
    let (dom, l) = page(html);
    assert_eq!(l.element_at(10.0, 10.0), Some(find(&dom, "under")));
    assert_eq!(l.covered_by(find(&dom, "under")), None);
    let d = find(&dom, "d");
    let l = Layout::new_with(&dom, Viewport::default(), &[], None, &[d]);
    let b = l.client_rect(d).unwrap_or_else(|| panic!("no box"));
    assert_eq!(l.element_at(b.x + 5.0, b.y + 5.0), Some(d));
    assert_ne!(l.element_at(10.0, 10.0), Some(find(&dom, "under")));
}

#[test]
fn rects_are_those_of_the_boxes() {
    let (dom, l) = page(
        r#"<div id="none" style="display:none">x</div><div id="contents" style="display:contents">x</div>
        <div id="hidden" style="visibility:hidden">x</div><p style="width:60px;font:16px monospace"><b id="b">one two three</b><i id="i"></i></p>"#,
    );
    let count = |id| l.client_rects(find(&dom, id)).len();
    assert_eq!(
        ["none", "contents", "hidden", "b", "i"].map(count),
        [0, 0, 1, 3, 1]
    );
}
