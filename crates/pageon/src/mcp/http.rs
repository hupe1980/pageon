//! Streamable HTTP for MCP 2026-07-28: one POST endpoint on 127.0.0.1 at a path with a
//! per-run token. Connections are read side by side, calls run one at a time, and a client that
//! closes its connection cancels its call. A reply is JSON, or an SSE stream once the call sends
//! a notification (a takeover's progress); the final response ends the stream.
//!
//! Refused before anything reaches the browser: a foreign `Host` (DNS rebinding), another
//! path, a method other than POST, an `Origin` not allowed (a web page), a body without
//! `Content-Length` or over 4 MiB, a request head and body slower than 2 s, and headers that
//! disagree with the body (`MCP-Protocol-Version`, `Mcp-Method`, `Mcp-Name`).

use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};

use super::{Backend, MAX_LINE, META_VERSION, Server};
use crate::loopback::{self, Request, token};

/// The HTTP transport's options.
#[derive(Debug, Clone, Default)]
pub struct HttpOptions {
    /// Port on 127.0.0.1 (0: pick a free one).
    pub port: u16,
    /// Web origins allowed to call (`*` for any); requests without `Origin` are allowed.
    pub allow_origins: Vec<String>,
}

/// Most connections read at a time.
const READING: usize = 32;

/// How long a request's head and body may take to arrive.
const DEADLINE: Duration = Duration::from_secs(2);

/// Binds, prints the endpoint URL on stderr, and serves until the process ends.
pub(super) fn serve(
    b: &mut dyn Backend,
    options: &HttpOptions,
    otlp: Option<crate::otlp::Exporter>,
    extras: super::Extras,
) -> Result<(), String> {
    let listener = TcpListener::bind(("127.0.0.1", options.port)).map_err(|e| {
        format!(
            "cannot listen on 127.0.0.1:{}: {e}; pick another port, or 0 for a free one",
            options.port
        )
    })?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let token = token()?;
    let path = format!("/mcp/{token}");
    eprintln!("MCP endpoint: http://127.0.0.1:{port}{path}");
    let mut server = Server::new(true, otlp, extras);
    // Each connection is read on a thread of its own: one that says nothing delays nobody.
    let (calls, next) = std::sync::mpsc::sync_channel(READING);
    let allow = options.allow_origins.clone();
    std::thread::spawn(move || {
        let (path, allow) = (Arc::new(path), Arc::new(allow));
        let places = Arc::new((Mutex::new(0usize), Condvar::new()));
        for stream in listener.incoming().flatten() {
            {
                let taken = places.0.lock().unwrap_or_else(PoisonError::into_inner);
                let mut taken = places
                    .1
                    .wait_while(taken, |n| *n >= READING)
                    .unwrap_or_else(PoisonError::into_inner);
                *taken += 1;
            }
            let (path, allow, places, calls) =
                (path.clone(), allow.clone(), places.clone(), calls.clone());
            std::thread::spawn(move || {
                // Replies go out in more than one write; Nagle would hold the tail for a
                // delayed ACK.
                let _ = stream.set_nodelay(true);
                let msg = read(&stream, &path, &allow);
                *places.0.lock().unwrap_or_else(PoisonError::into_inner) -= 1;
                places.1.notify_one();
                if let Some(msg) = msg {
                    let _ = calls.send((stream, msg));
                }
            });
        }
    });
    for (stream, msg) in next {
        answer(b, &mut server, &stream, &msg);
        drop(stream);
        server.save(b);
    }
    Ok(())
}

/// Answers with JSON, or with a status alone.
fn respond(s: &TcpStream, status: &str, extra: &str, body: &[u8]) {
    let ctype = if body.is_empty() {
        ""
    } else {
        "application/json"
    };
    loopback::respond(s, status, ctype, extra, body);
}

/// An error without a request id (transport-level refusals).
fn refuse(s: &TcpStream, status: &str, code: i64, message: &str) {
    let body = json!({"jsonrpc": "2.0", "error": {"code": code, "message": message}});
    respond(s, status, "", body.to_string().as_bytes());
}

/// A header value, decoded from the `=?base64?…?=` form the spec uses for unsafe values.
fn decoded(v: &str) -> Option<String> {
    use base64::Engine as _;
    match v
        .strip_prefix("=?base64?")
        .and_then(|r| r.strip_suffix("?="))
    {
        Some(b) => base64::engine::general_purpose::STANDARD
            .decode(b)
            .ok()
            .and_then(|b| String::from_utf8(b).ok()),
        None => Some(v.to_string()),
    }
}

/// Which header disagrees with the body, if any.
fn mismatch(req: &Request, msg: &Value) -> Option<String> {
    let method = msg
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let params = msg.get("params").unwrap_or(&Value::Null);
    let check = |header: &str, body: Option<&str>| -> Option<String> {
        let got = req.header(header).and_then(decoded);
        (got.as_deref() != body).then(|| match got {
            None => format!("Header mismatch: {header} header is missing"),
            Some(g) => format!(
                "Header mismatch: {header} header value '{g}' does not match body value '{}'",
                body.unwrap_or_default()
            ),
        })
    };
    let version = params
        .get("_meta")
        .and_then(|m| m.get(META_VERSION))
        .and_then(Value::as_str);
    if version.is_some()
        && let Some(m) = check("mcp-protocol-version", version)
    {
        return Some(m);
    }
    if let Some(m) = check("mcp-method", Some(method)) {
        return Some(m);
    }
    if method == "tools/call" {
        return check("mcp-name", params.get("name").and_then(Value::as_str));
    }
    None
}

/// Reads the call of one connection; anything else is answered here and is `None`.
fn read(stream: &TcpStream, path: &str, allow: &[String]) -> Option<Value> {
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    // Too slow, too large a head, or not HTTP: the connection is dropped.
    let req = Request::read(stream, DEADLINE, MAX_LINE)?;
    let msg = match call(stream, &req, path, allow) {
        Ok(msg) => msg,
        Err(()) => return None,
    };
    if let Some(m) = mismatch(&req, &msg) {
        let body =
            json!({"jsonrpc": "2.0", "id": msg["id"], "error": {"code": -32020, "message": m}});
        respond(stream, "400 Bad Request", "", body.to_string().as_bytes());
        return None;
    }
    Some(msg)
}

/// The call in `req`, or it was answered.
fn call(stream: &TcpStream, req: &Request, path: &str, allow: &[String]) -> Result<Value, ()> {
    let refuse = |status: &str, code: i64, message: &str| {
        refuse(stream, status, code, message);
        Err(())
    };
    if !req.is_for_loopback() {
        return refuse(
            "400 Bad Request",
            -32600,
            "Host header is not a loopback name (pageon only serves 127.0.0.1)",
        );
    }
    if req.path.split('?').next() != Some(path) {
        return refuse(
            "404 Not Found",
            -32600,
            "not found: use the URL pageon mcp --http printed",
        );
    }
    if req.method != "POST" {
        respond(stream, "405 Method Not Allowed", "Allow: POST\r\n", b"");
        return Err(());
    }
    if let Some(origin) = req.header("origin")
        && !allow
            .iter()
            .any(|a| a == "*" || a.eq_ignore_ascii_case(origin))
    {
        return refuse(
            "403 Forbidden",
            -32600,
            &format!(
                "the {origin} origin may not call this server: start it with --allow-origin {origin} to allow it"
            ),
        );
    }
    let status = match (&req.body, req.header("content-length")) {
        (Some(_), Some(_)) => None,
        (_, None) => Some("411 Length Required"),
        (None, _) => Some("413 Content Too Large"),
    };
    if let Some(status) = status {
        return refuse(
            status,
            -32600,
            "send the body with a Content-Length of at most 4 MiB",
        );
    }
    let body = req.body.as_deref().unwrap_or_default();
    let msg: Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(e) => {
            return refuse("400 Bad Request", -32700, &format!("parse error: {e}"));
        }
    };
    match super::transport::kind(&msg) {
        Ok(super::transport::Kind::Request) => Ok(msg),
        // Notifications and responses: accepted, nothing to answer.
        Ok(_) => {
            respond(stream, "202 Accepted", "", b"");
            Err(())
        }
        Err(answer) => {
            let body = answer.to_string();
            respond(stream, "400 Bad Request", "", body.as_bytes());
            Err(())
        }
    }
}

/// Runs a call and answers it, unless its client is gone by then.
fn answer(b: &mut dyn Backend, server: &mut Server, stream: &TcpStream, msg: &Value) {
    let watch = {
        use std::os::fd::AsFd as _;
        super::backend::Watch::new(stream.as_fd())
    };
    *b.client() = watch.1.clone();
    // A notification turns the reply into an event stream; the reply ends it.
    let mut streaming = false;
    let event = |m: &Value, streaming: &mut bool| {
        let mut s = stream;
        if !*streaming {
            *streaming = true;
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\nX-Accel-Buffering: no\r\nConnection: close\r\n\r\n");
        }
        let _ = write!(s, "event: message\ndata: {m}\n\n");
        let _ = s.flush();
    };
    let reply = server.handle(b, msg, &mut |n| event(&n, &mut streaming));
    let gone = b.client().stopped();
    *b.client() = super::Client::default();
    if gone {
        return;
    }
    let Some(reply) = reply else {
        return respond(stream, "202 Accepted", "", b"");
    };
    if streaming {
        return event(&reply, &mut streaming);
    }
    let status = match reply.pointer("/error/code").and_then(Value::as_i64) {
        None => "200 OK",
        Some(-32601) => "404 Not Found",
        Some(-32603) => "500 Internal Server Error",
        Some(_) => "400 Bad Request",
    };
    respond(stream, status, "", reply.to_string().as_bytes());
}
