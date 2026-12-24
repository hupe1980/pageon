//! A page's subresources load side by side: its stylesheets and scripts, a module's static
//! imports, and the `fetch()`es a script starts together. Each is sent once.
// Timing the loads from outside is the point of these tests.
#![allow(clippy::disallowed_methods)]

mod common;

use std::collections::HashMap;
use std::io::{Read as _, Write as _};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Every request but the page waits this long.
const DELAY: Duration = Duration::from_millis(400);

const PAGE: &str = r#"<title>t</title>
<link rel=stylesheet href=/a.css><link rel=stylesheet href=/b.css><link rel=stylesheet href=/c.css>
<script src=/one.js></script><script src=/two.js></script><script src=/three.js></script>
<script type=module src=/m.js></script>
<p id=out></p>"#;

fn body(path: &str) -> (&'static str, &'static str) {
    match path {
        "/" => ("text/html", PAGE),
        "/one.js" => (
            "text/javascript",
            "Promise.all(['/d1','/d2','/d3'].map(u => fetch(u).then(r => r.text())))
               .then(t => document.getElementById('out').append(' data:' + t.join('')));",
        ),
        "/two.js" | "/three.js" => ("text/javascript", "window.n = (window.n || 0) + 1;"),
        "/m.js" => (
            "text/javascript",
            "import {x} from '/x.js'; import {y} from '/y.js'; import {z} from '/z.js';
             document.getElementById('out').append(' module:' + x + y + z + window.n);",
        ),
        "/x.js" => ("text/javascript", "export const x = 'X';"),
        "/y.js" => ("text/javascript", "export const y = 'Y';"),
        "/z.js" => ("text/javascript", "export const z = 'Z';"),
        "/d1" => ("text/plain", "1"),
        "/d2" => ("text/plain", "2"),
        "/d3" => ("text/plain", "3"),
        _ => ("text/css", "p{color:red}"),
    }
}

type Seen = Arc<Mutex<HashMap<String, usize>>>;
type First = Arc<Mutex<Option<Instant>>>;

fn serve() -> (String, Seen, First) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap_or_else(|e| panic!("{e}"));
    let origin = format!(
        "http://127.0.0.1:{}",
        listener.local_addr().map(|a| a.port()).unwrap_or(0)
    );
    let seen = Arc::new(Mutex::new(HashMap::new()));
    let counts = seen.clone();
    let start: First = Arc::default();
    let at = start.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let counts = counts.clone();
            let first = at.clone();
            std::thread::spawn(move || {
                let mut s = stream;
                let mut buf = vec![0u8; 16384];
                let n = s.read(&mut buf).unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]);
                let path = head.split(' ').nth(1).unwrap_or("/").to_string();
                if let Ok(mut f) = first.lock() {
                    f.get_or_insert_with(Instant::now);
                }
                if path != "/" {
                    std::thread::sleep(DELAY);
                }
                if let Ok(mut c) = counts.lock() {
                    *c.entry(path.clone()).or_insert(0) += 1;
                }
                let (ty, body) = body(&path);
                let _ = write!(
                    s,
                    "HTTP/1.1 200 OK\r\ncontent-type: {ty}\r\naccess-control-allow-origin: *\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
            });
        }
    });
    (origin, seen, start)
}

fn overlapped(extra: &[&str]) {
    let (origin, seen, first) = serve();
    let out = Command::new(env!("CARGO_BIN_EXE_pageon"))
        .args(["fetch", &origin, "--local"])
        .args(extra)
        .output()
        .unwrap_or_else(|e| panic!("{e}"));
    // From the first request the server saw: a debug build's process start is not timed.
    let took = first
        .lock()
        .ok()
        .and_then(|f| *f)
        .map(|t| t.elapsed())
        .unwrap_or_default();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("module:XYZ2") && stdout.contains("data:123"),
        "{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // robots.txt and thirteen subresources, each delayed: 5.6 s one after another; four
    // rounds side by side (robots.txt, the document's seven, the module's three imports,
    // the script's three fetches).
    assert!(took < Duration::from_millis(3000), "took {took:?}");
    let seen = seen.lock().map(|c| c.clone()).unwrap_or_default();
    assert!(
        seen.values().all(|&n| n == 1),
        "sent more than once: {seen:?}"
    );
    assert_eq!(seen.len(), 15, "{seen:?}");
}

#[test]
fn subresources_load_side_by_side() {
    overlapped(&[]);
}

#[test]
fn subresources_load_side_by_side_in_process() {
    overlapped(&["--no-sandbox"]);
}

/// A batch reaches the network only with what the agent policy allows one by one: the
/// refused stylesheet and script fail as they do alone, the allowed ones load once.
#[test]
fn a_batch_sends_only_what_the_policy_allows() {
    use common::*;
    let page = r#"<title>t</title><link rel=stylesheet href=/a.css>
<link rel=stylesheet href="https://evil.test/x.css"><script src=/a.js></script>
<script src="https://evil.test/x.js"></script><p id=out>ok</p>"#;
    let capture = Capture::new(site(vec![
        html("https://a.test/", page),
        ex(
            "GET",
            "https://a.test/a.css",
            200,
            &[("content-type", "text/css")],
            "p{}",
        ),
        ex(
            "GET",
            "https://a.test/a.js",
            200,
            &[("content-type", "text/javascript")],
            "1",
        ),
        ex(
            "GET",
            "https://evil.test/x.css",
            200,
            &[("content-type", "text/css")],
            "p{}",
        ),
        ex(
            "GET",
            "https://evil.test/x.js",
            200,
            &[("content-type", "text/javascript")],
            "1",
        ),
    ]));
    let env = pageon::Policy::new(&capture)
        .read_only(["https://a.test"])
        .unwrap_or_else(|e| panic!("{e}"));
    let doc = pageon::load("https://a.test/", &env, pageon::LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(text_of(&doc, "out"), "ok");
    let urls = capture.urls();
    assert!(urls.iter().all(|u| !u.contains("evil.test")), "{urls:?}");
    for u in ["GET https://a.test/a.css", "GET https://a.test/a.js"] {
        assert_eq!(urls.iter().filter(|x| *x == u).count(), 1, "{urls:?}");
    }
}
