//! `ImageData` is held by script alone: a page that reads pixels every frame and drops them
//! gives the memory back, and the realm keeps nothing for an object.

use std::cell::RefCell;
use std::rc::Rc;

use pageon_js::{Engine, Limits, RealmConfig};

fn engine() -> (Engine, usize) {
    let mut e = Engine::new(0, 1, Limits::default());
    let dom = pageon_dom::parse_document(
        "<!doctype html><canvas id=c width=256 height=256></canvas>",
        pageon_dom::ParseOptions::default(),
    );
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

fn run(e: &mut Engine, realm: usize, src: &str) {
    if let Err(t) = e.evaluate(realm, src) {
        panic!("{}: {src}", t.text);
    }
}

/// Bytes of array buffers alive after a full collection.
fn external(e: &mut Engine, realm: usize) -> usize {
    e.with_cx(realm, |cx| {
        cx.scope.low_memory_notification();
        cx.scope.get_heap_statistics().external_memory()
    })
    .unwrap_or(usize::MAX)
}

fn slab(e: &Engine, realm: usize) -> usize {
    e.realm(realm).map_or(0, |r| r.st.borrow().slab.len())
}

#[test]
fn dropped_image_data_is_collected() {
    const EACH: usize = 256 * 256 * 4;
    let (mut e, realm) = engine();
    run(
        &mut e,
        realm,
        "const g = document.getElementById('c').getContext('2d'); g.fillRect(0, 0, 9, 9); \
         globalThis.kept = [g.getImageData(0, 0, 256, 256)];",
    );
    let (before, objects) = (external(&mut e, realm), slab(&e, realm));
    assert!(before >= EACH, "the kept pixels are not counted: {before}");
    // 600 frames of 256 KiB each (150 MiB), read, made and constructed, all dropped; and 20
    // more kept.
    run(
        &mut e,
        realm,
        "for (let i = 0; i < 200; i++) { g.getImageData(0, 0, 256, 256).data[0] = 1; \
         g.createImageData(256, 256).data[0] = 1; new ImageData(256, 256).data[0] = 1; } \
         for (let i = 0; i < 20; i++) kept.push(g.createImageData(kept[0]));",
    );
    let after = external(&mut e, realm);
    assert!(
        after >= before + 20 * EACH && after < before + 24 * EACH,
        "{before} bytes before, {after} after"
    );
    // The realm holds the size once, not the objects.
    assert_eq!(slab(&e, realm), objects, "slab entries for dropped objects");
    // What script keeps stays whole.
    run(
        &mut e,
        realm,
        "if (kept.length !== 21 || kept.some(d => d.width !== 256 || d.data.length !== 262144) \
         || kept[0].data[3] !== 255) throw new Error('kept pixels lost');",
    );
    run(&mut e, realm, "kept.length = 0;");
    let freed = external(&mut e, realm);
    assert!(freed + 21 * EACH <= after, "{after} bytes, then {freed}");
}
