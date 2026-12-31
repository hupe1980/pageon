//! Human takeover: a scripted person logs in through the live view; the
//! view refuses everyone else.

mod common;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use common::*;
use pageon::takeover::{Ended, Live, LiveOptions};
use pageon::{LoadOptions, Recording, Replay, ScreenshotOptions, Session};

/// One HTTP/1.1 request: (status, raw head, body).
fn http(url: &str, method: &str, headers: &[(&str, &str)], body: &str) -> (u16, String, Vec<u8>) {
    let rest = url.strip_prefix("http://").unwrap_or(url);
    let (host, path) = rest
        .split_once('/')
        .map_or((rest, "/".to_string()), |(h, p)| (h, format!("/{p}")));
    let mut s = TcpStream::connect(host).unwrap_or_else(|e| panic!("{url}: {e}"));
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nContent-Length: {}\r\n",
        body.len()
    );
    if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("host")) {
        req.push_str(&format!("Host: {host}\r\n"));
    }
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    req.push_str(body);
    s.write_all(req.as_bytes())
        .unwrap_or_else(|e| panic!("{e}"));
    let mut out = Vec::new();
    s.read_to_end(&mut out).unwrap_or_else(|e| panic!("{e}"));
    let split = out
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .unwrap_or(out.len());
    let head = String::from_utf8_lossy(&out[..split]).to_string();
    let status = head
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    (
        status,
        head,
        out.get(split + 4..).unwrap_or_default().to_vec(),
    )
}

fn login_site() -> pageon_env::Log {
    site(vec![
        html(
            "https://shop.test/login",
            r#"<body style="margin:0"><form action=/session method=post>
            <input name=user aria-label=User style="position:absolute;left:10px;top:10px">
            <button style="position:absolute;left:10px;top:60px">Sign in</button></form>
            <div style="height:3000px"></div>"#,
        ),
        ex(
            "POST",
            "https://shop.test/session",
            200,
            &[("content-type", "text/html")],
            "<h1>Welcome</h1>",
        ),
    ])
}

#[test]
#[allow(clippy::disallowed_methods)] // the first frame is timed in wall time on purpose
fn a_person_logs_in_through_the_live_view() {
    let rec = Recording::new(Replay::new(login_site()));
    let session = Session::new(&rec);
    let mut tab = session
        .open("https://shop.test/login", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let obs = tab.observe();
    let steps = rec.log().steps.len();
    let centre = |r: &str, tab: &mut pageon::Tab<'_, &Recording<Replay>>| {
        let p = tab
            .crop(r, 0.0, &ScreenshotOptions::default())
            .unwrap_or_else(|e| panic!("{e}"))
            .provenance
            .unwrap_or_else(|| panic!("provenance"));
        (
            p.rect.x + p.rect.width / 2.0,
            p.rect.y + p.rect.height / 2.0,
        )
    };
    let field = centre(&find(&obs, "textbox", "User"), &mut tab);
    let button = centre(&find(&obs, "button", "Sign in"), &mut tab);

    let (tx, rx) = mpsc::channel::<String>();
    let human = std::thread::spawn(move || {
        let url = rx.recv().unwrap_or_default();
        let base = url.trim_end_matches('/').to_string();
        let host = base
            .trim_start_matches("http://")
            .split('/')
            .next()
            .unwrap_or_default()
            .to_string();
        // Strangers are refused.
        let wrong = format!("http://{host}/t/{}", "0".repeat(32));
        assert_eq!(http(&wrong, "GET", &[], "").0, 404, "wrong token");
        assert_eq!(
            http(&base, "GET", &[("Host", "evil.test")], "").0,
            400,
            "foreign Host"
        );
        let route = |path: &str| format!("{base}/{path}");
        assert_eq!(http(&route("frame"), "GET", &[], "").0, 409, "no viewer");
        // The preview of a link in a chat opens the page, and takes nothing from the person.
        let t = Instant::now();
        let (status, head, page) = http(&base, "GET", &[], "");
        assert_eq!(status, 200);
        assert!(head.contains("frame-ancestors 'none'"), "{head}");
        let page = String::from_utf8_lossy(&page);
        assert!(!page.contains("2FA"), "the reason is for the person");
        // The person's browser runs the page: it claims the view and shows the tab.
        let (status, _, said) = http(&route("claim"), "POST", &[], "");
        assert_eq!(status, 200);
        let said: serde_json::Value = serde_json::from_slice(&said).unwrap_or_default();
        assert_eq!(said["reason"], "2FA code needed");
        let key = format!("Bearer {}", said["key"].as_str().unwrap_or_default());
        let me = [("Authorization", key.as_str())];
        let (status, head, png) = http(&route("frame"), "GET", &me, "");
        let first = t.elapsed();
        assert_eq!(status, 200);
        assert!(png.starts_with(b"\x89PNG"));
        println!("first frame in {first:?}");
        // is a release figure (debug builds paint several times slower).
        if !cfg!(debug_assertions) {
            assert!(
                first < Duration::from_millis(200),
                "first frame in {first:?}"
            );
        }
        // The same picture is not sent twice.
        let tag = head.lines().find_map(|l| l.strip_prefix("ETag: "));
        let same = [me[0], ("If-None-Match", tag.unwrap_or_default())];
        let (status, _, png) = http(&route("frame"), "GET", &same, "");
        assert_eq!((status, png.len()), (304, 0));
        // A second person, a wrong key and a cross-site post are refused.
        assert_eq!(http(&route("claim"), "POST", &[], "").0, 409, "second");
        let wrong = [("Authorization", "Bearer 0")];
        assert_eq!(http(&route("done"), "POST", &wrong, "").0, 409, "wrong key");
        let evil = [me[0], ("Origin", "https://evil.test")];
        assert_eq!(
            http(&route("input"), "POST", &evil, r#"{"text":"x"}"#).0,
            403
        );
        // The person scrolls down and back, clicks the field, types, and signs in.
        let input = |body: String| http(&format!("{base}/input"), "POST", &me, &body).0;
        assert_eq!(input(r#"{"wheel":[0,600]}"#.into()), 204);
        assert_eq!(input(r#"{"wheel":[0,-600]}"#.into()), 204);
        assert_eq!(
            input(format!(r#"{{"click":[{},{}]}}"#, field.0, field.1)),
            204
        );
        assert_eq!(input(r#"{"text":"ada"}"#.into()), 204);
        assert_eq!(
            input(format!(r#"{{"click":[{},{}]}}"#, button.0, button.1)),
            204
        );
        assert_eq!(http(&format!("{base}/done"), "POST", &me, "").0, 204);
        // After Done, the URL is gone.
        assert!(TcpStream::connect(&host).is_err() || http(&base, "GET", &me, "").0 != 200);
    });
    let mut ready = |url: &str| {
        let _ = tx.send(url.to_string());
    };
    let t = tab
        .takeover("2FA code needed", Duration::from_secs(30), &mut ready)
        .unwrap_or_else(|e| panic!("{e}"));
    human
        .join()
        .unwrap_or_else(|_| panic!("the scripted person failed"));
    assert_eq!(t.ended, Ended::Done);
    assert_eq!(t.inputs, 7, "two wheels, a click, three keys, a click");
    let after = tab.observe();
    assert!(after.contains("\"Welcome\""), "{after}");
    assert_eq!(tab.url(), "https://shop.test/session");
    // The person's input is theirs: the agent sees the page as it is now, not what was typed,
    // and the recording keeps the page's requests but no steps for it.
    for line in after.lines() {
        assert!(
            !line.starts_with("ok ")
                && !line.contains("press")
                && !line.contains("typed")
                && !line.contains("scrolled"),
            "an outcome line of the person's input: {line}\n{after}"
        );
    }
    let log = rec.log();
    assert_eq!(
        log.steps.len(),
        steps,
        "takeover input was recorded as steps"
    );
    assert!(
        log.exchanges
            .iter()
            .any(|e| e.method == "POST" && e.url == "https://shop.test/session"),
        "the page's own request is recorded"
    );
}

#[test]
fn nobody_comes_and_it_times_out() {
    let session = Session::new(Replay::new(login_site()));
    let mut tab = session
        .open("https://shop.test/login", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let mut url = String::new();
    let t = tab
        .takeover("login", Duration::from_millis(300), &mut |u| {
            url = u.to_string()
        })
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(t.ended, Ended::TimedOut);
    assert!(
        url.starts_with("http://127.0.0.1:") && url.contains("/t/"),
        "{url}"
    );
    let host = url
        .trim_start_matches("http://")
        .split('/')
        .next()
        .unwrap_or_default()
        .to_string();
    assert!(TcpStream::connect(host).is_err(), "the view is closed");
}

/// P-12: a client that trickles its request a byte a second cannot hold the view; the
/// person behind it is served within the request deadline (5 s).
#[test]
#[allow(clippy::disallowed_methods)] // wall time: the view must stay responsive
fn a_trickling_client_cannot_hold_the_view() {
    let session = Session::new(Replay::new(login_site()));
    let mut tab = session
        .open("https://shop.test/login", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let (tx, rx) = mpsc::channel::<String>();
    let person = std::thread::spawn(move || {
        let url = rx.recv().unwrap_or_else(|e| panic!("{e}"));
        let host = url
            .trim_start_matches("http://")
            .split('/')
            .next()
            .unwrap_or_default()
            .to_string();
        // The slow client: a byte a second, for longer than the deadline.
        let slow_host = host.clone();
        let slow = std::thread::spawn(move || {
            let mut s = TcpStream::connect(&slow_host).unwrap_or_else(|e| panic!("{e}"));
            for b in b"GET / HTTP/1.1\r\nX-Slow: 1".iter() {
                if s.write_all(&[*b]).is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(1000));
            }
        });
        std::thread::sleep(Duration::from_millis(300));
        let started = Instant::now();
        let (status, _) = key(&url, &[]);
        let waited = started.elapsed();
        assert_eq!(status, 200);
        assert!(waited < Duration::from_secs(7), "{waited:?}");
        drop(slow);
    });
    let mut ready = |url: &str| {
        let _ = tx.send(url.to_string());
    };
    let _ = tab
        .takeover("slow", Duration::from_secs(8), &mut ready)
        .unwrap_or_else(|e| panic!("{e}"));
    person
        .join()
        .unwrap_or_else(|_| panic!("the person was not served in time"));
}

fn key(url: &str, headers: &[(&str, &str)]) -> (u16, String) {
    let (status, head, body) = http(&format!("{url}/claim"), "POST", headers, "");
    let body: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
    (
        status,
        body["key"].as_str().map_or(head, |k| format!("Bearer {k}")),
    )
}

/// Behind a proxy of the operator the view answers to its public name, and only the origins
/// that were named may show it and call it.
#[test]
fn a_view_in_an_app_of_the_operator() {
    let session = Session::new(Replay::new(login_site()));
    let mut tab = session
        .open("https://shop.test/login", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let options = LiveOptions::default()
        .url("https://live.example/agents")
        .and_then(|o| o.embed("https://app.example"))
        .unwrap_or_else(|e| panic!("{e}"));
    // A free port of this computer, for the proxy.
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .unwrap_or_else(|e| panic!("{e}"))
        .port();
    let live = Live::start("sign in", &options.port(port)).unwrap_or_else(|e| panic!("{e}"));
    let link = live.url().to_owned();
    let token = link
        .strip_prefix("https://live.example/agents/t/")
        .unwrap_or_else(|| panic!("{link}"))
        .to_owned();
    let person = std::thread::spawn(move || {
        // The proxy keeps the name, and leaves its own path or takes it away.
        let host = ("Host", "live.example");
        for path in ["agents/t", "t"] {
            let url = format!("http://127.0.0.1:{port}/{path}/{token}");
            let (status, head, _) = http(&url, "GET", &[host], "");
            assert_eq!(status, 200, "{head}");
            assert!(
                head.ends_with("frame-ancestors https://app.example"),
                "{head}"
            );
        }
        let url = format!("http://127.0.0.1:{port}/t/{token}");
        let app = ("Origin", "https://app.example");
        let (status, head, _) = http(&format!("{url}/claim"), "OPTIONS", &[host, app], "");
        assert_eq!(status, 204);
        assert!(
            head.contains("Access-Control-Allow-Headers: authorization"),
            "{head}"
        );
        for origin in [
            "https://evil.example",
            "https://app.example.evil.example",
            "http://app.example",
            "null",
        ] {
            let (status, answer) = key(&url, &[host, ("Origin", origin)]);
            assert_eq!(status, 403, "{origin}");
            assert!(!answer.contains("Allow-Origin"), "{answer}");
        }
        let (status, head, _) = http(&url, "GET", &[("Host", "app.example")], "");
        assert_eq!(status, 400, "{head}");
        // The app draws the view itself.
        let (status, key) = key(&url, &[host, app]);
        assert_eq!(status, 200);
        let me = [host, app, ("Authorization", key.as_str())];
        let (status, head, _) = http(&format!("{url}/frame"), "GET", &me, "");
        assert_eq!(status, 200);
        assert!(
            head.contains("Access-Control-Allow-Origin: https://app.example\r\n"),
            "{head}"
        );
        assert_eq!(http(&format!("{url}/refuse"), "POST", &me, "").0, 204);
    });
    let t = live
        .wait(Duration::from_secs(20), &mut tab, &mut || None)
        .unwrap_or_else(|e| panic!("{e}"));
    person
        .join()
        .unwrap_or_else(|_| panic!("the person failed"));
    assert!(matches!(t.ended, Ended::Refused { .. }), "{t:?}");
}

#[test]
fn a_public_address_is_safe_or_refused() {
    let url = |u: &str| LiveOptions::default().url(u).is_ok();
    assert!(url("https://live.example") && url("http://localhost:8080/live"));
    assert!(!url("http://live.example") && !url("live.example") && !url("https://a.example/?q=1"));
    let embed = |o: &str| LiveOptions::default().embed(o).is_ok();
    assert!(embed("https://app.example") && embed("http://localhost:3000"));
    for wrong in [
        "*",
        "https://*.example",
        "https://app.example/",
        "https://app.example/x",
        "http://app.example",
        "https://a.example; script-src *",
        "null",
    ] {
        assert!(!embed(wrong), "{wrong}");
    }
}
