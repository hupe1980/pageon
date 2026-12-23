//! TLS for both identities, and the stream type every connection uses.
//!
//! TLS sessions are resumed only within the [`Route`] that created them, so a third party
//! cannot link two top-level sites through a session ticket.

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use crate::{Error, Identity, Route};

/// Most routes with their own TLS session store.
const MAX_ROUTES: usize = 64;

/// Any byte stream a connection can run over.
pub trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}

/// What TLS runs over: the counted socket, or a tunnel through a proxy (itself possibly TLS).
pub type Inner = Box<dyn Stream>;

/// A connection's byte stream: plain or TLS, always over a counted socket.
pub enum Io {
    /// No TLS (`http:`, or a stream to a proxy).
    Plain(Inner),
    /// rustls (agent).
    Rustls(Box<tokio_rustls::client::TlsStream<Inner>>),
    /// BoringSSL (chrome).
    #[cfg(feature = "chrome")]
    Boring(Box<tokio_boring::SslStream<Inner>>),
}

impl Io {
    /// The negotiated ALPN protocol.
    pub fn alpn(&self) -> Option<Vec<u8>> {
        match self {
            Self::Plain(_) => None,
            Self::Rustls(s) => s.get_ref().1.alpn_protocol().map(<[u8]>::to_vec),
            #[cfg(feature = "chrome")]
            Self::Boring(s) => s.ssl().selected_alpn_protocol().map(<[u8]>::to_vec),
        }
    }
}

macro_rules! each {
    ($self:ident, $s:ident => $e:expr) => {
        match $self.get_mut() {
            Io::Plain($s) => {
                let $s = Pin::new($s);
                $e
            }
            Io::Rustls($s) => {
                let $s = Pin::new($s.as_mut());
                $e
            }
            #[cfg(feature = "chrome")]
            Io::Boring($s) => {
                let $s = Pin::new($s.as_mut());
                $e
            }
        }
    };
}

impl AsyncRead for Io {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        each!(self, s => s.poll_read(cx, buf))
    }
}

impl AsyncWrite for Io {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        each!(self, s => s.poll_write(cx, buf))
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        each!(self, s => s.poll_flush(cx))
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        each!(self, s => s.poll_shutdown(cx))
    }
}

/// TLS configuration for one transport.
pub enum Tls {
    /// rustls, one client configuration (with its own session store) per route.
    Agent {
        base: Arc<rustls::ClientConfig>,
        routes: Mutex<HashMap<Route, Arc<rustls::ClientConfig>>>,
    },
    /// BoringSSL as Chrome.
    #[cfg(feature = "chrome")]
    Chrome(crate::chrome::Tls),
}

fn tls_error(e: impl std::fmt::Display) -> Error {
    Error::Tls(e.to_string())
}

impl Tls {
    pub fn new(identity: Identity, extra_roots: &[Vec<u8>]) -> Result<Self, Error> {
        match identity {
            Identity::Agent => {
                let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
                let builder = rustls::ClientConfig::builder_with_provider(provider.clone())
                    .with_safe_default_protocol_versions()
                    .map_err(tls_error)?;
                let config = if extra_roots.is_empty() {
                    let v = rustls_platform_verifier::Verifier::new(provider).map_err(tls_error)?;
                    builder
                        .dangerous()
                        .with_custom_certificate_verifier(Arc::new(v))
                        .with_no_client_auth()
                } else {
                    // Tests: a local CA instead of the platform's roots.
                    let mut roots = rustls::RootCertStore::empty();
                    for der in extra_roots {
                        roots
                            .add(rustls::pki_types::CertificateDer::from(der.clone()))
                            .map_err(tls_error)?;
                    }
                    builder.with_root_certificates(roots).with_no_client_auth()
                };
                Ok(Self::Agent {
                    base: Arc::new(config),
                    routes: Mutex::default(),
                })
            }
            #[cfg(feature = "chrome")]
            Identity::Chrome => Ok(Self::Chrome(
                crate::chrome::Tls::new(&crate::profile::CHROME, extra_roots)
                    .map_err(Error::Tls)?,
            )),
        }
    }

    fn rustls_for(
        base: &Arc<rustls::ClientConfig>,
        routes: &Mutex<HashMap<Route, Arc<rustls::ClientConfig>>>,
        route: &Route,
        alpn: &[&str],
    ) -> Arc<rustls::ClientConfig> {
        let mut map = routes.lock().unwrap_or_else(|e| e.into_inner());
        if map.len() >= MAX_ROUTES && !map.contains_key(route) {
            map.clear();
        }
        let shared = map
            .entry(route.clone())
            .or_insert_with(|| {
                let mut c = (**base).clone();
                c.resumption = rustls::client::Resumption::in_memory_sessions(32);
                Arc::new(c)
            })
            .clone();
        // ALPN differs per connection kind; the session store stays the route's.
        let mut c = (*shared).clone();
        c.alpn_protocols = alpn.iter().map(|p| p.as_bytes().to_vec()).collect();
        Arc::new(c)
    }

    /// Runs the handshake over a counted socket or a tunnel.
    pub async fn connect(
        &self,
        io: Inner,
        host: &str,
        route: &Route,
        alpn: &[&str],
    ) -> Result<Io, Error> {
        let host = host.trim_start_matches('[').trim_end_matches(']');
        match self {
            Self::Agent { base, routes } => {
                let config = Self::rustls_for(base, routes, route, alpn);
                let name = rustls::pki_types::ServerName::try_from(host.to_string())
                    .map_err(|_| Error::Tls(format!("invalid server name {host}")))?;
                let s = tokio_rustls::TlsConnector::from(config)
                    .connect(name, io)
                    .await
                    .map_err(tls_error)?;
                Ok(Io::Rustls(Box::new(s)))
            }
            #[cfg(feature = "chrome")]
            Self::Chrome(t) => Ok(Io::Boring(Box::new(
                t.connect(io, host, route, alpn).await.map_err(Error::Tls)?,
            ))),
        }
    }
}
