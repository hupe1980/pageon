//! Named sessions from the shell: `pageon open`, the session commands, `close`, `sessions`,
//! `skill`, caged and in-process.
#![cfg(unix)]

use std::io::{Read as _, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Output;

const PAGE: &str = r##"<title>Shop</title><h1>Shop</h1>
<form method=post action=/login>
<label>User <input name=user></label>
<label>Password <input type=password name=pw></label>
<button type=button onclick="document.querySelector('h1').textContent='Hi '+document.querySelector('input').value">Greet</button>
<button>Sign in</button>
</form>
<a href="#report">Report</a>"##;

const SECRET: &str = "hunter2-zz9-session";

/// A sessions directory of its own (short enough for a socket path).
struct Dir(PathBuf);

impl Dir {
    fn new(tag: &str) -> Self {
        let d = std::env::temp_dir().join(format!("pgs-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        Self(d)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::process::Command::new(env!("CARGO_BIN_EXE_pageon"))
            .args(["close", "--all"])
            .env("PAGEON_SESSIONS", &self.0)
            .output();
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn private(d: &Path) {
    std::fs::create_dir_all(d).unwrap_or_else(|e| panic!("{e}"));
    std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700))
        .unwrap_or_else(|e| panic!("{e}"));
}

fn pageon(dir: &Dir, args: &[&str]) -> Output {
    std::process::Command::new(env!("CARGO_BIN_EXE_pageon"))
        .args(args)
        .env("PAGEON_SESSIONS", &dir.0)
        .env_remove("PAGEON_SESSION")
        .env("PAGEON_SECRET_SHOP", SECRET)
        .output()
        .unwrap_or_else(|e| panic!("{e}"))
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn ok(o: &Output) -> String {
    assert!(o.status.success(), "{}\n{}", out(o), err(o));
    out(o)
}

/// A local page server: the page for GET, an echo of nothing for POST; it keeps every request.
fn serve() -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap_or_else(|e| panic!("{e}"));
    let origin = format!(
        "http://127.0.0.1:{}",
        listener.local_addr().map(|a| a.port()).unwrap_or(0)
    );
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut s = stream;
            let mut buf = vec![0u8; 16384];
            let n = s.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            let status = if req.starts_with("GET /missing ") {
                "404 Not Found"
            } else if req.starts_with("GET /limited ") {
                "429 Too Many Requests"
            } else {
                "200 OK"
            };
            let extra = if req.starts_with("GET /challenge ") {
                "cf-mitigated: challenge\r\n"
            } else {
                ""
            };
            let body = if req.starts_with("GET /robots.txt ") {
                "User-agent: *\nDisallow: /restricted\n"
            } else if req.starts_with("GET / ") {
                PAGE
            } else {
                "<title>Done</title><p>Signed in"
            };
            if let Ok(mut l) = log.lock() {
                l.push(req);
            }
            let _ = write!(
                s,
                "HTTP/1.1 {status}\r\n{extra}content-type: text/html\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (origin, seen)
}

fn page_file(dir: &Dir) -> String {
    let p = dir.0.with_extension("html");
    std::fs::write(&p, PAGE).unwrap_or_else(|e| panic!("{e}"));
    p.display().to_string()
}

fn browse(caged: bool) {
    let dir = Dir::new(if caged { "c" } else { "l" });
    let page = page_file(&dir);
    let mut open = vec!["open", page.as_str(), "--allow-files"];
    if !caged {
        open.push("--no-sandbox");
    }
    // No session yet.
    let o = pageon(&dir, &["click", "e1"]);
    assert_eq!(o.status.code(), Some(2), "{}", err(&o));
    assert!(
        err(&o).contains("start one with: pageon open URL"),
        "{}",
        err(&o)
    );

    let v = ok(&pageon(&dir, &open));
    assert!(v.contains("textbox e1 \"User\""), "{v}");
    assert!(v.trim_end().ends_with("step 0"), "{v}");
    let v = ok(&pageon(&dir, &["type", "e1", "ada"]));
    assert!(v.contains("@diff"), "{v}");
    let v = ok(&pageon(&dir, &["click", "e3"]));
    assert!(v.contains("# \"Hi ada\""), "{v}");
    let v = ok(&pageon(&dir, &["find", "report"]));
    assert!(
        v.contains("named by all words") && v.contains("link e5 \"Report\""),
        "{v}"
    );
    let v = ok(&pageon(&dir, &["view", "markdown"]));
    assert!(v.contains("# Hi ada"), "{v}");
    let v = ok(&pageon(&dir, &["view"]));
    assert!(v.starts_with("@page"), "{v}");

    // A tool error: exit 1, the error and its guidance on stderr.
    let o = pageon(&dir, &["click", "e99"]);
    assert_eq!(o.status.code(), Some(3));
    assert!(
        err(&o).starts_with("error: unknown ref e99\n  "),
        "{}",
        err(&o)
    );

    // Screenshots go to the named file.
    let png = dir.0.with_extension("png");
    let v = ok(&pageon(
        &dir,
        &["screenshot", &png.display().to_string(), "--marks"],
    ));
    assert!(v.contains("wrote "), "{v}");
    let bytes = std::fs::read(&png).unwrap_or_default();
    assert!(bytes.starts_with(b"\x89PNG"), "not a PNG");
    let _ = std::fs::remove_file(&png);

    // Reset to step 1 (typed, not yet greeted).
    let v = ok(&pageon(&dir, &["reset", "1"]));
    assert!(v.contains("step 1"), "{v}");

    // A second session is a separate browser.
    let mut open_b = vec!["-s", "b"];
    open_b.extend_from_slice(&open);
    ok(&pageon(&dir, &open_b));
    let v = ok(&pageon(&dir, &["-s", "b", "view"]));
    assert!(v.contains("textbox e1 \"User\"\n"), "b sees a's text: {v}");
    let v = ok(&pageon(&dir, &["sessions"]));
    assert!(v.contains("b\n  t1 \"Shop\""), "{v}");
    assert!(v.contains("default\n  t1 \"Shop\""), "{v}");

    // Close one; it is gone, the other stays.
    let v = ok(&pageon(&dir, &["close"]));
    assert!(v.contains("closed default"), "{v}");
    let o = pageon(&dir, &["click", "e1"]);
    assert_eq!(o.status.code(), Some(2));
    ok(&pageon(&dir, &["-s", "b", "observe"]));
    ok(&pageon(&dir, &["close", "--all"]));
    let left: Vec<_> = std::fs::read_dir(&dir.0)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !n.ends_with(".log"))
        .collect();
    assert!(left.is_empty(), "{left:?}");
    let _ = std::fs::remove_file(&page);
}

#[test]
fn browse_from_the_shell_caged() {
    browse(true);
}

#[test]
fn browse_from_the_shell_in_process() {
    browse(false);
}

#[test]
fn secrets_stay_out_and_close_writes_state_and_recording() {
    let dir = Dir::new("s");
    private(&dir.0);
    let (origin, seen) = serve();
    let state = dir.0.join("state.json");
    let rec = dir.0.join("run.rec.json");
    let secret = format!("shop@{origin}");
    let v = ok(&pageon(
        &dir,
        &[
            "open",
            &format!("{origin}/"),
            "--private-network",
            "allow",
            "--robots",
            "ignore",
            "--origin",
            &origin,
            "--guard",
            include_str!("common/fixture-guard.sh"),
            "--secret",
            &secret,
            "--save-state",
            &state.display().to_string(),
            "--record",
            &rec.display().to_string(),
        ],
    ));
    assert!(v.contains("textbox e2 \"Password\""), "{v}");
    let mut replies = vec![v];
    replies.push(ok(&pageon(&dir, &["type", "e2", "secret://shop"])));
    replies.push(ok(&pageon(&dir, &["click", "e4"])));
    replies.push(ok(&pageon(&dir, &["view", "requests"])));
    // The page got the value; the agent did not.
    let got = seen.lock().map(|l| l.join("\n")).unwrap_or_default();
    assert!(got.contains(SECRET), "the server never got the secret");
    // Refuse incompatible options before changing the current page.
    let o = pageon(&dir, &["open", &format!("{origin}/"), "--no-js"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(err(&o).contains("different options"), "{}", err(&o));
    ok(&pageon(&dir, &["close"]));
    assert!(state.exists(), "no state written at close");
    assert!(rec.exists(), "no recording written at close");
    // A redacted POST cannot be verified even if the secret is supplied again.
    let o = pageon(
        &dir,
        &["replay", &rec.display().to_string(), "--secret", &secret],
    );
    assert_eq!(o.status.code(), Some(2));
    assert!(out(&o).is_empty());
    assert!(err(&o).contains("sent a secret, which a recording leaves out"));
    assert!(!format!("{}{}", out(&o), err(&o)).contains(SECRET));
    for r in &replies {
        assert!(!r.contains(SECRET), "a reply holds the secret: {r}");
    }
    for entry in std::fs::read_dir(&dir.0).into_iter().flatten().flatten() {
        let text = std::fs::read(entry.path()).unwrap_or_default();
        assert!(
            !String::from_utf8_lossy(&text).contains(SECRET),
            "{} holds the secret",
            entry.path().display()
        );
    }
}

#[test]
fn idle_sessions_close_and_write_their_state() {
    let dir = Dir::new("i");
    let page = page_file(&dir);
    let state = dir.0.join("idle.json");
    ok(&pageon(
        &dir,
        &[
            "open",
            &page,
            "--allow-files",
            "--idle",
            "1s",
            "--save-state",
            &state.display().to_string(),
        ],
    ));
    let mut gone = false;
    for _ in 0..100 {
        std::thread::sleep(std::time::Duration::from_millis(50));
        if !dir.0.join("default.sock").exists() && state.exists() {
            gone = true;
            break;
        }
    }
    assert!(gone, "the idle session is still running");
    let o = pageon(&dir, &["observe"]);
    assert_eq!(o.status.code(), Some(2));
    let _ = std::fs::remove_file(&page);
}

#[test]
#[allow(clippy::disallowed_methods)] // the stall is measured in wall time
fn a_stalled_client_does_not_hold_the_session() {
    let dir = Dir::new("t");
    let page = page_file(&dir);
    ok(&pageon(
        &dir,
        &["open", &page, "--allow-files", "--no-sandbox"],
    ));
    let _stalled = std::os::unix::net::UnixStream::connect(dir.0.join("default.sock"))
        .unwrap_or_else(|e| panic!("{e}"));
    let t = std::time::Instant::now();
    ok(&pageon(&dir, &["find", "report"]));
    assert!(
        t.elapsed() < std::time::Duration::from_secs(8),
        "{:?}",
        t.elapsed()
    );
    let _ = std::fs::remove_file(&page);
}

#[test]
fn dead_sessions_are_noticed() {
    let dir = Dir::new("d");
    let page = page_file(&dir);
    ok(&pageon(
        &dir,
        &["open", &page, "--allow-files", "--no-sandbox"],
    ));
    let log = std::fs::read_to_string(dir.0.join("default.log")).unwrap_or_default();
    let pid: i32 = log
        .split("pid ")
        .nth(1)
        .and_then(|s| s.split(')').next())
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| panic!("no pid in {log}"));
    let _ = std::process::Command::new("kill")
        .args(["-9", &pid.to_string()])
        .status();
    std::thread::sleep(std::time::Duration::from_millis(200));
    let o = pageon(&dir, &["observe"]);
    assert_eq!(o.status.code(), Some(2), "{}", err(&o));
    let v = ok(&pageon(&dir, &["sessions"]));
    assert!(v.contains("no sessions"), "{v}");
    let v = ok(&pageon(
        &dir,
        &["open", &page, "--allow-files", "--no-sandbox"],
    ));
    assert!(v.contains("step 0"), "{v}");
    let _ = std::fs::remove_file(&page);
}

#[test]
fn private_directories_and_plain_names_only() {
    let dir = Dir::new("p");
    std::fs::create_dir_all(&dir.0).unwrap_or_else(|e| panic!("{e}"));
    std::fs::set_permissions(&dir.0, std::fs::Permissions::from_mode(0o755))
        .unwrap_or_else(|e| panic!("{e}"));
    let o = pageon(&dir, &["open", "https://example.com"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(err(&o).contains("is open to other users"), "{}", err(&o));
    let o = pageon(&dir, &["-s", "../x", "observe"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(err(&o).contains("is not a session name"), "{}", err(&o));
    // A fresh directory is created private.
    std::fs::remove_dir_all(&dir.0).unwrap_or_else(|e| panic!("{e}"));
    let page = page_file(&dir);
    ok(&pageon(
        &dir,
        &["open", &page, "--allow-files", "--no-sandbox"],
    ));
    let mode = |p: &Path| {
        std::fs::metadata(p)
            .map(|m| m.permissions().mode() & 0o777)
            .unwrap_or(0)
    };
    assert_eq!(mode(&dir.0), 0o700);
    assert_eq!(mode(&dir.0.join("default.sock")), 0o600);
    assert_eq!(mode(&dir.0.join("default.args")), 0o600);
    let _ = std::fs::remove_file(&page);
}

#[test]
fn the_skill_names_real_commands() {
    let dir = Dir::new("k");
    let skill = ok(&pageon(&dir, &["skill"]));
    assert!(
        skill.starts_with("---\nname: pageon\ndescription: "),
        "{skill}"
    );
    let help = ok(&pageon(&dir, &["--help"]));
    // Every command in the skill's table exists.
    for line in skill.lines().filter(|l| l.starts_with("| `")) {
        let first = line.split('|').nth(1).unwrap_or_default();
        for cmd in first.split('`').skip(1).step_by(2) {
            let word = cmd.split_whitespace().next().unwrap_or_default();
            assert!(
                help.contains(&format!("  {word} ")),
                "{word} (from {cmd:?}) is not a command"
            );
        }
    }
    private(&dir.0);
    let target = dir.0.join("skills");
    let v = ok(&pageon(
        &dir,
        &["skill", "--install", &target.display().to_string()],
    ));
    assert!(v.contains("SKILL.md") && v.contains("installed"), "{v}");
    assert!(skill.contains(&format!("version: {}", env!("CARGO_PKG_VERSION"))));
    assert!(skill.contains("view console") && skill.contains("--dialog"));
    let file = target.join("pageon/SKILL.md");
    std::fs::write(&file, "---\nversion: 0.0.1\n---").unwrap_or_else(|e| panic!("{e}"));
    let updated = ok(&pageon(
        &dir,
        &["skill", "--install", &target.display().to_string()],
    ));
    assert!(updated.contains("was 0.0.1"), "{updated}");
    assert_eq!(
        std::fs::read_to_string(target.join("pageon/SKILL.md")).unwrap_or_default(),
        skill
    );
}

#[test]
#[ignore = "timing: run with --release -- --ignored"]
#[allow(clippy::disallowed_methods)] // a timing harness measures wall time on purpose
fn commands_are_fast() {
    let dir = Dir::new("f");
    let page = page_file(&dir);
    ok(&pageon(&dir, &["open", &page, "--allow-files"]));
    let mut times = Vec::new();
    for _ in 0..20 {
        let t = std::time::Instant::now();
        ok(&pageon(&dir, &["find", "report"]));
        times.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    times.sort_by(f64::total_cmp);
    let median = times[times.len() / 2];
    println!("find over a session: median {median:.1} ms (process start included)");
    assert!(median < 20.0, "{median:.1} ms");
    let _ = std::fs::remove_file(&page);
}

#[test]
fn refusal_is_recoverable_and_dialog_answer_is_local() {
    let dir = Dir::new("recover");
    let page = page_file(&dir);
    assert!(!pageon(&dir, &["open", &page]).status.success());
    assert!(ok(&pageon(&dir, &["sessions"])).contains("no sessions"));
    std::fs::write(&page,r#"<button onclick="this.textContent=confirm('Go?')?'yes':'no'">Ask</button><button onclick="this.textContent=prompt('Name?')">Name</button>"#).unwrap_or_else(|e|panic!("{e}"));
    ok(&pageon(&dir, &["open", &page, "--allow-files"]));
    assert!(!pageon(&dir, &["open", "data:bad"]).status.success());
    assert!(ok(&pageon(&dir, &["view"])).contains("Ask"));
    assert!(ok(&pageon(&dir, &["click", "e1"])).contains("to agree"));
    ok(&pageon(&dir, &["view", "text", "--whole-page"]));
    assert!(ok(&pageon(&dir, &["click", "e1", "--dialog", "accept"])).contains("yes"));
    assert!(ok(&pageon(&dir, &["click", "e1"])).contains("no"));
    assert!(ok(&pageon(&dir, &["click", "e2", "--dialog", "Ada"])).contains("Ada"));
    assert!(
        !pageon(&dir, &["click", "e2", "--dialog", "secret://shop"])
            .status
            .success()
    );
    let _ = std::fs::remove_file(page);
}

#[test]
fn a_session_has_no_client_to_approve_in() {
    let dir = Dir::new("noclient");
    let o = pageon(&dir, &["open", "https://a.example/", "--approve=client"]);
    assert_eq!(o.status.code(), Some(2), "{}", err(&o));
    assert!(err(&o).contains("use --approve"), "{}", err(&o));
    assert!(ok(&pageon(&dir, &["sessions"])).contains("no sessions"));
}

#[test]
fn operator_targets_keep_local_paths_and_explicit_schemes() {
    for (input, expected) in [
        ("example.test/x", "https://example.test/x"),
        ("localhost:8080", "http://localhost:8080"),
        ("0.0.0.0:3000", "https://0.0.0.0:3000"),
        ("127.1:8080", "http://127.1:8080"),
        ("[::1]:8080", "http://[::1]:8080"),
        ("https://localhost/", "https://localhost/"),
        ("about:blank", "about:blank"),
        ("download:17", "download:17"),
    ] {
        assert_eq!(pageon::resolve_target(input), expected);
    }
    assert!(Path::new(&pageon::resolve_target("missing.HTML")).is_absolute());
    if let Some(home) = std::env::home_dir() {
        assert_eq!(
            Path::new(&pageon::resolve_target("~/missing.html")),
            home.join("missing.html")
        );
    }
}

#[test]
fn fetch_masks_credential_links_in_output() {
    let dir = Dir::new("links");
    let page = page_file(&dir);
    std::fs::write(
        &page,
        r#"<a href="https://example.test/path?token=CANARY_TOKEN_987654321">Chapter</a>"#,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    for mode in ["ax", "markdown"] {
        let reply = pageon(&dir, &["fetch", &page, "--allow-files", "--dump", mode]);
        assert!(ok(&reply).contains("Chapter"));
        assert!(!format!("{}{}", out(&reply), err(&reply)).contains("CANARY_TOKEN"));
    }
    let _ = std::fs::remove_file(page);
}

#[test]
fn live_seeds_replay_twice() {
    let dir = Dir::new("seeds");
    private(&dir.0);
    let path = dir.0.join("seeds.html");
    std::fs::write(&path, r#"<p id=result></p><script>
    result.textContent = 'Seeds '+Math.random()+' / '+crypto.getRandomValues(new Uint32Array(2)).join('-')
    </script>"#).unwrap_or_else(|e| panic!("{e}"));
    let file = path.to_string_lossy();
    let log = dir.0.join("run.json");
    let fetch = |flag| {
        ok(&pageon(
            &dir,
            &[
                "fetch",
                &file,
                "--allow-files",
                "--dump",
                "ax",
                flag,
                &log.to_string_lossy(),
            ],
        ))
    };
    let live = fetch("--record");
    assert!(live.contains("Seeds 0.") && live.contains(" / "), "{live}");
    assert_eq!(live, fetch("--replay"));
    assert_eq!(live, fetch("--replay"));
}

#[test]
fn readiness_is_one_line_and_failure_is_immediate() {
    let dir = Dir::new("ready");
    let missing = dir.0.join("missing.json");
    let failed = pageon(
        &dir,
        &["open", "about:blank", "--state", &missing.to_string_lossy()],
    );
    assert_eq!(failed.status.code(), Some(3), "{}", err(&failed));
    assert!(
        err(&failed).contains("did not start") && err(&failed).contains("missing.json"),
        "{}",
        err(&failed)
    );
    let idle = pageon(&dir, &["session", "about:blank", "--idle", "1s"]);
    assert_eq!(idle.stdout, b"ready\n", "{}", err(&idle));
}

#[test]
#[cfg(target_os = "macos")]
fn content_does_not_inherit_the_readiness_pipe() {
    use std::process::Command;

    let dir = Dir::new("pipes");
    ok(&pageon(&dir, &["open", "about:blank"]));
    let log = std::fs::read_to_string(dir.0.join("default.log")).unwrap_or_else(|e| panic!("{e}"));
    let pid = log
        .split_once("(pid ")
        .and_then(|(_, s)| s.split_once(')'))
        .map(|(p, _)| p)
        .unwrap_or_else(|| panic!("no session pid"));
    let child = Command::new("/usr/bin/pgrep")
        .args(["-P", pid])
        .output()
        .unwrap_or_else(|e| panic!("{e}"));
    let child = out(&child);
    let list = |id: &str| {
        let reply = Command::new("/usr/sbin/lsof")
            .args(["-nP", "-p", id])
            .output()
            .unwrap_or_else(|e| panic!("{e}"));
        out(&reply)
            .lines()
            .filter_map(|line| {
                let fields: Vec<_> = line.split_whitespace().collect();
                let fd = fields
                    .get(3)?
                    .trim_end_matches(['u', 'w', 'r'])
                    .parse::<u32>()
                    .ok()?;
                Some((fd, fields[4].to_string(), fields[5].to_string()))
            })
            .collect::<Vec<_>>()
    };
    let parent = list(pid);
    let descriptors = list(child.trim());
    assert_eq!(descriptors.len(), 3, "{descriptors:?}");
    let ready = parent
        .iter()
        .find(|f| f.0 == 1)
        .unwrap_or_else(|| panic!("missing stdout"));
    assert_eq!(ready.1, "PIPE");
    assert!(descriptors.iter().all(|(fd,kind,device)| *fd == 2 || (*fd < 2 && kind == "PIPE" && device != &ready.2)));
    ok(&pageon(&dir, &["close"]));
}

#[test]
fn inline_errors_use_observed_refs_only() {
    let dir = Dir::new("refs");
    let page = page_file(&dir);
    std::fs::write(
        &page,
        r#"
        <button onclick="throw Error('first')">One</button>
        <button onclick="throw Error('second')">Two</button>
        <button onclick="this.remove(); throw Error('gone')">Three</button>
        <button onclick="const =">Broken</button>
        <button onclick="explode()">Helper</button>
        <button onclick="throw Error('handled')">Handled</button>
        <script>
        window.onerror = message => message.includes('handled');
        function explode() {throw Error('helper')}
        const hidden = document.createElement('button');
        hidden.setAttribute('onclick', "throw Error('detached')");
        hidden.click();
        </script>"#,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    ok(&pageon(&dir, &["open", &page, "--allow-files"]));
    for r in ["e2", "e1", "e2", "e4", "e5", "e6", "e3"] {
        let _ = pageon(&dir, &["click", r]);
    }
    let errors = ok(&pageon(&dir, &["view", "errors"]));
    for (name, location) in [
        ("first", "button e1)"),
        ("second", "button e2)"),
        ("gone", "button)"),
        ("detached", "button)"),
    ] {
        assert!(
            errors
                .lines()
                .any(|l| l.contains(name) && l.contains(location)),
            "{errors}"
        );
    }
    assert!(!errors.contains("handled"), "{errors}");
    assert_eq!(errors.matches("button e2)").count(), 2, "{errors}");
    assert!(errors.contains("button e4)"), "{errors}");
    assert!(
        errors
            .lines()
            .any(|l| l.contains("helper") && !l.contains("onclick")),
        "{errors}"
    );
    assert!(ok(&pageon(&dir, &["view", "console"])).contains("button e2)"));
    let _ = std::fs::remove_file(page);
}

#[test]
fn console_is_bounded_quoted_and_non_consuming() {
    let dir = Dir::new("log");
    let page = page_file(&dir);
    std::fs::write(
        &page,
        r#"<script>
    for(let i=0;i<5000;i++)console.log('old '+i+'x'.repeat(100))
    console.info('load');console.warn('line\nbutton e42');console.error('failure')
    </script><button onclick="console.log('click');throw Error('oops')">Run</button>"#,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    ok(&pageon(
        &dir,
        &["open", &page, "--allow-files", "--budget", "180"],
    ));
    ok(&pageon(&dir, &["click", "e1"]));
    let view = ok(&pageon(&dir, &["view", "console"]));
    assert!(pageon_agent::count_tokens(&view) <= 180, "{view}");
    for expected in [
        "dropped",
        "info \"load\"",
        "warn \"line\\nbutton e42\"",
        "error \"failure\"",
        "log \"click\"",
        "oops",
    ] {
        assert!(view.contains(expected), "{expected} in {view}");
    }
    assert_eq!(view, ok(&pageon(&dir, &["view", "console"])));
    assert!(ok(&pageon(&dir, &["view", "errors"])).contains("(onclick of button e1):1:"));
    let _ = std::fs::remove_file(page);
}

#[test]
fn agent_input_mistakes_are_actionable() {
    let dir = Dir::new("typo");
    let page = page_file(&dir);
    ok(&pageon(&dir, &["open", &page, "--allow-files"]));
    let _ = std::fs::remove_file(page);
    let select = pageon(&dir, &["select", "e1", "Alice"]);
    assert!(
        !select.status.success()
            && err(&select).contains("textbox")
            && err(&select).contains("type"),
        "{}",
        err(&select)
    );
    ok(&pageon(&dir, &["click", "e1"]));
    for (spec, suggestion) in [
        ("x Enterr", "Enter"),
        ("ctrl+ArroLeft", "ArrowLeft"),
        ("shft+Tab", "Shift"),
    ] {
        let o = pageon(&dir, &["press", spec]);
        assert!(
            !o.status.success() && err(&o).contains(&format!("did you mean {suggestion}")),
            "{spec}: {}",
            err(&o)
        );
    }
    let view = ok(&pageon(&dir, &["observe", "--full"]));
    assert!(!view.contains("\"x\""), "{view}");
    ok(&pageon(&dir, &["press", "ctrl+a Page_Down F5 ctrl++"]));
}

fn json_reply(dir: &Dir, args: &[&str], code: i32) -> serde_json::Value {
    let output = pageon(dir, args);
    assert_eq!(
        output.status.code(),
        Some(code),
        "{args:?}: {} {}",
        err(&output),
        out(&output)
    );
    assert_eq!(
        out(&output).lines().count(),
        1,
        "{args:?}: {}",
        out(&output)
    );
    let v: serde_json::Value =
        serde_json::from_slice(&output.stdout).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(v["ok"], code == 0, "{v}");
    if code != 0 {
        for k in ["kind", "message", "guidance"] {
            assert!(v["error"][k].as_str().is_some_and(|s| !s.is_empty()), "{v}");
        }
    }
    v
}

#[test]
fn json_is_per_call_and_http_errors_keep_the_page() {
    let dir = Dir::new("json");
    let (origin, _) = serve();
    let missing = format!("{origin}/missing");
    let limited = format!("{origin}/limited");
    let open = json_reply(
        &dir,
        &[
            "open",
            "--json",
            &missing,
            "--private-network",
            "allow",
            "--robots",
            "ignore",
        ],
        4,
    );
    assert_eq!(open["outcome"]["http_status"], 404);
    assert!(
        open["text"]
            .as_str()
            .is_some_and(|t| t.contains("Signed in"))
    );
    let second = json_reply(&dir, &["open", &origin, "--json", "--expect", "url /"], 0);
    assert_eq!(second["expectations"][0]["ok"], true);
    let limited_reply = json_reply(&dir, &["open", &limited, "--json"], 6);
    assert_eq!(limited_reply["error"]["kind"], "refusal");
    let plain = pageon(&dir, &["open", &missing]);
    assert_eq!(plain.status.code(), Some(4));
    assert!(out(&plain).contains("· 404"));
    let first = json_reply(&dir, &["open", &origin, "--json"], 0);
    assert_eq!(first["outcome"]["http_status"], 200);
    assert!(first["step"].is_number());
    assert_eq!(
        json_reply(&dir, &["click", "e999", "--json"], 3)["error"]["kind"],
        "unknown_ref"
    );
    assert_eq!(
        json_reply(
            &dir,
            &["click", "Greet", "--expect", "url /elsewhere", "--json"],
            8
        )["expectations"][0]["ok"],
        false
    );
    assert!(ok(&pageon(&dir, &["view", "text"])).contains("Hi"));
    json_reply(&dir, &["sessions", "--json"], 0);
    json_reply(&dir, &["close", "--json"], 0);
    json_reply(&dir, &["view", "text", "--json"], 2);
    for (url, code) in [(&origin, 0), (&missing, 4), (&limited, 6)] {
        let v = json_reply(
            &dir,
            &[
                "fetch",
                url,
                "--json",
                "--private-network",
                "allow",
                "--robots",
                "ignore",
            ],
            code,
        );
        assert!(v["http_status"].is_number());
    }
}

#[test]
fn json_fetch_errors_and_redaction() {
    let dir = Dir::new("jsonfile");
    let page = page_file(&dir);
    std::fs::write(
        &page,
        r#"<a href="https://shop.test/?token=canary123456789">Link</a>"#,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    for cmd in ["fetch", "open"] {
        let v = json_reply(&dir, &[cmd, &page, "--allow-files", "--json"], 0);
        assert!(!v.to_string().contains("canary123456789"), "{v}");
    }
    let _ = std::fs::remove_file(&page);
    json_reply(&dir, &["fetch", &page, "--allow-files", "--json"], 3);
}

#[test]
fn json_never_echoes_a_denied_password_or_bound_secret() {
    let dir = Dir::new("jsecret");
    let (origin, _) = serve();
    let secret = format!("shop@{origin}");
    json_reply(
        &dir,
        &[
            "open",
            &origin,
            "--secret",
            &secret,
            "--private-network",
            "allow",
            "--robots",
            "ignore",
            "--json",
        ],
        0,
    );
    let denied = json_reply(&dir, &["type", "e2", SECRET, "--json"], 3);
    assert_eq!(denied["error"]["kind"], "password_requires_secret");
    let filled = json_reply(&dir, &["type", "e2", "secret://shop", "--json"], 0);
    let observed = json_reply(&dir, &["observe", "--full", "--json"], 0);
    for v in [denied, filled, observed] {
        assert!(!v.to_string().contains(SECRET));
    }
    for uncaged in [false, true] {
        let mut args = vec![
            "fetch",
            &origin,
            "--json",
            "--robots",
            "ignore",
            "--private-network",
            "allow",
            "--act",
            "press Enterr",
        ];
        if uncaged {
            args.push("--no-sandbox");
        }
        assert_eq!(json_reply(&dir, &args, 3)["error"]["kind"], "invalid_key");
    }
}

#[test]
fn json_redacts_diagnostics_and_validates_checks_before_contact() {
    let dir = Dir::new("jdiag");
    let (origin, seen) = serve();
    let url = format!("{origin}/?token=credentialcanary123");
    for args in [vec!["fetch", &url, "--json"], vec!["open", &url, "--json"]] {
        let o = pageon(&dir, &args);
        assert_eq!(o.status.code(), Some(3));
        assert!(!out(&o).contains("credentialcanary123"));
        assert!(!err(&o).contains("credentialcanary123"));
    }
    json_reply(
        &dir,
        &[
            "fetch",
            &origin,
            "--json",
            "--robots",
            "ignore",
            "--private-network",
            "allow",
            "--act",
            "click e3",
            "--expect",
            "malformed",
        ],
        2,
    );
    assert!(seen.lock().unwrap_or_else(|e| e.into_inner()).is_empty());
}

#[test]
fn formatting_checks_and_session_name_are_not_startup_options() {
    let dir = Dir::new("jopts");
    let (origin, _) = serve();
    let next = format!("{origin}/next");
    let initial = [
        "open",
        "-s",
        "local",
        &origin,
        "--origin",
        &origin,
        "--robots",
        "ignore",
        "--private-network",
        "allow",
        "--expect",
        "url /",
        "--json",
    ];
    json_reply(&dir, &initial, 0);
    let reopened = pageon(
        &dir,
        &[
            "-s",
            "local",
            "open",
            &next,
            "--robots=ignore",
            "--private-network=allow",
            "--origin",
            &origin,
        ],
    );
    assert!(ok(&reopened).contains("Signed in"));
    let conflict = json_reply(
        &dir,
        &[
            "open",
            &origin,
            "-s",
            "local",
            "--private-network",
            "deny",
            "--json",
        ],
        2,
    );
    assert_eq!(conflict["error"]["kind"], "session_options");
    assert!(ok(&pageon(&dir, &["-s", "local", "view", "text"])).contains("Signed in"));
}

/// A program that starts pageon while it opens a pipe elsewhere can pass that pipe on. The
/// session must not keep it: the program would wait for its end as long as the session runs.
#[test]
fn a_session_keeps_no_pipe_of_the_program_that_started_it() {
    let dir = Dir::new("fds");
    private(&dir.0);
    let page = page_file(&dir);
    let mut cmd = std::process::Command::new("/bin/sh");
    cmd.args(["-c", "\"$0\" open \"$1\" --allow-files 7>&1 >/dev/null"])
        .arg(env!("CARGO_BIN_EXE_pageon"))
        .arg(&page)
        .env("PAGEON_SESSIONS", &dir.0)
        .env_remove("PAGEON_SESSION");
    let (send, ended) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = send.send(cmd.output().is_ok_and(|o| o.status.success()));
    });
    let ended = ended.recv_timeout(std::time::Duration::from_secs(30));
    assert!(ok(&pageon(&dir, &["view", "text"])).contains("Shop"));
    ok(&pageon(&dir, &["close"]));
    let _ = std::fs::remove_file(page);
    assert_eq!(ended, Ok(true));
}

#[test]
fn simultaneous_first_opens_leave_the_successful_session_running() {
    let dir = Dir::new("race");
    private(&dir.0);
    let page = page_file(&dir);
    let barrier = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        let failed = scope.spawn(|| {
            barrier.wait();
            pageon(&dir, &["open", "data:bad", "--allow-files", "--json"])
        });
        barrier.wait();
        let success = pageon(&dir, &["open", &page, "--allow-files", "--json"]);
        let failed = failed.join().unwrap_or_else(|_| panic!("worker failed"));
        assert!(success.status.success(), "{}", err(&success));
        assert_eq!(failed.status.code(), Some(3), "{}", err(&failed));
    });
    let _ = std::fs::remove_file(page);
    assert!(ok(&pageon(&dir, &["view", "text"])).contains("Shop"));
    ok(&pageon(&dir, &["tabs", "close"]));
    json_reply(&dir, &["open", "data:bad", "--json"], 3);
    assert!(ok(&pageon(&dir, &["tabs", "list"])).contains("no tabs"));
}

#[test]
fn help_groups_commands_and_scopes_the_session_switch() {
    let dir = Dir::new("jhelp");
    let help = ok(&pageon(&dir, &["--help"]));
    for (heading, example) in [
        ("Session", "open"),
        ("One-shot", "fetch"),
        ("One-shot", "crawl"),
        ("Servers", "mcp"),
        ("Recordings", "replay"),
        ("Setup", "skill"),
    ] {
        let header = format!("{heading}:\n");
        let section = help
            .split_once(&header)
            .map(|(_, r)| r.split("\n\n").next().unwrap_or_default())
            .unwrap_or_default();
        assert!(
            section.contains(&format!("  {example} ")),
            "{heading}: {section}"
        );
    }
    for cmd in ["fetch", "bench", "mcp", "audit", "skill"] {
        assert!(!ok(&pageon(&dir, &[cmd, "--help"])).contains("--session <NAME>"));
    }
    for args in [
        ["fetch", "-s", "test", "./missing.html"],
        ["-s", "test", "fetch", "./missing.html"],
    ] {
        assert_eq!(pageon(&dir, &args).status.code(), Some(2));
    }
}

#[test]
fn conflicting_options_restart_only_an_empty_session() {
    let dir = Dir::new("jrestart");
    let page = page_file(&dir);
    ok(&pageon(&dir, &["open", &page, "--allow-files"]));
    let reopen = ["open", &page, "--allow-files", "--no-js", "--json"];
    assert_eq!(
        json_reply(&dir, &reopen, 2)["error"]["kind"],
        "session_options"
    );
    ok(&pageon(&dir, &["tabs", "close"]));
    let restarted = pageon(&dir, &reopen);
    assert!(err(&restarted).contains("restarted"), "{}", err(&restarted));
    let result: serde_json::Value =
        serde_json::from_str(&ok(&restarted)).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(result["ok"], true);
    assert!(result["text"].as_str().is_some_and(|s| s.contains("Shop")));
    let _ = std::fs::remove_file(page);
}

#[test]
fn challenge_advice_matches_session_lifetime() {
    let dir = Dir::new("help");
    let (origin, seen) = serve();
    let url = format!("{origin}/challenge");
    for (command, hint) in [
        ("fetch", "run it in a terminal"),
        ("open", "pageon takeover"),
    ] {
        let v = json_reply(
            &dir,
            &[
                command,
                &url,
                "--json",
                "--private-network",
                "allow",
                "--robots",
                "ignore",
            ],
            6,
        );
        assert_eq!(v["refusal"]["kind"], "challenge");
        assert!(
            v["error"]["guidance"]
                .as_str()
                .is_some_and(|s| s.contains(hint)),
            "{v}"
        );
    }
    assert_eq!(seen.lock().unwrap_or_else(|e| e.into_inner()).len(), 2);
    ok(&pageon(&dir, &["observe"]));
}

#[test]
fn robots_policy_is_independent_of_network_access() {
    let dir = Dir::new("rep");
    let (origin, seen) = serve();
    let url = format!("{origin}/restricted");
    let requests = || {
        seen.lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|r| r.split_whitespace().nth(1).unwrap_or_default().to_owned())
            .collect::<Vec<_>>()
    };
    let denied = pageon(&dir, &["fetch", &url, "--robots", "ignore"]);
    assert!(!denied.status.success());
    assert!(requests().is_empty());
    let refused = pageon(
        &dir,
        &[
            "fetch",
            &url,
            "--private-network",
            "allow",
            "--robots",
            "respect",
        ],
    );
    assert!(!refused.status.success(), "{}", out(&refused));
    assert_eq!(requests(), ["/robots.txt"]);
    ok(&pageon(
        &dir,
        &[
            "fetch",
            &url,
            "--private-network",
            "allow",
            "--robots",
            "ignore",
        ],
    ));
    assert_eq!(requests(), ["/robots.txt", "/restricted"]);
}

#[test]
fn cli_loopback_is_explicit_and_never_grants_a_private_range() {
    let dir = Dir::new("loopback-guidance");
    let (origin, seen) = serve();
    let refusal = json_reply(&dir, &["open", &origin, "--json"], 3);
    let hint = refusal["error"]["guidance"].as_str().unwrap_or_default();
    assert!(
        hint.contains("--private-network loopback") && !hint.contains("allow"),
        "{hint}"
    );
    assert!(seen.lock().unwrap_or_else(|e| e.into_inner()).is_empty());
    json_reply(
        &dir,
        &["open", &origin, "--private-network", "loopback", "--json"],
        0,
    );
    assert!(!seen.lock().unwrap_or_else(|e| e.into_inner()).is_empty());
    let blocked = json_reply(&dir, &["open", "http://10.1.2.3/", "--json"], 3);
    assert!(
        blocked["error"]["message"]
            .as_str()
            .is_some_and(|s| s.contains("private network") && s.contains("unchanged")),
        "{blocked}"
    );
}

#[test]
fn cli_wait_and_file_guidance_are_shell_commands() {
    let dir = Dir::new("wait-guidance");
    let path = page_file(&dir);
    std::fs::write(
        &path,
        r#"<button onclick="setTimeout(()=>document.body.textContent='done',1500)">Go</button>"#,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let denied = json_reply(&dir, &["open", &path, "--json"], 3);
    assert!(
        denied["error"]["guidance"]
            .as_str()
            .is_some_and(|s| s.contains("--allow-files") && !s.contains("LoadOptions")),
        "{denied}"
    );
    json_reply(&dir, &["open", &path, "--allow-files", "--json"], 0);
    let click = json_reply(&dir, &["click", "e1", "--json"], 0);
    assert!(
        click["text"]
            .as_str()
            .is_some_and(|s| s.contains("pageon wait 1500"))
            && !click.to_string().contains("browser_wait"),
        "{click}"
    );
}

#[test]
fn caged_cli_resolves_paths_in_each_callers_directory() {
    let dir = Dir::new("cwd");
    private(&dir.0);
    let nested = dir.0.join("nested");
    private(&nested);
    std::fs::write(dir.0.join("example.test"), PAGE).unwrap_or_else(|e| panic!("{e}"));
    std::fs::write(nested.join("app.html"), "<h1>Second page</h1>")
        .unwrap_or_else(|e| panic!("{e}"));
    let run = |cwd: &Path, args: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_pageon"))
            .args(args)
            .current_dir(cwd)
            .env("PAGEON_SESSIONS", &dir.0)
            .env_remove("PAGEON_SESSION")
            .output()
            .unwrap_or_else(|e| panic!("{e}"))
    };
    for name in ["app.html", "./app.html"] {
        let output = run(&nested, &["fetch", name]);
        assert!(ok(&output).contains("Second page"));
        assert!(String::from_utf8_lossy(&output.stderr).contains("file:///"));
    }
    let missing = run(&nested, &["fetch", "missing.html"]);
    assert_eq!(missing.status.code(), Some(3));
    assert!(
        String::from_utf8_lossy(&missing.stderr)
            .to_lowercase()
            .contains("no such file")
    );
    // A real file wins over a bare hostname. The .test extension has no supported MIME type.
    let host = run(&dir.0, &["fetch", "example.test"]);
    let reason = String::from_utf8_lossy(&host.stderr);
    assert!(
        reason.contains("file:///")
            && reason.contains("example.test")
            && reason.contains("application/octet-stream"),
        "{reason}"
    );
    std::fs::write(dir.0.join("first.html"), PAGE).unwrap_or_else(|e| panic!("{e}"));
    assert!(ok(&run(&dir.0, &["open", "first.html", "--allow-files"])).contains("Shop"));
    assert!(ok(&run(&nested, &["tabs", "new", "./app.html"])).contains("Second page"));
}

#[test]
fn local_shortcut_pins_one_origin_for_the_session() {
    let dir = Dir::new("one-origin");
    let (a, seen_a) = serve();
    let (b, seen_b) = serve();
    let target = a.replace("http://127.0.0.1", "localhost");
    for invalid in [
        "https://example.test",
        "0.0.0.0:1234",
        "http://user:pass@localhost:80",
        "./page.html",
    ] {
        let reply = json_reply(&dir, &["open", invalid, "--local", "--json"], 2);
        assert_eq!(reply["error"]["kind"], "local_origin");
        assert!(!reply.to_string().contains("user:pass"));
    }
    for flags in [
        ["--private-network", "deny"],
        ["--private-network", "allow"],
        ["--deny-network", "--json"],
    ] {
        assert_eq!(
            pageon(&dir, &["open", &target, "--local", flags[0], flags[1]])
                .status
                .code(),
            Some(2)
        );
    }
    assert!(seen_a.lock().unwrap_or_else(|e| panic!("{e}")).is_empty());
    let opened = ok(&pageon(&dir, &["open", &target, "--local"]));
    assert!(opened.contains(&format!("http://{target}")), "{opened}");
    ok(&pageon(&dir, &["open", &target, "--local"]));
    let other = b.replace("127.0.0.1", "localhost");
    for denied in [&other, &a, "http://10.1.2.3/"] {
        json_reply(&dir, &["open", denied, "--json"], 3);
        assert!(!pageon(&dir, &["tabs", "new", denied]).status.success());
    }
    json_reply(&dir, &["open", &b, "--local", "--json"], 2);
    assert!(ok(&pageon(&dir, &["observe", "--full"])).contains("Shop"));
    ok(&pageon(&dir, &["close"]));
    json_reply(&dir, &["open", &b, "--json"], 3);
    assert!(seen_b.lock().unwrap_or_else(|e| panic!("{e}")).is_empty());
    ok(&pageon(&dir, &["fetch", &target, "--local"]));
    ok(&pageon(&dir, &["audit", &target, "--local"]));
    assert_eq!(
        pageon(&dir, &["bench", &target, "https://example.test", "--local"])
            .status
            .code(),
        Some(2)
    );
}

/// Serves `body` for every path on a loopback port; returns the origin and the request lines.
fn serve_html(body: String) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap_or_else(|e| panic!("{e}"));
    let origin = format!(
        "http://127.0.0.1:{}",
        listener.local_addr().map(|a| a.port()).unwrap_or(0)
    );
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for mut s in listener.incoming().flatten() {
            let mut buf = vec![0u8; 16384];
            let n = s.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            if let Ok(mut l) = log.lock() {
                l.push(req.lines().next().unwrap_or_default().to_string());
            }
            let _ = write!(
                s,
                "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (origin, seen)
}

#[test]
fn local_composes_with_named_origins() {
    let dir = Dir::new("local-plus");
    let (cdn, seen_cdn) = serve_html("document.title = 'cdn ran'".into());
    let (other, seen_other) = serve_html("document.title = 'other ran'".into());
    let (app, seen_app) = serve_html(format!(
        "<title>App</title><script src={cdn}/lib.js></script>\
         <script src={other}/x.js></script><script src=http://10.1.2.3/y.js></script>"
    ));
    let target = app.replace("http://127.0.0.1", "localhost");
    let out = ok(&pageon(
        &dir,
        &[
            "fetch",
            &target,
            "--local",
            "--read-origin",
            &cdn,
            "--dump",
            "ax",
        ],
    ));
    assert!(out.contains("\"cdn ran\""), "{out}");
    let reqs = ok(&pageon(
        &dir,
        &[
            "fetch",
            &target,
            "--local",
            "--read-origin",
            &cdn,
            "--dump",
            "requests",
        ],
    ));
    assert!(
        reqs.contains(&format!("GET blocked script {other}/x.js")),
        "{reqs}"
    );
    assert!(
        reqs.contains("GET blocked script http://10.1.2.3/y.js"),
        "{reqs}"
    );
    let lines = |s: &std::sync::Arc<std::sync::Mutex<Vec<String>>>| {
        s.lock().unwrap_or_else(|e| panic!("{e}")).clone()
    };
    assert!(lines(&seen_app).iter().any(|l| l.starts_with("GET / ")));
    assert!(lines(&seen_cdn).iter().all(|l| l == "GET /lib.js HTTP/1.1"));
    // Another loopback port and a private address stay refused.
    assert!(lines(&seen_other).is_empty(), "{:?}", lines(&seen_other));
    // Sessions compose the same way, and a third origin is still refused.
    ok(&pageon(
        &dir,
        &["open", &target, "--local", "--read-origin", &cdn],
    ));
    let seen = ok(&pageon(&dir, &["observe", "--full"]));
    assert!(seen.contains("cdn ran"), "{seen}\n{:?}", lines(&seen_cdn));
    json_reply(&dir, &["open", &other, "--json"], 3);
    assert!(lines(&seen_other).is_empty());
    ok(&pageon(&dir, &["close"]));
}

#[test]
fn markdown_keeps_session_refs_after_insertion() {
    let dir = Dir::new("markdown");
    let page = page_file(&dir);
    std::fs::write(&page, r#"<main><button onclick="const a=document.createElement('a');a.textContent='Inserted';a.href='/first';this.after(a)">Add</button><a href='?token=SESSION_CREDENTIAL' onclick="event.preventDefault();this.textContent='Clicked'">Existing</a></main>"#).unwrap_or_else(|e|panic!("{e}"));
    ok(&pageon(&dir, &["open", &page, "--allow-files"]));
    ok(&pageon(&dir, &["click", "e1"]));
    let ax = ok(&pageon(&dir, &["observe", "--full"]));
    assert!(
        ax.contains("link e3 \"Inserted\"") && ax.contains("link e2 \"Existing\""),
        "{ax}"
    );
    let v = ok(&pageon(&dir, &["view", "markdown", "--links"]));
    assert!(
        v.contains("[Inserted][e3]") && v.contains("[Existing][e2]"),
        "{v}"
    );
    assert!(
        v.contains("[e3]: ")
            && v.find("[e3]: ") < v.find("[e2]: ")
            && v.contains("token=[redacted]")
            && !v.contains("SESSION_CREDENTIAL"),
        "{v}"
    );
    let bad = pageon(&dir, &["view", "text", "--links"]);
    assert_eq!(bad.status.code(), Some(2));
    assert!(err(&bad).contains("markdown"));
    let clicked = ok(&pageon(&dir, &["click", "e2"]));
    assert!(clicked.contains("Clicked"), "{clicked}");
    ok(&pageon(&dir, &["close"]));
}

#[test]
fn scope_is_checked_before_startup_and_visible_on_the_private_channel() {
    let dir = Dir::new("scope");
    let page = page_file(&dir);
    let invalid = "https://user:MARKER@example.test";
    let error = json_reply(
        &dir,
        &[
            "open",
            &page,
            "--allow-files",
            "--read-origin",
            invalid,
            "--json",
        ],
        2,
    );
    assert_eq!(error["error"]["kind"], "invalid_origin");
    assert!(!error.to_string().contains("MARKER"));
    assert!(!dir.0.join("default.args").exists());
    ok(&pageon(
        &dir,
        &["open", &page, "--allow-files", "--deny-network"],
    ));
    let before = json_reply(&dir, &["tabs", "list", "--json"], 0);
    assert_eq!(before["permissions"]["mode"], "denied");
    let wider = json_reply(
        &dir,
        &[
            "open",
            &page,
            "--allow-files",
            "--origin",
            "https://a.test",
            "--json",
        ],
        2,
    );
    assert_eq!(wider["error"]["kind"], "session_options");
    assert_eq!(
        before["permissions"],
        json_reply(&dir, &["tabs", "list", "--json"], 0)["permissions"]
    );
    ok(&pageon(&dir, &["close"]));
}

#[test]
fn a_committed_write_with_no_reply_is_uncertain() {
    committed_write(false);
}

#[test]
fn host_cancellation_interrupts_a_committed_write_without_retry() {
    committed_write(true);
}

#[allow(clippy::disallowed_methods)] // Local server measures an interrupted HTTP exchange.
fn committed_write(cancel: bool) {
    use pageon::{Live, LoadOptions, Policy, Recording, Sandbox, SandboxOptions};
    use std::time::{Duration, Instant};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let env = Policy::new(Recording::new(Live::default()))
        .read_write([&origin])
        .unwrap()
        .approver(|_| true);
    let mut sb = Sandbox::new(
        env,
        SandboxOptions {
            program: Some(env!("CARGO_BIN_EXE_pageon").into()),
            ..Default::default()
        },
    )
    .unwrap();
    let control = sb.control();
    let server = std::thread::spawn(move || {
        listener.set_nonblocking(true).unwrap();
        let start = Instant::now();
        let mut pending = Vec::new();
        while start.elapsed() < Duration::from_secs(3) {
            let Ok((mut stream, _)) = listener.accept() else {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(1)))
                .unwrap();
            let mut buf = [0; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            if buf[..n].starts_with(b"POST /private-marker ") {
                // Commit once per received request and deliberately withhold the response.
                pending.push(stream);
                if cancel {
                    control.cancel().unwrap();
                }
            } else {
                let body = "<script>fetch('/private-marker',{method:'POST'})</script>";
                write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
            }
        }
        pending.len()
    });
    sb.set_command_timeout(Duration::from_secs(if cancel { 10 } else { 1 }));
    // The page may work until the very end, so that it does not answer in time.
    sb.set_work_budget(Duration::from_secs(10));
    let start = Instant::now();
    let err = sb
        .open_tab(
            &origin,
            LoadOptions {
                robots: false,
                allow_private_network: true,
                ..Default::default()
            },
        )
        .unwrap_err();
    let elapsed = start.elapsed();
    let stop = sb.stop_report().unwrap();
    assert_eq!(
        serde_json::to_value(stop).unwrap(),
        serde_json::json!({
            "kind": if cancel { "cancelled" } else { "deadline" },
            "usage": {"requests": sb.requests_used(), "payload_bytes": sb.payload_bytes_used()},
            "dispatch": "unknown"
        })
    );
    let frozen = sb.usage();
    assert!(matches!(frozen, pageon::Usage::Stopped { sandbox_stop, .. } if sandbox_stop == stop));
    sb.limit_requests(0);
    sb.limit_payload_bytes(0);
    assert_eq!(sb.usage(), frozen);
    assert!(sb.probe().is_err());
    assert_eq!(sb.stop_report(), Some(stop));
    assert_eq!(server.join().unwrap(), 1);
    assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");
    let msg = err.to_string();
    assert_eq!(msg.contains("cancelled by host"), cancel, "{msg}");
    assert!(
        msg.contains("Write outcome unknown") && !msg.contains("private-marker"),
        "{msg}"
    );
    let log = sb.env().inner().log();
    assert!(log.truncated && log.complete.is_none());
    assert!(pageon::Recording::resume(log, 0, Live::default(), true).is_err());
}

#[test]
fn request_ceiling_blocks_the_first_network_request() {
    let dir = Dir::new("request-ceiling");
    let (origin, seen) = serve();
    let result = pageon(
        &dir,
        &[
            "open",
            &origin,
            "--private-network",
            "allow",
            "--max-requests",
            "0",
            "--json",
        ],
    );
    assert_eq!(result.status.code(), Some(3), "{}", err(&result));
    let body: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(body["error"]["kind"], "sandbox_stopped", "{body}");
    assert_eq!(
        body["sandbox_stop"],
        serde_json::json!({
            "kind":"request_limit","usage":{"requests":0,"payload_bytes":0},"dispatch":"none"
        })
    );
    assert!(seen.lock().unwrap().is_empty());
}

#[test]
fn payload_ceiling_is_shared_by_local_navigations() {
    let dir = Dir::new("bytes");
    let page = page_file(&dir);
    ok(&pageon(
        &dir,
        &[
            "open",
            &page,
            "--allow-files",
            "--max-payload-bytes",
            &PAGE.len().to_string(),
        ],
    ));
    let result = pageon(&dir, &["open", &page, "--json"]);
    let _ = std::fs::remove_file(&page);
    assert_eq!(result.status.code(), Some(3), "{}", err(&result));
    let body: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(body["sandbox_stop"]["kind"], "payload_limit", "{body}");
    assert_eq!(body["sandbox_stop"]["usage"]["payload_bytes"], PAGE.len());
    assert!(!out(&result).contains(&page));
}

#[test]
fn usage_reads_do_not_spend_or_start_sessions() {
    let dir = Dir::new("usage");
    let (origin, seen) = serve();
    let missing = pageon(&dir, &["usage", "--json"]);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&missing.stdout).unwrap()["error"]["kind"],
        "no_session"
    );
    ok(&pageon(
        &dir,
        &[
            "open",
            &origin,
            "--private-network",
            "allow",
            "--max-requests",
            "10",
            "--max-payload-bytes",
            "8192",
        ],
    ));
    ok(&pageon(&dir, &["tabs", "new", &origin]));
    let before = json_reply(&dir, &["observe", "--json"], 0);
    let count = seen.lock().unwrap().len();
    let read = || json_reply(&dir, &["usage", "--json"], 0)["usage"].clone();
    let first = read();
    assert_eq!(first["state"], "active", "{first}");
    assert_eq!(
        first["requests"],
        serde_json::json!({"used":count,"limit":10})
    );
    assert_eq!(first["payload_bytes"]["limit"], 8192);
    // The two page loads crossed the sockets; reading usage adds nothing below.
    assert!(
        first["socket_bytes"].as_u64().is_some_and(|n| n > 0),
        "{first}"
    );
    for _ in 1..100 {
        assert_eq!(read(), first);
    }
    let after = json_reply(&dir, &["observe", "--json"], 0);
    assert_eq!(before["text"], after["text"]);
    assert_eq!(seen.lock().unwrap().len(), count);
    assert_eq!(ok(&pageon(&dir, &["usage"])).lines().count(), 1);
}

/// A reader that has gone is no crash, and a person's turn ends when who asked is gone.
#[test]
fn a_client_that_leaves_ends_what_it_asked_for() {
    let (origin, _) = serve_html("<title>T</title><h1>Hello</h1>".into());
    let dir = Dir::new("leaves");
    let o = pageon(&dir, &["open", &origin, "--local"]);
    assert!(o.status.success(), "{o:?}");
    let run = |args: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_pageon"))
            .args(args)
            .env("PAGEON_SESSIONS", &dir.0)
            .env_remove("PAGEON_SESSION")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap_or_else(|e| panic!("{e}"))
    };
    let mut observe = run(&["observe", "--full"]);
    drop(observe.stdout.take());
    let ended = observe.wait_with_output().unwrap_or_else(|e| panic!("{e}"));
    let said = String::from_utf8_lossy(&ended.stderr).into_owned();
    assert!(
        ended.status.success() && !said.contains("panicked"),
        "{said}"
    );

    let mut takeover = run(&["takeover", "a test", "--timeout", "10m"]);
    let mut first = String::new();
    let mut err = std::io::BufReader::new(takeover.stderr.take().unwrap_or_else(|| panic!()));
    std::io::BufRead::read_line(&mut err, &mut first).unwrap_or_else(|e| panic!("{e}"));
    assert!(first.contains("http://127.0.0.1:"), "{first}");
    let _ = takeover.kill();
    let _ = takeover.wait();
    // The session answers again at once: nobody waits for the person.
    #[allow(clippy::disallowed_methods)] // a bound on real time
    let start = std::time::Instant::now();
    let after = pageon(&dir, &["observe", "--full"]);
    assert!(out(&after).contains("Hello"), "{after:?}");
    assert!(start.elapsed() < std::time::Duration::from_secs(20));
}

/// The first view says when nothing may be written, once; a local app may be written to.
#[test]
fn the_first_view_says_where_nothing_may_be_written() {
    let (origin, _) = serve_html("<title>T</title><h1>Hello</h1><button>Go</button>".into());
    let dir = Dir::new("writes");
    let o = pageon(&dir, &["open", &origin, "--private-network", "loopback"]);
    assert!(out(&o).contains("\n@writes to this site are held"), "{o:?}");
    let o = pageon(&dir, &["click", "e1"]);
    assert!(o.status.success() && !out(&o).contains("@writes"), "{o:?}");
    let _ = pageon(&dir, &["close", "--all"]);
    let o = pageon(&dir, &["open", &origin, "--local", "--approve"]);
    assert!(
        out(&o).contains("\n@writes to this site are each approved"),
        "{o:?}"
    );
}
