//! Expectations: checked after actions over MCP (caged and in-process), the CLI, `fetch` and
//! workflow runs, against a local shop whose orders succeed or fail on demand.

use std::io::{BufRead, BufReader, Read as _, Write as _};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

#[derive(Default)]
struct Shop {
    fail: bool,
    disconnect: bool,
    bodies: Vec<Vec<u8>>,
    orders: u32,
}

const HOME: &str = r#"<title>Shop</title><h1>Shop</h1><p hidden>Order confirmed</p>
<form method=post action="/orders?token=abcdef123456"><button>Place order</button></form>
<a href="/report.pdf">Report</a>"#;

fn serve() -> (String, Arc<Mutex<Shop>>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap_or_else(|e| panic!("{e}"));
    let origin = format!(
        "http://127.0.0.1:{}",
        listener.local_addr().map(|a| a.port()).unwrap_or(0)
    );
    let shop = Arc::new(Mutex::new(Shop::default()));
    let state = shop.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut s = stream;
            let mut reader = BufReader::new(&s);
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or_default() == 0 {
                continue;
            }
            loop {
                let mut header = String::new();
                if reader.read_line(&mut header).unwrap_or_default() == 0 || header == "\r\n" {
                    break;
                }
            }
            let mut shop = state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let (status, head, body): (&str, &str, String) = if line.starts_with("GET / ") {
                ("200 OK", "content-type: text/html\r\n", HOME.into())
            } else if line.starts_with("POST /orders") {
                shop.orders += 1;
                if line.starts_with("POST /orders/count ") {
                    let mut tag = [0; 8];
                    if reader.read_exact(&mut tag).is_err() {
                        continue;
                    }
                    shop.bodies.push(tag.to_vec());
                }
                if shop.disconnect {
                    continue;
                }
                if shop.fail {
                    ("500 Internal Server Error", "content-type: text/html\r\n", "<title>Error</title><h1>Payment declined</h1><p hidden>Order confirmed</p>".into())
                } else {
                    ("302 Found", "location: /done\r\n", String::new())
                }
            } else if line.starts_with("GET /board ") {
                ("200 OK", "content-type: text/html\r\n", r#"
        <button id="a">Start</button><button id="b">Finish</button>
        <script>
        document.getElementById('a').addEventListener('pointerdown', () => document.getElementById('b').remove());
        </script>"#.into())
            } else if line.starts_with("GET /done") {
                ("200 OK", "content-type: text/html\r\n", "<title>Thanks</title><h1>Thanks</h1><p>Order confirmed</p><button>Track</button>".into())
            } else if line.starts_with("GET /report.pdf") {
                (
                    "200 OK",
                    "content-type: application/pdf\r\ncontent-disposition: attachment; filename=\"report.pdf\"\r\n",
                    "%PDF-1.4 not really".into(),
                )
            } else {
                ("404 Not Found", "", String::new())
            };
            drop(shop);
            let _ = write!(
                s,
                "HTTP/1.1 {status}\r\n{head}content-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (origin, shop)
}

struct Mcp {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    next: u64,
}

impl Mcp {
    fn start(origin: &str, caged: bool) -> Self {
        let mut args = vec![
            "mcp",
            "--structured",
            "--tools",
            "core,workflow",
            "--origin",
            origin,
            "--guard",
            include_str!("common/fixture-guard.sh"),
            "--private-network",
            "allow",
            "--robots",
            "ignore",
        ];
        if !caged {
            args.push("--no-sandbox");
        }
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
        }
    }

    fn call(&mut self, tool: &str, args: Value) -> Value {
        let id = self.next;
        self.next += 1;
        let msg = json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {
            "name": tool, "arguments": args,
            "_meta": {"io.modelcontextprotocol/protocolVersion": "2026-07-28",
                      "io.modelcontextprotocol/clientCapabilities": {}}}});
        let _ = writeln!(self.input, "{msg}");
        let _ = self.input.flush();
        let mut line = String::new();
        loop {
            line.clear();
            assert!(
                self.output.read_line(&mut line).unwrap_or(0) > 0,
                "pageon mcp ended"
            );
            if let Ok(v) = serde_json::from_str::<Value>(&line)
                && v["id"] == id
            {
                return v["result"].clone();
            }
        }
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

fn set_fail(shop: &Arc<Mutex<Shop>>, fail: bool) {
    if let Ok(mut s) = shop.lock() {
        s.fail = fail;
    }
}

fn orders(shop: &Arc<Mutex<Shop>>) -> u32 {
    shop.lock().map(|s| s.orders).unwrap_or(0)
}

fn verify(caged: bool) {
    let (origin, shop) = serve();
    let mut m = Mcp::start(&origin, caged);
    let home = m.call("browser_open", json!({"url": format!("{origin}/")}));
    assert!(
        text(&home).contains("button e1 \"Place order\""),
        "{}",
        text(&home)
    );

    // Everything as expected: each line with its evidence, no error; the token redacted.
    let r = m.call(
        "browser_click",
        json!({"ref": "e1", "expect": [
            "url /done",
            "see \"Order confirmed\"",
            "see button \"Track\"",
            "no \"Payment declined\"",
            "request POST /orders 2xx"
        ]}),
    );
    let t = text(&r);
    assert_ne!(r["isError"], true, "{t}");
    assert!(t.starts_with("✓ url /done: at http://127.0.0.1:"), "{t}");
    assert!(t.contains("✓ see button \"Track\": button e"), "{t}");
    assert!(
        t.contains("✓ request POST /orders 2xx: POST http://127.0.0.1:"),
        "{t}"
    );
    assert!(
        t.contains("token=[redacted]") && !t.contains("abcdef123456"),
        "{t}"
    );
    assert_eq!(
        r["structuredContent"]["expectations"]
            .as_array()
            .map(Vec::len),
        Some(5)
    );
    // Saved into the workflow, checked on every run.
    let wf = m.call("browser_workflow_save", json!({}));
    let wf = wf["structuredContent"]["workflow"].clone();
    assert_eq!(
        wf["steps"][0]["check"][4], "request POST /orders 2xx",
        "{wf}"
    );

    // The order fails: the hidden "Order confirmed" does not count, the 500 is the evidence.
    set_fail(&shop, true);
    m.call("browser_open", json!({"url": format!("{origin}/")}));
    let r = m.call(
        "browser_click",
        json!({"ref": "button \"Place order\"", "expect": ["request POST /orders 2xx", "see \"Order confirmed\""]}),
    );
    let t = text(&r);
    assert_eq!(r["isError"], true, "{t}");
    assert!(
        t.contains("✗ request POST /orders 2xx: POST http://127.0.0.1:"),
        "{t}"
    );
    assert!(t.contains("→ 500"), "{t}");
    assert!(
        t.contains("✗ see \"Order confirmed\": not on the page (it says \"Payment declined\")"),
        "{t}"
    );

    // Downloads.
    m.call("browser_open", json!({"url": format!("{origin}/")}));
    let r = m.call(
        "browser_click",
        json!({"ref": "link \"Report\"", "expect": ["download *.pdf"]}),
    );
    assert!(
        text(&r).starts_with("✓ download *.pdf: downloaded \"report.pdf\""),
        "{}",
        text(&r)
    );

    // A malformed expectation is refused before acting.
    let before = orders(&shop);
    let r = m.call(
        "browser_click",
        json!({"ref": "button \"Place order\"", "expect": ["see Order"]}),
    );
    assert_eq!(r["isError"], true);
    assert!(text(&r).contains("is not an expectation"), "{}", text(&r));
    assert_eq!(orders(&shop), before, "the action ran");

    // The saved workflow, replayed while orders fail, stops at the failed check.
    let r = m.call("browser_workflow_run", json!({"workflow": wf}));
    let t = text(&r);
    assert!(t.contains("drifted"), "{t}");
    assert!(
        t.contains("check failed: ✗ url /done: at http://127.0.0.1:"),
        "{t}"
    );
    set_fail(&shop, false);
    let r = m.call("browser_workflow_run", json!({"workflow": wf}));
    assert!(text(&r).contains("done"), "{}", text(&r));

    // A strict path check stays strict. Offer a matching prefix only.
    m.call("browser_open", json!({"url": format!("{origin}/")}));
    let mismatch = m.call(
        "browser_click",
        json!({"ref": "button \"Place order\"", "expect": ["url /don", "url /other"]}),
    );
    let details = text(&mismatch);
    assert!(
        details.contains("url /don*") && !details.contains("url /other*"),
        "{details}"
    );
}

#[test]
fn expectations_caged() {
    verify(true);
}

#[test]
fn expectations_in_process() {
    verify(false);
}

#[cfg(unix)]
#[test]
fn the_cli_and_fetch_exit_8_on_a_failed_expectation() {
    let (origin, shop) = serve();
    let pageon = |args: &[&str], sessions: &std::path::Path| {
        Command::new(env!("CARGO_BIN_EXE_pageon"))
            .args(args)
            .env("PAGEON_SESSIONS", sessions)
            .env_remove("PAGEON_SESSION")
            .output()
            .unwrap_or_else(|e| panic!("{e}"))
    };
    let dir = std::env::temp_dir().join(format!("pgv8-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let home = format!("{origin}/");
    let net = [
        "--origin",
        origin.as_str(),
        "--guard",
        include_str!("common/fixture-guard.sh"),
        "--private-network",
        "allow",
        "--robots",
        "ignore",
        "--no-sandbox",
    ];
    let fetch = |expect: &str| {
        let mut args = vec![
            "fetch",
            home.as_str(),
            "--act",
            "click e1",
            "--expect",
            expect,
        ];
        args.extend_from_slice(&net);
        pageon(&args, &dir)
    };
    let o = fetch("see \"Thanks\"");
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(String::from_utf8_lossy(&o.stderr).contains("✓ see \"Thanks\""));
    set_fail(&shop, true);
    let o = fetch("see \"Thanks\"");
    assert_eq!(
        o.status.code(),
        Some(8),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );

    let mut open = vec!["open", home.as_str()];
    open.extend_from_slice(&net);
    assert!(pageon(&open, &dir).status.success());
    let o = pageon(&["click", "e1", "--expect", "url /done"], &dir);
    assert_eq!(
        o.status.code(),
        Some(8),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(String::from_utf8_lossy(&o.stderr).contains("✗ url /done: at http://127.0.0.1:"));
    pageon(&["close"], &dir);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[ignore = "timing: run with --release -- --ignored"]
#[allow(clippy::disallowed_methods)] // a timing harness measures wall time on purpose
fn checks_are_cheap() {
    let (origin, _shop) = serve();
    let mut m = Mcp::start(&origin, false);
    m.call("browser_open", json!({"url": format!("{origin}/")}));
    let time = |m: &mut Mcp, expect: Value| {
        let t = std::time::Instant::now();
        for _ in 0..50 {
            m.call("browser_hover", json!({"ref": "e1", "expect": expect}));
        }
        t.elapsed().as_secs_f64() * 1000.0 / 50.0
    };
    let plain = time(&mut m, json!([]));
    let checked = time(
        &mut m,
        json!(["url /", "see \"Shop\"", "see button \"Place order\""]),
    );
    println!("hover {plain:.2} ms, with three checks {checked:.2} ms");
    assert!(
        checked - plain < 2.0,
        "three checks add {:.2} ms",
        checked - plain
    );
}

#[test]
fn broker_receipts_preserve_lost_responses() {
    let (origin, shop) = serve();
    let mut m = Mcp::start(&origin, true);
    let open = || json!({"url": format!("{origin}/")});
    m.call("browser_open", open());
    let click = |m: &mut Mcp| m.call("browser_click", json!({"ref":"button \"Place order\""}));
    let stale = m.call("browser_click", json!({"ref":"e999"}));
    assert_eq!(
        stale["structuredContent"]["receipt"]["interaction"],
        "skipped"
    );
    let r = m.call(
        "browser_click",
        json!({"ref":"button \"Place order\"","expect":["url /done"]}),
    );
    let receipt = &r["structuredContent"]["receipt"];
    assert_eq!(receipt["dispatch"], "responded");
    assert_eq!(receipt["verification"], "verified");
    let id = receipt["id"].clone();
    assert!(id.is_string());
    let get = |m: &mut Mcp| m.call("browser_receipt", json!({"id":id}));
    let detail = get(&mut m);
    assert_eq!(
        detail["structuredContent"]["receipt"]["requests"][0]["decision"],
        "allowed"
    );
    assert!(!detail.to_string().contains("abcdef123456"));
    let told = detail["content"][0]["text"].as_str().unwrap_or_default();
    assert!(
        told.contains("allowed") && told.contains("responded"),
        "{told}"
    );
    assert_eq!(orders(&shop), 1);
    let mut foreign = Mcp::start(&origin, true);
    let absent = get(&mut foreign);
    assert_eq!(absent["structuredContent"]["error"]["kind"], "unavailable");
    m.call("browser_open", open());
    shop.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .disconnect = true;
    let r = click(&mut m);
    let receipt = &r["structuredContent"]["receipt"];
    assert_eq!(receipt["dispatch"], "unknown", "{r}");
    assert_eq!(receipt["verification"], "unknown");
    assert_eq!(receipt["advice"], "inspect");
    // The text names the receipt: a model may see nothing else.
    let named = format!("Receipt {}.", receipt["id"].as_str().unwrap_or("?"));
    let told = r["content"][0]["text"].as_str().unwrap_or_default();
    assert!(told.contains(&named), "{told}");
    assert_eq!(orders(&shop), 2);
    for _ in 0..64 {
        m.call("browser_click", json!({"ref":"e999"}));
    }
    assert_eq!(
        get(&mut m)["structuredContent"]["error"],
        absent["structuredContent"]["error"]
    );
    assert_eq!(orders(&shop), 2);
}

#[test]
fn one_hundred_approved_orders_no_substitutions() {
    use pageon_env::{Env, Live, NetError, Request};
    let (origin, shop) = serve();
    let approve = std::cell::Cell::new(true);
    let policy = pageon::Policy::new(Live::default())
        .hold_writes()
        .approver(move |_| approve.replace(!approve.get()));
    let mut request = Request::get(format!("{origin}/orders/count"));
    request.loopback_only = true;
    request.method = "POST".into();
    for i in 0..100 {
        request.body = format!("item-{i:03}").into_bytes();
        assert_eq!(policy.fetch(&request).expect("approved").status, 302);
        request.body = b"replaced".to_vec();
        assert!(matches!(policy.fetch(&request), Err(NetError::Blocked(_))));
    }
    let shop = shop
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert_eq!(shop.orders, 100);
    assert_eq!(shop.bodies.len(), 100);
    for (i, body) in shop.bodies.iter().enumerate() {
        assert_eq!(body, &format!("item-{i:03}").into_bytes());
    }
}

#[test]
fn interrupted_drag_receipt_requires_inspection() {
    let (origin, _) = serve();
    let mut m = Mcp::start(&origin, true);
    let home = m.call("browser_open", json!({"url": format!("{origin}/board")}));
    assert!(text(&home).contains("button e1 \"Start\""), "{home}");
    assert!(text(&home).contains("button e2 \"Finish\""), "{home}");
    let result = m.call("browser_drag", json!({"ref":"e1", "to":"e2"}));
    let fields = &result["structuredContent"];
    assert_eq!(fields["error"]["kind"], "interrupted_drag", "{result}");
    assert_eq!(fields["receipt"]["interaction"], "partial", "{result}");
    assert_eq!(fields["receipt"]["advice"], "inspect", "{result}");
}
