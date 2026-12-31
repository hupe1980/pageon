//! What a model is given: one form of each reply, whole in itself; checks that see what passed;
//! files told by name and size.

mod common;

use common::*;
use pageon::verify::{Expect, check, wait_for};
use pageon::{LoadOptions, Outcome, Recording, Replay, Session, Tab};
use serde_json::{Value, json};

const SHOP: &str = "<title>Shop</title><h1>Lamps</h1><a href=/two>Two</a><button onclick=\"t.textContent='Saved'\">Save</button><p id=t></p>";

fn shop() -> pageon_env::Log {
    site(vec![
        html("https://shop.test/", SHOP),
        html("https://shop.test/two", "<title>Two</title><h1>Second</h1>"),
    ])
}

/// The replies of `pageon mcp` in this process to these tool calls.
fn replies<E: pageon_env::Env>(env: E, structured: bool, calls: &[(&str, Value)]) -> Vec<Value> {
    let mut input = json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
        "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "client", "version": "0"}}})
    .to_string();
    for (i, (name, args)) in calls.iter().enumerate() {
        input.push('\n');
        input.push_str(
            &json!({"jsonrpc": "2.0", "id": i + 1, "method": "tools/call", "params": {"name": name, "arguments": args}})
                .to_string(),
        );
    }
    input.push('\n');
    let options = pageon::mcp::McpOptions {
        sandbox: false,
        structured,
        tools: pageon::mcp::Tools::parse("all").unwrap_or_else(|e| panic!("{e}")),
        ..Default::default()
    };
    let out = Written::default();
    pageon::mcp::serve(
        env,
        options,
        std::io::Cursor::new(input.into_bytes()),
        out.clone(),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let out: Vec<Value> = out
        .text()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    out[1..].iter().map(|r| r["result"].clone()).collect()
}

fn text(r: &Value) -> String {
    r["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| c["text"].as_str())
        .collect()
}

#[test]
fn a_model_gets_one_form_with_all_it_needs() {
    let calls = [
        ("browser_open", json!({"url": "https://shop.test/"})),
        ("browser_observe", json!({"full": true})),
        ("browser_find", json!({"query": "save"})),
        ("browser_view", json!({"kind": "markdown"})),
        ("browser_view", json!({"kind": "data"})),
        (
            "browser_click",
            json!({"ref": "e2", "expect": ["see \"Saved\""]}),
        ),
        ("browser_act", json!({"steps": ["click e2"]})),
        ("browser_screenshot", json!({"ref": "e2"})),
        ("browser_tabs", json!({"action": "list"})),
        ("browser_tabs", json!({"action": "usage"})),
        ("browser_click", json!({"ref": "e99"})),
        (
            "browser_click",
            json!({"ref": "e2", "expect": ["nonsense"]}),
        ),
        ("browser_workflow_save", json!({})),
        ("browser_reset", json!({"step": 0})),
        ("browser_receipt", json!({"id": "none"})),
    ];
    let plain = replies(Recording::new(Replay::new(shop())), false, &calls);
    let full = replies(Recording::new(Replay::new(shop())), true, &calls);
    assert_eq!(plain.len(), calls.len());
    for ((call, p), f) in calls.iter().zip(&plain).zip(&full) {
        assert!(p.get("structuredContent").is_none(), "{call:?}: {p}");
        assert!(f["structuredContent"].is_object(), "{call:?}: {f}");
        assert_eq!(p["isError"], f["isError"], "{call:?}");
        assert_eq!(
            p["content"].as_array().map(Vec::len),
            f["content"].as_array().map(Vec::len)
        );
        let t = text(p);
        assert!(!t.is_empty(), "{call:?}");
        // What went wrong and what to do about it.
        let e = &f["structuredContent"]["error"];
        for k in ["message", "guidance"] {
            if let Some(want) = e[k].as_str() {
                assert!(t.contains(want), "{call:?} lacks {k}: {t}");
            }
        }
        if let Some(step) = f["structuredContent"]["step"].as_u64() {
            assert!(t.contains(&format!("step {step}")), "{call:?}: {t}");
        }
    }
    // A picture stays a picture, and a checked action says what was seen.
    assert_eq!(plain[7]["content"][0]["type"], "image");
    assert!(text(&plain[5]).contains("✓ see \"Saved\""), "{}", plain[5]);
}

#[test]
fn a_full_recording_is_told_once() {
    let rec = Recording::new(Replay::new(shop())).with_body_limit(SHOP.len() + 10);
    let r = replies(
        rec,
        false,
        &[
            ("browser_open", json!({"url": "https://shop.test/"})),
            ("browser_open", json!({"url": "https://shop.test/two"})),
            ("browser_observe", json!({"full": true})),
        ],
    );
    let told: Vec<bool> = r
        .iter()
        .map(|r| text(r).contains("recording is full"))
        .collect();
    assert_eq!(told, [false, true, false], "{r:?}");
    assert!(text(&r[1]).contains("Second"), "the page goes on: {}", r[1]);
}

fn go(script: &str, expects: &[&str]) -> Vec<(bool, String)> {
    let session = Session::new(Replay::new(site(vec![html(
        "https://a.test/",
        &format!(
            "<h1>Page</h1><button id=go>Go</button><div id=t></div><script>\
             const show = (s, ms) => {{ t.textContent = s; if (ms) setTimeout(() => t.textContent = '', ms); }};\
             go.onclick = () => {{ {script} }};</script>"
        ),
    )])));
    let mut tab = session
        .open("https://a.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let obs = tab.observe();
    let click = format!("click {}", find(&obs, "button", "Go"));
    let mut outcome = tab
        .act(click.parse().unwrap_or_else(|e| panic!("{e}")))
        .unwrap_or_else(|e| panic!("{e}"));
    let parsed: Vec<Expect> = pageon::verify::parse_all(expects).unwrap_or_else(|e| panic!("{e}"));
    let mut facts = Page(&mut tab);
    wait_for(&parsed, &mut outcome, 5_000, &mut facts);
    parsed
        .iter()
        .zip(expects)
        .map(|(e, w)| {
            let c = check(e, w, Some(&outcome), &mut facts);
            (c.ok, c.evidence)
        })
        .collect()
}

struct Page<'a, 'b>(&'a mut Tab<'b, Replay>);

impl pageon::verify::OpenPage for Page<'_, '_> {
    fn url(&mut self) -> Option<String> {
        Some(self.0.url().to_string())
    }
    fn read(&mut self, read: pageon::Read) -> Result<String, pageon::ActionError> {
        self.0.read(&read)
    }
    fn act(&mut self, action: pageon::Action) -> Result<Outcome, pageon::ActionError> {
        self.0.act(action)
    }
}

#[test]
fn a_message_that_passed_is_not_missed() {
    // Gone when the click returns.
    let r = go("show('Payment failed', 300)", &["no \"failed\""]);
    assert!(!r[0].0 && r[0].1.contains("Payment failed"), "{r:?}");
    let r = go(
        "show('Order saved', 2000)",
        &["see \"saved\"", "no \"failed\"", "gone \"saved\""],
    );
    assert!(r.iter().all(|x| x.0), "{r:?}");
    // Still there: `no` fails and says what waits.
    let r = go("show('Payment failed')", &["no \"failed\""]);
    assert!(!r[0].0 && r[0].1.contains("use gone"), "{r:?}");
    // It comes late, while something else is waited for.
    let r = go(
        "setTimeout(() => show('Payment failed', 300), 1500); setTimeout(() => { document.querySelector('h1').textContent = 'Done' }, 3000)",
        &["see \"Done\"", "no \"failed\""],
    );
    assert!(!r[1].0, "{r:?}");
    // Nothing of the kind.
    let r = go("show('Order saved')", &["no \"failed\"", "see \"saved\""]);
    assert!(r.iter().all(|x| x.0), "{r:?}");
}

#[test]
fn gone_waits_until_it_is_gone() {
    let r = go("show('Loading data', 3000)", &["gone \"Loading data\""]);
    assert!(r[0].0, "{r:?}");
    let r = go("show('Loading data')", &["gone \"Loading data\""]);
    assert!(!r[0].0, "{r:?}");
}

/// A program for a shell gets a file by name and size, not its bytes.
#[test]
fn a_file_is_told_not_poured_out() {
    let dir = std::env::temp_dir().join(format!("pgs-given-{}", std::process::id()));
    let log = site(vec![
        html("https://a.test/", "<a href=/f download=plan.bin>Get</a>"),
        page(
            "https://a.test/f",
            200,
            &[("content-type", "application/octet-stream")],
            &"x".repeat(5000),
        ),
    ]);
    let rec = file("given-file", &log);
    let run = |args: &[&str]| {
        let o = std::process::Command::new(env!("CARGO_BIN_EXE_pageon"))
            .args(args)
            .env("PAGEON_SESSIONS", &dir)
            .env_remove("PAGEON_SESSION")
            .output()
            .unwrap_or_else(|e| panic!("{e}"));
        String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr)
    };
    run(&[
        "open",
        "https://a.test/",
        "--replay",
        &rec.to_string_lossy(),
    ]);
    let reply = run(&["click", "e1", "--json"]);
    run(&["close"]);
    let v: Value = serde_json::from_str(reply.trim()).unwrap_or_else(|e| panic!("{e}: {reply}"));
    let d = &v["outcome"]["downloads"][0];
    assert_eq!(d["size"], 5000, "{reply}");
    assert_eq!(d["filename"], "plan.bin");
    assert!(d.get("bytes").is_none() && reply.len() < 2_000, "{reply}");
    let _ = std::fs::remove_dir_all(&dir);
}
