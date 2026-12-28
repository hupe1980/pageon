//! `--dump boxes` over a recording: stylesheets through the environment, flags, determinism.

mod common;

use common::*;
use pageon::{LoadOptions, Replay, Viewport};

const LINKED: pageon::Dump = pageon::Dump::Markdown(pageon::MarkdownOptions {
    links: pageon::MarkdownLinks::Definitions,
    whole_page: false,
    hidden: false,
    from: 0,
});

const PAGE: &str = r#"<!DOCTYPE html><html><head><link rel="stylesheet" href="/s.css"><link rel="stylesheet" href="/missing.css"></head>
<body><main><h1>Shop</h1><button id="buy">Buy</button><input name="trap" style="opacity:0">
<div id="overlay" style="position:fixed;inset:0"></div></main><footer style="margin-top:2000px"><a href="/t">Terms</a></footer></body></html>"#;

fn rec() -> pageon_env::Log {
    log(vec![
        page(
            "https://a.test/",
            200,
            &[("content-type", "text/html")],
            PAGE,
        ),
        page(
            "https://a.test/s.css",
            200,
            &[("content-type", "text/css")],
            "h1 { margin: 0 0 30px 40px }",
        ),
        page("https://a.test/missing.css", 404, &[], "nope"),
    ])
}

#[test]
fn boxes_dump_with_stylesheets_and_flags() {
    let doc = pageon::load(
        "https://a.test/",
        &Replay::new(rec()),
        LoadOptions::default(),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(
        (doc.summary().stylesheets, doc.summary().stylesheets_failed),
        (1, 1)
    );
    let boxes = doc.boxes(Viewport {
        width: 800,
        height: 600,
    });
    assert!(
        boxes.contains("h1 48,"),
        "external stylesheet applied:\n{boxes}"
    );
    assert!(
        boxes.contains("button") && boxes.contains("covered-by:div"),
        "{boxes}"
    );
    assert!(boxes.contains("name=\"trap\" hidden"), "{boxes}");
    assert!(boxes.contains("offscreen"), "{boxes}");
    insta::assert_snapshot!(boxes);
}

#[test]
fn boxes_are_deterministic() {
    let first = pageon::load(
        "https://a.test/",
        &Replay::new(rec()),
        LoadOptions::default(),
    )
    .unwrap_or_else(|e| panic!("{e}"))
    .boxes(Viewport::default());
    for _ in 0..100 {
        let d = pageon::load(
            "https://a.test/",
            &Replay::new(rec()),
            LoadOptions::default(),
        )
        .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(d.boxes(Viewport::default()), first);
    }
}

#[test]
fn buttons_size_to_their_content() {
    let html = r#"<style>body{margin:0}.b{font:14px/20px sans-serif;padding:5px 12px;border:1px solid}</style><button>Go</button><br><button class=b>Approve once</button>"#;
    let doc = pageon::load(
        "https://a.test/",
        &Replay::new(log(vec![page(
            "https://a.test/",
            200,
            &[("content-type", "text/html")],
            html,
        )])),
        LoadOptions::default(),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let boxes = doc.boxes(Viewport {
        width: 800,
        height: 600,
    });
    let heights: Vec<&str> = boxes
        .lines()
        .filter(|l| l.trim_start().starts_with("button "))
        .filter_map(|l| l.split_whitespace().nth(2))
        .filter_map(|wh| wh.split('×').nth(1))
        .collect();
    // Chrome: 21 px with the defaults; 20 + 2 × 5 + 2 × 1 with the page's own.
    assert_eq!(heights, ["21", "32"], "{boxes}");
}

/// A sheet's `media` decides where it applies: a print sheet that hides the navigation does not
/// hide it on screen, a narrow-screen sheet applies only to narrow viewports, and the async-CSS
/// trick (`media="print" onload="this.media='all'"`) applies the sheet once it loads.
#[test]
fn stylesheets_apply_to_their_media_only() {
    let page_html = r#"<!DOCTYPE html><html><head>
<link rel="stylesheet" media="print" href="/print.css">
<link rel="stylesheet" media="print" href="/late.css" onload="this.media='all'">
<style media="(max-width: 600px)">.wide { display: none }</style>
</head><body><nav><a href="/a">Admissions</a></nav><main><h1>Story</h1>
<p class="wide">Wide only</p><p class="late">Late styled</p></main></body></html>"#;
    let rec = site(vec![
        page(
            "https://a.test/",
            200,
            &[("content-type", "text/html")],
            page_html,
        ),
        page(
            "https://a.test/print.css",
            200,
            &[("content-type", "text/css")],
            "nav, footer { display: none }",
        ),
        page(
            "https://a.test/late.css",
            200,
            &[("content-type", "text/css")],
            ".late { display: none }",
        ),
    ]);
    let doc = pageon::load("https://a.test/", &Replay::new(rec), LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let wide = doc.boxes(Viewport {
        width: 1280,
        height: 800,
    });
    let paragraphs = |boxes: &str| {
        boxes
            .lines()
            .filter(|l| l.trim_start().starts_with("p "))
            .count()
    };
    assert!(
        wide.contains("href=\"/a\""),
        "a print sheet hid the navigation:\n{wide}"
    );
    // `.wide` shows, `.late` is hidden by the sheet its onload swapped to all media.
    assert_eq!(paragraphs(&wide), 1, "{wide}");
    let narrow = doc.boxes(Viewport {
        width: 400,
        height: 800,
    });
    assert_eq!(
        paragraphs(&narrow),
        0,
        "the narrow-screen sheet applies:\n{narrow}"
    );
}

/// `<base href>` resolves the page's scripts, stylesheets and links, as Angular apps rely on.
#[test]
fn the_base_url_resolves_scripts_sheets_and_links() {
    let page_html = r#"<!DOCTYPE html><html><head><base href="/app/">
<link rel="stylesheet" href="s.css"><script src="main.js"></script>
</head><body><main><h1>Docs</h1><p class="gone">Hidden by the sheet</p>
<a href="next">Next page</a></main></body></html>"#;
    let rec = site(vec![
        page(
            "https://a.test/docs/page",
            200,
            &[("content-type", "text/html")],
            page_html,
        ),
        page(
            "https://a.test/app/s.css",
            200,
            &[("content-type", "text/css")],
            ".gone { display: none }",
        ),
        page(
            "https://a.test/app/main.js",
            200,
            &[("content-type", "text/javascript")],
            "addEventListener('DOMContentLoaded', () => { const p = document.createElement('p'); p.textContent = 'Scripted ' + document.querySelector('a').href; document.querySelector('main').append(p); });",
        ),
    ]);
    let doc = pageon::load(
        "https://a.test/docs/page",
        &Replay::new(rec),
        LoadOptions::default(),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let md = doc.markdown(Viewport::default(), pageon::Budget::o200k(4000));
    assert!(!md.contains("Hidden by the sheet"), "{md}");
    assert!(md.contains("Scripted https://a.test/app/next"), "{md}");
    let links = doc.view(LINKED, Viewport::default(), pageon::Budget::o200k(4000));
    assert!(links.contains("https://a.test/app/next"), "{links}");
}

/// `--dump layouts` names what made the page compute layouts: a read of a size after a change
/// costs one layout under its own name; a second read with nothing changed is answered from
/// what is at hand.
#[test]
fn the_layouts_dump_names_each_cause() {
    let log = common::site(vec![common::html(
        "https://causes.test/",
        "<!doctype html><div id=a>a</div><script>\
         a.style.width = '10px'; a.offsetWidth; a.offsetWidth;\
         a.style.width = '20px'; a.getBoundingClientRect();\
         </script>",
    )]);
    let env = pageon::Replay::new(log);
    let s = pageon::Session::new(&env);
    let tab = s
        .open("https://causes.test/", pageon::LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let v = tab.view(
        pageon::Dump::Layouts,
        pageon::Viewport::default(),
        pageon::Budget::o200k(4000),
    );
    let row = |name: &str| -> Vec<u64> {
        v.lines()
            .find(|l| l.split_whitespace().next() == Some(name))
            .unwrap_or_else(|| panic!("no {name}: {v}"))
            .split_whitespace()
            .skip(1)
            .map(|n| n.parse().unwrap_or_else(|e| panic!("{e}: {v}")))
            .collect()
    };
    // asks hits kept styles layouts …
    let w = row("offsetWidth");
    assert_eq!((w[0], w[1], w[4]), (2, 1, 1), "{v}");
    let r = row("getBoundingClientRect");
    assert_eq!((r[0], r[1], r[4]), (1, 0, 1), "{v}");
    assert!(
        v.lines().last().is_some_and(|l| l.starts_with("total")),
        "{v}"
    );
}
