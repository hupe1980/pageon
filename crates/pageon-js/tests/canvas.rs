//! Drawing stays within its limits of time and memory, whatever a page asks for.

// Real time is what these tests are about.
#![allow(clippy::disallowed_methods)]

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use pageon_js::{Engine, Limits, RealmConfig};

fn engine() -> (Engine, usize) {
    let mut e = Engine::new(0, 1, Limits::default());
    let dom = pageon_dom::parse_document("<!doctype html>", pageon_dom::ParseOptions::default());
    let url = url::Url::parse("https://a.test/").unwrap_or_else(|e| panic!("{e}"));
    let realm = e.add_realm(
        Rc::new(RefCell::new(dom)),
        RealmConfig {
            url: url.as_str().into(),
            origin: url.origin().ascii_serialization(),
            navigator: pageon_env::Profile::agent().navigator(),
            viewport: pageon_layout::Viewport::default(),
            stylesheets: Vec::new(),
            client: pageon_net::Client::top(&url),
            net: Rc::default(),
            accept_dialogs: false,
            crypto_key: [7; 32],
        },
    );
    (e, realm)
}

fn run(e: &mut Engine, realm: usize, src: &str) -> String {
    let h = e
        .evaluate(realm, src)
        .unwrap_or_else(|t| panic!("{}: {src}", t.text));
    let v = e.describe(realm, h, true).unwrap_or_default();
    e.release(h);
    match &v["value"] {
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// How long one call may take: a second as built for release, more without optimization.
const LONGEST: Duration = Duration::from_secs(if cfg!(debug_assertions) { 8 } else { 1 });

#[test]
fn no_drawing_call_takes_long_or_panics() {
    let (mut e, realm) = engine();
    let script = include_str!("canvas/extreme.js");
    run(&mut e, realm, &format!("{{{script}}}"));
    for _ in 0..40_000 {
        let start = Instant::now();
        let name = run(&mut e, realm, "step()");
        assert!(!name.contains("threw"), "{name}");
        assert!(start.elapsed() < LONGEST, "{name}: {:?}", start.elapsed());
    }
}

#[test]
fn counts_a_page_chooses_are_bounded() {
    let (mut e, realm) = engine();
    run(
        &mut e,
        realm,
        "globalThis.g = document.createElement('canvas').getContext('2d'); \
         globalThis.many = new Path2D(); many.lineTo(0, 0); \
         globalThis.long = 'M0 0' + 'L5 5L9 1'.repeat(400000);",
    );
    for call in [
        // A dash of a millionth of a pixel.
        "g.setLineDash([1e-6, 1e-6]); g.beginPath(); g.moveTo(0, 0); g.lineTo(1e6, 9); g.stroke()",
        // Curves whose size asks for ever more steps.
        "g.fill(new Path2D('M0 0A1e40 1e40 0 1 1 1e30 0'))",
        "g.stroke(new Path2D('M0 0A1e40 1e40 0 1 1 1e30 0'))",
        "g.setLineDash([]); g.beginPath(); g.arc(0, 0, 1e30, 0, 7); g.stroke()",
        "g.isPointInStroke(5, 5)",
        // A path of more parts than are kept.
        "many = new Path2D(long); 1",
        "for (let i = 0; i < 40; i++) many.addPath(many); 1",
        "g.fill(many)",
        "g.isPointInPath(many, 5, 5)",
        "g.clip(many)",
        "for (let i = 0; i < 1e5; i++) g.save()",
        "for (let i = 0; i < 1e5; i++) g.restore()",
    ] {
        let start = Instant::now();
        run(&mut e, realm, call);
        assert!(start.elapsed() < LONGEST, "{call}: {:?}", start.elapsed());
    }
}

#[test]
fn pictures_share_one_limit_and_give_their_memory_back() {
    let (mut e, realm) = engine();
    // 64 MB each: four fill the limit.
    let lost = run(
        &mut e,
        realm,
        "globalThis.all = Array.from({ length: 6 }, () => { \
           const g = new OffscreenCanvas(4000, 4000).getContext('2d'); g.fillRect(0, 0, 1, 1); return g; }); \
         all.map(g => g.isContextLost()).join()",
    );
    assert_eq!(lost, "false,false,false,false,true,true");
    let again = run(
        &mut e,
        realm,
        "all[0].canvas.width = 0; all[5].fillRect(0, 0, 1, 1); \
         const b = all[1].canvas.transferToImageBitmap(); \
         const full = (all[4].fillRect(0, 0, 1, 1), all[4].isContextLost()); b.close(); all[4].fillRect(0, 0, 1, 1); \
         [all[5].isContextLost(), full, all[4].isContextLost(), all[4].getImageData(0, 0, 1, 1).data[3]].join()",
    );
    assert_eq!(again, "false,true,false,255");
    // Measuring text takes none.
    let measured = run(
        &mut e,
        realm,
        "Array.from({ length: 50 }, () => { \
           const g = new OffscreenCanvas(4000, 4000).getContext('2d'); \
           return g.measureText('abc').width > 0 && !g.isContextLost(); }).every(Boolean)",
    );
    assert_eq!(measured, "true");
}
