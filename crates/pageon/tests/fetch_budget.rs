//! `fetch --timeout` bounds the whole page, not each request: slow scripts loaded one after
//! another stop at the budget and the page answers with what it has.

use std::io::{Read as _, Write as _};
use std::process::Command;
use std::time::{Duration, Instant};

fn serve() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap_or_else(|e| panic!("{e}"));
    let origin = format!(
        "http://127.0.0.1:{}",
        listener.local_addr().map(|a| a.port()).unwrap_or(0)
    );
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || {
                let mut s = stream;
                let mut buf = vec![0u8; 16384];
                let n = s.read(&mut buf).unwrap_or(0);
                let slow = String::from_utf8_lossy(&buf[..n]).starts_with("GET /slow");
                if slow {
                    std::thread::sleep(Duration::from_secs(20));
                }
                let (ty, body) = if slow {
                    ("text/javascript", "1;")
                } else {
                    (
                        "text/html",
                        "<title>t</title><p>hello</p><script src=/slow1></script><script src=/slow2></script><script src=/slow3></script><script src=/slow4></script>",
                    )
                };
                let _ = write!(
                    s,
                    "HTTP/1.1 200 OK\r\ncontent-type: {ty}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
            });
        }
    });
    origin
}

#[allow(clippy::disallowed_methods)] // the test times the process from outside
fn bounded(extra: &[&str]) {
    let origin = serve();
    let start = Instant::now();
    let out = Command::new(env!("CARGO_BIN_EXE_pageon"))
        .args(["fetch", &origin, "--local", "--timeout", "2s"])
        .args(extra)
        .output()
        .unwrap_or_else(|e| panic!("{e}"));
    let took = start.elapsed();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("hello"),
        "{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // Four slow scripts in a row: 8 s when each request had the 2 s, about 2 s (plus
    // process startup) now.
    assert!(took < Duration::from_secs(6), "took {took:?}");
}

#[test]
fn the_timeout_bounds_the_page_and_it_still_answers() {
    bounded(&[]);
}

#[test]
fn the_timeout_bounds_the_page_in_process_too() {
    bounded(&["--no-sandbox"]);
}
