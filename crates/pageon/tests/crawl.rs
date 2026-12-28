//! `pageon crawl` against a loopback site: what is saved, what is never requested, politeness
//! in the server's own request log, refusals with their ways forward, recrawls and discovery.

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde_json::Value;

/// One request the fixture server answered.
#[derive(Debug, Clone)]
struct Hit {
    at: Instant,
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    sent: usize,
}

impl Hit {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

type Answer = (u16, Vec<(String, String)>, Vec<u8>);
type Route = dyn Fn(&str, &Hit) -> Answer + Send + Sync;

/// A loopback site: every request logged (time, method, path, headers, body bytes sent) and
/// the most connections open at once counted.
struct Site {
    base: String,
    log: Arc<Mutex<Vec<Hit>>>,
    most_open: Arc<AtomicUsize>,
}

impl Site {
    fn new(route: impl Fn(&str, &Hit) -> Answer + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap_or_else(|e| panic!("{e}"));
        let port = listener.local_addr().map_or(0, |a| a.port());
        let log: Arc<Mutex<Vec<Hit>>> = Arc::default();
        let open = Arc::new(AtomicUsize::new(0));
        let most_open = Arc::new(AtomicUsize::new(0));
        let route: Arc<Route> = Arc::new(route);
        let (l, o, m) = (log.clone(), open, most_open.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(s) = stream else { continue };
                let (l, o, m, route) = (l.clone(), o.clone(), m.clone(), route.clone());
                std::thread::spawn(move || {
                    let now = o.fetch_add(1, Ordering::SeqCst) + 1;
                    m.fetch_max(now, Ordering::SeqCst);
                    serve(s, &l, &*route);
                    o.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });
        Self {
            base: format!("http://127.0.0.1:{port}"),
            log,
            most_open,
        }
    }

    fn hits(&self) -> Vec<Hit> {
        self.log.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn paths(&self) -> Vec<String> {
        self.hits().into_iter().map(|h| h.path).collect()
    }

    fn clear(&self) {
        self.log.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
}

/// Answers the requests of one connection (keep-alive unless the client closes).
fn serve(s: std::net::TcpStream, log: &Mutex<Vec<Hit>>, route: &Route) {
    let mut w = s.try_clone().unwrap_or_else(|e| panic!("{e}"));
    let mut r = BufReader::new(s);
    loop {
        let mut line = String::new();
        if r.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        let mut parts = line.split_whitespace();
        let method = parts.next().unwrap_or_default().to_string();
        let path = parts.next().unwrap_or("/").to_string();
        let mut headers = Vec::new();
        let mut len = 0;
        loop {
            let mut h = String::new();
            if r.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                break;
            }
            if let Some((k, v)) = h.trim_end().split_once(':') {
                let (k, v) = (k.trim().to_ascii_lowercase(), v.trim().to_string());
                if k == "content-length" {
                    len = v.parse().unwrap_or(0);
                }
                headers.push((k, v));
            }
        }
        let mut body = vec![0; len];
        let _ = r.read_exact(&mut body);
        let mut hit = Hit {
            #[allow(clippy::disallowed_methods)]
            at: Instant::now(),
            method,
            path: path.clone(),
            headers,
            sent: 0,
        };
        let (status, extra, body) = route(&path, &hit);
        let mut head = format!("HTTP/1.1 {status} X\r\ncontent-length: {}\r\n", body.len());
        if !extra.iter().any(|(k, _)| k == "content-type") {
            head.push_str("content-type: text/html; charset=utf-8\r\n");
        }
        for (k, v) in &extra {
            head.push_str(&format!("{k}: {v}\r\n"));
        }
        head.push_str("\r\n");
        hit.sent = body.len();
        log.lock().unwrap_or_else(|e| e.into_inner()).push(hit);
        if w.write_all(head.as_bytes()).is_err() || w.write_all(&body).is_err() {
            return;
        }
    }
}

fn html(title: &str, body: &str) -> Answer {
    (
        200,
        Vec::new(),
        format!(
            "<!doctype html><html><head><title>{title}</title></head><body>{body}</body></html>"
        )
        .into_bytes(),
    )
}

fn not_found() -> Answer {
    (404, Vec::new(), b"<p>not found</p>".to_vec())
}

/// Enough words to be a real page (more than 50 tokens).
fn words(n: usize) -> String {
    format!(
        "<p>Page {n}. {}</p>",
        "The crawler reads this paragraph about configuration and deployment. ".repeat(8)
    )
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("pageon-crawl-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

/// Runs `pageon crawl` with `args` (and `--local --json`): exit code, stdout as JSON, stderr.
fn crawl(args: &[&str]) -> (i32, Value, String) {
    let out = assert_cmd::Command::cargo_bin("pageon")
        .unwrap_or_else(|e| panic!("{e}"))
        .arg("crawl")
        .args(args)
        .args(["--local", "--json"])
        .output()
        .unwrap_or_else(|e| panic!("{e}"));
    let stdout = String::from_utf8_lossy(&out.stdout);
    (
        out.status.code().unwrap_or(-1),
        serde_json::from_str(stdout.trim()).unwrap_or(Value::Null),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn manifest(dir: &Path) -> Vec<Value> {
    std::fs::read_to_string(dir.join("manifest.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("{l}: {e}")))
        .collect()
}

fn record<'a>(m: &'a [Value], suffix: &str) -> &'a Value {
    m.iter()
        .find(|r| r["url"].as_str().is_some_and(|u| u.ends_with(suffix)))
        .unwrap_or_else(|| panic!("no record for {suffix}: {m:#?}"))
}

/// A docs site: 30 linked pages under /docs/, with every kind of URL a crawl must not save
/// twice or at all.
fn docs_site(other: String) -> Site {
    Site::new(move |path, hit| {
        let page = |i: usize| {
            let mut links = format!(
                "<a href=/docs/p{}>next</a> <a href=/docs/>home</a>",
                (i + 1) % 30
            );
            if i == 0 {
                for j in 1..30 {
                    links.push_str(&format!("<a href=/docs/p{j}>{j}</a>"));
                }
                links.push_str(&format!(
                    "<a href=/docs/p1#section>frag</a><a href='/docs/p2?utm_source=x'>tracked</a>\
                     <a href='/docs/q?b=2&a=1'>q1</a><a href='/docs/q?a=1&b=2'>q2</a>\
                     <a href=/docs/old>old</a><a href=/docs/print>print</a><a href=/docs/copy>copy</a>\
                     <a href=/blog/x>blog</a><a href={other}/docs/x>other site</a>\
                     <a href=/docs/script>script</a><a href='/docs/../../../etc/passwd'>escape</a>\
                     <a href='/docs/%2e%2e%2f%2e%2e%2fsecret'>encoded</a>"
                ));
            }
            html(
                &format!("P{i} <img src=x onerror=alert(1)>\n[injected](javascript:x)"),
                &format!("{}{links}", words(i)),
            )
        };
        let p = path.split('?').next().unwrap_or(path);
        match p {
            "/robots.txt" => (404, Vec::new(), Vec::new()),
            "/docs/" => page(0),
            "/docs/old" => (
                301,
                vec![("location".into(), "/docs/p1".into())],
                Vec::new(),
            ),
            "/docs/print" => html(
                "Print",
                &format!("<link rel=canonical href=/docs/p1>{}", words(77)),
            ),
            "/docs/copy" => page(1),
            "/docs/q" => html("Q", &words(99)),
            "/docs/script" => html(
                "S",
                "<script>fetch('/docs/submit', {method: 'POST', body: 'x'}); document.body.append(document.createElement('p'))</script>",
            ),
            _ if p.starts_with("/docs/p") => p[7..].parse().map_or_else(|_| not_found(), page),
            _ => {
                let _ = hit;
                not_found()
            }
        }
    })
}

#[test]
fn a_docs_site_is_saved_once_per_page_and_nothing_outside_is_requested() {
    let other = Site::new(|_, _| html("other", "x"));
    let site = docs_site(other.base.clone());
    let dir = tmp("docs");
    let start = format!("{}/docs/", site.base);
    let (code, s, err) = crawl(&[&start, "--out", &dir.to_string_lossy()]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(s["saved"], 32, "30 pages, q and the script page: {s:#}");
    assert_eq!(s["ended"], "done");
    // Never requested: another origin, outside the prefix, an escaping path, a POST.
    assert!(other.hits().is_empty(), "{:?}", other.paths());
    let paths = site.paths();
    assert!(
        paths.iter().all(|p| p.starts_with("/docs/")
            || p.starts_with("/robots.txt")
            || p == "/llms.txt"
            || p == "/sitemap.xml"),
        "{paths:?}"
    );
    assert!(
        site.hits().iter().all(|h| h.method == "GET"),
        "a page script's POST was held"
    );
    let script = paths.iter().filter(|p| *p == "/docs/script").count();
    assert_eq!(script, 2, "auto loads a thin page with scripts again");
    // Each page once: fragment, tracking parameter, query order, redirect, canonical and
    // copied content are duplicates, not second files.
    let p2 = paths.iter().filter(|p| *p == "/docs/p2").count();
    assert_eq!(p2, 1, "{paths:?}");
    assert!(
        !paths.iter().any(|p| p.contains("utm_")),
        "tracking parameters are dropped"
    );
    assert_eq!(paths.iter().filter(|p| p.starts_with("/docs/q")).count(), 1);
    let m = manifest(&dir);
    assert_eq!(record(&m, "/docs/old")["outcome"], "duplicate");
    assert_eq!(record(&m, "/docs/copy")["outcome"], "duplicate");
    assert!(
        record(&m, "/docs/copy")["duplicate_of"]
            .as_str()
            .is_some_and(|u| u.ends_with("/docs/p1"))
    );
    assert_eq!(
        record(&m, "/docs/print")["outcome"],
        "duplicate",
        "its canonical was saved"
    );
    assert_eq!(
        record(&m, "/docs/p0")["outcome"],
        "duplicate",
        "the same content as /docs/"
    );
    assert_eq!(
        s["skipped"]["outside"], 3,
        "the blog, the other site, /etc/passwd: {s:#}"
    );
    let last = m.last().cloned().unwrap_or_default();
    assert_eq!(
        last["summary"]["saved"], 32,
        "the manifest ends with the summary"
    );
    // Files: under pages/, frontmatter marks the content untrusted, titles stay one line.
    let index = std::fs::read_to_string(dir.join("index.md")).unwrap_or_default();
    assert_eq!(index.matches("](<pages/").count(), 32, "{index}");
    assert!(
        index.contains("P0 \\<img") && !index.contains("[injected]("),
        "{index}"
    );
    let p1 = std::fs::read_to_string(dir.join("pages/docs/p1.md")).unwrap_or_default();
    assert!(
        p1.starts_with("---\nurl: \"") && p1.contains("content: untrusted web page"),
        "{p1}"
    );
    let mut all = Vec::new();
    walk(&dir, &mut all);
    for f in &all {
        let rel = f
            .strip_prefix(&dir)
            .unwrap_or(f)
            .to_string_lossy()
            .into_owned();
        assert!(
            rel.starts_with("pages/")
                || ["crawl.json", "manifest.jsonl", "index.md"].contains(&rel.as_str()),
            "{rel}"
        );
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |p: &Path| std::fs::metadata(p).map_or(0, |m| m.permissions().mode() & 0o777);
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(&dir.join("pages/docs/p1.md")), 0o600);
    }
    // The page limit ends a crawl early.
    let small = tmp("docs-small");
    let (code, s, _) = crawl(&[&start, "--out", &small.to_string_lossy(), "--limit", "5"]);
    assert_eq!(
        (code, s["saved"].clone(), s["ended"].clone()),
        (0, 5.into(), "page_limit".into())
    );
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&small);
}

fn walk(d: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            walk(&e.path(), out);
        } else {
            out.push(e.path());
        }
    }
}

#[test]
fn the_output_directory_is_never_someone_elses() {
    let site = Site::new(|p, _| match p {
        "/" => html("Home", &words(1)),
        _ => not_found(),
    });
    let start = format!("{}/", site.base);
    let other = Site::new(|p, _| match p {
        "/" => html("Other", &words(2)),
        _ => not_found(),
    });
    let dir = tmp("owner");
    let d = dir.to_string_lossy().into_owned();
    assert_eq!(crawl(&[&start, "--out", &d]).0, 0);
    std::fs::write(dir.join("notes.txt"), "mine").unwrap_or_default();
    let (code, _, err) = crawl(&[&format!("{}/", other.base), "--out", &d]);
    assert_eq!(code, 2, "another origin's crawl is refused");
    assert!(err.contains("--replace"), "{err}");
    let used = tmp("used");
    std::fs::create_dir_all(&used).unwrap_or_default();
    std::fs::write(used.join("thesis.tex"), "x").unwrap_or_default();
    let (code, _, err) = crawl(&[&start, "--out", &used.to_string_lossy()]);
    assert_eq!(code, 2);
    assert!(err.contains("holds no crawl"), "{err}");
    assert!(used.join("thesis.tex").exists());
    let (code, _, err) = crawl(&[&format!("{}/", other.base), "--out", &d, "--replace"]);
    assert_eq!(code, 0, "{err}");
    assert!(
        dir.join("notes.txt").exists(),
        "files outside pages/ are never touched"
    );
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&used);
}

#[test]
fn robots_txt_binds_every_discovery_path_unless_the_operator_ignores_it() {
    let site = Site::new(|p, _| {
        match p {
        "/robots.txt" => (
            200,
            vec![("content-type".into(), "text/plain".into())],
            b"User-agent: *\nDisallow: /\n\nUser-agent: pageon-crawler\nDisallow: /docs/private/\nCrawl-delay: 0.3\nSitemap: /ignored-relative.xml\n"
                .to_vec(),
        ),
        "/llms.txt" => (
            200,
            vec![("content-type".into(), "text/markdown".into())],
            b"# Docs\n- [Private](/docs/private/llms)\n- [Guide](/docs/guide)\n".to_vec(),
        ),
        "/sitemap.xml" => (
            200,
            vec![("content-type".into(), "application/xml".into())],
            b"<urlset><url><loc>/docs/private/sitemap</loc></url><url><loc>/docs/only-in-sitemap</loc></url></urlset>"
                .to_vec(),
        ),
        "/docs/" => html("Home", &format!("{}<a href=/docs/private/link>p</a>", words(0))),
        "/docs/guide" | "/docs/only-in-sitemap" => html("Guide", &words(1)),
        _ => not_found(),
    }
    });
    let dir = tmp("robots");
    let d = dir.to_string_lossy().into_owned();
    let start = format!("{}/docs/", site.base);
    let (code, s, err) = crawl(&[&start, "--out", &d]);
    assert_eq!(code, 0, "{err}");
    let paths = site.paths();
    assert!(!paths.iter().any(|p| p.contains("/private/")), "{paths:?}");
    assert_eq!(
        s["skipped"]["robots"], 2,
        "the linked and the llms.txt private pages: {s:#}"
    );
    assert!(
        paths.contains(&"/docs/guide".to_string()),
        "llms.txt is read: {paths:?}"
    );
    // Sitemap entries are relative here, so not absolute URLs: ignored. The crawl-delay is
    // honoured between page requests even on loopback.
    let pages: Vec<Hit> = site
        .hits()
        .into_iter()
        .filter(|h| h.path.starts_with("/docs/"))
        .collect();
    for w in pages.windows(2) {
        let gap = w[1].at.duration_since(w[0].at).as_millis();
        assert!(
            gap >= 290,
            "{gap} ms between {} and {}",
            w[0].path,
            w[1].path
        );
    }
    for h in &pages {
        let ua = h.header("user-agent").unwrap_or_default();
        assert!(ua.starts_with("pageon-crawler/"), "{ua}");
    }
    assert!(
        site.most_open.load(Ordering::SeqCst) <= 2,
        "at most two connections"
    );
    let _ = std::fs::remove_dir_all(&dir);

    // The operator may crawl anyway: robots.txt is then not even read.
    site.clear();
    let ignored = tmp("robots-ignored");
    let i = ignored.to_string_lossy().into_owned();
    let (code, s, err) = crawl(&[&start, "--out", &i, "--robots", "ignore"]);
    assert_eq!(code, 0, "{err}");
    let paths = site.paths();
    assert!(!paths.iter().any(|p| p == "/robots.txt"), "{paths:?}");
    assert!(
        paths.contains(&"/docs/private/link".to_string()),
        "{paths:?}"
    );
    assert_eq!(s["skipped"]["robots"].as_u64().unwrap_or(0), 0, "{s:#}");
    let _ = std::fs::remove_dir_all(&ignored);

    // A site whose robots.txt fails is not crawled at all.
    let down = Site::new(|p, _| match p {
        "/robots.txt" => (503, Vec::new(), Vec::new()),
        _ => html("x", &words(1)),
    });
    let (code, _, err) = crawl(&[
        &format!("{}/", down.base),
        "--out",
        &tmp("down").to_string_lossy(),
    ]);
    assert_eq!(code, 3, "{err}");
    assert_eq!(down.paths(), ["/robots.txt"]);

    // Rules for pageon bind crawls when there are none for the crawler.
    let pageon_only = Site::new(|p, _| match p {
        "/robots.txt" => (
            200,
            vec![("content-type".into(), "text/plain".into())],
            b"User-agent: pageon\nDisallow: /internal/\n".to_vec(),
        ),
        "/" => html(
            "Home",
            &format!("{}<a href=/internal/x>i</a><a href=/ok>o</a>", words(0)),
        ),
        "/ok" => html("Ok", &words(1)),
        _ => html("Internal", &words(2)),
    });
    let (code, _, err) = crawl(&[
        &format!("{}/", pageon_only.base),
        "--out",
        &tmp("pageon-only").to_string_lossy(),
    ]);
    assert_eq!(code, 0, "{err}");
    let paths = pageon_only.paths();
    assert!(
        !paths.iter().any(|p| p.starts_with("/internal")),
        "{paths:?}"
    );
    assert!(paths.contains(&"/ok".to_string()));
}

#[test]
fn refusals_back_off_and_say_what_to_do() {
    let tries = Arc::new(AtomicUsize::new(0));
    let t = tries.clone();
    let site = Site::new(move |p, _| {
        match p {
        "/" => (
            200,
            vec![("content-usage".into(), "ai-use=n".into())],
            format!(
                "<title>Home</title>{}<a href=/busy>b</a><a href=/paid>p</a><a href=/no-ai>n</a><a href=/broken>x</a><a href=/x/ruled>r</a><a href=/challenge>c</a>",
                words(0)
            )
            .into_bytes(),
        ),
        "/busy" => {
            if t.fetch_add(1, Ordering::SeqCst) == 0 {
                (429, vec![("retry-after".into(), "1".into())], Vec::new())
            } else {
                html("Busy", &words(1))
            }
        }
        "/robots.txt" => (
            200,
            vec![("content-type".into(), "text/plain".into())],
            b"User-agent: *\nAllow: /\nContent-Usage: /x/ ai-use=n\n".to_vec(),
        ),
        "/x/ruled" => html("Ruled", &words(4)),
        "/paid" => (402, vec![("crawler-price".into(), "USD 0.01".into())], Vec::new()),
        "/no-ai" => (200, vec![("content-usage".into(), "ai-use=n, search=y".into())], words(3).into_bytes()),
        "/broken" => (500, Vec::new(), Vec::new()),
        "/challenge" => (
            403,
            vec![("cf-mitigated".into(), "challenge".into()), ("server".into(), "cloudflare".into())],
            b"Just a moment...".to_vec(),
        ),
        _ => not_found(),
    }
    });
    let dir = tmp("refusals");
    let (code, s, err) = crawl(&[&format!("{}/", site.base), "--out", &dir.to_string_lossy()]);
    assert_eq!(code, 0, "{err}");
    let m = manifest(&dir);
    assert_eq!(
        record(&m, "/")["outcome"],
        "saved",
        "the start page is the user's choice"
    );
    assert_eq!(
        record(&m, "/busy")["outcome"],
        "saved",
        "retried after Retry-After"
    );
    assert_eq!(tries.load(Ordering::SeqCst), 2);
    let paid = record(&m, "/paid");
    assert_eq!(
        (paid["outcome"].clone(), paid["price"].clone()),
        ("payment".into(), "USD 0.01".into())
    );
    assert_eq!(record(&m, "/no-ai")["outcome"], "content_usage");
    assert_eq!(
        record(&m, "/x/ruled")["outcome"],
        "content_usage",
        "robots.txt's Content-Usage rule for the path"
    );
    assert_eq!(record(&m, "/broken")["outcome"], "failed");
    let broken = site.paths().iter().filter(|p| *p == "/broken").count();
    assert_eq!(broken, 3, "a server error is retried twice");
    assert_eq!(record(&m, "/challenge")["outcome"], "blocked");
    assert_eq!(s["ended"], "refused", "a challenge stops the host: {s:#}");
    let guidance = s["guidance"].to_string();
    assert!(
        guidance.contains("identity new --crawler") && guidance.contains("pageon-crawler"),
        "{guidance}"
    );
    let busy: Vec<Hit> = site
        .hits()
        .into_iter()
        .filter(|h| h.path == "/busy")
        .collect();
    assert!(
        busy[1].at.duration_since(busy[0].at).as_millis() >= 990,
        "Retry-After waited"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn crawls_identify_as_the_crawler_and_refuse_session_identities() {
    let site = Site::new(|p, _| match p {
        "/" => html("Home", &words(0)),
        _ => not_found(),
    });
    let start = format!("{}/", site.base);
    let keys = tmp("keys");
    std::fs::create_dir_all(&keys).unwrap_or_default();
    let new = |name: &str, crawler: bool| {
        let path = keys.join(name);
        let mut c = assert_cmd::Command::cargo_bin("pageon").unwrap_or_else(|e| panic!("{e}"));
        c.args(["identity", "new", "--agent", "https://bot.example", "--out"])
            .arg(&path);
        if crawler {
            c.arg("--crawler");
        }
        assert!(c.output().is_ok_and(|o| o.status.success()));
        path.to_string_lossy().into_owned()
    };
    let session_key = new("session.json", false);
    let crawler_key = new("crawler.json", true);
    let out = tmp("identity").to_string_lossy().into_owned();
    let (code, _, err) = crawl(&[&start, "--out", &out, "--identity", &session_key]);
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("--crawler"), "{err}");
    // A crawl signs in nowhere and has one identity: it has no options for either.
    for (option, value) in [
        ("--profile", "chrome"),
        ("--state", "s.json"),
        ("--secret", "a@https://a.example"),
        ("--passkeys", "k.json"),
        ("--budget", "10"),
    ] {
        let (code, _, err) = crawl(&[&start, "--out", &out, option, value]);
        assert_eq!(code, 2, "{option}: {err}");
        assert!(err.contains(option), "{err}");
    }
    assert!(site.hits().is_empty());
    // A crawler key signs nothing over plain http (signatures are for https), but is accepted.
    let (code, s, err) = crawl(&[&start, "--out", &out, "--identity", &crawler_key]);
    assert_eq!((code, s["saved"].clone()), (0, 1.into()), "{err}");
    // A session refuses a crawler key.
    let fetch = assert_cmd::Command::cargo_bin("pageon")
        .unwrap_or_else(|e| panic!("{e}"))
        .args(["fetch", &start, "--local", "--identity", &crawler_key])
        .output()
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(!fetch.status.success());
    assert!(String::from_utf8_lossy(&fetch.stderr).contains("for crawls"));
    let _ = std::fs::remove_dir_all(&keys);
    let _ = std::fs::remove_dir_all(&out);
}

#[test]
fn a_recrawl_revalidates_and_marks_what_changed() {
    let version = Arc::new(AtomicUsize::new(1));
    let v = version.clone();
    let site = Site::new(move |p, hit| {
        let v = v.load(Ordering::SeqCst);
        let etag = |tag: String, body: String| -> Answer {
            if hit.header("if-none-match") == Some(tag.as_str()) {
                return (304, vec![("etag".into(), tag)], Vec::new());
            }
            (
                200,
                vec![
                    ("etag".into(), tag),
                    ("cache-control".into(), "no-cache".into()),
                ],
                body.into_bytes(),
            )
        };
        let page = |i: usize| {
            format!(
                "<title>P{i}</title>{}<a href=/p{}>n</a>{}",
                words(i),
                i + 1,
                "<p>Reference material that rarely changes.</p>".repeat(60)
            )
        };
        match p {
            "/robots.txt" => (404, Vec::new(), Vec::new()),
            "/p3" if v == 2 => etag("\"p3-v2\"".into(), page(3) + "<p>Updated.</p>"),
            "/p5" if v == 2 => not_found(),
            // Fresh for an hour: the recrawl reads it from the cache, even though it changed.
            "/p7" => (
                200,
                vec![("cache-control".into(), "max-age=3600".into())],
                (page(7) + if v == 2 { "<p>Changed.</p>" } else { "" }).into_bytes(),
            ),
            "/" => etag("\"root\"".into(), page(0) + "<a href=/p7>seven</a>"),
            _ if p.starts_with("/p") => match p[2..].parse::<usize>() {
                Ok(i) if i < 10 => etag(format!("\"p{i}\""), page(i)),
                _ => not_found(),
            },
            _ => not_found(),
        }
    });
    let dir = tmp("recrawl");
    let state = tmp("recrawl-state");
    let (d, st) = (
        dir.to_string_lossy().into_owned(),
        state.to_string_lossy().into_owned(),
    );
    let start = format!("{}/", site.base);
    let args = [
        start.as_str(),
        "--out",
        &d,
        "--state-dir",
        &st,
        "--depth",
        "20",
    ];
    let (code, s, err) = crawl(&args);
    assert_eq!((code, s["saved"].clone()), (0, 10.into()), "{err}");
    let first: usize = site.hits().iter().map(|h| h.sent).sum();
    site.clear();
    version.store(2, Ordering::SeqCst);
    let (code, s, err) = crawl(&args);
    assert_eq!(code, 0, "{err}");
    let second: usize = site.hits().iter().map(|h| h.sent).sum();
    let m = manifest(&dir);
    assert_eq!(record(&m, "/p3")["change"], "changed");
    assert_eq!(record(&m, "/p5")["change"], "gone");
    assert_eq!(record(&m, "/p1")["change"], "same");
    assert_eq!(record(&m, "/p1")["cache"], "revalidated");
    assert_eq!(
        (
            record(&m, "/p7")["cache"].clone(),
            record(&m, "/p7")["change"].clone()
        ),
        ("fresh".into(), "same".into()),
        "a fresh cache entry is reported as such"
    );
    assert_eq!(
        (s["changed"].clone(), s["gone"].clone()),
        (1.into(), 1.into()),
        "{s:#}"
    );
    assert!(
        !dir.join("pages/p5.md").exists(),
        "a gone page's file is removed"
    );
    assert!(
        second * 10 <= first + first / 4,
        "a recrawl sends far fewer bytes: {first} then {second}"
    );
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&state);
}

#[test]
fn sitemaps_indexes_gzip_and_map_mode() {
    let gz = |b: &str| {
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        let _ = e.write_all(
            format!("<urlset><url><loc>{b}/docs/from-gzip</loc></url></urlset>").as_bytes(),
        );
        e.finish().unwrap_or_default()
    };
    let site = Arc::new(Mutex::new(String::new()));
    let base = site.clone();
    let s = Site::new(move |p, _| {
        let b = base.lock().unwrap_or_else(|e| e.into_inner()).clone();
        match p {
            "/robots.txt" => (
                200,
                vec![("content-type".into(), "text/plain".into())],
                format!("Sitemap: {b}/index.xml\n").into_bytes(),
            ),
            "/index.xml" => (
                200,
                Vec::new(),
                format!(
                    "<sitemapindex><sitemap><loc>{b}/a.xml</loc></sitemap><sitemap><loc>{b}/b.xml.gz</loc></sitemap><sitemap><loc>{b}/index.xml</loc></sitemap>{}</sitemapindex>",
                    (0..20).map(|i| format!("<sitemap><loc>{b}/s{i}.xml</loc></sitemap>")).collect::<String>()
                )
                .into_bytes(),
            ),
            "/a.xml" => (200, Vec::new(), format!("<urlset><url><loc>{b}/docs/from-a?x=1&amp;y=2</loc></url><url><loc>https://elsewhere.example/docs/z</loc></url></urlset>").into_bytes()),
            "/b.xml.gz" => (
                200,
                vec![("content-type".into(), "application/gzip".into())],
                gz(&b),
            ),
            "/docs/" => html("Home", &words(0)),
            _ if p.starts_with("/docs/from") => html("From", &format!("{}<p>{p}</p>", words(1))),
            _ => not_found(),
        }
    });
    *site.lock().unwrap_or_else(|e| e.into_inner()) = s.base.clone();
    let start = format!("{}/docs/", s.base);
    let out = assert_cmd::Command::cargo_bin("pageon")
        .unwrap_or_else(|e| panic!("{e}"))
        .args(["crawl", &start, "--local", "--map"])
        .output()
        .unwrap_or_else(|e| panic!("{e}"));
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        text.contains("start\t") && text.contains("sitemap\t"),
        "{text}"
    );
    assert!(
        text.contains("/docs/from-a?x=1&y=2"),
        "entities decoded: {text}"
    );
    assert!(!text.contains("elsewhere"), "{text}");
    let sitemaps = s
        .paths()
        .iter()
        .filter(|p| p.ends_with(".xml") || p.ends_with(".gz"))
        .count();
    assert!(sitemaps <= 10, "at most 10 sitemap files: {:?}", s.paths());
    let pages: Vec<String> = s
        .paths()
        .into_iter()
        .filter(|p| p.starts_with("/docs/"))
        .collect();
    assert_eq!(pages, ["/docs/"], "map loads the start page only");
    let (code, sum, err) = crawl(&[&start, "--out", &tmp("sitemaps").to_string_lossy()]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        sum["saved"], 3,
        "the start page and two sitemap pages: {sum:#}"
    );
}

#[test]
fn map_lists_the_start_pages_links_frames_and_text_sitemaps() {
    let site = Arc::new(Mutex::new(String::new()));
    let base = site.clone();
    let s = Site::new(move |p, _| {
        let b = base.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let text = |body: String| {
            (
                200,
                vec![("content-type".into(), "text/plain".into())],
                body.into_bytes(),
            )
        };
        match p {
            "/robots.txt" => text(format!(
                "User-agent: *\nDisallow: /book/closed\nSitemap: {b}/sitemap.txt\n"
            )),
            "/sitemap.txt" => text(format!(
                "{b}/book/from-sitemap\n\n# comment\n/book/relative\nhttp://10.0.0.1/book/x\n//evil.test/y\n{b}/elsewhere/z\n"
            )),
            // mdBook: without scripts, the table of contents is a frame in <noscript>.
            "/book/" => html(
                "Book",
                &format!(
                    "{}<a href=/book/intro>Intro</a><a href=/other/>Out of scope</a>\
                     <noscript><iframe src=/book/toc.html></iframe></noscript>",
                    words(0)
                ),
            ),
            "/book/toc.html" => html(
                "Contents",
                "<a href=/book/ch01>One</a><a href=/book/ch02>Two</a><a href=/book/intro>Intro</a>",
            ),
            "/book/closed" => html("Closed", &words(1)),
            _ => not_found(),
        }
    });
    *site.lock().unwrap_or_else(|e| e.into_inner()) = s.base.clone();
    let map = |start: &str| {
        assert_cmd::Command::cargo_bin("pageon")
            .unwrap_or_else(|e| panic!("{e}"))
            .args(["crawl", start, "--local", "--map"])
            .output()
            .unwrap_or_else(|e| panic!("{e}"))
    };
    let out = map(&format!("{}/book/", s.base));
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let lines: Vec<&str> = text.lines().filter(|l| l.contains('\t')).collect();
    let has = |found: &str, path: &str| {
        lines
            .iter()
            .any(|l| l.starts_with(&format!("{found}\t")) && l.ends_with(path))
    };
    assert!(has("start", "/book/"), "{text}");
    for p in ["/book/intro", "/book/ch01", "/book/ch02"] {
        assert!(has("link", p), "{p}: {text}");
    }
    assert!(has("sitemap", "/book/from-sitemap"), "{text}");
    assert_eq!(
        lines.len(),
        5,
        "each URL once, nothing out of scope: {text}"
    );
    for bad in [
        "/other/",
        "relative",
        "10.0.0.1",
        "evil.test",
        "/elsewhere/",
    ] {
        assert!(!text.contains(bad), "{bad}: {text}");
    }
    // One page load (and its frame), through the crawl path: the crawler's identity.
    let pages: Vec<Hit> = s
        .hits()
        .into_iter()
        .filter(|h| h.path.starts_with("/book/"))
        .collect();
    assert_eq!(
        pages.iter().map(|h| h.path.as_str()).collect::<Vec<_>>(),
        ["/book/", "/book/toc.html"]
    );
    assert!(
        pages.iter().all(|h| h
            .header("user-agent")
            .is_some_and(|ua| ua.contains("crawler"))),
        "crawler identity"
    );
    // A start page robots.txt disallows is not loaded.
    s.clear();
    let out = map(&format!("{}/book/closed", s.base));
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("robots"));
    assert!(
        !s.paths().iter().any(|p| p == "/book/closed"),
        "{:?}",
        s.paths()
    );
}

#[cfg(unix)]
#[test]
fn a_killed_crawl_leaves_a_valid_manifest_and_the_next_one_cleans_up() {
    let site = Site::new(|p, _| match p {
        "/robots.txt" => (
            200,
            vec![("content-type".into(), "text/plain".into())],
            b"User-agent: *\nCrawl-delay: 0.1\n".to_vec(),
        ),
        "/" => html(
            "Home",
            &format!(
                "{}{}",
                words(0),
                (1..60)
                    .map(|i| format!("<a href=/p{i}>{i}</a>"))
                    .collect::<String>()
            ),
        ),
        _ if p.starts_with("/p") => html(p, &format!("{}<p>{p}</p>", words(1))),
        _ => not_found(),
    });
    let dir = tmp("killed");
    let d = dir.to_string_lossy().into_owned();
    let start = format!("{}/", site.base);
    for wait_ms in [900, 1700] {
        let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_pageon"))
            .args(["crawl", &start, "--local", "--warc", "--out", &d])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap_or_else(|e| panic!("{e}"));
        std::thread::sleep(std::time::Duration::from_millis(wait_ms));
        let _ = child.kill();
        let _ = child.wait();
        // Every complete line parses; a file the manifest names is complete.
        let text = std::fs::read_to_string(dir.join("manifest.jsonl")).unwrap_or_default();
        for line in text.lines() {
            let r: Value = serde_json::from_str(line).unwrap_or_else(|e| panic!("{line}: {e}"));
            if let Some(f) = r["file"].as_str() {
                let page = std::fs::read_to_string(dir.join(f)).unwrap_or_default();
                assert!(
                    page.contains("content: untrusted web page") && page.ends_with('\n'),
                    "{f}"
                );
            }
        }
        // Every archive is whole records, however the crawl ended.
        for warc in std::fs::read_dir(dir.join("warc"))
            .into_iter()
            .flatten()
            .flatten()
        {
            let recs = warc_records(&warc.path());
            assert!(
                recs.len() >= 3,
                "warcinfo and at least robots.txt: {}",
                recs.len()
            );
        }
        std::fs::write(dir.join("pages/stray.md"), "left by a crash").unwrap_or_default();
    }
    let (code, s, err) = crawl(&[&start, "--out", &d, "--limit", "100"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(s["saved"], 60, "{s:#}");
    assert!(
        !dir.join("pages/stray.md").exists(),
        "unlisted files under pages/ are removed"
    );
    assert!(!dir.join("manifest.prev.jsonl").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Pages per minute on a 200-page loopback site, scripts `auto` and `on`. Run with
/// `cargo test --release -p pageon --test crawl throughput -- --ignored --nocapture`.
#[test]
#[ignore = "benchmark"]
fn throughput() {
    let site = Site::new(|path, _| {
        let n: usize = path.trim_start_matches("/p/").parse().unwrap_or(usize::MAX);
        if path == "/robots.txt" || path == "/llms.txt" || path == "/sitemap.xml" {
            return not_found();
        }
        if path != "/" && n >= 200 {
            return not_found();
        }
        let n = if path == "/" { 0 } else { n };
        let links: String = (1..=5)
            .map(|k| n * 5 + k)
            .filter(|&m| m < 200)
            .map(|m| format!("<a href=\"/p/{m}\">page {m}</a> "))
            .collect();
        html(
            &format!("Page {n}"),
            &format!("{}{links}<script>1</script>", words(n)),
        )
    });
    // A query adds ranking at every pick; the overhead is printed against `auto`.
    for (scripts, query) in [
        ("auto", None),
        ("auto", Some("page words")),
        ("auto", None),
        ("auto", Some("page words")),
        ("auto", None),
        ("auto", Some("page words")),
        ("on", None),
    ] {
        let dir = tmp(&format!("throughput-{scripts}-{}", query.is_some()));
        let base = format!("{}/", site.base);
        let mut args = vec![
            base.as_str(),
            "--out",
            dir.to_str().unwrap_or_default(),
            "--limit",
            "200",
            "--depth",
            "10",
            "--prefix",
            "/",
            "--scripts",
            scripts,
        ];
        if let Some(q) = query {
            args.extend(["--query", q]);
        }
        #[allow(clippy::disallowed_methods)]
        let t = Instant::now();
        let (code, summary, err) = crawl(&args);
        let secs = t.elapsed().as_secs_f64();
        assert_eq!(code, 0, "{err}");
        let saved = summary["saved"].as_u64().unwrap_or(0);
        let per_min = saved as f64 * 60.0 / secs;
        println!(
            "scripts {scripts} query {query:?}: {saved} pages in {secs:.1} s = {per_min:.0} pages/min"
        );
        assert_eq!(saved, 200, "{summary}");
        assert!(per_min >= 300.0, "{per_min:.0} pages/min");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Runs `pageon crawl` with `args` on loopback without --local (so other loopback ports, the
/// "other sites", are reachable): exit code, stdout as JSON, stderr.
fn crawl_open(args: &[&str]) -> (i32, Value, String) {
    let out = assert_cmd::Command::cargo_bin("pageon")
        .unwrap_or_else(|e| panic!("{e}"))
        .arg("crawl")
        .args(args)
        .args(["--private-network", "loopback", "--json"])
        .output()
        .unwrap_or_else(|e| panic!("{e}"));
    (
        out.status.code().unwrap_or(-1),
        serde_json::from_str(String::from_utf8_lossy(&out.stdout).trim()).unwrap_or(Value::Null),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn a_query_crawl_saves_what_matters_first() {
    let site = Site::new(|p, _| {
        match p {
        "/robots.txt" => not_found(),
        "/llms.txt" => (
            200,
            vec![("content-type".into(), "text/markdown".into())],
            b"# Docs\n- [Company blog](/blog): news and events\n- [Limits](/rl0): how rate limits work\n".to_vec(),
        ),
        "/" => html(
            "Home",
            &format!(
                "{}{}{}",
                words(0),
                (0..40)
                    .map(|i| format!("<a href=/n{i}>News item {i}</a> "))
                    .collect::<String>(),
                (0..5)
                    .map(|i| format!("<a href=/rl{i}>Rate limits, part {i}</a> "))
                    .collect::<String>(),
            ),
        ),
        _ if p.starts_with("/rl") => html(
            &format!("Rate limits {p}"),
            &format!(
                "<p>How rate limits apply ({p}): requests per minute, limits per key.</p>{}",
                words(1)
            ),
        ),
        _ => html(&format!("Page {p}"), &format!("<p>{p}</p>{}", words(2))),
    }
    });
    let start = format!("{}/", site.base);
    let dir = tmp("query");
    let d = dir.to_string_lossy().into_owned();
    let (code, s, err) = crawl(&[
        &start,
        "--out",
        &d,
        "--limit",
        "6",
        "--query",
        "rate limits",
    ]);
    assert_eq!(code, 0, "{err}");
    let m = manifest(&dir);
    let saved: Vec<&str> = m
        .iter()
        .filter(|r| r["outcome"] == "saved")
        .filter_map(|r| r["url"].as_str())
        .collect();
    let relevant = saved.iter().filter(|u| u.contains("/rl")).count();
    assert_eq!(relevant, 5, "all five relevant pages within six: {saved:?}");
    assert!(record(&m, "/rl0")["score"].as_f64().unwrap_or(0.0) > 0.0);
    let top = s["top"].as_array().cloned().unwrap_or_default();
    assert!(
        !top.is_empty() && top[0]["url"].as_str().is_some_and(|u| u.contains("/rl")),
        "{s:#}"
    );
    let index = std::fs::read_to_string(dir.join("index.md")).unwrap_or_default();
    let first = index
        .lines()
        .find(|l| l.starts_with("- ["))
        .unwrap_or_default();
    assert!(
        first.contains("Rate limits") && first.contains("score"),
        "{index}"
    );
    // Breadth first, the same budget reaches none of them (at most one).
    let bfs = tmp("query-bfs");
    let (code, _, err) = crawl(&[&start, "--out", &bfs.to_string_lossy(), "--limit", "6"]);
    assert_eq!(code, 0, "{err}");
    let plain = manifest(&bfs)
        .iter()
        .filter(|r| r["outcome"] == "saved" && r["url"].as_str().is_some_and(|u| u.contains("/rl")))
        .count();
    assert!(plain <= 1, "{plain}");
    // A map with a query lists the best match first after the start URL.
    let out = assert_cmd::Command::cargo_bin("pageon")
        .unwrap_or_else(|e| panic!("{e}"))
        .args([
            "crawl",
            &start,
            "--local",
            "--map",
            "--query",
            "rate limits",
        ])
        .output()
        .unwrap_or_else(|e| panic!("{e}"));
    let text = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = text.lines().collect();
    assert!(
        lines.len() > 2 && lines[0].starts_with("start\t") && lines[1].ends_with("/rl0"),
        "{text}"
    );
    // A query without words is refused.
    let (code, _, err) = crawl(&[&start, "--out", &d, "--query", "? !"]);
    assert_eq!(code, 2, "{err}");
    // So is one over the limit.
    let long = "limit ".repeat(50);
    let (code, _, err) = crawl(&[&start, "--out", &d, "--query", &long]);
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("200 characters"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&bfs);
}

#[test]
fn external_links_are_followed_one_hop_with_each_sites_rules() {
    let other = Site::new(|p, _| match p {
        "/robots.txt" => (
            200,
            vec![("content-type".into(), "text/plain".into())],
            b"User-agent: *\nDisallow: /private/\nCrawl-delay: 0.3\n".to_vec(),
        ),
        "/spec" => html("Spec", &format!("{}<a href=/next>next</a>", words(5))),
        "/spec2" => html("Spec 2", &words(6)),
        "/c1" => (
            403,
            vec![
                ("cf-mitigated".into(), "challenge".into()),
                ("server".into(), "cloudflare".into()),
            ],
            b"Just a moment...".to_vec(),
        ),
        _ => html("Other", &words(7)),
    });
    let down = Site::new(|p, _| match p {
        "/robots.txt" => (503, Vec::new(), Vec::new()),
        _ => html("Down", &words(8)),
    });
    let (o, dn) = (other.base.clone(), down.base.clone());
    let site = Site::new(move |p, _| match p {
        "/robots.txt" => not_found(),
        "/" => html(
            "Home",
            &format!(
                "{}<a href={o}/spec>spec</a><a href={o}/spec2>spec2</a><a href={o}/private/x>private</a>\
                 <a href={dn}/x>down</a><a href={o}/c1>c1</a><a href={o}/c2>c2</a><a href=/after>after</a>",
                words(0)
            ),
        ),
        "/after" => html("After", &words(9)),
        _ => not_found(),
    });
    let start = format!("{}/", site.base);
    let dir = tmp("external");
    let d = dir.to_string_lossy().into_owned();
    let (code, s, err) = crawl_open(&[&start, "--out", &d, "--external", "--prefix", "/"]);
    assert_eq!(code, 0, "{err}");
    let m = manifest(&dir);
    let spec = record(&m, "/spec");
    assert_eq!(
        (spec["outcome"].clone(), spec["found"].clone()),
        ("saved".into(), "external".into())
    );
    let host = other.base.trim_start_matches("http://").replace(':', "_");
    assert_eq!(spec["file"], format!("pages/~{host}/spec.md"), "{spec}");
    assert!(dir.join(format!("pages/~{host}/spec.md")).is_file());
    assert_eq!(record(&m, "/private/x")["outcome"], "robots");
    assert_eq!(
        record(&m, "/x")["outcome"],
        "robots",
        "an unreachable robots.txt disallows"
    );
    assert_eq!(record(&m, "/c1")["outcome"], "blocked");
    assert_eq!(
        record(&m, "/c2")["outcome"],
        "blocked",
        "the challenged host is given up"
    );
    assert_eq!(
        record(&m, "/after")["outcome"],
        "saved",
        "the start site goes on"
    );
    assert_ne!(s["ended"], "refused", "{s:#}");
    assert_eq!(s["external"], 2, "{s:#}");
    let paths = other.paths();
    assert!(
        !paths.iter().any(|p| p.starts_with("/private/")),
        "{paths:?}"
    );
    assert!(
        !paths.iter().any(|p| p == "/next"),
        "one hop only: {paths:?}"
    );
    assert!(!paths.iter().any(|p| p == "/c2"), "{paths:?}");
    assert_eq!(down.paths(), ["/robots.txt"]);
    // The other site's crawl-delay spaces its page requests.
    let pages: Vec<Hit> = other
        .hits()
        .into_iter()
        .filter(|h| h.path != "/robots.txt")
        .collect();
    for w in pages.windows(2) {
        assert!(
            w[1].at.duration_since(w[0].at).as_millis() >= 290,
            "{} {}",
            w[0].path,
            w[1].path
        );
    }
    // Without --external, the other sites see nothing.
    other.clear();
    let plain = tmp("external-off");
    let (code, _, err) = crawl_open(&[&start, "--out", &plain.to_string_lossy(), "--prefix", "/"]);
    assert_eq!(code, 0, "{err}");
    assert!(other.hits().is_empty());
    // With the session limited to the start site, the policy refuses the hop before any
    // request.
    let local = tmp("external-local");
    let (code, _, err) = crawl(&[
        &start,
        "--out",
        &local.to_string_lossy(),
        "--external",
        "--prefix",
        "/",
    ]);
    assert_eq!(code, 0, "{err}");
    assert!(other.hits().is_empty(), "{:?}", other.paths());
    let r = record(&manifest(&local), "/spec").clone();
    assert_eq!(r["outcome"], "blocked", "{r}");
    assert!(
        r["reason"].as_str().is_some_and(|w| w.contains("policy")),
        "{r}"
    );
    for d in [&dir, &plain, &local] {
        let _ = std::fs::remove_dir_all(d);
    }
}

/// A WARC record: its named fields, then its block.
type WarcRecord = (Vec<(String, String)>, Vec<u8>);

/// The records of a WARC file, read independently of pageon's writer: gzip members decoded as
/// far as they are complete, each record split by its `Content-Length`.
fn warc_records(path: &Path) -> Vec<WarcRecord> {
    let bytes = std::fs::read(path).unwrap_or_default();
    let mut raw = Vec::new();
    let _ = flate2::read::MultiGzDecoder::new(&bytes[..]).read_to_end(&mut raw);
    let mut out = Vec::new();
    let mut at = 0;
    while at < raw.len() {
        let Some(end) = raw[at..].windows(4).position(|w| w == b"\r\n\r\n") else {
            break;
        };
        let head = String::from_utf8_lossy(&raw[at..at + end]).into_owned();
        let mut lines = head.split("\r\n");
        assert_eq!(lines.next(), Some("WARC/1.1"), "{head}");
        let fields: Vec<(String, String)> = lines
            .filter_map(|l| l.split_once(": "))
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        let len: usize = fields
            .iter()
            .find(|(k, _)| k == "Content-Length")
            .and_then(|(_, v)| v.parse().ok())
            .unwrap_or_else(|| panic!("no Content-Length: {head}"));
        let start = at + end + 4;
        if start + len + 4 > raw.len() {
            break; // a record cut by a kill: not complete, not counted
        }
        out.push((fields, raw[start..start + len].to_vec()));
        assert_eq!(&raw[start + len..start + len + 4], b"\r\n\r\n");
        at = start + len + 4;
    }
    out
}

/// `sha1:` + RFC 4648 base32, written again here so the test does not trust the writer's.
fn sha1_base32(bytes: &[u8]) -> String {
    use sha1::Digest as _;
    let h = sha1::Sha1::digest(bytes);
    let alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567".as_bytes();
    let bits: Vec<u8> = h
        .iter()
        .flat_map(|b| (0..8).rev().map(move |i| (b >> i) & 1))
        .collect();
    let s: String = bits
        .chunks(5)
        .map(|c| {
            let v = c.iter().fold(0usize, |a, b| a << 1 | usize::from(*b)) << (5 - c.len());
            alphabet[v] as char
        })
        .collect();
    format!("sha1:{s}")
}

#[test]
fn the_archive_is_standard_whole_and_holds_no_secrets() {
    let gz = |b: &[u8]| {
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        let _ = e.write_all(b);
        e.finish().unwrap_or_default()
    };
    let site = Site::new(move |p, hit| {
        let etag = |tag: &str, body: Vec<u8>, extra: Vec<(String, String)>| -> Answer {
            if hit.header("if-none-match") == Some(tag) {
                return (304, vec![("etag".into(), tag.into())], Vec::new());
            }
            let mut h = vec![
                ("etag".into(), tag.into()),
                ("cache-control".into(), "no-cache".into()),
            ];
            h.extend(extra);
            (200, h, body)
        };
        match p {
            "/robots.txt" => not_found(),
            "/" => etag(
                "\"home\"",
                format!("<title>Home</title>{}<a href=/zipped>z</a>", words(0)).into_bytes(),
                vec![("set-cookie".into(), "sid=hunter2; HttpOnly".into())],
            ),
            "/zipped" => etag(
                "\"zip\"",
                gz(format!("<title>Zipped</title>{}", words(1)).as_bytes()),
                vec![("content-encoding".into(), "gzip".into())],
            ),
            _ => not_found(),
        }
    });
    let start = format!("{}/", site.base);
    let dir = tmp("warc");
    let state = tmp("warc-state");
    let args = [
        start.as_str(),
        "--out",
        &dir.to_string_lossy(),
        "--state-dir",
        &state.to_string_lossy(),
        "--warc",
    ]
    .map(str::to_string);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let (code, s, err) = crawl(&args);
    assert_eq!(code, 0, "{err}");
    let first = PathBuf::from(s["warc"].as_str().unwrap_or_default());
    assert!(first.starts_with(dir.join("warc")), "{s:#}");
    let recs = warc_records(&first);
    let field = |r: &(Vec<(String, String)>, Vec<u8>), k: &str| {
        r.0.iter()
            .find(|(f, _)| f == k)
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    };
    assert_eq!(field(&recs[0], "WARC-Type"), "warcinfo");
    let all = String::from_utf8_lossy(&std::fs::read(&first).unwrap_or_default()).into_owned();
    let mut decoded = String::new();
    for r in &recs {
        decoded.push_str(&String::from_utf8_lossy(&r.1));
        // Every block digest verifies.
        if let Some(d) = r.0.iter().find(|(k, _)| k == "WARC-Block-Digest") {
            assert_eq!(d.1, sha1_base32(&r.1), "{:?}", r.0);
        }
        // And every payload digest: the HTTP body after the header block.
        if let Some(d) = r.0.iter().find(|(k, _)| k == "WARC-Payload-Digest")
            && field(r, "WARC-Type") == "response"
        {
            let at = r.1.windows(4).position(|w| w == b"\r\n\r\n").unwrap_or(0) + 4;
            assert_eq!(d.1, sha1_base32(&r.1[at..]), "{:?}", r.0);
        }
    }
    assert!(!decoded.contains("hunter2") && !all.contains("hunter2"));
    assert!(
        decoded.contains("set-cookie: sid=\r\n"),
        "the cookie's name stays"
    );
    // Requests and responses pair up; robots.txt, both pages are there.
    let ids: Vec<(String, String, String, String)> = recs
        .iter()
        .map(|r| {
            (
                field(r, "WARC-Type"),
                field(r, "WARC-Record-ID"),
                field(r, "WARC-Concurrent-To"),
                field(r, "WARC-Target-URI"),
            )
        })
        .collect();
    for (t, id, to, uri) in &ids {
        if t == "request" {
            assert!(
                ids.iter().any(|(t2, id2, to2, uri2)| t2 == "response"
                    && id2 == to
                    && to2 == id
                    && uri2 == uri),
                "{uri}"
            );
        }
    }
    for path in ["/robots.txt", "/", "/zipped"] {
        let uri = format!("{}{path}", site.base);
        assert!(
            ids.iter().any(|(t, _, _, u)| t == "response" && *u == uri),
            "{uri}"
        );
    }
    // The gzip page is stored decoded, its encoding header gone.
    let zipped = recs
        .iter()
        .find(|r| {
            field(r, "WARC-Type") == "response" && field(r, "WARC-Target-URI").ends_with("/zipped")
        })
        .unwrap_or_else(|| panic!("zipped"));
    let text = String::from_utf8_lossy(&zipped.1);
    assert!(
        text.contains("<title>Zipped</title>") && !text.contains("content-encoding"),
        "{text}"
    );
    // A recrawl writes a new archive; the 304s are revisits.
    let (code, s, err) = crawl(&args);
    assert_eq!(code, 0, "{err}");
    let second = PathBuf::from(s["warc"].as_str().unwrap_or_default());
    assert_ne!(second, first);
    assert_eq!(
        std::fs::read_dir(dir.join("warc"))
            .map(Iterator::count)
            .unwrap_or(0),
        2
    );
    let revisits: Vec<String> = warc_records(&second)
        .iter()
        .filter(|r| field(r, "WARC-Type") == "revisit")
        .map(|r| field(r, "WARC-Target-URI"))
        .collect();
    assert!(
        revisits.iter().any(|u| u.ends_with("/zipped")),
        "{revisits:?}"
    );
    // --warc with --map is refused.
    let (code, _, _) = crawl(&[&start, "--map", "--warc"]);
    assert_eq!(code, 2);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&state);
}

#[test]
fn an_extract_crawl_writes_records_for_saved_pages_only() {
    let shop = |n: usize, links: &str| {
        let items: String = (1..=n)
            .map(|i| {
                format!(
                    "<article class=p><h2>Item {i}</h2><span class=price>${i}.50</span></article>"
                )
            })
            .collect();
        (
            200,
            Vec::new(),
            format!(
                "<!doctype html><html><head><title>Shop {n}</title><meta name=description content=\"Page with {n} items.\"></head><body>{}{items}{links}</body></html>",
                words(n)
            )
            .into_bytes(),
        )
    };
    let site = Site::new(move |p, _| match p {
        "/robots.txt" => (
            200,
            vec![("content-type".into(), "text/plain".into())],
            b"User-agent: *\nDisallow: /shop/hidden\n".to_vec(),
        ),
        "/shop/" => shop(
            1,
            "<a href=/shop/two>2</a><a href=/shop/three>3</a><a href=/shop/hidden>h</a><a href=/shop/refuse>r</a>",
        ),
        "/shop/two" => shop(2, ""),
        "/shop/three" => shop(3, ""),
        "/shop/hidden" => shop(9, ""),
        "/shop/refuse" => {
            let (s, mut h, b) = shop(7, "");
            h.push(("content-usage".into(), "ai-use=n".into()));
            (s, h, b)
        }
        _ => not_found(),
    });
    let dir = tmp("extract");
    let d = dir.to_string_lossy().into_owned();
    let start = format!("{}/shop/", site.base);
    let (code, _, err) = crawl(&[&start, "--out", &d, "--extract", r#"{"items": 1}"#]);
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("schema"), "{err}");
    assert!(site.hits().is_empty(), "refused before any request");

    let schema = r#"{"items": "article.p", "fields": {"name": "h2", "price": {"css": ".price", "type": "number"}}}"#;
    let (code, s, err) = crawl(&[&start, "--out", &d, "--extract", schema]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(s["records"], 6, "1 + 2 + 3: {s:#}");
    let data = std::fs::read_to_string(dir.join("data.jsonl")).unwrap_or_default();
    let lines: Vec<Value> = data
        .lines()
        .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("{l}: {e}")))
        .collect();
    assert_eq!(lines.len(), 6, "{data}");
    assert!(
        lines
            .iter()
            .all(|l| l["url"].as_str().is_some_and(|u| u.contains("/shop/")))
    );
    assert!(
        !lines.iter().any(|l| {
            let u = l["url"].as_str().unwrap_or_default();
            u.ends_with("/hidden") || u.ends_with("/refuse")
        }),
        "robots and Content-Usage pages give no records: {data}"
    );
    assert_eq!(
        lines[0]["data"],
        serde_json::json!({"name": "Item 1", "price": 1.5})
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(dir.join("data.jsonl")).map_or(0, |m| m.permissions().mode());
        assert_eq!(mode & 0o777, 0o600);
    }
    let m = manifest(&dir);
    assert_eq!(record(&m, "/shop/three")["records"], 3);
    assert_eq!(record(&m, "/shop/two")["description"], "Page with 2 items.");
    let index = std::fs::read_to_string(dir.join("index.md")).unwrap_or_default();
    assert!(index.contains("tokens: Page with 3 items."), "{index}");

    // A crawl without a schema leaves no records of an earlier one.
    let (code, s, err) = crawl(&[&start, "--out", &d]);
    assert_eq!(code, 0, "{err}");
    assert!(
        s.get("records").is_none() && !dir.join("data.jsonl").exists(),
        "{s:#}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Hidden text is saved on request, and does not count when a page is judged empty.
#[test]
fn a_crawl_saves_hidden_text_on_request() {
    let site = Site::new(|p, _| match p {
        "/d/" => html(
            "Shell",
            &format!(
                "<div id=app></div><div hidden>{}</div><script>app.innerHTML = '<p>Written by a script</p>'</script>",
                words(1)
            ),
        ),
        _ => not_found(),
    });
    let start = format!("{}/d/", site.base);
    for (hidden, name) in [(false, "seen"), (true, "hidden")] {
        let dir = tmp(name);
        let d = dir.to_string_lossy().into_owned();
        let mut args = vec![start.as_str(), "--out", &d];
        args.extend(hidden.then_some("--hidden"));
        let (code, _, err) = crawl(&args);
        assert_eq!(code, 0, "{err}");
        let mut files = Vec::new();
        walk(&dir.join("pages"), &mut files);
        let text = std::fs::read_to_string(&files[0]).unwrap_or_default();
        assert!(text.contains("Written by a script"), "{text}");
        assert_eq!(
            text.contains("@hidden not visible on the page:") && text.contains("Page 1."),
            hidden,
            "{text}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
