//! Text in the colour of what lies behind it is hidden text, and text on a picture is not.

mod common;

use common::*;
use pageon::{Budget, LoadOptions, Mode, Replay, Session, Tab};

fn open<'s>(session: &'s Session<Replay>, url: &str, o: LoadOptions) -> (Tab<'s, Replay>, String) {
    let mut tab = session
        .open(url, o)
        .unwrap_or_else(|e| panic!("{url}: {e}"));
    tab.set_view(Budget::o200k(100_000), Mode::Full);
    let view = tab.observe();
    (tab, view)
}

const PAGE: &str = r#"<!doctype html><title>Shop</title><style>
body { margin: 0 }
.dark { background: #111; color: #fff }
.hero { position: relative; height: 80px }
.hero img, .hero i { position: absolute; inset: 0; width: 100%; height: 100% }
.hero p { position: relative }
.pseudo { position: relative; color: #fff }
.pseudo::before { content: ""; position: absolute; inset: 0; background: #036; z-index: -1 }
</style><main><h1>Shop</h1>
<p style="color:#fff">HIDE white on the page</p>
<p style="color:#fff;background:#fff">HIDE white on its own white</p>
<div style="background:#eee"><p style="color:#eeeeef">HIDE grey on grey</p></div>
<p style="color:#f5f5f5">HIDE nearly white</p>
<div class=dark><p style="color:#121212">HIDE dark on dark</p><p>SEEN white on dark</p></div>
<div class=dark><p style="position:absolute;top:2000px">HIDE moved off the dark</p></div>
<p style="opacity:.04">HIDE faded</p>
<p style="font-size:1px">HIDE tiny</p>
<p style="font-size:0"><b style="font-size:16px">SEEN in a line without height</b></p>
<p style="color:rgba(0,0,0,.05)">HIDE thin colour</p>
<p>SEEN before <span style="color:#fff">HIDE inside a line</span></p>
<p style="color:#ddd">SEEN light grey</p>
<p style="color:#fff;text-shadow:0 0 2px #000">SEEN by its shadow</p>
<div class=hero><img src="/none.png" alt=""><p style="color:#fff">SEEN on a photo</p></div>
<div class=hero><i style="background:#024"></i><p style="color:#fff">SEEN on a box behind</p></div>
<div style="background:linear-gradient(#000,#333)"><p style="color:#fff">SEEN on a gradient</p></div>
<div style="background:#fff url(/none.png)"><p style="color:#fff">SEEN on a background picture</p></div>
<div style="background:rgba(0,0,0,.7)"><p style="color:#fff">SEEN on a veil</p></div>
<div style="filter:invert(1)"><p style="color:#fff">SEEN inverted</p></div>
<p class=pseudo style="z-index:0">SEEN on its pseudo-element</p>
<button style="background:#06c;color:#fff">SEEN button</button>
</main>"#;

fn with(mark: &str, text: &str) -> usize {
    text.matches(mark).count()
}

#[test]
fn text_in_the_colour_of_its_backdrop_is_hidden() {
    let doc = pageon::parse(PAGE, "https://shop.test/");
    let md = doc.markdown(Budget::o200k(8000));
    assert_eq!(with("HIDE", &md), 0, "{md}");
    assert_eq!(with("SEEN", PAGE), with("SEEN", &md), "{md}");
}

#[test]
fn the_view_marks_it() {
    let session = Session::new(Replay::new(site(vec![html("https://shop.test/", PAGE)])));
    let (_tab, view) = open(&session, "https://shop.test/", LoadOptions::default());
    for line in view.lines() {
        let hidden = line.trim_start().starts_with("hidden-text");
        assert!(!line.contains("HIDE") || hidden, "{line}\n{}", view);
        assert!(!line.contains("SEEN") || !hidden, "{line}\n{}", view);
    }
    assert_eq!(with("HIDE", &view), with("HIDE", PAGE), "{}", view);
}

#[test]
fn a_dark_page_is_read() {
    for style in ["html{background:#000}", "body{background:#000}"] {
        let page = format!(
            "<style>{style} body{{color:#fff}}</style><p>SEEN</p><p style='color:#000'>HIDE</p><p style='position:absolute;top:3000px'>SEEN far down</p>"
        );
        let md = pageon::parse(&page, "https://shop.test/").markdown(Budget::o200k(800));
        assert_eq!(
            (with("SEEN", &md), with("HIDE", &md)),
            (2, 0),
            "{style}: {md}"
        );
    }
}

#[test]
fn text_scrolled_out_of_a_box_lies_on_what_is_behind_the_box() {
    const ROW: &str = "display:flex;width:300px;overflow:auto";
    const ITEM: &str = "flex:none;width:400px";
    let page = format!(
        "<body style='margin:0'><main><div style='background:#000;color:#fff;width:300px'><div style='{ROW}'>\
         <p style='{ITEM}'>SEEN first</p><p style='{ITEM}'>SEEN later</p>\
         <p style='{ITEM};color:#000'>HIDE black on black</p>\
         <p style='{ITEM};background:#fff'>HIDE white on its own white</p></div></div>\
         <div style='position:relative;width:300px;height:60px'>\
         <img src='/none.png' alt='' style='position:absolute;width:300px;height:60px'>\
         <div style='position:relative;color:#fff;{ROW}'><p style='{ITEM}'>SEEN on a photo</p>\
         <p style='{ITEM}'>SEEN later on a photo</p></div></div>\
         <div style='{ROW};color:#fff'><p style='{ITEM}'>HIDE first</p><p style='{ITEM}'>HIDE later</p></div>\
         <div style='background:#000;color:#fff;height:50px;overflow:auto'><p style='height:400px'>SEEN top</p><p>SEEN below</p></div></main>"
    );
    let md = pageon::parse(&page, "https://shop.test/").markdown(Budget::o200k(800));
    assert_eq!(
        (with("SEEN", &md), with("HIDE", &md)),
        (with("SEEN", &page), 0),
        "{md}"
    );
}

#[test]
fn a_frame_without_a_background_shows_the_page_around_it() {
    let session = Session::new(Replay::new(site(vec![
        html(
            "https://shop.test/",
            "<body style='background:#000'><iframe src='/in' width=300 height=100></iframe>",
        ),
        html(
            "https://shop.test/in",
            "<p style='color:#fff'>SEEN in a frame</p><p style='color:#fff;background:#fff'>HIDE</p>",
        ),
    ])));
    let (_tab, view) = open(&session, "https://shop.test/", LoadOptions::default());
    let line = |t: &str| {
        let l = view.lines().find(|l| l.contains(t));
        l.unwrap_or_else(|| panic!("{t}: {}", view))
            .trim_start()
            .to_string()
    };
    assert!(!line("SEEN").starts_with("hidden-text"), "{}", view);
    assert!(line("HIDE").starts_with("hidden-text"), "{}", view);
}

#[test]
fn the_mask_leaves_text_on_a_picture() {
    let page = r#"<body style="margin:0;background:#fff">
        <div style="position:relative;height:90px"><i style="position:absolute;inset:0;background:#024"></i>
        <p style="position:relative;color:#fff">White on blue</p></div>
        <div style="background:linear-gradient(#000,#333)"><p style="color:#fff">White on a gradient</p></div>
        <p style="color:#fff">White on white</p>"#;
    let session = Session::new(Replay::new(site(vec![html("https://shop.test/", page)])));
    let (mut tab, _) = open(&session, "https://shop.test/", LoadOptions::default());
    let shot = tab
        .screenshot(&pageon::ScreenshotOptions {
            mask: true,
            ..Default::default()
        })
        .unwrap_or_else(|e| panic!("{e}"));
    let note = "masked: 0 third-party frames, 1 unreadable text";
    assert!(shot.notes.iter().any(|n| n == note), "{:?}", shot.notes);
}

/// SR-003: very many boxes neither stall the view nor bring hidden text back.
#[test]
#[allow(clippy::disallowed_methods)]
fn a_page_of_many_boxes_cannot_switch_it_off() {
    let mut page = String::from("<body>");
    for _ in 0..4000 {
        page.push_str(
            "<i style='position:absolute;top:0;left:0;width:9px;height:9px;background:#fff'></i>",
        );
    }
    for i in 0..1500 {
        page.push_str(&format!("<p style='color:#fff'>HIDE {i}</p>"));
    }
    let start = std::time::Instant::now();
    let md = pageon::parse(&page, "https://shop.test/").markdown(Budget::o200k(80_000));
    assert_eq!(with("HIDE", &md), 0);
    assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
    println!("{:?}", start.elapsed());
}
