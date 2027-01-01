//! A script that sends nothing holds up a page that can be read for 5 s, not 15 (spec 243).
// Timing the loads from outside is the point of these tests.
#![allow(clippy::disallowed_methods)]

use std::io::{Read as _, Write as _};
use std::process::Command;
use std::time::{Duration, Instant};

const READ: &str = "<title>t</title><script defer src=/s.js></script><h1>Ready</h1><button>Go</button><p id=p></p>";
const BLANK: &str = "<title>t</title><script defer src=/s.js></script><div id=p>Loading</div>";
const SCRIPT: &str = "document.getElementById('p').textContent = 'script ran'";

/// How the server answers `/s.js`.
#[derive(Clone, Copy)]
enum Answer {
    Never,
    /// Everything after this long.
    Late(Duration),
    /// The head at once, the body after this long.
    Slowly(Duration),
}

fn serve(page: &'static str, answer: Answer) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap_or_else(|e| panic!("{e}"));
    let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
    std::thread::spawn(move || {
        for mut s in listener.incoming().flatten() {
            std::thread::spawn(move || {
                let mut buf = vec![0u8; 16384];
                let n = s.read(&mut buf).unwrap_or(0);
                let script = buf[..n].starts_with(b"GET /s.js");
                let (ty, body) = if script {
                    ("text/javascript", SCRIPT)
                } else {
                    ("text/html", page)
                };
                let head = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: {ty}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    body.len()
                );
                let (before, between) = match answer {
                    _ if !script => (Duration::ZERO, Duration::ZERO),
                    Answer::Never => (Duration::from_secs(60), Duration::ZERO),
                    Answer::Late(t) => (t, Duration::ZERO),
                    Answer::Slowly(t) => (Duration::ZERO, t),
                };
                std::thread::sleep(before);
                let _ = s.write_all(head.as_bytes());
                std::thread::sleep(between);
                let _ = s.write_all(body.as_bytes());
            });
        }
    });
    format!("http://127.0.0.1:{port}/")
}

fn pageon(args: &[&str]) -> (String, Duration) {
    let t = Instant::now();
    let out = Command::new(env!("CARGO_BIN_EXE_pageon"))
        .args(args)
        .output()
        .unwrap_or_else(|e| panic!("{e}"));
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let said = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "{text}\n{said}");
    (text, t.elapsed())
}

/// The view, and how long it took, with and without the sandbox.
fn open(page: &'static str, answer: Answer) -> Vec<(String, Duration)> {
    let url = serve(page, answer);
    let one = |extra: &[&str]| {
        let mut args = vec!["fetch", &url, "--local", "--dump", "ax"];
        args.extend(extra);
        pageon(&args)
    };
    std::thread::scope(|s| {
        let plain = s.spawn(|| one(&["--no-sandbox"]));
        let boxed = one(&[]);
        vec![boxed, plain.join().unwrap_or_else(|_| panic!("no answer"))]
    })
}

#[test]
fn a_readable_page_goes_on_without_a_silent_script() {
    for (view, took) in open(READ, Answer::Never) {
        assert!(view.contains("Ready") && view.contains("Go"), "{view}");
        assert!(view.contains("/s.js timed out after 5s"), "{view}");
        assert!(took < Duration::from_secs(10), "{took:?}");
    }
}

#[test]
fn a_blank_page_waits_for_its_script() {
    for (view, _) in open(BLANK, Answer::Late(Duration::from_millis(6500))) {
        assert!(view.contains("script ran"), "{view}");
    }
}

#[test]
fn a_script_that_answers_is_waited_for() {
    for (view, _) in open(READ, Answer::Slowly(Duration::from_millis(6500))) {
        assert!(view.contains("script ran"), "{view}");
    }
}

#[test]
fn a_replay_gives_the_same_view() {
    let url = serve(READ, Answer::Never);
    let file = std::env::temp_dir().join(format!("pageon-silent-{}.json", std::process::id()));
    let path = file.to_string_lossy().into_owned();
    let (live, _) = pageon(&["fetch", &url, "--local", "--dump", "ax", "--record", &path]);
    let (again, took) = pageon(&["fetch", &url, "--local", "--dump", "ax", "--replay", &path]);
    let _ = std::fs::remove_file(&file);
    assert_eq!(live, again);
    assert!(took < Duration::from_secs(4), "{took:?}");
}
