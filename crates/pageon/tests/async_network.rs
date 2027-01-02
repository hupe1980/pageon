//! Answers arrive when they arrive: a slow response holds up only what waits for it, and a
//! replay delivers each answer as late as it came when recorded.
// Timing the loads from outside is the point of these tests.
#![allow(clippy::disallowed_methods)]

use std::io::{Read as _, Write as _};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// `/n?` requests being answered at once, and the most there were.
static ACTIVE: AtomicUsize = AtomicUsize::new(0);
static MOST: AtomicUsize = AtomicUsize::new(0);
/// `POST /w?` requests the servers of this file received.
static WRITES: AtomicUsize = AtomicUsize::new(0);

/// `POST /sent-once` requests received.
static ONCE: AtomicUsize = AtomicUsize::new(0);

/// Paths answered this late; the rest at once.
fn delay(path: &str) -> Duration {
    match path {
        "/slow.js" | "/slow-data" => Duration::from_millis(1500),
        "/never" => Duration::from_secs(20),
        "/late" => Duration::from_secs(7),
        "/sent-once" => Duration::from_millis(5_600),
        p if p.starts_with("/n?") => Duration::from_millis(50),
        p if p.starts_with("/w?") => Duration::from_millis(600),
        p if p.starts_with("/frame?") => Duration::from_millis(600),
        p if p.starts_with("/tell?") => Duration::from_millis(300),
        _ => Duration::ZERO,
    }
}

fn body(path: &str, page: &'static str) -> (&'static str, &'static str) {
    match path {
        "/" => ("text/html", page),
        "/slow.js" => ("text/javascript", "out('slow')"),
        "/fast.js" => ("text/javascript", "out('fast')"),
        "/a.js" => ("text/javascript", "out('a')"),
        "/b.js" => ("text/javascript", "out('b')"),
        "/m.js" => (
            "text/javascript",
            "import {x} from '/x.js'; import {y} from '/y.js'; out('module' + x + y);",
        ),
        "/x.js" => ("text/javascript", "export const x = 'X';"),
        // Keeps the next page loading past the first page's `/late` answer.
        "/other" => (
            "text/html",
            "<title>other</title><p>the next page</p><script>fetch('/never')</script>",
        ),
        "/y.js" => ("text/javascript", "export const y = 'Y';"),
        p if p.starts_with("/frame?") => ("text/html", "<p>framed</p>"),
        "/telling" => (
            "text/html",
            "<script>for (const n of [1, 2, 3]) { const s = document.createElement('script');\
             s.src = '/tell?' + n; document.head.append(s); }</script>",
        ),
        p if p.starts_with("/tell?") => ("text/javascript", "parent.postMessage('told', '*')"),
        _ => ("text/plain", "data"),
    }
}

/// A local server for `page`, each path answered after [`delay`].
fn serve(page: &'static str) -> String {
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
                let head = String::from_utf8_lossy(&buf[..n]);
                let path = head.split(' ').nth(1).unwrap_or("/").to_string();
                if head.starts_with("POST /w?") {
                    WRITES.fetch_add(1, Ordering::SeqCst);
                }
                if head.starts_with("POST /sent-once") {
                    ONCE.fetch_add(1, Ordering::SeqCst);
                }
                // Only the reads of the one test that asks: tests run side by side.
                let counted = path.starts_with("/n?");
                if counted {
                    let now = ACTIVE.fetch_add(1, Ordering::SeqCst) + 1;
                    MOST.fetch_max(now, Ordering::SeqCst);
                }
                std::thread::sleep(delay(&path));
                if counted {
                    ACTIVE.fetch_sub(1, Ordering::SeqCst);
                }
                let (ty, body) = body(&path, page);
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

fn fetch(page: &'static str, extra: &[&str]) -> (String, Duration) {
    let origin = serve(page);
    let t = Instant::now();
    let out = Command::new(env!("CARGO_BIN_EXE_pageon"))
        .args(["fetch", &origin, "--local"])
        .args(extra)
        .output()
        .unwrap_or_else(|e| panic!("{e}"));
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        out.status.success(),
        "{text}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    (text, t.elapsed())
}

/// The words `out()` wrote, in order.
fn words(text: &str, of: &[&str]) -> Vec<String> {
    text.split_whitespace()
        .filter(|w| of.contains(w))
        .map(str::to_string)
        .collect()
}

#[test]
fn a_slow_script_holds_up_neither_timers_nor_other_scripts() {
    const PAGE: &str = concat!(
        "<title>t</title><p id=out></p><script>function out(s){document.getElementById('out').append(' ' + s)}",
        "for (const u of ['/slow.js', '/fast.js']) { const s = document.createElement('script'); s.src = u; document.head.append(s); }",
        "setTimeout(() => out('timer'), 300);</script>"
    );
    // The first start of a fresh binary is slow on its own.
    fetch("<title>warm</title>", &[]);
    let (text, took) = fetch(PAGE, &[]);
    assert_eq!(
        words(&text, &["slow", "fast", "timer"]),
        ["fast", "timer", "slow"],
        "{text}"
    );
    assert!(took < Duration::from_secs(8), "took {took:?}");
}

#[test]
fn fetches_complete_in_the_order_their_answers_come() {
    const PAGE: &str = concat!(
        "<title>t</title><p id=out></p><script>function out(s){document.getElementById('out').append(' ' + s)}",
        "fetch('/slow-data').then(r => r.text()).then(() => out('slowdata'));",
        "fetch('/fast-data').then(r => r.text()).then(() => out('fastdata'));</script>"
    );
    let (text, _) = fetch(PAGE, &[]);
    assert_eq!(
        words(&text, &["slowdata", "fastdata"]),
        ["fastdata", "slowdata"],
        "{text}"
    );
}

#[test]
fn a_quiet_page_is_ready_without_its_last_slow_request() {
    const PAGE: &str = concat!(
        "<title>t</title><p id=out></p><script>function out(s){document.getElementById('out').append(' ' + s)}",
        "fetch('/never'); fetch('/fast-data').then(() => out('ready'));</script>"
    );
    let (text, took) = fetch(PAGE, &[]);
    assert!(text.contains("ready"), "{text}");
    // `/never` answers after 20 s; the page waits 5 s for a last request.
    assert!(took < Duration::from_secs(15), "took {took:?}");
}

#[test]
fn a_replay_delivers_answers_in_the_order_they_came() {
    const PAGE: &str = concat!(
        "<title>t</title><p id=out></p><script>function out(s){document.getElementById('out').append(' ' + s)}",
        "fetch('/slow-data').then(r => r.text()).then(() => out('slowdata'));",
        "fetch('/fast-data').then(r => r.text()).then(() => out('fastdata'));",
        "setTimeout(() => out('timer'), 300);</script>"
    );
    let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
    let rec = dir.path().join("rec.json");
    let rec = rec.to_string_lossy().into_owned();
    let origin = serve(PAGE);
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_pageon"))
            .args(["fetch", &origin, "--local"])
            .args(args)
            .output()
            .unwrap_or_else(|e| panic!("{e}"));
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let live = run(&["--record", &rec]);
    let order = ["slowdata", "fastdata", "timer"];
    assert_eq!(
        words(&live, &order),
        ["fastdata", "timer", "slowdata"],
        "{live}"
    );
    let first = run(&["--replay", &rec]);
    let second = run(&["--replay", &rec]);
    assert_eq!(first, second);
    assert_eq!(words(&first, &order), words(&live, &order), "{first}");
}

#[test]
fn inserted_scripts_are_async_unless_set_otherwise_and_then_run_in_order() {
    const PAGE: &str = concat!(
        "<title>t</title><p id=out></p><script>function out(s){document.getElementById('out').append(' ' + s)}",
        "const made = document.createElement('script'); out('made' + made.async);",
        "for (const u of ['/slow.js', '/fast.js']) { const s = document.createElement('script'); s.async = false; s.src = u; document.head.append(s); }",
        "out('ordered' + document.head.lastElementChild.async);</script>",
        "<script id=parsed>out('parsed' + document.getElementById('parsed').async)</script>"
    );
    let (text, _) = fetch(PAGE, &[]);
    assert_eq!(
        words(
            &text,
            &["madetrue", "orderedfalse", "parsedfalse", "slow", "fast"]
        ),
        ["madetrue", "orderedfalse", "parsedfalse", "slow", "fast"],
        "{text}"
    );
}

#[test]
fn a_page_sending_hundreds_of_reads_has_a_bounded_number_on_their_way() {
    const PAGE: &str = concat!(
        "<title>t</title><p id=out></p><script>function out(s){document.getElementById('out').append(' ' + s)}",
        "Promise.all(Array.from({length: 300}, (_, i) => fetch('/n?' + i).then(r => r.text())))",
        ".then(all => out('got' + all.length));</script>"
    );
    let (text, _) = fetch(PAGE, &["--timeout", "60s"]);
    assert!(text.contains("got300"), "{text}");
    let most = MOST.load(Ordering::SeqCst);
    assert!(most <= 256, "{most} at once");
}

#[test]
fn a_module_loading_while_a_fetch_is_on_its_way_runs_before_that_fetch_completes() {
    const PAGE: &str = concat!(
        "<title>t</title><p id=out></p><script>function out(s){document.getElementById('out').append(' ' + s)}",
        "fetch('/slow-data').then(r => r.text()).then(() => out('data'));",
        "import('/m.js');</script>"
    );
    let (text, _) = fetch(PAGE, &[]);
    assert_eq!(
        words(&text, &["moduleXY", "data"]),
        ["moduleXY", "data"],
        "{text}"
    );
}

#[test]
fn an_answer_that_comes_after_the_page_is_left_reaches_nothing() {
    const PAGE: &str = concat!(
        "<title>t</title><a href=/other>next</a><p id=out></p>",
        "<script>fetch('/late').then(() => { document.body.append('leaked'); });</script>"
    );
    // The first page is read at 5 s without `/late`; the click leaves it; `/late` answers at
    // 7 s while the next page waits for its own request.
    let (text, _) = fetch(PAGE, &["--act", "click e1", "--timeout", "60s"]);
    assert!(text.contains("the next page"), "{text}");
    assert!(!text.contains("leaked"), "{text}");
}

/// A page's writes go out side by side, each once: eight `POST`s that take 600 ms each are
/// done in well under their sum, and a timer runs meanwhile.
/// Documents of different origins share the network, not each other's answers.
#[test]
fn documents_that_wait_side_by_side_each_get_their_answers() {
    const PAGE: &str = concat!(
        "<title>t</title><p id=out></p>",
        "<script>let n = 0; onmessage = () => { n++; };",
        "for (let i = 0; i < 6; i++) fetch('/tell?page' + i).then(() => { n++; });",
        "addEventListener('load', () => setTimeout(() => { document.getElementById('out').textContent = 'answers:' + n; }, 1500));</script>",
        "<iframe sandbox=allow-scripts src=/telling></iframe>",
        "<iframe sandbox=allow-scripts src=/telling></iframe>",
        "<iframe sandbox=allow-scripts src=/telling></iframe>",
    );
    let (text, _) = fetch(PAGE, &[]);
    assert!(text.contains("answers:15"), "{text}");
}

#[test]
fn a_page_s_writes_do_not_wait_in_line() {
    const PAGE: &str = concat!(
        "<title>t</title><p id=out></p><script>function out(s){document.getElementById('out').append(' ' + s)}",
        "for (let i = 0; i < 8; i++) fetch('/w?' + i, {method: 'POST', body: String(i)}).then(r => r.text()).then(() => out('written'));",
        "setTimeout(() => out('timer'), 100);</script>"
    );
    // The first start of a fresh binary is slow on its own.
    fetch("<title>warm</title>", &[]);
    let before = WRITES.load(Ordering::SeqCst);
    let (text, took) = fetch(PAGE, &[]);
    let got = words(&text, &["written", "timer"]);
    assert_eq!(got.first().map(String::as_str), Some("timer"), "{text}");
    assert_eq!(got.iter().filter(|w| *w == "written").count(), 8, "{text}");
    assert_eq!(
        WRITES.load(Ordering::SeqCst) - before,
        8,
        "each write is sent once"
    );
    assert!(took < Duration::from_secs(3), "took {took:?}");
}

/// A page's frames are requested side by side: four frames that take 600 ms each cost about
/// one such wait, not four.
#[test]
fn a_page_s_frames_are_requested_side_by_side() {
    const PAGE: &str = concat!(
        "<title>t</title><p>page</p>",
        "<iframe src='/frame?1'></iframe><iframe src='/frame?2'></iframe>",
        "<iframe src='/frame?3'></iframe><iframe src='/frame?4'></iframe>"
    );
    fetch("<title>warm</title>", &[]);
    let (text, took) = fetch(PAGE, &["--dump", "requests"]);
    assert_eq!(text.matches("GET 200 frame").count(), 4, "{text}");
    assert!(took < Duration::from_millis(1800), "took {took:?}\n{text}");
}

/// Sending frames ahead keeps the frame limit: of twenty frames, sixteen are requested.
#[test]
fn frames_past_the_limit_are_not_requested_ahead() {
    const PAGE: &str = concat!(
        "<title>t</title>",
        "<iframe src='/frame?a1'></iframe><iframe src='/frame?a2'></iframe><iframe src='/frame?a3'></iframe><iframe src='/frame?a4'></iframe>",
        "<iframe src='/frame?a5'></iframe><iframe src='/frame?a6'></iframe><iframe src='/frame?a7'></iframe><iframe src='/frame?a8'></iframe>",
        "<iframe src='/frame?a9'></iframe><iframe src='/frame?b1'></iframe><iframe src='/frame?b2'></iframe><iframe src='/frame?b3'></iframe>",
        "<iframe src='/frame?b4'></iframe><iframe src='/frame?b5'></iframe><iframe src='/frame?b6'></iframe><iframe src='/frame?b7'></iframe>",
        "<iframe src='/frame?b8'></iframe><iframe src='/frame?b9'></iframe><iframe src='/frame?c1'></iframe><iframe src='/frame?c2'></iframe>"
    );
    let (text, _) = fetch(PAGE, &["--dump", "requests"]);
    assert_eq!(text.matches(" frame http").count(), 16, "{text}");
}

/// Without a limit a page that asks again at each refusal does so a thousand times in a step.
#[test]
fn a_page_that_retries_a_refused_request_tries_a_few_times() {
    const PAGE: &str = "<p id=endless></p><p id=patient></p><p id=other></p><script>\
         let n = 0;\
         const again = () => fetch('http://10.0.0.1/list?try=' + n)\
           .catch(() => { endless.textContent = 'tried ' + ++n + ' times'; again(); });\
         again();\
         const four = (left) => fetch('http://10.0.0.1/four')\
           .catch(() => left ? four(left - 1) : patient.textContent = 'gave up');\
         four(3);\
         let t = performance.now(), slow = 0;\
         Promise.all([...Array(40)].map((_, i) => fetch('http://10.0.0.1/' + i).catch(() => {\
           slow = Math.max(slow, performance.now() - t) }))).then(() => {\
           other.textContent = slow < 20 ? 'others at once' : 'others late ' + slow });\
         </script>";
    let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
    let rec = dir.path().join("rec.json");
    let rec = rec.to_string_lossy().into_owned();
    let origin = serve(PAGE);
    let run = |mode: &str| {
        let out = Command::new(env!("CARGO_BIN_EXE_pageon"))
            .args(["fetch", &origin, "--local", mode, &rec])
            .output()
            .unwrap_or_else(|e| panic!("{e}"));
        let told = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{told}");
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let text = run("--record");
    assert_eq!(text, run("--replay"));
    let tried = text
        .split("tried ")
        .nth(1)
        .and_then(|t| t.split(' ').next())
        .and_then(|n| n.parse::<u32>().ok())
        .unwrap_or_else(|| panic!("{text}"));
    assert!((8..=16).contains(&tried), "tried {tried} times");
    assert!(text.contains("gave up"), "{text}");
    assert!(text.contains("others at once"), "{text}");
}

/// What one action sent is still on its way when the next one starts: it is waited for, not
/// sent again.
#[test]
fn a_write_outlives_the_action_that_sent_it_and_is_sent_once() {
    const PAGE: &str = concat!(
        "<title>t</title><p id=out></p><button id=send>Send</button><button id=other>Other</button><script>",
        "const out = (s) => document.getElementById('out').append(' ' + s);",
        "document.getElementById('send').onclick = () => fetch('/sent-once', {method: 'POST', body: 'x'}).then(() => out('sent'));",
        "document.getElementById('other').onclick = () => fetch('/slow-data').then(() => out('other'));</script>"
    );
    let origin = serve(PAGE);
    let out = Command::new(env!("CARGO_BIN_EXE_pageon"))
        .args(["fetch", &origin, "--local", "--allow-writes", &origin])
        .args(["--act", "click e1", "--act", "click e2"])
        .args(["--act", "click e2"])
        .output()
        .unwrap_or_else(|e| panic!("{e}"));
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && text.contains("sent other"),
        "{text}"
    );
    assert_eq!(ONCE.load(Ordering::SeqCst), 1, "{text}");
}
