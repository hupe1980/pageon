//! Filters and ad block lists: what they refuse stays unsent, and the page goes on without it.

mod common;

use std::process::{Command, Output};

use common::*;
use pageon::{Config, FilterRequest, LoadOptions, Replay};
use pageon_env::Log;

const LIST: &str = "[Adblock Plus 2.0]\n||ads.test^\n||cdn.test/jump$script\n";

/// A shop with a script of its own, an ad, and a redirect that leads to an ad.
fn shop() -> Log {
    let script = |url, body| page(url, 200, &[("content-type", "text/javascript")], body);
    site(vec![
        html(
            "https://shop.test/",
            "<title>Shop</title><h1>Lamp</h1><p id=p>loading</p>
             <script src=/app.js></script><script src=https://ads.test/ad.js></script>
             <script src=https://shop.test/go></script>
             <iframe src=https://ads.test/frame></iframe>
             <a href=https://ads.test/landing>A partner</a>",
        ),
        script("https://shop.test/app.js", "p.textContent = 'EUR 39'"),
        script("https://ads.test/ad.js", "p.textContent = 'BUY NOW'"),
        redirect("https://shop.test/go", "https://ads.test/ad.js"),
        html("https://ads.test/frame", "<p>BUY NOW</p>"),
        html("https://ads.test/landing", "<p>The partner's page</p>"),
    ])
}

fn fetch(args: &[&str]) -> Output {
    let rec = file("filters", &shop());
    Command::new(env!("CARGO_BIN_EXE_pageon"))
        .args(["fetch", "--replay"])
        .arg(rec)
        .args(args)
        .output()
        .unwrap()
}

fn list(name: &str, text: &str) -> String {
    let path = file(name, &Log::default()).with_extension("txt");
    std::fs::write(&path, text).unwrap();
    path.to_str().unwrap().to_owned()
}

#[test]
fn a_page_is_read_without_what_a_list_names() {
    let easy = list("easy", LIST);
    let text = |args: &[&str]| {
        let out = fetch(args);
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let with = text(&["https://shop.test/", "--block", &easy]);
    assert!(
        with.contains("EUR 39") && !with.contains("BUY NOW"),
        "{with}"
    );
    // The ad's own request, the one a redirect leads to, and the frame.
    let log = text(&["https://shop.test/", "--block", &easy, "--dump", "requests"]);
    assert_eq!(log.matches("filter: ||ads.test^").count(), 3, "{log}");
    let without = text(&["https://shop.test/", "--dump", "requests"]);
    assert!(!without.contains("filter:"), "{without}");
    // A page the agent opens is opened, whoever's it is.
    let landing = text(&["https://ads.test/landing", "--block", &easy]);
    assert!(landing.contains("The partner's page"), "{landing}");
    let clicked = text(&["https://shop.test/", "--block", &easy, "--act", "click e2"]);
    assert!(clicked.contains("The partner's page"), "{clicked}");
}

/// SR-002: a wrong list ends the command before a request.
#[test]
fn a_list_that_cannot_be_read_is_a_usage_error() {
    for wrong in [
        list("html", "<!doctype html><title>Not found</title>"),
        list("empty", ""),
        "/nowhere/easylist.txt".into(),
        std::env::temp_dir().to_str().unwrap().into(),
    ] {
        let out = fetch(&["https://shop.test/", "--block", &wrong]);
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{wrong}: {err}");
        assert!(
            err.contains("Adblock Plus") && out.stdout.is_empty(),
            "{err}"
        );
    }
}

#[test]
fn an_embedder_s_filter_is_a_closure() {
    let config = Config::new()
        .filter(|r: &FilterRequest<'_>| (r.kind == "frame").then(|| "no frames".to_owned()))
        .filter(|r: &FilterRequest<'_>| {
            assert_ne!(r.kind, "frame", "the first filter refused it");
            (r.document == "https://shop.test" && r.url.path() == "/ad.js")
                .then(|| "no ads".to_owned())
        });
    let log = config
        .run_on(&Replay::new(shop()), |env| {
            let doc = pageon::load("https://shop.test/", env, LoadOptions::default())
                .unwrap_or_else(|e| panic!("{e}"));
            doc.dump(pageon::Dump::Requests)
        })
        .unwrap();
    assert_eq!(log.matches("filter: no ads").count(), 2, "{log}");
    assert_eq!(log.matches("filter: no frames").count(), 1, "{log}");
}
