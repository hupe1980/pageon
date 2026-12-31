//! Approvals through the MCP client (`pageon mcp --approve=client`): a scripted client of
//! each protocol era answers form elicitations, and a local shop logs every write it receives.

use std::io::{BufRead, BufReader, Read as _, Write as _};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

type Posts = Arc<Mutex<Vec<(String, String)>>>;

const CHECKOUT: &str = "<title>Checkout</title><form method=post action=/orders>\
<input type=hidden name=sku value=A1><input type=hidden name=qty value=1>\
<button>Place order</button></form>";

/// Each click asks the server for a fresh nonce, then posts it: the body differs every time.
const CHANGING: &str = "<title>Changing</title><button id=b>Place order</button><p id=out></p>\
<script>document.getElementById('b').onclick = async () => {\
const n = await (await fetch('/nonce')).text();\
const r = await fetch('/orders', {method: 'POST', body: 'nonce=' + n});\
document.getElementById('out').textContent = 'status ' + r.status; };</script>";

/// One click, two writes.
const TWICE: &str = "<title>Twice</title><button id=b>Place order</button><p id=out></p>\
<script>document.getElementById('b').onclick = async () => {\
await fetch('/a', {method: 'POST', body: 'one'});\
await fetch('/b', {method: 'POST', body: 'two'});\
document.getElementById('out').textContent = 'done'; };</script>";

/// One button counts, one writes.
const BOTH: &str = "<title>Both</title><button id=c>Count</button><button id=s>Send</button>\
<p id=out></p><script>let n = 0;\
c.onclick = () => out.textContent = 'count ' + ++n;\
s.onclick = () => fetch('/orders', {method: 'POST', body: 'one'});</script>";

fn read_request(s: &mut std::net::TcpStream) -> String {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let n = s.read(&mut chunk).unwrap_or(0);
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        let text = String::from_utf8_lossy(&buf);
        if let Some(end) = text.find("\r\n\r\n") {
            let len = text[..end]
                .lines()
                .find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.eq_ignore_ascii_case("content-length")
                        .then(|| v.trim().parse::<usize>().ok())?
                })
                .unwrap_or(0);
            if buf.len() >= end + 4 + len {
                break;
            }
        }
    }
    String::from_utf8_lossy(&buf).into_owned()
}

/// The shop: pages above, `/nonce` (a new number each time), and every POST logged.
fn shop() -> (String, Posts) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap_or_else(|e| panic!("{e}"));
    let origin = format!(
        "http://127.0.0.1:{}",
        listener.local_addr().map(|a| a.port()).unwrap_or(0)
    );
    let posts: Posts = Arc::default();
    let log = posts.clone();
    std::thread::spawn(move || {
        let mut nonce = 0u32;
        for stream in listener.incoming().flatten() {
            let mut s = stream;
            let req = read_request(&mut s);
            let line = req.lines().next().unwrap_or_default().to_string();
            let path = line.split(' ').nth(1).unwrap_or_default().to_string();
            let body = req.split_once("\r\n\r\n").map(|x| x.1).unwrap_or_default();
            let page: String = if line.starts_with("POST ") {
                log.lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push((path.clone(), body.to_string()));
                "<title>Thanks</title><p>Order placed".into()
            } else {
                match path.as_str() {
                    "/" => CHECKOUT.into(),
                    "/changing" => CHANGING.into(),
                    "/twice" => TWICE.into(),
                    "/both" => BOTH.into(),
                    "/search" => "<title>Search</title><form method=post action=/orders><label>Find <input name=q></label></form>".into(),
                    "/nonce" => {
                        nonce += 1;
                        nonce.to_string()
                    }
                    _ => String::new(),
                }
            };
            let _ = write!(
                s,
                "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{page}",
                page.len()
            );
        }
    });
    (origin, posts)
}

fn posts(p: &Posts) -> Vec<(String, String)> {
    p.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

const FORM: &str = r#"{"elicitation": {"form": {}}}"#;

struct Mcp {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    next: u64,
    /// `_meta` capabilities for 2026-07-28 calls; `None` after a legacy `initialize`.
    caps: Option<Value>,
}

impl Mcp {
    fn start(origin: &str, extra: &[&str]) -> Self {
        let mut args = vec![
            "mcp",
            "--structured",
            "--origin",
            origin,
            "--private-network",
            "allow",
            "--robots",
            "ignore",
        ];
        args.extend_from_slice(extra);
        let mut child = Command::new(env!("CARGO_BIN_EXE_pageon"))
            .args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap_or_else(|e| panic!("{e}"));
        let input = child.stdin.take().unwrap_or_else(|| panic!("stdin"));
        let output = BufReader::new(child.stdout.take().unwrap_or_else(|| panic!("stdout")));
        Self {
            child,
            input,
            output,
            next: 1,
            caps: None,
        }
    }

    /// A 2026-07-28 client with these capabilities.
    fn modern(origin: &str, caps: &str) -> Self {
        let mut m = Self::start(origin, &["--approve=client"]);
        m.caps = Some(serde_json::from_str(caps).unwrap_or_else(|e| panic!("{e}")));
        m
    }

    /// A legacy client that initialized with `version` and these capabilities.
    fn legacy(origin: &str, version: &str, caps: &str) -> Self {
        let mut m = Self::start(origin, &["--approve=client"]);
        let caps: Value = serde_json::from_str(caps).unwrap_or_else(|e| panic!("{e}"));
        m.send(
            &json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
            "protocolVersion": version, "capabilities": caps,
            "clientInfo": {"name": "test", "version": "0"}}}),
        );
        m.until(|v| v["id"] == 0);
        m.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        m
    }

    fn send(&mut self, msg: &Value) {
        let _ = writeln!(self.input, "{msg}");
        let _ = self.input.flush();
    }

    /// Reads messages until one matches.
    fn until(&mut self, want: impl Fn(&Value) -> bool) -> Value {
        let mut line = String::new();
        loop {
            line.clear();
            if self.output.read_line(&mut line).unwrap_or(0) == 0 {
                panic!("pageon mcp ended");
            }
            if let Ok(v) = serde_json::from_str::<Value>(&line)
                && want(&v)
            {
                return v;
            }
        }
    }

    /// Sends a tool call (with `more` merged into its params); returns its id.
    fn start_call(&mut self, tool: &str, args: Value, more: Value) -> u64 {
        let id = self.next;
        self.next += 1;
        let mut params = json!({"name": tool, "arguments": args});
        if let Some(caps) = &self.caps {
            params["_meta"] = json!({"io.modelcontextprotocol/protocolVersion": "2026-07-28",
                "io.modelcontextprotocol/clientCapabilities": caps});
        }
        if let (Some(p), Some(m)) = (params.as_object_mut(), more.as_object()) {
            p.extend(m.clone());
        }
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": params}));
        id
    }

    fn call_with(&mut self, tool: &str, args: Value, more: Value) -> Value {
        let id = self.start_call(tool, args, more);
        self.until(|v| v["id"] == id)["result"].clone()
    }

    fn call(&mut self, tool: &str, args: Value) -> Value {
        self.call_with(tool, args, json!({}))
    }

    /// Opens `url` and returns the ref of the "Place order" button.
    fn open(&mut self, url: &str) -> String {
        let r = self.call("browser_open", json!({"url": url}));
        let text = text(&r);
        let line = text
            .lines()
            .find(|l| l.contains("Place order"))
            .unwrap_or_else(|| panic!("no button in {text}"));
        line.split_whitespace()
            .find(|w| {
                w.len() > 1 && w.starts_with('e') && w[1..].chars().all(|c| c.is_ascii_digit())
            })
            .unwrap_or_else(|| panic!("no ref in {line}"))
            .to_string()
    }

    fn tools_len(&mut self) -> usize {
        let id = self.next;
        self.next += 1;
        let mut params = json!({});
        if let Some(caps) = &self.caps {
            params["_meta"] = json!({"io.modelcontextprotocol/protocolVersion": "2026-07-28",
                "io.modelcontextprotocol/clientCapabilities": caps});
        }
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": "tools/list", "params": params}));
        self.until(|v| v["id"] == id)["result"]["tools"]
            .to_string()
            .len()
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn text(r: &Value) -> String {
    r["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn answer(state: &Value, action: &str, approve: bool) -> Value {
    json!({"requestState": state, "inputResponses": {"approve": {
        "action": action, "content": {"approve": approve}}}})
}

/// The question of an `input_required` result.
fn question(r: &Value) -> String {
    assert_eq!(r["resultType"], "input_required", "{r}");
    let p = &r["inputRequests"]["approve"]["params"];
    assert_eq!(
        r["inputRequests"]["approve"]["method"],
        "elicitation/create"
    );
    assert_eq!(p["mode"], "form");
    assert_eq!(p["requestedSchema"]["required"][0], "approve");
    p["message"].as_str().unwrap_or_default().to_string()
}

#[test]
fn an_approved_write_is_sent_exactly_once() {
    let (origin, log) = shop();
    let mut m = Mcp::modern(&origin, FORM);
    let button = m.open(&format!("{origin}/"));
    let r = m.call("browser_click", json!({"ref": button}));
    let q = question(&r);
    assert!(q.starts_with("pageon wants to send a write"), "{q}");
    assert!(q.contains(&format!("POST {origin}/orders")), "{q}");
    assert!(q.contains("from: click"), "{q}");
    assert!(q.contains("Place order"), "{q}");
    assert!(
        q.contains("sends:\n  \"sku\": \"A1\"\n  \"qty\": \"1\"\n"),
        "{q}"
    );
    assert!(posts(&log).is_empty(), "nothing is sent before the answer");

    let done = m.call_with(
        "browser_click",
        json!({"ref": button}),
        answer(&r["requestState"], "accept", true),
    );
    assert_ne!(done["isError"], true, "{done}");
    assert!(text(&done).contains("Order placed"), "{}", text(&done));
    assert_eq!(
        posts(&log),
        vec![("/orders".to_string(), "sku=A1&qty=1".to_string())]
    );

    // The approval is used up: the same request later is asked again.
    let button = m.open(&format!("{origin}/"));
    let again = m.call("browser_click", json!({"ref": button}));
    question(&again);
    assert_eq!(posts(&log).len(), 1);
}

/// The action that is asked about runs again in its own tab, whichever step came before it.
#[test]
fn a_write_is_asked_about_while_several_tabs_are_open() {
    let (origin, log) = shop();
    let mut m = Mcp::modern(&origin, FORM);
    let button = m.open(&format!("{origin}/"));
    let url = format!("{origin}/search");
    m.call("browser_tabs", json!({"action": "new", "url": url}));
    m.call("browser_tabs", json!({"action": "select", "tab": "t1"}));
    let r = m.call("browser_click", json!({"ref": button}));
    assert!(question(&r).contains(&format!("POST {origin}/orders")));
    let done = m.call_with(
        "browser_click",
        json!({"ref": button}),
        answer(&r["requestState"], "accept", true),
    );
    assert!(text(&done).contains("Order placed"), "{}", text(&done));
    assert_eq!(done["structuredContent"]["tab"], "t1", "{done}");
    assert_eq!(posts(&log).len(), 1);
}

/// `--allow-writes`: nobody is asked there, and other origins stay closed.
#[test]
fn writes_to_an_own_server_need_no_question() {
    let (origin, log) = shop();
    let (other, others) = shop();
    let mut m = Mcp::start(&other, &["--allow-writes", &origin]);
    m.caps = Some(json!({}));
    let button = m.open(&format!("{origin}/"));
    let done = m.call("browser_click", json!({"ref": button}));
    assert!(text(&done).contains("Order placed"), "{}", text(&done));
    assert_eq!(posts(&log).len(), 1);
    // The other origin is granted, but somebody has to decide: said once how.
    let opened = text(&m.call("browser_open", json!({"url": format!("{other}/both")})));
    let send = opened
        .lines()
        .find(|l| l.contains("Send"))
        .and_then(|l| l.split_whitespace().nth(1))
        .unwrap_or_else(|| panic!("{opened}"))
        .to_string();
    let held = text(&m.call("browser_click", json!({"ref": send})));
    assert!(held.contains("--allow-writes ORIGIN"), "{held}");
    let again = text(&m.call("browser_click", json!({"ref": send})));
    assert!(
        again.contains("held") && !again.contains("--allow-writes ORIGIN"),
        "{again}"
    );
    assert!(posts(&others).is_empty());
    // A guard decides there too.
    let mut m = Mcp::start(&other, &["--allow-writes", &origin, "--guard", "exit 1"]);
    m.caps = Some(json!({}));
    let r = m.call("browser_open", json!({"url": format!("{origin}/")}));
    assert!(text(&r).contains("guard failed"), "{r}");
}

#[test]
fn declines_and_unticked_answers_send_nothing() {
    let (origin, log) = shop();
    let mut m = Mcp::modern(&origin, FORM);
    let button = m.open(&format!("{origin}/"));
    for (action, tick) in [("decline", false), ("cancel", true), ("accept", false)] {
        let r = m.call("browser_click", json!({"ref": button}));
        question(&r);
        let d = m.call_with(
            "browser_click",
            json!({"ref": button}),
            answer(&r["requestState"], action, tick),
        );
        assert_eq!(d["isError"], true, "{d}");
        assert_eq!(d["structuredContent"]["error"]["kind"], "declined", "{d}");
        assert!(text(&d).contains("nothing was sent"), "{}", text(&d));
    }
    // A state the server did not give starts a new call, which asks again.
    let r = m.call_with(
        "browser_click",
        json!({"ref": button}),
        answer(&json!("0123"), "accept", true),
    );
    question(&r);
    assert!(posts(&log).is_empty());
}

#[test]
fn a_previous_protocol_client_is_asked_and_answers_in_the_call() {
    let (origin, log) = shop();
    let mut m = Mcp::legacy(&origin, "2025-11-25", FORM);
    let button = m.open(&format!("{origin}/"));
    let id = m.start_call("browser_click", json!({"ref": button}), json!({}));
    let ask = m.until(|v| v["method"] == "elicitation/create");
    assert_eq!(ask["params"]["mode"], "form");
    let q = ask["params"]["message"].as_str().unwrap_or_default();
    assert!(q.contains(&format!("POST {origin}/orders")), "{q}");
    // Pings are answered while the person decides.
    m.send(&json!({"jsonrpc": "2.0", "id": "p", "method": "ping"}));
    m.until(|v| v["id"] == "p");
    m.send(&json!({"jsonrpc": "2.0", "id": ask["id"], "result": {
        "action": "accept", "content": {"approve": true}}}));
    let done = m.until(|v| v["id"] == id)["result"].clone();
    assert_ne!(done["isError"], true, "{done}");
    assert_eq!(posts(&log).len(), 1);

    // Decline, then a cancelled call: nothing more is sent.
    let button = m.open(&format!("{origin}/"));
    let id = m.start_call("browser_click", json!({"ref": button}), json!({}));
    let ask = m.until(|v| v["method"] == "elicitation/create");
    m.send(&json!({"jsonrpc": "2.0", "id": ask["id"], "result": {"action": "decline"}}));
    let d = m.until(|v| v["id"] == id)["result"].clone();
    assert_eq!(d["structuredContent"]["error"]["kind"], "declined", "{d}");
    let id = m.start_call("browser_click", json!({"ref": button}), json!({}));
    m.until(|v| v["method"] == "elicitation/create");
    m.send(
        &json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
        "params": {"requestId": id, "reason": "timeout"}}),
    );
    // The cancelled call has no reply; the next one says what became of it.
    let next = m.start_call("browser_observe", json!({}), json!({}));
    let r = m.until(|v| v["id"] == id || v["id"] == next);
    assert_eq!(r["id"], next, "{r}");
    assert!(
        r.to_string().contains("browser_click, was cancelled"),
        "{r}"
    );
    assert_eq!(posts(&log).len(), 1);
}

#[test]
fn a_2025_06_18_client_is_asked_without_a_mode() {
    let (origin, log) = shop();
    let mut m = Mcp::legacy(&origin, "2025-06-18", r#"{"elicitation": {}}"#);
    let button = m.open(&format!("{origin}/"));
    let id = m.start_call("browser_click", json!({"ref": button}), json!({}));
    let ask = m.until(|v| v["method"] == "elicitation/create");
    assert!(ask["params"].get("mode").is_none(), "{ask}");
    m.send(&json!({"jsonrpc": "2.0", "id": ask["id"], "result": {
        "action": "accept", "content": {"approve": true}}}));
    m.until(|v| v["id"] == id);
    assert_eq!(posts(&log).len(), 1);
}

#[test]
fn a_client_that_cannot_ask_gets_the_refusal_with_guidance() {
    let (origin, log) = shop();
    for mut m in [
        Mcp::modern(&origin, "{}"),
        Mcp::modern(&origin, r#"{"elicitation": {"url": {}}}"#),
        Mcp::legacy(&origin, "2025-11-25", "{}"),
    ] {
        let button = m.open(&format!("{origin}/"));
        let r = m.call("browser_click", json!({"ref": button}));
        assert_ne!(r["resultType"], "input_required", "{r}");
        let t = text(&r);
        assert!(t.starts_with(&format!("held: POST {origin}/orders")), "{t}");
        assert!(t.contains("no form elicitation"), "{t}");
        assert_eq!(r["structuredContent"]["approval"]["asked"], false, "{r}");
    }
    assert!(posts(&log).is_empty());
}

#[test]
fn a_changed_request_is_not_covered_and_asked_again() {
    let (origin, log) = shop();
    let mut m = Mcp::modern(&origin, FORM);
    let button = m.open(&format!("{origin}/changing"));
    let r = m.call("browser_click", json!({"ref": button}));
    assert!(!question(&r).contains("changed"));
    let again = m.call_with(
        "browser_click",
        json!({"ref": button}),
        answer(&r["requestState"], "accept", true),
    );
    let q = question(&again);
    assert!(q.contains("The page changed the request"), "{q}");
    assert!(posts(&log).is_empty(), "{:?}", posts(&log));
}

#[test]
fn a_second_write_after_an_approved_one_is_refused_not_asked() {
    let (origin, log) = shop();
    let mut m = Mcp::modern(&origin, FORM);
    let button = m.open(&format!("{origin}/twice"));
    let r = m.call("browser_click", json!({"ref": button}));
    assert!(question(&r).contains(&format!("POST {origin}/a")));
    let done = m.call_with(
        "browser_click",
        json!({"ref": button}),
        answer(&r["requestState"], "accept", true),
    );
    let t = text(&done);
    assert!(t.starts_with(&format!("held: POST {origin}/b")), "{t}");
    assert!(t.contains("already sent"), "{t}");
    assert_eq!(posts(&log), vec![("/a".to_string(), "one".to_string())]);
}

#[test]
fn the_tool_list_does_not_grow() {
    let (origin, _) = shop();
    let with = Mcp::modern(&origin, FORM).tools_len();
    let mut plain = Mcp::start(&origin, &[]);
    plain.caps = Some(json!({}));
    assert_eq!(with, plain.tools_len());
}

#[test]
fn a_late_answer_denies() {
    use pageon::{Config, LoadOptions};
    let (origin, log) = shop();
    let approvals =
        pageon::mcp::ClientApprovals::new().with_timeout(std::time::Duration::from_millis(1));
    let config = Config::new().origin(&origin).approver(approvals.approver());
    let options = pageon::mcp::McpOptions {
        structured: true,
        sandbox: false,
        load: LoadOptions {
            allow_private_network: true,
            robots: false,
            ..LoadOptions::default()
        },
        approvals: Some(approvals),
        ..Default::default()
    };
    let (requests, mut to_server) = std::io::pipe().unwrap_or_else(|e| panic!("{e}"));
    let (from_server, replies) = std::io::pipe().unwrap_or_else(|e| panic!("{e}"));
    let client = std::thread::spawn(move || {
        let mut replies = BufReader::new(from_server);
        let mut read = |want: &dyn Fn(&Value) -> bool| -> Value {
            let mut line = String::new();
            loop {
                line.clear();
                assert!(
                    replies.read_line(&mut line).unwrap_or(0) > 0,
                    "server ended"
                );
                if let Ok(v) = serde_json::from_str::<Value>(&line)
                    && want(&v)
                {
                    return v;
                }
            }
        };
        let mut send = |v: Value| {
            let _ = writeln!(to_server, "{v}");
            let _ = to_server.flush();
        };
        send(
            json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
            "protocolVersion": "2025-11-25", "capabilities": {"elicitation": {"form": {}}},
            "clientInfo": {"name": "test", "version": "0"}}}),
        );
        read(&|v| v["id"] == 0);
        send(
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
            "name": "browser_open", "arguments": {"url": format!("{origin}/")}}}),
        );
        let opened = read(&|v| v["id"] == 1);
        let view = opened["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let line = view
            .lines()
            .find(|l| l.contains("Place order"))
            .unwrap_or_default();
        let button = line
            .split_whitespace()
            .find(|w| w.starts_with('e') && w[1..].chars().all(|c| c.is_ascii_digit()))
            .unwrap_or_default()
            .to_string();
        send(
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {
            "name": "browser_click", "arguments": {"ref": button}}}),
        );
        let ask = read(&|v| v["method"] == "elicitation/create");
        std::thread::sleep(std::time::Duration::from_millis(50));
        send(json!({"jsonrpc": "2.0", "id": ask["id"], "result": {
            "action": "accept", "content": {"approve": true}}}));
        let r = read(&|v| v["id"] == 2);
        drop(to_server);
        r["result"].clone()
    });
    pageon::mcp::serve_with(&config, options, BufReader::new(requests), replies)
        .unwrap_or_else(|e| panic!("{e}"));
    let r = client.join().unwrap_or_else(|_| panic!("client"));
    assert_eq!(r["structuredContent"]["error"]["kind"], "declined", "{r}");
    assert!(
        r["content"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .contains("limit"),
        "{r}"
    );
    assert!(posts(&log).is_empty());
}

/// A run asks for the write one of its steps makes; an approval goes on from that step, and
/// what ran before is not done twice.
#[test]
fn a_run_goes_on_after_the_approval() {
    let (origin, log) = shop();
    let mut m = Mcp::modern(&origin, FORM);
    let page = text(&m.call("browser_open", json!({"url": format!("{origin}/both")})));
    let at = |name: &str| {
        let line = page.lines().find(|l| l.contains(&format!("\"{name}\"")));
        let line = line.unwrap_or_else(|| panic!("no {name} in {page}"));
        let r = line.split_whitespace().nth(1).unwrap_or_default();
        r.to_string()
    };
    let steps = [
        format!("click {}", at("Count")),
        format!("click {}", at("Send")),
        format!("click {}", at("Count")),
    ];
    let r = m.call("browser_act", json!({"steps": steps}));
    assert!(question(&r).contains("POST"), "{r}");
    assert!(posts(&log).is_empty(), "nothing is sent before the answer");
    let r = m.call_with(
        "browser_act",
        json!({"steps": steps}),
        answer(&r["requestState"], "accept", true),
    );
    let t = text(&r);
    assert_ne!(r["isError"], true, "{t}");
    assert!(t.contains("the step before it ran"), "{t}");
    // Counted once before the write and once after it.
    assert!(t.contains("count 2"), "{t}");
    assert_eq!(posts(&log).len(), 1);
}

/// The same for a form, whose refused navigation is an error of its step, and for `submit`.
#[test]
fn a_form_at_the_end_of_a_run_is_asked_about() {
    let (origin, log) = shop();
    let mut m = Mcp::modern(&origin, FORM);
    let button = m.open(&format!("{origin}/"));
    let args = json!({"steps": ["press Tab", format!("click {button}")], "expect": ["see \"Order placed\""]});
    let r = m.call("browser_act", args.clone());
    assert!(question(&r).contains("/orders"), "{r}");
    let r = m.call_with(
        "browser_act",
        args,
        answer(&r["requestState"], "accept", true),
    );
    assert_ne!(r["isError"], true, "{r}");
    assert!(text(&r).contains("Order placed"), "{r}");
    assert_eq!(posts(&log).len(), 1);

    let r = m.call("browser_open", json!({"url": format!("{origin}/search")}));
    let page = text(&r);
    let field = page
        .lines()
        .find_map(|l| l.trim().strip_prefix("textbox "))
        .and_then(|l| l.split(' ').next())
        .unwrap_or_else(|| panic!("{page}"));
    let args = json!({"ref": field, "text": "lamp", "submit": true});
    let r = m.call("browser_type", args.clone());
    assert!(question(&r).contains("/orders"), "{r}");
    let r = m.call_with(
        "browser_type",
        args,
        answer(&r["requestState"], "accept", true),
    );
    assert!(text(&r).contains("Order placed"), "{r}");
    let sent = posts(&log);
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[1].1, "q=lamp");
}
