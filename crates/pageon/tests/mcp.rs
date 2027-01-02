//! `pageon mcp`: protocol transcripts against the real binary, over a recording.

mod common;

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use common::*;
use serde_json::{Value, json};

/// A running `pageon mcp`.
struct Server {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    next: i64,
}

impl Server {
    fn start(rec: &std::path::Path, extra: &[&str], env: &[(&str, &str)]) -> Self {
        let rec = rec.to_string_lossy();
        Self::launch(&[&["--replay", &rec], extra].concat(), env)
    }

    fn launch(args: &[&str], env: &[(&str, &str)]) -> Self {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_pageon"));
        cmd.args(["mcp", "--structured"])
            .args(args)
            .envs(env.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        let mut child = cmd.spawn().unwrap_or_else(|e| panic!("{e}"));
        let input = child.stdin.take().unwrap_or_else(|| panic!("stdin"));
        let output = BufReader::new(child.stdout.take().unwrap_or_else(|| panic!("stdout")));
        Self {
            child,
            input,
            output,
            next: 1,
        }
    }

    fn send(&mut self, msg: &Value) {
        let mut line = serde_json::to_vec(msg).unwrap_or_default();
        line.push(b'\n');
        self.input
            .write_all(&line)
            .unwrap_or_else(|e| panic!("{e}"));
        self.input.flush().unwrap_or_else(|e| panic!("{e}"));
    }

    fn recv(&mut self) -> Value {
        let mut line = String::new();
        self.output
            .read_line(&mut line)
            .unwrap_or_else(|e| panic!("{e}"));
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line:?}"))
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next;
        self.next += 1;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        let r = self.recv();
        assert_eq!(r["id"], id, "{r}");
        r
    }

    fn init(&mut self, version: &str) -> Value {
        let r = self.request(
            "initialize",
            json!({"protocolVersion": version, "capabilities": {}, "clientInfo": {"name": "test", "version": "0"}}),
        );
        self.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        r
    }

    fn call(&mut self, tool: &str, args: Value) -> Value {
        let r = self.request("tools/call", json!({"name": tool, "arguments": args}));
        r["result"].clone()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn text(result: &Value) -> String {
    result["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn shop() -> std::path::PathBuf {
    file(
        "mcp-shop",
        &site(vec![
            html(
                "https://shop.test/",
                "<h1>Shop</h1><a href=/login>Sign in</a><button disabled>Buy</button>\
                 <select aria-label=Size><option>S<option>M</select>",
            ),
            html(
                "https://shop.test/login",
                "<form method=post action=/session><input name=user aria-label=User>\
                 <input name=pw type=password aria-label=Password><button>Sign in</button></form>",
            ),
            ex(
                "POST",
                "https://shop.test/session",
                200,
                &[("content-type", "text/html")],
                "<h1>Welcome</h1><p>hello ada</p>",
            ),
            // `back` loads the login page again.
            html("https://shop.test/login", "<h1>Login again</h1>"),
        ]),
    )
}

/// The kind of a tool's error.
fn kind(result: &Value) -> &str {
    let kind = result["structuredContent"]["error"]["kind"].as_str();
    kind.unwrap_or_default()
}

#[test]
fn handshake_and_tools() {
    let rec = shop();
    for (asked, answered) in [
        ("2025-11-25", "2025-11-25"),
        ("2025-06-18", "2025-06-18"),
        ("2025-03-26", "2025-03-26"),
        ("2024-11-05", "2024-11-05"),
        ("1999-01-01", "2025-11-25"),
    ] {
        let mut s = Server::start(&rec, &[], &[]);
        let r = s.init(asked);
        assert_eq!(r["result"]["protocolVersion"], answered);
        assert_eq!(r["result"]["serverInfo"]["name"], "pageon");
        assert!(r["result"]["capabilities"]["tools"].is_object());
    }
    let mut s = Server::start(&rec, &["--tools", "all"], &[]);
    s.init("2025-06-18");
    assert_eq!(s.request("ping", json!({}))["result"], json!({}));
    let tools = s.request("tools/list", json!({}))["result"]["tools"].clone();
    // Bound discovery cost without dropping capabilities. This measures compact JSON.
    let bytes = tools.to_string().len();
    assert!(
        bytes <= 16_384,
        "tools/list grew to {bytes} bytes (browser_crawl: 093, 094)"
    );
    let names: Vec<&str> = tools
        .as_array()
        .map(|t| t.iter().filter_map(|x| x["name"].as_str()).collect())
        .unwrap_or_default();
    assert_eq!(
        names,
        [
            "browser_open",
            "browser_observe",
            "browser_find",
            "browser_act",
            "browser_click",
            "browser_type",
            "browser_upload",
            "browser_press",
            "browser_select",
            "browser_paste",
            "browser_hover",
            "browser_drag",
            "browser_scroll",
            "browser_wait",
            "browser_back",
            "browser_forward",
            "browser_receipt",
            "browser_tabs",
            "browser_screenshot",
            "browser_reset",
            "browser_lookahead",
            "browser_call_tool",
            "browser_workflow_run",
            "browser_workflow_save",
            "browser_takeover",
            "browser_view",
            "browser_crawl"
        ]
    );
    // Hints at MCP's defaults are left out (readOnly false, destructive true, idempotent
    // false, openWorld true).
    let hint = |t: &Value, k: &str| {
        t["annotations"][k]
            .as_bool()
            .unwrap_or(matches!(k, "destructiveHint" | "openWorldHint"))
    };
    for t in tools.as_array().into_iter().flatten() {
        assert_eq!(t["inputSchema"]["type"], "object", "{t}");
        for (k, v) in t["annotations"].as_object().into_iter().flatten() {
            let default = matches!(k.as_str(), "destructiveHint" | "openWorldHint");
            assert_ne!(v.as_bool(), Some(default), "{k} at its default: {t}");
        }
        if matches!(
            t["name"].as_str(),
            Some(
                "browser_scroll"
                    | "browser_hover"
                    | "browser_back"
                    | "browser_forward"
                    | "browser_workflow_save"
            )
        ) {
            assert!(!hint(t, "readOnlyHint"), "{t}");
            assert!(!hint(t, "destructiveHint"), "{t}");
        }
        match t["name"].as_str() {
            Some("browser_workflow_run" | "browser_takeover") => {
                assert!(hint(t, "destructiveHint"), "{t}");
                assert!(!hint(t, "readOnlyHint"), "{t}");
            }
            Some("browser_lookahead" | "browser_hover") => {
                assert!(hint(t, "openWorldHint"), "{t}")
            }
            Some("browser_reset") => assert!(!hint(t, "idempotentHint"), "{t}"),
            _ => {}
        }
        if let Some(desc) = t["inputSchema"]["properties"]["expect"]["description"].as_str() {
            assert!(desc.len() < 100);
        }
    }
    // JSON-RPC errors; notifications get no answer; the server keeps going.
    s.send(&json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {}}));
    s.input
        .write_all(b"{not json\n")
        .unwrap_or_else(|e| panic!("{e}"));
    let r = s.recv();
    assert_eq!(r["error"]["code"], -32700, "{r}");
    assert_eq!(
        s.request("resources/list", json!({}))["error"]["code"],
        -32601
    );
    assert_eq!(
        s.request(
            "tools/call",
            json!({"name": "browser_fly", "arguments": {}})
        )["error"]["code"],
        -32602
    );
    assert_eq!(
        s.request(
            "tools/call",
            json!({"name": "browser_click", "arguments": {}})
        )["result"]["structuredContent"]["error"]["message"],
        "browser_click: missing argument \"ref\"; it takes dialog, expect, how, ref"
    );
    let r = s.call("browser_click", json!({"ref": "e1"}));
    assert_eq!(r["isError"], true);
    assert_eq!(r["structuredContent"]["error"]["kind"], "no_page");
}

#[test]
fn tool_sets_list_and_serve_only_their_tools() {
    let rec = shop();
    let list = |set: &str| {
        let mut s = Server::start(&rec, &["--tools", set], &[]);
        let init = s.init("2025-11-25");
        let tools = s.request("tools/list", json!({}))["result"]["tools"].clone();
        let names: Vec<String> = tools
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|t| t["name"].as_str().map(str::to_string))
            .collect();
        let instructions = init["result"]["instructions"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        (
            names,
            pageon_agent::count_tokens(&tools.to_string()),
            instructions,
        )
    };
    let (all, all_tokens, _) = list("all");
    let (core, core_tokens, core_text) = list("core");
    let (read, read_tokens, read_text) = list("read");
    assert_eq!(all.len(), 27);
    assert_eq!(core.len(), 23, "{core:?}");
    // Paid on every connection: a longer description is paid by shortening another.
    assert!(core_tokens <= 2_625, "core: {core_tokens} tokens");
    assert!(
        read_tokens * 100 <= all_tokens * 40,
        "read: {read_tokens} of {all_tokens}"
    );
    for t in [
        "browser_open",
        "browser_observe",
        "browser_find",
        "browser_click",
        "browser_type",
        "browser_call_tool",
        "browser_takeover",
    ] {
        assert!(core.iter().any(|n| n == t), "{t} in core: {core:?}");
    }
    assert!(!core.iter().any(|n| n == "browser_crawl"
        || n == "browser_lookahead"
        || n.starts_with("browser_workflow")));
    assert_eq!(
        read,
        [
            "browser_open",
            "browser_observe",
            "browser_find",
            "browser_tabs",
            "browser_screenshot",
            "browser_view"
        ]
    );
    // The instructions mention only listed tools.
    assert!(core_text.contains("browser_reset") && !core_text.contains("browser_workflow"));
    assert!(!read_text.contains("browser_click"), "{read_text}");
    // Comma lists add groups and single tools.
    let (some, _, _) = list("read,crawl,browser_click");
    assert_eq!(some.len(), 8, "{some:?}");
    let (ahead, _, text_of) = list("core,lookahead");
    assert_eq!(ahead.len(), 24, "{ahead:?}");
    assert!(text_of.contains("browser_lookahead"));
    assert!(!core_text.contains("browser_lookahead"));
    // An unlisted call is refused before it runs: no event on the page, no request.
    let mut s = Server::start(&rec, &["--tools", "read"], &[]);
    s.init("2025-11-25");
    let page = text(&s.call("browser_open", json!({"url": "https://shop.test/"})));
    let r = s.request(
        "tools/call",
        json!({"name": "browser_click", "arguments": {"ref": find(&page, "link", "Sign in")}}),
    );
    let m = r["error"]["message"].as_str().unwrap_or_default();
    assert_eq!(r["error"]["code"], -32602, "{r}");
    assert!(m.contains("--tools core,act"), "{m}");
    let after = text(&s.call("browser_observe", json!({"full": true})));
    assert!(
        after.contains("Shop") && !after.contains("Password"),
        "{after}"
    );
    let reqs = text(&s.call("browser_view", json!({"kind": "requests"})));
    assert!(!reqs.contains("/login"), "{reqs}");
}

#[test]
fn browsing_through_mcp() {
    let rec = shop();
    for sandbox in [true, false] {
        let extra: &[&str] = if sandbox { &[] } else { &["--no-sandbox"] };
        let mut s = Server::start(
            &rec,
            &[
                extra,
                &["--secret", "pw@https://login.test,https://shop.test"],
            ]
            .concat(),
            &[("PAGEON_SECRET_PW", "very-secret-pw")],
        );
        s.init("2025-06-18");
        let mut seen = Vec::new();
        let r = s.call("browser_open", json!({"url": "https://shop.test/"}));
        let t = text(&r);
        assert!(t.starts_with("ok open https://shop.test/"), "{t}");
        assert!(t.contains("link e1 \"Sign in\""), "{t}");
        assert_eq!(
            r["structuredContent"]["outcome"]["navigated"],
            "https://shop.test/"
        );
        seen.push(r.to_string());
        // A tool error with guidance.
        let r = s.call("browser_click", json!({"ref": find(&t, "button", "Buy")}));
        assert_eq!(r["isError"], true, "{r}");
        assert_eq!(r["structuredContent"]["error"]["kind"], "not_actionable");
        assert!(text(&r).contains("wait until it is enabled"), "{r}");
        let r = s.call(
            "browser_select",
            json!({"ref": find(&t, "combobox", "Size"), "values": ["M"]}),
        );
        assert!(text(&r).contains("ok select e3 \"M\""), "{r}");
        assert!(text(&r).contains("=\"M\""), "{r}");
        let r = s.call("browser_view", json!({"kind": "text"}));
        assert!(text(&r).contains("Shop"), "{r}");
        let r = s.call("browser_click", json!({"ref": "e1"}));
        let t = text(&r);
        assert!(
            t.contains("navigated to \"https://shop.test/login\""),
            "{t}"
        );
        assert_eq!(
            r["structuredContent"]["outcome"]["navigated"],
            "https://shop.test/login"
        );
        let r = s.call("browser_observe", json!({"full": true}));
        let t = text(&r);
        let user = find(&t, "textbox", "User");
        let pw = find(&t, "textbox", "Password");
        let r = s.call("browser_hover", json!({"ref": user}));
        assert!(text(&r).contains("ok hover"), "{r}");
        s.call("browser_type", json!({"ref": user, "text": "ada"}));
        let r = s.call(
            "browser_type",
            json!({"ref": pw, "text": "secret://pw", "submit": true}),
        );
        let t = text(&r);
        assert!(
            t.contains("navigated to \"https://shop.test/session\""),
            "{t}"
        );
        assert!(t.contains("\"Welcome\""), "{t}");
        seen.push(r.to_string());
        let r = s.call("browser_back", json!({}));
        assert!(
            text(&r).contains("navigated to \"https://shop.test/login\""),
            "{r}"
        );
        let r = s.call("browser_press", json!({"key": "Tab"}));
        assert!(text(&r).contains("ok press Tab"), "{r}");
        // Forward re-submits the POST, which this recording has once: a typed navigation error.
        let r = s.call("browser_forward", json!({}));
        assert!(
            r["isError"] == true || text(&r).contains("ok forward"),
            "{r}"
        );
        let r = s.call("browser_wait", json!({"ms": 100}));
        assert!(text(&r).contains("ok wait 100"), "{r}");
        seen.push(
            s.call("browser_view", json!({"kind": "requests"}))
                .to_string(),
        );
        for x in &seen {
            assert!(
                !x.contains("very-secret-pw"),
                "secret leaked (sandbox {sandbox}): {x}"
            );
        }
    }
}

/// Whoever writes a password itself, or guesses a handle, reads the one that works here.
#[test]
fn a_refused_password_names_the_handle_of_the_site() {
    let rec = file(
        "mcp-handles",
        &site(vec![
            html(
                "https://one.test/",
                "<input type=password aria-label=Password>",
            ),
            html(
                "https://one.test/",
                "<input type=password aria-label=Password>",
            ),
            html(
                "https://two.test/",
                "<input type=password aria-label=Password>",
            ),
            html(
                "https://none.test/",
                "<input type=password aria-label=Password>",
            ),
        ]),
    );
    for extra in [&[][..], &["--no-sandbox"][..]] {
        let mut args = vec![
            "--secret",
            "site@https://one.test,https://two.test",
            "--secret",
            "spare@https://two.test",
        ];
        args.extend_from_slice(extra);
        let env = [
            ("PAGEON_SECRET_SITE", "value-of-site"),
            ("PAGEON_SECRET_SPARE", "value-of-spare"),
        ];
        let mut s = Server::start(&rec, &args, &env);
        s.init("2025-06-18");
        let mut refused = |url: &str, typed: &str| {
            let page = text(&s.call("browser_open", json!({"url": url})));
            let field = find(&page, "textbox", "Password");
            let mut told = Vec::new();
            for _ in 0..2 {
                let r = s.call("browser_type", json!({"ref": field, "text": typed}));
                assert_eq!(r["isError"], true, "{r}");
                assert!(!r.to_string().contains("value-of"), "{r}");
                let guidance = r["structuredContent"]["error"]["guidance"].clone();
                let guidance = guidance.as_str().unwrap_or_default().to_string();
                assert!(text(&r).contains(&guidance), "{r}");
                told.push((text(&r), guidance));
            }
            assert_eq!(told[0], told[1], "said each time");
            told.remove(0)
        };
        for typed in ["hunter2", "secret://password"] {
            let (text, guidance) = refused("https://one.test/", typed);
            assert!(guidance.contains("secret://site"), "{guidance}");
            assert!(!text.contains("spare"), "of another site: {text}");
            assert!(!text.contains("NAME"), "{text}");
        }
        let (_, both) = refused("https://two.test/", "hunter2");
        assert!(both.contains("secret://site, secret://spare"), "{both}");
        // Nothing is said of the secrets of other sites.
        let (text, _) = refused("https://none.test/", "secret://password");
        assert!(text.contains("--secret NAME@ORIGIN"), "{text}");
        assert!(!text.contains("secret://site"), "{text}");
    }
}

/// An address opened in a tab is a step of its history, as in the address bar of a browser.
#[test]
fn back_returns_to_the_page_opened_before() {
    let page = |n: &str| {
        html(
            &format!("https://shop.test/{n}"),
            &format!("<h1>Page {n}</h1><a href=/x>x</a>"),
        )
    };
    let rec = file(
        "mcp-opened-before",
        &site(vec![page("a"), page("b"), page("a"), page("b")]),
    );
    for extra in [&[][..], &["--no-sandbox"][..]] {
        let mut s = Server::start(&rec, extra, &[]);
        s.init("2025-06-18");
        let open = |n: &str| json!({"url": format!("https://shop.test/{n}")});
        s.call("browser_open", open("a"));
        let b = text(&s.call("browser_open", open("b")));
        assert!(b.starts_with("ok open https://shop.test/b"), "{b}");
        assert!(b.contains("@page") && b.contains("Page b"), "{b}");
        // An address that does not load leaves the page and its history.
        let lost = s.call("browser_open", open("lost"));
        assert_eq!(kind(&lost), "navigation", "{lost}");
        assert!(text(&lost).contains("The page is unchanged"), "{lost}");
        let back = text(&s.call("browser_back", json!({})));
        assert!(back.contains("Page a"), "{back}");
        let forward = text(&s.call("browser_forward", json!({})));
        assert!(forward.contains("Page b"), "{forward}");
    }
}

/// A shop whose server needs `takes` to finish an order; its page asks each `every` ms.
/// Returns the address and how often it was asked.
#[allow(clippy::disallowed_methods)] // a server in real time
fn slow_shop(
    takes: std::time::Duration,
    every: u32,
) -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap_or_else(|e| panic!("{e}"));
    let port = l.local_addr().map_or(0, |a| a.port());
    let asked = std::sync::Arc::new(AtomicUsize::new(0));
    let count = asked.clone();
    std::thread::spawn(move || {
        let mut ordered = None;
        for stream in l.incoming() {
            let Ok(mut c) = stream else { continue };
            let mut head = String::new();
            let mut lines = BufReader::new(&mut c);
            let mut line = String::new();
            while lines.read_line(&mut line).is_ok_and(|n| n > 2) {
                head.push_str(&std::mem::take(&mut line));
            }
            let body = if head.starts_with("POST /order") {
                ordered = Some(std::time::Instant::now());
                "ok".to_string()
            } else if head.starts_with("GET /state") {
                count.fetch_add(1, Ordering::Relaxed);
                let done = ordered.is_some_and(|t| t.elapsed() >= takes);
                (if done { "Paid" } else { "Pending" }).to_string()
            } else if head.starts_with("GET /timer") {
                "<p id=s>Wait</p><script>setTimeout(() => s.textContent = 'Ready', 20000)</script>"
                    .to_string()
            } else {
                format!(
                    "<p id=s>New</p><button onclick=\"fetch('/order', {{method: 'POST'}}).then(ask)\">Pay</button>
                    <script>async function ask() {{
                        s.textContent = await (await fetch('/state')).text();
                        if (s.textContent != 'Paid') setTimeout(ask, {every});
                    }}</script>"
                )
            };
            let _ = write!(
                c,
                "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (format!("http://127.0.0.1:{port}"), asked)
}

/// The page asks its server each second; the server needs two. The page's clock must not run
/// ahead of it, and a replay takes no time.
#[test]
#[allow(clippy::disallowed_methods)] // real time is what it is about
fn a_wait_gives_the_server_time() {
    use std::sync::atomic::Ordering;
    let secs = std::time::Duration::from_secs;
    for sandbox in [&[][..], &["--no-sandbox"][..]] {
        let (url, asked) = slow_shop(secs(2), 1000);
        let rec = std::env::temp_dir().join(format!("pageon-wait-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&rec);
        let rec_arg = rec.to_string_lossy();
        let writes = format!("--allow-writes={url}");
        let live = [
            "--private-network",
            "loopback",
            &writes,
            "--record",
            &rec_arg,
        ];
        let mut s = Server::launch(
            &[&live, &["--tools", "core,workflow"][..], sandbox].concat(),
            &[],
        );
        s.init("2025-06-18");
        s.call("browser_open", json!({"url": url}));
        s.call("browser_click", json!({"ref": "button \"Pay\""}));
        let began = std::time::Instant::now();
        let r = s.call(
            "browser_wait",
            json!({"ms": 20000, "expect": ["see \"Paid\""]}),
        );
        let took = began.elapsed();
        let t = text(&r);
        assert!(t.starts_with("✓ see \"Paid\""), "{t}");
        assert!(took < secs(8), "{took:?}");
        assert!(asked.load(Ordering::Relaxed) <= 6, "{asked:?} times");
        // The steps of the wait are one line.
        let before = t.lines().take_while(|l| !l.starts_with('@')).count();
        assert!(before <= 3, "{t}");
        assert!(t.contains("\nok wait "), "{t}");
        // A saved workflow has the wait as one step, with time to spare.
        let wf = &s.call("browser_workflow_save", json!({}))["structuredContent"]["workflow"];
        let steps = wf["steps"].as_array().cloned().unwrap_or_default();
        assert_eq!(steps.len(), 2, "{wf}");
        assert!(steps[1].to_string().contains("30000"), "{wf}");
        assert!(steps[1].to_string().contains("Paid"), "{wf}");
        // Only a timer: the page's clock runs ahead, as it always did.
        s.call("browser_open", json!({"url": format!("{url}/timer")}));
        let began = std::time::Instant::now();
        let r = s.call(
            "browser_wait",
            json!({"ms": 30000, "expect": ["see \"Ready\""]}),
        );
        assert!(text(&r).starts_with("✓"), "{r}");
        assert!(began.elapsed() < secs(5), "{:?}", began.elapsed());
        // Nothing is left to do: it says so at once.
        let r = s.call(
            "browser_wait",
            json!({"ms": 30000, "expect": ["see \"Sold\""]}),
        );
        assert!(
            text(&r).contains("no timer left") && text(&r).contains("browser_open"),
            "{r}"
        );
        assert!(began.elapsed() < secs(5), "{:?}", began.elapsed());
        drop(s);
        let _ = std::fs::remove_file(&rec);
    }
}

/// A page that asks without end holds the agent no longer than it said; the replay of that wait
/// takes no real time.
#[test]
#[allow(clippy::disallowed_methods)] // real time is what it is about
fn a_wait_ends_when_the_agent_said() {
    let secs = std::time::Duration::from_secs_f64;
    let (url, _) = slow_shop(secs(1000.0), 200);
    let rec = std::env::temp_dir().join(format!("pageon-endless-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&rec);
    let rec_arg = rec.to_string_lossy();
    let writes = format!("--allow-writes={url}");
    let live = ["--private-network", "loopback", &writes];
    let run = |args: &[&str]| {
        let mut s = Server::launch(args, &[]);
        s.init("2025-06-18");
        s.call("browser_open", json!({"url": url}));
        s.call("browser_click", json!({"ref": "button \"Pay\""}));
        let began = std::time::Instant::now();
        let r = s.call(
            "browser_wait",
            json!({"ms": 4000, "expect": ["see \"Paid\""]}),
        );
        let took = began.elapsed();
        // The recording is complete once the session has ended.
        drop(std::mem::replace(&mut s.input, spare_input()));
        let _ = s.child.wait();
        (text(&r), took)
    };
    let (seen, took) = run(&[&live[..], &["--record", &rec_arg]].concat());
    assert!(seen.starts_with("✗ see \"Paid\""), "{seen}");
    assert!(took >= secs(3.0) && took < secs(12.0), "{took:?}");
    let (again, took) = run(&[&live[..], &["--replay", &rec_arg]].concat());
    assert_eq!(again, seen);
    assert!(took < secs(2.5), "{took:?}");
    let _ = std::fs::remove_file(&rec);
}

/// A file is read in one step: after a click, by its address and by its name. A web page that
/// a site sends as a file is not shown unasked, and never runs.
#[test]
fn a_file_is_one_step_away() {
    let file_at = |url: &str, name: &str, kind: &str, body: &str| {
        let disposition = format!("attachment; filename={name}");
        let headers = [
            ("content-type", kind),
            ("content-disposition", disposition.as_str()),
        ];
        ex("GET", url, 200, &headers, body)
    };
    let csv = |body: &str| file_at("https://shop.test/list", "prices.csv", "text/csv", body);
    let start = "<h1>Files</h1><a href=/list>Prices</a> <a href=/page>Page</a>";
    let evil = "<h1>Report</h1><script>document.title = 'ran ' + location.origin</script>";
    let rec = file(
        "mcp-one-step",
        &site(vec![
            html("https://shop.test/", start),
            csv("thing,price\nclock,51.51\n"),
            csv("thing,price\nclock,60.00\n"),
            csv("thing,price\nclock,70.00\n"),
            file_at("https://shop.test/page", "report.html", "text/html", evil),
        ]),
    );
    for extra in [&[][..], &["--no-sandbox"][..]] {
        let mut s = Server::start(&rec, extra, &[]);
        s.init("2025-06-18");
        let open = |s: &mut Server, url: &str| s.call("browser_open", json!({"url": url}));
        open(&mut s, "https://shop.test/");
        let back = |s: &mut Server| {
            s.call("browser_tabs", json!({"action": "select", "tab": "t1"}));
        };
        let click =
            |s: &mut Server| text(&s.call("browser_click", json!({"ref": "link \"Prices\""})));
        let t = click(&mut s);
        let hint = "read the file with browser_open {\"url\": \"download:1\"}";
        assert!(t.contains(hint), "{t}");
        // The last file of that name.
        click(&mut s);
        let t = text(&open(&mut s, "download:prices.csv"));
        assert!(t.contains("columns \"thing\" | \"price\""), "{t}");
        assert!(t.contains("row \"clock\" | \"60.00\""), "{t}");
        assert!(!t.contains("read the file"), "{t}");
        let e = open(&mut s, "download:other.csv");
        assert_eq!(kind(&e), "no_download", "{e}");
        assert!(
            text(&e).starts_with("error: there is no download:other.csv: this tab has download:1, download:2\nread the file with"),
            "{e}"
        );
        // By its address.
        back(&mut s);
        let t = text(&open(&mut s, "https://shop.test/list"));
        assert!(t.starts_with("ok open https://shop.test/list"), "{t}");
        assert!(t.contains("row \"clock\" | \"70.00\""), "{t}");
        assert!(t.contains("the page before stays open"), "{t}");
        back(&mut s);
        let t = text(&open(&mut s, "https://shop.test/page"));
        assert!(
            t.contains("\"report.html\"") && !t.contains("Report\""),
            "{t}"
        );
        assert!(!t.contains("read the file"), "{t}");
        let t = text(&open(&mut s, "download:report.html"));
        assert!(t.contains("# \"Report\"") && !t.contains("ran"), "{t}");
        let e = text(&open(&mut s, "secret://vault/shop"));
        assert!(e.contains("a handle is no address"), "{e}");
    }
}

/// What the operator set holds for an address opened later, too.
#[test]
fn a_later_address_follows_the_same_rules() {
    let rec = file(
        "mcp-later-rules",
        &site(vec![
            html("https://shop.test/", "<h1>Shop</h1>"),
            html("https://other.test/", "<h1>Other</h1>"),
        ]),
    );
    for extra in [&[][..], &["--no-sandbox"][..]] {
        let args = [&["--origin", "https://shop.test"], extra].concat();
        let mut s = Server::start(&rec, &args, &[]);
        s.init("2025-06-18");
        s.call("browser_open", json!({"url": "https://shop.test/"}));
        for url in [
            "https://other.test/",
            "http://127.0.0.1:9/",
            "file:///etc/hosts",
            "javascript:document.title='x'",
        ] {
            let r = s.call("browser_open", json!({"url": url}));
            assert_eq!(r["isError"], true, "{url}: {r}");
            assert!(text(&r).contains("The page is unchanged"), "{url}: {r}");
        }
        let view = text(&s.call("browser_observe", json!({"full": true})));
        assert!(view.contains("Shop") && !view.contains("Other"), "{view}");
    }
}

#[test]
fn miniwob_through_mcp() {
    let Some(rec) = miniwob_log() else {
        println!("skipped: run `uv run pageon-bench setup` in bench/ to fetch MiniWoB++");
        return;
    };
    let path = file("mcp-miniwob", &rec);
    for task in ["click-button", "enter-text", "login-user"] {
        let mut s = Server::start(
            &path,
            &["--secret", "fixture@http://miniwob.test"],
            &[("PAGEON_SECRET_FIXTURE", &miniwob_password(&rec, task))],
        );
        s.init("2025-06-18");
        let r = s.call(
            "browser_open",
            json!({"url": format!("{MINIWOB_ORIGIN}miniwob/{task}.html")}),
        );
        let obs = text(&r);
        let q = obs
            .lines()
            .find_map(|l| {
                l.trim_start()
                    .strip_prefix("text ")
                    .map(|t| quoted(t).concat())
            })
            .unwrap_or_default();
        let args: Vec<String> = q
            .split('"')
            .skip(1)
            .step_by(2)
            .map(|s| s.trim().to_string())
            .collect();
        match task {
            "click-button" => {
                s.call(
                    "browser_click",
                    json!({"ref": find(&obs, "button", &args[0])}),
                );
            }
            "enter-text" => {
                s.call(
                    "browser_type",
                    json!({"ref": refs(&obs, "textbox")[0].0, "text": args[0]}),
                );
                s.call(
                    "browser_click",
                    json!({"ref": find(&obs, "button", "Submit")}),
                );
            }
            _ => {
                let f = refs(&obs, "textbox");
                s.call("browser_type", json!({"ref": f[0].0, "text": args[0]}));
                s.call(
                    "browser_type",
                    json!({"ref": f[1].0, "text": "secret://fixture"}),
                );
                s.call(
                    "browser_click",
                    json!({"ref": find(&obs, "button", "Login")}),
                );
            }
        }
        let page = text(&s.call("browser_view", json!({"kind": "text"})));
        let reward = page
            .split("Last reward:")
            .nth(1)
            .and_then(|r| r.split_whitespace().next())
            .and_then(|r| r.parse::<f64>().ok())
            .unwrap_or(0.0);
        assert!(reward > 0.0, "{task}: no reward\n{page}");
    }
}

#[test]
#[ignore = "timing; run in release"]
#[allow(clippy::disallowed_methods)] // a timing harness measures wall time on purpose
fn round_trip_is_fast() {
    let Some(rec) = miniwob_log() else { return };
    let path = file("mcp-speed", &rec);
    let mut s = Server::start(&path, &[], &[]);
    s.init("2025-06-18");
    let obs = text(&s.call(
        "browser_open",
        json!({"url": format!("{MINIWOB_ORIGIN}miniwob/click-button.html")}),
    ));
    let r = refs(&obs, "textbox")[0].0.clone();
    let t = std::time::Instant::now();
    for _ in 0..10 {
        s.call("browser_click", json!({"ref": r}));
    }
    let ms = t.elapsed().as_secs_f64() * 100.0;
    println!("mcp click round trip: {ms:.1} ms");
    assert!(ms < 15.0, "a caged MCP round trip");
    // The same with a span per call (`--otlp`): what tracing adds.
    let (url, _spans) = collector();
    let mut o = Server::start(&path, &["--otlp", &url], &[]);
    o.init("2025-06-18");
    o.call(
        "browser_open",
        json!({"url": format!("{MINIWOB_ORIGIN}miniwob/click-button.html")}),
    );
    let t = std::time::Instant::now();
    for _ in 0..10 {
        o.call("browser_click", json!({"ref": r}));
    }
    let traced = t.elapsed().as_secs_f64() * 100.0;
    println!(
        "mcp click round trip with --otlp: {traced:.1} ms (+{:.3} ms)",
        traced - ms
    );
    assert!(traced - ms < 1.0, "--otlp adds to a tool call");
    // A caged screenshot with marks, through MCP (image tokens included).
    s.call("browser_screenshot", json!({"marks": true}));
    let t = std::time::Instant::now();
    for _ in 0..10 {
        s.call("browser_screenshot", json!({"marks": true}));
    }
    let ms = t.elapsed().as_secs_f64() * 100.0;
    println!("mcp screenshot (marks) round trip: {ms:.1} ms");
    assert!(ms <= 40.0, "a caged screenshot with marks");
}

/// `browser_screenshot` returns MCP image content, with marks and crops.
#[test]
fn screenshots_through_mcp() {
    use base64::Engine as _;
    let rec = file(
        "mcp-paint",
        &site(vec![
            html(
                "https://pics.test/",
                r#"<h1>Pics</h1><img src="/red.png" alt="Red"><button>Buy</button><input aria-label=Search>"#,
            ),
            bytes("https://pics.test/red.png", "image/png", &red_png()),
        ]),
    );
    for sandbox in [true, false] {
        let extra: &[&str] = if sandbox { &[] } else { &["--no-sandbox"] };
        let mut s = Server::start(&rec, extra, &[]);
        s.init("2025-06-18");
        let r = s.call("browser_screenshot", json!({}));
        assert_eq!(r["structuredContent"]["error"]["kind"], "no_page", "{r}");
        s.call("browser_open", json!({"url": "https://pics.test/"}));
        let r = s.call("browser_screenshot", json!({"marks": true}));
        assert_eq!(r["content"][0]["type"], "image", "{r}");
        assert_eq!(r["content"][0]["mimeType"], "image/png");
        let png = base64::engine::general_purpose::STANDARD
            .decode(r["content"][0]["data"].as_str().unwrap_or_default())
            .unwrap_or_default();
        assert!(png.starts_with(b"\x89PNG"), "a PNG");
        assert_eq!(r["structuredContent"]["width"], 1280);
        let legend = r["structuredContent"]["legend"]
            .as_str()
            .unwrap_or_default();
        assert!(legend.contains(r#"button e2 "Buy""#), "{legend}");
        // A mark is for what one can act on.
        assert!(!legend.contains("image"), "{legend}");
        let t = r["content"][1]["text"].as_str().unwrap_or_default();
        assert!(t.contains("1 images loaded"), "{t}");
        let r = s.call("browser_screenshot", json!({"ref": "e1", "format": "jpeg"}));
        assert_eq!(r["content"][0]["mimeType"], "image/jpeg", "{r}");
        assert_eq!(r["structuredContent"]["provenance"]["tier"], "first-party");
        // A small element: enlarged, its place said, the viewport beside it.
        assert_eq!(r["content"][1]["type"], "image", "{r}");
        let t = r["content"][2]["text"].as_str().unwrap_or_default();
        assert!(t.contains("to click its point x,y: "), "{t}");
        assert!(t.contains("second picture: the viewport, small"), "{t}");
        // Who states a scale gets that picture alone.
        let r = s.call(
            "browser_screenshot",
            json!({"region": [10, 20, 110, 70], "scale": 1}),
        );
        assert_eq!(r["content"].as_array().map(Vec::len), Some(2), "{r}");
        assert_eq!(
            r["structuredContent"]["area"],
            json!([10.0, 20.0, 100.0, 50.0])
        );
        assert_eq!(r["structuredContent"]["width"], 100);
        let r = s.call("browser_screenshot", json!({"region": [0, 9000, 10, 9010]}));
        assert_eq!(r["structuredContent"]["error"]["kind"], "empty_clip", "{r}");
        for bad in [
            json!({"region": [5, 5, 1, 9]}),
            json!({"region": [1, 2]}),
            json!({"region": [0, 0, 9, 9], "ref": "e1"}),
        ] {
            let r = s.call("browser_screenshot", bad);
            assert_eq!(
                r["structuredContent"]["error"]["kind"], "bad_arguments",
                "{r}"
            );
        }
        let r = s.call("browser_screenshot", json!({"ref": "e99"}));
        assert_eq!(
            r["structuredContent"]["error"]["kind"], "unknown_ref",
            "{r}"
        );
    }
}

fn red_png() -> Vec<u8> {
    let img = image::RgbaImage::from_pixel(40, 30, image::Rgba([255, 0, 0, 255]));
    let mut out = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap_or_default();
    out
}

/// Steps are numbered, and `browser_reset` goes back exactly, sending nothing again.
#[test]
fn reset_goes_back_without_sending_again() {
    let rec = file(
        "mcp-reset",
        &site(vec![
            html(
                "https://shop.test/login",
                r#"<form action=/session method=post><input name=user aria-label=User><button>Sign in</button></form>"#,
            ),
            ex(
                "POST",
                "https://shop.test/session",
                200,
                &[("content-type", "text/html")],
                "<h1>Welcome</h1>",
            ),
        ]),
    );
    for sandbox in [true, false] {
        let extra: &[&str] = if sandbox { &[] } else { &["--no-sandbox"] };
        let mut s = Server::start(&rec, extra, &[]);
        s.init("2025-06-18");
        let r = s.call("browser_reset", json!({}));
        assert_eq!(r["structuredContent"]["error"]["kind"], "no_page", "{r}");
        let r = s.call("browser_open", json!({"url": "https://shop.test/login"}));
        assert_eq!(r["structuredContent"]["step"], 0, "{r}");
        assert!(text(&r).ends_with("step 0"), "{}", text(&r));
        for _ in 0..100 {
            let read = s.call("browser_tabs", json!({"action":"usage"}));
            assert!(read["structuredContent"]["usage"].is_object());
            assert!(read["structuredContent"].get("step").is_none());
        }
        let user = find(&text(&r), "textbox", "User");
        let r = s.call("browser_type", json!({"ref": user, "text": "ada"}));
        assert_eq!(r["structuredContent"]["step"], 1);
        let full = text(&s.call("browser_observe", json!({"full": true})));
        let r = s.call(
            "browser_click",
            json!({"ref": find(&full, "button", "Sign in")}),
        );
        assert_eq!(r["structuredContent"]["step"], 2);
        assert!(text(&r).contains("Welcome"), "{r}");
        // Re-run up to the POST: served from the recording (the replayed site has a single
        // POST; sending it again would fail).
        let r = s.call("browser_reset", json!({"step": 2}));
        assert!(r["isError"].is_null(), "the POST was sent again: {r}");
        assert!(text(&r).contains("Welcome"), "{r}");
        // Undo the POST: back on the form with "ada" typed, same refs.
        let r = s.call("browser_reset", json!({}));
        let t = text(&r);
        assert!(
            t.starts_with(r#"ok reset to step 1 (type e1 "ada")"#),
            "{t}"
        );
        assert!(t.contains(r#"textbox e1 "User" ="ada""#), "{t}");
        let r = s.call("browser_reset", json!({"step": 0}));
        assert!(text(&r).contains("ok reset to step 0"), "{r}");
        let r = s.call("browser_reset", json!({"step": 9}));
        assert_eq!(r["structuredContent"]["error"]["kind"], "bad_step", "{r}");
        assert!(text(&r).contains("from 0 to 0"), "{r}");
    }
}

/// Answers that overtake each other, and a request the policy refuses: the page is the same
/// after a reset.
#[test]
fn a_reset_repeats_the_order_of_answers() {
    let late = |path: &str, ms| pageon_env::Exchange {
        ms: Some(ms),
        ..html(&format!("https://a.test/{path}"), path)
    };
    let rec = file(
        "mcp-order",
        &site(vec![
            html(
                "https://a.test/",
                "<p id=o></p><button onclick=go()>Go</button><script>
                 const get = (p, then) => fetch(p).then(r => r.text(), () => 'refused')
                     .then(t => { o.append(t + ' '); then?.() });
                 function go() {
                     get('/slow'); get('/quick', () => get('/after')); get('/slow2');
                     get('http://127.0.0.1:9/');
                 }</script>",
            ),
            late("slow", 60),
            late("quick", 20),
            late("after", 40),
            late("slow2", 50),
        ]),
    );
    let mut s = Server::start(&rec, &[], &[]);
    s.init("2025-06-18");
    let t = text(&s.call("browser_open", json!({"url": "https://a.test/"})));
    s.call("browser_click", json!({"ref": find(&t, "button", "Go")}));
    let before = text(&s.call("browser_observe", json!({"full": true})));
    assert!(
        before.contains("refused quick slow2 slow after"),
        "{before}"
    );
    let r = s.call("browser_reset", json!({"step": 1}));
    assert!(r["isError"].is_null(), "{r}");
    let after = text(&s.call("browser_observe", json!({"full": true})));
    assert!(after.contains("refused quick slow2 slow after"), "{after}");
}

/// A step that cannot be rebuilt (its staged file is gone) changes nothing: the page, its
/// storage and the recording are as before the call, and the session goes on.
#[test]
fn a_reset_that_fails_changes_nothing() {
    let rec = file(
        "mcp-keep",
        &site(vec![html(
            "https://a.test/",
            "<input type=file aria-label=File onchange=\"o.textContent = files[0].name\"><p id=o></p>
             <button onclick=\"localStorage.n = +(localStorage.n || 0) + 1; o.textContent = 'n' + localStorage.n\">Add</button>",
        )]),
    );
    let cv = std::env::temp_dir().join(format!("pageon-keep-{}.txt", std::process::id()));
    std::fs::write(&cv, "hello").unwrap();
    let staged = format!("cv@https://a.test={}", cv.display());
    let mut s = Server::start(&rec, &["--file", &staged], &[]);
    s.init("2025-06-18");
    let t = text(&s.call("browser_open", json!({"url": "https://a.test/"})));
    let add = find(&t, "button", "Add");
    let r = s.call(
        "browser_upload",
        json!({"ref": find(&t, "file", "File"), "files": ["cv"]}),
    );
    assert!(r["isError"].is_null(), "{r}");
    s.call("browser_click", json!({"ref": add}));
    let before = text(&s.call("browser_observe", json!({"full": true})));
    assert!(before.contains("n1"), "{before}");
    std::fs::remove_file(&cv).unwrap();
    for _ in 0..2 {
        let r = s.call("browser_reset", json!({"step": 2}));
        let t = text(&r);
        assert_eq!(r["structuredContent"]["error"]["kind"], "diverged", "{r}");
        assert!(t.contains("step 1") && t.contains("nothing changed"), "{t}");
        let after = text(&s.call("browser_observe", json!({"full": true})));
        // But for the number of the view.
        let page = |t: &str| t.split_once('\n').map(|(_, rest)| rest.to_string());
        assert_eq!(page(&after), page(&before));
    }
    let r = s.call("browser_click", json!({"ref": add}));
    assert_eq!(r["structuredContent"]["step"], 3, "{r}");
    assert!(text(&r).contains("n2"), "{r}");
    let r = s.call("browser_reset", json!({"step": 0}));
    assert!(r["isError"].is_null(), "{r}");
}

#[test]
fn refusals_reach_the_agent() {
    let rec = file(
        "mcp-refusal",
        &site(vec![
            html("https://shop.test/", "<a href=/cf>Deals</a>"),
            page(
                "https://shop.test/cf",
                403,
                &[("content-type", "text/html"), ("cf-mitigated", "challenge")],
                "<p>Checking your browser",
            ),
        ]),
    );
    let mut s = Server::start(&rec, &[], &[]);
    s.init("2025-06-18");
    let r = s.call("browser_open", json!({"url": "https://shop.test/"}));
    assert!(r["structuredContent"].get("refusal").is_none(), "{r}");
    let deals = find(&text(&r), "link", "Deals");
    let r = s.call("browser_click", json!({"ref": deals}));
    assert_eq!(
        r["structuredContent"]["refusal"]["kind"], "challenge",
        "{r}"
    );
    assert_eq!(
        r["structuredContent"]["refusal"]["vendor"], "cloudflare",
        "{r}"
    );
    assert!(
        text(&r).contains("refused: challenge by cloudflare"),
        "{}",
        text(&r)
    );
    assert!(text(&r).contains("browser_takeover"), "{}", text(&r));
}

#[test]
fn lookahead_shows_without_doing() {
    // Lookahead: a fork tries the actions; the page is unchanged; writes are held.
    let rec = file(
        "mcp-lookahead",
        &site(vec![
            html(
                "https://shop.test/",
                "<p id=n>0</p><button onclick=\"n.textContent = 'clicked'\">Try</button>\
                 <form method=post action=/orders><button>Pay now</button></form>",
            ),
            ex(
                "POST",
                "https://shop.test/orders",
                200,
                &[("content-type", "text/html")],
                "<h1>Paid</h1>",
            ),
        ]),
    );
    let mut s = Server::start(&rec, &["--tools", "core,lookahead"], &[]);
    s.init("2025-06-18");
    let r = s.call("browser_open", json!({"url": "https://shop.test/"}));
    let page = text(&r);
    let (tryit, pay) = (
        find(&page, "button", "Try"),
        find(&page, "button", "Pay now"),
    );
    let r = s.call(
        "browser_lookahead",
        json!({"actions": [format!("click {tryit}")]}),
    );
    assert!(
        text(&r).starts_with("lookahead (the page is unchanged; writes were held"),
        "{}",
        text(&r)
    );
    assert!(text(&r).contains("clicked"), "{}", text(&r));
    let r = s.call("browser_observe", json!({}));
    assert!(
        text(&r).contains("no change"),
        "the page moved: {}",
        text(&r)
    );
    let r = s.call(
        "browser_lookahead",
        json!({"actions": [format!("click {pay}")]}),
    );
    assert_eq!(r["structuredContent"]["pending"]["method"], "POST", "{r}");
    assert!(
        text(&r).contains("pending: POST https://shop.test/orders"),
        "{}",
        text(&r)
    );
    let r = s.call("browser_lookahead", json!({"actions": ["fly e1"]}));
    assert_eq!(
        r["structuredContent"]["error"]["kind"], "invalid_action",
        "{r}"
    );
    drop(s);
    let mut s = Server::start(&rec, &["--no-sandbox", "--tools", "all"], &[]);
    s.init("2025-06-18");
    s.call("browser_open", json!({"url": "https://shop.test/"}));
    let r = s.call("browser_lookahead", json!({"actions": ["press Enter"]}));
    assert_eq!(
        r["structuredContent"]["error"]["kind"], "unsupported",
        "{r}"
    );
    assert!(text(&r).contains("use a sandboxed session"), "{}", text(&r));
}

fn workflow_site(account: &str) -> std::path::PathBuf {
    // Twice over: a replay serves each response once, and the test runs twice.
    let pages = || {
        vec![
            html(
                "https://shop.test/login",
                "<form method=post action=/session><label>User <input name=user></label><button>Sign in</button></form>",
            ),
            ex(
                "POST",
                "https://shop.test/session",
                303,
                &[("location", "/account")],
                "",
            ),
            html("https://shop.test/account", account),
            html("https://shop.test/report", "<h1>Sales</h1>"),
            html("https://shop.test/archive", "<h1>Archive</h1>"),
        ]
    };
    let mut all = pages();
    all.extend(pages());
    file(&format!("mcp-workflow-{}", account.len()), &site(all))
}

#[test]
fn workflows_run_drift_and_are_repaired() {
    // Workflows: save a session, run it on a changed site, finish by hand, save the repair.
    let mut s = Server::start(
        &workflow_site("<a href=/report>Report</a>"),
        &["--tools", "core,workflow"],
        &[],
    );
    s.init("2025-06-18");
    let page = text(&s.call("browser_open", json!({"url": "https://shop.test/login"})));
    s.call(
        "browser_type",
        json!({"ref": find(&page, "textbox", "User"), "text": "ada"}),
    );
    s.call(
        "browser_click",
        json!({"ref": find(&page, "button", "Sign in")}),
    );
    let page = text(&s.call("browser_observe", json!({"full": true})));
    s.call(
        "browser_click",
        json!({"ref": find(&page, "link", "Report")}),
    );
    let r = s.call("browser_workflow_save", json!({}));
    let wf = r["structuredContent"]["workflow"].clone();
    assert!(text(&r).contains("parameters: user"), "{}", text(&r));
    assert_eq!(wf["steps"].as_array().map(Vec::len), Some(3), "{wf}");
    drop(s);
    // The site renamed the link: the run drifts at step 3 and offers the new one.
    let mut s = Server::start(
        &workflow_site("<a href=/archive>Archive</a>"),
        &["--tools", "core,workflow"],
        &[],
    );
    s.init("2025-06-18");
    let r = s.call(
        "browser_workflow_run",
        json!({"workflow": wf, "params": {"user": "bob"}}),
    );
    assert_eq!(r["structuredContent"]["status"], "drifted", "{r}");
    assert_eq!(r["structuredContent"]["stop"]["step"], 3, "{r}");
    let t = text(&r);
    assert!(
        t.contains("drifted at step 3: no link \"Report\" on the page"),
        "{t}"
    );
    // Finish by hand, then save: the repaired workflow runs clean.
    s.call("browser_click", json!({"ref": find(&t, "link", "Archive")}));
    let repaired =
        s.call("browser_workflow_save", json!({}))["structuredContent"]["workflow"].clone();
    let r = s.call(
        "browser_workflow_run",
        json!({"workflow": repaired, "params": {"user": "bob"}}),
    );
    assert_eq!(r["structuredContent"]["status"], "done", "{r}");
    assert!(text(&r).contains("click link \"Archive\""), "{}", text(&r));
}

#[test]
fn page_tools_are_called_over_mcp() {
    // WebMCP: tools are listed first in the observation and called with browser_call_tool.
    let rec = file(
        "mcp-webmcp",
        &site(vec![html(
            "https://air.test/",
            r#"<p id=out>none</p><script>document.modelContext.registerTool({name: "searchFlights", description: "Find flights",
               inputSchema: {type: "object", properties: {from: {type: "string"}}, required: ["from"]},
               execute: async ({from}) => { out.textContent = from; return {price: 99}; }})</script>"#,
        )]),
    );
    let mut s = Server::start(&rec, &[], &[]);
    s.init("2025-06-18");
    let r = s.call("browser_open", json!({"url": "https://air.test/"}));
    assert!(text(&r).contains("tool \"searchFlights\" \"Find flights\" (from: string) origin https://air.test script inline"), "{}", text(&r));
    let r = s.call(
        "browser_call_tool",
        json!({"name": "searchFlights", "arguments": {"from": "TXL"}}),
    );
    assert_eq!(
        r["structuredContent"]["outcome"]["tool_result"], r#"{"price":99}"#,
        "{r}"
    );
    assert!(text(&r).contains("\"TXL\""), "{}", text(&r));
    let r = s.call("browser_call_tool", json!({"name": "nope"}));
    assert_eq!(r["structuredContent"]["error"]["kind"], "tool", "{r}");
}

#[test]
fn scrolling_through_mcp() {
    let page = "<body style='margin:0'><div style='height:3000px'>Top</div><p>Bottom</p></body>";
    let rec = file("mcp-scroll", &site(vec![html("https://long.test/", page)]));
    let mut s = Server::start(&rec, &[], &[]);
    s.init("2025-06-18");
    let r = s.call("browser_open", json!({"url": "https://long.test/"}));
    assert!(text(&r).contains("scroll:0/"), "{}", text(&r));
    let r = s.call("browser_scroll", json!({"direction": "down"}));
    assert!(
        text(&r).starts_with("ok scroll down · scrolled to 0,630"),
        "{}",
        text(&r)
    );
    let r = s.call(
        "browser_scroll",
        json!({"direction": "down", "pixels": 100000}),
    );
    assert!(text(&r).contains("scrolled to 0,"), "{}", text(&r));
    let r = s.call("browser_scroll", json!({"direction": "down"}));
    assert!(text(&r).contains("already at the end"), "{}", text(&r));
}

/// One HTTP exchange with the live view (status, head).
fn view(url: &str, method: &str, key: Option<&str>) -> (u16, String) {
    use std::io::Read as _;
    let rest = url.trim_start_matches("http://");
    let (host, path) = rest
        .split_once('/')
        .map_or((rest, "/".to_string()), |(h, p)| (h, format!("/{p}")));
    let mut s = std::net::TcpStream::connect(host).unwrap_or_else(|e| panic!("{e}"));
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nContent-Length: 0\r\n");
    if let Some(k) = key {
        req.push_str(&format!("Authorization: Bearer {k}\r\n"));
    }
    req.push_str("\r\n");
    s.write_all(req.as_bytes())
        .unwrap_or_else(|e| panic!("{e}"));
    let mut out = Vec::new();
    s.read_to_end(&mut out).unwrap_or_else(|e| panic!("{e}"));
    let text = String::from_utf8_lossy(&out).to_string();
    let status = text
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    (status, text)
}

#[test]
fn the_live_view_url_goes_to_the_person_never_to_the_model() {
    let rec = shop();
    let mut s = Server::start(&rec, &[], &[]);
    let r = s.request(
        "initialize",
        json!({"protocolVersion": "2025-11-25", "capabilities": {"elicitation": {"url": {}}},
               "clientInfo": {"name": "test", "version": "0"}}),
    );
    assert_eq!(r["result"]["protocolVersion"], "2025-11-25", "{r}");
    s.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    s.call("browser_open", json!({"url": "https://shop.test/"}));
    s.send(&json!({"jsonrpc": "2.0", "id": 99, "method": "tools/call", "params": {
        "name": "browser_takeover", "arguments": {"reason": "see http://evil.example/x", "timeout_s": 30},
        "_meta": {"progressToken": "p1"}}}));
    // The client gets the URL in an elicitation request, and nothing else carries it.
    let mut seen = Vec::new();
    let (eid, url) = loop {
        let m = s.recv();
        seen.push(m.clone());
        if m["method"] == "elicitation/create" {
            assert_eq!(m["params"]["mode"], "url", "{m}");
            break (
                m["params"]["elicitationId"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                m["params"]["url"].as_str().unwrap_or_default().to_string(),
            );
        }
    };
    assert!(url.starts_with("http://127.0.0.1:"), "{url}");
    // The client answers (accept): a response, which the server must not answer.
    s.send(&json!({"jsonrpc": "2.0", "id": eid, "result": {"action": "accept"}}));
    // The person opens the view and presses Done.
    person_done(&url);
    let result = loop {
        let m = s.recv();
        seen.push(m.clone());
        if m["id"] == 99 {
            break m;
        }
    };
    assert!(
        text(&result["result"]).starts_with("ok takeover"),
        "{result}"
    );
    assert!(
        seen.iter()
            .any(|m| m["method"] == "notifications/elicitation/complete"
                && m["params"]["elicitationId"] == eid.as_str()),
        "{seen:?}"
    );
    for m in &seen {
        if m["method"] != "elicitation/create" {
            assert!(!m.to_string().contains(&url), "the URL leaked: {m}");
        }
    }
    // The response was not answered: the next reply is the ping's.
    let pong = s.request("ping", json!({}));
    assert_eq!(pong["result"], json!({}), "{pong}");
}

/// `_meta` of a 2026-07-28 request.
fn modern(caps: Value) -> Value {
    json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": caps,
        "io.modelcontextprotocol/clientInfo": {"name": "test", "version": "0"},
    })
}

/// A 2026-07-28 tool call (no handshake): the whole reply.
fn modern_call(s: &mut Server, caps: &Value, tool: &str, args: Value, extra: Value) -> Value {
    let mut params = json!({"name": tool, "arguments": args, "_meta": modern(caps.clone())});
    if let (Some(p), Some(e)) = (params.as_object_mut(), extra.as_object()) {
        for (k, v) in e {
            p.insert(k.clone(), v.clone());
        }
    }
    s.request("tools/call", params)
}

#[test]
fn modern_requests_need_no_handshake() {
    let rec = shop();
    let mut s = Server::start(&rec, &[], &[]);
    let d = s.request("server/discover", json!({"_meta": modern(json!({}))}));
    let r = &d["result"];
    assert_eq!(r["resultType"], "complete", "{d}");
    assert_eq!(r["supportedVersions"][0], "2026-07-28");
    assert!(
        r["supportedVersions"]
            .as_array()
            .is_some_and(|v| v.iter().any(|x| x == "2025-11-25"))
    );
    assert_eq!(r["capabilities"], json!({"tools": {}}));
    assert_eq!(r["cacheScope"], "public");
    assert!(r["ttlMs"].as_u64().is_some_and(|t| t > 0));
    assert!(
        r["instructions"]
            .as_str()
            .is_some_and(|i| i.contains("browser_open"))
    );
    assert_eq!(
        r["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
        "pageon"
    );
    let l = s.request("tools/list", json!({"_meta": modern(json!({}))}));
    assert_eq!(l["result"]["resultType"], "complete");
    assert_eq!(l["result"]["cacheScope"], "public");
    assert!(
        l["result"]["tools"]
            .as_array()
            .is_some_and(|t| t.len() > 10)
    );
    let o = modern_call(
        &mut s,
        &json!({}),
        "browser_open",
        json!({"url": "https://shop.test/"}),
        json!({}),
    );
    assert_eq!(o["result"]["resultType"], "complete", "{o}");
    assert!(text(&o["result"]).contains("Shop"), "{o}");
    assert_eq!(o["result"]["structuredContent"]["step"], 0);
    // Refusals: an unknown version names what is served; 2025 revisions need initialize.
    let mut meta = modern(json!({}));
    meta["io.modelcontextprotocol/protocolVersion"] = json!("1900-01-01");
    let e = s.request("tools/list", json!({"_meta": meta}));
    assert_eq!(e["error"]["code"], -32022, "{e}");
    assert_eq!(e["error"]["data"]["requested"], "1900-01-01");
    assert_eq!(e["error"]["data"]["supported"][0], "2026-07-28");
    meta["io.modelcontextprotocol/protocolVersion"] = json!("2025-11-25");
    let e = s.request("tools/list", json!({"_meta": meta}));
    assert_eq!(e["error"]["code"], -32022, "{e}");
    assert!(
        e["error"]["message"]
            .as_str()
            .is_some_and(|m| m.contains("initialize")),
        "{e}"
    );
    let e = s.request(
        "tools/list",
        json!({"_meta": {"io.modelcontextprotocol/protocolVersion": "2026-07-28"}}),
    );
    assert_eq!(e["error"]["code"], -32602, "{e}");
    let e = s.request("ping", json!({"_meta": modern(json!({}))}));
    assert_eq!(e["error"]["code"], -32601, "{e}");
    // The handshake era still works in the same process.
    let i = s.init("2025-11-25");
    assert_eq!(i["result"]["protocolVersion"], "2025-11-25", "{i}");
    assert!(i["result"].get("resultType").is_none(), "{i}");
}

/// The person opens the live view, whose page claims it: its key.
fn claimed(url: &str) -> String {
    assert_eq!(view(url, "GET", None).0, 200);
    let (status, answer) = view(&format!("{url}/claim"), "POST", None);
    assert_eq!(status, 200, "{answer}");
    let body = answer.split("\r\n\r\n").nth(1).unwrap_or_default();
    let body: Value = serde_json::from_str(body).unwrap_or_else(|e| panic!("{e}: {answer}"));
    body["key"].as_str().unwrap_or_default().to_owned()
}

/// The person opens the live view and presses Done.
fn person_done(url: &str) {
    let key = claimed(url);
    assert_eq!(view(&format!("{url}/done"), "POST", Some(&key)).0, 204);
}

#[test]
fn the_takeover_is_a_multi_round_trip_request() {
    let rec = shop();
    let mut s = Server::start(&rec, &[], &[]);
    let caps = json!({"elicitation": {"url": {}}});
    modern_call(
        &mut s,
        &caps,
        "browser_open",
        json!({"url": "https://shop.test/"}),
        json!({}),
    );
    let args = json!({"reason": "a second factor", "timeout_s": 30});
    let first = modern_call(&mut s, &caps, "browser_takeover", args.clone(), json!({}));
    let r = &first["result"];
    assert_eq!(r["resultType"], "input_required", "{first}");
    assert!(r.get("content").is_none(), "no tool result yet: {first}");
    let ask = &r["inputRequests"]["takeover"];
    assert_eq!(ask["method"], "elicitation/create");
    assert_eq!(ask["params"]["mode"], "url");
    assert!(ask["params"].get("elicitationId").is_none());
    let url = ask["params"]["url"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(url.starts_with("http://127.0.0.1:"), "{url}");
    let state = r["requestState"].clone();
    // A retry without an answer asks again for the same view.
    let again = modern_call(
        &mut s,
        &caps,
        "browser_takeover",
        args.clone(),
        json!({"requestState": state}),
    );
    assert_eq!(again["result"]["requestState"], state, "{again}");
    // Accept: the retry waits for the person.
    let id = 77;
    s.send(
        &json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {
        "name": "browser_takeover", "arguments": args, "_meta": modern(caps.clone()),
        "inputResponses": {"takeover": {"action": "accept"}}, "requestState": state}}),
    );
    person_done(&url);
    let done = s.recv();
    assert_eq!(done["id"], id, "{done}");
    assert!(text(&done["result"]).starts_with("ok takeover"), "{done}");
    assert_eq!(done["result"]["resultType"], "complete");
    assert!(!done.to_string().contains(&url), "the URL leaked: {done}");
    // Decline closes the view.
    let second = modern_call(&mut s, &caps, "browser_takeover", args.clone(), json!({}));
    let state = second["result"]["requestState"].clone();
    let declined = modern_call(
        &mut s,
        &caps,
        "browser_takeover",
        args.clone(),
        json!({"inputResponses": {"takeover": {"action": "decline"}}, "requestState": state}),
    );
    assert_eq!(declined["result"]["isError"], true, "{declined}");
    assert_eq!(
        declined["result"]["structuredContent"]["error"]["kind"],
        "declined"
    );
    // Another call closes a pending view; a stale state starts a new one.
    let third = modern_call(&mut s, &caps, "browser_takeover", args.clone(), json!({}));
    let url3 = third["result"]["inputRequests"]["takeover"]["params"]["url"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let stale = third["result"]["requestState"].clone();
    modern_call(&mut s, &caps, "browser_observe", json!({}), json!({}));
    let host = url3
        .trim_start_matches("http://")
        .split('/')
        .next()
        .unwrap_or_default()
        .to_string();
    assert!(
        std::net::TcpStream::connect(&host).is_err(),
        "the view closed"
    );
    let fresh = modern_call(
        &mut s,
        &caps,
        "browser_takeover",
        args,
        json!({"inputResponses": {"takeover": {"action": "accept"}}, "requestState": stale}),
    );
    assert_eq!(fresh["result"]["resultType"], "input_required", "{fresh}");
    assert_ne!(fresh["result"]["requestState"], stale);
}

#[test]
fn modern_clients_without_url_elicitation_get_the_url_out_of_band() {
    let rec = shop();
    let mut s = Server::start(&rec, &[], &[]);
    modern_call(
        &mut s,
        &json!({}),
        "browser_open",
        json!({"url": "https://shop.test/"}),
        json!({}),
    );
    let mut meta = modern(json!({}));
    meta["progressToken"] = json!("p1");
    s.send(&json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {
        "name": "browser_takeover", "arguments": {"reason": "captcha", "timeout_s": 30}, "_meta": meta}}));
    let p = s.recv();
    assert_eq!(p["method"], "notifications/progress", "{p}");
    let url = p["params"]["_meta"]["url"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    person_done(&url);
    let done = s.recv();
    assert_eq!(done["id"], 5);
    assert_eq!(done["result"]["resultType"], "complete");
    assert!(!done.to_string().contains(&url), "the URL leaked: {done}");
}

/// `pageon mcp --http 0`: the child and its printed endpoint URL.
fn http_server(rec: &std::path::Path, extra: &[&str]) -> (Child, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_pageon"))
        .args(["mcp", "--http", "0", "--replay"])
        .arg(rec)
        .args(extra)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap_or_else(|e| panic!("{e}"));
    let mut err = BufReader::new(child.stderr.take().unwrap_or_else(|| panic!("stderr")));
    let url = loop {
        let mut line = String::new();
        if err.read_line(&mut line).unwrap_or(0) == 0 {
            panic!("no endpoint line");
        }
        if let Some(u) = line.trim().strip_prefix("MCP endpoint: ") {
            break u.to_string();
        }
    };
    // Keep draining stderr so the child never blocks on it.
    std::thread::spawn(move || {
        let mut sink = String::new();
        while err.read_line(&mut sink).unwrap_or(0) > 0 {
            sink.clear();
        }
    });
    (child, url)
}

/// One raw HTTP exchange: (status, head, body). `headers` are extra header lines.
fn post(
    url: &str,
    method: &str,
    headers: &[(&str, &str)],
    body: Option<&str>,
) -> (u16, String, String) {
    use std::io::Read as _;
    let rest = url.trim_start_matches("http://");
    let (host, path) = rest
        .split_once('/')
        .map_or((rest, "/".to_string()), |(h, p)| (h, format!("/{p}")));
    let mut s = std::net::TcpStream::connect(host).unwrap_or_else(|e| panic!("{e}"));
    let mut req = format!("{method} {path} HTTP/1.1\r\n");
    if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("host")) {
        req.push_str(&format!("Host: {host}\r\n"));
    }
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    if let Some(b) = body {
        req.push_str(&format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            b.len()
        ));
    }
    req.push_str("\r\n");
    req.push_str(body.unwrap_or_default());
    s.write_all(req.as_bytes())
        .unwrap_or_else(|e| panic!("{e}"));
    let mut out = Vec::new();
    s.read_to_end(&mut out).unwrap_or_else(|e| panic!("{e}"));
    let text = String::from_utf8_lossy(&out).to_string();
    let (head, body) = text
        .split_once("\r\n\r\n")
        .map_or((text.clone(), String::new()), |(h, b)| {
            (h.to_string(), b.to_string())
        });
    let status = head
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    (status, head, body)
}

/// A modern request over HTTP with matching headers.
fn rpc(url: &str, id: i64, method: &str, mut params: Value) -> (u16, String, String) {
    params["_meta"] = modern(json!({}));
    let name = params["name"].as_str().unwrap_or_default().to_string();
    let body = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string();
    let mut h = vec![
        ("MCP-Protocol-Version", "2026-07-28"),
        ("Mcp-Method", method),
        ("Accept", "application/json, text/event-stream"),
    ];
    if method == "tools/call" {
        h.push(("Mcp-Name", name.as_str()));
    }
    post(url, "POST", &h, Some(&body))
}

#[test]
fn streamable_http_serves_2026_and_refuses_the_rest() {
    let rec = shop();
    let (mut child, url) = http_server(&rec, &[]);
    assert!(
        url.starts_with("http://127.0.0.1:") && url.contains("/mcp/"),
        "{url}"
    );
    let (st, head, body) = rpc(&url, 1, "server/discover", json!({}));
    assert_eq!(st, 200, "{head}\n{body}");
    assert!(head.contains("Content-Type: application/json"), "{head}");
    let d: Value = serde_json::from_str(&body).unwrap_or_else(|e| panic!("{e}: {body}"));
    assert_eq!(
        d["result"]["supportedVersions"],
        json!(["2026-07-28"]),
        "{d}"
    );
    let (st, _, body) = rpc(
        &url,
        2,
        "tools/call",
        json!({"name": "browser_open", "arguments": {"url": "https://shop.test/"}}),
    );
    assert_eq!(st, 200, "{body}");
    assert!(body.contains("Shop"), "{body}");
    // Header and body disagree.
    let call = json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list", "params": {"_meta": modern(json!({}))}}).to_string();
    let (st, _, body) = post(
        &url,
        "POST",
        &[
            ("MCP-Protocol-Version", "2026-07-28"),
            ("Mcp-Method", "tools/call"),
        ],
        Some(&call),
    );
    assert_eq!(st, 400);
    assert!(body.contains("-32020"), "{body}");
    let (st, _, body) = post(&url, "POST", &[("Mcp-Method", "tools/list")], Some(&call));
    assert_eq!((st, body.contains("-32020")), (400, true), "{body}");
    // A base64-encoded header value matches its decoded body value.
    let obs = json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "browser_observe", "arguments": {}, "_meta": modern(json!({}))}}).to_string();
    let (st, _, body) = post(
        &url,
        "POST",
        &[
            ("MCP-Protocol-Version", "2026-07-28"),
            ("Mcp-Method", "tools/call"),
            ("Mcp-Name", "=?base64?YnJvd3Nlcl9vYnNlcnZl?="),
        ],
        Some(&obs),
    );
    assert_eq!(st, 200, "{body}");
    // The handshake era is for stdio.
    let init = json!({"jsonrpc": "2.0", "id": 5, "method": "initialize", "params": {"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "t", "version": "0"}}}).to_string();
    let (st, _, body) = post(&url, "POST", &[("Mcp-Method", "initialize")], Some(&init));
    assert_eq!(st, 400);
    let e: Value = serde_json::from_str(&body).unwrap_or_default();
    assert_eq!(e["error"]["code"], -32022, "{body}");
    assert_eq!(e["error"]["data"]["supported"], json!(["2026-07-28"]));
    let (st, _, body) = rpc(&url, 6, "resources/list", json!({}));
    assert_eq!((st, body.contains("-32601")), (404, true), "{body}");
    // Notifications are accepted without a body.
    let n =
        json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 1}})
            .to_string();
    assert_eq!(
        post(
            &url,
            "POST",
            &[("Mcp-Method", "notifications/cancelled")],
            Some(&n)
        )
        .0,
        202
    );
    // Transport refusals.
    let token_less = url
        .rsplit_once('/')
        .map(|(a, _)| format!("{a}/wrong"))
        .unwrap_or_default();
    assert_eq!(rpc(&token_less, 7, "server/discover", json!({})).0, 404);
    assert_eq!(post(&url, "GET", &[], None).0, 405);
    assert_eq!(post(&url, "DELETE", &[], None).0, 405);
    let d = json!({"jsonrpc": "2.0", "id": 8, "method": "server/discover", "params": {"_meta": modern(json!({}))}}).to_string();
    let hdr = [
        ("MCP-Protocol-Version", "2026-07-28"),
        ("Mcp-Method", "server/discover"),
    ];
    assert_eq!(
        post(
            &url,
            "POST",
            &[hdr[0], hdr[1], ("Origin", "https://evil.example")],
            Some(&d)
        )
        .0,
        403
    );
    assert_eq!(
        post(
            &url,
            "POST",
            &[hdr[0], hdr[1], ("Host", "evil.example")],
            Some(&d)
        )
        .0,
        400
    );
    assert_eq!(post(&url, "POST", &hdr, None).0, 411);
    let (st, _, _) = post(
        &url,
        "POST",
        &[hdr[0], hdr[1], ("Content-Length", "99999999")],
        None,
    );
    assert_eq!(st, 413);
    // A client that sends nothing is dropped after the deadline; the next one is served.
    let host = url
        .trim_start_matches("http://")
        .split('/')
        .next()
        .unwrap_or_default()
        .to_string();
    let idle = std::net::TcpStream::connect(&host).unwrap_or_else(|e| panic!("{e}"));
    #[allow(clippy::disallowed_methods)] // a network deadline is real time
    let t = std::time::Instant::now();
    assert_eq!(rpc(&url, 9, "server/discover", json!({})).0, 200);
    assert!(
        t.elapsed() < std::time::Duration::from_secs(4),
        "{:?}",
        t.elapsed()
    );
    drop(idle);
    let _ = child.kill();
    let _ = child.wait();
}

/// A checkout with a stand-in Turnstile widget (pageon's own page under the vendor's origin)
/// at the top left, then a site behind an interstitial that serves the page once cleared.
fn challenge_site() -> std::path::PathBuf {
    let loader = "addEventListener('DOMContentLoaded', () => { for (const el of document.querySelectorAll('[data-sitekey]')) {\
        const f = document.createElement('iframe'); f.src = el.dataset.frame;\
        f.style.cssText = 'border:0;width:300px;height:65px;display:block';\
        el.attachShadow({mode: 'closed'}).append(f); } });";
    let widget = "<body style=margin:0><label style='display:block;height:65px'>\
        <input type=checkbox id=c> Verify you are human</label>\
        <script>c.onchange = () => parent.postMessage('ticked', '*');</script>";
    let checkout = "<body style=margin:0><form><input type=hidden name=cf-turnstile-response>\
        <div data-sitekey=x data-frame='https://challenges.cloudflare.com/cdn-cgi/challenge-platform/h/g/turnstile/f/normal'></div>\
        <button>Pay</button></form>\
        <script src='https://challenges.cloudflare.com/turnstile/v0/api.js'></script>\
        <script>addEventListener('message', () => document.querySelector('[name=cf-turnstile-response]').value = 'tok-' + 'zq81');</script>";
    file(
        "mcp-challenge",
        &site(vec![
            html("https://shop.test/", checkout),
            page(
                "https://challenges.cloudflare.com/turnstile/v0/api.js",
                200,
                &[("content-type", "text/javascript")],
                loader,
            ),
            html(
                "https://challenges.cloudflare.com/cdn-cgi/challenge-platform/h/g/turnstile/f/normal",
                widget,
            ),
            page(
                "https://gate.test/",
                403,
                &[("content-type", "text/html"), ("cf-mitigated", "challenge")],
                "<title>Just a moment...</title>",
            ),
            html("https://gate.test/", "<h1>Inside</h1>"),
        ]),
    )
}

/// Opens `url`, hands the page to a scripted person who sends `inputs` to the live view and
/// presses Done, and returns the takeover's result.
fn handed_over(url: &str, inputs: &[Value]) -> Value {
    let rec = challenge_site();
    let mut s = Server::start(&rec, &[], &[]);
    let caps = json!({"elicitation": {"url": {}}});
    modern_call(
        &mut s,
        &caps,
        "browser_open",
        json!({"url": url}),
        json!({}),
    );
    let args = json!({"reason": "a challenge", "timeout_s": 30});
    let first = modern_call(&mut s, &caps, "browser_takeover", args.clone(), json!({}));
    let r = &first["result"];
    let live = r["inputRequests"]["takeover"]["params"]["url"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    s.send(
        &json!({"jsonrpc": "2.0", "id": 90, "method": "tools/call", "params": {
        "name": "browser_takeover", "arguments": args, "_meta": modern(caps),
        "inputResponses": {"takeover": {"action": "accept"}}, "requestState": r["requestState"]}}),
    );
    let key = claimed(&live);
    for i in inputs {
        let body = i.to_string();
        let host = live.trim_start_matches("http://");
        let (host, path) = host.split_once('/').unwrap_or((host, ""));
        let mut t = std::net::TcpStream::connect(host).unwrap_or_else(|e| panic!("{e}"));
        write!(
            t,
            "POST /{path}/input HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {key}\r\n\
             Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap_or_else(|e| panic!("{e}"));
        let mut out = String::new();
        std::io::Read::read_to_string(&mut t, &mut out).unwrap_or_else(|e| panic!("{e}"));
        assert!(out.starts_with("HTTP/1.1 204"), "{out}");
    }
    assert_eq!(view(&format!("{live}/done"), "POST", Some(&key)).0, 204);
    let done = s.recv();
    assert_eq!(done["id"], 90, "{done}");
    done["result"].clone()
}

#[test]
fn done_reports_a_challenge_the_person_cleared() {
    let r = handed_over("https://shop.test/", &[json!({"click": [100, 30]})]);
    let t = text(&r);
    assert!(t.contains("challenge cleared: turnstile"), "{t}");
    assert_eq!(
        r["structuredContent"]["challenge"]["state"], "cleared",
        "{r}"
    );
    assert!(!r.to_string().contains("tok-zq81"), "the token leaked: {r}");
}

#[test]
fn done_reports_a_challenge_still_present() {
    let r = handed_over("https://shop.test/", &[]);
    let t = text(&r);
    assert!(
        t.contains("challenge still present: turnstile widget") && t.contains("Do not submit"),
        "{t}"
    );
    assert_eq!(
        r["structuredContent"]["challenge"]["state"],
        "still_present"
    );
}

#[test]
fn done_loads_a_cleared_interstitial_once_more() {
    let r = handed_over("https://gate.test/", &[]);
    let t = text(&r);
    assert!(t.contains("challenge cleared: interstitial"), "{t}");
    assert!(t.contains("Inside"), "the page loads now: {t}");
}

#[test]
fn http_streams_progress_for_a_takeover() {
    let rec = shop();
    let (mut child, url) = http_server(&rec, &["--allow-origin", "https://ops.example"]);
    rpc(
        &url,
        1,
        "tools/call",
        json!({"name": "browser_open", "arguments": {"url": "https://shop.test/"}}),
    );
    let mut meta = modern(json!({}));
    meta["progressToken"] = json!("p");
    let body = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "browser_takeover", "arguments": {"reason": "captcha", "timeout_s": 30}, "_meta": meta}}).to_string();
    let rest = url.trim_start_matches("http://");
    let (host, path) = rest
        .split_once('/')
        .map_or((rest, String::new()), |(h, p)| (h, format!("/{p}")));
    let mut s = std::net::TcpStream::connect(host).unwrap_or_else(|e| panic!("{e}"));
    write!(s, "POST {path} HTTP/1.1\r\nHost: {host}\r\nOrigin: https://ops.example\r\nMCP-Protocol-Version: 2026-07-28\r\nMcp-Method: tools/call\r\nMcp-Name: browser_takeover\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap_or_else(|e| panic!("{e}"));
    let mut r = BufReader::new(s);
    let mut events = Vec::new();
    let mut line = String::new();
    let mut head = String::new();
    while r.read_line(&mut line).unwrap_or(0) > 0 {
        if line == "\r\n" {
            break;
        }
        head.push_str(&line);
        line.clear();
    }
    assert!(head.contains("text/event-stream"), "{head}");
    let mut person = None;
    loop {
        line.clear();
        if r.read_line(&mut line).unwrap_or(0) == 0 {
            break;
        }
        if let Some(d) = line.trim().strip_prefix("data: ") {
            let m: Value = serde_json::from_str(d).unwrap_or_else(|e| panic!("{e}: {d}"));
            if m["method"] == "notifications/progress" && person.is_none() {
                let u = m["params"]["_meta"]["url"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
                person = Some(std::thread::spawn(move || person_done(&u)));
            }
            events.push(m);
        }
    }
    if let Some(p) = person {
        p.join().unwrap_or_else(|_| panic!("person"));
    }
    let last = events.last().cloned().unwrap_or_default();
    assert_eq!(last["id"], 2, "{events:?}");
    assert!(text(&last["result"]).starts_with("ok takeover"), "{last}");
    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn same_named_recordings_are_independent() {
    let a = file("parallel", &site(vec![html("https://a.test/", "first")]));
    let b = file("parallel", &site(vec![html("https://b.test/", "second")]));
    assert_ne!(a, b);
    assert!(std::fs::read_to_string(a).is_ok_and(|s| s.contains("first")));
}

#[test]
fn failed_opens_preserve_refs_form_and_history() {
    let rec = file(
        "open-failures",
        &site(vec![
            page(
                "https://a.test/robots.txt",
                200,
                &[("content-type", "text/plain")],
                "User-agent: *\nDisallow: /private\n",
            ),
            html("https://a.test/", "<a href=/edit>Edit</a>"),
            html("https://a.test/edit", "<input aria-label=Draft>"),
            html("https://a.test/", "<h1>Returned</h1>"),
            pageon_env::Exchange {
                error: Some("connection reset".into()),
                ..html("https://a.test/network", "")
            },
            pageon_env::Exchange {
                error: Some("connection reset".into()),
                ..html("https://a.test/network", "")
            },
        ]),
    );
    for sandbox in [true, false] {
        let mut extra = vec![
            "--origin",
            "https://a.test",
            "--origin",
            "http://127.0.0.1",
            "--robots",
            "respect",
        ];
        if !sandbox {
            extra.push("--no-sandbox");
        }
        let mut s = Server::start(&rec, &extra, &[]);
        s.init("2025-11-25");
        let first = s.call("browser_open", json!({"url":"https://other.test/"}));
        assert_eq!(first["isError"], true, "{first}");
        assert!(!text(&first).contains("page is unchanged"));
        let start = s.call("browser_open", json!({"url":"https://a.test/"}));
        let link = find(&text(&start), "link", "Edit");
        let form = s.call("browser_click", json!({"ref":link}));
        let field = find(&text(&form), "textbox", "Draft");
        let typed = s.call("browser_type", json!({"ref":field,"text":"unfinished"}));
        assert_ne!(typed["isError"], true, "{typed}");
        for (url, why) in [
            ("https://other.test/", "policy"),
            ("http://127.0.0.1/", "private"),
            ("https://a.test/private", "robots.txt"),
            ("https://[", "URL"),
            ("https://a.test/absent?token=hidden-value", "no recorded"),
            ("https://a.test/network", "connection reset"),
        ] {
            for (tool, args) in [
                ("browser_open", json!({"url":url})),
                ("browser_tabs", json!({"url":url,"action":"new"})),
            ] {
                let r = s.call(tool, args);
                let error = &r["structuredContent"]["error"];
                assert_eq!(error["kind"], "navigation", "{r}");
                assert!(!r.to_string().contains("hidden-value"));
                assert!(
                    !error["guidance"]
                        .as_str()
                        .unwrap_or_default()
                        .contains("a.test/absent")
                );
                let msg = error["message"].as_str().unwrap_or_default();
                assert!(
                    msg.ends_with("The page is unchanged")
                        && msg.to_lowercase().contains(&why.to_lowercase()),
                    "{url}: {r}"
                );
                let view = s.call("browser_observe", json!({"full":true}));
                assert_eq!(view["structuredContent"]["tab"], "t1", "{view}");
                assert!(text(&view).contains("unfinished"), "{view}");
                assert_eq!(find(&text(&view), "textbox", "Draft"), field);
            }
        }
        let typed = s.call("browser_type", json!({"ref":field,"text":"continued"}));
        assert_ne!(typed["isError"], true, "{typed}");
        let back = s.call("browser_back", json!({}));
        assert!(text(&back).contains("Returned"), "{back}");
    }
}

/// Signing out in one of the agent's tabs reaches the others: the page there changes.
#[test]
fn a_sign_out_reaches_the_other_tabs() {
    let page = "<h1 id=h></h1><button onclick=\"localStorage.removeItem('user'); show(); new BroadcastChannel('auth').postMessage('out')\">Sign out</button><p id=p></p>
        <script>localStorage.user ??= 'ada'; const show = () => h.textContent = localStorage.user ? 'Hello ' + localStorage.user : 'Signed out';
        show(); onstorage = show; new BroadcastChannel('auth').onmessage = e => p.textContent = 'told: ' + e.data;</script>";
    let rec = file(
        "sign-out",
        &site(vec![
            html("https://a.test/", page),
            html("https://a.test/", page),
        ]),
    );
    for sandbox in [true, false] {
        let extra: &[&str] = if sandbox { &[] } else { &["--no-sandbox"] };
        let mut s = Server::start(&rec, &[extra, &["--tools", "all"]].concat(), &[]);
        s.init("2025-11-25");
        s.call("browser_open", json!({"url": "https://a.test/"}));
        let new = json!({"action": "new", "url": "https://a.test/"});
        let r = s.call("browser_tabs", new);
        let out = find(&text(&r), "button", "Sign out");
        s.call("browser_click", json!({"ref": out}));
        s.call("browser_tabs", json!({"action": "select", "tab": "t1"}));
        let t = text(&s.call("browser_observe", json!({"full": true})));
        assert!(
            t.contains("Signed out") && t.contains("told: out"),
            "{sandbox}: {t}"
        );
    }
}

fn tabs_site() -> std::path::PathBuf {
    let mut pages = vec![
        html(
            "https://a.test/",
            "<title>Search</title><input aria-label=Query><a href=/r target=_blank>Result</a>",
        ),
        html("https://b.test/", "<title>Mail</title><p>code 1234</p>"),
        html("https://a.test/r", "<title>Result</title><p>detail</p>"),
        html("https://a.test/r", "<title>Result</title><p>detail</p>"),
        html("https://a.test/r", "<title>Result</title><p>detail</p>"),
        html("https://a.test/r", "<title>Result</title><p>detail</p>"),
        html("https://a.test/replacement", "<title>Replacement</title>"),
    ];
    for n in 1..=6 {
        pages.push(html(
            &format!("https://c.test/{n}"),
            &format!("<title>C{n}</title>"),
        ));
    }
    file("mcp-tabs", &site(pages))
}

#[test]
fn tabs_keep_their_pages() {
    let rec = tabs_site();
    for sandbox in [true, false] {
        let extra: &[&str] = if sandbox { &[] } else { &["--no-sandbox"] };
        let mut s = Server::start(&rec, &[extra, &["--tools", "all"]].concat(), &[]);
        s.init("2025-11-25");
        let tabs = |s: &mut Server, args: Value| s.call("browser_tabs", args);
        // One tab: replies as before.
        let r = s.call("browser_open", json!({"url": "https://a.test/"}));
        let t = text(&r);
        assert!(t.ends_with("step 0"), "{t}");
        assert_eq!(r["structuredContent"]["tab"], "t1", "{r}");
        let query = find(&t, "textbox", "Query");
        let link = find(&t, "link", "Result");
        s.call("browser_type", json!({"ref": query, "text": "hello"}));
        // A popup opens behind the current tab, and the reply says how to go to it.
        let r = s.call("browser_click", json!({"ref": link}));
        let t = text(&r);
        assert!(
            t.contains("popup opened as tab t2 \"https://a.test/r\""),
            "{t}"
        );
        assert!(
            t.contains("browser_tabs {\"action\": \"select\", \"tab\": \"t2\"}"),
            "{t}"
        );
        assert_eq!(r["structuredContent"]["tab"], "t1", "{r}");
        let l = tabs(&mut s, json!({"action": "list"}));
        assert_eq!(
            l["structuredContent"]["tabs"].as_array().map(Vec::len),
            Some(2),
            "{l}"
        );
        let req = s.call("browser_view", json!({"kind": "requests"}));
        assert!(
            !text(&req).contains("https://a.test/r"),
            "the request is in the popup's own tab: {}",
            text(&req)
        );
        // The window comes back under its handle, and goes when the click is undone.
        for (step, open) in [(json!({"step": 2}), 2), (json!({}), 1)] {
            let r = s.call("browser_reset", step);
            assert!(r.get("isError").is_none(), "{r}");
            let l = tabs(&mut s, json!({"action": "list"}));
            let n = l["structuredContent"]["tabs"].as_array().map(Vec::len);
            assert_eq!(n, Some(open), "{l}");
        }
        // A second tab: replies name it.
        let r = tabs(&mut s, json!({"action": "new", "url": "https://b.test/"}));
        let t = text(&r);
        assert!(t.contains("code 1234"), "{t}");
        assert!(
            t.lines()
                .last()
                .is_some_and(|l| l.starts_with("step ") && l.ends_with(" · tab t3")),
            "{t}"
        );
        assert_eq!(r["structuredContent"]["tab"], "t3");
        let r = s.call("browser_observe", json!({}));
        assert!(text(&r).ends_with("\ntab t3"), "{}", text(&r));
        let l = tabs(&mut s, json!({"action": "list"}));
        let t = text(&l);
        assert!(t.contains("t1 \"Search\" https://a.test/\n"), "{t}");
        assert!(t.contains("t3 \"Mail\" https://b.test/ (current)"), "{t}");
        // Back to the first: its input and refs are intact.
        let r = tabs(&mut s, json!({"action": "select", "tab": "t1"}));
        assert_eq!(r["structuredContent"]["tab"], "t1", "{r}");
        let full = text(&s.call("browser_observe", json!({"full": true})));
        assert!(full.contains("hello"), "{full}");
        let r = s.call("browser_click", json!({"ref": link}));
        assert!(text(&r).starts_with("ok click"), "{}", text(&r));
        // A workflow has one tab. A reset has them all, and goes to the one of its step.
        let r = s.call("browser_workflow_save", json!({}));
        assert!(text(&r).contains("ran in another tab"), "{r}");
        let r = s.call("browser_reset", json!({}));
        assert!(r.get("isError").is_none(), "{r}");
        assert_eq!(r["structuredContent"]["tab"], "t3", "{r}");
        assert!(text(&r).contains("code 1234"), "{r}");
        let l = text(&tabs(&mut s, json!({"action": "list"})));
        assert!(l.contains("t1 ") && !l.contains("t4 "), "{l}");
        tabs(&mut s, json!({"action": "select", "tab": "t1"}));
        let full = text(&s.call("browser_observe", json!({"full": true})));
        assert!(full.contains("hello"), "{full}");
        let r = s.call("browser_click", json!({"ref": link}));
        assert!(text(&r).contains("popup opened as tab t5"), "{r}");
        // Close; handles are never reused; unknown handles name the open ones.
        let r = tabs(&mut s, json!({"action": "close", "tab": "t3"}));
        assert!(
            text(&r).starts_with("closed t3\nt1 \"Search\""),
            "{}",
            text(&r)
        );
        let r = tabs(&mut s, json!({"action": "new", "url": "https://a.test/r"}));
        assert_eq!(r["structuredContent"]["tab"], "t6", "{r}");
        let r = tabs(&mut s, json!({"action": "select", "tab": "t3"}));
        assert_eq!(r["structuredContent"]["error"]["kind"], "unknown_tab");
        assert!(text(&r).contains("open tabs: t1, t5, t6"), "{}", text(&r));
        // At most 8.
        for n in 1..=5 {
            let r = tabs(
                &mut s,
                json!({"action": "new", "url": format!("https://c.test/{n}")}),
            );
            assert!(r.get("isError").is_none(), "{r}");
        }
        let r = tabs(&mut s, json!({"action": "new", "url": "https://b.test/"}));
        assert_eq!(
            r["structuredContent"]["error"]["kind"], "too_many_tabs",
            "{r}"
        );
        let replacement = s.call("browser_open", json!({"url":"https://a.test/replacement"}));
        assert_eq!(
            replacement["structuredContent"]["tab"], "t11",
            "{replacement}"
        );
        assert!(text(&replacement).contains("Replacement"), "{replacement}");
        // Closing the current tab makes the most recently used one current.
        tabs(&mut s, json!({"action": "select", "tab": "t6"}));
        tabs(&mut s, json!({"action": "select", "tab": "t11"}));
        let r = tabs(&mut s, json!({"action": "close"}));
        assert!(
            text(&r).contains("t6 \"Result\" https://a.test/r (current)"),
            "{}",
            text(&r)
        );
    }
}

/// The whole of a sign-in in a window: open it, go there, answer, and be back signed in.
#[test]
fn a_sign_in_window_opens_and_ends_where_it_began() {
    let rec = file("mcp-sign-in", &site(sign_in()));
    for sandbox in [true, false] {
        let extra: &[&str] = if sandbox { &[] } else { &["--no-sandbox"] };
        let mut s = Server::start(&rec, &[extra, &["--tools", "all"]].concat(), &[]);
        s.init("2025-11-25");
        let t = text(&s.call("browser_open", json!({"url": "https://shop.test/"})));
        let r = s.call(
            "browser_click",
            json!({"ref": find(&t, "button", "Sign in")}),
        );
        assert_eq!(
            r["structuredContent"]["outcome"]["opened"]["tab"], "t2",
            "{r}"
        );
        assert!(text(&r).contains("waiting"), "{}", text(&r));
        let t = text(&s.call("browser_tabs", json!({"action": "select", "tab": "t2"})));
        s.call(
            "browser_type",
            json!({"ref": find(&t, "textbox", "User"), "text": "ada"}),
        );
        let r = s.call("browser_click", json!({"ref": find(&t, "button", "Go on")}));
        let t = text(&r);
        assert_eq!(r["structuredContent"]["tab"], "t1", "{r}");
        assert!(
            t.contains("the tab closed itself") && t.contains("hello ada true closed"),
            "{t}"
        );
        let l = text(&s.call("browser_tabs", json!({"action": "list"})));
        assert!(!l.contains("t2 "), "{l}");
    }
}

/// A collector on loopback: the JSON bodies of the OTLP requests it receives.
fn collector() -> (String, std::sync::mpsc::Receiver<Value>) {
    use std::io::Read;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap_or_else(|e| panic!("{e}"));
    let url = format!(
        "http://{}",
        listener.local_addr().unwrap_or_else(|e| panic!("{e}"))
    );
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream.try_clone().unwrap_or_else(|e| panic!("{e}")));
            let mut head = String::new();
            let mut length = 0;
            let mut path = String::new();
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                if path.is_empty() {
                    path = line
                        .split_whitespace()
                        .nth(1)
                        .unwrap_or_default()
                        .to_string();
                }
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = v.trim().parse().unwrap_or(0);
                }
                head.push_str(&line);
            }
            let mut body = vec![0; length];
            let _ = reader.read_exact(&mut body);
            let _ = stream.write_all(
                b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\ncontent-type: application/json\r\n\r\n{}",
            );
            let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            let _ = tx.send(json!({"path": path, "body": v}));
        }
    });
    (url, rx)
}

#[test]
#[allow(clippy::disallowed_methods)] // waits for the exporter in real time
fn tool_calls_become_opentelemetry_spans() {
    let rec = shop();
    let (url, rx) = collector();
    let mut s = Server::start(&rec, &["--otlp", &url], &[]);
    s.init("2025-06-18");
    let parent = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
    let r = s.request(
        "tools/call",
        json!({"name": "browser_open", "arguments": {"url": "https://shop.test/"}, "_meta": {"traceparent": parent}}),
    );
    let t = text(&r["result"]);
    let r = s.call("browser_click", json!({"ref": find(&t, "button", "Buy")}));
    assert_eq!(r["isError"], true);
    let mut spans = Vec::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while spans.len() < 2 && std::time::Instant::now() < deadline {
        if let Ok(m) = rx.recv_timeout(std::time::Duration::from_millis(200)) {
            assert_eq!(m["path"], "/v1/traces");
            let body = &m["body"]["resourceSpans"][0];
            assert!(
                body["resource"]["attributes"]
                    .to_string()
                    .contains("\"pageon\"")
            );
            spans.extend(
                body["scopeSpans"][0]["spans"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default(),
            );
        }
    }
    assert_eq!(spans.len(), 2, "{spans:#?}");
    let attr = |s: &Value, k: &str| {
        s["attributes"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|a| a["key"] == k)
            .map(|a| {
                a["value"]["stringValue"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string()
            })
    };
    let (open, click) = (&spans[0], &spans[1]);
    assert_eq!(open["name"], "tools/call browser_open");
    assert_eq!(open["kind"], 2);
    assert_eq!(open["traceId"], "4bf92f3577b34da6a3ce929d0e0e4736");
    assert_eq!(open["parentSpanId"], "00f067aa0ba902b7");
    assert_eq!(attr(open, "mcp.method.name").as_deref(), Some("tools/call"));
    assert_eq!(
        attr(open, "gen_ai.tool.name").as_deref(),
        Some("browser_open")
    );
    assert_eq!(
        attr(open, "gen_ai.operation.name").as_deref(),
        Some("execute_tool")
    );
    assert_eq!(
        attr(open, "mcp.protocol.version").as_deref(),
        Some("2025-06-18")
    );
    assert_eq!(attr(open, "network.transport").as_deref(), Some("pipe"));
    assert_eq!(
        attr(open, "pageon.url.origin").as_deref(),
        Some("https://shop.test")
    );
    assert_eq!(open["status"]["code"], 0);
    // A tool error: its own trace, error.type tool_error, status ERROR.
    assert_ne!(click["traceId"], open["traceId"]);
    assert!(click.get("parentSpanId").is_none());
    assert_eq!(attr(click, "error.type").as_deref(), Some("tool_error"));
    assert_eq!(click["status"]["code"], 2);
    // No arguments, results or page text.
    let all = serde_json::to_string(&spans).unwrap_or_default();
    assert!(
        !all.contains("Sign in") && !all.contains("arguments") && !all.contains("Buy"),
        "{all}"
    );
}

#[test]
fn an_absent_collector_costs_tool_calls_nothing() {
    let rec = shop();
    // Nothing listens on this port: export fails in the background.
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .map(|a| a.port())
        .unwrap_or_else(|e| panic!("{e}"));
    let mut s = Server::start(&rec, &["--otlp", &format!("http://127.0.0.1:{port}")], &[]);
    s.init("2025-06-18");
    let r = s.call("browser_open", json!({"url": "https://shop.test/"}));
    assert!(text(&r).starts_with("ok open"), "{r}");
    let r = s.call("browser_observe", json!({}));
    assert!(r["isError"] != true, "{r}");
}

#[test]
fn caller_names_change_guidance_only() {
    let rec = file(
        "caller-guidance",
        &site(vec![html(
            "https://g.test/",
            "<button onclick=\"setTimeout(()=>document.body.textContent='done',1500)\">Go</button>",
        )]),
    );
    for (name, open, files, wait) in [
        (
            "pageon-cli",
            "browser_open",
            "ask the user to start the server with --allow-files",
            "browser_wait {\"ms\": 1500}",
        ),
        (
            "pageon-python",
            "browser.open",
            "Browser(allow_files=True)",
            "tab.wait(1500)",
        ),
        (
            "pageon-typescript",
            "browser.open",
            "new Browser({ allowFiles: true })",
            "tab.wait(1500)",
        ),
    ] {
        let mut s = Server::start(&rec, &[], &[]);
        s.request("initialize",json!({"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":name,"version":"0"}}));
        s.send(&json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
        let empty = s.call("browser_observe", json!({}));
        assert!(
            empty["structuredContent"]["error"]["guidance"]
                .as_str()
                .is_some_and(|g| g.contains(open)),
            "{empty}"
        );
        // The agent cannot grant itself what the operator did not.
        let granted = s.call(
            "browser_open",
            json!({"url":"http://localhost:8767/","grant":true}),
        );
        assert_eq!(kind(&granted), "bad_arguments", "{granted}");
        let local = s.call("browser_open", json!({"url":"http://localhost:8767/"}));
        assert_eq!(local["isError"], true, "{local}");
        let fix = local["structuredContent"]["error"]["guidance"]
            .as_str()
            .unwrap_or_default();
        if name == "pageon-cli" {
            assert!(
                fix.starts_with("ask the user to start the server with --local localhost:PORT")
                    && !fix.contains("allow"),
                "{local}"
            );
        } else {
            assert!(
                fix.contains("Browser(") && fix.contains("\"localhost:PORT\""),
                "{local}"
            );
        }
        let denied = s.call("browser_open", json!({"url":"file:///not-granted"}));
        assert_eq!(denied["isError"], true, "{denied}");
        assert!(
            denied["structuredContent"]["error"]["guidance"]
                .as_str()
                .is_some_and(|g| g.contains(files)),
            "{denied}"
        );
        s.call("browser_open", json!({"url":"https://g.test/"}));
        let r = s.call("browser_click", json!({"ref":"e1"}));
        assert!(
            r["content"][0]["text"]
                .as_str()
                .is_some_and(|text| text.contains(wait)),
            "{r}"
        );
        if name == "pageon-python" {
            for result in [empty, denied, r] {
                assert!(!result.to_string().contains("browser_"), "{result}");
            }
        }
    }
}

#[test]
fn agent_targets_resolve_without_disclosing_the_server_directory() {
    let rec = file(
        "bare-host",
        &site(vec![html("https://g.test/", "<h1>Host</h1>")]),
    );
    for flags in [&[][..], &["--no-sandbox"][..]] {
        let mut s = Server::start(&rec, flags, &[]);
        s.init("2025-11-25");
        for (tool, args) in [
            ("browser_open", json!({"url":"./page.html"})),
            ("browser_tabs", json!({"action":"new", "url":"~/page.html"})),
        ] {
            let denied = s.call(tool, args);
            assert_eq!(denied["isError"], true, "{denied}");
            let message = denied["structuredContent"]["error"]["message"]
                .as_str()
                .unwrap_or_default();
            assert!(
                message.contains("local files are off") && !message.contains("file:///"),
                "{denied}"
            );
        }
        let opened = s.call("browser_open", json!({"url":"g.test"}));
        assert!(
            opened.to_string().contains("https://g.test/") && opened["isError"] != true,
            "{opened}"
        );
        let denied = s.call(
            "browser_tabs",
            json!({"action":"new","url":"localhost:8767"}),
        );
        assert_eq!(denied["isError"], true, "{denied}");
        assert!(
            denied.to_string().contains("--private-network loopback"),
            "{denied}"
        );
    }
}

#[test]
fn markdown_definitions_are_opt_in_and_redacted() {
    let url = "https://shop.test/";
    let rec = file(
        "md-links",
        &log(vec![html(
            url,
            r#"<main><a href="/guide?token=PRIVATE_CREDENTIAL">Guide</a></main>"#,
        )]),
    );
    let mut s = Server::start(&rec, &[], &[]);
    s.init("2025-06-18");
    s.call("browser_open", json!({"url":url}));
    let short = text(&s.call("browser_view", json!({"kind":"markdown"})));
    assert!(
        short.contains("[Guide][e1]") && !short.contains("token="),
        "{short}"
    );
    let full = text(&s.call("browser_view", json!({"kind":"markdown","links":true})));
    assert!(
        full.contains("[e1]: https://shop.test/guide?token=[redacted]")
            && !full.contains("PRIVATE_CREDENTIAL"),
        "{full}"
    );
    for args in [
        json!({"kind":"text","links":true}),
        json!({"kind":"markdown","links":"yes"}),
    ] {
        let r = s.request(
            "tools/call",
            json!({"name":"browser_view","arguments":args}),
        );
        assert_eq!(kind(&r["result"]), "bad_arguments", "{r}");
    }
}

#[test]
fn find_distinguishes_numbers_refs_and_real_names() {
    let url = "https://shop.test/";
    let rec = file(
        "find-numbers",
        &log(vec![html(
            url,
            r#"<main><button>Item 70</button><button disabled>Item 7</button><button>e42</button></main>"#,
        )]),
    );
    let mut s = Server::start(&rec, &[], &[]);
    s.init("2025-06-18");
    s.call("browser_open", json!({"url":url}));
    let mut search = |q: &str| text(&s.call("browser_find", json!({"query":q})));
    let out = search("7");
    assert!(
        out.contains("named by all words")
            && out.lines().nth(1) == Some("button e2 \"Item 7\" disabled"),
        "{out}"
    );
    assert!(search("e2").contains("no match; e2 is a ref"));
    assert!(search("e42").contains("button e3 \"e42\""));
}

#[test]
fn permissions_are_private_to_tab_list() {
    let rec = shop();
    for (flags, mode, count) in [
        (vec![], "offline", 0),
        (vec!["--read-origin", "https://marker.test"], "scoped", 1),
        (vec!["--deny-network"], "denied", 0),
    ] {
        let mut s = Server::start(&rec, &flags, &[]);
        s.init("2025-11-25");
        let discovery = s.request("tools/list", json!({})).to_string();
        assert!(!discovery.contains("marker.test") && !discovery.contains("read_only_count"));
        let result = s.call("browser_tabs", json!({"action":"list"}));
        let p = &result["structuredContent"]["permissions"];
        assert_eq!(p["mode"], mode, "{result}");
        assert!(
            text(&result).contains(&format!("permissions {p}")),
            "{result}"
        );
        assert_eq!(p["read_only_count"], count);
        assert_eq!(p["read_write_count"], 0);
        assert_eq!(p["approver"], false);
        assert!(!result.to_string().contains("marker.test"));
    }
}

#[test]
fn replaced_controls_require_explicit_reselection() {
    let url = "https://shop.test/";
    let rec = file(
        "reselect",
        &site(vec![html(
            url,
            r#"
        <div id="rows"><button>Edit</button></div><button id="swap">Swap</button>
        <script>
        document.getElementById('swap').onclick = () => {
            document.getElementById('rows').innerHTML = '<button>Edit</button><button>Edit</button><input hidden value="PRIVATE_MARKER">';
        };
        </script>"#,
        )]),
    );
    for budget in ["64", "4000"] {
        for sandbox in [true, false] {
            let extra: &[&str] = if sandbox { &[] } else { &["--no-sandbox"] };
            let mut s = Server::start(&rec, &[extra, &["--budget", budget]].concat(), &[]);
            s.init("2025-11-25");
            let view = text(&s.call("browser_open", json!({"url":url})));
            let old = find(&view, "button", "Edit");
            let swap = find(&view, "button", "Swap");
            s.call("browser_click", json!({"ref":swap}));
            s.call("browser_observe", json!({"full":true}));
            for (reference, kind) in [(old.as_str(), "ambiguous_ref"), ("e999", "unknown_ref")] {
                let error = s.call("browser_click", json!({"ref":reference}));
                assert_eq!(error["structuredContent"]["error"]["kind"], kind, "{error}");
                assert!(!error.to_string().contains("PRIVATE_MARKER"));
                if kind == "ambiguous_ref" {
                    let guidance = error["structuredContent"]["error"]["guidance"]
                        .as_str()
                        .unwrap();
                    assert!(guidance.contains("button \"Edit\": e3, e4"), "{error}");
                    assert!(
                        pageon_agent::count_tokens(guidance) <= budget.parse::<usize>().unwrap()
                    );
                }
            }
        }
    }
}

#[test]
fn request_ceiling_reports_only_the_terminal_call() {
    for use_modern in [false, true] {
        let mut server = Server::start(&shop(), &["--max-requests", "0"], &[]);
        if !use_modern {
            server.init("2025-06-18");
        }
        let mut params =
            json!({"name":"browser_open","arguments":{"url":"https://shop.test/private-marker"}});
        if use_modern {
            params["_meta"] = modern(json!({}));
        }
        let reply = server.request("tools/call", params.clone());
        let result = &reply["result"];
        assert_eq!(result["isError"], true, "{reply}");
        assert_eq!(
            result["structuredContent"]["error"]["kind"],
            "sandbox_stopped"
        );
        assert_eq!(
            result["structuredContent"]["sandbox_stop"],
            json!({
                "kind":"request_limit","usage":{"requests":0,"payload_bytes":0},"dispatch":"none"
            })
        );
        assert!(!reply.to_string().contains("private-marker"), "{reply}");
        if use_modern {
            assert_eq!(result["resultType"], "complete");
        }
        params["name"] = json!("browser_tabs");
        params["arguments"] = json!({"action":"usage"});
        for _ in 0..2 {
            let read = server.request("tools/call", params.clone());
            let sc = &read["result"]["structuredContent"];
            assert_eq!(sc["usage"]["state"], "stopped", "{read}");
            assert_eq!(
                sc["usage"]["sandbox_stop"],
                result["structuredContent"]["sandbox_stop"]
            );
            assert!(sc.get("sandbox_stop").is_none());
            assert!(!read.to_string().contains("private-marker"));
        }
        params["name"] = json!("browser_receipt");
        params["arguments"] = json!({"id":"missing"});
        let later = server.request("tools/call", params);
        assert!(
            later["result"]["structuredContent"]
                .get("sandbox_stop")
                .is_none()
        );
    }
}

/// The process of a page that ends takes its tabs with it, not the session.
#[test]
#[cfg(unix)]
fn a_session_goes_on_after_its_process_ended() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state.json");
    after_the_end(&[], "a sign-in may be gone", false);
    let saved = ["--save-state", state.to_str().unwrap()];
    after_the_end(&saved, "cookies and storage are as last saved", true);
}

/// Whether a cookie of the page `stays` when its process ends.
#[cfg(unix)]
fn after_the_end(extra: &[&str], told: &str, stays: bool) {
    let page = "<h1>Shop</h1><script>document.write('<p>has ' + document.cookie + '</p>');\
        document.cookie = 'sid=k7'</script>";
    let visit = || html("https://shop.test/", page);
    let rec = file("goes-on", &site(vec![visit(), visit(), visit()]));
    let mut s = Server::start(&rec, extra, &[]);
    s.init("2025-06-18");
    let open = json!({"url": "https://shop.test/"});
    let first = s.call("browser_open", open.clone());
    assert_ne!(first["isError"], true, "{first}");
    let list = Command::new("ps")
        .args(["-A", "-o", "pid=,ppid="])
        .output()
        .unwrap();
    let own = s.child.id().to_string();
    let pids: Vec<String> = String::from_utf8_lossy(&list.stdout)
        .lines()
        .filter_map(|l| {
            let (pid, parent) = l.trim().split_once(char::is_whitespace)?;
            (parent.trim() == own).then(|| pid.to_string())
        })
        .collect();
    assert_eq!(pids.len(), 1, "{pids:?}");
    assert!(
        Command::new("kill")
            .args(["-9", &pids[0]])
            .status()
            .unwrap()
            .success()
    );
    let gone = s.call("browser_observe", json!({}));
    assert_eq!(kind(&gone), "sandbox_stopped", "{gone}");
    assert!(text(&gone).contains("browser_open"), "{gone}");
    let again = s.call("browser_open", open.clone());
    assert_ne!(again["isError"], true, "{again}");
    let note = "note: the process of the last page ended, so this is a new one: 1 tab(s) closed";
    assert!(text(&again).contains(note), "{again}");
    assert!(text(&again).contains(told), "{again}");
    assert_eq!(text(&again).contains("has sid=k7"), stays, "{again}");
    let seen = s.call("browser_observe", json!({"full": true}));
    assert_ne!(seen["isError"], true, "{seen}");
    let third = s.call("browser_open", open);
    assert!(!text(&third).contains("note: the process"), "{third}");
}

#[test]
fn payload_ceiling_is_independent_of_request_count() {
    let rec = file(
        "mcp-payload",
        &site(vec![html("https://shop.test/", "PRIVATE_BODY")]),
    );
    for use_modern in [false, true] {
        let mut server = Server::start(
            &rec,
            &["--max-payload-bytes", "0", "--max-requests", "100"],
            &[],
        );
        let mut params = json!({"name":"browser_open","arguments":{"url":"https://shop.test/"}});
        if use_modern {
            params["_meta"] = modern(json!({}));
        } else {
            server.init("2025-06-18");
        }
        let reply = server.request("tools/call", params);
        let result = &reply["result"];
        assert_eq!(result["isError"], true, "{reply}");
        let report = &result["structuredContent"]["sandbox_stop"];
        assert_eq!(report["kind"], "payload_limit", "{reply}");
        assert_eq!(report["usage"]["payload_bytes"], 0);
        assert_eq!(report["dispatch"], "none");
        assert!(!reply.to_string().contains("PRIVATE_BODY"));
    }
}

#[test]
fn usage_only_returns_broker_counters() {
    let url = "https://shop.test/private-marker";
    let rec = file("usage-private", &site(vec![html(url, "☕")]));
    for sandbox in [true, false] {
        let extra: &[&str] = if sandbox {
            &["--max-payload-bytes", "3"]
        } else {
            &["--no-sandbox"]
        };
        let mut s = Server::start(&rec, extra, &[]);
        s.init("2025-06-18");
        let open = s.request(
            "tools/call",
            json!({"name":"browser_open","arguments":{"url":url}}),
        );
        assert_ne!(open["result"]["isError"], true, "{open}");
        let query = json!({"name":"browser_tabs","arguments":{"action":"usage"}});
        for key in ["url", "tab", "expect", "other"] {
            let mut bad = query.clone();
            bad["arguments"][key] = json!(["see \"private-marker\""]);
            let r = s.request("tools/call", bad);
            assert!(
                ["bad_arguments", "bad_expectation"].contains(&kind(&r["result"])),
                "{r}"
            );
            assert!(!r.to_string().contains("private-marker"));
        }
        let r = s.request("tools/call", query);
        let sc = &r["result"]["structuredContent"];
        let expected = if sandbox {
            json!({"state":"active","requests":{"used":1,"limit":null},"payload_bytes":{"used":3,"limit":3},"socket_bytes":0})
        } else {
            json!({"state":"unavailable"})
        };
        assert_eq!(sc["usage"], expected, "{r}");
        assert!(sc.get("tab").is_none() && sc.get("receipt").is_none());
        assert!(!r.to_string().contains("private-marker") && !r.to_string().contains('☕'));
    }
}

#[test]
fn crawling_through_mcp() {
    let words =
        "Zebra notes on configuring the deployment, with enough words to be a page. ".repeat(6);
    let rec = file(
        "mcp-crawl",
        &site(vec![
            page(
                "https://docs.test/robots.txt",
                404,
                &[("content-type", "text/plain")],
                "",
            ),
            html(
                "https://docs.test/guide/",
                &format!(
                    "<title>Guide</title><p>{words}</p><a href=/guide/a>A</a><a href=/guide/b>B</a><a href=https://other.test/x>x</a>"
                ),
            ),
            html(
                "https://docs.test/guide/a",
                &format!("<title>A</title><p>A. {words}</p>"),
            ),
            html(
                "https://docs.test/guide/b",
                &format!("<title>B</title><p>B. {words}</p>"),
            ),
        ]),
    );
    let dir = std::env::temp_dir().join(format!("pageon-mcp-crawl-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let d = dir.to_string_lossy().into_owned();
    let mut s = Server::start(
        &rec,
        &[
            "--crawl-dir",
            &d,
            "--read-origin",
            "https://docs.test",
            "--tools",
            "core,crawl",
        ],
        &[],
    );
    s.init("2025-06-18");
    s.send(
        &json!({"jsonrpc": "2.0", "id": 900, "method": "tools/call", "params": {
            "name": "browser_crawl",
            "arguments": {"url": "https://docs.test/guide/"},
            "_meta": {"progressToken": "crawl-1"}
        }}),
    );
    let mut notes = Vec::new();
    let r = loop {
        let m = s.recv();
        if m["id"] == 900 {
            break m["result"].clone();
        }
        notes.push(m);
    };
    // The host names the directory, so it may not name another one.
    for url in ["http://../", "http://./", "../guide"] {
        let refused = s.call("browser_crawl", json!({"url": url}));
        assert_eq!(refused["isError"], true, "{url}: {refused}");
    }
    assert!(!dir.with_file_name("crawl.json").exists() && !dir.join("crawl.json").exists());
    assert!(r.get("isError").is_none(), "{r}");
    let crawl = &r["structuredContent"]["crawl"];
    assert_eq!(crawl["saved"], 3, "{r}");
    assert_eq!(crawl["skipped"]["outside"], 1, "{r}");
    let t = text(&r);
    assert!(!t.contains("Zebra"), "no page text in the reply: {t}");
    assert!(t.contains("untrusted"), "{t}");
    let reply = r.to_string();
    assert!(pageon_agent::count_tokens(&reply) < 2_000, "{reply}");
    assert!(dir.join("docs.test/pages/guide/a.md").exists());
    assert!(
        notes.iter().any(|n| n["method"] == "notifications/progress"
            && n["params"]["progressToken"] == "crawl-1"),
        "{notes:?}"
    );
    // The model never chooses a path, and the server's origins bind crawls.
    let r = s.call(
        "browser_crawl",
        json!({"url": "https://docs.test/guide/", "out": "/tmp/x"}),
    );
    assert_eq!(r["isError"], true, "{r}");
    let r = s.call("browser_crawl", json!({"url": "https://other.test/"}));
    assert_eq!(r["isError"], true, "{r}");
    assert!(text(&r).contains("--read-origin"), "{}", text(&r));
    // Map lists without loading.
    let r = s.call(
        "browser_crawl",
        json!({"url": "https://docs.test/guide/", "map": true}),
    );
    assert_eq!(r["structuredContent"]["urls"][0]["found"], "start", "{r}");
    let t = text(&r);
    let (head, urls) = t.split_once("<page-data ").unwrap_or_default();
    assert!(
        head.contains("URLs found") && !head.contains("https://docs.test/guide/a"),
        "{t}"
    );
    for u in r["structuredContent"]["urls"]
        .as_array()
        .into_iter()
        .flatten()
    {
        assert!(urls.contains(u["url"].as_str().unwrap_or("?")), "{t}");
    }
    // A query ranks what was saved; the reply names files, never page text.
    let r = s.call(
        "browser_crawl",
        json!({"url": "https://docs.test/guide/", "query": "zebra deployment"}),
    );
    assert!(r.get("isError").is_none(), "{r}");
    let top = r["structuredContent"]["crawl"]["top"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(!top.is_empty(), "{r}");
    let t = text(&r);
    assert!(t.contains("best matches"), "{t}");
    assert!(!t.contains("Zebra"), "{t}");
    assert!(pageon_agent::count_tokens(&r.to_string()) < 2_000, "{r}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// `--local` opens one app of this machine, and nothing else of it.
#[test]
fn a_local_server_reaches_one_app() {
    let rec = file(
        "mcp-local",
        &site(vec![
            html("http://localhost:3000/", "<title>App</title><p>mine</p>"),
            html(
                "http://localhost:4000/",
                "<title>Other</title><p>not mine</p>",
            ),
        ]),
    );
    let mut s = Server::start(&rec, &["--local", "localhost:3000"], &[]);
    s.init("2025-11-25");
    let r = s.call("browser_open", json!({"url": "localhost:3000"}));
    assert!(text(&r).contains("mine"), "{r}");
    let r = s.call("browser_open", json!({"url": "localhost:4000"}));
    assert_eq!(r["isError"], true, "{r}");
    assert!(!text(&r).contains("not mine"), "{r}");
    for command in ["mcp", "cdp"] {
        for address in ["example.com", "192.168.0.1", "http://user@localhost:3000"] {
            let out = Command::new(env!("CARGO_BIN_EXE_pageon"))
                .args([command, "--local", address])
                .stdin(Stdio::null())
                .output()
                .unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(out.status.code(), Some(2), "{command} {address}");
        }
    }
}

/// A second `open` is a step of the workflow, not the end of it.
#[test]
fn a_workflow_holds_a_second_open() {
    let mut s = Server::start(&shop(), &["--tools", "core,workflow"], &[]);
    s.init("2025-11-25");
    s.call("browser_open", json!({"url": "https://shop.test/"}));
    s.call("browser_open", json!({"url": "https://shop.test/login"}));
    let r = s.call("browser_workflow_save", json!({}));
    let said = text(&r);
    assert!(
        said.starts_with("workflow: 1 steps from https://shop.test/")
            && said.contains("goto https://shop.test/login"),
        "{said}"
    );
}

/// Every tool fails in one shape, and says what happened.
#[test]
fn errors_have_one_shape() {
    let mut s = Server::start(&shop(), &["--tools", "all"], &[]);
    s.init("2025-11-25");
    s.call("browser_open", json!({"url": "https://shop.test/"}));
    let back = s.call("browser_back", json!({}));
    assert_eq!(kind(&back), "no_history", "{back}");
    assert!(text(&back).contains("there is no earlier page in this tab"));
    let ahead = s.call("browser_lookahead", json!({"actions": ["click e99"]}));
    assert_eq!(
        (kind(&ahead), &ahead["isError"]),
        ("unknown_ref", &Value::Null),
        "a predicted failure is an answer: {ahead}"
    );
    let error = &ahead["structuredContent"]["error"];
    assert!(
        error["message"].is_string() && error["guidance"].is_string(),
        "{ahead}"
    );
    // `scroll` alone goes down, as on the command line.
    assert_eq!(s.call("browser_scroll", json!({}))["isError"], Value::Null);
    // What is no address is not called a file that exists.
    let none = text(&s.call("browser_open", json!({"url": "example"})));
    assert!(
        none.contains("\"example\" is not a web address") && none.contains("https://HOST"),
        "{none}"
    );
}

/// A page longer than the budget is read to its end with `from`.
#[test]
fn a_long_page_is_read_in_parts() {
    let body: String = (0..600)
        .map(|i| format!("<p>Line {i} of the page</p>"))
        .collect();
    let rec = file(
        "mcp-long",
        &site(vec![html(
            "https://long.test/",
            &format!("<main>{body}</main>"),
        )]),
    );
    let mut s = Server::start(&rec, &["--budget", "1000"], &[]);
    s.init("2025-11-25");
    s.call("browser_open", json!({"url": "https://long.test/"}));
    for kind in ["markdown", "text"] {
        let (mut from, mut lines) = (0, Vec::new());
        loop {
            let r = s.call("browser_view", json!({"kind": kind, "from": from}));
            let view = r["structuredContent"]["view"].as_str().unwrap_or_default();
            let own = view.lines().filter(|l| l.starts_with("Line "));
            lines.extend(own.map(str::to_owned));
            match view.rsplit_once(" % of the text is left: from ") {
                Some((_, n)) => from = n.parse().unwrap_or_else(|e| panic!("{e}: {n:?}")),
                None => break,
            }
        }
        let want: Vec<String> = (0..600).map(|i| format!("Line {i} of the page")).collect();
        assert_eq!(lines, want, "{kind}");
    }
    let r = s.call("browser_view", json!({"kind": "errors", "from": 3}));
    assert_eq!(kind(&r), "bad_arguments", "{r}");
}

/// The structured data of a page fits the budget of the server, as every view.
#[test]
fn page_data_follows_the_budget() {
    let items: String = (0..400)
        .map(|i| format!(r#"{{"@type":"Product","name":"Product number {i}"}},"#))
        .collect();
    let page = format!(
        r#"<h1>Shop</h1><script type="application/ld+json">[{}]</script>"#,
        items.trim_end_matches(',')
    );
    let rec = file("mcp-data", &site(vec![html("https://long.test/", &page)]));
    let size = |budget: &str| {
        let mut s = Server::start(&rec, &["--budget", budget], &[]);
        s.init("2025-11-25");
        s.call("browser_open", json!({"url": "https://long.test/"}));
        text(&s.call("browser_view", json!({"kind": "data"}))).len()
    };
    let (small, large) = (size("500"), size("20000"));
    assert!(small < 4_000 && large > 15_000, "{small} {large}");
}

/// The server ends with its client, also while it waits for a person.
#[test]
fn a_takeover_ends_with_its_client() {
    let mut s = Server::start(&shop(), &[], &[]);
    s.init("2025-06-18");
    s.call("browser_open", json!({"url": "https://shop.test/"}));
    s.send(
        &json!({"jsonrpc": "2.0", "id": 9, "method": "tools/call", "params": {
        "name": "browser_takeover", "arguments": {"reason": "a test"},
        "_meta": {"progressToken": "p"}}}),
    );
    // The person was asked: the server waits now.
    assert_eq!(s.recv()["method"], "notifications/progress");
    let closed = std::mem::replace(&mut s.input, spare_input());
    drop(closed);
    for _ in 0..100 {
        if s.child
            .try_wait()
            .unwrap_or_else(|e| panic!("{e}"))
            .is_some()
        {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    panic!("the server still waits");
}

/// The input of a process that has ended.
fn spare_input() -> ChildStdin {
    let mut child = Command::new("true")
        .stdin(Stdio::piped())
        .spawn()
        .unwrap_or_else(|e| panic!("{e}"));
    let input = child.stdin.take().unwrap_or_else(|| panic!("stdin"));
    let _ = child.wait();
    input
}

/// `pageon/tools`: the tools a client library hands to a model, whatever set this server lists.
#[test]
fn a_client_library_gets_the_tools_for_a_model() {
    let mut s = Server::start(&shop(), &[], &[]);
    let mut names = |set: Value| -> Vec<String> {
        s.request("pageon/tools", set)["result"]["tools"]
            .as_array()
            .unwrap_or_else(|| panic!("tools"))
            .iter()
            .map(|t| t["name"].as_str().unwrap_or_default().to_string())
            .collect()
    };
    let core = names(json!({}));
    assert!(core.contains(&"browser_click".into()) && !core.contains(&"browser_crawl".into()));
    assert!(
        !core.contains(&"browser_screenshot".into()),
        "its reply is an image"
    );
    assert_eq!(names(json!({"set": "browser_crawl"})), ["browser_crawl"]);
    let e = s.request("pageon/tools", json!({"set": "nope"}));
    assert_eq!(e["error"]["code"], -32602, "{e}");
}

/// SR-005 of spec 193: the state follows the session as whole, private files, and only when it
/// changed; a session that is stopped hard keeps its sign-in.
#[cfg(unix)]
#[test]
fn the_state_file_follows_the_session() {
    use std::os::unix::fs::MetadataExt as _;
    let page_html = "<p id=out></p><button onclick=\"const r = indexedDB.open('app', 1);
        r.onupgradeneeded = () => r.result.createObjectStore('users', { keyPath: 'id' });
        r.onsuccess = () => r.result.transaction('users', 'readwrite').objectStore('users').put({ id: 'me', token: 'signed-in' })\">Sign in</button>
      <button onclick=\"out.textContent = 'looked'\">Look</button>";
    let headers = [("content-type", "text/html")];
    let mut l = log(vec![page("https://app.test/", 200, &headers, page_html)]);
    l.clock = (0..64).collect();
    l.random = vec![1; 16];
    let rec = file("state-file", &l);
    let state = rec.with_extension("state");
    let (mut child, url) = http_server(&rec, &["--save-state", &state.to_string_lossy()]);
    let call = |id, name: &str, arguments: Value| {
        let params = json!({"name": name, "arguments": arguments});
        let (st, _, body) = rpc(&url, id, "tools/call", params);
        assert_eq!(st, 200, "{body}");
        // The next answer comes after the file: one call is served at a time.
        rpc(&url, 100 + id, "server/discover", json!({}));
        let text = std::fs::read_to_string(&state).unwrap_or_default();
        (
            body,
            text,
            std::fs::metadata(&state)
                .ok()
                .map(|m| (m.ino(), m.mode() & 0o777)),
        )
    };
    call(1, "browser_open", json!({"url": "https://app.test/"}));
    let (_, text, before) = call(2, "browser_click", json!({"ref": "e1"}));
    let saved = pageon::StorageState::from_json(&text).unwrap_or_else(|e| panic!("{e}: {text}"));
    assert_eq!(saved.origins[0].indexed_db[0].name, "app");
    assert!(text.contains("signed-in"), "{text}");
    assert_eq!(before.map(|b| b.1), Some(0o600));
    let (body, _, after) = call(3, "browser_click", json!({"ref": "e2"}));
    assert!(body.contains("looked"), "{body}");
    assert_eq!(before, after, "nothing changed, and the file was written");
    let _ = child.kill();
    let _ = child.wait();
    let text = std::fs::read_to_string(&state).unwrap_or_default();
    assert_eq!(pageon::StorageState::from_json(&text).ok(), Some(saved));
}

/// Another click goes through the checks of a plain one.
#[test]
fn another_click_is_checked_like_a_plain_one() {
    let rec = file(
        "mcp-clicks",
        &site(vec![html(
            "https://a.test/",
            "<div style=\"position:relative;height:40px\"><button id=under>Under</button>\
             <div style=\"position:absolute;top:0;left:0;width:300px;height:40px\">Notice</div></div>\
             <button id=free>Free</button><p id=out>-</p><script>\
             for (const e of [under, free]) { e.onclick = () => out.textContent = 'click ' + e.id;\
             e.oncontextmenu = () => out.textContent = 'menu of ' + e.id }</script>",
        )]),
    );
    let mut s = Server::start(&rec, &[], &[]);
    s.init("2025-06-18");
    s.call("browser_open", json!({"url": "https://a.test/"}));
    let r = s.call(
        "browser_click",
        json!({"ref": "button \"Under\"", "how": "right"}),
    );
    assert!(text(&r).contains("covered"), "{r}");
    let r = s.call(
        "browser_click",
        json!({"ref": "button \"Free\"", "how": "twice"}),
    );
    assert_eq!(kind(&r), "invalid_arguments", "{r}");
    assert!(text(&r).contains("double"), "{r}");
    let r = s.call("browser_view", json!({"kind": "markdown"}));
    assert!(
        !text(&r).contains("menu of") && !text(&r).contains("click "),
        "{r}"
    );
    let r = s.call(
        "browser_click",
        json!({"ref": "button \"Free\"", "how": "right"}),
    );
    assert!(text(&r).contains("menu of free"), "{r}");
}
