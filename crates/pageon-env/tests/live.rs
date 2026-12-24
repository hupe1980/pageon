//! The live transport against local servers: the private network is refused by default (as
//! URL literals and as DNS answers), allowed per request, and proxies are used.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;

use pageon_env::{Env, Live, NetError, Request};

#[test]
fn invalid_proxy_is_rejected_before_fetch_without_exposing_credentials() {
    let result = Live::default().with_proxy("http://user:secret@[");
    assert!(matches!(result, Err(NetError::Network(message)) if message == "invalid proxy URL"));
}

/// Serves one HTTP/1.1 response whose body is the request line, and returns the port.
fn echo_once() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap_or_else(|e| panic!("{e}"));
    let port = l.local_addr().map(|a| a.port()).unwrap_or_default();
    std::thread::spawn(move || {
        let Ok((s, _)) = l.accept() else { return };
        let mut r = BufReader::new(s);
        let mut line = String::new();
        let _ = r.read_line(&mut line);
        loop {
            let mut h = String::new();
            if r.read_line(&mut h).map_or(true, |n| n == 0) || h == "\r\n" {
                break;
            }
        }
        let body = line.trim_end();
        let mut s = r.into_inner();
        let _ = write!(
            s,
            "HTTP/1.1 200 OK\r\ncontent-type: text/plain\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
    });
    port
}

fn allowed(url: &str) -> Request {
    Request {
        allow_private: true,
        ..Request::get(url)
    }
}

#[test]
fn private_addresses_are_refused_before_connecting() {
    let live = Live::default();
    for url in [
        "http://127.0.0.1:9/",
        "http://localhost:9/",
        "http://[::1]:9/",
        "http://169.254.169.254/latest/",
        "http://0x7f.1:9/",
    ] {
        match live.fetch(&Request::get(url)) {
            Err(NetError::Blocked(why)) => assert!(why.contains("private network"), "{why}"),
            other => panic!("{url}: {other:?}"),
        }
    }
}

#[test]
fn the_request_may_allow_the_private_network() {
    let port = echo_once();
    let live = Live::default();
    let r = live
        .fetch(&allowed(&format!("http://127.0.0.1:{port}/hello")))
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(r.status, 200);
    assert_eq!(String::from_utf8_lossy(&r.body), "GET /hello HTTP/1.1");
}

#[test]
fn requests_go_through_the_proxy() {
    let port = echo_once();
    let live = Live::default()
        .with_proxy(&format!("http://127.0.0.1:{port}"))
        .unwrap_or_else(|e| panic!("{e}"));
    // The proxy (an operator setting) may be local; the destination is public.
    let r = live
        .fetch(&Request::get("http://example.test/via-proxy"))
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(
        String::from_utf8_lossy(&r.body),
        "GET http://example.test/via-proxy HTTP/1.1"
    );
}

#[test]
fn bodies_and_methods_are_sent() {
    let port = echo_once();
    let r = Live::default()
        .fetch(&Request {
            method: "PUT".into(),
            body: b"x=1".to_vec(),
            ..allowed(&format!("http://127.0.0.1:{port}/item"))
        })
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(String::from_utf8_lossy(&r.body), "PUT /item HTTP/1.1");
}

#[test]
#[ignore = "network"]
fn https_smoke() {
    // HTTP/2 is negotiated by ALPN where the server offers it.
    let r = Live::default()
        .fetch(&Request::get("https://www.example.com/"))
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(r.status, 200);
}

#[test]
fn direct_loopback_grants_do_not_widen_network_access() {
    use pageon_env::Loopback;
    let live = Live::default();
    for host in ["localhost", "127.0.0.1"] {
        let url = format!("http://{host}:{}/hello", echo_once());
        assert!(Loopback::Any.allows_request(&url));
        let req = Request {
            loopback_only: true,
            ..Request::get(url)
        };
        assert_eq!(
            live.fetch(&req).unwrap_or_else(|e| panic!("{e}")).status,
            200
        );
    }
    for raw in [
        "http://10.1.2.3/",
        "https://example.test/",
        "http://other.localhost/",
        "http://localhost.example/",
        "http://localhost@192.168.0.1/",
        "http://169.254.1.1/",
        "file:///tmp/no",
    ] {
        assert!(!Loopback::Any.allows_request(raw), "{raw}");
        let req = Request {
            loopback_only: true,
            ..Request::get(raw)
        };
        assert!(
            matches!(live.fetch(&req), Err(NetError::Blocked(_))),
            "{raw}"
        );
    }
    assert!(Loopback::Any.allows_request("http://[::1]:8080/"));
    let grant = Loopback::Origin("http://localhost:3000".into());
    assert!(grant.allows_request("ws://localhost:3000/socket"));
    assert!(!grant.allows_request("ws://localhost:3001/socket"));
    // A loopback grant goes direct, never through a proxy (here a dead one).
    let port = echo_once();
    let proxy = Live::default()
        .with_proxy("http://127.0.0.1:9")
        .unwrap_or_else(|e| panic!("{e}"));
    let r = proxy
        .fetch(&Request {
            loopback_only: true,
            ..Request::get(format!("http://localhost:{port}/direct"))
        })
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(String::from_utf8_lossy(&r.body), "GET /direct HTTP/1.1");
}

#[test]
fn live_seeds_use_fresh_os_randomness() {
    let live = Live::default();
    let next = || live.random_u64().unwrap_or_else(|e| panic!("{e:?}"));
    // Independent uniform draws coincide with probability 2^-64.
    assert_ne!(next(), next());
}

#[test]
#[allow(clippy::disallowed_methods)] // Expire the broker clock without sleeping.
fn local_payload_is_paid_once_and_stops_before_a_late_read() {
    use pageon_env::{PayloadBudget, with_deadline};
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(b"hello").unwrap();
    let req = Request::get(format!("file://{}", file.path().display()));
    let live = Live::default();
    let budget = PayloadBudget::new(5);
    let (reply, paid) = budget.scope(|| live.fetch(&req));
    assert_eq!(reply.unwrap().body, b"hello");
    assert_eq!((paid, budget.used()), (5, 5));
    let (reply, paid) = budget.scope(|| live.fetch(&req));
    assert!(matches!(reply, Err(NetError::TooLarge(_))));
    assert!(budget.exceeded());
    assert_eq!((paid, budget.used()), (0, 5));
    let expired = with_deadline(std::time::Instant::now(), || live.fetch(&req));
    assert!(matches!(expired, Err(NetError::Timeout(_))));
}

#[cfg(unix)]
#[test]
fn local_pages_require_regular_files() {
    assert!(matches!(
        Live::default().fetch(&Request::get("file:///dev/null")),
        Err(NetError::Blocked(_))
    ));
}

/// Every profile this build has.
fn profiles() -> Vec<Live> {
    vec![
        Live::default(),
        #[cfg(feature = "chrome")]
        Live::browser_compatible(pageon_env::Limits::default(), pageon_env::Platform::host())
            .unwrap_or_else(|e| panic!("{e}")),
    ]
}

#[test]
fn a_session_counts_its_http_socket_bytes() {
    use std::io::Read;
    for live in profiles() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap_or_else(|e| panic!("{e}"));
        let port = l.local_addr().map(|a| a.port()).unwrap_or_default();
        let server = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap_or_else(|e| panic!("{e}"));
            let mut head = Vec::new();
            let mut b = [0u8; 1];
            while !head.ends_with(b"\r\n\r\n") {
                if s.read(&mut b).unwrap_or(0) == 0 {
                    break;
                }
                head.push(b[0]);
            }
            let reply = b"HTTP/1.1 200 OK\r\ncontent-length: 5\r\nconnection: close\r\n\r\nhello";
            s.write_all(reply).unwrap_or_else(|e| panic!("{e}"));
            (head.len() + reply.len()) as u64
        });
        let budget = pageon_env::PayloadBudget::new(1 << 20);
        let (r, _) = budget.scope(|| live.fetch(&allowed(&format!("http://127.0.0.1:{port}/"))));
        assert_eq!(r.unwrap_or_else(|e| panic!("{e}")).body, b"hello");
        let server_total = server.join().unwrap_or_else(|_| panic!("server failed"));
        assert_eq!(budget.socket_bytes(), server_total, "{:?}", live.profile());
        assert_eq!(budget.used(), 5, "payload counts the body only");
    }
}

/// Serves one response after `wait`, and returns the port.
fn slow_once(wait: std::time::Duration) -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap_or_else(|e| panic!("{e}"));
    let port = l.local_addr().map(|a| a.port()).unwrap_or_default();
    std::thread::spawn(move || {
        let Ok((mut s, _)) = l.accept() else { return };
        std::thread::sleep(wait);
        let _ = write!(
            s,
            "HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok"
        );
    });
    port
}

/// A navigation waits for a slow server's response head as long as its timeout allows;
/// any other request gives up after the idle limit.
#[test]
fn a_navigation_waits_for_a_slow_server() {
    use std::time::Duration;
    let live = || {
        Live::new(pageon_env::Limits {
            timeout: Duration::from_secs(5),
            idle: Duration::from_millis(200),
            ..pageon_env::Limits::default()
        })
    };
    let wait = Duration::from_millis(700);
    let mut page = allowed(&format!("http://127.0.0.1:{}/", slow_once(wait)));
    page.source.destination = "document".into();
    let r = live().fetch(&page).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(r.body, b"ok");

    let mut script = allowed(&format!("http://127.0.0.1:{}/", slow_once(wait)));
    script.source.destination = "script".into();
    assert!(matches!(
        live().fetch(&script),
        Err(NetError::Timeout(d)) if d == Duration::from_millis(200)
    ));

    // A frame holds the page around it: it is given up after 5 s, whatever `idle` allows.
    let patient = Live::new(pageon_env::Limits {
        timeout: Duration::from_secs(30),
        idle: Duration::from_secs(15),
        ..pageon_env::Limits::default()
    });
    let mut frame = allowed(&format!(
        "http://127.0.0.1:{}/",
        slow_once(Duration::from_secs(8))
    ));
    frame.source.destination = "iframe".into();
    assert!(matches!(
        patient.fetch(&frame),
        Err(NetError::Timeout(d)) if d == Duration::from_secs(5)
    ));

    // A server that never answers a navigation fails it at the timeout, which the error names.
    let never = Live::new(pageon_env::Limits {
        timeout: Duration::from_millis(400),
        idle: Duration::from_millis(100),
        ..pageon_env::Limits::default()
    });
    let mut page = allowed(&format!(
        "http://127.0.0.1:{}/",
        slow_once(Duration::from_secs(3))
    ));
    page.source.destination = "document".into();
    assert!(matches!(
        never.fetch(&page),
        Err(NetError::Timeout(d)) if d == Duration::from_millis(400)
    ));
}
