//! `--remember NAME` and `pageon forget`: a person is asked once, not once a session.
#![cfg(unix)]

use std::io::{Read as _, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

struct Home(PathBuf);

impl Home {
    fn new(tag: &str) -> Self {
        let d = std::env::temp_dir().join(format!("pgr-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        Self(d)
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_pageon"))
            .args(args)
            .env("XDG_DATA_HOME", &self.0)
            .env("PAGEON_SESSIONS", self.0.join("s"))
            .env_remove("PAGEON_SESSION")
            .output()
            .unwrap_or_else(|e| panic!("{e}"))
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join("pageon/remembered").join(name)
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        self.run(&["close", "--all"]);
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

/// A site that asks each browser once whether a person is there. Counts how often it asked.
fn gate() -> (String, Arc<AtomicU32>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let site = format!("localhost:{}", listener.local_addr().unwrap().port());
    let asked = Arc::new(AtomicU32::new(0));
    let count = asked.clone();
    std::thread::spawn(move || {
        for mut s in listener.incoming().flatten() {
            let mut buf = vec![0u8; 16384];
            let n = s.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).to_lowercase();
            let (head, body) = if req.starts_with("post /clear ") {
                let cookie = "set-cookie: passed=1; path=/; max-age=3600\r\nlocation: /\r\n";
                (format!("303 See Other\r\n{cookie}"), "")
            } else if req.contains("passed=1") {
                ("200 OK\r\n".to_string(), "<h1>Inside</h1>")
            } else {
                if req.starts_with("get / ") {
                    count.fetch_add(1, Ordering::Relaxed);
                }
                (
                    "403 Forbidden\r\ncf-mitigated: challenge\r\n".to_string(),
                    "<form method=post action=/clear><button style=\"position:absolute;left:0;top:0;width:200px;height:200px\">I am here</button></form>",
                )
            };
            let _ = write!(
                s,
                "HTTP/1.1 {head}content-type: text/html\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (site, asked)
}

#[test]
fn a_person_is_asked_once_for_ten_tasks() {
    let home = Home::new("ten");
    let (site, asked) = gate();
    let fetch = |more: &[&str]| {
        let args = ["fetch", &site, "--local", "--remember", "shop"];
        home.run(&[&args[..], more].concat())
    };
    // The first time somebody has to answer.
    let own = format!("http://{site}");
    let first = fetch(&["--act", "click \"I am here\"", "--allow-writes", &own]);
    assert!(text(&first).contains("Inside"), "{}", text(&first));
    for _ in 0..9 {
        let o = fetch(&[]);
        assert!(
            o.status.success() && text(&o).contains("Inside"),
            "{}",
            text(&o)
        );
    }
    assert_eq!(asked.load(Ordering::Relaxed), 1);

    // For its owner only, listed by its sites, and gone with one command.
    let mode = |p: PathBuf| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(home.file("shop.json")), 0o600);
    assert_eq!(mode(home.file("")), 0o700);
    let list = text(&home.run(&["forget"]));
    assert!(
        list.starts_with("shop  agent:") && list.contains("  localhost"),
        "{list}"
    );
    assert!(!list.contains("passed"), "{list}");
    assert!(home.run(&["forget", "shop"]).status.success());
    assert!(!home.file("shop.json").exists());
    assert_eq!(fetch(&[]).status.code(), Some(6));
    assert_eq!(asked.load(Ordering::Relaxed), 2);
    // Another name knows nothing of it.
    assert!(text(&home.run(&["forget", "other"])).contains("nothing is remembered"));
}

#[test]
fn a_name_belongs_to_one_session_and_one_identity() {
    let home = Home::new("one");
    let (site, _) = gate();
    let own = format!("http://{site}");
    let open = [
        "open",
        &site,
        "--local",
        "--remember",
        "work",
        "--allow-writes",
        &own,
    ];
    let o = home.run(&open);
    assert!(text(&o).contains("I am here"), "{}", text(&o));
    let o = home.run(&["fetch", &site, "--local", "--remember", "work"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(
        text(&o).contains("another session uses \"work\""),
        "{}",
        text(&o)
    );
    assert!(text(&home.run(&["forget", "work"])).contains("another session uses"));
    let o = home.run(&["click", "I am here"]);
    assert!(text(&o).contains("Inside"), "{}", text(&o));
    home.run(&["close"]);
    let o = home.run(&["fetch", &site, "--local", "--remember", "work"]);
    assert!(text(&o).contains("Inside"), "{}", text(&o));

    // Made as another browser: said, with the way out, and the file is as it was.
    let file = home.file("work.json");
    let kept = std::fs::read_to_string(&file).unwrap();
    let other = kept.replace("\"profile\": \"agent:", "\"profile\": \"chrome:");
    assert_ne!(kept, other);
    std::fs::write(&file, &other).unwrap();
    let o = home.run(&["fetch", &site, "--local", "--remember", "work"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(
        text(&o).contains("--profile chrome --platform"),
        "{}",
        text(&o)
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), other);
    // A name is no path.
    for name in ["../x", "a/b", "", "a.json"] {
        let o = home.run(&["fetch", &site, "--remember", name]);
        assert_eq!(o.status.code(), Some(2), "{name}");
    }
}

/// One request to the live view: the status and the body.
fn post(link: &str, call: &str, key: &str, body: &str) -> (String, String) {
    let (host, path) = link
        .strip_prefix("http://")
        .unwrap()
        .split_once('/')
        .unwrap();
    let mut s = std::net::TcpStream::connect(host).unwrap();
    write!(
        s,
        "POST /{path}/{call} HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {key}\r\ncontent-length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut answer = String::new();
    s.read_to_string(&mut answer).unwrap();
    let (head, body) = answer.split_once("\r\n\r\n").unwrap();
    (head.split(' ').nth(1).unwrap().into(), body.into())
}

/// Scenario 2: somebody is told, clears the check in the live view, and the same fetch gives
/// the page. Nobody is asked when nobody takes handoffs, or for what is no check.
#[test]
fn a_fetch_goes_on_once_a_person_helped() {
    use std::io::BufRead as _;
    let home = Home::new("help");
    let (site, asked) = gate();
    let plugin = home.0.join("office");
    std::fs::create_dir_all(&plugin).unwrap();
    let manifest = r#"{"name": "office", "script": "main.js", "hooks": ["handoff"]}"#;
    std::fs::write(plugin.join("plugin.json"), manifest).unwrap();
    let main = "export default (pageon) => pageon.on('handoff', ({ link, challenges }) => console.log('LINK', link, challenges.join()));";
    std::fs::write(plugin.join("main.js"), main).unwrap();
    for caged in [true, false] {
        let mut args = vec![
            "fetch",
            &site,
            "--local",
            "--plugin",
            plugin.to_str().unwrap(),
        ];
        if !caged {
            args.push("--no-sandbox");
        }
        let mut fetch = Command::new(env!("CARGO_BIN_EXE_pageon"))
            .args(&args)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut said = std::io::BufReader::new(fetch.stderr.take().unwrap()).lines();
        let line = said
            .by_ref()
            .map_while(Result::ok)
            .find(|l| l.contains("LINK"))
            .unwrap();
        assert!(line.contains("interstitial"), "{line}");
        let link = line
            .split("LINK ")
            .nth(1)
            .unwrap()
            .split(' ')
            .next()
            .unwrap();
        let (status, who) = post(link, "claim", "", "");
        assert_eq!(status, "200");
        let who: serde_json::Value = serde_json::from_str(&who).unwrap();
        assert_eq!(who["reason"], "the site asks for a person");
        let key = who["key"].as_str().unwrap();
        assert_eq!(post(link, "input", key, r#"{"click":[100,100]}"#).0, "204");
        assert_eq!(post(link, "done", key, "").0, "204");
        let rest: Vec<String> = said.map_while(Result::ok).collect();
        let o = fetch.wait_with_output().unwrap();
        assert!(
            o.status.success() && text(&o).contains("Inside"),
            "{rest:?} {}",
            text(&o)
        );
        assert!(
            rest.iter().any(|l| l.contains("challenge cleared")),
            "{rest:?}"
        );
    }
    assert_eq!(asked.load(Ordering::Relaxed), 2);
    let alone = home.run(&["fetch", &site, "--local"]);
    assert_eq!(alone.status.code(), Some(6));
    assert!(
        text(&alone).contains("run it in a terminal"),
        "{}",
        text(&alone)
    );
}
