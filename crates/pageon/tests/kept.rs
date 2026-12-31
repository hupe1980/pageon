//! Files a session leaves: downloads in the operator's folder and where the caller wants them.
#![cfg(unix)]

mod common;

use std::io::Write as _;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use common::*;
use serde_json::{Value, json};

/// A shop whose names for files are not to be trusted.
fn shop(name: &str) -> PathBuf {
    let get = |url: &str, disposition: &str, body: &str| {
        let headers = [
            ("content-type", "application/octet-stream"),
            ("content-disposition", disposition),
        ];
        page(url, 200, &headers, body)
    };
    let log = site(vec![
        html(
            "https://shop.test/",
            "<a href=/invoice>Invoice</a> <a href=/odd>Odd</a>",
        ),
        get(
            "https://shop.test/invoice",
            "attachment; filename=invoice.pdf",
            "%PDF one",
        ),
        get(
            "https://shop.test/invoice",
            "attachment; filename=invoice.pdf",
            "%PDF one",
        ),
        get(
            "https://shop.test/odd",
            "attachment; filename=\"../../.profile\"",
            "evil",
        ),
    ]);
    file(name, &log)
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn names(dir: &Path) -> Vec<String> {
    let all = std::fs::read_dir(dir).unwrap_or_else(|e| panic!("{e}"));
    let mut names: Vec<_> = all
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// The results of `messages` sent to `pageon mcp`.
fn mcp(cwd: &Path, rec: &Path, extra: &[&str], messages: &[(&str, Value)]) -> Vec<Value> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_pageon"))
        .args(["mcp", "--replay"])
        .arg(rec)
        .args(extra)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap_or_else(|e| panic!("{e}"));
    let mut input = child.stdin.take().unwrap_or_else(|| panic!("stdin"));
    let start = json!({"protocolVersion": "2025-11-25", "capabilities": {},
        "clientInfo": {"name": "test", "version": "0"}});
    for (id, (method, params)) in [("initialize", start)].iter().chain(messages).enumerate() {
        let msg = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        writeln!(input, "{msg}").unwrap_or_else(|e| panic!("{e}"));
    }
    drop(input);
    let out = child.wait_with_output().unwrap_or_else(|e| panic!("{e}"));
    let replies = String::from_utf8_lossy(&out.stdout).into_owned();
    let replies = replies.lines().skip(1);
    replies
        .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("{e}: {l}")))
        .collect()
}

fn call(tool: &str, args: Value) -> (&'static str, Value) {
    ("tools/call", json!({"name": tool, "arguments": args}))
}

/// SR-001, SR-002: a download is a private file in the operator's folder, under a name that
/// stays there and takes no other file's place, and the reply names it.
#[test]
fn downloads_go_to_the_operators_folder() {
    let rec = shop("kept-folder");
    let tmp = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
    let dir = tmp.path().join("in/here");
    let replies = mcp(
        tmp.path(),
        &rec,
        &["--structured", "--downloads", &dir.to_string_lossy()],
        &[
            call("browser_open", json!({"url": "https://shop.test/"})),
            call("browser_click", json!({"ref": "e1"})),
            call("browser_click", json!({"ref": "e1"})),
            call("browser_click", json!({"ref": "e2"})),
            call("browser_reset", json!({"step": 1})),
        ],
    );
    assert_eq!(names(&dir), ["invoice (1).pdf", "invoice.pdf", "profile"]);
    assert_eq!(names(tmp.path()), ["in"]);
    let invoice = dir.canonicalize().unwrap_or_default().join("invoice.pdf");
    assert_eq!(read(&invoice), "%PDF one");
    let mode = |p: &Path| std::fs::metadata(p).map_or(0, |m| m.permissions().mode() & 0o777);
    assert_eq!((mode(&invoice), mode(&dir)), (0o600, 0o700));
    let first = &replies[1]["result"];
    let told = format!("saved download:1 as \"{}\"", invoice.display());
    let text = first["content"][0]["text"].as_str().unwrap_or_default();
    assert!(text.contains(&told), "{text}");
    let d = &first["structuredContent"]["outcome"]["downloads"][0];
    assert_eq!(d["path"], json!(invoice), "{d}");
    assert_eq!((&d["size"], &d["bytes"]), (&json!(8), &Value::Null), "{d}");
    assert!(replies[4]["result"]["isError"] != true, "{}", replies[4]);
}

/// A vendor toolset's click names the file too.
#[test]
fn a_toolset_names_the_file() {
    let rec = shop("kept-toolset");
    let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
    let click = json!({"toolset": "browser_toolset_20260801", "calls": [{
        "type": "tool_use", "id": "t1", "toolset_name": "browser", "name": "left_click",
        "input": {"target": {"type": "ref", "ref": "e1"}}}]});
    let replies = mcp(
        dir.path(),
        &rec,
        &["--downloads", &dir.path().to_string_lossy()],
        &[
            call("browser_open", json!({"url": "https://shop.test/"})),
            ("pageon/toolset/run", click),
        ],
    );
    let text = replies[1].to_string();
    assert!(text.contains("saved download:1 as"), "{text}");
    assert_eq!(names(dir.path()), ["invoice.pdf"]);
}

/// Without the option nothing is written, and only the caller's program gets the bytes.
#[test]
fn nothing_is_written_unasked() {
    let rec = shop("kept-unasked");
    let here = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
    let replies = mcp(
        here.path(),
        &rec,
        &[],
        &[
            call("browser_open", json!({"url": "https://shop.test/"})),
            call("browser_click", json!({"ref": "e2"})),
            ("pageon/download", json!({"handle": "download:1"})),
            ("pageon/download", json!({"handle": "download:9"})),
        ],
    );
    assert!(!replies[1].to_string().contains("saved"), "{}", replies[1]);
    assert_eq!(
        replies[2]["result"],
        json!({"name": "profile", "content_type": "application/octet-stream", "data": "ZXZpbA=="})
    );
    assert!(names(here.path()).is_empty());
    let why = replies[3]["error"]["message"].as_str().unwrap_or_default();
    assert_eq!(why, "the current tab has no download:9");
}

/// `pageon save` writes where the caller says, and never over a file.
#[test]
fn a_download_is_saved_by_name() {
    let rec = shop("kept-save");
    let sessions = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
    let here = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
    std::fs::set_permissions(sessions.path(), PermissionsExt::from_mode(0o700))
        .unwrap_or_else(|e| panic!("{e}"));
    let run = |args: &[&str]| -> Output {
        Command::new(env!("CARGO_BIN_EXE_pageon"))
            .args(args)
            .current_dir(here.path())
            .env("PAGEON_SESSIONS", sessions.path())
            .env_remove("PAGEON_SESSION")
            .output()
            .unwrap_or_else(|e| panic!("{e}"))
    };
    let said = |o: &Output| {
        String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr)
    };
    run(&[
        "open",
        "https://shop.test/",
        "--replay",
        &rec.to_string_lossy(),
    ]);
    run(&["click", "e1"]);
    let own = run(&["save", "download:1"]);
    let named = run(&["save", "download:1", "other.pdf"]);
    let again = run(&["save", "download:1", "other.pdf"]);
    let none = run(&["save", "download:2"]);
    let fields = run(&["save", "download:1", "--json"]);
    run(&["close"]);
    assert!(said(&own).contains("invoice.pdf (8 B)"), "{}", said(&own));
    assert!(named.status.success(), "{}", said(&named));
    assert_eq!(again.status.code(), Some(3), "{}", said(&again));
    assert!(
        said(&again).contains("the name of a new file"),
        "{}",
        said(&again)
    );
    assert!(said(&none).contains("no download:2"), "{}", said(&none));
    let fields: Value = serde_json::from_slice(&fields.stdout).unwrap_or_default();
    assert_eq!(fields["size"], 8, "{fields}");
    assert_eq!(
        names(here.path()),
        ["invoice (1).pdf", "invoice.pdf", "other.pdf"]
    );
    assert_eq!(read(&here.path().join("other.pdf")), "%PDF one");
}

/// One command that opens, clicks and keeps the file.
#[test]
fn fetch_keeps_a_download() {
    let rec = shop("kept-fetch");
    let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
    let o = Command::new(env!("CARGO_BIN_EXE_pageon"))
        .args([
            "fetch",
            "https://shop.test/",
            "--act",
            "click e1",
            "--replay",
        ])
        .arg(&rec)
        .arg("--downloads")
        .arg(dir.path())
        .output()
        .unwrap_or_else(|e| panic!("{e}"));
    let said = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(
        o.status.success() && said.contains("saved download:1 as"),
        "{said}"
    );
    assert_eq!(names(dir.path()), ["invoice.pdf"]);
}
