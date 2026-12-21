//! Layout only. Run with cargo test --release -p pageon-layout --test perf -- --ignored --nocapture.
#![allow(clippy::disallowed_methods)]

use pageon_dom::{ParseOptions, parse_document};
use pageon_layout::{Layout, Viewport};

fn time(html: &str) -> f64 {
    assert!(!html.trim().is_empty(), "empty layout fixture");
    let dom = parse_document(html, ParseOptions::default());
    let _ = Layout::new(&dom, Viewport::default(), &[], None);
    let mut samples = [0.0; 11];
    for sample in &mut samples {
        let start = std::time::Instant::now();
        let layout = Layout::new(&dom, Viewport::default(), &[], None);
        *sample = start.elapsed().as_secs_f64() * 1000.0;
        std::hint::black_box(layout);
    }
    samples.sort_by(f64::total_cmp);
    samples[samples.len() / 2]
}

#[test]
#[ignore = "timing; run in release"]
fn layout_is_fast() {
    let t = time(include_str!("geometry/checkout.html"));
    let b = time(include_str!("geometry/long-list.html"));
    println!("layout p50 checkout {t:.2} ms, long list {b:.2} ms");
    assert!(t < 15.0 && b < 50.0);
}
