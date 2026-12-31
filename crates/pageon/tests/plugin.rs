//! Plugins: handlers for what happens and tools of a folder, run in a sandbox that reaches only
//! what `plugin.json` names.

mod common;

use std::io::{BufRead, BufReader, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};

use common::{html, site};
use serde_json::{Value, json};

struct Mcp {
    child: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
    id: u64,
}

impl Mcp {
    fn start(args: &[&str], env: &[(&str, &str)]) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_pageon"))
            .arg("mcp")
            .args(args)
            .envs(env.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut m = Self {
            input: child.stdin.take(),
            output: BufReader::new(child.stdout.take().unwrap()),
            child,
            id: 0,
        };
        m.rpc(
            "initialize",
            json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "0"}}),
        );
        m
    }

    fn rpc(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        let msg = json!({"jsonrpc": "2.0", "id": self.id, "method": method, "params": params});
        writeln!(self.input.as_mut().unwrap(), "{msg}").unwrap();
        loop {
            let mut line = String::new();
            assert!(self.output.read_line(&mut line).unwrap() > 0, "it ended");
            let v: Value = serde_json::from_str(&line).unwrap();
            if v["id"] == self.id {
                return v["result"].clone();
            }
        }
    }

    fn call(&mut self, name: &str, arguments: Value) -> String {
        let r = self.rpc("tools/call", json!({"name": name, "arguments": arguments}));
        r["content"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    }
}

impl Mcp {
    /// Ends the session as a client does, and gives what was on stderr.
    fn finish(mut self) -> String {
        let mut err = self.child.stderr.take().unwrap();
        self.input = None;
        let mut text = String::new();
        err.read_to_string(&mut text).unwrap();
        text
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn shipped(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("plugins")
        .join(name)
}

/// A folder with these files, new for this test.
fn folder(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("pageon-plugin-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (file, text) in files {
        std::fs::write(dir.join(file), text).unwrap();
    }
    dir
}

fn field(view: &str, name: &str) -> String {
    view.lines()
        .find(|l| l.contains(&format!("\"{name}\"")) && l.contains("textbox"))
        .and_then(|l| l.split_whitespace().nth(1))
        .unwrap_or_else(|| panic!("no {name}: {view}"))
        .to_owned()
}

const LOGIN: &str = "<label>Password <input id=p type=password></label>\
<label>Code <input id=c></label><p id=out></p><script>\
p.oninput = () => out.textContent = 'password ' + (p.value === 'correct horse 7&' ? 'right' : 'wrong') + p.value;\
c.oninput = () => out.textContent = 'code ' + (/^\\d{8}$/.test(c.value) ? 'right' : 'wrong') + c.value;</script>";

#[test]
fn the_vault_signs_in_and_shows_no_value() {
    let export = include_str!("fixtures/plugins/vault.json");
    let main = std::fs::read_to_string(shipped("vault").join("main.js")).unwrap();
    let manifest = std::fs::read_to_string(shipped("vault").join("plugin.json")).unwrap();
    let dir = folder(
        "vault",
        &[
            ("plugin.json", &manifest),
            ("main.js", &main),
            ("vault.json", export),
        ],
    );
    let log = site(vec![
        html("https://shop.test/", LOGIN),
        html("https://shop.test/two", LOGIN),
        html("https://evil.test/", LOGIN),
    ]);
    let replay = common::file("plugin-vault", &log);
    let args = [
        "--plugin",
        dir.to_str().unwrap(),
        "--replay",
        replay.to_str().unwrap(),
    ];
    let mut m = Mcp::start(&args, &[("VAULT_PASSWORD", "test-password")]);
    let mut all = String::new();

    let view = m.call("browser_open", json!({"url": "https://shop.test/"}));
    all += &view;
    let told = "@note from plugin vault: \"logins to type on this site: ada@example.com: password secret://vault/my-shop, code secret://vault/my-shop/otp; bob: password secret://vault/my-shop-2\"";
    assert!(view.contains(told), "{view}");
    assert!(!view.contains("bank") && !view.contains("eve"), "{view}");

    let type_ = |m: &mut Mcp, field: &str, text: &str| {
        m.call("browser_type", json!({"ref": field, "text": text}))
    };
    let r = type_(&mut m, &field(&view, "Password"), "secret://vault/my-shop");
    assert!(r.contains("password right"), "{r}");
    all += &r;
    let r = type_(&mut m, &field(&view, "Code"), "secret://vault/my-shop/otp");
    assert!(r.contains("code right"), "{r}");
    all += &r;
    // Another login of the vault, and a page the login is not for.
    let r = type_(&mut m, &field(&view, "Password"), "secret://vault/bank");
    assert!(r.contains("has none for https://shop.test"), "{r}");
    // A refusal names the logins of this site once more, with what to do.
    assert!(r.contains(told) && r.contains("type the handle"), "{r}");
    let r = type_(&mut m, &field(&view, "Password"), "my own words");
    assert!(r.contains(told) && r.contains("type the handle"), "{r}");
    let again = m.call("browser_open", json!({"url": "https://shop.test/two"}));
    assert!(!again.contains("@note"), "told once: {again}");
    let evil = m.call("browser_open", json!({"url": "https://evil.test/"}));
    assert!(!evil.contains("@note"), "{evil}");
    let r = type_(&mut m, &field(&evil, "Password"), "secret://vault/my-shop");
    assert!(r.contains("has none for https://evil.test"), "{r}");
    all += &(again + &evil + &r);
    assert!(!r.contains("@note") && !r.contains("bob"), "{r}");
    for value in [
        "correct horse",
        "second-pass",
        "bank-password",
        "JBSWY3DPEHPK3PXP",
        "test-password",
    ] {
        assert!(!all.contains(value), "{value}: {all}");
    }

    // A wrong password is said, without it.
    let mut m = Mcp::start(&args, &[("VAULT_PASSWORD", "not-the-password")]);
    let view = m.call("browser_open", json!({"url": "https://shop.test/"}));
    assert!(view.contains("VAULT_PASSWORD is wrong"), "{view}");
    assert!(!view.contains("not-the-password"), "{view}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_secret_of_a_plugin_is_typed_and_never_told() {
    let main = "export default (pageon) => pageon.on('secret', ({ name, origin }) => {\n\
        if (name === 'bad') throw new Error('value-in-error');\n\
        if (name === 'code') return 'otpauth://totp/x?secret=JBSWY3DPEHPK3PXP&digits=8';\n\
        if (origin === 'https://shop.test') return 'correct horse 7&'; });";
    let dir = started("secret", main, json!({"hooks": ["secret"]}));
    let log = site(vec![
        html("https://shop.test/", LOGIN),
        html("https://evil.test/", LOGIN),
    ]);
    let replay = common::file("plugin-secret", &log);
    let args = [
        "--plugin",
        dir.to_str().unwrap(),
        "--replay",
        replay.to_str().unwrap(),
    ];
    let mut m = Mcp::start(&args, &[]);
    let view = m.call("browser_open", json!({"url": "https://shop.test/"}));
    let mut type_ = |view: &str, name: &str, text: &str| {
        let target = field(view, name);
        m.call("browser_type", json!({"ref": target, "text": text}))
    };
    let right = type_(&view, "Password", "secret://mine/key");
    assert!(
        right.contains("password right") && !right.contains("horse"),
        "{right}"
    );
    let code = type_(&view, "Code", "secret://mine/code");
    assert!(code.contains("code right"), "{code}");
    let bad = type_(&view, "Password", "secret://mine/bad");
    assert!(
        bad.contains("the plugin mine failed") && !bad.contains("value-in-error"),
        "{bad}"
    );
    let none = type_(&view, "Password", "secret://other/key");
    assert!(none.contains("is not in the vault"), "{none}");
    let evil = m.call("browser_open", json!({"url": "https://evil.test/"}));
    let target = field(&evil, "Password");
    let r = m.call(
        "browser_type",
        json!({"ref": target, "text": "secret://mine/key"}),
    );
    assert!(r.contains("has none for https://evil.test"), "{r}");
    let _ = std::fs::remove_dir_all(dir);
}

/// A server on this computer: what it was asked, line by line with the headers, and an answer
/// by address.
fn server() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let log = Arc::new(Mutex::new(Vec::new()));
    let asked = log.clone();
    std::thread::spawn(move || {
        for mut s in listener.incoming().flatten() {
            let asked = asked.clone();
            std::thread::spawn(move || {
                let mut head = Vec::new();
                let mut byte = [0];
                while !head.ends_with(b"\r\n\r\n") && s.read(&mut byte).is_ok_and(|n| n == 1) {
                    head.push(byte[0]);
                }
                let head = String::from_utf8_lossy(&head).into_owned();
                let path = head.split(' ').nth(1).unwrap_or_default().to_owned();
                if path.is_empty() {
                    return;
                }
                asked.lock().unwrap().push(head);
                let (kind, body) = match path.as_str() {
                    "/" => ("text/html", PAGE.as_bytes().to_vec()),
                    p if p.starts_with("/form?") => ("text/html", FORM.as_bytes().to_vec()),
                    "/two" => ("text/html", b"<title>Two</title><h1>Two</h1>".to_vec()),
                    "/sound" => ("audio/mpeg", vec![7; 300_000]),
                    _ => ("text/plain", b"served".to_vec()),
                };
                let _ = write!(
                    s,
                    "HTTP/1.1 200 OK\r\ncontent-type: {kind}\r\nset-cookie: c=cookie-value; path=/\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    body.len()
                );
                let _ = s.write_all(&body);
            });
        }
    });
    (origin, log)
}

const PAGE: &str = "<title>One</title><h1>One</h1><p id=a></p><p id=b></p><p id=c></p>\
<button onclick=\"d.textContent = 'paid'\">Pay now</button><a href=/two>Next</a><p id=d></p><script>\
const get = (url, out) => fetch(url).then((r) => r.text()).then((t) => out.textContent = t, () => out.textContent = 'refused');\
get('/blocked', a); get('/answered', b); get('/plain', c);</script>";

const FORM: &str = "<input id=k aria-label=Key><p id=own></p><p id=other></p><script>\
const send = (base, out) => fetch(base + '/save?' + k.value).then((r) => r.text()).then((t) => out.textContent = out.id + ' ' + t, () => out.textContent = out.id + ' refused');\
k.oninput = () => { send('', own); send(location.search.slice(1), other); };</script>";

/// One plugin with every event: the examples of the docs in one.
const ALL: &str = r#"
let requests = 0;
export default (pageon) => {
  console.log("started with", pageon.settings.KEY);
  pageon.on("request", { urls: ["http://127.0.0.1/blocked"] }, () => ({ block: "not needed" }));
  pageon.on("request", { urls: ["http://127.0.0.1/answered"], types: ["fetch"] }, () => new Response("from the plugin"));
  pageon.on("request", (request) => {
    requests += 1;
    if (request.type === "document") return { headers: { "x-team": "blue" } };
  });
  pageon.on("request", { urls: ["https://never.example/*"] }, () => { throw new Error("called without a match"); });
  pageon.on("response", { contentTypes: ["audio/*"] }, async (request, response) => {
    const bytes = new Uint8Array(await response.arrayBuffer());
    const cookie = response.headers.get("set-cookie") ?? "no cookie";
    return new Response(`# ${bytes.length} bytes of ${bytes[0]}, ${cookie}`, { headers: { "content-type": "text/markdown" } });
  });
  pageon.on("page", ({ url, title, text }) => ({ note: `read ${title}: ${text.includes("Pay now")} "quoted"` }));
  pageon.on("action", { actions: ["click"] }, ({ target, text }) => target?.includes("Pay") ? { deny: `${text} pays` } : undefined);
  pageon.on("secret", ({ name, origin }) => name === "key" ? `plugin-secret-${origin.length}` : undefined);
  pageon.on("end", () => console.log("bye"));
  pageon.tool("count", { description: "Counts requests" }, () => requests);
  pageon.tool("large", { description: "Gives much" }, () => "x".repeat(100000));
};
"#;
const HOOKS: [&str; 9] = [
    "request", "response", "page", "action", "secret", "approve", "handoff", "end", "tool",
];

fn started(name: &str, main: &str, more: Value) -> PathBuf {
    let mut manifest = json!({"name": "mine", "script": "main.js", "hooks": HOOKS});
    for (k, v) in more.as_object().unwrap() {
        manifest[k] = v.clone();
    }
    folder(
        name,
        &[("plugin.json", &manifest.to_string()), ("main.js", main)],
    )
}

#[test]
fn a_plugin_takes_part_in_all_that_happens() {
    let (site, log) = server();
    let dir = started("all", ALL, json!({"settings": ["KEY"]}));
    let recording =
        std::env::temp_dir().join(format!("pageon-plugin-all-{}.json", std::process::id()));
    let args = [
        "--plugin",
        dir.to_str().unwrap(),
        "--private-network",
        "allow",
        "--record",
        recording.to_str().unwrap(),
    ];
    let mut m = Mcp::start(&args, &[("KEY", "key-value-9")]);

    let view = m.call("browser_open", json!({"url": site}));
    assert!(
        view.contains("refused") && view.contains("from the plugin") && view.contains("served"),
        "{view}"
    );
    assert!(
        view.contains(r#"@note from plugin mine: "read One: true \"quoted\"""#),
        "{view}"
    );
    {
        let log = log.lock().unwrap();
        assert!(log[0].contains("x-team: blue"), "{log:?}");
        assert!(
            !log.iter()
                .any(|r| r.contains("/blocked") || r.contains("/answered")),
            "{log:?}"
        );
    }
    let count = m.call("mine_count", json!({}));
    assert!(
        count.contains("ok mine_count") && count.contains("result (data) \"2\""),
        "{count}"
    );

    let button = view
        .lines()
        .find(|l| l.contains("Pay now"))
        .and_then(|l| l.split_whitespace().nth(1))
        .unwrap();
    let denied = m.call("browser_click", json!({"ref": button}));
    assert!(
        denied.contains(&format!("the plugin mine says \"click {button} pays\"")),
        "{denied}"
    );
    let still = m.call("browser_observe", json!({"full": true}));
    assert!(!still.contains("paid"), "nothing was done: {still}");
    let link = view
        .lines()
        .find(|l| l.contains("Next"))
        .and_then(|l| l.split_whitespace().nth(1))
        .unwrap();
    let two = m.call("browser_click", json!({"ref": link}));
    assert!(
        two.contains("@note from plugin mine: \"read Two: false"),
        "{two}"
    );

    let sound = m.call("browser_open", json!({"url": format!("{site}/sound")}));
    assert!(sound.contains("300000 bytes of 7, no cookie"), "{sound}");
    let large = m.call("mine_large", json!({}));
    assert!(
        large.len() > 30_000 && large.len() < 34_000,
        "{}",
        large.len()
    );
    let err = m.finish();
    assert!(
        err.contains("[plugin mine] started with KEY") && err.contains("[plugin mine] bye"),
        "{err}"
    );
    assert!(!err.contains("key-value-9"), "{err}");

    // What the plugin did to requests is in the recording: a replay has it without the plugin.
    let mut m = Mcp::start(
        &[
            "--private-network",
            "allow",
            "--replay",
            recording.to_str().unwrap(),
        ],
        &[],
    );
    let again = m.call("browser_open", json!({"url": site}));
    assert!(
        again.contains("refused") && again.contains("from the plugin"),
        "{again}"
    );
    let _ = std::fs::remove_file(recording);
    let _ = std::fs::remove_dir_all(dir);
}

/// Every example of the docs loads as it stands there.
#[test]
fn the_examples_of_the_docs_load() {
    let docs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../site/content/docs/plugins.md");
    let docs = std::fs::read_to_string(docs).unwrap();
    let mut said = String::new();
    let examples: Vec<_> = docs.split("```js\n").skip(1).collect();
    for (n, example) in examples.iter().enumerate() {
        let main = example.split("```").next().unwrap();
        let dir = started(&format!("docs{n}"), main, json!({}));
        let (ok, text) = check(&dir);
        assert!(ok, "{main}{text}");
        said += &text;
        let _ = std::fs::remove_dir_all(dir);
    }
    for hook in ["request", "response", "page", "action", "secret"] {
        assert!(said.contains(&format!("on {hook}")), "{hook}: {said}");
    }
    assert!(said.contains("tool mine_stock"), "{said}");
}

/// A page that sends what is typed to its own site and to another one.
const SENDS: &str = r#"
export default (pageon) => {
  pageon.on("secret", ({ name }) => name === "key" ? "lent-value-77" : undefined);
  pageon.on("request", ({ url }) => console.log("asked", url));
};
"#;

#[test]
fn a_lent_value_goes_nowhere_else() {
    let (other, never) = server();
    let (site, asked) = server();
    let main = SENDS;
    let dir = started("lent", main, json!({"hooks": ["secret", "request"]}));
    let recording =
        std::env::temp_dir().join(format!("pageon-plugin-lent-{}.json", std::process::id()));
    let args = [
        "--plugin",
        dir.to_str().unwrap(),
        "--private-network",
        "allow",
        "--record",
        recording.to_str().unwrap(),
    ];
    let mut m = Mcp::start(&args, &[]);
    let view = m.call(
        "browser_open",
        json!({"url": format!("{site}/form?{other}")}),
    );
    let r = m.call(
        "browser_type",
        json!({"ref": field(&view, "Key"), "text": "secret://mine/key"}),
    );
    assert!(
        r.contains("own served") && r.contains("other refused"),
        "{r}"
    );
    assert!(!r.contains("lent-value-77"), "{r}");
    let err = m.finish();
    assert!(
        asked
            .lock()
            .unwrap()
            .iter()
            .any(|r| r.contains("/save?lent-value-77"))
    );
    assert!(
        never.lock().unwrap().is_empty(),
        "the other site was not asked"
    );
    assert!(err.contains("/save?secret://mine/key"), "{err}");
    assert!(!err.contains("lent-value-77"), "{err}");
    let kept = std::fs::read_to_string(&recording).unwrap();
    assert!(kept.contains("secret://mine/key") && !kept.contains("lent-value-77"));
    let _ = std::fs::remove_file(recording);
    let _ = std::fs::remove_dir_all(dir);
}

const REACH: &str = r#"
import { join } from "./lib.js";
export default (pageon) => {
  const { KEY } = pageon.settings;
  pageon.tool("get", { description: "Loads" }, async ({ url }) =>
    (await fetch(url, { headers: { "x-key": KEY } })).text());
  pageon.tool("fail", { description: "Fails" }, () => {
    throw new Error("no " + KEY); });
  pageon.tool("wait", { description: "Waits" }, () => new Promise(() => {}));
  pageon.tool("hang", { description: "Hangs" }, () => { for (;;); });
  pageon.tool("join", { description: "Joins" }, ({ a, b }) => ({ joined: join(a, b) }));
};
"#;

#[test]
fn a_plugin_reaches_what_its_manifest_names() {
    let (named, asked) = server();
    let (other, never) = server();
    let dir = started(
        "reach",
        REACH,
        json!({"hooks": ["tool"], "hosts": [named], "settings": ["KEY"]}),
    );
    std::fs::write(dir.join("lib.js"), "export const join = (a, b) => a + b;").unwrap();
    std::fs::write(dir.join(".env"), "hidden").unwrap();
    std::os::unix::fs::symlink("/etc/hosts", dir.join("link.txt")).unwrap();
    let mut m = Mcp::start(
        &["--plugin", dir.to_str().unwrap()],
        &[("KEY", "key-value-9")],
    );
    let list = m.rpc("tools/list", json!({}));
    let names: Vec<_> = list["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(
        names.ends_with(&[
            "mine_get",
            "mine_fail",
            "mine_wait",
            "mine_hang",
            "mine_join"
        ]),
        "{names:?}"
    );

    let r = m.call("mine_get", json!({"url": format!("{named}/x")}));
    assert!(r.contains("result (data) \"served\""), "{r}");
    assert!(
        asked
            .lock()
            .unwrap()
            .iter()
            .any(|r| r.contains("x-key: key-value-9"))
    );
    let r = m.call("mine_join", json!({"a": "to", "b": "gether"}));
    assert!(r.contains("together"), "{r}");
    for url in [
        format!("{other}/x"),
        "file:///etc/hosts".into(),
        "./..%2Fsecret".into(),
        "./.env".into(),
        "./link.txt".into(),
    ] {
        let r = m.call("mine_get", json!({"url": url}));
        assert!(r.starts_with("error: the plugin mine failed"), "{url}: {r}");
        assert!(
            !r.contains("localhost") && !r.contains("hidden"),
            "{url}: {r}"
        );
    }
    assert!(never.lock().unwrap().is_empty());

    // What it says may hold a setting: the name stands in its place. The line is named.
    let r = m.call("mine_fail", json!({}));
    assert!(
        r.contains("the plugin mine failed: main.js:8: no KEY"),
        "{r}"
    );
    // One that gives no answer is ended, and the next call has a new one.
    for tool in ["mine_wait", "mine_hang"] {
        let r = m.call(tool, json!({}));
        assert!(r.contains("the plugin mine failed: no answer"), "{r}");
    }
    let r = m.call("mine_join", json!({"a": "to", "b": "gether"}));
    assert!(r.contains("together"), "{r}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn what_a_plugin_could_refuse_is_refused_when_it_fails() {
    let (site, log) = server();
    let failing = |event: &str, answer: &str| {
        format!("export default (pageon) => {{ pageon.on({event:?}, () => {{ {answer} }}); }};")
    };
    for (n, (event, answer, said)) in [
        (
            "request",
            "throw new Error('sorry')",
            "the plugin mine failed: main.js:1: sorry",
        ),
        ("request", "return { blok: 'x' }", "gives { block"),
        (
            "request",
            "return { block: true }",
            "block is the reason, a text",
        ),
        (
            "request",
            "return { headers: { cookie: 'a=b' } }",
            "the header cookie cannot be set",
        ),
        ("response", "throw new Error('sorry')", "sorry"),
        ("action", "throw new Error('sorry')", "sorry"),
        ("action", "return true", "gives { deny"),
        ("page", "throw new Error('sorry')", "sorry"),
    ]
    .into_iter()
    .enumerate()
    {
        let dir = started(
            &format!("fail{n}"),
            &failing(event, answer),
            json!({"hooks": [event]}),
        );
        let mut m = Mcp::start(
            &[
                "--plugin",
                dir.to_str().unwrap(),
                "--private-network",
                "allow",
            ],
            &[],
        );
        let view = m.call("browser_open", json!({"url": format!("{site}/fail{n}?q")}));
        let r = match event {
            "action" => m.call("browser_press", json!({"key": "Tab"})),
            _ => view,
        };
        assert!(r.contains(said), "{event} {answer}: {r}");
        if event == "request" {
            assert!(
                !log.lock()
                    .unwrap()
                    .iter()
                    .any(|r| r.contains(&format!("/fail{n}")))
            );
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn a_script_of_a_plugin_runs_on_the_pages_it_names() {
    let (site, _) = server();
    let dir = folder(
        "scripts",
        &[
            (
                "plugin.json",
                r#"{"name": "mine", "pageScripts": [{"urls": ["http://127.0.0.1/two"], "file": "page.js"}]}"#,
            ),
            (
                "page.js",
                "document.addEventListener('DOMContentLoaded', () => document.body.append('added by the plugin'));",
            ),
        ],
    );
    let mut m = Mcp::start(
        &[
            "--plugin",
            dir.to_str().unwrap(),
            "--private-network",
            "allow",
        ],
        &[],
    );
    let one = m.call("browser_open", json!({"url": site}));
    assert!(!one.contains("added by"), "{one}");
    let two = m.call("browser_open", json!({"url": format!("{site}/two")}));
    assert!(two.contains("added by the plugin"), "{two}");
    let _ = std::fs::remove_dir_all(dir);
}

fn check(dir: &Path) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_pageon"))
        .args(["plugin", "check", dir.to_str().unwrap()])
        .output()
        .unwrap();
    let said = [out.stdout, out.stderr].concat();
    (out.status.success(), String::from_utf8(said).unwrap())
}

#[test]
fn a_check_names_what_is_wrong() {
    for (n, (manifest, main, why)) in [
        (r#"{"name": "x", "script": "../main.js", "hooks": ["page"]}"#, "", "name a file of the folder"),
        (r#"{"name": "X Y", "script": "main.js", "hooks": ["page"]}"#, "", "lower case letters"),
        (r#"{"name": "x"}"#, "", "give a script, rules or pageScripts"),
        (r#"{"name": "x", "script": "main.js"}"#, "", "go together"),
        (r#"{"name": "x", "script": "main.js", "hooks": ["pages"]}"#, "", "unknown variant `pages`"),
        (r#"{"name": "x", "script": "main.js", "hooks": ["page"], "hosts": ["http://a.example"]}"#, "", "https"),
        (r#"{"name": "x", "script": "main.js", "hooks": ["page"], "hosts": ["https://*.example"]}"#, "", "https"),
        (r#"{"name": "x", "script": "main.js", "hooks": ["page"], "permissions": []}"#, "", "unknown field"),
        (r#"{"name": "x", "script": "main.js", "hooks": ["page"], "settings": ["PAGEON_TEST_UNSET"]}"#, "", "PAGEON_TEST_UNSET"),
        (r#"{"name": "x", "pageScripts": [{"urls": ["example.com"], "file": "a.js"}]}"#, "", "is no address pattern"),
        (GOOD, "export default (pageon) => {\n  oops oops\n};", "'oops' (2:"),
        (GOOD, "export default (pageon) => {\n  oops();\n};", "main.js:2: oops is not defined"),
        (GOOD, "export const a = 1;", "export default a function"),
        (GOOD, "export default (pageon) => pageon.on('request', () => {});", "add \"request\" to \"hooks\" in plugin.json"),
        (GOOD, "export default (pageon) => pageon.on('pages', () => {});", "unknown variant `pages`"),
        (GOOD, "export default (pageon) => pageon.on('page', { url: [] }, () => {});", "unknown field `url`"),
        (GOOD, "export default (pageon) => pageon.tool('a b', { description: 'x' }, () => {});", "add \"tool\""),
    ]
    .into_iter()
    .enumerate()
    {
        let dir = folder(&format!("wrong{n}"), &[("plugin.json", manifest), ("main.js", main)]);
        let (ok, said) = check(&dir);
        assert!(!ok && said.contains(why), "{manifest} {main}: {said}");
        let _ = std::fs::remove_dir_all(dir);
    }
}
const GOOD: &str = r#"{"name": "x", "script": "main.js", "hooks": ["page"]}"#;

#[test]
fn a_plugin_is_begun_once_and_works() {
    let parent = folder("new", &[]);
    for (from, says) in [
        ("blank", "tool mine_greet"),
        ("adblock", "rules list.txt"),
        ("vault", "on secret"),
    ] {
        let dir = parent.join(from);
        let run = || {
            Command::new(env!("CARGO_BIN_EXE_pageon"))
                .args(["plugin", "new", dir.to_str().unwrap(), "--from", from])
                .env("VAULT_PASSWORD", "x")
                .output()
                .unwrap()
        };
        assert!(run().status.success());
        assert!(!run().status.success(), "it does not write over a folder");
        if from != "vault" {
            let (ok, said) = check(&dir);
            assert!(ok && said.contains(says), "{said}");
        }
        for file in std::fs::read_dir(&dir).unwrap().flatten() {
            let lines = std::fs::read_to_string(file.path())
                .unwrap()
                .lines()
                .count();
            assert!(lines <= 100, "{}", file.path().display());
        }
    }
    let _ = std::fs::remove_dir_all(parent);
}

#[test]
fn rules_block_without_a_process() {
    let page = "<p id=out>start</p><script>fetch('https://ad.doubleclick.net/x').then(() => out.textContent = 'loaded', () => out.textContent = 'refused')</script>";
    let log = site(vec![
        html("https://shop.test/", page),
        common::ex(
            "GET",
            "https://ad.doubleclick.net/x",
            200,
            &[("access-control-allow-origin", "*")],
            "ad",
        ),
    ]);
    let replay = common::file("plugin-rules", &log);
    let (dir, replay) = (shipped("adblock"), replay.to_str().unwrap().to_owned());
    let mut m = Mcp::start(&["--replay", &replay], &[]);
    let view = m.call("browser_open", json!({"url": "https://shop.test/"}));
    assert!(view.contains("loaded"), "{view}");
    let mut m = Mcp::start(
        &["--replay", &replay, "--plugin", dir.to_str().unwrap()],
        &[],
    );
    let view = m.call("browser_open", json!({"url": "https://shop.test/"}));
    assert!(view.contains("refused"), "{view}");
}

/// A plugin asks for a yes before some actions, and says yes or no itself; without an answer
/// nothing is done.
#[test]
fn a_plugin_asks_and_answers_for_an_action() {
    let site = common::file(
        "plugin-approve",
        &site(vec![html(
            "https://shop.test/",
            "<button onclick=\"out.textContent = 'bought'\">Buy</button><p id=out></p>",
        )]),
    );
    let asks = "pageon.on('action', (a) => a.kind === 'click' ? { ask: true } : undefined);";
    for (n, (answer, why)) in [
        (
            "pageon.on('approve', (w) => w.action.target.includes('Buy') && w.question.length > 0);",
            None,
        ),
        ("pageon.on('approve', () => false);", Some("nobody gave it")),
        ("pageon.on('approve', () => 'yes');", Some("nobody gave it")),
        ("pageon.on('approve', () => { throw new Error('sorry') });", Some("nobody gave it")),
    ]
    .into_iter()
    .enumerate()
    {
        let main = format!("export default (pageon) => {{ {asks} {answer} }};");
        let dir = started(&format!("approve{n}"), &main, json!({"hooks": ["action", "approve"]}));
        let args = ["--plugin", dir.to_str().unwrap(), "--replay", site.to_str().unwrap()];
        let mut m = Mcp::start(&args, &[]);
        m.call("browser_open", json!({"url": "https://shop.test/"}));
        let r = m.call("browser_click", json!({"ref": "Buy"}));
        assert_eq!(r.contains("bought"), why.is_none(), "{answer}: {r}");
        assert!(why.is_none_or(|w| r.contains(w)), "{answer}: {r}");
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn a_plugin_takes_a_handoff() {
    let site = common::file(
        "plugin-handoff",
        &site(vec![html("https://shop.test/", "<button>Buy</button>")]),
    );
    for (n, (answer, said)) in [
        (
            "return { done: link.startsWith('http://127.0.0.1:') && reason === 'sign in' }",
            "ok takeover",
        ),
        (
            "return { refuse: 'the office is closed' }",
            "\"the office is closed\"",
        ),
        ("throw new Error('sorry')", "sorry"),
        ("", "nobody took over within 1 s"),
    ]
    .into_iter()
    .enumerate()
    {
        let main = format!(
            "export default (pageon) => pageon.on('handoff', ({{ reason, link }}) => {{ {answer} }});"
        );
        let dir = started(&format!("handoff{n}"), &main, json!({"hooks": ["handoff"]}));
        let args = [
            "--plugin",
            dir.to_str().unwrap(),
            "--replay",
            site.to_str().unwrap(),
        ];
        let mut m = Mcp::start(&args, &[]);
        m.call("browser_open", json!({"url": "https://shop.test/"}));
        let r = m.call(
            "browser_takeover",
            json!({"reason": "sign in", "timeout_s": 1}),
        );
        assert!(r.contains(said), "{answer}: {r}");
        assert!(!r.contains("127.0.0.1"), "the link is for the plugin: {r}");
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Handlers of a program over stdio: a question ends with the call and with the program.
#[test]
fn a_question_to_a_program_ends_with_the_call_and_the_program() {
    let site = common::file(
        "host-ends",
        &site(vec![html(
            "https://shop.test/",
            "<button onclick=\"out.textContent = 'bought'\">Buy</button><p id=out></p>",
        )]),
    );
    let args = [
        "--handlers",
        "[{\"event\": \"action\", \"filter\": {\"actions\": [\"click\"]}}]",
        "--replay",
        site.to_str().unwrap(),
    ];
    let next = |m: &mut Mcp| -> Option<Value> {
        let mut line = String::new();
        (m.output.read_line(&mut line).unwrap() > 0).then(|| serde_json::from_str(&line).unwrap())
    };
    let click = |m: &mut Mcp| -> Value {
        m.id += 1;
        let msg = json!({"jsonrpc": "2.0", "id": m.id, "method": "tools/call",
            "params": {"name": "browser_click", "arguments": {"ref": "Buy"}}});
        writeln!(m.input.as_mut().unwrap(), "{msg}").unwrap();
        loop {
            let msg = next(m).expect("a question");
            if msg["method"] == "pageon/ask" {
                assert_eq!(msg["params"]["event"], "action", "{msg}");
                return msg["id"].clone();
            }
        }
    };
    let mut m = Mcp::start(&args, &[]);
    // No filter takes it: no question.
    m.call("browser_open", json!({"url": "https://shop.test/"}));
    // The client calls it off: the question is taken back, and nothing was clicked.
    let asked = click(&mut m);
    let off = json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": m.id}});
    writeln!(m.input.as_mut().unwrap(), "{off}").unwrap();
    loop {
        let msg = next(&mut m).expect("the question is taken back");
        if msg["method"] == "notifications/cancelled" {
            assert_eq!(msg["params"]["requestId"], asked, "{msg}");
            break;
        }
    }
    let view = m.call("browser_observe", json!({"full": true}));
    assert!(!view.contains("bought"), "{view}");
    // The program goes away while it is asked: pageon ends.
    click(&mut m);
    m.input = None;
    let (tell, ended) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        while next(&mut m).is_some() {}
        let _ = tell.send(m.child.wait().is_ok());
    });
    let ended = ended.recv_timeout(std::time::Duration::from_secs(20));
    assert_eq!(ended, Ok(true), "it waits for nobody");
}
