//! The transport against local servers that count their own bytes: exact socket totals,
//! reuse within a route only, decoding with a cap, header validation, the resend rule,
//! WebSockets and address vetting.

#![allow(clippy::disallowed_types)] // the transport itself; engine code goes through pageon_env::Env

use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use pageon_transport::{Config, Error, Grant, Identity, Request, Route, Transport};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::{TcpListener, TcpStream};

fn fixture(name: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn ca() -> Vec<Vec<u8>> {
    use rustls::pki_types::pem::PemObject as _;
    rustls::pki_types::CertificateDer::pem_file_iter(fixture("ca.pem"))
        .unwrap()
        .map(|c| c.unwrap().to_vec())
        .collect()
}

fn acceptor(alpn: &[&[u8]]) -> tokio_rustls::TlsAcceptor {
    acceptor_with("cert.pem", "key.pem", alpn)
}

fn acceptor_with(cert: &str, key: &str, alpn: &[&[u8]]) -> tokio_rustls::TlsAcceptor {
    use rustls::pki_types::pem::PemObject as _;
    let certs = rustls::pki_types::CertificateDer::pem_file_iter(fixture(cert))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    let key = rustls::pki_types::PrivateKeyDer::from_pem_file(fixture(key)).unwrap();
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut c = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .unwrap();
    c.alpn_protocols = alpn.iter().map(|a| a.to_vec()).collect();
    tokio_rustls::TlsAcceptor::from(Arc::new(c))
}

fn transport(identity: Identity) -> Transport {
    Transport::new(Config {
        identity,
        proxy: None,
        roots: ca(),
        max_body: 1 << 20,
    })
    .unwrap()
}

/// Every identity this build has.
fn identities() -> Vec<Identity> {
    vec![
        Identity::Agent,
        #[cfg(feature = "chrome")]
        Identity::Chrome,
    ]
}

fn route(site: &str) -> Route {
    Route {
        grant: Grant::Any,
        site: site.into(),
    }
}

fn get(url: String) -> Request {
    Request {
        method: "GET".into(),
        url,
        ..Request::default()
    }
}

async fn drain(mut r: pageon_transport::Response) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    while let Some(c) = r.body.chunk().await {
        out.extend_from_slice(&c?);
    }
    Ok(out)
}

/// A server socket that counts its bytes.
struct Counting {
    inner: TcpStream,
    read: Arc<AtomicU64>,
    written: Arc<AtomicU64>,
}

impl AsyncRead for Counting {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let r = Pin::new(&mut self.inner).poll_read(cx, buf);
        self.read
            .fetch_add((buf.filled().len() - before) as u64, Ordering::Relaxed);
        r
    }
}

impl AsyncWrite for Counting {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        b: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let r = Pin::new(&mut self.inner).poll_write(cx, b);
        if let Poll::Ready(Ok(n)) = r {
            self.written.fetch_add(n as u64, Ordering::Relaxed);
        }
        r
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

#[derive(Default, Clone)]
struct Tally {
    accepts: Arc<AtomicUsize>,
    requests: Arc<AtomicUsize>,
    /// TLS handshakes that resumed an earlier session.
    resumed: Arc<AtomicUsize>,
    read: Arc<AtomicU64>,
    written: Arc<AtomicU64>,
}

/// An HTTP/2 over TLS server answering every request with `body`, labelled with
/// `content-encoding` when given.
async fn h2_server(body: &'static [u8], encoding: Option<&'static str>) -> (u16, Tally) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let tally = Tally::default();
    let t = tally.clone();
    let acceptor = acceptor(&[b"h2"]);
    tokio::spawn(async move {
        loop {
            let Ok((s, _)) = l.accept().await else { return };
            t.accepts.fetch_add(1, Ordering::Relaxed);
            let io = Counting {
                inner: s,
                read: t.read.clone(),
                written: t.written.clone(),
            };
            let (acceptor, t) = (acceptor.clone(), t.clone());
            tokio::spawn(async move {
                let Ok(tls) = acceptor.accept(io).await else {
                    return;
                };
                if tls.get_ref().1.handshake_kind() == Some(rustls::HandshakeKind::Resumed) {
                    t.resumed.fetch_add(1, Ordering::Relaxed);
                }
                let mut conn = http2::server::handshake(tls).await.unwrap();
                while let Some(Ok((_req, mut respond))) = conn.accept().await {
                    t.requests.fetch_add(1, Ordering::Relaxed);
                    let mut b = http::Response::builder();
                    if let Some(e) = encoding {
                        b = b.header("content-encoding", e);
                    }
                    let mut send = respond.send_response(b.body(()).unwrap(), false).unwrap();
                    send.send_data(Bytes::from_static(body), true).unwrap();
                }
            });
        }
    });
    (port, tally)
}

#[tokio::test]
async fn socket_totals_equal_the_servers_counts() {
    for identity in identities() {
        socket_totals_with(identity).await;
    }
}

async fn socket_totals_with(identity: Identity) {
    let (port, tally) = h2_server(b"hello", None).await;
    let t = transport(identity);
    for _ in 0..3 {
        let r = t
            .send(get(format!("https://localhost:{port}/")), &route(""))
            .await
            .unwrap();
        assert_eq!(drain(r).await.unwrap(), b"hello");
    }
    let counters = t.counters().clone();
    drop(t);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(tally.accepts.load(Ordering::Relaxed), 1, "one connection");
    // Exact, except that the server may stop reading before the client's closing TLS 1.3
    // close_notify record (24 bytes) arrives.
    let unread = counters.written() - tally.read.load(Ordering::Relaxed);
    assert!(
        unread == 0 || unread == 24,
        "{identity:?}: {unread} bytes unaccounted"
    );
    // The client may not have read a trailing session ticket before closing.
    let (read, sent) = (counters.read(), tally.written.load(Ordering::Relaxed));
    assert!(
        read <= sent && sent - read < 1024,
        "{identity:?}: read {read} of {sent}"
    );
    assert!(read > 0);
}

#[tokio::test]
async fn connections_are_reused_only_within_a_route() {
    let (port, tally) = h2_server(b"x", None).await;
    let t = transport(Identity::Agent);
    for site in ["https://a.test", "https://a.test", "https://b.test"] {
        let r = t
            .send(get(format!("https://localhost:{port}/")), &route(site))
            .await
            .unwrap();
        drain(r).await.unwrap();
    }
    assert_eq!(tally.accepts.load(Ordering::Relaxed), 2);
    assert_eq!(tally.requests.load(Ordering::Relaxed), 3);
}

#[tokio::test]
async fn a_preconnected_connection_carries_the_first_request() {
    let (port, tally) = h2_server(b"x", None).await;
    let t = Arc::new(transport(Identity::Agent));
    let url = format!("https://localhost:{port}/");
    // A request waits for a connection announced before it, even one nothing has begun to open.
    let opening = t.preconnect(&url, &route("https://a.test"));
    let request = tokio::spawn({
        let (t, url) = (t.clone(), url.clone());
        async move { t.send(get(url), &route("https://a.test")).await }
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    let warm = tokio::spawn(opening);
    let r = request.await.unwrap().unwrap();
    drain(r).await.unwrap();
    warm.await.unwrap().unwrap();
    // Preconnecting again with a pooled connection is a no-op.
    t.preconnect(&url, &route("https://a.test")).await.unwrap();
    assert_eq!(tally.accepts.load(Ordering::Relaxed), 1);
    assert_eq!(tally.requests.load(Ordering::Relaxed), 1);
    // Another site's partition does not share it.
    t.preconnect(&url, &route("https://b.test")).await.unwrap();
    assert_eq!(tally.accepts.load(Ordering::Relaxed), 2);
    // Vetting applies: a public grant never dials loopback.
    let mut public = route("https://a.test");
    public.grant = Grant::Public;
    assert!(t.preconnect(&url, &public).await.is_err());
}

/// A connection opened ahead whose handshake never finishes (a lost packet, a dead path) held
/// every request to its origin until the request's own limit.
#[tokio::test]
async fn a_stalled_preconnect_does_not_hold_its_origin_s_requests() {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let accepts = Arc::new(AtomicUsize::new(0));
    let n = accepts.clone();
    let acceptor = acceptor(&[b"h2"]);
    tokio::spawn(async move {
        // The first connection is accepted and never answered.
        let mut silent = Vec::new();
        loop {
            let Ok((s, _)) = l.accept().await else { return };
            if n.fetch_add(1, Ordering::Relaxed) == 0 {
                silent.push(s);
                continue;
            }
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let Ok(tls) = acceptor.accept(s).await else {
                    return;
                };
                let mut conn = http2::server::handshake(tls).await.unwrap();
                while let Some(Ok((_req, mut respond))) = conn.accept().await {
                    let head = http::Response::builder().body(()).unwrap();
                    let mut send = respond.send_response(head, false).unwrap();
                    send.send_data(Bytes::from_static(b"own"), true).unwrap();
                }
            });
        }
    });
    let t = Arc::new(transport(Identity::Agent));
    let url = format!("https://localhost:{port}/");
    let warm = tokio::spawn({
        let (t, url) = (t.clone(), url.clone());
        async move { t.preconnect(&url, &route("")).await }
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    for _ in 0..2 {
        let r = tokio::time::timeout(Duration::from_secs(4), t.send(get(url.clone()), &route("")))
            .await
            .expect("sent on a connection of its own")
            .unwrap();
        assert_eq!(drain(r).await.unwrap(), b"own");
    }
    // The stalled one and the request's own, which the second request shares.
    assert_eq!(accepts.load(Ordering::Relaxed), 2);
    // The connection opened ahead gives up by itself.
    assert!(warm.await.unwrap().is_err());
}

#[tokio::test]
async fn bodies_are_decoded_and_capped() {
    use std::io::Write as _;
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    gz.write_all(b"decoded!").unwrap();
    let small: &'static [u8] = Box::leak(gz.finish().unwrap().into_boxed_slice());
    let (port, _) = h2_server(small, Some("gzip")).await;
    let t = transport(Identity::Agent);
    let r = t
        .send(get(format!("https://localhost:{port}/")), &route(""))
        .await
        .unwrap();
    assert!(!r.headers.iter().any(|(k, _)| k == "content-encoding"));
    assert_eq!(drain(r).await.unwrap(), b"decoded!");

    // Several codings are undone, the last one first; an unknown one, or too many, leaves the
    // body as it came.
    let mut twice = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    twice.write_all(small).unwrap();
    let twice: &'static [u8] = Box::leak(twice.finish().unwrap().into_boxed_slice());
    for (named, body, expected) in [
        ("gzip, deflate", twice, &b"decoded!"[..]),
        ("identity, GZIP", small, b"decoded!"),
        ("gzip, unknown", small, small),
        ("gzip, gzip, gzip, gzip, gzip, gzip", small, small),
    ] {
        let (port, _) = h2_server(body, Some(named)).await;
        let r = t
            .send(get(format!("https://localhost:{port}/")), &route(""))
            .await
            .unwrap();
        assert_eq!(drain(r).await.unwrap(), expected, "{named}");
    }

    // Redirects say gzip and have no body: empty. A body cut off in the middle is an error.
    let (port, _) = h2_server(b"", Some("gzip")).await;
    let url = format!("https://localhost:{port}/");
    let r = t.send(get(url), &route("")).await.unwrap();
    assert_eq!(drain(r).await.unwrap(), b"");
    let (port, _) = h2_server(&small[..small.len() / 2], Some("gzip")).await;
    let url = format!("https://localhost:{port}/");
    let r = t.send(get(url), &route("")).await.unwrap();
    assert!(drain(r).await.is_err());

    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    gz.write_all(&vec![0u8; 8 << 20]).unwrap();
    let bomb: &'static [u8] = Box::leak(gz.finish().unwrap().into_boxed_slice());
    assert!(bomb.len() < 64 << 10);
    let (port, _) = h2_server(bomb, Some("gzip")).await;
    let r = t
        .send(get(format!("https://localhost:{port}/")), &route(""))
        .await
        .unwrap();
    assert_eq!(drain(r).await, Err(Error::TooLarge(1 << 20)));

    // The same for zstd: 8 MiB of zeros in a few hundred bytes.
    use tokio::io::AsyncReadExt as _;
    let zeros = vec![0u8; 8 << 20];
    let mut z = async_compression::tokio::bufread::ZstdEncoder::new(zeros.as_slice());
    let mut packed = Vec::new();
    z.read_to_end(&mut packed).await.unwrap();
    let bomb: &'static [u8] = Box::leak(packed.into_boxed_slice());
    assert!(bomb.len() < 64 << 10);
    let (port, _) = h2_server(bomb, Some("zstd")).await;
    let r = t
        .send(get(format!("https://localhost:{port}/")), &route(""))
        .await
        .unwrap();
    assert_eq!(drain(r).await, Err(Error::TooLarge(1 << 20)));
}

#[tokio::test]
async fn tls_sessions_resume_only_within_a_site() {
    let (port, tally) = h2_server(b"x", None).await;
    let t = transport(Identity::Agent);
    let url = format!("https://localhost:{port}/");
    // Fresh connections each time: the first full, the second resumed, then another site full.
    for site in ["https://a.test", "https://a.test", "https://b.test"] {
        let r = t
            .send_unpooled(get(url.clone()), &route(site))
            .await
            .unwrap();
        drain(r).await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(tally.accepts.load(Ordering::Relaxed), 3);
    assert_eq!(
        tally.resumed.load(Ordering::Relaxed),
        1,
        "only a.test resumes"
    );
}

#[tokio::test]
async fn profiles_share_no_connection_and_no_ticket() {
    let (port, tally) = h2_server(b"x", None).await;
    let url = format!("https://localhost:{port}/");
    let all: Vec<Transport> = identities().into_iter().map(transport).collect();
    for t in &all {
        drain(
            t.send(get(url.clone()), &route("https://a.test"))
                .await
                .unwrap(),
        )
        .await
        .unwrap();
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    // One full handshake per profile, then each resumes only its own session.
    assert_eq!(tally.accepts.load(Ordering::Relaxed), all.len());
    assert_eq!(tally.resumed.load(Ordering::Relaxed), 0);
    for t in &all {
        drain(
            t.send_unpooled(get(url.clone()), &route("https://a.test"))
                .await
                .unwrap(),
        )
        .await
        .unwrap();
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(tally.resumed.load(Ordering::Relaxed), all.len());
}

#[tokio::test]
async fn an_untrusted_certificate_fails_directly_and_through_a_proxy() {
    for identity in identities() {
        let (site, tally) = h2_server(b"x", None).await;
        let url = format!("https://localhost:{site}/");
        // Not the test CA: the bundled roots only.
        let untrusting = Transport::new(Config {
            identity,
            proxy: None,
            roots: Vec::new(),
            max_body: 1 << 20,
        })
        .unwrap();
        let direct = untrusting.send(get(url.clone()), &route("")).await;
        assert!(
            matches!(direct, Err(Error::Tls(_))),
            "{identity:?}: {:?}",
            direct.err()
        );
        // Through an https proxy whose certificate is untrusted: refused at the proxy, and
        // nothing reaches the site.
        let proxy = https_proxy().await;
        let t = Transport::new(Config {
            identity,
            proxy: Some(
                pageon_transport::Proxy::all(&format!("https://localhost:{proxy}")).unwrap(),
            ),
            roots: Vec::new(),
            max_body: 1 << 20,
        })
        .unwrap();
        let at_proxy = t.send(get(url), &route("")).await;
        assert!(
            matches!(at_proxy, Err(Error::Tls(_))),
            "{identity:?}: {:?}",
            at_proxy.err()
        );
        // Through a plain `http://` proxy the only TLS is the site's own, inside the tunnel:
        // its certificate is checked end to end.
        let t = Transport::new(Config {
            identity,
            proxy: Some(
                pageon_transport::Proxy::all(&format!("http://127.0.0.1:{}", http_proxy().await))
                    .unwrap(),
            ),
            roots: Vec::new(),
            max_body: 1 << 20,
        })
        .unwrap();
        let tunnelled = t
            .send(get(format!("https://localhost:{site}/")), &route(""))
            .await;
        assert!(
            matches!(tunnelled, Err(Error::Tls(_))),
            "{identity:?}: {:?}",
            tunnelled.err()
        );
        // A trusted chain for the wrong host: the proxy resolves `wrong.test` to the site,
        // whose certificate names only localhost.
        let (port, _) = socks5_proxy().await;
        let t = proxied(identity, format!("socks5h://127.0.0.1:{port}"));
        let wrong = t
            .send(get(format!("https://wrong.test:{site}/")), &route(""))
            .await;
        assert!(
            matches!(wrong, Err(Error::Tls(_))),
            "{identity:?}: {:?}",
            wrong.err()
        );
        assert_eq!(tally.requests.load(Ordering::Relaxed), 0);
    }
}

#[tokio::test]
async fn an_expired_certificate_fails() {
    use rustls::pki_types::pem::PemObject as _;
    // A certificate for localhost, valid in 2020 only, from a trusted CA that is valid now:
    // only the leaf's dates are wrong.
    let root: Vec<Vec<u8>> =
        rustls::pki_types::CertificateDer::pem_file_iter(fixture("expired-ca.pem"))
            .unwrap()
            .map(|c| c.unwrap().to_vec())
            .collect();
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let acceptor = acceptor_with("expired.pem", "expired-key.pem", &[b"h2"]);
    tokio::spawn(async move {
        while let Ok((s, _)) = l.accept().await {
            let a = acceptor.clone();
            tokio::spawn(async move {
                let _ = a.accept(s).await;
            });
        }
    });
    for identity in identities() {
        let t = Transport::new(Config {
            identity,
            proxy: None,
            roots: root.clone(),
            max_body: 1 << 20,
        })
        .unwrap();
        let r = t
            .send(get(format!("https://localhost:{port}/")), &route(""))
            .await;
        let Err(Error::Tls(e)) = r else {
            panic!("{identity:?}: {:?}", r.err())
        };
        assert!(e.to_lowercase().contains("expired"), "{identity:?}: {e}");
    }
}

/// A plain HTTP/1.1 server: `script(n, request_head)` returns the bytes to answer the n-th
/// request on a connection with, or `None` to close it.
async fn h1_server(
    script: fn(usize, &str) -> Option<&'static [u8]>,
) -> (u16, Arc<std::sync::Mutex<Vec<String>>>) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let s2 = seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = l.accept().await else {
                return;
            };
            let seen = s2.clone();
            tokio::spawn(async move {
                for n in 0.. {
                    let mut head = Vec::new();
                    let mut b = [0u8; 1];
                    while !head.ends_with(b"\r\n\r\n") {
                        if s.read(&mut b).await.unwrap_or(0) == 0 {
                            return;
                        }
                        head.push(b[0]);
                    }
                    let text = String::from_utf8_lossy(&head).into_owned();
                    seen.lock().unwrap().push(text.clone());
                    match script(n, &text) {
                        Some(reply) => s.write_all(reply).await.unwrap(),
                        None => return,
                    }
                }
            });
        }
    });
    (port, seen)
}

#[tokio::test]
async fn header_injection_is_refused_before_sending() {
    let (port, seen) =
        h1_server(|_, _| Some(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n")).await;
    let t = transport(Identity::Agent);
    let mut req = get(format!("http://127.0.0.1:{port}/"));
    req.headers
        .push(("x-a".into(), "1\r\nGET /smuggled HTTP/1.1".into()));
    assert!(t.send(req, &route("")).await.is_err());
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn http1_headers_keep_their_case_and_order() {
    let (port, seen) =
        h1_server(|_, _| Some(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n")).await;
    let t = transport(Identity::Agent);
    let mut req = get(format!("http://127.0.0.1:{port}/p?q=1"));
    req.headers = vec![
        ("sec-ch-ua".into(), "a".into()),
        ("User-Agent".into(), "b".into()),
        ("Accept".into(), "c".into()),
        ("Cookie".into(), "name=Jürgen".into()),
    ];
    drain(t.send(req, &route("")).await.unwrap()).await.unwrap();
    let head = seen.lock().unwrap()[0].clone();
    assert_eq!(
        head,
        format!(
            "GET /p?q=1 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nsec-ch-ua: a\r\nUser-Agent: b\r\nAccept: c\r\nCookie: name=Jürgen\r\n\r\n"
        )
    );
}

#[tokio::test]
async fn a_body_carries_its_length() {
    let (port, seen) =
        h1_server(|_, _| Some(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n")).await;
    let t = transport(Identity::Agent);
    let mut post = get(format!("http://127.0.0.1:{port}/"));
    post.method = "POST".into();
    post.headers = vec![("content-type".into(), "application/json".into())];
    post.body = Bytes::from_static(b"{}");
    drain(t.send(post, &route("")).await.unwrap())
        .await
        .unwrap();
    let head = seen.lock().unwrap()[0].to_ascii_lowercase();
    assert!(head.contains("\r\ncontent-length: 2\r\n"), "{head}");
}

#[tokio::test]
async fn a_post_is_never_resent_but_a_get_is() {
    // The first request on a connection is answered; the second is read, then the
    // connection closes without a reply.
    let (port, seen) =
        h1_server(|n, _| (n == 0).then_some(&b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n"[..]))
            .await;
    let t = transport(Identity::Agent);
    let url = format!("http://127.0.0.1:{port}/");
    drain(t.send(get(url.clone()), &route("")).await.unwrap())
        .await
        .unwrap();
    let mut post = get(url.clone());
    post.method = "POST".into();
    post.body = Bytes::from_static(b"buy");
    assert!(t.send(post, &route("")).await.is_err());
    let posts = seen
        .lock()
        .unwrap()
        .iter()
        .filter(|h| h.starts_with("POST"))
        .count();
    assert_eq!(posts, 1, "the POST reached the server once");

    drain(t.send(get(url.clone()), &route("")).await.unwrap())
        .await
        .unwrap();
    // A GET on a connection that closes unanswered is resent on a new connection.
    let r = t.send(get(url), &route("")).await;
    assert!(r.is_ok(), "{:?}", r.err());
}

#[tokio::test]
async fn public_grants_refuse_private_addresses() {
    let t = transport(Identity::Agent);
    let r = t
        .send(
            get("http://127.0.0.1:9/".into()),
            &Route {
                grant: Grant::Public,
                site: String::new(),
            },
        )
        .await;
    assert!(matches!(r, Err(Error::Blocked(_))), "{:?}", r.err());
}

#[tokio::test]
async fn websockets_upgrade_and_count() {
    for identity in identities() {
        websocket_with(identity).await;
    }
}

async fn websocket_with(identity: Identity) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let acceptor = acceptor(&[b"http/1.1"]);
    let read = Arc::new(AtomicU64::new(0));
    let written = Arc::new(AtomicU64::new(0));
    let (r2, w2) = (read.clone(), written.clone());
    tokio::spawn(async move {
        let (s, _) = l.accept().await.unwrap();
        let io = Counting {
            inner: s,
            read: r2,
            written: w2,
        };
        let tls = acceptor.accept(io).await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(tls).await.unwrap();
        while let Some(Ok(m)) = ws.next().await {
            if m.is_close() {
                break;
            }
            if m.is_text() {
                ws.send(m).await.unwrap();
            }
        }
    });
    let t = transport(identity);
    let (status, _, mut ws) = t
        .websocket(
            get(format!("wss://localhost:{port}/ws")),
            &route(""),
            1 << 20,
        )
        .await
        .unwrap();
    assert_eq!(status, 101);
    ws.send(tokio_tungstenite::tungstenite::Message::text("ping"))
        .await
        .unwrap();
    let echo = ws.next().await.unwrap().unwrap();
    assert_eq!(echo.into_text().unwrap().as_str(), "ping");
    ws.close(None).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(t.counters().written(), read.load(Ordering::Relaxed));
    assert!(t.counters().read() > 0);
}

#[tokio::test]
async fn the_agent_pins_its_http2_windows() {
    // The agent's preface: SETTINGS carries the 1 MiB stream window, WINDOW_UPDATE widens the
    // connection's to 4 MiB from the protocol's 65,535 bytes. These bound what a stalled
    // event stream can hold before its queue charges it.
    use pageon_transport::profile::{AGENT_CONNECTION_WINDOW, AGENT_STREAM_WINDOW};
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let tls = acceptor(&[b"h2"]);
    let server = tokio::spawn(async move {
        let (s, _) = l.accept().await.unwrap();
        let mut s = tls.accept(s).await.unwrap();
        let mut seen = Vec::new();
        loop {
            let mut b = [0u8; 4096];
            let n = s.read(&mut b).await.unwrap();
            assert!(n > 0, "the client closed before its first HEADERS");
            seen.extend_from_slice(&b[..n]);
            if let Ok(p) = pageon_transport::capture::preface(&mut std::io::Cursor::new(&seen)) {
                return p;
            }
        }
    });
    let t = transport(Identity::Agent);
    let req = get(format!("https://localhost:{port}/"));
    let _ = tokio::time::timeout(Duration::from_secs(2), t.send(req, &route(""))).await;
    let p = server.await.unwrap();
    assert!(
        p.settings.contains(&(4, AGENT_STREAM_WINDOW)),
        "{:?}",
        p.settings
    );
    assert_eq!(p.window, AGENT_CONNECTION_WINDOW - 65_535);
}

/// Reads a `CONNECT` head and returns its target.
async fn connect_head<S: AsyncRead + Unpin>(s: &mut S) -> String {
    let mut head = Vec::new();
    let mut b = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        assert_eq!(s.read(&mut b).await.unwrap(), 1);
        head.push(b[0]);
    }
    let line = String::from_utf8_lossy(&head)
        .lines()
        .next()
        .unwrap()
        .to_string();
    assert!(line.starts_with("CONNECT "), "{line}");
    line.split_whitespace().nth(1).unwrap().to_string()
}

/// An `https://` proxy: TLS from the client, `CONNECT`, then bytes both ways.
async fn https_proxy() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let tls = acceptor(&[b"http/1.1"]);
    tokio::spawn(async move {
        let (s, _) = l.accept().await.unwrap();
        let mut s = tls.accept(s).await.unwrap();
        tunnel_to_target(&mut s).await;
    });
    port
}

/// An `http://` proxy: plain `CONNECT`, then bytes both ways. The only TLS is the site's.
async fn http_proxy() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (mut s, _) = l.accept().await.unwrap();
        tunnel_to_target(&mut s).await;
    });
    port
}

async fn tunnel_to_target<S: AsyncRead + AsyncWrite + Unpin>(s: &mut S) {
    let target = connect_head(s).await;
    let mut up = TcpStream::connect(target).await.unwrap();
    s.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
        .await
        .unwrap();
    let _ = tokio::io::copy_bidirectional(s, &mut up).await;
}

/// A SOCKS5 proxy without authentication. It answers "connection refused" when it cannot
/// reach a destination, and reports the destination it connected to.
async fn socks5_proxy() -> (u16, tokio::sync::oneshot::Receiver<(u8, String)>) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let (tx, rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let mut tx = Some(tx);
        loop {
            let Ok((mut s, _)) = l.accept().await else {
                return;
            };
            let mut g = [0u8; 3];
            s.read_exact(&mut g).await.unwrap();
            assert_eq!(g, [5, 1, 0]);
            s.write_all(&[5, 0]).await.unwrap();
            let mut h = [0u8; 4];
            s.read_exact(&mut h).await.unwrap();
            let host = match h[3] {
                1 => {
                    let mut a = [0u8; 4];
                    s.read_exact(&mut a).await.unwrap();
                    std::net::Ipv4Addr::from(a).to_string()
                }
                4 => {
                    let mut a = [0u8; 16];
                    s.read_exact(&mut a).await.unwrap();
                    std::net::Ipv6Addr::from(a).to_string()
                }
                3 => {
                    let mut n = [0u8; 1];
                    s.read_exact(&mut n).await.unwrap();
                    let mut name = vec![0u8; n[0] as usize];
                    s.read_exact(&mut name).await.unwrap();
                    String::from_utf8(name).unwrap()
                }
                t => panic!("address type {t}"),
            };
            let mut p = [0u8; 2];
            s.read_exact(&mut p).await.unwrap();
            let port = u16::from_be_bytes(p);
            // Every name is this machine: the proxy resolves, the site's certificate decides.
            let addr = if host.parse::<std::net::IpAddr>().is_err() {
                "127.0.0.1".to_string()
            } else {
                host.clone()
            };
            let Ok(mut up) = TcpStream::connect((addr.as_str(), port)).await else {
                let _ = s.write_all(&[5, 5, 0, 1, 0, 0, 0, 0, 0, 0]).await;
                continue;
            };
            if let Some(tx) = tx.take() {
                let _ = tx.send((h[3], host));
            }
            s.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await.unwrap();
            tokio::spawn(async move {
                let _ = tokio::io::copy_bidirectional(&mut s, &mut up).await;
            });
        }
    });
    (port, rx)
}

fn proxied(identity: Identity, url: String) -> Transport {
    Transport::new(Config {
        identity,
        proxy: Some(pageon_transport::Proxy::all(&url).unwrap()),
        roots: ca(),
        max_body: 1 << 20,
    })
    .unwrap()
}

#[tokio::test]
async fn https_and_socks5_proxies_carry_tls() {
    for identity in identities() {
        // TLS to the proxy, the site's TLS inside the tunnel.
        let (site, _) = h2_server(b"via https proxy", None).await;
        let t = proxied(
            identity,
            format!("https://localhost:{}", https_proxy().await),
        );
        let r = t
            .send(get(format!("https://localhost:{site}/")), &route(""))
            .await
            .unwrap_or_else(|e| panic!("{identity:?}: {e}"));
        assert_eq!(drain(r).await.unwrap(), b"via https proxy");

        // socks5://: pageon resolves and vets, the proxy gets an address.
        let (site, _) = h2_server(b"via socks5", None).await;
        let (port, seen) = socks5_proxy().await;
        let t = proxied(identity, format!("socks5://127.0.0.1:{port}"));
        let r = t
            .send(get(format!("https://localhost:{site}/")), &route(""))
            .await
            .unwrap_or_else(|e| panic!("{identity:?}: {e}"));
        assert_eq!(drain(r).await.unwrap(), b"via socks5");
        let (kind, host) = seen.await.unwrap();
        assert_eq!(kind, 1, "an IPv4 address, not a name");
        assert!(host == "127.0.0.1", "{host}");

        // socks5h://: the proxy resolves the name.
        let (site, _) = h2_server(b"via socks5h", None).await;
        let (port, seen) = socks5_proxy().await;
        let t = proxied(identity, format!("socks5h://127.0.0.1:{port}"));
        let r = t
            .send(get(format!("https://localhost:{site}/")), &route(""))
            .await
            .unwrap_or_else(|e| panic!("{identity:?}: {e}"));
        assert_eq!(drain(r).await.unwrap(), b"via socks5h");
        assert_eq!(seen.await.unwrap(), (3, "localhost".to_string()));
    }
}

#[tokio::test]
async fn a_socks5_proxy_never_gets_a_vetted_out_address() {
    // socks5:// resolves locally, so a Public grant still refuses the private network.
    let (port, _) = socks5_proxy().await;
    let t = proxied(Identity::Agent, format!("socks5://127.0.0.1:{port}"));
    let public = Route {
        grant: Grant::Public,
        site: String::new(),
    };
    let e = t
        .send(get("https://localhost:1/".into()), &public)
        .await
        .err()
        .unwrap();
    assert!(matches!(e, Error::Blocked(_)), "{e:?}");
}

/// Without roots of its own a transport trusts the bundled web PKI roots, or instead the PEM
/// bundle `SSL_CERT_FILE` names. The variable is read per process, so the trusting half runs
/// in a child of this test binary.
#[tokio::test]
async fn ssl_cert_file_replaces_the_bundled_roots() {
    const CHILD: &str = "PAGEON_TEST_CERT_FILE_CHILD";
    let child = std::env::var_os(CHILD).is_some();
    if !child && std::env::var_os("SSL_CERT_FILE").is_some() {
        return; // the operator's own bundle decides; nothing to compare
    }
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let acceptor = acceptor(&[b"h2"]);
    tokio::spawn(async move {
        while let Ok((s, _)) = l.accept().await {
            let a = acceptor.clone();
            tokio::spawn(async move {
                let _ = a.accept(s).await;
            });
        }
    });
    for identity in identities() {
        let t = Transport::new(Config {
            identity,
            proxy: None,
            roots: Vec::new(),
            max_body: 1 << 20,
        })
        .unwrap();
        let r = t
            .send(get(format!("https://localhost:{port}/")), &route(""))
            .await;
        match r {
            // The handshake passed; the server then hung up.
            Err(Error::Tls(e)) if child => panic!("{identity:?}: {e}"),
            _ if child => {}
            Err(Error::Tls(e)) => assert!(e.to_lowercase().contains("issuer"), "{identity:?}: {e}"),
            other => panic!("{identity:?}: the test CA was trusted: {:?}", other.err()),
        }
    }
    if child {
        return;
    }
    let run = |file: std::path::PathBuf| {
        std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "ssl_cert_file_replaces_the_bundled_roots"])
            .env(CHILD, "1")
            .env("SSL_CERT_FILE", file)
            .output()
            .unwrap()
    };
    let out = run(fixture("ca.pem"));
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    // A file with no certificate fails at setup, not silently with no roots.
    let out = run(fixture("key.pem"));
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("SSL_CERT_FILE"));
}
