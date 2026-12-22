//! Captures what a real Chrome sends, as the reference for the `chrome` profile.
//!
//! ```sh
//! cargo run -p pageon-transport --example chrome_capture -- [CHROME] [OUT.json]
//! ```
//!
//! Serves a page from a local TLS server (the test certificate, so Chrome runs with
//! `--ignore-certificate-errors`) that loads a stylesheet, a script, an image, a `fetch`, an
//! `EventSource` and a WebSocket. Records every connection's ClientHello (JA4, ALPN, extensions)
//! and HTTP/2 preface, and every request's HEADERS priority and header order. Headless Chrome
//! says `HeadlessChrome` in its user agent; the capture rewrites it to `Chrome`.

#![allow(clippy::disallowed_types)] // the transport itself; engine code goes through pageon_env::Env

use std::collections::BTreeMap;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::Bytes;
use pageon_transport::capture;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};

type Res<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// Replays the ClientHello, then reads the socket; copies everything read into `seen`.
struct Tap<S> {
    head: std::io::Cursor<Vec<u8>>,
    inner: S,
    seen: Arc<Mutex<Vec<u8>>>,
}

impl<S: AsyncRead + Unpin> AsyncRead for Tap<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let pos = self.head.position() as usize;
        let left = self.head.get_ref().len() - pos;
        if left > 0 {
            let n = left.min(buf.remaining());
            buf.put_slice(&self.head.get_ref()[pos..pos + n]);
            self.head.set_position((pos + n) as u64);
            return Poll::Ready(Ok(()));
        }
        let before = buf.filled().len();
        let r = Pin::new(&mut self.inner).poll_read(cx, buf);
        let new = buf.filled()[before..].to_vec();
        if let Ok(mut s) = self.seen.lock() {
            s.extend_from_slice(&new);
        }
        r
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Tap<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

#[derive(Default)]
struct Log {
    connections: Vec<serde_json::Value>,
    requests: Vec<serde_json::Value>,
}

const PAGE: &str = r#"<!doctype html><link rel=stylesheet href=/c.css><script src=/s.js></script>
<img src=/i.png><script>
fetch('/f').then(r => r.text()).then(() => {
  const es = new EventSource('/es');
  es.onmessage = () => {
    es.close();
    const ws = new WebSocket('wss://localhost:PORT/ws');
    ws.onerror = ws.onclose = () => fetch('/done');
  };
});
</script>"#;

fn headers(h: &http::HeaderMap) -> Vec<(String, String)> {
    h.iter()
        .map(|(k, v)| {
            let v = String::from_utf8_lossy(v.as_bytes()).replace("HeadlessChrome", "Chrome");
            (k.as_str().to_string(), v)
        })
        .collect()
}

async fn h2(
    io: Tap<tokio_rustls::server::TlsStream<Tap<tokio::net::TcpStream>>>,
    port: u16,
    log: Arc<Mutex<Log>>,
    done: Arc<tokio::sync::Notify>,
) -> Res<Vec<u32>> {
    let mut conn = http2::server::handshake(io).await?;
    let mut streams = Vec::new();
    while let Some(next) = conn.accept().await {
        let (req, mut respond) = next?;
        let id = u32::from(respond.stream_id());
        streams.push(id);
        let path = req.uri().path().to_string();
        let dest = req
            .headers()
            .get("sec-fetch-dest")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        if let Ok(mut l) = log.lock() {
            l.requests.push(serde_json::json!({
                "stream": id,
                "path": path,
                "dest": dest,
                "method": req.method().as_str(),
                "headers": headers(req.headers()),
            }));
        }
        let (ty, body): (&str, Bytes) = match path.as_str() {
            "/" => (
                "text/html",
                Bytes::from(PAGE.replace("PORT", &port.to_string())),
            ),
            "/c.css" => ("text/css", Bytes::from_static(b"p{}")),
            "/s.js" => ("text/javascript", Bytes::from_static(b"1")),
            "/es" => ("text/event-stream", Bytes::from_static(b"data: hi\n\n")),
            _ => ("text/plain", Bytes::from_static(b"ok")),
        };
        let resp = http::Response::builder()
            .header("content-type", ty)
            .body(())?;
        let mut send = respond.send_response(resp, false)?;
        send.send_data(body, true)?;
        if path == "/done" {
            done.notify_one();
        }
    }
    Ok(streams)
}

async fn websocket<S: AsyncRead + AsyncWrite + Unpin>(mut io: S, log: Arc<Mutex<Log>>) -> Res<()> {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") && head.len() < 16_384 {
        let mut b = [0u8; 1];
        if io.read(&mut b).await? == 0 {
            break;
        }
        head.push(b[0]);
    }
    let text = String::from_utf8_lossy(&head).replace("HeadlessChrome", "Chrome");
    let mut lines = text.split("\r\n");
    let start = lines.next().unwrap_or("").to_string();
    let hs: Vec<(String, String)> = lines
        .filter(|l| !l.is_empty())
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.to_string(), v.trim().to_string()))
        .collect();
    if let Ok(mut l) = log.lock() {
        l.requests.push(serde_json::json!({
            "path": "/ws",
            "dest": "websocket",
            "start": start,
            "headers": hs,
        }));
    }
    io.write_all(b"HTTP/1.1 400 Bad Request\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
        .await?;
    Ok(())
}

async fn connection(
    mut tcp: tokio::net::TcpStream,
    acceptor: tokio_rustls::TlsAcceptor,
    port: u16,
    log: Arc<Mutex<Log>>,
    done: Arc<tokio::sync::Notify>,
) -> Res<()> {
    let mut head = [0u8; 5];
    tcp.read_exact(&mut head).await?;
    let mut hello = head.to_vec();
    hello.resize(5 + u16::from_be_bytes([head[3], head[4]]) as usize, 0);
    tcp.read_exact(&mut hello[5..]).await?;
    let h = capture::hello(&hello).ok_or("bad ClientHello")?;
    let mut exts: Vec<u16> = h
        .extensions
        .iter()
        .copied()
        .filter(|e| !capture::grease(*e))
        .collect();
    exts.sort_unstable();
    let raw = Arc::new(Mutex::new(Vec::new()));
    let tap = Tap {
        head: std::io::Cursor::new(hello.clone()),
        inner: tcp,
        seen: Arc::new(Mutex::new(Vec::new())),
    };
    let tls = acceptor.accept(tap).await?;
    let alpn = tls
        .get_ref()
        .1
        .alpn_protocol()
        .map(|p| String::from_utf8_lossy(p).into_owned());
    let mut conn = serde_json::json!({
        "ja4": capture::ja4(&hello),
        "alpn_offered": h.alpn,
        "alpn": alpn,
        "extensions": exts,
        "grease": h.extensions.iter().any(|e| capture::grease(*e)),
        "hello": h.profile().into_iter().collect::<BTreeMap<_, _>>(),
    });
    if alpn.as_deref() == Some("h2") {
        let io = Tap {
            head: std::io::Cursor::new(Vec::new()),
            inner: tls,
            seen: raw.clone(),
        };
        let r =
            tokio::time::timeout(Duration::from_secs(30), h2(io, port, log.clone(), done)).await;
        let bytes = raw.lock().map(|b| b.clone()).unwrap_or_default();
        let frames = capture::frames(&bytes);
        let preface = capture::preface(&mut std::io::Cursor::new(&bytes)).ok();
        conn["akamai"] = preface.as_ref().map(capture::Preface::akamai).into();
        let pri: BTreeMap<String, serde_json::Value> = frames
            .iter()
            .filter_map(|f| {
                let (e, d, w) = f.priority()?;
                Some((
                    f.stream.to_string(),
                    serde_json::json!({"exclusive": e, "dependency": d, "weight": u16::from(w) + 1}),
                ))
            })
            .collect();
        conn["headers_priority"] = serde_json::to_value(pri)?;
        if let Ok(Err(e)) = r {
            eprintln!("h2: {e}");
        }
    } else {
        websocket(tls, log.clone()).await?;
    }
    if let Ok(mut l) = log.lock() {
        l.connections.push(conn);
    }
    Ok(())
}

fn acceptor() -> Res<tokio_rustls::TlsAcceptor> {
    use rustls::pki_types::pem::PemObject as _;
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let certs = rustls::pki_types::CertificateDer::pem_file_iter(dir.join("cert.pem"))?
        .collect::<Result<Vec<_>, _>>()?;
    let key = rustls::pki_types::PrivateKeyDer::from_pem_file(dir.join("key.pem"))?;
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut c = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(certs, key)?;
    c.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(tokio_rustls::TlsAcceptor::from(Arc::new(c)))
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Res<()> {
    let mut args = std::env::args().skip(1);
    let chrome = args
        .next()
        .unwrap_or_else(|| "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome".into());
    let version = String::from_utf8(
        std::process::Command::new(&chrome)
            .arg("--version")
            .output()?
            .stdout,
    )?;
    let version = version
        .split_whitespace()
        .last()
        .ok_or("no Chrome version")?
        .to_string();
    let major = version.split('.').next().unwrap_or("0").to_string();
    let out = args.next().unwrap_or_else(|| {
        format!(
            "{}/tests/fixtures/chrome-{major}.json",
            env!("CARGO_MANIFEST_DIR")
        )
    });

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let acceptor = acceptor()?;
    let log = Arc::new(Mutex::new(Log::default()));
    let done = Arc::new(tokio::sync::Notify::new());
    let profile = std::env::temp_dir().join(format!("pageon-chrome-capture-{port}"));
    let mut browser = std::process::Command::new(&chrome)
        .args([
            "--headless=new",
            "--ignore-certificate-errors",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
            "--disable-component-update",
        ])
        .arg(format!("--user-data-dir={}", profile.display()))
        .arg(format!("https://localhost:{port}/"))
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    let mut tasks = tokio::task::JoinSet::new();
    let deadline = tokio::time::sleep(Duration::from_secs(30));
    tokio::pin!(deadline);
    let finished = done.clone();
    loop {
        tokio::select! {
            a = listener.accept() => {
                let (tcp, _) = a?;
                tasks.spawn(connection(tcp, acceptor.clone(), port, log.clone(), done.clone()));
            }
            () = finished.notified() => break,
            () = &mut deadline => { eprintln!("timed out waiting for the page"); break }
        }
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    let _ = browser.kill();
    let _ = browser.wait();
    tasks.abort_all();
    while tasks.join_next().await.is_some() {}
    let _ = std::fs::remove_dir_all(&profile);
    let l = log.lock().map_err(|_| "log poisoned")?;
    let json = serde_json::json!({
        "chrome": version,
        "platform": std::env::consts::OS,
        "connections": l.connections,
        "requests": l.requests,
    });
    std::fs::write(&out, serde_json::to_string_pretty(&json)? + "\n")?;
    println!("wrote {out}");
    Ok(())
}
