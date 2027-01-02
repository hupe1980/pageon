//! Realm and engine creation with and without the startup snapshot. Timing; run with
//! `cargo test --release -p pageon-js --test snapshot_perf -- --ignored --nocapture`.
#![allow(clippy::disallowed_methods)]

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

use pageon_js::{Engine, Limits, RealmConfig};

fn config() -> RealmConfig {
    let url = url::Url::parse("https://a.test/").unwrap_or_else(|e| panic!("{e}"));
    RealmConfig {
        url: url.to_string(),
        origin: "https://a.test".into(),
        navigator: pageon_env::Profile::agent().navigator(),
        viewport: pageon_layout::Viewport::default(),
        stylesheets: Vec::new(),
        client: pageon_net::Client::top(&url),
        net: Rc::default(),
        accept_dialogs: false,
        crypto_key: [7; 32],
    }
}

/// Median engine and realm creation times in ms over `n` rounds.
fn time(n: usize) -> (f64, f64) {
    let (mut engines, mut realms) = (Vec::new(), Vec::new());
    for _ in 0..n {
        let t = Instant::now();
        let mut e = Engine::new(0, 1, Limits::default());
        engines.push(t.elapsed().as_secs_f64() * 1e3);
        let dom = pageon_dom::parse_document("<p>x</p>", pageon_dom::ParseOptions::default());
        let t = Instant::now();
        let r = e.add_realm(Rc::new(RefCell::new(dom)), config());
        realms.push(t.elapsed().as_secs_f64() * 1e3);
        std::hint::black_box(r);
    }
    let mid = |v: &mut Vec<f64>| {
        v.sort_by(f64::total_cmp);
        v[v.len() / 2]
    };
    (mid(&mut engines), mid(&mut realms))
}

#[test]
#[ignore = "timing; run in release"]
fn realm_creation_with_and_without_the_snapshot() {
    let _ = time(5);
    let (e0, r0) = time(51);
    let blob = pageon_js::snapshot::create();
    let size = blob.len();
    pageon_js::snapshot::install(Box::leak(blob.into_boxed_slice()));
    let _ = time(5);
    let (e1, r1) = time(51);
    println!(
        "engine {e0:.2} -> {e1:.2} ms, realm {r0:.2} -> {r1:.2} ms, snapshot {} KiB",
        size / 1024
    );
}
