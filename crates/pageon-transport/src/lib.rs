//! pageon's network transport: vetted dialing, TLS, HTTP/1.1 and HTTP/2 connections, pooling
//! and socket counters, as pageon's agent or as an exact Chrome (feature `chrome`).
//!
//! It knows nothing of Fetch, cookies, policy or pages: `pageon-env` decides what may be sent
//! and with which headers. The transport decides how: which addresses may be dialed (every
//! address is vetted at dial time, whatever its source), which connection may be reused (only
//! under an identical [`Route`] and origin), and how many bytes crossed the socket.

#![allow(clippy::disallowed_types)] // the transport itself; engine code goes through pageon_env::Env

mod body;
pub mod capture;
#[cfg(feature = "chrome")]
pub mod chrome;
mod dial;
mod dns;
mod pool;
pub mod profile;
mod proxy;
mod tls;
mod ws;

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

pub use body::Body;
pub use dns::{is_public, private_host};
pub use proxy::Proxy;
pub use tokio_tungstenite::tungstenite;
pub use ws::WebSocket;

/// Spawns HTTP/2 connection tasks on the current tokio runtime.
#[derive(Clone, Copy, Debug, Default)]
pub struct Exec;

impl<F> wreq_proto::rt::Executor<F> for Exec
where
    F: Future<Output = ()> + Send + 'static,
{
    fn execute(&self, fut: F) {
        tokio::spawn(fut);
    }
}

/// Why an exchange failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// Refused before connecting (the address policy).
    Blocked(String),
    /// TLS failed (certificate, protocol).
    Tls(String),
    /// Anything else on the network.
    Network(String),
    /// A decoded body passed its cap.
    TooLarge(u64),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Blocked(m) | Self::Tls(m) | Self::Network(m) => f.write_str(m),
            Self::TooLarge(n) => write!(f, "the response is larger than {n} bytes"),
        }
    }
}

impl std::error::Error for Error {}

pub(crate) fn net(e: impl std::fmt::Display) -> Error {
    Error::Network(e.to_string())
}

/// Which addresses a request may reach.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Grant {
    /// Public addresses only: names resolving elsewhere are refused (no rebinding).
    Public,
    /// Any address.
    Any,
    /// Loopback only, directly (no proxy, no DNS: `localhost` is the loopback addresses).
    Loopback,
}

/// The partition a connection belongs to. Connections, TLS sessions and DNS answers are
/// reused only under an identical route and origin.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Route {
    /// Address policy.
    pub grant: Grant,
    /// Top-level site (`https://example.com`), empty for an operator request.
    pub site: String,
}

/// Who the transport presents itself as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Identity {
    /// pageon's agent profile: rustls, plain HTTP/2 settings.
    Agent,
    /// The pinned Chrome: BoringSSL and Chrome's HTTP/2 (feature `chrome`).
    #[cfg(feature = "chrome")]
    Chrome,
}

/// Transport settings.
#[derive(Debug, Clone)]
pub struct Config {
    /// Who to present as.
    pub identity: Identity,
    /// A proxy for public and private grants (never for loopback).
    pub proxy: Option<Proxy>,
    /// Trusted roots (DER) instead of the bundled web PKI roots; empty: those, or the PEM
    /// bundle `SSL_CERT_FILE` names.
    pub roots: Vec<Vec<u8>>,
    /// Largest decoded body.
    pub max_body: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            identity: Identity::Agent,
            proxy: Proxy::from_env(),
            roots: Vec::new(),
            max_body: 64 << 20,
        }
    }
}

/// Bytes that crossed sockets, below TLS.
#[derive(Debug, Default)]
pub struct Counters {
    read: AtomicU64,
    written: AtomicU64,
}

impl Counters {
    pub(crate) fn add(&self, read: u64, written: u64) {
        self.read.fetch_add(read, Ordering::Relaxed);
        self.written.fetch_add(written, Ordering::Relaxed);
    }

    /// Bytes read so far.
    pub fn read(&self) -> u64 {
        self.read.load(Ordering::Relaxed)
    }

    /// Bytes written so far.
    pub fn written(&self) -> u64 {
        self.written.load(Ordering::Relaxed)
    }
}

/// A request as the transport sends it. Header names keep their case on HTTP/1.1 and are
/// lower-cased on HTTP/2; they go out in the given order.
#[derive(Debug, Clone, Default)]
pub struct Request {
    /// Method.
    pub method: String,
    /// Absolute `http`/`https` URL.
    pub url: String,
    /// Headers in wire order.
    pub headers: Vec<(String, String)>,
    /// Body.
    pub body: bytes::Bytes,
}

/// A response head with a decoded body.
pub struct Response {
    /// Status code.
    pub status: u16,
    /// Lower-case names; `content-encoding` and `content-length` removed when decoded.
    pub headers: Vec<(String, String)>,
    /// The body, decoded.
    pub body: Body,
}

/// One session's transport: pools, TLS configuration, DNS cache and counters.
pub struct Transport {
    config: Config,
    tls: tls::Tls,
    pool: pool::Pool,
    dns: dns::Resolver,
    counters: Arc<Counters>,
}

impl Transport {
    /// A transport. Fails only when TLS cannot be configured.
    pub fn new(config: Config) -> Result<Self, Error> {
        Ok(Self {
            tls: tls::Tls::new(config.identity, &config.roots)?,
            pool: pool::Pool::default(),
            dns: dns::Resolver::default(),
            counters: Arc::default(),
            config,
        })
    }

    /// Who it presents as.
    pub fn identity(&self) -> Identity {
        self.config.identity
    }

    /// Socket totals of every connection this transport opened.
    pub fn counters(&self) -> &Arc<Counters> {
        &self.counters
    }

    /// Sends a request on a pooled or new connection. Never retries a request that may have
    /// reached the server; an idempotent request without a body is resent once on a fresh
    /// connection when a pooled one turns out closed before any response byte.
    pub async fn send(&self, req: Request, route: &Route) -> Result<Response, Error> {
        pool::send(self, req, route).await
    }

    /// Opens and pools a connection to the origin of `url` ahead of its first request (a
    /// preconnect hint), unless one is pooled or being opened. A request to that origin
    /// started after this call waits for it rather than opening another, even when the future
    /// has not run yet. Vetting, proxy and partitioning are those of [`Transport::send`].
    pub fn preconnect(
        self: &Arc<Self>,
        url: &str,
        route: &Route,
    ) -> impl Future<Output = Result<(), Error>> + Send + use<> {
        pool::warm(self.clone(), url, route.clone())
    }

    /// Opens a connection that is never pooled, on the current runtime: for realtime streams,
    /// which run on their own runtime. HTTP/2 when the server offers it.
    pub async fn send_unpooled(&self, req: Request, route: &Route) -> Result<Response, Error> {
        pool::send_fresh(self, req, route).await
    }

    /// Opens a WebSocket on a fresh HTTP/1.1 connection.
    pub async fn websocket(
        &self,
        req: Request,
        route: &Route,
        max_message: usize,
    ) -> Result<(u16, Vec<(String, String)>, WebSocket), Error> {
        ws::open_ws(self, req, route, max_message).await
    }
}
