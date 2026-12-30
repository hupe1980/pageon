//! Structured data: the page's metadata view and schema extraction, through the library, the
//! CLI and MCP, with refs that act.

mod common;

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use common::*;
use pageon::{LoadOptions, Read, Session};
use serde_json::{Value, json};

const URL: &str = "https://shop.test/catalog";

fn catalog() -> pageon_env::Log {
    let body = std::fs::read_to_string(root().join("bench/fixtures/pages/catalog.html"))
        .unwrap_or_else(|e| panic!("{e}"));
    site(vec![html(URL, &body)])
}

fn schema() -> Value {
    json!({
        "items": "article.product",
        "fields": {
            "name": "h2",
            "sku": {"attr": "data-sku"},
            "price": {"css": ".price", "type": "number"},
            "url": {"css": "a", "type": "url"},
            "add": {"css": "button", "type": "ref"}
        }
    })
}

#[test]
fn extraction_reads_visible_records_with_refs_that_act() {
    let env = pageon::Replay::new(catalog());
    let s = Session::new(&env);
    let mut tab = s
        .open(URL, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let out = tab
        .read(&Read::Extract { schema: schema() })
        .unwrap_or_else(|e| panic!("{e}"));
    let v: Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"));
    let records = v["records"].as_array().unwrap_or_else(|| panic!("{v}"));
    // Item 13 is hidden, so 29 of 30.
    assert_eq!(v["count"], 29, "{v}");
    assert_eq!(records.len(), 29);
    assert!(v.get("stopped").is_none());
    assert!(!records.iter().any(|r| r["sku"] == "SKU-13"));
    assert_eq!(records[0]["name"], "Product 1");
    assert_eq!(records[0]["price"], 1001.5, "comma decimal: {}", records[0]);
    assert_eq!(
        records[1]["price"], 2002.25,
        "point decimal: {}",
        records[1]
    );
    assert_eq!(records[2]["url"], "https://shop.test/products/3");
    let add = records[2]["add"]
        .as_str()
        .unwrap_or_else(|| panic!("{}", records[2]));
    let _ = tab.observe();
    tab.act(
        format!("click {add}")
            .parse()
            .unwrap_or_else(|e| panic!("{e}")),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(text_of(tab.document(), "cart"), "Cart: SKU-03");

    // The data view: description, canonical, feeds and JSON-LD.
    let data = tab
        .read(&Read::Data {
            budget: pageon::Budget::o200k(4000),
        })
        .unwrap_or_else(|e| panic!("{e}"));
    let d: Value = serde_json::from_str(&data).unwrap_or_else(|e| panic!("{e}: {data}"));
    assert_eq!(d["description"], "Thirty products for extraction tests.");
    assert_eq!(d["canonical"], "https://shop.example/catalog");
    assert_eq!(d["feeds"][0]["href"], "https://shop.test/feed.xml", "{d}");
    assert_eq!(d["structured"][0]["@type"], "ItemList", "{d}");
}

#[test]
fn a_bad_schema_is_refused_with_its_path() {
    let env = pageon::Replay::new(catalog());
    let s = Session::new(&env);
    let mut tab = s
        .open(URL, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let e = tab
        .read(&Read::Extract {
            schema: json!({"fields": {"a": {"css": "a[", "type": "text"}}}),
        })
        .err()
        .unwrap_or_else(|| panic!("accepted"));
    assert!(e.to_string().contains("schema.fields.a"), "{e}");
}

fn run(args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_pageon"))
        .args(args)
        .output()
        .unwrap_or_else(|e| panic!("{e}"));
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn fetch_dumps_data_and_extracts_records() {
    let rec = file("data-catalog", &catalog());
    let rec = rec.to_string_lossy();
    let (code, out, err) = run(&["fetch", URL, "--replay", &rec, "--dump", "data"]);
    assert_eq!(code, 0, "{err}");
    let d: Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"));
    assert_eq!(d["title"], "Catalog · pageon fixture");

    let s = schema().to_string();
    let (code, out, err) = run(&["fetch", URL, "--replay", &rec, "--extract", &s]);
    assert_eq!(code, 0, "{err}");
    let v: Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"));
    assert_eq!(v["count"], 29, "{v}");

    // From a file, too.
    let path = std::env::temp_dir().join(format!("pageon-schema-{}.json", std::process::id()));
    std::fs::write(&path, &s).unwrap_or_else(|e| panic!("{e}"));
    let arg = format!("@{}", path.display());
    let (code, out2, _) = run(&["fetch", URL, "--replay", &rec, "--extract", &arg]);
    let _ = std::fs::remove_file(&path);
    assert_eq!(code, 0);
    assert_eq!(out2, out);

    let (code, _, err) = run(&["fetch", URL, "--replay", &rec, "--extract", r#"{"x":1}"#]);
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("schema"), "{err}");
}

/// A running `pageon mcp` over a recording.
struct Server {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    next: i64,
}

impl Server {
    fn start(rec: &std::path::Path) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_pageon"))
            .args(["mcp", "--structured"])
            .arg("--replay")
            .arg(rec)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap_or_else(|e| panic!("{e}"));
        let input = child.stdin.take().unwrap_or_else(|| panic!("stdin"));
        let output = BufReader::new(child.stdout.take().unwrap_or_else(|| panic!("stdout")));
        let mut s = Self {
            child,
            input,
            output,
            next: 1,
        };
        s.request(
            "initialize",
            json!({"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "t", "version": "0"}}),
        );
        s.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        s
    }

    fn send(&mut self, msg: &Value) {
        let mut line = serde_json::to_vec(msg).unwrap_or_default();
        line.push(b'\n');
        self.input
            .write_all(&line)
            .unwrap_or_else(|e| panic!("{e}"));
        self.input.flush().unwrap_or_else(|e| panic!("{e}"));
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next;
        self.next += 1;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        let mut line = String::new();
        self.output
            .read_line(&mut line)
            .unwrap_or_else(|e| panic!("{e}"));
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line:?}"))
    }

    fn call(&mut self, tool: &str, args: Value) -> Value {
        let r = self.request("tools/call", json!({"name": tool, "arguments": args}));
        if r.get("error").is_some() {
            return r["error"].clone();
        }
        r["result"].clone()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn mcp_view_data_returns_marked_records_and_refs() {
    let rec = file("data-mcp", &catalog());
    let mut s = Server::start(&rec);
    s.call("browser_open", json!({"url": URL}));
    let r = s.call("browser_view", json!({"kind": "data", "schema": schema()}));
    let text = r["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("{r}"));
    assert!(text.starts_with("<page-data origin="), "{text}");
    assert!(text.contains("\n@records\n"), "{text}");
    let tokens = pageon::Budget::o200k(0).count(text);
    println!("29 records: {tokens} tokens");
    assert!(tokens < 2_000, "{tokens} tokens");
    let records = &r["structuredContent"]["records"];
    assert_eq!(r["structuredContent"]["count"], 29, "{r}");
    let add = records[2]["add"].as_str().unwrap_or_else(|| panic!("{r}"));
    s.call("browser_click", json!({"ref": add}));
    let page = s.call("browser_view", json!({"kind": "markdown"}));
    let md = page["content"][0]["text"].as_str().unwrap_or_default();
    assert!(md.contains("Cart: SKU-03"), "{md}");

    let d = s.call("browser_view", json!({"kind": "data"}));
    assert_eq!(d["structuredContent"]["data"]["lang"], "en", "{d}");
    // An option that does nothing here is not passed over in silence.
    for kind in ["data", "text"] {
        let odd = s.call("browser_view", json!({"kind": kind, "links": true}));
        let error = &odd["structuredContent"]["error"];
        assert_eq!(error["kind"], "bad_arguments", "{odd}");
        assert!(
            error["message"]
                .as_str()
                .is_some_and(|m| m.contains("leave it out")),
            "{odd}"
        );
    }
    let bad = s.call("browser_view", json!({"kind": "data", "schema": {"x": 1}}));
    let msg = bad.to_string();
    assert!(msg.contains("schema"), "{msg}");
}

#[test]
fn extraction_redacts_secrets_and_never_reads_passwords() {
    let log = site(vec![html(
        "https://shop.test/",
        r#"<title>Key</title><input type=password aria-label=Key oninput="var p=document.querySelector('.echo');p.textContent='got '+this.value;p.dataset.v=this.value;document.title=this.value"><p class=echo>none</p>"#,
    )]);
    let env = pageon::Secrets::new(pageon::Replay::new(log)).with(
        "key",
        pageon::Secret::value("SECRET_23_VALUE").origins(["https://shop.test"]),
    );
    let s = Session::new(&env);
    let mut tab = s
        .open("https://shop.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let field = find(&tab.observe(), "textbox", "Key");
    tab.act(pageon::Action::Type(field, "secret://key".into()))
        .unwrap_or_else(|e| panic!("{e}"));
    let out = tab
        .read(&Read::Extract {
            schema: json!({"fields": {
                "text": ".echo",
                "attr": {"css": ".echo", "attr": "data-v"},
                "pw": {"css": "input", "attr": "value"}
            }}),
        })
        .unwrap_or_else(|e| panic!("{e}"));
    let data = tab
        .read(&Read::Data {
            budget: pageon::Budget::o200k(4000),
        })
        .unwrap_or_else(|e| panic!("{e}"));
    for text in [&out, &data] {
        assert!(!text.contains("SECRET_23"), "{text}");
    }
    let v: Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"));
    assert_eq!(v["records"]["pw"], Value::Null, "{v}");
    assert!(
        v["records"]["text"]
            .as_str()
            .is_some_and(|t| t.contains("secret://key")),
        "{v}"
    );
}
