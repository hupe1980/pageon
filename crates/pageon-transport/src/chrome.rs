//! The `chrome` profile's TLS: BoringSSL configured as the pinned Chrome release.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use boring::ex_data::Index;
use boring::ssl::{
    CertificateCompressionAlgorithm, CertificateCompressor, Ssl, SslConnector, SslMethod,
    SslSession, SslSessionCacheMode, SslVerifyMode, SslVersion,
};
use boring::x509::{X509, store::X509StoreBuilder};
use foreign_types::ForeignType as _;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_boring::{SslStream, SslStreamBuilder};

use crate::Route;
use crate::profile::ChromeTls;

/// A resumable session's owner: the route and the server.
type SessionKey = (Route, String);
type Sessions = Arc<Mutex<HashMap<SessionKey, SslSession>>>;

/// Most stored sessions per transport.
const MAX_SESSIONS: usize = 256;

fn key_index() -> Result<Index<Ssl, SessionKey>, String> {
    static IDX: LazyLock<Result<Index<Ssl, SessionKey>, String>> =
        LazyLock::new(|| Ssl::new_ex_index().map_err(|e| e.to_string()));
    IDX.clone()
}

/// Brotli certificate decompression (RFC 8879), as Chrome offers.
struct Brotli;

impl CertificateCompressor for Brotli {
    const ALGORITHM: CertificateCompressionAlgorithm = CertificateCompressionAlgorithm::BROTLI;
    const CAN_COMPRESS: bool = false;
    const CAN_DECOMPRESS: bool = true;

    fn decompress<W: std::io::Write>(&self, input: &[u8], output: &mut W) -> std::io::Result<()> {
        let mut r = brotli::Decompressor::new(input, 4096);
        // A certificate chain is small; refuse a decompression bomb.
        let n = std::io::copy(&mut std::io::Read::take(&mut r, 1 << 20), output)?;
        if n == 1 << 20 {
            return Err(std::io::Error::other("certificate chain too large"));
        }
        Ok(())
    }
}

static ROOTS: LazyLock<Vec<X509>> = LazyLock::new(|| {
    webpki_root_certs::TLS_SERVER_ROOT_CERTS
        .iter()
        .filter_map(|c| X509::from_der(c).ok())
        .collect()
});

/// A BoringSSL connector for one Chrome release.
#[derive(Clone)]
pub struct Tls {
    connector: SslConnector,
    data: &'static ChromeTls,
    sessions: Sessions,
}

impl Tls {
    /// Builds the connector. `roots` (DER), when not empty, replace the web PKI roots.
    pub fn new(data: &'static ChromeTls, roots: &[Vec<u8>]) -> Result<Self, String> {
        let e = |e: boring::error::ErrorStack| e.to_string();
        let mut b = SslConnector::builder(SslMethod::tls()).map_err(e)?;
        let mut store = X509StoreBuilder::new().map_err(e)?;
        if roots.is_empty() {
            for c in ROOTS.iter() {
                store.add_cert(c).map_err(e)?;
            }
        }
        for der in roots {
            store.add_cert(X509::from_der(der).map_err(e)?).map_err(e)?;
        }
        b.set_cert_store(store.build());
        b.set_verify(SslVerifyMode::PEER);
        b.add_certificate_compression_algorithm(Brotli).map_err(e)?;
        b.set_min_proto_version(Some(SslVersion::TLS1_2))
            .map_err(e)?;
        b.set_max_proto_version(Some(SslVersion::TLS1_3))
            .map_err(e)?;
        b.enable_ocsp_stapling();
        b.enable_signed_cert_timestamps();
        b.set_grease_enabled(true);
        b.set_permute_extensions(true);
        b.set_curves_list(data.curves).map_err(e)?;
        b.set_sigalgs_list(data.sigalgs).map_err(e)?;
        b.set_cipher_list(data.ciphers).map_err(e)?;
        // Resume TLS 1.3 sessions as Chrome does, but only within the route that made them.
        let sessions: Sessions = Arc::default();
        let idx = key_index()?;
        b.set_session_cache_mode(SslSessionCacheMode::CLIENT);
        b.set_new_session_callback({
            let sessions = sessions.clone();
            move |ssl, session| {
                if let Some(key) = ssl.ex_data(idx).cloned()
                    && let Ok(mut m) = sessions.lock()
                {
                    if m.len() >= MAX_SESSIONS {
                        m.clear();
                    }
                    m.insert(key, session);
                }
            }
        });
        Ok(Self {
            connector: b.build(),
            data,
            sessions,
        })
    }

    /// Runs the TLS handshake over `io`. `alpn` lists protocols in preference order; ALPS is
    /// offered only when `h2` is (a new WebSocket connection offers `http/1.1` alone, without ALPS).
    pub async fn connect<S: AsyncRead + AsyncWrite + Unpin>(
        &self,
        io: S,
        host: &str,
        route: &Route,
        alpn: &[&str],
    ) -> Result<SslStream<S>, String> {
        let e = |e: boring::error::ErrorStack| e.to_string();
        let mut cfg = self.connector.configure().map_err(e)?;
        cfg.set_enable_ech_grease(true);
        let wire: Vec<u8> = alpn
            .iter()
            .flat_map(|p| std::iter::once(p.len() as u8).chain(p.bytes()))
            .collect();
        cfg.set_alpn_protos(&wire).map_err(e)?;
        let host = host.trim_start_matches('[').trim_end_matches(']');
        let key: SessionKey = (route.clone(), host.to_ascii_lowercase());
        let stored = self.sessions.lock().ok().and_then(|m| m.get(&key).cloned());
        if let Some(session) = stored {
            // SAFETY: every stored session was created by this connector's context.
            #[allow(unsafe_code)]
            unsafe {
                cfg.set_session(&session).map_err(e)?;
            }
        }
        cfg.set_ex_data(key_index()?, key);
        let ssl = cfg.into_ssl(host).map_err(e)?;
        extensions(&ssl, self.data, alpn.contains(&"h2"))?;
        SslStreamBuilder::new(ssl, io)
            .connect()
            .await
            .map_err(|e| e.to_string())
    }
}

/// Chrome's extensions the boring crate has no wrapper for: `trust_anchors` with the
/// release's IDs, and ALPS for `h2` with empty settings.
fn extensions(ssl: &Ssl, data: &ChromeTls, h2: bool) -> Result<(), String> {
    const H2: &[u8] = b"h2";
    // SAFETY: `ssl` is a live `SSL*` owned by the caller for the whole call; the IDs, protocol
    // and (empty) settings buffers outlive the calls, which copy them.
    #[allow(unsafe_code)]
    let ok = unsafe {
        let p = ssl.as_ptr();
        let anchors = boring_sys::SSL_set1_requested_trust_anchors(
            p,
            data.trust_anchors.as_ptr(),
            data.trust_anchors.len(),
        );
        let alps = if h2 {
            boring_sys::SSL_set_alps_use_new_codepoint(p, i32::from(data.alps_new_codepoint));
            boring_sys::SSL_add_application_settings(p, H2.as_ptr(), H2.len(), [].as_ptr(), 0)
        } else {
            1
        };
        anchors == 1 && alps == 1
    };
    if ok {
        Ok(())
    } else {
        Err("Chrome's TLS extensions could not be configured".into())
    }
}

/// The negotiated ALPN protocol.
pub fn alpn<S>(s: &SslStream<S>) -> Option<Arc<str>> {
    s.ssl()
        .selected_alpn_protocol()
        .map(|p| Arc::from(String::from_utf8_lossy(p).as_ref()))
}
