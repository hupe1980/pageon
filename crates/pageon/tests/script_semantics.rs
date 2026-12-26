//! Pages whose scripts write what they see, against what Chromium 155 wrote for the same
//! pages (`tests/fixtures/script_semantics`: a page and its text).

mod common;

use common::*;
use pageon::{LoadOptions, Replay};

const DIR: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/script_semantics"
);

/// The text of the page's `<pre>` elements, once its scripts are done.
fn written(html: &str) -> String {
    let url = "https://a.test/page.html";
    let mut l = log(vec![
        page(url, 200, &[("content-type", "text/html")], html),
        page(
            "https://a.test/slow",
            200,
            &[("content-type", "text/plain")],
            "slow",
        ),
        page(
            "https://a.test/fast",
            404,
            &[("content-type", "text/plain")],
            "",
        ),
    ]);
    l.clock = (0..64).map(|i| 1_700_000_000_000 + i * 1000).collect();
    l.random = (1..=64).collect();
    let options = LoadOptions {
        settle_ms: 4000,
        ..LoadOptions::default()
    };
    let doc = pageon::load(url, &Replay::new(l), options).unwrap_or_else(|e| panic!("{e}"));
    let dom = doc.dom();
    dom.traverse(dom.root())
        .filter_map(|e| match e {
            pageon_dom::Edge::Enter(n) if dom.get(n).is_some_and(|x| x.is_html("pre")) => {
                Some(dom.text(n))
            }
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The text without the spaces at the end of its lines.
fn lines(t: &str) -> String {
    let t: Vec<&str> = t.trim_end().lines().map(str::trim_end).collect();
    t.join("\n")
}

#[test]
fn scripts_see_what_they_see_in_chromium() {
    let mut names: Vec<_> = std::fs::read_dir(DIR)
        .unwrap_or_else(|e| panic!("{DIR}: {e}"))
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "html"))
        .collect();
    names.sort();
    assert!(names.len() >= 36, "the fixtures are missing");
    let read = |p: &std::path::Path| {
        std::fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
    };
    let mut wrong = String::new();
    for p in names {
        let want = lines(&read(&p.with_extension("txt")));
        let got = lines(&written(&read(&p)));
        if got != want {
            wrong += &format!(
                "\n== {}\n-- Chromium\n{}\n-- pageon\n{}\n",
                p.file_stem().unwrap_or_default().to_string_lossy(),
                want,
                got
            );
        }
    }
    assert!(wrong.is_empty(), "{wrong}");
}

/// What a page can repeat without end stops with an error of its own; the page goes on.
#[test]
fn no_page_ends_the_process() {
    let html = r#"<!doctype html><pre id=o></pre><select id=s></select><script>
      let n = 0;
      window.go = () => {
        n++;
        const s = document.createElement("script");
        s.textContent = "go()";
        document.head.append(s);
      };
      go();
      o.append(n > 10 ? "scripts " : "none ");
      s.options.length = 4000000000;
      o.append(s.length, " ");
      s.options.length = 100000;
      o.append(s.length, " ");
      let top = document.createElement("div");
      for (let i = 0; i < 10000; i++) {
        const d = document.createElement("div");
        d.append(top);
        top = d;
      }
      o.append(top.cloneNode(true).childNodes.length, " ");
      const c = new MessageChannel();
      c.port1.onmessage = () => c.port2.postMessage(0);
      c.port2.postMessage(0);
      setTimeout(() => o.append("timer"), 5);
    </script>"#;
    assert_eq!(written(html).trim(), "scripts 0 100000 1 timer");
}

/// A page at a public address whose name starts with `localhost` is not a secure one.
#[test]
fn a_look_alike_host_is_no_secure_context() {
    for (url, want) in [
        ("http://localhost.evil.test/", "false"),
        ("http://evil.test/?://localhost", "false"),
        ("http://localhost:81/", "true"),
        ("https://a.test/", "true"),
    ] {
        let html = "<pre id=o></pre><script>o.append(isSecureContext)</script>";
        let l = site(vec![page(url, 200, &[("content-type", "text/html")], html)]);
        let doc = pageon::load(url, &Replay::new(l), corpus_options())
            .unwrap_or_else(|e| panic!("{url}: {e}"));
        assert_eq!(text_of(&doc, "o"), want, "{url}");
    }
}

/// The drawings of `tests/fixtures/canvas` on pageon's canvas, against Chromium's.
#[test]
fn drawings_have_the_pixels_of_chromium() {
    let scenes = include_str!("fixtures/canvas/scenes.js");
    let compare = include_str!("fixtures/canvas/compare.js");
    let chromium = include_str!("fixtures/canvas/chromium.txt").trim_end();
    let got = written(&format!(
        "<!doctype html><pre id=o></pre><script>{scenes}\nconst chromium = `{chromium}`.split('\\n');\n{compare}</script>"
    ));
    assert_eq!(
        got.trim_end(),
        format!("{} scenes", chromium.lines().count())
    );
}
