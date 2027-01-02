//! The live environment: real network, clock and randomness. The only module allowed to read
//! them (see `clippy.toml`).
#![allow(clippy::disallowed_methods, clippy::disallowed_types)]

use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use pageon_transport::{Config, Grant, Route, Transport};

use crate::cache::{Cache, Key, Lookup};
use crate::{CacheUse, Env, Identity, Limits, NetError, Platform, Profile, Request, Response};

/// How long a request the page is read without may take to start answering: a frame's
/// document, which holds the view of the page around it while it loads, and a request a
/// readable page waits for ([`Env::hurry`]). Others have [`Limits::idle`].
const SILENT: Duration = Duration::from_secs(5);

/// Real network, real clock, real randomness.
///
/// Every connection goes through one [`Transport`]: addresses are vetted when they are
/// dialed, so a public name that resolves to `10.0.0.5` (or rebinds to it) is refused before
/// connecting, unless the request allows the private network ([`Request::allow_private`]).
/// Connections are reused only within one grant and top-level site.
///
/// With [`Live::with_identity`], every request it sends is signed with Web Bot Auth.
/// With [`Live::chrome`] (feature `chrome`), it connects as the pinned Chrome.
pub struct Live {
    // Built on first use: offline reads must not depend on the host's TLS configuration.
    transport: std::cell::OnceCell<Result<Arc<Transport>, NetError>>,
    proxy: Option<pageon_transport::Proxy>,
    roots: Vec<Vec<u8>>,
    runtime: tokio::runtime::Runtime,
    limits: Limits,
    identity: Option<Identity>,
    /// The Chrome platform presented, in the Chrome profile.
    chrome: Option<Platform>,
    crawler: bool,
    /// Realtime connections (WebSocket, event streams), one thread each.
    streams: std::cell::RefCell<crate::realtime::Streams>,
    /// The HTTP cache kept in the state directory, if there is one.
    disk: Option<std::cell::RefCell<Disk>>,
    /// Begun exchanges not yet collected, by ticket.
    inflight: std::cell::RefCell<std::collections::HashMap<u64, Sent>>,
    /// Where begun exchanges report: `(ticket, answer and the bytes it charged)`.
    arrived: (Sender<Arrived>, Receiver<Arrived>),
}

type Arrived = (u64, Result<(Response, usize), NetError>);

/// A begun exchange: what was asked, and how to hurry it.
struct Sent {
    req: Request,
    send: Outgoing,
    hurry: Arc<tokio::sync::Notify>,
}

/// The HTTP cache of a state directory.
struct Disk {
    cache: Cache,
    path: std::path::PathBuf,
    tag: &'static str,
    dirty: bool,
}

impl Disk {
    fn save(&mut self) -> std::io::Result<()> {
        if self.dirty {
            self.cache.save(&self.path, self.tag)?;
            self.dirty = false;
        }
        Ok(())
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        let _ = self.save_state();
    }
}

/// The transport's error as the environment reports it.
pub(crate) fn net_error(e: pageon_transport::Error) -> NetError {
    match e {
        pageon_transport::Error::Blocked(m) => NetError::Blocked(m),
        pageon_transport::Error::Tls(m) => NetError::Tls(m),
        pageon_transport::Error::Network(m) => NetError::Network(m),
        pageon_transport::Error::TooLarge(n) => NetError::TooLarge(n),
    }
}

/// The partition a request's connection belongs to: its address grant and top-level site.
pub(crate) fn route(req: &Request) -> Route {
    Route {
        grant: if req.loopback_only {
            Grant::Loopback
        } else if req.allow_private {
            Grant::Any
        } else {
            Grant::Public
        },
        site: req.source.site.clone(),
    }
}

impl Live {
    /// A live environment with the given limits. Proxies come from `HTTP_PROXY`,
    /// `HTTPS_PROXY`, `ALL_PROXY` and `NO_PROXY`, or [`Live::with_proxy`].
    pub fn new(limits: Limits) -> Self {
        // One worker drives connections between exchanges: preconnects progress while the
        // page parses or runs scripts, and idle HTTP/2 connections answer PINGs.
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("pageon-net")
            .enable_all()
            .build()
            .unwrap_or_else(|e| panic!("runtime: {e}"));
        Self {
            transport: Default::default(),
            proxy: pageon_transport::Proxy::from_env(),
            roots: Vec::new(),
            runtime,
            limits,
            identity: None,
            chrome: None,
            crawler: false,
            streams: std::cell::RefCell::default(),
            disk: None,
            inflight: std::cell::RefCell::default(),
            arrived: std::sync::mpsc::channel(),
        }
    }

    /// Keeps the HTTP cache in `dir` across runs, one file per profile, so a revisit reuses
    /// fresh responses and validates stale ones instead of downloading them again. The
    /// directory and its files are the owner's only; an existing directory others can write to
    /// is refused. A damaged cache file is replaced. The cache is saved when this environment is
    /// dropped, or by [`Live::save_state`].
    ///
    /// Call it after [`Live::chrome`]: the profile chooses the file.
    pub fn with_state_dir(mut self, dir: &std::path::Path) -> std::io::Result<Self> {
        state_dir(dir)?;
        let tag = if self.chrome.is_some() {
            "chrome"
        } else {
            "agent"
        };
        let path = dir.join(format!("http-cache-{tag}"));
        let (cache, discarded) = Cache::load(&path, tag);
        if let Some(why) = discarded {
            // Replaced at the next save; the run starts with an empty cache.
            eprintln!("warning: ignoring the HTTP cache {}: {why}", path.display());
        }
        self.disk = Some(std::cell::RefCell::new(Disk {
            cache,
            path,
            tag,
            dirty: false,
        }));
        Ok(self)
    }

    /// Writes the HTTP cache to the state directory now, if it changed.
    pub fn save_state(&self) -> std::io::Result<()> {
        self.disk.as_ref().map_or(Ok(()), |d| d.borrow_mut().save())
    }

    /// A live environment that connects as the pinned Chrome of
    /// [`Profile::Chrome`]: its TLS ClientHello and HTTP/2 settings. Needs
    /// the `chrome` feature; without it this says how to get it.
    pub fn chrome(limits: Limits, platform: Platform) -> Result<Self, String> {
        #[cfg(feature = "chrome")]
        {
            let mut live = Self::new(limits);
            live.chrome = Some(platform);
            Ok(live)
        }
        #[cfg(not(feature = "chrome"))]
        {
            let _ = (limits, platform);
            Err("this build has no Chrome profile\n  install one with \
                 `cargo install pageon --features chrome` (building it needs cmake and clang)"
                .into())
        }
    }

    /// A live environment that identifies as pageon's crawler ([`Profile::Crawler`]): the
    /// agent's transport and cache with the crawler's user agent.
    pub fn crawler(limits: Limits) -> Self {
        let mut live = Self::new(limits);
        live.crawler = true;
        live
    }

    /// Trusts only these root certificates (DER) instead of the bundled ones: a local TLS server
    /// with a test certificate.
    #[doc(hidden)]
    pub fn trusting_only(mut self, roots: Vec<Vec<u8>>) -> Self {
        self.roots = roots;
        self.transport.take();
        self
    }

    /// Signs every request with this identity (Web Bot Auth). The key stays in this process.
    pub fn with_identity(mut self, identity: Identity) -> Self {
        self.identity = Some(identity);
        self
    }

    /// The identity requests are signed with.
    pub fn identity(&self) -> Option<&Identity> {
        self.identity.as_ref()
    }

    /// The Web Bot Auth headers for a request to `url`, if this environment signs.
    fn signature(&self, url: &str) -> Option<[(String, String); 3]> {
        let id = self.identity.as_ref()?;
        let u = url::Url::parse(url).ok()?;
        // Over plain http an on-path attacker could lift the signature and replay it over https
        // while it is valid; only https requests carry one.
        if u.scheme() != "https" {
            return None;
        }
        let host = u.host_str()?;
        let authority = match u.port() {
            Some(p) => format!("{host}:{p}"),
            None => host.to_string(),
        };
        let mut nonce = [0u8; 32];
        aws_lc_rs::rand::fill(&mut nonce).ok()?;
        let created = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or(Duration::ZERO)
            .as_secs();
        Some(id.sign(&authority, created, &nonce))
    }

    /// Sends every request through this proxy, WebSockets and event streams included:
    /// `http://`, `https://` (TLS to the proxy), `socks5://` or `socks5h://`, credentials in
    /// the URL. With `socks5://` pageon resolves and vets every destination itself; with the
    /// others DNS happens at the proxy, and pageon refuses only private hosts written in URLs.
    /// Loopback grants never use it.
    pub fn with_proxy(mut self, url: &str) -> Result<Self, NetError> {
        self.proxy = Some(pageon_transport::Proxy::all(url).map_err(net_error)?);
        self.transport.take();
        Ok(self)
    }

    /// The session's transport, built on first use.
    pub(crate) fn transport(&self) -> Result<&Arc<Transport>, NetError> {
        self.transport
            .get_or_init(|| {
                Transport::new(Config {
                    identity: match self.chrome {
                        #[cfg(feature = "chrome")]
                        Some(_) => pageon_transport::Identity::Chrome,
                        _ => pageon_transport::Identity::Agent,
                    },
                    proxy: self.proxy.clone(),
                    roots: self.roots.clone(),
                    max_body: self.limits.max_bytes,
                })
                .map(Arc::new)
                .map_err(|e| NetError::Network(format!("could not set up TLS: {e}")))
            })
            .as_ref()
            .map_err(Clone::clone)
            .inspect(|t| {
                if let Some(budget) = crate::PayloadBudget::current() {
                    budget.count_sockets(t.counters());
                }
            })
    }

    /// A request as the transport sends it: the page's headers, then the signature, then a
    /// `User-Agent` and `Accept-Encoding` of the profile when the page set none. The chrome
    /// profile puts them in Chrome's order for the request's kind.
    pub(crate) fn wire(
        &self,
        req: &Request,
        realtime: Option<&crate::StreamKind>,
    ) -> pageon_transport::Request {
        let mut headers = req.headers.clone();
        let signed = req.url.replacen("wss://", "https://", 1);
        if self.identity.is_some() {
            // Only the operator's key speaks for this browser, never a page.
            headers.retain(|(k, _)| !crate::identity::is_signature(k));
        }
        headers.extend(self.signature(&signed).into_iter().flatten());
        let has =
            |h: &[(String, String)], n: &str| h.iter().any(|(k, _)| k.eq_ignore_ascii_case(n));
        if !has(&headers, "user-agent") {
            headers.push(("user-agent".into(), self.profile().user_agent()));
        }
        if !has(&headers, "accept-encoding") {
            headers.push((
                "accept-encoding".into(),
                crate::chrome::ACCEPT_ENCODING.into(),
            ));
        }
        if matches!(realtime, Some(crate::StreamKind::WebSocket))
            && self.chrome.is_some()
            && !has(&headers, "sec-websocket-key")
        {
            use base64::Engine as _;
            let mut nonce = [0u8; 16];
            if aws_lc_rs::rand::fill(&mut nonce).is_ok() {
                headers.push((
                    "sec-websocket-key".into(),
                    base64::engine::general_purpose::STANDARD.encode(nonce),
                ));
            }
        }
        if self.chrome.is_some() {
            use crate::chrome::Kind;
            let kind = match realtime {
                Some(crate::StreamKind::WebSocket) => {
                    for (k, v) in [
                        ("connection", "Upgrade"),
                        ("upgrade", "websocket"),
                        ("sec-websocket-version", "13"),
                    ] {
                        if !has(&headers, k) {
                            headers.push((k.into(), v.into()));
                        }
                    }
                    Kind::WebSocket
                }
                Some(crate::StreamKind::EventSource) => Kind::EventSource,
                None => Kind::Fetch(&req.source.destination),
            };
            crate::chrome::order(kind, &mut headers);
        }
        pageon_transport::Request {
            method: req.method.clone(),
            url: req.url.clone(),
            headers,
            body: req.body.clone().into(),
        }
    }
}

impl Default for Live {
    fn default() -> Self {
        Self::new(Limits::default())
    }
}

impl Live {
    /// Runs the exchanges side by side (`None`: nothing to send), stopped together when the
    /// session stops.
    fn exchange_all<F: Future<Output = Result<Response, NetError>>>(
        &self,
        exchanges: impl Iterator<Item = Option<F>>,
    ) -> Vec<Result<Response, NetError>> {
        let futs: Vec<_> = exchanges
            .map(|f| async move {
                match f {
                    Some(f) => f.await,
                    None => Err(NetError::Blocked("not sent".into())),
                }
            })
            .collect();
        let n = futs.len();
        self.runtime.block_on(async {
            let all = futures_util::future::join_all(futs);
            match crate::PayloadBudget::current() {
                Some(budget) if budget.stopped() => (0..n)
                    .map(|_| Err(NetError::Blocked("session stopped".into())))
                    .collect(),
                Some(budget) => {
                    use futures_util::future::{Either, select};
                    match select(std::pin::pin!(budget.wait_for_stop()), std::pin::pin!(all)).await
                    {
                        Either::Left(_) => (0..n)
                            .map(|_| Err(NetError::Network("HTTP exchange interrupted".into())))
                            .collect(),
                        Either::Right((r, _)) => r,
                    }
                }
                None => all.await,
            }
        })
    }

    fn exchange(
        &self,
        timeout: Duration,
        request: impl Future<Output = Result<Response, NetError>>,
    ) -> Result<Response, NetError> {
        self.runtime.block_on(async {
            let exchange = async {
                tokio::time::timeout(timeout, request)
                    .await
                    .unwrap_or(Err(NetError::Timeout(timeout)))
            };
            let result = if let Some(budget) = crate::PayloadBudget::current() {
                use futures_util::future::{Either, select};
                if budget.stopped() {
                    return Err(NetError::Blocked("session stopped".into()));
                }
                match select(
                    std::pin::pin!(budget.wait_for_stop()),
                    std::pin::pin!(exchange),
                )
                .await
                {
                    // Once polled, the request may already have reached the server.
                    Either::Left(_) => Err(NetError::Network("HTTP exchange interrupted".into())),
                    Either::Right((response, _)) => response,
                }
            } else {
                exchange.await
            };
            // A dropped body wakes the connection driver. Give it a turn to
            // close the socket before this current-thread runtime goes idle.
            if result.is_err() {
                tokio::task::yield_now().await;
            }
            result
        })
    }
}

/// What a request needs from the network after the local checks and the cache.
pub(crate) struct Outgoing {
    wire: pageon_transport::Request,
    route: Route,
    key: Option<Key>,
    validating: bool,
    limits: Limits,
    /// The longest wait for the response head.
    head: Duration,
}

#[allow(clippy::large_enum_variant)] // short-lived: built and taken apart per request
enum Begun {
    /// Answered without the network (a file, a fresh cache entry).
    Done(Response),
    Send(Outgoing),
}

/// One exchange on the transport, the body read within the limits.
async fn exchange(transport: Arc<Transport>, send: &Outgoing) -> Result<Response, NetError> {
    exchange_with(
        transport,
        send.wire.clone(),
        &send.route,
        send.limits,
        send.head,
        None,
        None,
    )
    .await
    .map(|(r, _)| r)
}

/// One exchange; each chunk is charged to `budget`, or to the calling broker call's budget
/// when `None`. Also returns the bytes charged.
async fn exchange_with(
    transport: Arc<Transport>,
    wire: pageon_transport::Request,
    route: &Route,
    limits: Limits,
    head: Duration,
    hurry: Option<&tokio::sync::Notify>,
    budget: Option<&crate::PayloadBudget>,
) -> Result<(Response, usize), NetError> {
    use futures_util::future::{Either, select};
    // No progress for `limits.idle` (connecting, the server thinking, a stalled body) fails the
    // exchange; one that keeps sending may take the whole `limits.timeout`. A navigation
    // waits for its response head as long as the exchange may take (`head`): a server that
    // renders a page for 16 s is slow, not stalled, as in Chromium.
    let idle = limits.timeout.min(limits.idle);
    let stalled = || NetError::Timeout(idle);
    let silent = async {
        let until = tokio::time::Instant::now() + head.min(SILENT);
        match hurry {
            Some(h) => h.notified().await,
            None => std::future::pending().await,
        }
        tokio::time::sleep_until(until).await;
    };
    let answer = std::pin::pin!(tokio::time::timeout(head, transport.send(wire, route)));
    let mut resp = match select(answer, std::pin::pin!(silent)).await {
        Either::Left((r, _)) => r.map_err(|_| NetError::Timeout(head))?.map_err(net_error)?,
        Either::Right(_) => return Err(NetError::Timeout(head.min(SILENT))),
    };
    let mut body = Vec::new();
    while let Some(chunk) = tokio::time::timeout(idle, resp.body.chunk())
        .await
        .map_err(|_| stalled())?
    {
        let chunk = chunk.map_err(net_error)?;
        match budget {
            Some(b) if !b.reserve(chunk.len()) => return Err(b.refusal()),
            Some(_) => {}
            None => crate::deadline::admit_chunk(chunk.len())?,
        }
        if (body.len() + chunk.len()) as u64 > limits.max_bytes {
            return Err(NetError::TooLarge(limits.max_bytes));
        }
        body.extend_from_slice(&chunk);
    }
    let paid = body.len();
    Ok((
        Response {
            status: resp.status,
            headers: resp.headers,
            body,
            cache: CacheUse::Network,
        },
        paid,
    ))
}

impl Live {
    /// The local checks and the cache: an answer, or what to send.
    fn begin(&self, req: &Request) -> Result<Begun, NetError> {
        self.prepare(req, true)
    }

    /// [`Live::begin`]; `clamp`: bounded by the current broker call (a synchronous
    /// exchange), not for a begun one, which may outlive it.
    fn prepare(&self, req: &Request, clamp: bool) -> Result<Begun, NetError> {
        if req.loopback_only && !crate::Loopback::Any.allows_request(&req.url) {
            return Err(NetError::Blocked(
                "loopback access requires a direct local destination".into(),
            ));
        }
        if let Some(path) = req.url.strip_prefix("file://") {
            // The query and the fragment are the page's; only the path names the file.
            let path = path.split(['?', '#']).next().unwrap_or_default();
            return read_file(path, self.limits).map(Begun::Done);
        }
        if !req.allow_private
            && !req.loopback_only
            && let Some(host) = crate::private_host_of(&req.url)
        {
            return Err(NetError::Blocked(format!(
                "{host} is on the private network"
            )));
        }
        let mut limits = self.limits;
        if let Some(left) = crate::command_remaining().filter(|_| clamp) {
            if left.is_zero() {
                return Err(NetError::Timeout(left));
            }
            limits.timeout = limits.timeout.min(left);
        }
        // The state directory's cache: `GET`s of a page (they name its top-level site)
        // without credentials of their own.
        let key = self
            .disk
            .as_ref()
            .filter(|_| {
                req.method == "GET"
                    && !req.source.site.is_empty()
                    && !req
                        .headers
                        .iter()
                        .any(|(k, _)| k.eq_ignore_ascii_case("authorization"))
            })
            .map(|_| Key {
                site: req.source.site.clone(),
                frame: req.source.frame_site.clone(),
                cross_site_nav: req.source.cross_site_nav,
                url: req.url.clone(),
            });
        let now = self.now_ms()?;
        let mut conditional = Vec::new();
        if let (Some(k), Some(disk)) = (&key, &self.disk) {
            match disk.borrow_mut().cache.lookup(k, &req.headers, now) {
                Lookup::Fresh(e) => {
                    return Ok(Begun::Done(Response {
                        status: e.status,
                        headers: e.headers,
                        body: e.body,
                        cache: CacheUse::Fresh,
                    }));
                }
                Lookup::Validate(c) => conditional = c,
                Lookup::Miss => {}
            }
        }
        let mut wire = self.wire(req, None);
        let validating = !conditional.is_empty();
        wire.headers.extend(conditional);
        Ok(Begun::Send(Outgoing {
            wire,
            route: route(req),
            key,
            validating,
            limits,
            head: match req.source.destination.as_str() {
                "document" => limits.timeout,
                "frame" => limits.timeout.min(limits.idle).min(SILENT),
                _ => limits.timeout.min(limits.idle),
            },
        }))
    }

    /// Stores what the network answered, as the cache rules say.
    fn finish(&self, req: &Request, send: Outgoing, r: Response) -> Result<Response, NetError> {
        let (key, validating) = (send.key, send.validating);
        if let Some(disk) = &self.disk
            && !matches!(req.method.as_str(), "GET" | "HEAD" | "OPTIONS" | "TRACE")
            && r.status < 400
        {
            // An unsafe method that succeeded makes stored responses for its URL stale.
            let mut disk = disk.borrow_mut();
            disk.cache.invalidate(&req.url);
            disk.dirty = true;
        }
        let (Some(k), Some(disk)) = (key, &self.disk) else {
            return Ok(r);
        };
        let mut disk = disk.borrow_mut();
        let now = self.now_ms()?;
        disk.dirty = true;
        if validating && r.status == 304 {
            if let Some(e) = disk.cache.refresh(&k, &req.headers, &r.headers, now) {
                return Ok(Response {
                    status: e.status,
                    headers: e.headers,
                    body: e.body,
                    cache: CacheUse::Revalidated,
                });
            }
        } else if r.status != 304 && r.status != 206 {
            disk.cache
                .store(k, &req.headers, r.status, &r.headers, &r.body, now);
        }
        Ok(r)
    }
}

impl Env for Live {
    fn fetch(&self, req: &Request) -> Result<Response, NetError> {
        match self.begin(req)? {
            Begun::Done(r) => Ok(r),
            Begun::Send(send) => {
                let transport = self.transport()?.clone();
                let timeout = send.limits.timeout;
                let r = self.exchange(timeout, exchange(transport, &send))?;
                self.finish(req, send, r)
            }
        }
    }

    /// The requests side by side on the session's transport, as a browser loads a page's
    /// subresources: each is vetted, cached and bounded as [`Env::fetch`] would.
    fn fetch_all(&self, reqs: &[Request]) -> Vec<Result<Response, NetError>> {
        let begun: Vec<Result<Begun, NetError>> = reqs.iter().map(|r| self.begin(r)).collect();
        if !begun.iter().any(|b| matches!(b, Ok(Begun::Send(_)))) {
            return begun
                .into_iter()
                .map(|b| {
                    b.map(|b| match b {
                        Begun::Done(r) => r,
                        Begun::Send(_) => unreachable!(),
                    })
                })
                .collect();
        }
        let transport = match self.transport() {
            Ok(t) => t.clone(),
            Err(e) => return reqs.iter().map(|_| Err(e.clone())).collect(),
        };
        let sends: Vec<Option<&Outgoing>> = begun
            .iter()
            .map(|b| match b {
                Ok(Begun::Send(s)) => Some(s),
                _ => None,
            })
            .collect();
        let replies = self.exchange_all(sends.iter().map(|s| {
            s.map(|s| {
                let timeout = s.limits.timeout;
                let fut = exchange(transport.clone(), s);
                async move {
                    tokio::time::timeout(timeout, fut)
                        .await
                        .unwrap_or(Err(NetError::Timeout(timeout)))
                }
            })
        }));
        begun
            .into_iter()
            .zip(replies)
            .zip(reqs)
            .map(|((b, reply), req)| match b? {
                Begun::Done(r) => Ok(r),
                Begun::Send(send) => self.finish(req, send, reply?),
            })
            .collect()
    }

    /// Sends a request in the background on the session's transport, vetted and cached as
    /// [`Env::fetch`] would.
    fn begin(&self, req: &Request, _now_ms: u64) -> Option<crate::Begun> {
        use futures_util::future::{Either, select};
        let send = match self.prepare(req, false) {
            Err(e) => return Some(crate::Begun::Done(Err(e))),
            Ok(Begun::Done(r)) => return Some(crate::Begun::Done(Ok(r))),
            Ok(Begun::Send(send)) => send,
        };
        let transport = match self.transport() {
            Ok(t) => t.clone(),
            Err(e) => return Some(crate::Begun::Done(Err(e.clone()))),
        };
        let budget = crate::PayloadBudget::current();
        if budget.as_ref().is_some_and(crate::PayloadBudget::stopped) {
            return Some(crate::Begun::Done(Err(NetError::Blocked(
                "session stopped".into(),
            ))));
        }
        let ticket = crate::next_ticket();
        let (wire, route, limits, head) = (
            send.wire.clone(),
            send.route.clone(),
            send.limits,
            send.head,
        );
        let tx = self.arrived.0.clone();
        let hurry = Arc::new(tokio::sync::Notify::new());
        let hurried = hurry.clone();
        self.runtime.spawn(async move {
            let work = async {
                tokio::time::timeout(
                    limits.timeout,
                    exchange_with(
                        transport,
                        wire,
                        &route,
                        limits,
                        head,
                        Some(&hurried),
                        budget.as_ref(),
                    ),
                )
                .await
                .unwrap_or(Err(NetError::Timeout(limits.timeout)))
            };
            let r = match &budget {
                Some(b) => match select(std::pin::pin!(b.wait_for_stop()), std::pin::pin!(work))
                    .await
                {
                    Either::Left(_) => Err(NetError::Network("HTTP exchange interrupted".into())),
                    Either::Right((r, _)) => r,
                },
                None => work.await,
            };
            let _ = tx.send((ticket, r));
        });
        let req = req.clone();
        self.inflight
            .borrow_mut()
            .insert(ticket, Sent { req, send, hurry });
        Some(crate::Begun::Ticket(ticket))
    }

    fn hurry(&self, tickets: &[u64]) {
        let inflight = self.inflight.borrow();
        for sent in tickets.iter().filter_map(|t| inflight.get(t)) {
            sent.hurry.notify_one();
        }
    }

    /// Collects the begun exchanges that are done, waiting up to `wait_ms` (and no longer
    /// than the current broker call) for the first.
    #[allow(clippy::disallowed_methods)] // How long the page waited is real elapsed time.
    fn arrivals(&self, _now_ms: u64, wait_ms: u64) -> crate::Arrivals {
        if self.inflight.borrow().is_empty() {
            return crate::Arrivals::default();
        }
        let start = std::time::Instant::now();
        let rx = &self.arrived.1;
        let mut got: Vec<Arrived> = rx.try_iter().collect();
        if got.is_empty() && wait_ms > 0 {
            let mut wait = Duration::from_millis(wait_ms);
            if let Some(left) = crate::command_remaining() {
                wait = wait.min(left);
            }
            if let Ok(first) = rx.recv_timeout(wait) {
                got.push(first);
                got.extend(rx.try_iter());
            }
        }
        // Waking up late is not the page's time.
        let waited_ms = (start.elapsed().as_millis() as u64).min(wait_ms);
        let budget = crate::PayloadBudget::current();
        let mut answers = Vec::with_capacity(got.len());
        for (ticket, r) in got {
            let Some(Sent { req, send, .. }) = self.inflight.borrow_mut().remove(&ticket) else {
                continue;
            };
            let r = r.and_then(|(resp, paid)| {
                if let Some(b) = &budget {
                    b.delivered(paid);
                }
                self.finish(&req, send, resp)
            });
            answers.push((ticket, r));
        }
        crate::Arrivals { answers, waited_ms }
    }

    /// Opens the connection in the background, vetted and partitioned as the request would be;
    /// a request to the origin started meanwhile waits for it. Failures are dropped: the
    /// request itself reports them.
    fn preconnect(&self, req: &Request) {
        if !req.url.starts_with("https://") && !req.url.starts_with("http://") {
            return;
        }
        if req.loopback_only && !crate::Loopback::Any.allows_request(&req.url) {
            return;
        }
        if !req.allow_private && !req.loopback_only && crate::private_host_of(&req.url).is_some() {
            return;
        }
        let Ok(transport) = self.transport() else {
            return;
        };
        // From here on the page's requests wait for it, before the runtime gets to it.
        let opening = transport.preconnect(&req.url, &route(req));
        self.runtime.spawn(async move {
            let _ = opening.await;
        });
    }

    fn stream(&self, call: &crate::StreamCall) -> Result<crate::StreamReply, NetError> {
        // Realtime connections go through the session's transport, so a page shows one TLS
        // and HTTP identity on every connection, and every socket is counted.
        let open = |req: &Request,
                    kind: &crate::StreamKind,
                    events|
         -> Result<
            (crate::realtime::Head, Option<crate::realtime::Relay>),
            NetError,
        > {
            if req.loopback_only && !crate::Loopback::Any.allows_request(&req.url) {
                return Err(NetError::Blocked(
                    "expected a direct loopback destination".into(),
                ));
            }
            if !req.allow_private
                && !req.loopback_only
                && let Some(host) = crate::private_host_of(&req.url)
            {
                return Err(NetError::Blocked(format!(
                    "{host} is on the private network"
                )));
            }
            let transport = self.transport()?.clone();
            crate::realtime::open(
                transport,
                self.wire(req, Some(kind)),
                route(req),
                kind,
                events,
            )
        };
        self.streams.borrow_mut().call(call, &open)
    }

    fn now_ms(&self) -> Result<u64, NetError> {
        Ok(SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or(Duration::ZERO)
            .as_millis() as u64)
    }

    fn uptime_ms(&self) -> Option<u64> {
        static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        let start = START.get_or_init(std::time::Instant::now);
        Some(start.elapsed().as_millis() as u64)
    }

    /// Randomness from the OS (pages derive `crypto.getRandomValues` from it).
    fn random_u64(&self) -> Result<u64, NetError> {
        getrandom::u64().map_err(|_| NetError::Io("no randomness from the operating system".into()))
    }

    fn profile(&self) -> Profile {
        match self.chrome {
            Some(p) => Profile::Chrome(p),
            None if self.crawler => Profile::Crawler,
            None => Profile::agent(),
        }
    }
}

fn read_file(path: &str, limits: Limits) -> Result<Response, NetError> {
    let path = percent_encoding::percent_decode_str(path)
        .decode_utf8_lossy()
        .into_owned();
    let file_error = |e: std::io::Error| match e.kind() {
        std::io::ErrorKind::NotFound => NetError::NoSuchFile(path.clone()),
        _ => NetError::Io(format!("{path}: {e}")),
    };
    check_file_read()?;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    // Opening a FIFO for inspection must not wait for a writer.
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY);
    }
    let file = options.open(&path).map_err(file_error)?;
    let meta = file.metadata().map_err(file_error)?;
    if !meta.is_file() {
        return Err(NetError::Blocked(
            "local pages require a regular file".into(),
        ));
    }
    let body = read_file_body(file, meta.len(), limits.max_bytes)?;
    Ok(Response {
        status: 200,
        headers: vec![("content-type".into(), crate::media_type(&path).into())],
        body,
        cache: CacheUse::Network,
    })
}

fn check_file_read() -> Result<(), NetError> {
    if let Some(left) = crate::command_remaining()
        && left.is_zero()
    {
        return Err(NetError::Timeout(left));
    }
    if let Some(reason) = crate::PayloadBudget::current_stop_reason() {
        return Err(NetError::Blocked(reason.into()));
    }
    Ok(())
}

fn read_file_body(mut file: impl std::io::Read, size: u64, max: u64) -> Result<Vec<u8>, NetError> {
    // Metadata can reject a large file early but cannot bound a growing file.
    if size > max {
        return Err(NetError::TooLarge(max));
    }
    let mut buf = [0; 16 * 1024];
    let mut body = Vec::with_capacity(size.min(buf.len() as u64) as usize);
    loop {
        check_file_read()?;
        let n = match file.read(&mut buf) {
            Ok(0) => return Ok(body),
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(NetError::Io(e.to_string())),
        };
        crate::deadline::admit_chunk(n)?;
        if n as u64 > max - body.len() as u64 {
            return Err(NetError::TooLarge(max));
        }
        body.extend_from_slice(&buf[..n]);
    }
}

#[test]
fn local_body_checks_actual_length_after_metadata() {
    let grown = vec![1; 16 * 1024 + 1];
    let limit = grown.len() as u64;
    assert_eq!(read_file_body(grown.as_slice(), 1, limit).unwrap(), grown);
    assert_eq!(
        read_file_body(grown.as_slice(), 1, limit - 1),
        Err(NetError::TooLarge(limit - 1))
    );
    assert_eq!(read_file_body(&b""[..], 0, 0).unwrap(), Vec::<u8>::new());
}

#[test]
fn file_urls_of_any_text_decode() {
    for (url, path) in [
        ("/a%20b%C3%A9", "/a bé"),
        ("/%aé", "/%aé"),
        ("/%é", "/%é"),
        ("/100%", "/100%"),
        ("/%+1", "/%+1"),
    ] {
        assert_eq!(
            percent_encoding::percent_decode_str(url).decode_utf8_lossy(),
            path
        );
    }
}

/// Creates the state directory readable by its owner only, or checks an existing one.
fn state_dir(dir: &std::path::Path) -> std::io::Result<()> {
    let fail =
        |why: String| std::io::Error::other(format!("state directory {}: {why}", dir.display()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        match std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
        {
            Ok(()) => {}
            Err(e) => return Err(fail(e.to_string())),
        }
        let meta = std::fs::metadata(dir).map_err(|e| fail(e.to_string()))?;
        if !meta.is_dir() {
            return Err(fail("not a directory".into()));
        }
        // Its owner could put files of their own there at any time.
        let me = rustix::process::geteuid().as_raw();
        if std::os::unix::fs::MetadataExt::uid(&meta) != me {
            return Err(fail("it belongs to another user".into()));
        }
        // Files in it are the owner's only (0600); a directory others can write to would let
        // them swap the cache file for one of their own.
        if meta.permissions().mode() & 0o022 != 0 {
            return Err(fail(format!(
                "others can write to it. Run `chmod 700 {}`",
                dir.display()
            )));
        }
    }
    #[cfg(not(unix))]
    std::fs::create_dir_all(dir).map_err(|e| fail(e.to_string()))?;
    Ok(())
}
