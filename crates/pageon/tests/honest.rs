//! What an agent is told is what happened, and what was called off does not happen: calls
//! that are cancelled, clients that say nothing, beacons, and clicks that only move the focus.
#![allow(clippy::disallowed_methods)] // real processes on the real clock

use std::io::{BufRead, BufReader, Read as _, Write as _};
use std::net::TcpStream;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const HOME: &str = "<title>Home</title>\
<label>Date <input type=date></label><label>Time <input type=time></label>\
<label>CV <input type=file></label>\
<button onclick=\"navigator.sendBeacon('/log', 'x')\">Beacon</button>\
<button onclick=\"fetch('/save', {method: 'POST', body: 'x'})\">Save</button>\
<button>Nothing</button>\
<button onclick=\"document.body.append(document.createElement('p')); \
document.body.lastChild.textContent = 'Added'\">Add</button>";

type Log = Arc<Mutex<Vec<String>>>;

/// A site that logs `METHOD /path` of each request. A path with `slow` takes its time.
fn site() -> (String, Log) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap_or_else(|e| panic!("{e}"));
    let port = listener.local_addr().map_or(0, |a| a.port());
    let log = Log::default();
    let seen = log.clone();
    std::thread::spawn(move || {
        for mut s in listener.incoming().flatten() {
            let seen = seen.clone();
            std::thread::spawn(move || {
                let mut buf = [0u8; 8192];
                let n = s.read(&mut buf).unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]).into_owned();
                let mut words = head.split(' ');
                let (method, path) = (
                    words.next().unwrap_or_default(),
                    words.next().unwrap_or_default(),
                );
                seen.lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(format!("{method} {path}"));
                let page = match path {
                    "/" => HOME.to_string(),
                    "/links" => (0..8)
                        .map(|i| format!("<a href=/slow{i}>Page {i}</a> "))
                        .collect(),
                    _ => format!("<title>{path}</title><p>Page {path}</p>"),
                };
                if path.contains("slow") {
                    std::thread::sleep(Duration::from_millis(700));
                }
                let _ = write!(
                    s,
                    "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{page}",
                    page.len()
                );
            });
        }
    });
    (format!("http://127.0.0.1:{port}"), log)
}

fn seen(log: &Log) -> Vec<String> {
    log.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

/// Waits until the site was asked for `path`.
fn asked_for(log: &Log, path: &str) {
    let end = Instant::now() + Duration::from_secs(30);
    while !seen(log).iter().any(|l| l.ends_with(path)) {
        assert!(Instant::now() < end, "never asked for {path}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn mcp(origin: &str, extra: &[&str]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pageon"));
    cmd.args(["mcp", "--structured", "--tools", "all"])
        .args(["--private-network", "allow", "--robots", "ignore"])
        .args(["--origin", origin])
        .args(extra)
        .stderr(Stdio::null());
    cmd
}

/// `pageon mcp` over stdio, with a client of the 2025 revisions that can show forms.
struct Mcp {
    child: Child,
    input: ChildStdin,
    messages: Receiver<Value>,
    next: u64,
}

impl Mcp {
    fn start(origin: &str, extra: &[&str]) -> Self {
        let mut child = mcp(origin, extra)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap_or_else(|e| panic!("{e}"));
        let input = child.stdin.take().unwrap_or_else(|| panic!("stdin"));
        let output = child.stdout.take().unwrap_or_else(|| panic!("stdout"));
        let (tx, messages) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                let msg = serde_json::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line}"));
                if tx.send(msg).is_err() {
                    return;
                }
            }
        });
        let mut m = Self {
            child,
            input,
            messages,
            next: 1,
        };
        let id = m.ask(
            "initialize",
            json!({"protocolVersion": "2025-11-25", "capabilities": {"elicitation": {"form": {}}},
                   "clientInfo": {"name": "test", "version": "0"}}),
        );
        assert_eq!(m.next()["id"], id);
        m
    }

    fn line(&mut self, line: &str) {
        writeln!(self.input, "{line}").unwrap_or_else(|e| panic!("{e}"));
    }

    fn ask(&mut self, method: &str, params: Value) -> u64 {
        let id = self.next;
        self.next += 1;
        self.line(
            &json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string(),
        );
        id
    }

    fn begin(&mut self, tool: &str, args: Value) -> u64 {
        self.ask("tools/call", json!({"name": tool, "arguments": args}))
    }

    fn cancel(&mut self, id: u64) {
        self.line(
            &json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
                    "params": {"requestId": id}})
            .to_string(),
        );
    }

    fn next(&self) -> Value {
        self.messages
            .recv_timeout(Duration::from_secs(60))
            .unwrap_or_else(|e| panic!("no message: {e}"))
    }

    /// The text of the reply to a call; nothing else may come before it.
    fn call(&mut self, tool: &str, args: Value) -> String {
        let id = self.begin(tool, args);
        let r = self.next();
        assert_eq!(r["id"], id, "{r}");
        text(&r)
    }

    fn open(&mut self, url: &str) -> String {
        self.call("browser_open", json!({ "url": url }))
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn text(reply: &Value) -> String {
    reply["result"]["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| c["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

/// The line of the view that names `name`, and its ref.
fn named(view: &str, name: &str) -> (String, String) {
    let line = view
        .lines()
        .find(|l| l.contains(&format!("\"{name}\"")))
        .unwrap_or_else(|| panic!("no {name:?} in\n{view}"));
    let r = line.split_whitespace().nth(1).unwrap_or_default();
    (line.to_string(), r.to_string())
}

/// SR-001: the step that runs ends, no other begins, nobody is answered, and the next reply
/// says what ran.
#[test]
fn a_cancelled_list_of_steps_stops_at_the_next_step() {
    let (origin, log) = site();
    let mut m = Mcp::start(&origin, &[]);
    m.open(&format!("{origin}/"));
    let id = m.begin(
        "browser_act",
        json!({"steps": [format!("goto {origin}/slow"), format!("goto {origin}/later")]}),
    );
    asked_for(&log, "/slow");
    m.cancel(id);
    let next = m.begin("browser_observe", json!({}));
    let r = m.next();
    assert_eq!(r["id"], next, "the cancelled call was answered: {r}");
    let told = "the last call, browser_act, was cancelled; 1 of its 2 steps had run";
    assert!(text(&r).contains(told), "{r}");
    assert!(!seen(&log).iter().any(|l| l.ends_with("/later")));
    let again = m.call("browser_observe", json!({}));
    assert!(!again.contains("cancelled"), "told twice: {again}");
}

/// SR-001: a call that waits for its turn never begins.
#[test]
fn a_call_cancelled_while_it_waits_never_runs() {
    let (origin, log) = site();
    let mut m = Mcp::start(&origin, &[]);
    let first = m.begin("browser_open", json!({"url": format!("{origin}/slow")}));
    let second = m.begin("browser_open", json!({"url": format!("{origin}/later")}));
    asked_for(&log, "/slow");
    m.cancel(second);
    assert_eq!(m.next()["id"], first);
    let third = m.begin("browser_observe", json!({}));
    let r = m.next();
    assert_eq!(r["id"], third, "{r}");
    assert!(!seen(&log).iter().any(|l| l.ends_with("/later")));
}

/// A cancelled crawl opens no further page.
#[test]
fn a_cancelled_crawl_opens_no_other_page() {
    let (origin, log) = site();
    let mut m = Mcp::start(&origin, &[]);
    let id = m.begin(
        "browser_crawl",
        json!({"url": format!("{origin}/links"), "limit": 9}),
    );
    asked_for(&log, "/slow0");
    m.cancel(id);
    let next = m.begin("browser_tabs", json!({"action": "list"}));
    let r = m.next();
    assert_eq!(r["id"], next, "{r}");
    let pages = seen(&log).len();
    assert!(!seen(&log).iter().any(|l| l.ends_with("/slow7")));
    std::thread::sleep(Duration::from_millis(1000));
    assert_eq!(seen(&log).len(), pages, "it went on");
}

/// `ping` is answered during a call; any other request waits for its turn.
#[test]
fn ping_is_answered_during_a_call() {
    let (origin, log) = site();
    let mut m = Mcp::start(&origin, &[]);
    let call = m.begin("browser_open", json!({"url": format!("{origin}/slow")}));
    asked_for(&log, "/slow");
    let list = m.ask("tools/list", json!({}));
    let ping = m.ask("ping", json!({}));
    let order: Vec<Value> = (0..3).map(|_| m.next()["id"].clone()).collect();
    assert_eq!(order, [json!(ping), json!(call), json!(list)]);
}

/// SR-002: what is no JSON-RPC message is answered as such, and the server goes on.
#[test]
fn malformed_messages_are_refused() {
    let (origin, _) = site();
    let mut m = Mcp::start(&origin, &[]);
    let (_server, url) = http_server(&origin, &[]);
    for bad in [
        r#"[{"jsonrpc":"2.0","id":7,"method":"ping"}]"#,
        r#""ping""#,
        r#"{"jsonrpc":"2.0","id":7}"#,
    ] {
        m.line(bad);
        let r = m.next();
        assert_eq!(r["error"]["code"], -32600, "{bad}: {r}");
        let out = exchange(&url, bad);
        assert!(out.starts_with("HTTP/1.1 400 "), "{bad}: {out}");
        assert!(out.contains("-32600"), "{bad}: {out}");
    }
    m.line("{nonsense");
    assert_eq!(m.next()["error"]["code"], -32700);
    assert!(m.open(&format!("{origin}/")).contains("Nothing"));
}

/// Kills its server at the end.
struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// `pageon mcp --http 0` and its endpoint.
fn http_server(origin: &str, extra: &[&str]) -> (Server, String) {
    let mut child = mcp(origin, &["--http", "0"])
        .args(extra)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap_or_else(|e| panic!("{e}"));
    let err = child.stderr.take().unwrap_or_else(|| panic!("stderr"));
    let server = Server(child);
    let mut lines = BufReader::new(err).lines().map_while(Result::ok);
    let url = lines
        .find_map(|l| Some(l.trim().strip_prefix("MCP endpoint: ")?.to_string()))
        .unwrap_or_else(|| panic!("no endpoint"));
    std::thread::spawn(move || lines.for_each(drop));
    (server, url)
}

/// `http://host/path` as host and path.
fn parts(url: &str) -> (&str, String) {
    let rest = url.trim_start_matches("http://");
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    (host, format!("/{path}"))
}

/// Sends one message; the connection stays open.
fn post(url: &str, body: &str) -> TcpStream {
    let (host, path) = parts(url);
    let msg: Value = serde_json::from_str(body).unwrap_or_default();
    let mut head = format!(
        "POST {path} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\n\
         Accept: application/json, text/event-stream\r\nContent-Length: {}\r\n",
        body.len()
    );
    if let Some(method) = msg["method"].as_str() {
        head += &format!("MCP-Protocol-Version: 2026-07-28\r\nMcp-Method: {method}\r\n");
    }
    if let Some(name) = msg["params"]["name"].as_str() {
        head += &format!("Mcp-Name: {name}\r\n");
    }
    let mut s = TcpStream::connect(host).unwrap_or_else(|e| panic!("{e}"));
    let _ = s.set_read_timeout(Some(Duration::from_secs(60)));
    write!(s, "{head}\r\n{body}").unwrap_or_else(|e| panic!("{e}"));
    s
}

fn exchange(url: &str, body: &str) -> String {
    let mut out = String::new();
    let _ = post(url, body).read_to_string(&mut out);
    out
}

/// A call as clients of the 2026 revision make it.
fn modern(tool: &str, args: Value, more: Value) -> String {
    let mut meta = json!({"io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientInfo": {"name": "test", "version": "0"},
        "io.modelcontextprotocol/clientCapabilities": {}});
    if let (Some(meta), Some(more)) = (meta.as_object_mut(), more.as_object()) {
        meta.extend(more.clone());
    }
    json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
           "params": {"name": tool, "arguments": args, "_meta": meta}})
    .to_string()
}

/// SR-002: clients that connect and say nothing delay nobody.
#[test]
fn silent_connections_delay_nobody() {
    let (origin, _) = site();
    let (_server, url) = http_server(&origin, &[]);
    let open = modern(
        "browser_open",
        json!({"url": format!("{origin}/")}),
        json!({}),
    );
    assert!(exchange(&url, &open).contains("Nothing"));
    let silent: Vec<TcpStream> = (0..8)
        .map(|_| TcpStream::connect(parts(&url).0).unwrap_or_else(|e| panic!("{e}")))
        .collect();
    std::thread::sleep(Duration::from_millis(100));
    let start = Instant::now();
    let out = exchange(&url, &modern("browser_observe", json!({}), json!({})));
    assert!(out.starts_with("HTTP/1.1 200 "), "{out}");
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "{:?}",
        start.elapsed()
    );
    drop(silent);
}

/// SR-001: a client that hangs up during a takeover takes the live view with it.
#[test]
fn hanging_up_ends_the_takeover() {
    let (origin, _) = site();
    let (_server, url) = http_server(&origin, &[]);
    let open = modern(
        "browser_open",
        json!({"url": format!("{origin}/")}),
        json!({}),
    );
    exchange(&url, &open);
    let s = post(
        &url,
        &modern(
            "browser_takeover",
            json!({"reason": "sign in", "timeout_s": 60}),
            json!({"progressToken": "p"}),
        ),
    );
    let mut lines = BufReader::new(s);
    let view = loop {
        let mut line = String::new();
        assert!(lines.read_line(&mut line).unwrap_or(0) > 0, "no live view");
        let msg = line.strip_prefix("data: ").unwrap_or_default();
        let msg: Value = serde_json::from_str(msg).unwrap_or_default();
        if let Some(u) = msg["params"]["_meta"]["url"].as_str() {
            break u.to_string();
        }
    };
    let (host, _) = parts(&view);
    assert!(TcpStream::connect(host).is_ok());
    drop(lines);
    let end = Instant::now() + Duration::from_secs(2);
    while TcpStream::connect(host).is_ok() {
        assert!(Instant::now() < end, "the live view is still open");
        std::thread::sleep(Duration::from_millis(50));
    }
    let next = exchange(&url, &modern("browser_observe", json!({}), json!({})));
    assert!(
        next.contains("browser_takeover, was cancelled; the person may have used the page"),
        "{next}"
    );
}

/// SR-004: nobody is asked about a beacon, it is not sent, and the outcome counts it.
#[test]
fn an_unsent_beacon_is_counted_and_asks_nobody() {
    let (origin, log) = site();
    let mut m = Mcp::start(&origin, &["--approve=client"]);
    let view = m.open(&format!("{origin}/"));
    let out = m.call("browser_click", json!({"ref": named(&view, "Beacon").1}));
    assert!(out.starts_with("ok click"), "{out}");
    assert!(out.contains("(1 beacon(s) not sent)"), "{out}");
    assert!(!seen(&log).iter().any(|l| l.starts_with("POST")));
    // A write of the page still asks.
    m.begin("browser_click", json!({"ref": named(&view, "Save").1}));
    assert_eq!(m.next()["method"], "elicitation/create");
}

/// SR-004: steps go on after a beacon and stop at a held write.
#[test]
fn a_beacon_does_not_stop_steps_and_a_held_write_does() {
    let (origin, log) = site();
    let mut m = Mcp::start(&origin, &[]);
    let view = m.open(&format!("{origin}/"));
    let click = |name: &str| format!("click {}", named(&view, name).1);
    let out = m.call(
        "browser_act",
        json!({"steps": [click("Beacon"), click("Add")]}),
    );
    assert!(out.contains("Added") && !out.contains("not run"), "{out}");
    let out = m.call(
        "browser_act",
        json!({"steps": [click("Save"), click("Add")]}),
    );
    assert!(out.contains("stopped after step 1 of 2"), "{out}");
    assert!(!seen(&log).iter().any(|l| l.starts_with("POST")));
}

/// An operator who lets the site's writes through lets its beacons through too.
#[test]
fn beacons_go_where_writes_go() {
    let (origin, log) = site();
    let mut m = Mcp::start(&origin, &["--allow-writes", &origin]);
    let view = m.open(&format!("{origin}/"));
    let out = m.call("browser_click", json!({"ref": named(&view, "Beacon").1}));
    assert!(!out.contains("not sent"), "{out}");
    asked_for(&log, "/log");
    assert!(seen(&log).contains(&"POST /log".to_string()));
}

/// A click that only moves the focus had no effect on the page, and says what moved.
#[test]
fn a_moved_focus_is_no_effect_on_the_page() {
    let (origin, _) = site();
    let mut m = Mcp::start(&origin, &[]);
    let view = m.open(&format!("{origin}/"));
    let button = named(&view, "Nothing").1;
    let first = m.call("browser_click", json!({ "ref": button }));
    assert!(
        first.contains("no effect but the focus: nothing else on the page changed"),
        "{first}"
    );
    let second = m.call("browser_click", json!({ "ref": button }));
    assert!(
        second.contains("no effect: nothing on the page changed"),
        "{second}"
    );
}

/// Fields say what they take: a file field is one, and names its file.
#[test]
fn fields_say_what_they_take() {
    let (origin, _) = site();
    let dir = std::env::temp_dir().join(format!("pageon-honest-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{e}"));
    let cv = dir.join("cv.txt");
    std::fs::write(&cv, "hello").unwrap_or_else(|e| panic!("{e}"));
    let staged = format!("cv@{origin}={}", cv.display());
    let mut m = Mcp::start(&origin, &["--file", &staged]);
    let view = m.open(&format!("{origin}/"));
    assert!(named(&view, "Time").0.starts_with("time "), "{view}");
    let (line, field) = named(&view, "CV");
    assert!(line.starts_with("file "), "{line}");
    let date = named(&view, "Date").1;
    let out = m.call("browser_type", json!({"ref": date, "text": "31.12.2026"}));
    assert!(
        out.contains("write it as YYYY-MM-DD, for example 2027-03-05"),
        "{out}"
    );
    m.call("browser_upload", json!({"ref": field, "files": ["cv"]}));
    let view = m.call("browser_observe", json!({"full": true}));
    assert!(named(&view, "CV").0.contains("=\"cv.txt\""), "{view}");
    let _ = std::fs::remove_dir_all(&dir);
}
