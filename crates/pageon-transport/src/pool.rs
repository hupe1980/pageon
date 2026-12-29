//! Connections: opening (vetted dial, proxy, TLS, HTTP/1.1 or HTTP/2 by ALPN), reuse under an
//! identical route and origin, and the one resend rule.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bytes::Bytes;
use http::{HeaderName, HeaderValue};
use http_body_util::Full;
use wreq_proto::conn::{http1, http2};
use wreq_proto::ext::OnPreserveHeaderCallback;

use crate::body::{Body, coding};
use crate::dial::{self, Counted};
use crate::proxy::{Dest, Scheme};
use crate::tls::Inner;
use crate::tls::Io;
use crate::{Error, Exec, Grant, Identity, Request, Response, Route, Transport, proxy};

/// Most open connections a transport keeps.
pub const MAX_CONNECTIONS: usize = 64;
/// Most idle HTTP/1.1 connections per origin (Chrome's per-host limit).
pub const MAX_PER_ORIGIN: usize = 6;
/// How long an idle connection is kept.
pub const IDLE: Duration = Duration::from_secs(90);

/// Where a request goes.
pub(crate) struct Target {
    pub https: bool,
    pub host: String,
    pub port: u16,
    pub uri: http::Uri,
}

impl Target {
    pub fn parse(url: &str) -> Result<Self, Error> {
        let uri: http::Uri = url
            .parse()
            .map_err(|_| Error::Network(format!("invalid URL {url}")))?;
        let https = match uri.scheme_str() {
            Some("https" | "wss") => true,
            Some("http" | "ws") => false,
            _ => return Err(Error::Network(format!("unsupported URL {url}"))),
        };
        let host = uri
            .host()
            .ok_or_else(|| Error::Network(format!("{url} has no host")))?
            .to_string();
        let port = uri.port_u16().unwrap_or(if https { 443 } else { 80 });
        Ok(Self {
            https,
            host,
            port,
            uri,
        })
    }

    fn authority(&self) -> String {
        let default = if self.https { 443 } else { 80 };
        if self.port == default {
            self.host.clone()
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    fn path(&self) -> String {
        self.uri
            .path_and_query()
            .map_or_else(|| "/".into(), |p| p.as_str().to_string())
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    route: Route,
    https: bool,
    host: String,
    port: u16,
}

#[derive(Clone)]
enum Sender {
    H1(Arc<Mutex<Option<http1::SendRequest<Full<Bytes>>>>>),
    H2(http2::SendRequest<Full<Bytes>>),
}

struct Pooled {
    sender: Sender,
    since: Instant,
    /// Plain `http:` through a proxy: absolute-form requests.
    proxied: Option<Option<String>>,
}

/// Idle and multiplexed connections by route and origin.
#[derive(Default)]
pub struct Pool {
    conns: Mutex<HashMap<Key, Vec<Pooled>>>,
    /// Connections being opened ahead of their first request: closed when it is pooled or
    /// failed.
    warming: Mutex<HashMap<Key, tokio::sync::watch::Receiver<()>>>,
}

impl Pool {
    fn has(&self, key: &Key) -> bool {
        let map = self.conns.lock().unwrap_or_else(|e| e.into_inner());
        map.get(key).is_some_and(|l| !l.is_empty())
    }

    fn warming(&self, key: &Key) -> Option<tokio::sync::watch::Receiver<()>> {
        let map = self.warming.lock().unwrap_or_else(|e| e.into_inner());
        map.get(key).cloned()
    }

    fn take(&self, key: &Key) -> Option<(Sender, Option<Option<String>>)> {
        let mut map = self.conns.lock().unwrap_or_else(|e| e.into_inner());
        let list = map.get_mut(key)?;
        list.retain(|p| {
            p.since.elapsed() < IDLE
                && match &p.sender {
                    Sender::H2(s) => !s.is_closed(),
                    Sender::H1(s) => s.lock().is_ok_and(|s| s.is_some()),
                }
        });
        // HTTP/2: share the connection. HTTP/1.1: take a ready one out.
        if let Some(p) = list
            .iter()
            .find(|p| matches!(&p.sender, Sender::H2(s) if s.is_ready()))
        {
            return Some((p.sender.clone(), p.proxied.clone()));
        }
        let i = list.iter().position(|p| match &p.sender {
            Sender::H1(s) => s
                .lock()
                .is_ok_and(|s| s.as_ref().is_some_and(http1::SendRequest::is_ready)),
            Sender::H2(_) => false,
        })?;
        let p = list.swap_remove(i);
        Some((p.sender, p.proxied))
    }

    // A connection's idle time is real time, as a network deadline is.
    #[allow(clippy::disallowed_methods)]
    fn put(&self, key: Key, sender: Sender, proxied: Option<Option<String>>) {
        let mut map = self.conns.lock().unwrap_or_else(|e| e.into_inner());
        let total: usize = map.values().map(Vec::len).sum();
        if total >= MAX_CONNECTIONS {
            // Close the connection idle longest.
            if let Some((k, i)) = map
                .iter()
                .flat_map(|(k, v)| v.iter().enumerate().map(move |(i, p)| (k, i, p.since)))
                .min_by_key(|(_, _, since)| *since)
                .map(|(k, i, _)| (k.clone(), i))
                && let Some(v) = map.get_mut(&k)
            {
                v.swap_remove(i);
            }
        }
        let list = map.entry(key).or_default();
        if matches!(sender, Sender::H1(_)) && list.len() >= MAX_PER_ORIGIN {
            return;
        }
        if matches!(sender, Sender::H2(_)) && list.iter().any(|p| matches!(p.sender, Sender::H2(_)))
        {
            return;
        }
        list.push(Pooled {
            sender,
            since: Instant::now(),
            proxied,
        });
    }
}

/// Writes HTTP/1.1 headers exactly as given: names in their case, in order.
struct Wire(Vec<(String, HeaderValue)>);

impl OnPreserveHeaderCallback for Wire {
    fn call(&self, _: &mut http::HeaderMap) {}

    fn call_visit(
        &self,
        _: &mut http::HeaderMap,
        dst: &mut dyn FnMut(&dyn AsRef<[u8]>, &HeaderValue),
    ) {
        for (k, v) in &self.0 {
            dst(&k.as_bytes(), v);
        }
    }
}

/// Connection-specific headers HTTP/2 forbids (RFC 9113 §8.2.2).
fn hop_by_hop(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "connection" | "keep-alive" | "proxy-connection" | "transfer-encoding" | "upgrade" | "host"
    )
}

/// The request as it goes on the wire. `absolute`: plain `http:` through a proxy (with its
/// credentials).
pub(crate) fn build(
    req: &Request,
    target: &Target,
    h2: bool,
    absolute: Option<&Option<String>>,
    identity: Identity,
) -> Result<http::Request<Full<Bytes>>, Error> {
    let bad =
        |what: &str| Error::Network(format!("invalid header {what}: the request was not sent"));
    let method = http::Method::from_bytes(req.method.as_bytes())
        .map_err(|_| Error::Network(format!("invalid method {}", req.method)))?;
    let uri: http::Uri = if h2 || absolute.is_some() {
        target.uri.clone()
    } else {
        target.path().parse().map_err(|_| bad("path"))?
    };
    let mut wire: Vec<(String, HeaderValue)> = Vec::with_capacity(req.headers.len() + 3);
    let has = |n: &str| req.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case(n));
    if !h2 {
        if !has("host") {
            wire.push((
                "Host".into(),
                HeaderValue::from_str(&target.authority()).map_err(|_| bad("Host"))?,
            ));
        }
        #[cfg(feature = "chrome")]
        if identity == Identity::Chrome && !has("connection") {
            wire.push(("Connection".into(), HeaderValue::from_static("keep-alive")));
        }
    }
    let _ = identity;
    // The ordered header list replaces hyper's own, so the length is written here, where
    // Chrome writes it. A body-carrying method always declares one, `0` included.
    if !has("content-length")
        && !has("transfer-encoding")
        && (!req.body.is_empty() || matches!(req.method.as_str(), "POST" | "PUT" | "PATCH"))
    {
        wire.push(("Content-Length".into(), HeaderValue::from(req.body.len())));
    }
    for (k, v) in &req.headers {
        if h2 && hop_by_hop(k) {
            continue;
        }
        // HeaderValue refuses CR, LF and NUL, so no header can split the request.
        // Others than ASCII go as they came: UTF-8 (cookies, addresses).
        let value = HeaderValue::from_bytes(v.as_bytes()).map_err(|_| bad(k))?;
        HeaderName::from_bytes(k.as_bytes()).map_err(|_| bad(k))?;
        wire.push((k.clone(), value));
    }
    if let Some(Some(auth)) = absolute {
        wire.push((
            "Proxy-Authorization".into(),
            HeaderValue::from_str(auth).map_err(|_| bad("Proxy-Authorization"))?,
        ));
    }
    let mut out = http::Request::builder()
        .method(method)
        .uri(uri)
        .body(Full::new(req.body.clone()))
        .map_err(|e| Error::Network(e.to_string()))?;
    let headers = out.headers_mut();
    for (k, v) in &wire {
        let name = HeaderName::from_bytes(k.to_ascii_lowercase().as_bytes()).map_err(|_| bad(k))?;
        headers.append(name, v.clone());
    }
    if !h2 {
        wreq_proto::ext::on_preserve_header(&mut out, Wire(wire));
    }
    Ok(out)
}

/// Opens a byte stream to `target`: vetted addresses, a proxy tunnel when one applies, TLS.
/// Returns the stream and, for plain `http:` through a proxy, its credentials.
/// Most destination addresses tried through a `socks5://` proxy.
const MAX_SOCKS_TRIES: usize = 4;

pub(crate) async fn open(
    t: &Transport,
    target: &Target,
    route: &Route,
    alpn: &[&str],
    tunnel_always: bool,
) -> Result<(Io, Option<Option<String>>), Error> {
    let proxy = match route.grant {
        Grant::Loopback => None,
        _ => match &t.config.proxy {
            Some(p) => p.server(target.https, &target.host)?,
            None => None,
        },
    };
    let (host, port, grant) = match proxy {
        // The operator chose the proxy; the proxy resolves the destination.
        Some(s) => (s.host.as_str(), s.port, Grant::Any),
        None => (target.host.as_str(), target.port, route.grant),
    };
    // socks5://: pageon resolves and vets the destination before the proxy hears of it, and
    // tries its addresses in Happy Eyeballs order, each over a fresh proxy connection.
    let socks: Vec<std::net::IpAddr> = match proxy {
        Some(s) if s.scheme == Scheme::Socks5 => {
            let ips = t.dns.resolve(&target.host, route.grant).await?;
            dial::interleave(ips)
                .into_iter()
                .take(MAX_SOCKS_TRIES)
                .collect()
        }
        _ => Vec::new(),
    };
    let ips = t.dns.resolve(host, grant).await?;
    let mut attempt = 0;
    let io = loop {
        let tcp = dial::connect(ips.clone(), port).await?;
        let mut io: Inner = Box::new(Counted::new(tcp, t.counters.clone()));
        let Some(s) = proxy else { break io };
        // An `https://` proxy: TLS to the proxy first; a site's TLS then runs inside it.
        if s.scheme == Scheme::Https {
            io = Box::new(t.tls.connect(io, &s.host, route, &["http/1.1"]).await?);
        }
        match s.scheme {
            Scheme::Http | Scheme::Https => {
                if !target.https && !tunnel_always {
                    return Ok((Io::Plain(io), Some(s.auth.clone())));
                }
                proxy::tunnel(&mut io, s, &target.host, target.port).await?;
            }
            Scheme::Socks5 => {
                if let Err(e) =
                    proxy::socks5(&mut io, s, Dest::Ip(socks[attempt]), target.port).await
                {
                    attempt += 1;
                    if attempt < socks.len() {
                        continue;
                    }
                    return Err(e);
                }
            }
            Scheme::Socks5h => {
                proxy::socks5(&mut io, s, Dest::Name(&target.host), target.port).await?;
            }
        }
        break io;
    };
    if !target.https {
        return Ok((Io::Plain(io), None));
    }
    Ok((t.tls.connect(io, &target.host, route, alpn).await?, None))
}

async fn handshake(t: &Transport, io: Io) -> Result<Sender, Error> {
    let h2 = io.alpn().as_deref() == Some(b"h2");
    if h2 {
        let opts = match t.config.identity {
            Identity::Agent => crate::profile::agent_http2(),
            #[cfg(feature = "chrome")]
            Identity::Chrome => crate::profile::chrome_http2(),
        };
        let (s, conn) = http2::Builder::new(Exec)
            .options(opts)
            .handshake(io)
            .await
            .map_err(crate::net)?;
        tokio::spawn(async move {
            let _ = conn.await;
        });
        Ok(Sender::H2(s))
    } else {
        let (mut s, conn) = http1::Builder::default()
            .handshake(io)
            .await
            .map_err(crate::net)?;
        tokio::spawn(async move {
            let _ = conn.await;
        });
        // Ready once its task has run: until then the pool would not hand it out.
        s.ready().await.map_err(crate::net)?;
        Ok(Sender::H1(Arc::new(Mutex::new(Some(s)))))
    }
}

enum Failed {
    /// Never reached the connection: safe to send elsewhere.
    NotSent(Error),
    /// May have reached the server; the connection closed before a response byte.
    Closed(Error),
    Other(Error),
}

async fn dispatch(
    sender: &Sender,
    req: http::Request<Full<Bytes>>,
) -> Result<http::Response<wreq_proto::body::Incoming>, Failed> {
    let fut = match sender {
        Sender::H2(s) => {
            let mut s = s.clone();
            s.try_send_request(req).await
        }
        Sender::H1(cell) => {
            let taken = cell.lock().ok().and_then(|mut c| c.take());
            let Some(mut s) = taken else {
                return Err(Failed::NotSent(Error::Network("connection busy".into())));
            };
            let r = s.try_send_request(req).await;
            if let Ok(mut c) = cell.lock() {
                *c = Some(s);
            }
            r
        }
    };
    fut.map_err(|mut e| {
        if e.take_message().is_some() {
            return Failed::NotSent(crate::net(e.into_error()));
        }
        let e = e.into_error();
        if e.is_closed() || e.is_incomplete_message() || e.is_canceled() {
            Failed::Closed(crate::net(e))
        } else {
            Failed::Other(crate::net(e))
        }
    })
}

fn respond(
    t: &Transport,
    method: &str,
    resp: http::Response<wreq_proto::body::Incoming>,
) -> Response {
    let status = resp.status().as_u16();
    let (parts, incoming) = resp.into_parts();
    let mut headers: Vec<(String, String)> = parts
        .headers
        .iter()
        .map(|(k, v)| {
            (
                k.as_str().to_string(),
                String::from_utf8_lossy(v.as_bytes()).into_owned(),
            )
        })
        .collect();
    let bodiless = method.eq_ignore_ascii_case("HEAD") || matches!(status, 204 | 304);
    let codings: Vec<&str> = headers
        .iter()
        .filter(|(k, _)| k == "content-encoding")
        .flat_map(|(_, v)| v.split(','))
        .collect();
    let decoder = match codings.as_slice() {
        [one] if !bodiless => coding(one),
        _ => None,
    };
    if decoder.is_some() {
        headers.retain(|(k, _)| k != "content-encoding" && k != "content-length");
    }
    Response {
        status,
        headers,
        body: Body::new(incoming, decoder, t.config.max_body),
    }
}

fn key(target: &Target, route: &Route) -> Key {
    Key {
        route: route.clone(),
        https: target.https,
        host: target.host.to_ascii_lowercase(),
        port: target.port,
    }
}

/// How long a request waits for a connection being opened ahead before it opens its own:
/// past a healthy handshake, before the first retransmission backoff ends.
const WARM_WAIT: std::time::Duration = std::time::Duration::from_secs(1);
/// How long a connection opened ahead may take to open (Go's handshake limit is 10 s).
const WARM_LIMIT: std::time::Duration = std::time::Duration::from_secs(10);

/// Sends on a pooled connection when one is ready, else on a new one it then pools.
pub(crate) async fn send(t: &Transport, req: Request, route: &Route) -> Result<Response, Error> {
    let target = Target::parse(&req.url)?;
    let key = key(&target, route);
    let resend = matches!(req.method.as_str(), "GET" | "HEAD" | "OPTIONS") && req.body.is_empty();
    // A connection to this origin is being opened ahead: wait for it instead of opening a
    // second one.
    // Not for long: one whose handshake stalls (a lost packet, a dead path) must not hold
    // every request to its origin. Past `WARM_WAIT` the request opens its own.
    if !t.pool.has(&key)
        && let Some(mut opened) = t.pool.warming(&key)
    {
        let _ = tokio::time::timeout(WARM_WAIT, opened.changed()).await;
    }
    if let Some((sender, proxied)) = t.pool.take(&key) {
        let h2 = matches!(sender, Sender::H2(_));
        let wire = build(&req, &target, h2, proxied.as_ref(), t.config.identity)?;
        match dispatch(&sender, wire).await {
            Ok(resp) => {
                if !h2 {
                    t.pool.put(key, sender, proxied);
                }
                return Ok(respond(t, &req.method, resp));
            }
            Err(Failed::NotSent(_)) => {}
            Err(Failed::Closed(_)) if resend => {}
            Err(Failed::Closed(e) | Failed::Other(e)) => return Err(e),
        }
    }
    fresh(t, req, route, &target, Some(key)).await
}

/// Opens a connection to `url`'s origin and pools it, unless one is pooled or being opened
/// already. Nothing is sent on it. Requests know of it once this returns.
pub(crate) fn warm(
    t: Arc<Transport>,
    url: &str,
    route: Route,
) -> impl Future<Output = Result<(), Error>> + Send + use<> {
    let begun = Target::parse(url).map(|target| {
        let warming = Warming::begin(&t, key(&target, &route));
        (target, warming)
    });
    async move {
        let (target, warming) = begun?;
        let Some(warming) = warming else {
            return Ok(());
        };
        // Nothing waits for the result, so nothing else would end a handshake that never does.
        let opening = async {
            let (io, proxied) = open(&t, &target, &route, &["h2", "http/1.1"], false).await?;
            Ok::<_, Error>((handshake(&t, io).await?, proxied))
        };
        let (sender, proxied) = tokio::time::timeout(WARM_LIMIT, opening)
            .await
            .map_err(|_| Error::Network("preconnect timed out".into()))??;
        t.pool.put(warming.key.clone(), sender, proxied);
        Ok(())
    }
}

/// A connection being opened ahead. However the opening ends (done, failed or dropped), waiting
/// requests then go on.
struct Warming {
    transport: Arc<Transport>,
    key: Key,
    // Dropped after the entry is removed: that wakes the waiting requests.
    _done: tokio::sync::watch::Sender<()>,
}

impl Warming {
    /// `None` when a connection is pooled or being opened already.
    fn begin(t: &Arc<Transport>, key: Key) -> Option<Self> {
        let mut w = t.pool.warming.lock().unwrap_or_else(|e| e.into_inner());
        if w.contains_key(&key) || t.pool.has(&key) {
            return None;
        }
        let (done, opened) = tokio::sync::watch::channel(());
        w.insert(key.clone(), opened);
        Some(Self {
            transport: t.clone(),
            key,
            _done: done,
        })
    }
}

impl Drop for Warming {
    fn drop(&mut self) {
        let warming = &self.transport.pool.warming;
        let mut w = warming.lock().unwrap_or_else(|e| e.into_inner());
        w.remove(&self.key);
    }
}

/// Sends on a new connection, never pooled (realtime streams on their own runtime).
pub(crate) async fn send_fresh(
    t: &Transport,
    req: Request,
    route: &Route,
) -> Result<Response, Error> {
    let target = Target::parse(&req.url)?;
    fresh(t, req, route, &target, None).await
}

async fn fresh(
    t: &Transport,
    req: Request,
    route: &Route,
    target: &Target,
    pool: Option<Key>,
) -> Result<Response, Error> {
    let (io, proxied) = open(t, target, route, &["h2", "http/1.1"], false).await?;
    let sender = handshake(t, io).await?;
    let h2 = matches!(sender, Sender::H2(_));
    let wire = build(&req, target, h2, proxied.as_ref(), t.config.identity)?;
    if h2 && let Some(k) = &pool {
        t.pool.put(k.clone(), sender.clone(), proxied.clone());
    }
    match dispatch(&sender, wire).await {
        Ok(resp) => {
            if !h2 && let Some(k) = pool {
                t.pool.put(k, sender, proxied);
            }
            Ok(respond(t, &req.method, resp))
        }
        Err(Failed::NotSent(e) | Failed::Closed(e) | Failed::Other(e)) => Err(e),
    }
}
