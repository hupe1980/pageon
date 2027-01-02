//! Pages started from the startup snapshot behave as pages built without it: the same globals,
//! their own clock and seed, secure-context hiding, built-ins of their own, the heap limit.
//! One test: the snapshot is installed process-wide, so the same checks run first without it
//! and then with it, and must agree.

use std::cell::RefCell;
use std::rc::Rc;

use pageon_js::{Engine, Limits, RealmConfig};
use serde_json::Value;

const CHECKS: &str = r"JSON.stringify([
  Date.now(),
  Math.random(), Math.random(),
  typeof Window, window instanceof Window, typeof document.createElement,
  Object.getOwnPropertyNames(window).length,
  typeof crypto.subtle, typeof toolManager, typeof CredentialsContainer,
  typeof navigator.userAgentData,
  String(new Date(0)),
  document.querySelector('#a').textContent,
  [].foo === undefined,
  Object.getOwnPropertyNames(Element.prototype).length,
  Object.getOwnPropertyNames(Document.prototype).length,
  Object.getOwnPropertyNames(Navigator.prototype).length,
  Object.getOwnPropertyNames(Date).length,
  typeof Element.prototype.animate, typeof scheduler, typeof indexedDB,
  typeof ReadableStream, typeof navigator.sendBeacon,
])";

fn config(url: &str) -> RealmConfig {
    let parsed = url::Url::parse(url).unwrap_or_else(|e| panic!("{e}"));
    RealmConfig {
        url: url.into(),
        origin: parsed.origin().ascii_serialization(),
        navigator: pageon_env::Profile::agent().navigator(),
        viewport: pageon_layout::Viewport::default(),
        stylesheets: Vec::new(),
        client: pageon_net::Client::top(&parsed),
        net: Rc::default(),
        accept_dialogs: false,
        crypto_key: [7; 32],
    }
}

fn eval(e: &mut Engine, ctx: usize, src: &str) -> Value {
    let h = e
        .evaluate(ctx, src)
        .unwrap_or_else(|t| panic!("{}: {src}", t.text));
    e.describe(ctx, h, true)
        .unwrap_or_else(|err| panic!("{err}"))
        .get("value")
        .cloned()
        .unwrap_or(Value::Null)
}

/// What a secure and a non-secure page see, in two engines with their own clock and seed,
/// after a page of the first engine changed a built-in.
fn observe() -> Vec<Value> {
    let mut seen = Vec::new();
    for (now, seed) in [(1_000_000_u64, 1_u64), (5_000_000, 2)] {
        let mut e = Engine::new(now, seed, Limits::default());
        let page = |e: &mut Engine, url: &str| {
            let dom = pageon_dom::parse_document(
                "<!doctype html><p id=a>hello</p>",
                pageon_dom::ParseOptions::default(),
            );
            e.add_realm(Rc::new(RefCell::new(dom)), config(url))
        };
        let secure = page(&mut e, "https://a.test/");
        eval(&mut e, secure, "Array.prototype.foo = 1");
        let plain = page(&mut e, "http://b.test/");
        seen.push(eval(&mut e, secure, CHECKS));
        seen.push(eval(&mut e, plain, CHECKS));
    }
    seen
}

/// A runaway script in a page is stopped by the heap limit, not the process.
fn heap_limit_holds() -> bool {
    let mut e = Engine::new(
        0,
        1,
        Limits {
            heap: 64 << 20,
            ..Limits::default()
        },
    );
    let dom = pageon_dom::parse_document("<!doctype html>", pageon_dom::ParseOptions::default());
    let r = e.add_realm(Rc::new(RefCell::new(dom)), config("https://a.test/"));
    e.evaluate(r, "const a = []; for (;;) a.push(new Array(1e6).fill(1))")
        .is_err()
}

#[test]
fn pages_from_the_snapshot_see_what_built_pages_see() {
    let built = observe();
    assert!(heap_limit_holds(), "heap limit without the snapshot");
    assert!(
        built[0]
            .as_str()
            .is_some_and(|s| s.contains("\"function\"")),
        "{built:?}"
    );
    let blob = pageon_js::snapshot::create();
    assert!(blob.len() > 100_000, "a snapshot of {} bytes", blob.len());
    pageon_js::snapshot::install(Box::leak(blob.into_boxed_slice()));
    let snapped = observe();
    assert_eq!(built, snapped);
    assert!(heap_limit_holds(), "heap limit with the snapshot");
}
