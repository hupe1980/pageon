//! Speed (release): layout, accessibility tree and the `ax` view together under 30 ms for a
//! typical page and under 150 ms for 3,000 elements.
//! Run with `cargo test --release -p pageon --test observe_perf -- --ignored --nocapture`.
// A timing harness measures wall time on purpose; it is not engine code.
#![allow(clippy::disallowed_methods)]

use pageon::{Budget, Viewport};

fn time(name: &str) -> f64 {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../bench/fixtures/pages");
    let html = std::fs::read_to_string(dir.join(name)).unwrap_or_else(|e| panic!("{e}"));
    let doc = pageon::parse(&html, "https://a.test/");
    let _ = doc.ax(Viewport::default(), Budget::o200k(4000));
    let t = std::time::Instant::now();
    for _ in 0..5 {
        let _ = doc.ax(Viewport::default(), Budget::o200k(4000));
    }
    t.elapsed().as_secs_f64() * 1000.0 / 5.0
}

#[test]
#[ignore = "timing; run in release"]
fn observation_is_fast() {
    let (typical, big) = (time("checkout.html"), time("long-list.html"));
    println!("typical page {typical:.1} ms, 3,000 elements {big:.1} ms");
    assert!(typical < 30.0 && big < 150.0);
}

#[test]
#[ignore = "timing; run in release on a quiet host"]
fn many_navigation_regions_are_bounded() {
    let source = "<nav><a href='/'>A</a><a href='/'>B</a><a href='/'>C</a><a href='/'>D</a><a href='/'>E</a></nav>".repeat(1000);
    let doc = pageon::parse(&source, "https://a.test/");
    let capture = doc.capture(Viewport::default());
    let budget = Budget::o200k(4000);
    let render = || pageon_agent::ax(&capture, budget);
    let view = render();
    assert!(budget.count(&view) <= 4000);
    assert!(view.contains("… 5 more: link×5"));
    let mut samples = [std::time::Duration::ZERO; 5];
    for sample in &mut samples {
        let start = std::time::Instant::now();
        let result = render();
        *sample = start.elapsed();
        assert_eq!(view, result);
    }
    samples.sort();
    println!("1000 navigation regions, 5000 links: {:?}", samples[2]);
    assert!(samples[2] < std::time::Duration::from_millis(50));
}

/// Fresh documents in a warm process. Capture reuses the layout timed immediately
/// before it. This excludes script execution, network and process startup.
#[test]
#[ignore = "timing; run in release on a quiet host"]
fn observation_stages() {
    if let Some(path) = std::env::var_os("PAGEON_PROFILE_HTML") {
        let html = std::fs::read_to_string(path).unwrap_or_else(|e| {
            panic!("cannot read PAGEON_PROFILE_HTML as UTF-8 ({:?})", e.kind())
        });
        return profile_document("local.html", &html);
    }
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../bench/fixtures/pages");
    for name in ["checkout.html", "long-list.html", "modal-cover.html"] {
        let html = std::fs::read_to_string(dir.join(name)).unwrap();
        profile_document(name, &html);
    }
}

fn profile_document(name: &str, html: &str) {
    use std::hint::black_box;
    use std::time::Instant;

    let viewport = Viewport::default();
    let budget = Budget::o200k(4000);
    let reference = pageon::parse(html, "https://a.test/").ax(viewport, budget);
    let mut samples = [[0u128; 11]; 4];
    for i in 0..11 {
        let start = Instant::now();
        let doc = pageon::parse(black_box(html), "https://a.test/");
        let parsed = Instant::now();
        let layout = black_box(doc.layout(viewport));
        let laid_out = Instant::now();
        let capture = doc.capture(viewport);
        let captured = Instant::now();
        let view = pageon_agent::ax(black_box(&capture), budget);
        let rendered = Instant::now();
        assert!(std::rc::Rc::ptr_eq(&layout, &doc.layout(viewport)));
        assert!(view == reference, "inconsistent observation for {name}");
        let marks = [start, parsed, laid_out, captured, rendered];
        for (stage, times) in samples.iter_mut().zip(marks.windows(2)) {
            stage[i] = (times[1] - times[0]).as_micros();
        }
    }
    let [parse, layout, capture, render] = samples.map(|mut times| {
        times.sort_unstable();
        times[5]
    });
    println!(
        "{name} median us: parse={parse} style_layout={layout} capture={capture} ax_view={render}"
    );
}

#[test]
fn local_profile_keeps_input_out_of_diagnostics() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("private-filename.html");
    for (input, expected) in [
        (None, "NotFound"),
        (Some(&b"\xff"[..]), "InvalidData"),
        (
            Some(&b"<title>private-content</title><p>Hello</p>"[..]),
            "local.html median us",
        ),
    ] {
        if let Some(bytes) = input {
            std::fs::write(&path, bytes).unwrap();
        }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "observation_stages", "--nocapture"])
            .env("PAGEON_PROFILE_HTML", &path)
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&output.stdout);
        let err = String::from_utf8_lossy(&output.stderr);
        for stream in [&log, &err] {
            assert!(!stream.contains("private-filename"));
            assert!(!stream.contains("private-content"));
        }
        let success = expected.starts_with("local.html");
        assert_eq!(output.status.success(), success);
        assert!(log.contains(expected) || err.contains(expected));
        assert_eq!(log.matches("median us").count(), usize::from(success));
    }
}

/// Adjacent spans share one paragraph but have distinct computed styles.
#[test]
#[ignore = "timing; run in release on a quiet host"]
fn dense_inline_capture() {
    use std::fmt::Write;
    let mut html = String::new();
    for z in 0..3000 {
        write!(
            html,
            r#"<span style="position:relative;z-index:{z}">Text</span>"#
        )
        .unwrap();
    }
    profile_document("dense-inline", &html);
}

#[test]
#[ignore = "timing; run in release on a quiet host"]
fn extracting_a_thousand_items_is_fast() {
    let items: String = (0..1000)
        .map(|i| format!("<li class=p><h2>Item {i}</h2><span class=price>${i}.99</span><a href=/i/{i}>More</a><button>Add</button></li>"))
        .collect();
    let doc = pageon::parse(&format!("<ul>{items}</ul>"), "https://a.test/");
    let schema = pageon::data::Schema::parse(&serde_json::json!({
        "items": "li.p",
        "fields": {"name": "h2", "price": {"css": ".price", "type": "number"}, "url": {"css": "a", "type": "url"}}
    }))
    .unwrap_or_else(|e| panic!("{e}"));
    let first = pageon::data::extract(&doc, &schema, &|_| None);
    assert_eq!(first.count, 1000);
    let t = std::time::Instant::now();
    for _ in 0..5 {
        let _ = pageon::data::extract(&doc, &schema, &|_| None);
    }
    let ms = t.elapsed().as_secs_f64() * 1000.0 / 5.0;
    println!("1,000 items {ms:.1} ms");
    assert!(ms < 50.0, "{ms:.1} ms");
}
