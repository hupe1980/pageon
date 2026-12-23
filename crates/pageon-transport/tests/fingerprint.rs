//! The `chrome` profile's first bytes equal Chrome's: JA4 of the ClientHello and the Akamai
//! fingerprint of the HTTP/2 preface, for a document connection and a WebSocket connection.

#![allow(clippy::disallowed_types)] // the transport itself; engine code goes through pageon_env::Env
#![cfg(feature = "chrome")]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;

use bytes::Bytes;
use pageon_transport::{Exec, capture, chrome, profile};

/// Chrome 159's JA4, as captured (`fixtures/chrome-159.json`, first connection).
const JA4: &str = "t13d1517h2_8daaf6152771_cb7bf5808d99";
/// Chrome 159 on a new WebSocket connection: ALPN `http/1.1` only, no ALPS. The capture's
/// WebSocket connection resumed a session (`pre_shared_key`, 41): without it, 16 extensions.
const WS_JA4: &str = "t13d1516h1_8daaf6152771_5b37b36a67c0";
/// Chrome's Akamai HTTP/2 fingerprint.
const AKAMAI: &str = "1:65536;2:0;4:6291456;6:262144|15663105|0|m,a,s,p";

fn fixture(name: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn cert_der() -> Vec<Vec<u8>> {
    use rustls::pki_types::pem::PemObject as _;
    rustls::pki_types::CertificateDer::pem_file_iter(fixture("ca.pem"))
        .unwrap_or_else(|e| panic!("{e}"))
        .map(|c| c.map(|c| c.to_vec()).unwrap_or_else(|e| panic!("{e}")))
        .collect()
}

fn server_config(alpn: &[u8]) -> Arc<rustls::ServerConfig> {
    use rustls::pki_types::pem::PemObject as _;
    let certs = rustls::pki_types::CertificateDer::pem_file_iter(fixture("cert.pem"))
        .unwrap_or_else(|e| panic!("{e}"))
        .collect::<Result<Vec<_>, _>>()
        .unwrap_or_else(|e| panic!("{e}"));
    let key = rustls::pki_types::PrivateKeyDer::from_pem_file(fixture("key.pem"))
        .unwrap_or_else(|e| panic!("{e}"));
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut c = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap_or_else(|e| panic!("{e}"))
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .unwrap_or_else(|e| panic!("{e}"));
    c.alpn_protocols = vec![alpn.to_vec()];
    Arc::new(c)
}

/// Replays the already-read ClientHello before the socket.
struct Prefixed(std::io::Cursor<Vec<u8>>, TcpStream);

impl Read for Prefixed {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self.0.read(buf)? {
            0 => self.1.read(buf),
            n => Ok(n),
        }
    }
}

impl Write for Prefixed {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.1.write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.1.flush()
    }
}

type Seen = std::thread::JoinHandle<(Vec<u8>, Option<String>)>;

/// Accepts one connection, returns its ClientHello and, for `h2`, its preface.
fn serve(alpn: &'static [u8]) -> (u16, Seen) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap_or_else(|e| panic!("{e}"));
    let port = listener.local_addr().map_or(0, |a| a.port());
    let config = server_config(alpn);
    let t = std::thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap_or_else(|e| panic!("{e}"));
        let hello = capture::read_hello(&mut s).unwrap_or_else(|e| panic!("{e}"));
        let conn = rustls::ServerConnection::new(config).unwrap_or_else(|e| panic!("{e}"));
        let mut t =
            rustls::StreamOwned::new(conn, Prefixed(std::io::Cursor::new(hello.clone()), s));
        let akamai = if alpn == b"h2" {
            let p = capture::preface(&mut t).unwrap_or_else(|e| panic!("{e}"));
            // A document: exclusive on stream 0, wire weight 256 (the frame carries 255).
            assert_eq!(p.priority, Some((true, 0, 255)), "HEADERS priority");
            Some(p.akamai())
        } else {
            while t.conn.is_handshaking() {
                t.conn
                    .complete_io(&mut t.sock)
                    .unwrap_or_else(|e| panic!("{e}"));
            }
            None
        };
        (hello, akamai)
    });
    (port, t)
}

fn route() -> pageon_transport::Route {
    pageon_transport::Route {
        grant: pageon_transport::Grant::Any,
        site: String::new(),
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap_or_else(|e| panic!("{e}"))
}

#[test]
fn a_document_connection_is_chromes() {
    let (port, server) = serve(b"h2");
    let tls = chrome::Tls::new(&profile::CHROME, &cert_der()).unwrap_or_else(|e| panic!("{e}"));
    runtime().block_on(async {
        let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap_or_else(|e| panic!("{e}"));
        let s = tls
            .connect(tcp, "localhost", &route(), &["h2", "http/1.1"])
            .await
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(chrome::alpn(&s).as_deref(), Some("h2"));
        let (mut send, conn) = wreq_proto::conn::http2::Builder::new(Exec)
            .options(profile::chrome_http2())
            .handshake::<_, http_body_util::Empty<Bytes>>(s)
            .await
            .unwrap_or_else(|e| panic!("{e}"));
        tokio::spawn(conn);
        let req = http::Request::get(format!("https://localhost:{port}/"))
            .body(http_body_util::Empty::new())
            .unwrap_or_else(|e| panic!("{e}"));
        // The server closes after the first HEADERS.
        let _ = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            send.try_send_request(req),
        )
        .await;
    });
    let (hello, akamai) = server.join().unwrap_or_else(|_| panic!("server failed"));
    assert_eq!(capture::ja4(&hello).as_deref(), Some(JA4));
    assert_eq!(akamai.as_deref(), Some(AKAMAI));
    // Beyond JA4: every value of the captured hello (orders, groups, key shares, ALPS and
    // trust-anchor contents), GREASE and per-connection randoms left out.
    let capture: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/chrome-159.json")).unwrap_or_default();
    let want = &capture["connections"][0]["hello"];
    let got = capture::hello(&hello).unwrap_or_else(|| panic!("no hello"));
    for (k, v) in got.profile() {
        assert_eq!(want[&k].as_str(), Some(v.as_str()), "{k}");
    }
}

#[test]
fn a_websocket_connection_is_chromes() {
    let (port, server) = serve(b"http/1.1");
    let tls = chrome::Tls::new(&profile::CHROME, &cert_der()).unwrap_or_else(|e| panic!("{e}"));
    runtime().block_on(async {
        let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap_or_else(|e| panic!("{e}"));
        let s = tls
            .connect(tcp, "localhost", &route(), &["http/1.1"])
            .await
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(chrome::alpn(&s).as_deref(), Some("http/1.1"));
    });
    let (hello, _) = server.join().unwrap_or_else(|_| panic!("server failed"));
    let h = capture::hello(&hello).unwrap_or_else(|| panic!("bad hello"));
    assert!(!h.extensions.contains(&0x44cd), "no ALPS on a WebSocket");
    assert_eq!(capture::ja4(&hello).as_deref(), Some(WS_JA4));
}
