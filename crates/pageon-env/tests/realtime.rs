//! Realtime connections: live over loopback, recorded, then replayed offline.

#![allow(clippy::disallowed_methods)] // a test server in real time

use std::io::{Read, Write};
use std::net::TcpListener;

use pageon_env::{
    Env, Live, NetError, Recording, Replay, Request, StreamCall, StreamEvent, StreamKind,
    StreamReply,
};

/// A WebSocket server: greets, then echoes each text message once.
fn echo_server() -> String {
    let l = TcpListener::bind("127.0.0.1:0").unwrap_or_else(|e| panic!("{e}"));
    let port = l.local_addr().map(|a| a.port()).unwrap_or_default();
    std::thread::spawn(move || {
        let Ok((s, _)) = l.accept() else { return };
        let Ok(mut ws) = tungstenite::accept(s) else {
            return;
        };
        let _ = ws.send(tungstenite::Message::text("hello"));
        while let Ok(m) = ws.read() {
            match m {
                tungstenite::Message::Text(t) => {
                    let _ = ws.send(tungstenite::Message::text(format!("echo: {t}")));
                }
                tungstenite::Message::Close(_) => {
                    let _ = ws.flush();
                }
                _ => {}
            }
        }
    });
    format!("ws://127.0.0.1:{port}/chat")
}

/// Every profile this build has: the agent and, with the `chrome` feature, Chrome (trusting
/// the local test certificate).
fn profiles() -> Vec<fn() -> Live> {
    vec![
        Live::default,
        #[cfg(feature = "chrome")]
        || Live::chrome(pageon_env::Limits::default(), pageon_env::Platform::host()).unwrap(),
    ]
}

fn open(env: &dyn Env, url: &str, allow_private: bool, kind: StreamKind) -> Result<u64, NetError> {
    let mut req = Request::get(url);
    req.allow_private = allow_private;
    match env.stream(&StreamCall::Open { req, kind })? {
        StreamReply::Opened { id, .. } => Ok(id),
        r => panic!("{r:?}"),
    }
}

fn poll(env: &dyn Env, now: u64, wait_ms: u64) -> Vec<(u64, StreamEvent)> {
    match env.stream(&StreamCall::Poll {
        now,
        wait_ms,
        idle: false,
    }) {
        Ok(StreamReply::Events(e)) => e,
        r => panic!("{r:?}"),
    }
}

fn send(env: &dyn Env, id: u64, url: &str, text: &str) {
    let mut req = Request::get(url);
    req.method = "SEND".into();
    req.body = text.as_bytes().to_vec();
    env.stream(&StreamCall::Send {
        id,
        req,
        text: true,
    })
    .unwrap_or_else(|e| panic!("{e}"));
}

#[test]
fn websocket_live_recorded_and_replayed() {
    for live in profiles() {
        websocket_live_recorded_and_replayed_with(live);
    }
}

fn websocket_live_recorded_and_replayed_with(new_live: fn() -> Live) {
    let url = echo_server();
    let ws = || StreamKind::WebSocket;
    let rec = Recording::new(new_live());
    // The private network is refused unless allowed.
    assert!(matches!(
        open(&rec, &url, false, ws()),
        Err(NetError::Blocked(_))
    ));
    let id = open(&rec, &url, true, ws()).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(
        poll(&rec, 1000, 5000),
        vec![(id, StreamEvent::Text("hello".into()))]
    );
    send(&rec, id, &url, "hi");
    assert_eq!(
        poll(&rec, 2000, 5000),
        vec![(id, StreamEvent::Text("echo: hi".into()))]
    );
    rec.stream(&StreamCall::Close {
        id,
        code: 1000,
        reason: "bye".into(),
    })
    .unwrap_or_else(|e| panic!("{e}"));
    let log = rec.log();
    // The refused opens, then what the connection carried.
    assert_eq!(log.realtime.len(), 6, "{:?}", log.realtime);
    // Replay: the same messages at the same virtual times, offline.
    let replay = Replay::new(log);
    assert!(matches!(
        open(&replay, &url, false, ws()),
        Err(NetError::Blocked(_))
    ));
    let id2 = open(&replay, &url, false, ws()).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(id2, id);
    assert!(poll(&replay, 999, 0).is_empty());
    assert_eq!(
        poll(&replay, 1000, 0),
        vec![(id, StreamEvent::Text("hello".into()))]
    );
    send(&replay, id, &url, "hi");
    assert_eq!(
        poll(&replay, 5000, 0),
        vec![(id, StreamEvent::Text("echo: hi".into()))]
    );
    assert!(poll(&replay, 9000, 0).is_empty());
    // A connection the recording lacks.
    assert!(matches!(
        open(&replay, &url, false, ws()),
        Err(NetError::ReplayMiss(_))
    ));
}

/// The page's close reaches the server as a close frame, and the server's answer the page.
#[test]
fn a_close_is_a_handshake() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap_or_else(|e| panic!("{e}"));
    let port = l.local_addr().map(|a| a.port()).unwrap_or_default();
    let (seen, got) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let Ok((s, _)) = l.accept() else { return };
        let Ok(mut ws) = tungstenite::accept(s) else {
            return;
        };
        if let Ok(tungstenite::Message::Close(Some(f))) = ws.read() {
            let _ = seen.send((u16::from(f.code), f.reason.to_string()));
        }
        while ws.read().is_ok() {}
    });
    let env = Live::default();
    let url = format!("ws://127.0.0.1:{port}/");
    let id = open(&env, &url, true, StreamKind::WebSocket).unwrap_or_else(|e| panic!("{e}"));
    env.stream(&StreamCall::Close {
        id,
        code: 1000,
        reason: "bye".into(),
    })
    .unwrap_or_else(|e| panic!("{e}"));
    let events = poll(&env, 0, 4000);
    assert!(
        matches!(events[..], [(i, StreamEvent::Closed { code: 1000, clean: true, .. })] if i == id),
        "{events:?}"
    );
    let frame = got.recv_timeout(std::time::Duration::from_secs(2));
    assert_eq!(frame, Ok((1000, "bye".to_string())));
}

/// HttpOnly cookies of a handshake are not kept in a recording.
#[test]
fn handshake_cookies_are_redacted_in_a_recording() {
    for attribute in ["HttpOnly", "HttpOnly=true"] {
        let l = TcpListener::bind("127.0.0.1:0").unwrap_or_else(|e| panic!("{e}"));
        let port = l.local_addr().map(|a| a.port()).unwrap_or_default();
        std::thread::spawn(move || {
            let Ok((mut s, _)) = l.accept() else { return };
            let _ = s.read(&mut [0; 4096]);
            let _ = write!(
                s,
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nset-cookie: sid=S3CRET; {attribute}\r\nconnection: close\r\n\r\n"
            );
        });
        let rec = Recording::new(Live::default());
        let url = format!("http://127.0.0.1:{port}/");
        open(&rec, &url, true, StreamKind::EventSource).unwrap_or_else(|e| panic!("{e}"));
        let log = serde_json::to_string(&rec.log()).unwrap_or_default();
        assert!(log.contains("sid=") && !log.contains("S3CRET"), "{log}");
    }
}

#[test]
fn event_stream_live() {
    for local in [false, true] {
        event_stream_case(local)
    }
}
fn event_stream_case(local: bool) {
    for live in profiles() {
        event_stream_case_with(local, live);
    }
}

fn event_stream_case_with(local: bool, new_live: fn() -> Live) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap_or_else(|e| panic!("{e}"));
    let port = l.local_addr().map(|a| a.port()).unwrap_or_default();
    std::thread::spawn(move || {
        let Ok((mut s, _)) = l.accept() else { return };
        let mut buf = [0u8; 4096];
        let _ = s.read(&mut buf);
        let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: one\n\n");
        let _ = s.flush();
        std::thread::sleep(std::time::Duration::from_millis(50));
        let _ = s.write_all(b"event: tick\ndata: two\n\n");
    });
    let live = new_live();
    let url = format!("http://127.0.0.1:{port}/events");
    let id = if local {
        let req = Request {
            loopback_only: true,
            ..Request::get(url.replace("127.0.0.1", "localhost"))
        };
        match live.stream(&StreamCall::Open {
            req,
            kind: StreamKind::EventSource,
        }) {
            Ok(StreamReply::Opened { id, .. }) => id,
            r => panic!("{r:?}"),
        }
    } else {
        open(&live, &url, true, StreamKind::EventSource).unwrap_or_else(|e| panic!("{e}"))
    };
    let mut body = Vec::new();
    let mut closed = false;
    for _ in 0..50 {
        for (i, e) in poll(&live, 0, 200) {
            assert_eq!(i, id);
            match e {
                StreamEvent::Binary(b) => body.extend(b),
                StreamEvent::Closed { clean, .. } => {
                    assert!(clean);
                    closed = true;
                }
                StreamEvent::Text(t) => panic!("{t}"),
            }
        }
        if closed {
            break;
        }
    }
    assert!(closed);
    assert_eq!(
        String::from_utf8_lossy(&body),
        "data: one\n\nevent: tick\ndata: two\n\n"
    );
}

#[test]
fn connections_and_messages_are_bounded() {
    for live in profiles() {
        connections_and_messages_are_bounded_with(live);
    }
}

fn connections_and_messages_are_bounded_with(new_live: fn() -> Live) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap_or_else(|e| panic!("{e}"));
    let port = l.local_addr().map(|a| a.port()).unwrap_or_default();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            std::thread::spawn(move || {
                let Ok(mut ws) = tungstenite::accept(s) else {
                    return;
                };
                // The first message asks for a large one.
                if let Ok(tungstenite::Message::Text(t)) = ws.read()
                    && t.as_str() == "big"
                {
                    let _ = ws.send(tungstenite::Message::binary(vec![0u8; 5 << 20]));
                }
                while ws.read().is_ok() {}
            });
        }
    });
    let url = format!("ws://127.0.0.1:{port}/");
    let live = new_live();
    let ws = || StreamKind::WebSocket;
    let ids: Vec<u64> = (0..pageon_env::MAX_STREAMS)
        .map(|_| open(&live, &url, true, ws()).unwrap_or_else(|e| panic!("{e}")))
        .collect();
    match open(&live, &url, true, ws()) {
        Err(NetError::Blocked(m)) => assert!(m.contains("16 realtime connections"), "{m}"),
        r => panic!("{r:?}"),
    }
    // Over 4 MiB: the connection closes with 1009.
    send(&live, ids[0], &url, "big");
    let mut closed = None;
    for _ in 0..50 {
        for (id, e) in poll(&live, 0, 200) {
            if let (true, StreamEvent::Closed { code, .. }) = (id == ids[0], e) {
                closed = Some(code);
            }
        }
        if closed.is_some() {
            break;
        }
    }
    assert_eq!(closed, Some(1009));
    // A closed connection frees its place.
    assert!(open(&live, &url, true, ws()).is_ok());
}

#[test]
fn loopback_streams_use_only_direct_local_destinations() {
    for live in profiles() {
        loopback_streams_use_only_direct_local_destinations_with(live);
    }
}

fn loopback_streams_use_only_direct_local_destinations_with(new_live: fn() -> Live) {
    let live = new_live();
    let socket = echo_server().replace("127.0.0.1", "localhost");
    let ws = StreamKind::WebSocket;
    for (url, kind) in [
        ("ws://10.1.2.3/", ws.clone()),
        ("http://10.1.2.3/", StreamKind::EventSource),
    ] {
        let req = Request {
            loopback_only: true,
            ..Request::get(url)
        };
        assert!(matches!(
            live.stream(&StreamCall::Open { req, kind }),
            Err(NetError::Blocked(_))
        ));
    }
    let req = Request {
        loopback_only: true,
        ..Request::get(socket)
    };
    assert!(matches!(
        live.stream(&StreamCall::Open { req, kind: ws }),
        Ok(StreamReply::Opened { .. })
    ));
}

#[test]
fn closing_an_idle_event_stream_releases_the_socket_without_polling() {
    idle_event_stream(false);
}

#[test]
fn cancelling_a_session_releases_an_idle_event_stream_without_polling() {
    idle_event_stream(true);
}

fn idle_event_stream(cancel: bool) {
    for live in profiles() {
        idle_event_stream_with(cancel, live);
    }
}

fn idle_event_stream_with(cancel: bool, new_live: fn() -> Live) {
    use std::time::Duration;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/idle", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut reader = std::io::BufReader::new(&socket);
        let mut line = String::new();
        loop {
            line.clear();
            assert!(std::io::BufRead::read_line(&mut reader, &mut line).unwrap() > 0);
            if line == "\r\n" {
                break;
            }
        }
        socket
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
            )
            .unwrap();
        socket.read(&mut [0])
    });
    let live = new_live();
    let budget = pageon_env::PayloadBudget::new(1);
    let (id, _) = budget.scope(|| open(&live, &url, true, StreamKind::EventSource).unwrap());
    if cancel {
        budget.cancel();
        assert!(!budget.reserve(1));
        assert!(!budget.exceeded());
    } else {
        live.stream(&StreamCall::Close {
            id,
            code: 1000,
            reason: String::new(),
        })
        .unwrap();
    }
    let result = server.join().unwrap();
    assert!(matches!(result, Ok(0)), "{result:?}");
    drop(live);
}

#[test]
fn command_expiry_clips_both_handshake_waits() {
    for live in profiles() {
        command_expiry_clips_both_handshake_waits_with(live);
    }
}

fn command_expiry_clips_both_handshake_waits_with(new_live: fn() -> Live) {
    use std::time::{Duration, Instant};
    for (scheme, kind) in [
        ("http", StreamKind::EventSource),
        ("ws", StreamKind::WebSocket),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("{scheme}://{}/stall", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut data = Vec::new();
            let result = socket.read_to_end(&mut data);
            assert!(!data.is_empty());
            result
        });
        let live = new_live();
        let start = Instant::now();
        let result = pageon_env::with_deadline(start + Duration::from_millis(300), || {
            open(&live, &url, true, kind)
        });
        let elapsed = start.elapsed();
        assert!(
            matches!(result, Err(NetError::Timeout(d)) if d <= Duration::from_millis(300)),
            "{scheme}: {result:?}"
        );
        assert!(elapsed < Duration::from_secs(1), "{scheme} {elapsed:?}");
        assert!(server.join().unwrap().is_ok());
    }
}

#[test]
fn handshake_progress_cannot_renew_the_deadline() {
    for live in profiles() {
        handshake_progress_cannot_renew_the_deadline_with(live);
    }
}

fn handshake_progress_cannot_renew_the_deadline_with(new_live: fn() -> Live) {
    use std::time::{Duration, Instant};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("ws://{}/slow", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        assert!(socket.read(&mut [0; 4096]).unwrap() > 0);
        for byte in b"HTTP/1.1 101 Switching Protocols\r\n" {
            if socket.write_all(&[*byte]).is_err() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    });
    let live = new_live();
    let start = Instant::now();
    let result = pageon_env::with_deadline(start + Duration::from_millis(300), || {
        open(&live, &url, true, StreamKind::WebSocket)
    });
    let elapsed = start.elapsed();
    server.join().unwrap();
    assert!(result.is_err());
    assert!(elapsed < Duration::from_secs(1), "{elapsed:?}");
}

#[test]
fn queued_data_spends_the_budget_even_before_poll() {
    for live in profiles() {
        queued_data_spends_the_budget_even_before_poll_with(live);
    }
}

fn queued_data_spends_the_budget_even_before_poll_with(new_live: fn() -> Live) {
    for websocket in [true, false] {
        let live = new_live();
        let budget = pageon_env::PayloadBudget::new(5);
        let (url, kind) = if websocket {
            (echo_server(), StreamKind::WebSocket)
        } else {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/events", listener.local_addr().unwrap());
            std::thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                let mut buf = [0; 1024];
                let _ = socket.read(&mut buf).unwrap();
                socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 5\r\n\r\nhello").unwrap();
            });
            (url, StreamKind::EventSource)
        };
        let (id, _) = budget.scope(|| open(&live, &url, true, kind).unwrap());
        let start = std::time::Instant::now();
        while budget.used() < 5 {
            assert!(start.elapsed().as_secs() < 3, "no reservation before poll");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let mut paid = 0;
        while paid < 5 {
            let (events, credit) = budget.scope(|| poll(&live, 0, 1000));
            assert!(!events.is_empty());
            assert!(events.iter().all(|(i, _)| *i == id));
            paid += credit;
        }
        assert_eq!(paid, 5);
        assert_eq!(budget.used(), 5);
        assert!(!budget.reserve(1));
        assert_eq!(budget.used(), 5);
    }
}

#[test]
fn full_event_queue_pauses_reads_and_keeps_websocket_writes_live() {
    for live in profiles() {
        full_event_queue_pauses_reads_and_keeps_websocket_writes_live_with(live);
    }
}

fn full_event_queue_pauses_reads_and_keeps_websocket_writes_live_with(new_live: fn() -> Live) {
    use std::time::{Duration, Instant};
    for websocket in [true, false] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (url, kind) = if websocket {
            (format!("ws://{addr}/"), StreamKind::WebSocket)
        } else {
            (format!("http://{addr}/"), StreamKind::EventSource)
        };
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            if websocket {
                let mut ws = tungstenite::accept(socket).unwrap();
                for n in 0..9 {
                    ws.send(tungstenite::Message::binary(vec![n])).unwrap();
                }
                assert_eq!(ws.read().unwrap(), tungstenite::Message::text("ack"));
            } else {
                let mut reader = std::io::BufReader::new(&socket);
                use std::io::BufRead;
                loop {
                    let mut line = String::new();
                    assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                    if line == "\r\n" {
                        break;
                    }
                }
                socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n").unwrap();
                for n in 0..9 {
                    socket.write_all(&[b'1', 13, 10, n, 13, 10]).unwrap();
                }
                socket.write_all(b"0\r\n\r\n").unwrap();
            }
        });
        let live = new_live();
        let budget = pageon_env::PayloadBudget::new(9);
        let (id, _) = budget.scope(|| open(&live, &url, true, kind).unwrap());
        let start = Instant::now();
        while budget.used() < 8 {
            assert!(start.elapsed() < Duration::from_secs(2));
            std::thread::sleep(Duration::from_millis(5));
        }
        if websocket {
            send(&live, id, &url, "ack");
        }
        server.join().unwrap();
        std::thread::sleep(Duration::from_millis(60));
        assert_eq!(budget.used(), 8, "{url}");
        let mut data = vec![];
        while data.len() < 9 {
            let events = poll(&live, 0, 1000);
            assert!(!events.is_empty());
            for (_, event) in events {
                if let StreamEvent::Binary(b) = event {
                    data.extend(b);
                }
            }
        }
        assert_eq!(data, (0..9).collect::<Vec<_>>());
        assert_eq!(budget.used(), 9);
    }
}

#[test]
fn shutdown_wakes_a_full_websocket_without_polling() {
    use std::time::{Duration, Instant};
    for explicit in [true, false] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}/", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut ws = tungstenite::accept(socket).unwrap();
            for _ in 0..8 {
                ws.send(tungstenite::Message::text("x")).unwrap();
            }
            match ws.read() {
                Ok(tungstenite::Message::Close(_))
                | Err(tungstenite::Error::Protocol(
                    tungstenite::error::ProtocolError::ResetWithoutClosingHandshake,
                )) => {}
                other => panic!("worker retained the socket: {other:?}"),
            }
        });
        let live = Live::default();
        let budget = pageon_env::PayloadBudget::new(8);
        let (id, _) = budget.scope(|| open(&live, &url, true, StreamKind::WebSocket).unwrap());
        let start = Instant::now();
        while budget.used() < 8 {
            assert!(start.elapsed() < Duration::from_secs(2));
            std::thread::sleep(Duration::from_millis(5));
        }
        if explicit {
            live.stream(&StreamCall::Close {
                id,
                code: 1000,
                reason: String::new(),
            })
            .unwrap();
        }
        drop(live);
        server.join().unwrap();
    }
}

#[test]
fn websocket_socket_usage_includes_control_traffic_before_poll() {
    for live in profiles() {
        websocket_socket_usage_with(live());
    }
}

fn websocket_socket_usage_with(live: Live) {
    use std::time::Duration;
    use tungstenite::Message;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("ws://{}/", listener.local_addr().unwrap());
    let (release, start) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || {
        let (socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut ws = tungstenite::accept(socket).unwrap();
        start.recv_timeout(Duration::from_secs(2)).unwrap();
        ws.send(Message::Ping(vec![42].into())).unwrap();
        assert_eq!(ws.read().unwrap(), Message::Pong(vec![42].into()));
    });
    let budget = pageon_env::PayloadBudget::new(0);
    budget.scope(|| open(&live, &url, true, StreamKind::WebSocket).unwrap());
    let upgrade = budget.socket_bytes();
    assert!(upgrade > 0);
    release.send(()).unwrap();
    server.join().unwrap();
    // The peer can receive the pong just before our write returns.
    let start = std::time::Instant::now();
    while budget.socket_bytes() < upgrade + 10 {
        assert!(start.elapsed() < Duration::from_secs(2));
        std::thread::sleep(Duration::from_millis(1));
    }
    // One-byte ping (3) and masked pong (7), neither delivered to the page.
    assert_eq!(budget.socket_bytes(), upgrade + 10);
    assert_eq!(budget.used(), 0);
    assert!(!budget.exceeded());
}

#[test]
fn cancelling_a_withheld_websocket_upgrade_disconnects_the_peer() {
    for live in profiles() {
        cancelling_a_withheld_websocket_upgrade_disconnects_the_peer_with(live);
    }
}

fn cancelling_a_withheld_websocket_upgrade_disconnects_the_peer_with(new_live: fn() -> Live) {
    use std::time::{Duration, Instant};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("ws://{}/", listener.local_addr().unwrap());
    let budget = pageon_env::PayloadBudget::new(8);
    let stop = budget.clone();
    let peer = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut data = [0; 1024];
        assert!(socket.read(&mut data).unwrap() > 0);
        stop.cancel();
        socket.read_to_end(&mut Vec::new())
    });
    let live = new_live();
    let start = Instant::now();
    let (result, _) = budget.scope(|| open(&live, &url, true, StreamKind::WebSocket));
    assert!(result.is_err());
    let disconnected = peer.join().unwrap();
    assert!(
        disconnected.is_ok()
            || disconnected.unwrap_err().kind() == std::io::ErrorKind::ConnectionReset
    );
    assert!(start.elapsed() < Duration::from_secs(1));
}

#[test]
fn session_stop_disconnects_full_websockets_before_the_page_polls() {
    for live in profiles() {
        session_stop_disconnects_full_websockets_before_the_page_polls_with(live);
    }
}

fn session_stop_disconnects_full_websockets_before_the_page_polls_with(new_live: fn() -> Live) {
    use std::time::{Duration, Instant};
    for cause in ["cancel", "overrun", "tighten"] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}/", listener.local_addr().unwrap());
        let peer = std::thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut ws = tungstenite::accept(socket).unwrap();
            for _ in 0..8 {
                ws.send(tungstenite::Message::text("x")).unwrap();
            }
            ws.get_mut().read(&mut [0])
        });
        let live = new_live();
        let budget = pageon_env::PayloadBudget::new(8);
        let kind = || StreamKind::WebSocket;
        budget.scope(|| open(&live, &url, true, kind()).unwrap());
        let start = Instant::now();
        while budget.used() < 8 {
            assert!(start.elapsed() < Duration::from_secs(2));
            std::thread::sleep(Duration::from_millis(5));
        }
        let other = new_live();
        let other_url = echo_server();
        let id = open(&other, &other_url, true, kind()).unwrap();
        match cause {
            "cancel" => budget.cancel(),
            "overrun" => assert!(!budget.reserve(1)),
            _ => budget.tighten(7),
        }
        let eof = peer.join().unwrap();
        assert!(matches!(eof, Ok(0)), "{cause}: {eof:?}");
        assert_eq!(budget.used(), 8);
        send(&other, id, &other_url, "ok");
        let mut events = poll(&other, 0, 1000);
        if events.len() == 1 {
            events.extend(poll(&other, 0, 1000));
        }
        assert!(events.contains(&(id, StreamEvent::Text("echo: ok".into()))));
        drop(live);
    }
}

#[test]
fn stopped_scope_opens_no_realtime_transport() {
    for live in profiles() {
        stopped_scope_opens_no_realtime_transport_with(live);
    }
}

fn stopped_scope_opens_no_realtime_transport_with(new_live: fn() -> Live) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let live = new_live();
    let budget = pageon_env::PayloadBudget::new(1);
    budget.cancel();
    for (scheme, kind) in [
        ("ws", StreamKind::WebSocket),
        ("http", StreamKind::EventSource),
    ] {
        let url = format!("{scheme}://{}/", listener.local_addr().unwrap());
        let (result, _) = budget.scope(|| {
            pageon_env::with_deadline(
                std::time::Instant::now() + std::time::Duration::from_millis(200),
                || open(&live, &url, true, kind),
            )
        });
        assert!(matches!(result, Err(NetError::Blocked(reason)) if reason.contains("cancelled")));
    }
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    assert_eq!(budget.socket_bytes(), 0);
}

/// What a stalled event stream may hold in the client before its queue charges it, per profile
/// (the documented bound: the HTTP/2 stream window plus 64 KiB of TLS and framing buffers; an
/// HTTP/1.1 stream holds at most two of hyper's 408 KiB read buffers, less).
const AGENT_READ_AHEAD: u64 = (1 << 20) + (64 << 10);
#[cfg(feature = "chrome")]
const CHROME_READ_AHEAD: u64 = 6_291_456 + (64 << 10);
/// Socket buffers outside the client: the receiver's (macOS autotunes to 4 MiB, Linux to 6 MiB
/// by default) and the peer's send buffer, pinned to 64 KiB below (Linux doubles it).
const KERNEL: u64 = (6 << 20) + (256 << 10);

#[test]
fn a_stalled_event_stream_holds_a_bounded_read_ahead_and_stays_cancellable() {
    stalled_event_stream(&Live::default(), AGENT_READ_AHEAD, "agent");
    #[cfg(feature = "chrome")]
    stalled_event_stream(
        &Live::chrome(pageon_env::Limits::default(), pageon_env::Platform::host()).unwrap(),
        CHROME_READ_AHEAD,
        "chrome",
    );
}

/// Offers 64 MiB on an event stream the page never polls: the peer can write at most the
/// charged queue, the client's read-ahead and the kernel's buffers. The session keeps working,
/// and cancelling it closes the socket.
fn stalled_event_stream(live: &Live, read_ahead: u64, profile: &str) {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};
    const OFFER: u64 = 64 << 20;
    // Accepted sockets inherit the listener's 64 KiB send buffer.
    let listener = {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_io()
            .build()
            .unwrap();
        let _rt = rt.enter();
        let socket = tokio::net::TcpSocket::new_v4().unwrap();
        socket.set_send_buffer_size(64 << 10).unwrap();
        socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let listener = socket.listen(8).unwrap().into_std().unwrap();
        listener.set_nonblocking(false).unwrap();
        listener
    };
    let url = format!("http://{}/flood", listener.local_addr().unwrap());
    let written = Arc::new(AtomicU64::new(0));
    let count = written.clone();
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let mut reader = std::io::BufReader::new(&socket);
        loop {
            let mut line = String::new();
            assert_ne!(
                std::io::BufRead::read_line(&mut reader, &mut line).unwrap(),
                0
            );
            if line == "\r\n" {
                break;
            }
        }
        socket
            .write_all(
                format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {OFFER}\r\n\r\n")
                    .as_bytes(),
            )
            .unwrap();
        socket
            .set_write_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        let chunk = [b'x'; 16 << 10];
        // Until the client closes the connection.
        while count.load(Ordering::SeqCst) < OFFER {
            match socket.write(&chunk) {
                Ok(n) => {
                    count.fetch_add(n as u64, Ordering::SeqCst);
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(_) => return true,
            }
        }
        false
    });
    let budget = pageon_env::PayloadBudget::new(256 << 20);
    budget.scope(|| open(live, &url, true, StreamKind::EventSource).unwrap());
    // Wait until the peer has made no progress for a second.
    let start = Instant::now();
    let mut last = (0, Instant::now());
    while last.1.elapsed() < Duration::from_secs(1) {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "{profile}: no stall"
        );
        std::thread::sleep(Duration::from_millis(50));
        let now = written.load(Ordering::SeqCst);
        if now != last.0 {
            last = (now, Instant::now());
        }
    }
    let (peer, charged) = (last.0, budget.used() as u64);
    let uncharged = peer - charged;
    eprintln!(
        "{profile}: peer wrote {peer} of {OFFER} B, {charged} B charged, {uncharged} B uncharged \
         (bound {read_ahead} B + kernel {KERNEL} B)"
    );
    assert!(peer < OFFER, "{profile}: the stream was not stalled");
    assert!(charged <= 8 * (512 << 10), "{profile}: {charged}");
    assert!(uncharged <= read_ahead + KERNEL, "{profile}: {uncharged}");
    // The session still serves requests while the stream is stalled.
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    let ok = format!("http://{}/ok", other.local_addr().unwrap());
    std::thread::spawn(move || {
        let (mut s, _) = other.accept().unwrap();
        let _ = s.read(&mut [0; 4096]);
        let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
    });
    let mut req = Request::get(&ok);
    req.allow_private = true;
    assert_eq!(live.fetch(&req).unwrap().body, b"ok");
    // Cancelling the session closes the stalled socket without a poll.
    let cancelled = Instant::now();
    budget.cancel();
    assert!(
        server.join().unwrap(),
        "{profile}: the peer was not disconnected"
    );
    assert!(cancelled.elapsed() < Duration::from_secs(2), "{profile}");
}

#[test]
fn an_event_stream_counts_its_socket_bytes() {
    for live in profiles() {
        event_stream_socket_usage_with(live());
    }
}

fn event_stream_socket_usage_with(live: Live) {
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
        let first: &[u8] =
            b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: one\n\n";
        let second: &[u8] = b"data: two\n\n";
        s.write_all(first).unwrap_or_else(|e| panic!("{e}"));
        std::thread::sleep(std::time::Duration::from_millis(30));
        s.write_all(second).unwrap_or_else(|e| panic!("{e}"));
        (head.len() + first.len() + second.len()) as u64
    });
    let budget = pageon_env::PayloadBudget::new(1 << 20);
    let (id, _) = budget.scope(|| {
        open(
            &live,
            &format!("http://127.0.0.1:{port}/events"),
            true,
            StreamKind::EventSource,
        )
        .unwrap_or_else(|e| panic!("{e}"))
    });
    let mut closed = false;
    for _ in 0..50 {
        for (i, e) in poll(&live, 0, 200) {
            assert_eq!(i, id);
            closed |= matches!(e, StreamEvent::Closed { .. });
        }
        if closed {
            break;
        }
    }
    assert!(closed);
    let total = server.join().unwrap_or_else(|_| panic!("server failed"));
    assert_eq!(budget.socket_bytes(), total, "{:?}", live.profile());
}
