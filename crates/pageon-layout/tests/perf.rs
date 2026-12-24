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

/// CSS serialization during capture. Both paths use the same laid-out document.
#[test]
#[ignore = "timing; run in release on a quiet host"]
fn profile_snapshot_styles() {
    use pageon_dom::Edge;
    use std::{hint::black_box, time::Instant};

    use std::fmt::Write;
    let mut unique = String::new();
    for z in 0..3000 {
        write!(
            unique,
            r#"<span style="position:relative;z-index:{z}">Text</span>"#
        )
        .unwrap();
    }
    for (name, html) in [
        ("long-list", include_str!("geometry/long-list.html")),
        ("unique", unique.as_str()),
    ] {
        let dom = parse_document(html, ParseOptions::default());
        let layout = Layout::new(&dom, Viewport::default(), &[], None);
        let ids: Vec<_> = dom
            .traverse(dom.root())
            .filter_map(|edge| match edge {
                Edge::Enter(id) if dom.get(id)?.local_name().is_some() => Some(id),
                _ => None,
            })
            .collect();
        let mut read = layout.snapshot_style_reader();
        for &id in &ids {
            assert_eq!(read(id).as_deref(), layout.snapshot_styles(id).as_ref());
        }
        let mut single = [0; 11];
        let mut batch = [0; 11];
        for i in 0..11 {
            for shared in [i % 2 == 0, i % 2 != 0] {
                let start = Instant::now();
                if shared {
                    let mut read = layout.snapshot_style_reader();
                    for &id in &ids {
                        black_box(read(id));
                    }
                } else {
                    for &id in &ids {
                        black_box(layout.snapshot_styles(id));
                    }
                }
                (if shared { &mut batch } else { &mut single })[i] = start.elapsed().as_micros();
            }
        }
        single.sort_unstable();
        batch.sort_unstable();
        println!(
            "{name} median us: one_off={} reader={}",
            single[5], batch[5]
        );
    }
}

/// A page that changes one element and reads geometry, again and again (a script measuring
/// in a loop): each layout takes the previous one's unchanged boxes over.
#[test]
#[ignore = "timing; run in release"]
fn mutate_and_measure_loop() {
    use pageon_dom::{Edge, NodeData};
    use pageon_layout::LayoutOptions;
    let mut html = String::from("<main>");
    for i in 0..1000 {
        html.push_str(&format!(
            "<section><h3>Item {i}</h3><p>Some text for item {i} that wraps a little.</p>\
             <ul><li>a</li><li>b</li></ul></section>"
        ));
    }
    html.push_str("</main><div id=probe>0</div>");
    let mut dom = parse_document(&html, ParseOptions::default());
    let probe = dom
        .traverse(dom.root())
        .find_map(|e| match e {
            Edge::Enter(id) if dom.get(id)?.attr("id") == Some("probe") => Some(id),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no probe"));
    let elements = dom
        .traverse(dom.root())
        .filter(|e| matches!(e, Edge::Enter(id) if matches!(dom.get(*id).map(|n| &n.data), Some(NodeData::Element { .. }))))
        .count();
    let vp = Viewport::default();
    let mut styler = pageon_style::Styler::with_metrics(
        vp.width as f32,
        vp.height as f32,
        "about:blank",
        pageon_layout::font_metrics(),
    );
    let changes = dom.take_style_changes();
    styler.sync(&dom, &changes, pageon_style::Page::default());
    let mut prev: Option<Layout> = None;
    // What changed since the last layout, as the realm keeps it: only that part is rebuilt.
    let mut damage = pageon_layout::Damage::default();
    let iterations: u32 = std::env::var("PAGEON_PERF_ITER")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1000);
    let mut first = 0.0;
    let start = std::time::Instant::now();
    for i in 0..iterations {
        let t = std::time::Instant::now();
        let text = dom
            .children(probe)
            .next()
            .unwrap_or_else(|| panic!("no text"));
        let _ = dom.set_text(text, &i.to_string());
        let changes = dom.take_style_changes();
        damage.record(&dom, &changes);
        let restyled = styler.sync(&dom, &changes, pageon_style::Page::default());
        damage.record_restyle(&restyled.changed);
        let opts = LayoutOptions {
            styles: Some(&styler),
            damage: Some(&damage),
            ..LayoutOptions::default()
        };
        let l = Layout::again(&dom, vp, &[], None, &opts, prev.take());
        damage.reset();
        std::hint::black_box(l.box_of(probe));
        if i == 0 {
            first = t.elapsed().as_secs_f64() * 1000.0;
        }
        prev = Some(l);
    }
    let total = start.elapsed().as_secs_f64() * 1000.0;
    let s = prev.map(|l| l.reuse_stats()).unwrap_or_default();
    println!(
        "{elements} elements: first {first:.2} ms, {iterations} mutate+measure {total:.0} ms \
         ({:.3} ms each); last: {s:?}",
        total / f64::from(iterations)
    );
}
