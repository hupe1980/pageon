//! What a page writes takes effect (spec 178): each finding of the audit is a check in one of two
//! pages; `later.html` holds those that need the page's clock, its frames or the network.

mod common;

use common::*;
use pageon::{LoadOptions, Replay, Session};

fn run(page: &str, more: Vec<pageon_env::Exchange>) -> usize {
    let mut all = vec![html("https://p.test/", page)];
    all.extend(more);
    let env = Replay::new(site(all));
    let session = Session::new(&env);
    let tab = session
        .open("https://p.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let out = text_of(tab.document(), "out");
    let results: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"));
    let failed: Vec<_> = results.iter().filter(|(_, v)| **v != true).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    results.len()
}

#[test]
fn writes_take_effect() {
    let n = run(include_str!("fixtures/web-platform/writes.html"), vec![]);
    assert_eq!(n, 43);
}

#[test]
fn addresses_frames_text_and_time() {
    let n = run(
        include_str!("fixtures/web-platform/later.html"),
        vec![
            html(
                "https://p.test/in.html",
                "<title>in</title><iframe srcdoc='<title>deep</title>'></iframe>",
            ),
            page(
                "https://p.test/latin.txt",
                200,
                &[("content-type", "text/plain")],
                "\u{e9}",
            ),
        ],
    );
    assert_eq!(n, 20);
}

/// What inline addresses and early windows must not open: a frame of another origin and a frame
/// whose sandbox forbids scripts.
#[test]
fn inline_addresses_and_early_windows_keep_the_boundaries() {
    let n = run(
        include_str!("fixtures/web-platform/boundaries.html"),
        vec![html(
            "https://other.test/",
            "<title>other</title><script>
                 addEventListener('message', async (e) => {
                   const got = await fetch(e.data).then((r) => r.text(), () => 'refused');
                   e.source.postMessage(got, '*');
                 });
                 parent.postMessage('ready', '*');
                 </script>",
        )],
    );
    assert_eq!(n, 4);
}

#[test]
fn frames_that_insert_frames_come_to_an_end() {
    let env = Replay::new(site(vec![html(
        "https://p.test/",
        "<p id=out>0</p><script>
         window.more = () => {
           out.textContent = +out.textContent + 1;
           const f = document.createElement('iframe');
           f.srcdoc = '<script>parent.more()<\\/script>';
           document.body.append(f);
         };
         addEventListener('load', more);
         </script>",
    )]));
    let session = Session::new(&env);
    let tab = session
        .open("https://p.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let made: usize = text_of(tab.document(), "out").parse().unwrap_or(0);
    assert!((2..=pageon::MAX_FRAMES + 1).contains(&made), "{made}");
}
