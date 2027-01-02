//! Hostile scripts end the script, never the engine.
// Timing a load is the point of these tests.
#![allow(clippy::disallowed_methods)]

mod common;

use common::*;
use pageon::{Document, LoadOptions, PageErrorKind, Replay};

fn load(html: &str) -> (Document, f64) {
    let mut l = log(vec![page(
        "https://a.test/",
        200,
        &[("content-type", "text/html")],
        html,
    )]);
    l.clock = (0..16).collect();
    l.random = vec![7; 20]; // a seed and a 256-bit crypto key per document
    let t = std::time::Instant::now();
    let doc = pageon::load("https://a.test/", &Replay::new(l), LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    (doc, t.elapsed().as_secs_f64())
}

fn kinds(doc: &Document) -> Vec<PageErrorKind> {
    doc.errors().iter().map(|e| e.kind).collect()
}

#[test]
fn endless_loop_hits_the_time_limit() {
    let (doc, secs) = load(
        "<script>function spin() {\n  while (true) {}\n}\nspin()</script><p id=after>after</p>",
    );
    // One task may run 10 s (heavy application bundles need several).
    assert!((10.0..12.0).contains(&secs), "{secs:.1} s");
    assert_eq!(kinds(&doc), [PageErrorKind::TimeLimit]);
    assert_eq!(doc.errors()[0].line, 2, "{}: where it was", doc.errors()[0]);
    assert!(
        doc.dump(pageon::Dump::Html).contains("after"),
        "parsing continued after the script"
    );
}

#[test]
fn allocation_bomb_hits_the_memory_limit() {
    let (doc, secs) = load(
        "<script>var a = []; while (true) a.push(new Array(1e6).fill(1.5));</script><p>after</p>",
    );
    assert!(secs < 3.0, "{secs:.1} s");
    assert!(
        kinds(&doc).contains(&PageErrorKind::MemoryLimit),
        "{:?}",
        doc.errors()
    );
}

/// A frame of another site that fills its memory stops itself, not the page around it.
#[test]
fn a_frame_that_fills_its_memory_leaves_the_page_running() {
    let html = |url: &str, body: &str| page(url, 200, &[("content-type", "text/html")], body);
    let mut l = log(vec![
        html(
            "https://a.test/",
            "<title>t</title><iframe src='https://b.test/'></iframe><script>let n = 0;\
             setInterval(() => { document.title = `tick ${++n}` }, 100)</script>",
        ),
        html(
            "https://b.test/",
            "<script>Promise.resolve().then(() => { const a = []; while (true) a.push(new Array(1e6).fill(1.5)) })</script>",
        ),
    ]);
    l.clock = (0..32).collect();
    l.random = vec![7; 60];
    let doc = pageon::load("https://a.test/", &Replay::new(l), LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(
        !kinds(&doc).contains(&PageErrorKind::MemoryLimit),
        "{:?}",
        doc.errors()
    );
    let html = doc.dump(pageon::Dump::Html);
    let ticks = html
        .split("<title>tick ")
        .nth(1)
        .and_then(|t| t.split('<').next());
    let ticks: u32 = ticks.and_then(|t| t.parse().ok()).unwrap_or_default();
    assert!(ticks >= 5, "{html}");
}

#[test]
fn infinite_recursion_is_a_range_error() {
    let (doc, secs) = load(
        "<script>function f() { return f() + 1 } f()</script><script>document.title = 'still running'</script>",
    );
    assert!(secs < 3.0, "{secs:.1} s");
    assert_eq!(kinds(&doc), [PageErrorKind::Exception]);
    assert!(
        doc.errors()[0].message.contains("call stack"),
        "{:?}",
        doc.errors()
    );
    assert!(doc.dump(pageon::Dump::Html).contains("still running"));
}

#[test]
fn timer_storms_stop_at_the_settle_window() {
    let (doc, secs) = load(
        "<script>setInterval(() => {}, 0); (function again() { setTimeout(again, 0) })();</script>",
    );
    assert!(secs < 3.0, "{secs:.1} s");
    assert!(doc.summary().pending_timers >= 1);
}

#[test]
fn a_load_after_a_terminated_one_works() {
    let _ = load("<script>while (true) {}</script>");
    let (doc, _) = load("<script>document.title = 'fine'</script>");
    assert!(doc.errors().is_empty(), "{:?}", doc.errors());
    assert!(doc.dump(pageon::Dump::Html).contains("<title>fine</title>"));
}

/// Analytics code makes ids by counting how long the clock takes to move. It moves with the
/// reads, not with the machine, so every run counts the same.
#[test]
fn a_script_waiting_for_the_clock_goes_on() {
    let body = "<p id=out></p><script>
        let n = 0, m = 0;
        for (const t = 1 * new Date(); t === 1 * new Date();) n++;
        for (const t = performance.now(); performance.now() === t;) m++;
        document.getElementById('out').textContent = n + ' ' + m;
        </script>";
    let read = || {
        let (doc, _) = load(body);
        assert!(doc.errors().is_empty(), "{:?}", doc.errors());
        text_of(&doc, "out")
    };
    let first = read();
    // Past the reads that are free, each one moves it.
    let first_loop = first.split(' ').next().and_then(|n| n.parse::<u32>().ok());
    assert!(first_loop.is_some_and(|n| n > 0), "{first}");
    assert_eq!(first, read());
}
