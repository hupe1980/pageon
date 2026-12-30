//! The `pageon fetch` command over recordings: dumps, summary, every exit code with guidance.

mod common;

use assert_cmd::Command;
use common::*;

fn pageon() -> Command {
    Command::cargo_bin("pageon").unwrap_or_else(|e| panic!("{e}"))
}

fn run(args: &[&str]) -> (i32, String, String) {
    let out = pageon()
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
fn dumps_and_summary() {
    let rec = file(
        "article",
        &log(vec![page(
            "https://a.test/",
            200,
            &[("content-type", "text/html")],
            ARTICLE,
        )]),
    );
    let rec = rec.to_string_lossy();
    let (code, out, err) = run(&["fetch", "https://a.test/", "--replay", &rec]);
    assert_eq!(code, 0, "{err}");
    assert!(
        out.starts_with("Home\nTitle\nFirst bold paragraph."),
        "{out}"
    );
    assert_eq!(
        err.trim(),
        format!(
            "https://a.test/ · 200 · text/html · windows-1252 (default) · {} B · 42 ms",
            ARTICLE.len()
        )
    );
    let (_, html, _) = run(&[
        "fetch",
        "https://a.test/",
        "--replay",
        &rec,
        "--dump",
        "html",
    ]);
    assert!(html.starts_with("<!DOCTYPE html><html><head><title>Article</title>"));
    let (_, tree, _) = run(&[
        "fetch",
        "https://a.test/",
        "--replay",
        &rec,
        "--dump",
        "tree",
    ]);
    assert!(tree.contains("\n      a href=\"/\" \"Home\"\n"), "{tree}");
    // Byte-identical across runs.
    assert_eq!(
        run(&[
            "fetch",
            "https://a.test/",
            "--replay",
            &rec,
            "--dump",
            "tree"
        ])
        .1,
        tree
    );
}

#[test]
fn exit_codes_and_guidance() {
    let cases: Vec<(&str, pageon_env::Log, i32, &str)> = vec![
        (
            "http-error",
            log(vec![page("https://a.test/", 500, &[], "<p>oops</p>")]),
            4,
            "server's error page",
        ),
        (
            "pdf",
            log(vec![bytes("https://a.test/", "application/pdf", b"%PDF")]),
            3,
            "--convert",
        ),
        ("miss", log(vec![]), 5, "--record"),
        (
            "loop",
            log((0..22)
                .map(|n| match n % 2 {
                    0 => redirect("https://a.test/", "https://a.test/b"),
                    _ => redirect("https://a.test/b", "https://a.test/"),
                })
                .collect()),
            3,
            "report the loop",
        ),
    ];
    for (name, l, want, hint) in cases {
        let rec = file(name, &l);
        let (code, _, err) = run(&[
            "fetch",
            "https://a.test/",
            "--replay",
            &rec.to_string_lossy(),
        ]);
        assert_eq!(code, want, "{name}: {err}");
        assert!(
            err.contains("error: ") && err.contains(hint),
            "{name}: {err}"
        );
    }
    let (code, _, err) = run(&["fetch", "ftp://a.test/"]);
    assert_eq!(code, 3);
    assert!(err.contains("http:, https: and file:"), "{err}");
    let (code, _, err) = run(&["fetch", "/definitely/not/here.html"]);
    assert_eq!(code, 3);
    assert!(
        err.contains("no such file: /definitely/not/here.html") && err.contains("check the path"),
        "{err}"
    );
    let (code, _, _) = run(&["fetch"]);
    assert_eq!(code, 2, "usage error");
    let (code, _, err) = run(&["fetch", "https://a.test/", "--replay", "/no/such.rec.json"]);
    assert_eq!(code, 3);
    assert!(err.contains("--record"), "{err}");
}

#[test]
fn local_files_load_without_network() {
    let dir = std::env::temp_dir().join(format!("pageon-cli-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{e}"));
    let p = dir.join("page.html");
    std::fs::write(&p, ARTICLE).unwrap_or_else(|e| panic!("{e}"));
    let (code, out, err) = run(&["fetch", &p.to_string_lossy()]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("First bold paragraph."));
    assert!(err.starts_with("file://"), "{err}");

    // The query and the fragment belong to the page, as a path and as a URL.
    std::fs::write(&p, "<p>it says <script>document.querySelector('p').append(location.search + location.hash)</script>")
        .unwrap_or_else(|e| panic!("{e}"));
    let path = format!("{}?x=1#top", p.display());
    for input in [path.clone(), format!("file://{path}")] {
        let (code, out, err) = run(&["fetch", &input]);
        assert_eq!(code, 0, "{input}: {err}");
        assert!(out.contains("it says ?x=1#top"), "{input}: {out}");
    }
    // A file whose name holds the character wins.
    let odd = dir.join("who?.html");
    std::fs::write(&odd, "<p>an odd name").unwrap_or_else(|e| panic!("{e}"));
    let (code, out, err) = run(&["fetch", &odd.to_string_lossy()]);
    assert!(code == 0 && out.contains("an odd name"), "{err}");
}

#[test]
fn network_flags() {
    let mut l = log(vec![
        page(
            "https://a.test/",
            200,
            &[("content-type", "text/html")],
            "<script>fetch('http://10.0.0.1/x').catch(() => {})</script>",
        ),
        page(
            "http://localhost:3000/",
            200,
            &[("content-type", "text/html")],
            "<p>local</p>",
        ),
    ]);
    l.clock = (0..32).collect();
    l.random = vec![1; 8];
    let rec = file("network", &l);
    let rec = rec.to_string_lossy();

    let (code, out, err) = run(&[
        "fetch",
        "https://a.test/",
        "--replay",
        &rec,
        "--dump",
        "requests",
    ]);
    assert_eq!(code, 0, "{err}");
    // Each line ends with its timing (`· 0 ms at 0.00 s`), which varies.
    let lines: String = out
        .lines()
        .map(|l| format!("{}\n", l.split(" · ").next().unwrap_or(l)))
        .collect();
    assert!(out.lines().all(|l| l.contains(" ms at ")), "{out}");
    assert_eq!(
        lines,
        "GET 200 document https://a.test/\nGET blocked fetch http://10.0.0.1/x (private network address 10.0.0.1)\n"
    );
    assert!(
        err.contains("2 requests · 1 blocked (--dump requests)"),
        "{err}"
    );

    let (code, _, err) = run(&["fetch", "http://localhost:3000/", "--replay", &rec]);
    assert_eq!(code, 3);
    assert!(
        err.contains("blocked http://localhost:3000/: private network address localhost")
            && err.contains("--private-network loopback"),
        "{err}"
    );
    let (code, out, err) = run(&[
        "fetch",
        "http://localhost:3000/",
        "--replay",
        &rec,
        "--private-network",
        "allow",
    ]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(out, "local\n");

    let (code, _, err) = run(&[
        "fetch",
        "https://a.test/",
        "--replay",
        &rec,
        "--state",
        "/nonexistent/state.json",
    ]);
    assert_eq!(code, 3);
    assert!(err.contains("check that the file exists"), "{err}");
}

#[test]
fn actions_from_the_command_line() {
    let mut l = log(vec![
        page(
            "https://a.test/",
            200,
            &[("content-type", "text/html")],
            "<a href=/next>Next</a><button disabled>Off</button>",
        ),
        page(
            "https://a.test/next",
            200,
            &[("content-type", "text/html")],
            "<h1>Next page</h1>",
        ),
    ]);
    l.clock = (0..64).collect();
    l.random = vec![1; 16];
    let rec = file("act", &l);
    let rec = rec.to_string_lossy();
    let (code, out, err) = run(&[
        "fetch",
        "https://a.test/",
        "--replay",
        &rec,
        "--act",
        "click e1",
        "--dump",
        "ax",
    ]);
    assert_eq!(code, 0, "{err}");
    assert!(
        err.contains("ok click e1 · navigated to \"https://a.test/next\""),
        "{err}"
    );
    assert!(out.contains("# \"Next page\""), "{out}");
    let (code, _, err) = run(&[
        "fetch",
        "https://a.test/",
        "--replay",
        &rec,
        "--act",
        "click e2",
    ]);
    assert_eq!(code, 3);
    assert!(
        err.contains("e2 is not actionable: disabled") && err.contains("wait until it is enabled"),
        "{err}"
    );
    let (code, _, err) = run(&[
        "fetch",
        "https://a.test/",
        "--replay",
        &rec,
        "--act",
        "jump e1",
    ]);
    assert_eq!(code, 2);
    assert!(err.contains("unknown action"), "{err}");
}

#[test]
fn sandbox_policy_secrets_and_state_from_the_command_line() {
    let dir = std::env::temp_dir().join(format!("pageon-cli-008-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{e}"));
    let mut l = log(vec![page(
        "https://a.test/",
        200,
        &[("content-type", "text/html")],
        "<input type=password aria-label=Password><div id=out></div>\
             <script>out.textContent = (localStorage.getItem('k') || '-') + ' ' + document.cookie;\
             localStorage.setItem('seen', '1'); fetch('https://evil.test/x').catch(() => {});</script>",
    )]);
    l.clock = (0..64).collect();
    l.random = vec![1; 16];
    let rec = file("cli008", &l);
    let rec = rec.to_string_lossy();
    let state = dir.join("state.json");
    std::fs::write(
        &state,
        r#"{"cookies":[{"name":"c","value":"1","domain":"a.test","path":"/","expires":-1,"httpOnly":false,"secure":true,"sameSite":"Lax"}],
            "origins":[{"origin":"https://a.test","localStorage":[{"name":"k","value":"v"}]}]}"#,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let saved = dir.join("saved.json");
    let out = pageon()
        .args([
            "fetch",
            "https://a.test/",
            "--replay",
            &rec,
            "--origin",
            "https://a.test",
            "--state",
            &state.to_string_lossy(),
            "--save-state",
            &saved.to_string_lossy(),
            "--secret",
            "pw@https://a.test",
            "--act",
            "type e1 secret://pw",
            "--dump",
            "requests",
        ])
        .env("PAGEON_SECRET_PW", "s3cr3t-value")
        .output()
        .unwrap_or_else(|e| panic!("{e}"));
    let (stdout, stderr) = (
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    assert_eq!(out.status.code(), Some(0), "{stderr}");
    assert!(stderr.contains("ok type e1 \"secret://pw\""), "{stderr}");
    assert!(stdout.contains("GET blocked fetch https://evil.test/x (policy: https://evil.test is outside the task's origins)"), "{stdout}");
    for text in [&stdout, &stderr] {
        assert!(!text.contains("s3cr3t-value"), "{text}");
    }
    let saved_path = saved.to_string_lossy().to_string();
    let saved = std::fs::read_to_string(&saved).unwrap_or_default();
    assert!(
        saved.contains("\"seen\"") && saved.contains("\"name\": \"c\""),
        "{saved}"
    );
    // The state names the profile it was earned under; loading it under another says so.
    assert!(saved.contains("\"profile\": \"agent\""), "{saved}");
    let (_, _, err) = run(&[
        "fetch",
        "https://a.test/",
        "--replay",
        &rec,
        "--state",
        &saved_path,
        "--profile",
        "chrome",
    ]);
    assert!(
        err.contains("was saved under the agent profile and loads under chrome:"),
        "{err}"
    );
    let (_, _, err) = run(&[
        "fetch",
        "https://a.test/",
        "--replay",
        &rec,
        "--state",
        &saved_path,
    ]);
    assert!(!err.contains("saved under"), "{err}");
    // A missing secret value says how to provide it.
    let (code, _, err) = run(&[
        "fetch",
        "https://a.test/",
        "--replay",
        &rec,
        "--secret",
        "nope@https://a.test",
    ]);
    assert_eq!(code, 2);
    assert!(err.contains("PAGEON_SECRET_NOPE"), "{err}");
}

#[test]
fn page_text_cannot_drive_the_terminal() {
    let rec = file(
        "escapes",
        &log(vec![page(
            "https://a.test/",
            200,
            &[("content-type", "text/html; charset=utf-8")],
            "<title>T\u{1b}]0;pwned\u{7}</title><p>before\u{1b}[2Jafter\u{9b}31m red\ttab</p>",
        )]),
    );
    let rec = rec.to_string_lossy();
    for dump in ["text", "html", "ax"] {
        let (code, out, err) = run(&["fetch", "https://a.test/", "--replay", &rec, "--dump", dump]);
        assert_eq!(code, 0, "{err}");
        for s in [&out, &err] {
            assert!(
                !s.chars().any(|c| c.is_control() && c != '\n' && c != '\t'),
                "{dump}: a raw control character: {s:?}"
            );
        }
        assert!(
            out.contains("\\u001b") || out.contains("\\u001B"),
            "{dump}: {out}"
        );
    }
    let (_, out, _) = run(&["fetch", "https://a.test/", "--replay", &rec]);
    assert!(
        out.contains("before\\u001b[2Jafter\\u009b31m red tab"),
        "{out}"
    );
}

#[test]
fn local_mode_checks_page_requests_against_the_explicit_origin() {
    let mut l = log(vec![page(
        "http://localhost:3000/",
        200,
        &[("content-type", "text/html")],
        "<script>for (const url of ['http://localhost:3001/x', 'http://10.0.0.1/x', 'http://other.test/x']) fetch(url).catch(() => {})</script>",
    )]);
    l.clock = (0..100).collect();
    l.random = vec![1; 16];
    let rec = file("local-scope", &l);
    let (code, out, err) = run(&[
        "fetch",
        "localhost:3000",
        "--local",
        "--replay",
        &rec.to_string_lossy(),
        "--dump",
        "requests",
    ]);
    assert_eq!(code, 0, "{err}");
    for host in ["localhost:3001", "10.0.0.1", "other.test"] {
        assert!(
            out.contains(&format!("GET blocked fetch http://{host}/x")),
            "{out}"
        );
    }
}

#[test]
fn invalid_grants_have_structured_redacted_errors() {
    let (code, stdout, stderr) = run(&[
        "fetch",
        "https://shop.test",
        "--json",
        "--origin",
        "https://shop.test",
        "--origin",
        "https://user:MARKER@outside.test",
    ]);
    assert_eq!(code, 2);
    let response: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(response["error"]["kind"], "invalid_origin");
    assert!(
        response["error"]["message"]
            .as_str()
            .unwrap()
            .contains("read_write[1]")
    );
    assert!(!stdout.contains("MARKER") && !stderr.contains("MARKER"));
}

#[test]
fn ambiguous_edits_offer_only_fresh_refs() {
    let url = "https://a.test/";
    let rec = file(
        "edit-recovery",
        &site(vec![html(
            url,
            r#"
        <div id="rows"><button>Edit</button></div><button id="swap">Swap</button>
        <script>document.getElementById('swap').onclick = () => {
          document.getElementById('rows').innerHTML = '<button>Edit</button><button>Edit</button><input type=password value=PRIVATE_MARKER>';
        };</script>"#,
        )]),
    );
    for budget in ["64", "4000"] {
        let (code, _, err) = run(&[
            "fetch",
            url,
            "--replay",
            &rec.to_string_lossy(),
            "--budget",
            budget,
            "--act",
            "click e2",
            "--act",
            "click e1",
        ]);
        assert_eq!(code, 3, "{err}");
        assert!(err.contains("button \"Edit\": e3, e4"), "{err}");
        assert!(!err.contains("PRIVATE_MARKER"));
    }
}

#[test]
fn only_bare_content_enters_the_renderer_directly() {
    let (code, stdout, stderr) = run(&["content"]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(stdout, "{\"hello\":{\"pageon\":1}}\n");
    assert!(stderr.is_empty());
    let (code, stdout, _) = run(&["content", "--unknown"]);
    assert_eq!(code, 2);
    assert!(stdout.is_empty());
    let (code, stdout, _) = run(&["content", "--help"]);
    assert_eq!(code, 0);
    assert!(stdout.contains("--probe"));
    assert!(!stdout.contains("hello"));
}

#[test]
fn drawn_pages_say_so_in_the_header() {
    let ax = |name: &str, html: &str| {
        let rec = file(
            name,
            &log(vec![page(
                "https://a.test/",
                200,
                &[("content-type", "text/html")],
                html,
            )]),
        );
        let (code, out, err) = run(&[
            "fetch",
            "https://a.test/",
            "--replay",
            &rec.to_string_lossy(),
            "--dump",
            "ax",
        ]);
        assert_eq!(code, 0, "{err}");
        out.lines().next().unwrap_or_default().to_string()
    };
    let full = "style='display:block;width:100vw;height:100vh;margin:0'";
    let canvas = ax(
        "pixels-canvas",
        &format!("<body style=margin:0><canvas {full}></canvas>"),
    );
    assert!(canvas.contains(" pixels:100%"), "{canvas}");
    let image = ax(
        "pixels-img",
        &format!("<body style=margin:0><img {full} src=data:,>"),
    );
    assert!(image.contains(" pixels:"), "{image}");
    for (name, html) in [
        ("pixels-alt", format!("<body style=margin:0><img {full} alt='A chart of sales' src=data:,>")),
        ("pixels-small", "<p>Text<canvas width=50 height=50></canvas>".to_string()),
        ("pixels-hidden", "<body style=margin:0><canvas style='display:block;width:100vw;height:100vh;visibility:hidden'></canvas><p>Hi".to_string()),
    ] {
        let h = ax(name, &html);
        assert!(!h.contains("pixels:"), "{name}: {h}");
    }
}

#[test]
fn workflow_export_writes_a_playwright_test_or_nothing() {
    let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
    let good = dir.path().join("good.flow.json");
    std::fs::write(
        &good,
        r#"{"workflow":1,"start":"https://shop.test/","params":[{"name":"q","default":"socks"}],
            "steps":[{"do":"type","target":{"role":"searchbox","name":"Search"},"text":"{{q}}"},
                     {"do":"press","key":"Enter","check":["see \"results\""]}]}"#,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let out = dir.path().join("shop.spec.ts");
    let (code, _, err) = run(&[
        "workflow",
        "export",
        &good.to_string_lossy(),
        "-o",
        &out.to_string_lossy(),
    ]);
    assert_eq!(code, 0, "{err}");
    assert!(
        err.contains("exported 2 steps as a Playwright test; it reads PAGEON_PARAM_Q"),
        "{err}"
    );
    let test = std::fs::read_to_string(&out).unwrap_or_else(|e| panic!("{e}"));
    assert!(
        test.contains("await page.keyboard.press(\"Enter\");"),
        "{test}"
    );

    let bad = dir.path().join("bad.flow.json");
    std::fs::write(
        &bad,
        r#"{"workflow":1,"start":"https://shop.test/","steps":[{"do":"click","target":{"ref":"e5"}}]}"#,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let none = dir.path().join("none.spec.ts");
    let (code, out_text, err) = run(&[
        "workflow",
        "export",
        &bad.to_string_lossy(),
        "-o",
        &none.to_string_lossy(),
    ]);
    assert_eq!(code, 2, "{err}");
    assert!(out_text.is_empty());
    assert!(
        err.contains("step 1 (click e5 (recorded ref)): e5 is a recorded ref"),
        "{err}"
    );
    assert!(!none.exists());
}

#[test]
fn a_replay_scrolls_as_far_as_the_recording() {
    let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
    let page = dir.path().join("long.html");
    let rec = dir.path().join("long.rec.json");
    std::fs::write(
        &page,
        "<!doctype html><title>t</title><p id=n>none</p><div style=height:90000px></div><script>\
         let n = 0; addEventListener('scroll', () => { document.getElementById('n').textContent = `moved ${++n} times`; });</script>",
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let (page, rec) = (page.to_string_lossy(), rec.to_string_lossy());
    let down = "scroll down";
    let (code, _, err) = run(&[
        "fetch", &page, "--record", &rec, "--act", down, "--act", down, "--act", down,
    ]);
    assert_eq!(code, 0, "{err}");
    let view = ["--dump", "markdown", "--whole-page"];
    let (_, out, err) = run(&[&["fetch", &page, "--replay", &rec][..], &view].concat());
    assert!(out.contains("moved 3 times"), "{out}{err}");
    let (_, out, err) = run(&[&["fetch", &page][..], &view].concat());
    assert!(out.contains("moved 50 times"), "{out}{err}");
}

/// `--viewport` is the window of the page: its scripts, dumps and screenshots.
#[test]
fn the_viewport_is_the_window_of_the_page() {
    let rec = file(
        "viewport",
        &site(vec![html(
            "https://a.test/",
            "<p id=o></p><script>o.textContent = innerWidth + ' wide'</script>",
        )]),
    );
    let rec = rec.to_string_lossy();
    let dir = tempfile::tempdir().unwrap();
    let png = dir.path().join("a.png");
    let png = png.to_string_lossy();
    let page = ["fetch", "https://a.test/", "--replay", &rec, "--viewport"];
    let (code, out, err) = run(&[&page[..], &["390x844", "--dump", "text"]].concat());
    assert_eq!((code, out.trim()), (0, "390 wide"), "{err}");
    let (code, _, err) = run(&[&page[..], &["390x844", "--screenshot", &png]].concat());
    assert_eq!(code, 0, "{err}");
    let bytes = std::fs::read(&*png).unwrap();
    assert_eq!(bytes[16..24], [0, 0, 1, 134, 0, 0, 3, 76]);
    let (code, _, err) = run(&[&page[..], &["0x5"]].concat());
    assert_eq!(code, 2);
    assert!(err.contains("1 to 16384 px"), "{err}");
}

/// What a page takes away out of view is there when the whole page is read, a list fills the
/// window, and a feed without an end ends.
#[test]
fn a_whole_page_is_read_at_once() {
    let hides = "<!doctype html><title>t</title><style>body{margin:0}section{height:2000px}</style>\
         <section><p>first part</p></section><section><p>second part</p></section><section><p>third part</p></section>\
         <script>document.querySelectorAll('section').forEach((s)=>new IntersectionObserver(([e])=>{\
         s.firstElementChild.style.display=e.isIntersecting?'':'none'}).observe(s))</script>";
    let list = "<!doctype html><title>t</title><style>body{margin:0}#v{height:100vh;overflow:auto}p{margin:0;height:30px}</style>\
         <div id=v><div id=c style='height:9000px'></div></div><script>const draw=()=>{const a=Math.floor(v.scrollTop/30),n=Math.min(Math.ceil(v.clientHeight/30),300-a);\
         c.innerHTML=Array.from({length:n},(_,i)=>`<p>row ${a+i}.</p>`).join('')};new ResizeObserver(draw).observe(v);v.onscroll=draw;draw()</script>";
    let endless = "<!doctype html><title>t</title><div id=l></div><div id=s style='height:10px'></div><script>let n=0;\
         setInterval(()=>{if(s.getBoundingClientRect().top<innerHeight+200)for(let i=0;i<20;i++){const p=document.createElement('p');p.textContent=`item ${++n}.`;l.append(p)}},50)</script>";
    let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
    let read = |name: &str, body: &str, more: &[&str]| {
        let page = dir.path().join(name);
        std::fs::write(&page, body).unwrap_or_else(|e| panic!("{e}"));
        let page = page.to_string_lossy();
        let view = [
            "fetch",
            &page,
            "--dump",
            "markdown",
            "--whole-page",
            "--budget",
            "100000",
        ];
        let (code, out, err) = run(&[&view[..], more].concat());
        assert_eq!(code, 0, "{err}");
        out
    };
    let png = dir.path().join("a.png");
    let out = read(
        "hides.html",
        hides,
        &[
            "--viewport",
            "800x600",
            "--screenshot",
            &png.to_string_lossy(),
        ],
    );
    for part in ["first part", "second part", "third part"] {
        assert!(out.contains(part), "{out}");
    }
    // The picture has the size the caller asked for.
    let bytes = std::fs::read(&png).unwrap_or_else(|e| panic!("{e}"));
    let side =
        |at: usize| u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
    assert_eq!((side(16), side(20)), (800, 600));
    let out = read("list.html", list, &[]);
    assert_eq!(out.matches("row ").count(), 300, "{out}");
    // Recorded and read again: the same steps, the same text.
    let rec = dir.path().join("endless.rec.json");
    let rec = rec.to_string_lossy();
    let live = read(
        "endless.html",
        endless,
        &["--timeout", "20s", "--record", &rec],
    );
    assert!(live.contains("item 20."), "{live}");
    let again = read("endless.html", endless, &["--replay", &rec]);
    assert_eq!(live, again);
}
