//! The caged content process: the cage holds, and caged runs equal in-process runs.

mod common;

use common::*;
use pageon::{Action, Budget, Dump, LoadOptions, Mode, Replay, Sandbox, SandboxOptions, Session};
use pageon_env::Log;

fn options() -> SandboxOptions {
    SandboxOptions {
        lookahead: true,
        program: Some(env!("CARGO_BIN_EXE_pageon").into()),
        ..SandboxOptions::default()
    }
}

#[test]
fn the_cage_holds() {
    let mut sb = Sandbox::new(Replay::new(Log::default()), options())
        .unwrap_or_else(|e| panic!("{e}: {}", e.guidance()));
    assert!(sb.receipt().contains("base none, runtime policy v1;"));
    #[cfg(target_os = "linux")]
    assert!(
        sb.receipt().contains("T1, PID namespace on")
            || sb.receipt().contains("T2, PID namespace off"),
        "{}",
        sb.receipt()
    );
    let timing = sb.startup();
    let probe = sb.probe().unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(sb.startup(), timing);
    println!("{}\nprobe: {probe}", sb.receipt());
    for check in [
        "js=ok",
        "read-home=denied",
        "write-tmp=denied",
        "connect=denied",
        "exec=denied",
    ] {
        assert!(
            probe.split_whitespace().any(|entry| entry == check),
            "{probe}"
        );
    }
    assert!(probe.contains("read-passwd=denied"), "{probe}");
    #[cfg(target_os = "macos")]
    for path in ["xcode", "clt", "homebrew"] {
        assert!(probe.contains(&format!("read-{path}=denied")), "{probe}");
    }
}

fn group_exists(pid: u32) -> bool {
    let list = std::process::Command::new("ps")
        .args(["-A", "-o", "pgid="])
        .output()
        .expect("list process groups");
    assert!(list.status.success());
    String::from_utf8_lossy(&list.stdout)
        .split_whitespace()
        .any(|s| s.parse() == Ok(pid))
}

#[test]
fn dropping_a_session_ends_its_run() {
    use std::time::{Duration, Instant};

    let url = "https://shop.test/";
    let mut sb = Sandbox::new(
        Replay::new(site(vec![html(url, "<button>Go</button>")])),
        options(),
    )
    .unwrap();
    let pid = sb.process_id();
    {
        let mut tab = sb.open(url, LoadOptions::default()).unwrap();
        tab.observe().unwrap();
        let branch = tab.lookahead(vec![Action::Click("e1".into())]).unwrap();
        assert_eq!(branch.outcomes.len(), 1);
        assert!(branch.error.is_none());
    }
    assert!(group_exists(pid));
    let mut outside = std::process::Command::new("sleep")
        .arg("15")
        .spawn()
        .unwrap();
    #[allow(clippy::disallowed_methods)] // Process teardown uses wall time.
    let start = Instant::now();
    drop(sb);
    while group_exists(pid) && start.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(20));
    }
    let elapsed = start.elapsed();
    let alive = outside.try_wait().unwrap().is_none();
    if alive {
        outside.kill().unwrap();
        outside.wait().unwrap();
    }
    assert!(alive, "a process outside the run was stopped");
    assert!(elapsed < Duration::from_secs(5), "cleanup took {elapsed:?}");
}

/// The page keeps its process busy, so nobody reads the closed channel.
#[test]
fn a_busy_content_process_ends_with_its_browser() {
    let file = std::env::temp_dir().join(format!("pageon-busy-{}.html", std::process::id()));
    std::fs::write(&file, "<script>for (;;) {}</script>".repeat(20)).expect("write");
    let mut browser = std::process::Command::new(env!("CARGO_BIN_EXE_pageon"))
        .arg("fetch")
        .arg(&file)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn");
    // The first live process whose parent (0) or own (1) number is `id`.
    let find = |column: usize, id: &str| {
        let out = std::process::Command::new("ps")
            .args(["-A", "-o", "ppid=,pid=,stat="])
            .output()
            .expect("ps");
        String::from_utf8_lossy(&out.stdout).lines().find_map(|l| {
            let f: Vec<_> = l.split_whitespace().collect();
            (f[column] == id && !f[2].starts_with('Z')).then(|| f[1].to_string())
        })
    };
    let pause = || std::thread::sleep(std::time::Duration::from_millis(50));
    let content = (0..200)
        .find_map(|_| {
            pause();
            find(0, &browser.id().to_string())
        })
        .expect("a content process");
    // Into the scripts, which run for seconds.
    std::thread::sleep(std::time::Duration::from_millis(1500));
    assert!(find(1, &content).is_some(), "the page is done already");
    browser.kill().expect("kill");
    let _ = browser.wait();
    let gone = (0..60).any(|_| {
        pause();
        find(1, &content).is_none()
    });
    let _ = std::fs::remove_file(&file);
    assert!(gone, "process {content} goes on alone");
}

#[test]
fn a_killed_content_process_is_reported() {
    use std::time::{Duration, Instant};

    // Stop only this test's child while it is waiting for its broker reply.
    #[derive(Default)]
    struct Interrupt(std::cell::Cell<Option<pageon::SandboxControl>>);

    impl pageon::Env for Interrupt {
        fn fetch(
            &self,
            _: &pageon_env::Request,
        ) -> Result<pageon_env::Response, pageon_env::NetError> {
            self.0
                .take()
                .expect("one interrupted request")
                .signal_renderer(libc::SIGKILL)
                .unwrap();
            Err(pageon_env::NetError::ReplayMiss(String::new()))
        }
        fn now_ms(&self) -> Result<u64, pageon_env::NetError> {
            Ok(0)
        }
        fn random_u64(&self) -> Result<u64, pageon_env::NetError> {
            Ok(0)
        }
    }

    let mut sb = Sandbox::new(Interrupt::default(), options()).unwrap();
    sb.env().0.set(Some(sb.control()));
    let timeout = Duration::from_secs(5);
    sb.set_command_timeout(timeout);
    #[allow(clippy::disallowed_methods)] // Process teardown uses wall time.
    let start = Instant::now();
    let error = sb
        .open_tab("https://shop.test/", LoadOptions::default())
        .unwrap_err();
    assert!(start.elapsed() < timeout);
    assert_eq!(sb.stop_report().unwrap().kind, pageon::StopKind::Renderer);
    assert!(sb.env().0.take().is_none());
    assert!(
        error.to_string().contains("the content process exited"),
        "{error}"
    );
    let broken = sb.probe().unwrap_err();
    assert!(broken.to_string().contains("the content process exited"));
    assert_eq!(sb.probe().unwrap_err(), broken);
    let mut fresh = Sandbox::new(Replay::new(Log::default()), options()).unwrap();
    assert!(fresh.probe().unwrap().contains("js=ok"));
}

/// One run's transcript: every observation and outcome, then the final page.
fn transcript_in_process(log: Log, url: &str, actions: &[String]) -> Vec<String> {
    let session = Session::new(miniwob_vault(
        log,
        if url.ends_with("/login-user.html") {
            "login-user"
        } else {
            ""
        },
    ));
    let mut tab = session
        .open(url, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    tab.set_view(Budget::o200k(4000), Mode::Diff);
    let mut out = vec![tab.observe()];
    for a in actions {
        let action: Action = a.parse().unwrap_or_else(|e| panic!("{e}"));
        out.push(match tab.act(action) {
            Ok(o) => o.to_string(),
            Err(e) => format!("error: {e}"),
        });
        out.push(tab.observe());
    }
    out.push(tab.view(Dump::Html, Budget::o200k(4000)));
    out
}

fn transcript_caged(log: Log, url: &str, actions: &[String]) -> Vec<String> {
    let mut sb = Sandbox::new(
        miniwob_vault(
            log,
            if url.ends_with("/login-user.html") {
                "login-user"
            } else {
                ""
            },
        ),
        options(),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let mut tab = sb
        .open(url, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let mut out = vec![tab.observe().unwrap_or_else(|e| panic!("{e}"))];
    for a in actions {
        let action: Action = a.parse().unwrap_or_else(|e| panic!("{e}"));
        out.push(match tab.act(action) {
            Ok(o) => o.to_string(),
            Err(e) => format!("error: {e}"),
        });
        out.push(tab.observe().unwrap_or_else(|e| panic!("{e}")));
    }
    out.push(
        tab.view(Dump::Html, Budget::o200k(4000))
            .unwrap_or_else(|e| panic!("{e}")),
    );
    out
}

#[test]
fn caged_runs_equal_in_process_runs() {
    // A fixture flow: navigation, a POST form with a cookie, history.
    let ex = vec![
        html(
            "https://shop.test/login",
            "<form method=post action=/session><input name=user aria-label=User>\
             <button>Sign in</button></form><a href=/about>About</a>",
        ),
        ex(
            "POST",
            "https://shop.test/session",
            303,
            &[("location", "/account"), ("set-cookie", "sid=1; Path=/")],
            "",
        ),
        html(
            "https://shop.test/account",
            "<h1>Account</h1><div id=out></div><script>out.textContent = document.cookie</script>",
        ),
        html("https://shop.test/login", "<h1>Login again</h1>"),
    ];
    let actions: Vec<String> = ["type e1 ada", "press Enter", "wait 200", "back"]
        .iter()
        .map(ToString::to_string)
        .collect();
    let a = transcript_in_process(site(ex.clone()), "https://shop.test/login", &actions);
    let b = transcript_caged(site(ex), "https://shop.test/login", &actions);
    assert_eq!(a, b, "(fixtures)");
    assert!(
        a.iter()
            .any(|l| l.contains("navigated to \"https://shop.test/account\"")),
        "{a:#?}"
    );

    // MiniWoB tasks: the in-process run picks the actions, the caged run repeats them.
    let Some(rec) = miniwob_log() else {
        println!("skipped MiniWoB: run `uv run pageon-bench setup` in bench/");
        return;
    };
    for task in [
        "click-button",
        "enter-text",
        "login-user",
        "click-checkboxes",
        "choose-list",
    ] {
        let url = format!("{MINIWOB_ORIGIN}miniwob/{task}.html");
        let first = transcript_in_process(rec.clone(), &url, &[]);
        let obs = &first[0];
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
        let actions: Vec<String> = match task {
            "click-button" => vec![format!("click {}", find(obs, "button", &args[0]))],
            "enter-text" => vec![
                format!("type {} {}", refs(obs, "textbox")[0].0, args[0]),
                format!("click {}", find(obs, "button", "Submit")),
            ],
            "login-user" => vec![
                format!("type {} {}", refs(obs, "textbox")[0].0, args[0]),
                format!("type {} secret://fixture", refs(obs, "textbox")[1].0),
                format!("click {}", find(obs, "button", "Login")),
            ],
            "click-checkboxes" => vec![format!("click {}", refs(obs, "checkbox")[0].0)],
            _ => vec![format!("click {}", refs(obs, "combobox")[0].0)],
        };
        let a = transcript_in_process(rec.clone(), &url, &actions);
        let b = transcript_caged(rec.clone(), &url, &actions);
        assert_eq!(a, b, "({task})");
    }
}

#[test]
fn state_crosses_the_cage() {
    let ex = vec![html(
        "https://a.test/",
        "<div id=out></div><script>out.textContent = localStorage.getItem('k') + ' ' + document.cookie; localStorage.setItem('n', '1');</script>",
    )];
    let mut sb = Sandbox::new(Replay::new(site(ex)), options()).unwrap_or_else(|e| panic!("{e}"));
    let state = pageon::StorageState::from_json(
        r#"{"cookies":[{"name":"c","value":"1","domain":"a.test","path":"/","expires":-1,"httpOnly":false,"secure":true,"sameSite":"Lax"}],
            "origins":[{"origin":"https://a.test","localStorage":[{"name":"k","value":"v"}]}]}"#,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    sb.set_storage_state(&state)
        .unwrap_or_else(|e| panic!("{e}"));
    {
        let mut tab = sb
            .open("https://a.test/", LoadOptions::default())
            .unwrap_or_else(|e| panic!("{e}"));
        let text = tab
            .view(Dump::Text, Budget::o200k(100))
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(text.trim(), "v c=1");
    }
    let back = sb.storage_state().unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(back.cookies.len(), 1);
    assert_eq!(back.origins[0].local_storage.len(), 2, "{back:?}");
}

#[test]
#[ignore = "timing; run in release"]
#[allow(clippy::disallowed_methods)] // a timing harness measures wall time on purpose
fn sandbox_overhead() {
    let Some(rec) = miniwob_log() else {
        // A qualification run must measure, never pass empty.
        assert!(std::env::var_os("CI").is_none(), "MiniWoB++ pages missing");
        return;
    };
    let url = format!("{MINIWOB_ORIGIN}miniwob/click-button.html");
    // The first caged start of a freshly built binary includes the OS's one-time check of it
    // (≈ 1.7 s on macOS, once per binary, not per process): warm up first.
    drop(Sandbox::new(Replay::new(rec.clone()), options()).unwrap_or_else(|e| panic!("{e}")));
    let t = std::time::Instant::now();
    let mut sb =
        Sandbox::new(Replay::new(rec.clone()), options()).unwrap_or_else(|e| panic!("{e}"));
    let spawn_ms = t.elapsed().as_secs_f64() * 1000.0;
    let t = std::time::Instant::now();
    let mut tab = sb
        .open(&url, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let open_ms = t.elapsed().as_secs_f64() * 1000.0;
    let obs = tab.observe().unwrap_or_else(|e| panic!("{e}"));
    let r = refs(&obs, "button")[0].0.clone();
    let t = std::time::Instant::now();
    let _ = tab.act(Action::Click(r));
    let click_ms = t.elapsed().as_secs_f64() * 1000.0;
    let session = Session::new(Replay::new(rec));
    let t = std::time::Instant::now();
    let _tab = session
        .open(&url, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let local_ms = t.elapsed().as_secs_f64() * 1000.0;
    println!(
        "sandbox: spawn {spawn_ms:.1} ms, open {open_ms:.1} ms (in-process {local_ms:.1} ms), click {click_ms:.1} ms"
    );
    assert!(spawn_ms <= 100.0, "spawn");
    assert!(click_ms <= 10.0, "click");
    assert!(open_ms <= 2.0 * local_ms + 5.0, "open");
}

#[test]
#[allow(clippy::disallowed_methods)] // Measures the broker's monotonic clock.
fn progress_does_not_renew_a_command() {
    use std::time::{Duration, Instant};
    struct Slow(Replay, std::cell::Cell<usize>);
    impl pageon::Env for Slow {
        fn fetch(
            &self,
            req: &pageon_env::Request,
        ) -> Result<pageon_env::Response, pageon_env::NetError> {
            self.1.set(self.1.get() + 1);
            std::thread::sleep(Duration::from_millis(250));
            self.0.fetch(req)
        }
        fn now_ms(&self) -> Result<u64, pageon_env::NetError> {
            Ok(0)
        }
        fn random_u64(&self) -> Result<u64, pageon_env::NetError> {
            Ok(0)
        }
    }
    let url = |n| format!("https://shop.test/{n}");
    let mut log = Log::default();
    for n in 0..8 {
        log.exchanges.push(redirect(&url(n), &url(n + 1)));
    }
    log.exchanges.push(page(&url(8), 200, &[], "done"));
    log.exchanges.push(page(&url(9), 200, &[], "ready"));
    let mut sb = Sandbox::new(Slow(Replay::new(log), Default::default()), options()).unwrap();
    // The process has started before the limit applies: on a busy machine that takes longer.
    sb.open_tab(&url(9), LoadOptions::default()).unwrap();
    sb.env().1.set(0);
    sb.set_command_timeout(Duration::from_millis(1000));
    let start = Instant::now();
    let result = sb.open_tab(&url(0), LoadOptions::default());
    eprintln!("{} requests in {:?}", sb.env().1.get(), start.elapsed());
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("did not answer within")
    );
    assert!((1..=4).contains(&sb.env().1.get()));
    assert!(sb.probe().is_err());
}

#[test]
#[allow(clippy::disallowed_methods)] // A stopped process cannot drain its input pipe.
fn command_deadline_bounds_a_full_pipe() {
    use std::time::{Duration, Instant};
    let mut sb = Sandbox::new(Replay::new(Log::default()), options()).unwrap();
    let control = sb.control();
    control.signal_renderer(libc::SIGSTOP).unwrap();
    // Rescue a regression without leaving the test process blocked on write.
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    let rescue = std::thread::spawn(move || {
        if rx.recv_timeout(Duration::from_secs(4)).is_err() {
            let _ = control.signal_renderer(libc::SIGCONT);
        }
    });
    let large = format!("https://example.test/{}", "a".repeat(1024 * 1024));
    sb.set_command_timeout(Duration::from_millis(500));
    let start = Instant::now();
    let result = sb.open_tab(&large, LoadOptions::default());
    let elapsed = start.elapsed();
    let _ = tx.send(());
    rescue.join().unwrap();
    assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("did not answer within")
    );
    assert!(sb.probe().is_err());
}

#[test]
#[allow(clippy::disallowed_methods)] // Local server withholds the end of the body.
fn excess_http_bytes_stop_before_the_next_chunk() {
    use std::io::{Read, Write};
    use std::time::{Duration, Instant};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let mut sb = Sandbox::new(pageon::Live::default(), options()).unwrap();
    sb.limit_payload_bytes(3);
    sb.set_command_timeout(Duration::from_secs(3));
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            socket.read_exact(&mut byte).unwrap();
            head.push(byte[0]);
        }
        socket
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 5\r\n\r\nABCD",
            )
            .unwrap();
        socket.read(&mut [0])
    });
    let start = Instant::now();
    let error = sb
        .open_tab(
            &url,
            LoadOptions {
                robots: false,
                allow_private_network: true,
                ..Default::default()
            },
        )
        .unwrap_err();
    let elapsed = start.elapsed();
    assert!(
        error.to_string().contains("payload limit reached"),
        "{error}"
    );
    assert!(elapsed < Duration::from_secs(1), "{elapsed:?}");
    assert_eq!(server.join().unwrap().unwrap(), 0);
    assert_eq!(
        sb.stop_report().unwrap().kind,
        pageon::StopKind::PayloadLimit
    );
    assert!(sb.payload_bytes_used() <= 3);
}

#[test]
fn required_run_memory_never_falls_back() {
    for (parent, mib) in [
        ("", 256),
        ("private-missing-cgroup", 0),
        ("/private-missing-cgroup", 256),
    ] {
        let options = SandboxOptions {
            lookahead: true,
            run_memory: Some(pageon::RunMemoryLimit {
                cgroup: parent.into(),
                mib,
            }),
            ..options()
        };
        let result = Sandbox::new(Replay::new(Log::default()), options);
        let Err(pageon::SandboxError::Cage(message)) = result else {
            panic!("a required limit must be refused before the renderer starts");
        };
        assert!(message.contains("memory"), "{message}");
        assert!(!message.contains("private-missing-cgroup"));
    }
}

#[test]
fn in_process_mcp_refuses_required_run_memory() {
    let opts = pageon::mcp::McpOptions {
        structured: true,
        sandbox: false,
        sandbox_options: SandboxOptions {
            lookahead: true,
            run_memory: Some(pageon::RunMemoryLimit {
                cgroup: "..".into(),
                mib: 256,
            }),
            ..options()
        },
        ..Default::default()
    };
    let output = Written::default();
    let result = pageon::mcp::serve(
        Replay::new(Log::default()),
        opts,
        std::io::empty(),
        output.clone(),
    );
    assert!(matches!(result, Err(e) if e.contains("memory") && e.contains("sandbox")));
    assert!(output.text().is_empty());
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires an exclusive delegated cgroup v2 parent in an isolated Linux test VM"]
fn delegated_run_memory_covers_forks_and_only_its_own_run() {
    let parent = std::path::PathBuf::from(
        std::env::var_os("PAGEON_TEST_CGROUP").expect("absolute delegated parent"),
    );
    assert!(parent.is_absolute());
    let groups = || {
        std::fs::read_dir(&parent)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.is_dir())
            .collect::<Vec<_>>()
    };
    assert!(groups().is_empty(), "use an empty dedicated test parent");
    let start = || {
        let url = "https://shop.test/";
        // A fork writing every page of the live array incurs a second physical copy.
        let body = r#"<button onclick="held.fill(2)">Copy</button>
            <script>const held = new Uint8Array(120 * 1024 * 1024); held.fill(1)</script>"#;
        let sandbox = Sandbox::new(
            Replay::new(site(vec![html(url, body)])),
            SandboxOptions {
                lookahead: true,
                run_memory: Some(pageon::RunMemoryLimit {
                    cgroup: parent.clone(),
                    mib: 200,
                }),
                ..options()
            },
        )
        .unwrap();
        println!("{}", sandbox.receipt());
        assert!(sandbox.receipt().contains("209715200 bytes"));
        assert!(!sandbox.receipt().contains(parent.to_str().unwrap()));
        sandbox
    };
    let mut sibling = start();
    let mut subject = start();
    assert_eq!(groups().len(), 2);
    for group in groups() {
        assert_eq!(
            std::fs::read_to_string(group.join("memory.max"))
                .unwrap()
                .trim(),
            "209715200"
        );
    }
    {
        let mut tab = subject
            .open("https://shop.test/", LoadOptions::default())
            .unwrap();
        let button = find(&tab.observe().unwrap(), "button", "Copy");
        assert!(
            tab.lookahead(vec![format!("click {button}").parse().unwrap()])
                .is_err()
        );
    }
    assert!(subject.memory_limit_reached(), "{}", subject.receipt());
    drop(subject);
    assert_eq!(groups().len(), 1);
    sibling.probe().unwrap();
    sibling.control().signal_renderer(libc::SIGKILL).unwrap();
    assert!(sibling.probe().is_err());
    assert!(!sibling.memory_limit_reached());
    drop(sibling);
    assert!(groups().is_empty());
}

#[test]
#[allow(clippy::disallowed_methods)] // Measure host teardown while the guard is held.
fn cancellation_reaps_the_renderer_before_a_blocked_guard_returns() {
    use pageon::{Policy, Recording, Verdict};
    use rustix::process::{Pid, test_kill_process};
    use std::time::Duration;
    let url = "https://shop.test/";
    let (entered, waiting) = std::sync::mpsc::channel();
    let (release, resume) = std::sync::mpsc::channel();
    let policy =
        Policy::new(Recording::new(Replay::new(site(vec![html(url, "ok")])))).guard(move |_| {
            entered.send(()).unwrap();
            resume.recv_timeout(Duration::from_secs(5)).unwrap();
            Verdict::Allow
        });
    let mut sb = Sandbox::new(policy, options()).unwrap();
    let pid = sb.renderer_id().unwrap();
    assert_eq!(
        pid != sb.process_id(),
        sb.receipt().contains("PID namespace on")
    );
    let control = sb.control();
    let stop = control.clone();
    let worker = std::thread::spawn(move || {
        waiting.recv_timeout(Duration::from_secs(5)).unwrap();
        let start = std::time::Instant::now();
        stop.cancel().unwrap();
        let pid = Pid::from_raw(i32::try_from(pid).unwrap()).unwrap();
        // On T1 the supervised waiter can exit while the kernel is still
        // tearing down the PID namespace. Keep the guard blocked throughout.
        while test_kill_process(pid).is_ok() && start.elapsed() < Duration::from_secs(1) {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(test_kill_process(pid), Err(rustix::io::Errno::SRCH));
        assert!(start.elapsed() < Duration::from_secs(1));
        release.send(()).unwrap();
    });
    let err = sb
        .open_tab(
            url,
            LoadOptions {
                robots: false,
                ..Default::default()
            },
        )
        .unwrap_err();
    worker.join().unwrap();
    let stop = sb.stop_report().unwrap();
    assert_eq!(stop.kind, pageon::StopKind::Cancelled);
    assert_eq!(stop.dispatch, pageon::StopDispatch::None);
    assert!(err.to_string().contains("cancelled by host"), "{err}");
    let log = sb.env().inner().log();
    let refused = |e: &str| e.starts_with("blocked: ");
    assert!(
        log.exchanges
            .iter()
            .all(|e| e.error.as_deref().is_some_and(refused))
    );
    assert!(sb.env().inner().log().truncated);
    assert!(sb.renderer_id().is_none());
    assert!(control.signal_renderer(libc::SIGCONT).is_err());
    assert!(sb.probe().is_err());
    control.cancel().unwrap();
    drop(sb);
    let mut other = Sandbox::new(Replay::new(Log::default()), options()).unwrap();
    control.cancel().unwrap();
    assert_eq!(
        control.signal_renderer(libc::SIGSTOP).unwrap_err().kind(),
        std::io::ErrorKind::NotConnected
    );
    assert!(other.probe().unwrap().contains("js=ok"));
    other.control().cancel().unwrap();
    assert_eq!(other.usage(), pageon::Usage::Unavailable);
    assert!(other.probe().is_err());
    assert!(matches!(other.usage(), pageon::Usage::Stopped { .. }));
}

/// Pair two independent renderers per host. A fresh host resets process-local caches.
#[test]
#[ignore = "timing; run alone in release"]
#[allow(clippy::disallowed_methods)]
fn sandbox_startup() {
    fn launch() -> [u128; 4] {
        let env = Replay::new(Log::default());
        let opts = options();
        let start = std::time::Instant::now();
        let sandbox = Sandbox::new(env, opts).unwrap();
        let elapsed = start.elapsed();
        let timing = sandbox.startup();
        assert_eq!(
            timing.total(),
            timing.prepare + timing.spawn + timing.handshake
        );
        assert!(timing.total() <= elapsed);
        [elapsed, timing.prepare, timing.spawn, timing.handshake].map(|d| d.as_micros())
    }

    const CHILD: &str = "PAGEON_SANDBOX_TIMING_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let pair = [launch(), launch()];
        println!("sandbox_pair={}", serde_json::to_string(&pair).unwrap());
        return;
    }

    let exe = std::env::current_exe().unwrap();
    let mut pairs = Vec::new();
    for _ in 0..11 {
        let output = std::process::Command::new(&exe)
            .env(CHILD, "1")
            .args(["--ignored", "--exact", "sandbox_startup", "--nocapture"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "startup sample failed: {}",
            output.status
        );
        let stdout = String::from_utf8(output.stdout).unwrap();
        let pair = stdout
            .lines()
            .find_map(|line| line.strip_prefix("sandbox_pair="))
            .expect("missing startup sample");
        pairs.push(serde_json::from_str::<[[u128; 4]; 2]>(pair).unwrap());
    }
    for (i, label) in ["ready", "prepare", "spawn", "handshake"]
        .iter()
        .enumerate()
    {
        let mut first: Vec<_> = pairs.iter().map(|p| p[0][i]).collect();
        let mut second: Vec<_> = pairs.iter().map(|p| p[1][i]).collect();
        println!("sandbox {label} us: first={first:?} second={second:?}");
        first.sort_unstable();
        second.sort_unstable();
        println!(
            "sandbox {label} median us: first={} second={}",
            first[5], second[5]
        );
    }
}

#[test]
fn wrapped_caption_respects_session_deadline_and_cleanup() {
    use std::time::{Duration, Instant};
    let url = "https://shop.test/";
    let body = format!(
        "<table style='width:120px'><caption>{}</caption><tr><td><button onclick=\"this.textContent='Selected'\">Order</button></td></tr></table>",
        "wrapped words ".repeat(512)
    );
    let mut sb = Sandbox::new(Replay::new(site(vec![html(url, &body)])), options()).unwrap();
    let mut other = Sandbox::new(
        Replay::new(site(vec![html(url, "<button>Independent</button>")])),
        options(),
    )
    .unwrap();
    let pid = sb.process_id();
    let deadline = Duration::from_secs(5);
    sb.set_command_timeout(deadline);
    #[allow(clippy::disallowed_methods)] // Sandbox deadlines use elapsed wall time.
    let start = Instant::now();
    {
        let mut tab = sb.open(url, LoadOptions::default()).unwrap();
        let order = find(&tab.observe_full().unwrap(), "button", "Order");
        tab.act(Action::Click(order)).unwrap();
        assert!(tab.observe_full().unwrap().contains("Selected"));
    }
    assert!(start.elapsed() < deadline);
    drop(sb);
    while group_exists(pid) && start.elapsed() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!group_exists(pid));
    assert!(
        other
            .open(url, LoadOptions::default())
            .unwrap()
            .observe()
            .unwrap()
            .contains("Independent")
    );
}

/// A sandbox started without lookahead denies its content process fork: pages load and act
/// as before, and a lookahead is refused by name instead of failing inside the cage.
#[test]
fn without_lookahead_the_content_process_may_not_fork() {
    let url = "https://shop.test/";
    let mut sb = Sandbox::new(
        Replay::new(site(vec![html(
            url,
            "<button onclick=\"this.textContent='Done'\">Go</button>",
        )])),
        SandboxOptions {
            lookahead: false,
            ..options()
        },
    )
    .unwrap();
    let mut tab = sb.open(url, LoadOptions::default()).unwrap();
    tab.observe().unwrap();
    tab.act(Action::Click("e1".into())).unwrap();
    assert!(tab.observe().unwrap().contains("Done"));
    let refused = tab.lookahead(vec![Action::Click("e1".into())]).unwrap_err();
    assert!(
        refused.to_string().contains("without lookahead"),
        "{refused}"
    );
}
