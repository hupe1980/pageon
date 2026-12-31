//! The HTTP cache of a state directory: kept across runs, validated with `304`, never trusted
//! when damaged, and kept where only its owner can read it.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use pageon_env::{CacheUse, Env, Live, Recording, Replay, Request};

/// A server that answers every request with `cache_control` and an `ETag`, `304` to a matching
/// `If-None-Match`, and records each request line with its validator.
fn server(cache_control: &'static str) -> (u16, Arc<Mutex<Vec<String>>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap_or_else(|e| panic!("{e}"));
    let port = l.local_addr().map(|a| a.port()).unwrap_or_default();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(s) = s else { return };
            let mut r = BufReader::new(s);
            let mut line = String::new();
            let _ = r.read_line(&mut line);
            let mut validator = None;
            loop {
                let mut h = String::new();
                if r.read_line(&mut h).map_or(true, |n| n == 0) || h == "\r\n" {
                    break;
                }
                if let Some(v) = h.to_ascii_lowercase().strip_prefix("if-none-match:") {
                    validator = Some(v.trim().to_string());
                }
            }
            let line = line.trim_end().to_string();
            log.lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(format!("{line} {}", validator.as_deref().unwrap_or("-")));
            let mut s = r.into_inner();
            let _ = if validator.as_deref() == Some("\"v1\"") {
                write!(
                    s,
                    "HTTP/1.1 304 Not Modified\r\netag: \"v1\"\r\ncache-control: {cache_control}\r\nconnection: close\r\n\r\n"
                )
            } else {
                write!(
                    s,
                    "HTTP/1.1 200 OK\r\ncontent-type: text/css\r\netag: \"v1\"\r\ncache-control: {cache_control}\r\ncontent-length: 4\r\nconnection: close\r\n\r\nbody"
                )
            };
        }
    });
    (port, seen)
}

fn get(url: &str) -> Request {
    let mut r = Request::get(url);
    r.allow_private = true;
    r.source.site = "http://127.0.0.1".into();
    r
}

fn fetch(live: &Live, url: &str) -> (CacheUse, Vec<u8>) {
    let r = live.fetch(&get(url)).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(r.status, 200);
    (r.cache, r.body)
}

fn count(seen: &Arc<Mutex<Vec<String>>>) -> usize {
    seen.lock().unwrap_or_else(|e| e.into_inner()).len()
}

fn dir() -> tempfile::TempDir {
    tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"))
}

fn live(dir: &std::path::Path) -> Live {
    Live::default()
        .with_state_dir(dir)
        .unwrap_or_else(|e| panic!("{e}"))
}

#[test]
fn a_fresh_response_is_reused_in_the_next_run() {
    let (port, seen) = server("max-age=600");
    let url = format!("http://127.0.0.1:{port}/app.css");
    let d = dir();
    let state = d.path().join("state");
    assert_eq!(
        fetch(&live(&state), &url),
        (CacheUse::Network, b"body".to_vec())
    );
    // A new environment, as in a new run: the response comes from the file.
    assert_eq!(
        fetch(&live(&state), &url),
        (CacheUse::Fresh, b"body".to_vec())
    );
    assert_eq!(count(&seen), 1);
    // Another top-level site never sees it.
    let mut other = get(&url);
    other.source.site = "https://other.example".into();
    let r = live(&state).fetch(&other).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(r.cache, CacheUse::Network);
}

#[test]
fn a_stale_response_is_validated_and_kept() {
    let (port, seen) = server("no-cache");
    let url = format!("http://127.0.0.1:{port}/app.css");
    let d = dir();
    assert_eq!(fetch(&live(d.path()), &url).0, CacheUse::Network);
    assert_eq!(
        fetch(&live(d.path()), &url),
        (CacheUse::Revalidated, b"body".to_vec())
    );
    let log = seen.lock().unwrap_or_else(|e| e.into_inner()).clone();
    assert_eq!(
        log,
        [
            "GET /app.css HTTP/1.1 -".to_string(),
            "GET /app.css HTTP/1.1 \"v1\"".to_string()
        ]
    );
}

#[test]
fn a_damaged_or_foreign_cache_file_is_ignored() {
    let (port, seen) = server("max-age=600");
    let url = format!("http://127.0.0.1:{port}/app.css");
    let d = dir();
    fetch(&live(d.path()), &url);
    let file = d.path().join("http-cache-agent");
    let saved = std::fs::read(&file).unwrap_or_else(|e| panic!("{e}"));
    // One body byte changed: the checksum no longer matches.
    let tampered = String::from_utf8_lossy(&saved).replacen("Ym9keQ", "ZXZpbA", 1);
    assert_ne!(tampered.as_bytes(), saved.as_slice());
    std::fs::write(&file, tampered.as_bytes()).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(
        fetch(&live(d.path()), &url),
        (CacheUse::Network, b"body".to_vec())
    );
    // Another format or profile tag: ignored too.
    std::fs::write(&file, b"pageon-http-cache/1 chrome 00\n[]").unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(fetch(&live(d.path()), &url).0, CacheUse::Network);
    // Cut short, as a save killed mid-write would leave it if it were not atomic: a cold start.
    let saved = std::fs::read(&file).unwrap_or_else(|e| panic!("{e}"));
    std::fs::write(&file, &saved[..saved.len() / 2]).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(fetch(&live(d.path()), &url).0, CacheUse::Network);
    assert_eq!(count(&seen), 4);
}

#[test]
fn a_recording_keeps_what_the_cache_served_and_replay_needs_neither() {
    let (port, seen) = server("max-age=600");
    let url = format!("http://127.0.0.1:{port}/app.css");
    let d = dir();
    fetch(&live(d.path()), &url);
    // Recorded with a warm cache: the log holds the body the page received.
    let rec = Recording::new(live(d.path()));
    let served = rec.fetch(&get(&url)).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(
        (served.cache, served.body.as_slice()),
        (CacheUse::Fresh, &b"body"[..])
    );
    // Replayed: the same response, with no server and no cache behind it.
    let replayed = Replay::new(rec.log())
        .fetch(&get(&url))
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(
        (replayed.status, replayed.cache, replayed.body),
        (200, CacheUse::Fresh, b"body".to_vec())
    );
    assert_eq!(count(&seen), 1);
}

#[test]
fn an_unsafe_method_drops_the_stored_response() {
    let (port, seen) = server("max-age=600");
    let url = format!("http://127.0.0.1:{port}/app.css");
    let d = dir();
    let env = live(d.path());
    fetch(&env, &url);
    let mut post = get(&url);
    post.method = "POST".into();
    env.fetch(&post).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(fetch(&env, &url).0, CacheUse::Network);
    assert_eq!(count(&seen), 3);
}

#[test]
fn requests_with_credentials_of_their_own_are_not_cached() {
    let (port, seen) = server("max-age=600");
    let url = format!("http://127.0.0.1:{port}/me");
    let d = dir();
    let env = live(d.path());
    let mut r = get(&url);
    r.headers.push(("authorization".into(), "Bearer t".into()));
    for _ in 0..2 {
        assert_eq!(env.fetch(&r).map(|r| r.cache).ok(), Some(CacheUse::Network));
    }
    assert_eq!(count(&seen), 2);
}

#[cfg(unix)]
#[test]
fn the_state_directory_is_private() {
    use std::os::unix::fs::PermissionsExt;
    let d = dir();
    let state = d.path().join("new");
    let (port, _) = server("max-age=600");
    fetch(&live(&state), &format!("http://127.0.0.1:{port}/"));
    let mode = |p: &std::path::Path| {
        std::fs::metadata(p)
            .map(|m| m.permissions().mode() & 0o777)
            .unwrap_or_default()
    };
    assert_eq!(mode(&state), 0o700);
    assert_eq!(mode(&state.join("http-cache-agent")), 0o600);
    let open = d.path().join("open");
    std::fs::create_dir(&open).unwrap_or_else(|e| panic!("{e}"));
    std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o777))
        .unwrap_or_else(|e| panic!("{e}"));
    let err = Live::default()
        .with_state_dir(&open)
        .err()
        .map(|e| e.to_string())
        .unwrap_or_default();
    assert!(err.contains("chmod 700"), "{err}");
}

/// A folder of another user is refused, also one that only they can write to.
#[cfg(unix)]
#[test]
fn a_foreign_state_directory_is_refused() {
    use std::os::unix::fs::MetadataExt;
    let mine = std::fs::metadata(dir().path()).map_or(0, |m| m.uid());
    if mine == 0 {
        return;
    }
    let err = Live::default()
        .with_state_dir(std::path::Path::new("/usr"))
        .err();
    let err = err.map(|e| e.to_string()).unwrap_or_default();
    assert!(err.contains("belongs to another user"), "{err}");
}

/// A private file takes the place of what was there: a link is not followed, and a file others
/// could read does not stay readable.
#[cfg(unix)]
#[test]
fn a_private_file_replaces_what_was_there() {
    use std::os::unix::fs::PermissionsExt;
    let d = dir();
    let (theirs, link) = (d.path().join("theirs"), d.path().join("link"));
    let check = |r: std::io::Result<()>| r.unwrap_or_else(|e| panic!("{e}"));
    check(std::fs::write(&theirs, "old"));
    check(std::fs::set_permissions(
        &theirs,
        PermissionsExt::from_mode(0o644),
    ));
    check(std::os::unix::fs::symlink(&theirs, &link));
    check(pageon_env::write_private(&link, b"new"));
    let read = |p: &std::path::Path| std::fs::read_to_string(p).unwrap_or_default();
    assert_eq!((read(&theirs), read(&link)), ("old".into(), "new".into()));
    check(pageon_env::write_private(&theirs, b"new"));
    for p in [&theirs, &link] {
        let meta = std::fs::symlink_metadata(p).unwrap_or_else(|e| panic!("{e}"));
        assert!(meta.is_file());
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
    }
    assert_eq!(std::fs::read_dir(d.path()).map_or(0, Iterator::count), 2);
}
