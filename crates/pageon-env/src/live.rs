//! The live environment: real network, clock and randomness. The only module allowed to read
//! them (see `clippy.toml`).
#![allow(clippy::disallowed_methods, clippy::disallowed_types)]

use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::{Stream, StreamExt};

use crate::realtime::{Head, Relay};
use crate::{Env, Identity, Limits, NetError, Profile, Request, Response, StreamKind};

type Client = std::cell::OnceCell<Result<reqwest::Client, NetError>>;

/// Real network (HTTP/1.1 and HTTP/2 over rustls), real clock, real randomness.
///
/// Requests that may not reach the private network ([`Request::allow_private`] false) go
/// through a client whose DNS resolver drops every non-public address, so a public name that
/// resolves to `10.0.0.5` (or rebinds to it) is refused before connecting.
///
/// With [`Live::with_identity`], every request it sends is signed with Web Bot Auth.
/// With [`Live::browser_compatible`] (feature `chrome`), it connects as the pinned Chrome.
pub struct Live {
    // Offline reads must not depend on the host's TLS configuration.
    public: Client,
    open: Client,
    local: Client,
    runtime: tokio::runtime::Runtime,
    limits: Limits,
    identity: Option<Identity>,
    #[cfg(feature = "chrome")]
    chrome: Option<crate::chrome_client::Chrome>,
    /// Realtime connections (WebSocket, event streams), one thread each.
    streams: std::cell::RefCell<crate::realtime::Streams>,
    /// Requests go through a proxy (realtime connections do not, yet: refused).
    proxy: Option<reqwest::Proxy>,
}

// Never consult DNS or a proxy for a local grant. A literal IP is vetted
// before the request reaches this client. localhost has only these two routes.
pub(crate) const LOCAL: [SocketAddr; 2] = [
    SocketAddr::new(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), 0),
    SocketAddr::new(std::net::IpAddr::V6(std::net::Ipv6Addr::LOCALHOST), 0),
];

fn client_error(_: reqwest::Error) -> NetError {
    NetError::Network(
        "could not initialize the HTTP client. Check the system CA certificates and proxy settings"
            .into(),
    )
}

/// The agent profile's HTTP/2 receive windows, pinned rather than inherited from hyper. A peer
/// may send at most a stream window ahead of the reader, so this bounds what a stalled event
/// stream holds before its queue charges it (see `realtime::MAX_STREAMS`).
pub(crate) const STREAM_WINDOW: u32 = 1 << 20;
/// The connection-wide window: room for several streams of one page at full speed.
pub(crate) const CONNECTION_WINDOW: u32 = 4 << 20;

fn builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .user_agent(Profile::Agent.user_agent())
        .retry(reqwest::retry::never())
        .redirect(reqwest::redirect::Policy::none())
        .http2_initial_stream_window_size(STREAM_WINDOW)
        .http2_initial_connection_window_size(CONNECTION_WINDOW)
        .http2_adaptive_window(false)
}

fn local_client() -> Result<reqwest::Client, NetError> {
    builder()
        .no_proxy()
        .resolve_to_addrs("localhost", &LOCAL)
        .build()
        .map_err(client_error)
}

fn client(proxy: Option<&reqwest::Proxy>, public_only: bool) -> Result<reqwest::Client, NetError> {
    let mut b = builder().dns_resolver(Arc::new(crate::dns::Resolver { public_only }));
    if let Some(p) = proxy {
        b = b.proxy(p.clone());
    }
    b.build().map_err(client_error)
}

impl Live {
    /// A live environment with the given limits. Proxies come from `HTTP_PROXY`,
    /// `HTTPS_PROXY` and `NO_PROXY`, or [`Live::with_proxy`].
    pub fn new(limits: Limits) -> Self {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap_or_else(|e| panic!("runtime: {e}"));
        Self {
            public: Default::default(),
            open: Default::default(),
            local: Default::default(),
            runtime,
            limits,
            identity: None,
            #[cfg(feature = "chrome")]
            chrome: None,
            streams: std::cell::RefCell::default(),
            proxy: None,
        }
    }

    /// A live environment that connects as the pinned Chrome of
    /// [`Profile::BrowserCompatible`]: its TLS ClientHello and HTTP/2 settings. Needs
    /// the `chrome` feature; without it this says how to get it.
    pub fn browser_compatible(limits: Limits, platform: crate::Platform) -> Result<Self, String> {
        #[cfg(feature = "chrome")]
        {
            let mut live = Self::new(limits);
            live.chrome =
                Some(crate::chrome_client::Chrome::new(None, platform).map_err(|e| e.to_string())?);
            Ok(live)
        }
        #[cfg(not(feature = "chrome"))]
        {
            let _ = (limits, platform);
            Err(
                "this build has no browser-compatible profile\n  install one with \
                 `cargo install pageon --features chrome` (building it needs cmake and clang)"
                    .into(),
            )
        }
    }

    /// Tests only: the browser-compatible client, trusting any certificate (a local TLS
    /// server with a test certificate).
    #[doc(hidden)]
    #[cfg(feature = "chrome")]
    pub fn browser_compatible_trusting_any(limits: Limits) -> Result<Self, NetError> {
        let mut live = Self::new(limits);
        live.chrome = Some(crate::chrome_client::Chrome::insecure(
            crate::Platform::host(),
        )?);
        Ok(live)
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

    /// Sends every request through this proxy (`http://`, `https://`; credentials in the URL).
    /// Behind a proxy, DNS happens at the proxy: pageon still refuses private hosts written in
    /// URLs, but cannot see what the proxy resolves names to.
    pub fn with_proxy(mut self, url: &str) -> Result<Self, NetError> {
        let p =
            reqwest::Proxy::all(url).map_err(|_| NetError::Network("invalid proxy URL".into()))?;
        self.proxy = Some(p);
        self.public.take();
        self.open.take();
        #[cfg(feature = "chrome")]
        if let Some(c) = &self.chrome {
            let platform = c.platform();
            self.chrome = Some(crate::chrome_client::Chrome::new(Some(url), platform)?);
        }
        Ok(self)
    }

    /// Runs a future on this environment's runtime (tests of the resolver).
    #[doc(hidden)]
    pub fn resolve_public(&self, host: &str) -> Result<Vec<SocketAddr>, String> {
        self.runtime
            .block_on(crate::dns::Resolver { public_only: true }.addresses(host, 0))
            .map_err(|e| e.to_string())
    }
}

impl Default for Live {
    fn default() -> Self {
        Self::new(Limits::default())
    }
}

fn classify(e: &reqwest::Error, limits: Limits) -> NetError {
    if e.is_timeout() {
        return NetError::Timeout(limits.timeout);
    }
    let mut src: Option<&dyn std::error::Error> = Some(e);
    while let Some(s) = src {
        if let Some(NetError::Blocked(m)) = s.downcast_ref::<NetError>() {
            return NetError::Blocked(m.clone());
        }
        src = s.source();
    }
    let detail = format!("{e:?}");
    let msg = std::error::Error::source(e).map_or_else(|| e.to_string(), |s| s.to_string());
    if detail.contains("rustls") || detail.contains("certificate") || detail.contains("Tls") {
        NetError::Tls(msg)
    } else {
        NetError::Network(msg)
    }
}

impl Live {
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

impl Env for Live {
    fn fetch(&self, req: &Request) -> Result<Response, NetError> {
        if req.loopback_only
            && (self.proxy.is_some() || !crate::Loopback::Any.allows_request(&req.url))
        {
            return Err(NetError::Blocked(
                "loopback access requires a direct local destination".into(),
            ));
        }
        if let Some(path) = req.url.strip_prefix("file://") {
            return read_file(path, self.limits);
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
        if let Some(left) = crate::command_remaining() {
            if left.is_zero() {
                return Err(NetError::Timeout(left));
            }
            limits.timeout = limits.timeout.min(left);
        }
        let signature = self.signature(&req.url);
        #[cfg(feature = "chrome")]
        if let Some(c) = &self.chrome {
            return self.exchange(limits.timeout, c.fetch(req, signature, limits));
        }
        let client = if req.loopback_only {
            self.local.get_or_init(local_client)
        } else if req.allow_private {
            self.open.get_or_init(|| client(self.proxy.as_ref(), false))
        } else {
            self.public
                .get_or_init(|| client(self.proxy.as_ref(), true))
        }
        .as_ref()
        .map_err(Clone::clone)?;
        let fut = async {
            let method = reqwest::Method::from_bytes(req.method.as_bytes())
                .map_err(|_| NetError::Network(format!("invalid method {}", req.method)))?;
            let mut rb = client.request(method, &req.url);
            for (k, v) in req.headers.iter().chain(signature.iter().flatten()) {
                rb = rb.header(k, v);
            }
            if !req.body.is_empty() {
                rb = rb.body(req.body.clone());
            }
            let resp = rb.send().await.map_err(|e| classify(&e, limits))?;
            let status = resp.status().as_u16();
            let headers = header_pairs(
                resp.headers()
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.as_bytes())),
            );
            let mut body = Vec::new();
            let mut stream = resp.bytes_stream();
            while let Some(chunk) = stream.next().await {
                let chunk = chunk.map_err(|e| classify(&e, limits))?;
                crate::deadline::admit_chunk(chunk.len())?;
                if (body.len() + chunk.len()) as u64 > limits.max_bytes {
                    return Err(NetError::TooLarge(limits.max_bytes));
                }
                body.extend_from_slice(&chunk);
            }
            Ok(Response {
                status,
                headers,
                body,
            })
        };
        self.exchange(limits.timeout, fut)
    }

    fn stream(&self, call: &crate::StreamCall) -> Result<crate::StreamReply, NetError> {
        let mut call = call.clone();
        if let crate::StreamCall::Open { req, .. } = &mut call {
            if req.loopback_only && !crate::Loopback::Any.allows_request(&req.url) {
                return Err(NetError::Blocked(
                    "expected a direct loopback destination".into(),
                ));
            }
            if self.proxy.is_some() {
                return Err(NetError::Blocked(
                    "realtime connections do not go through --proxy yet".into(),
                ));
            }
            if let Some(sig) = self.signature(&req.url.replacen("wss://", "https://", 1)) {
                req.headers.extend(sig);
            }
        }
        // Realtime connections speak with the client of the session's profile, so a page
        // shows one TLS and HTTP identity on every connection.
        let open =
            |req: &Request, kind: &StreamKind, events| -> Result<(Head, Option<Relay>), NetError> {
                #[cfg(feature = "chrome")]
                if let Some(c) = &self.chrome {
                    return match kind {
                        StreamKind::WebSocket { protocols } => c
                            .websocket(req, protocols, events)
                            .map(|(head, relay)| (head, Some(relay))),
                        StreamKind::EventSource => {
                            event_stream(req, events, c.event_stream()).map(|head| (head, None))
                        }
                    };
                }
                match kind {
                    StreamKind::WebSocket { protocols } => {
                        crate::realtime::websocket(req, protocols, events, &self.runtime)
                            .map(|(head, relay)| (head, Some(relay)))
                    }
                    StreamKind::EventSource => {
                        event_stream(req, events, agent_event_stream).map(|head| (head, None))
                    }
                }
            };
        self.streams.borrow_mut().call(&call, &open)
    }

    fn now_ms(&self) -> Result<u64, NetError> {
        Ok(SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or(Duration::ZERO)
            .as_millis() as u64)
    }

    /// Randomness from the OS (pages derive `crypto.getRandomValues` from it).
    fn random_u64(&self) -> Result<u64, NetError> {
        getrandom::u64().map_err(|_| NetError::Io("no randomness from the operating system".into()))
    }

    fn profile(&self) -> Profile {
        #[cfg(feature = "chrome")]
        if let Some(c) = &self.chrome {
            return Profile::BrowserCompatible(c.platform());
        }
        Profile::Agent
    }
}

fn read_file(path: &str, limits: Limits) -> Result<Response, NetError> {
    let path = percent_decode(path);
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
    let lower = path.to_ascii_lowercase();
    let ct = if lower.ends_with(".html") || lower.ends_with(".htm") || lower.ends_with(".xhtml") {
        "text/html"
    } else if lower.ends_with(".md") || lower.ends_with(".markdown") {
        "text/markdown"
    } else if lower.ends_with(".txt") {
        "text/plain"
    } else if lower.ends_with(".pdf") {
        "application/pdf"
    } else {
        "application/octet-stream"
    };
    Ok(Response {
        status: 200,
        headers: vec![("content-type".into(), ct.into())],
        body,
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

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Lower-case header names with lossy values, as every client reports them.
pub(crate) fn header_pairs<'a>(
    headers: impl Iterator<Item = (&'a str, &'a [u8])>,
) -> Vec<(String, String)> {
    headers
        .map(|(k, v)| {
            (
                k.to_ascii_lowercase(),
                String::from_utf8_lossy(v).into_owned(),
            )
        })
        .collect()
}

/// An event stream's response: its head and its decoded body.
pub(crate) type Opened = (
    Head,
    Pin<Box<dyn Stream<Item = Result<Vec<u8>, ()>> + Send>>,
);
/// Sends an event stream's request with a fresh client of the session's profile.
pub(crate) type Connect = Pin<Box<dyn Future<Output = Result<Opened, NetError>> + Send>>;

fn agent_event_stream(req: Request) -> Connect {
    Box::pin(async move {
        let c = if req.loopback_only {
            local_client()
        } else {
            client(None, !req.allow_private)
        }?;
        let mut rb = c.get(&req.url);
        for (k, v) in &req.headers {
            rb = rb.header(k, v);
        }
        let resp = rb
            .send()
            .await
            .map_err(|e| classify(&e, Limits::default()))?;
        let head = (
            resp.status().as_u16(),
            header_pairs(
                resp.headers()
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.as_bytes())),
            ),
        );
        let body = resp
            .bytes_stream()
            .map(|chunk| chunk.map(Vec::from).map_err(drop));
        Ok((
            head,
            Box::pin(body) as Pin<Box<dyn Stream<Item = _> + Send>>,
        ))
    })
}

/// Opens an event stream: the response head now, then body chunks from a thread with its own
/// runtime until the body ends or the receiver is gone.
pub(crate) fn event_stream(
    req: &Request,
    events: tokio::sync::mpsc::Sender<crate::StreamEvent>,
    connect: impl FnOnce(Request) -> Connect + Send + 'static,
) -> Result<Head, NetError> {
    use crate::StreamEvent;
    if !req.allow_private
        && !req.loopback_only
        && let Some(host) = crate::private_host_of(&req.url)
    {
        return Err(NetError::Blocked(format!(
            "{host} is on the private network"
        )));
    }
    let timeout = crate::realtime::handshake_timeout()?;
    let budget = crate::PayloadBudget::current();
    let (head_tx, head_rx) = std::sync::mpsc::channel();
    let req = req.clone();
    std::thread::spawn(move || {
        let Ok(rt) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            let _ = head_tx.send(Err(NetError::Network("no runtime".into())));
            return;
        };
        // Dropping the connection cancels even an idle HTTP read. The bounded
        // sender also applies backpressure when the page stops polling.
        let cancel = events.clone();
        let stop = budget.clone();
        let pump = async move {
            let (head, mut body) = match tokio::time::timeout(timeout, connect(req)).await {
                Ok(Ok(opened)) => opened,
                Ok(Err(error)) => {
                    let _ = head_tx.send(Err(error));
                    return;
                }
                Err(_) => {
                    let _ = head_tx.send(Err(NetError::Timeout(timeout)));
                    return;
                }
            };
            if head_tx.send(Ok(head)).is_err() {
                return;
            }
            // Reserve before decoding so a stalled page cannot pin a ninth chunk.
            while let Ok(slot) = events.reserve().await {
                let Some(chunk) = body.next().await else {
                    break;
                };
                let event = match chunk {
                    Ok(b) => {
                        if budget
                            .as_ref()
                            .is_some_and(|budget| !budget.reserve(b.len()))
                        {
                            return;
                        }
                        StreamEvent::Binary(b)
                    }
                    Err(()) => StreamEvent::Closed {
                        code: 1006,
                        reason: String::new(),
                        clean: false,
                    },
                };
                let end = matches!(event, StreamEvent::Closed { .. });
                slot.send(event);
                if end {
                    return;
                }
            }
            let _ = events
                .send(StreamEvent::Closed {
                    code: 1000,
                    reason: String::new(),
                    clean: true,
                })
                .await;
        };
        rt.block_on(async {
            let cancelled = async {
                use futures_util::future::select;
                if let Some(budget) = stop {
                    let _ = select(
                        std::pin::pin!(cancel.closed()),
                        std::pin::pin!(budget.wait_for_stop()),
                    )
                    .await;
                } else {
                    cancel.closed().await;
                }
            };
            let _ =
                futures_util::future::select(std::pin::pin!(cancelled), std::pin::pin!(pump)).await;
        });
    });
    head_rx
        .recv_timeout(timeout)
        .map_err(|_| NetError::Timeout(timeout))?
}

#[test]
fn http_preserves_a_private_dns_refusal() {
    // Exercise the HTTP connector directly. Live rejects localhost earlier.
    let live = Live::default();
    let client = reqwest::Client::builder()
        .no_proxy()
        .dns_resolver(Arc::new(crate::dns::Resolver { public_only: true }))
        .build()
        .unwrap();
    let err = live
        .runtime
        .block_on(async { client.get("http://localhost:9/").send().await.unwrap_err() });
    let error = classify(&err, Limits::default());
    assert!(
        matches!(&error, NetError::Blocked(why) if why.contains("private network address")),
        "{error}"
    );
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
fn the_agent_pins_its_http2_windows() {
    use std::io::Read;
    // The client's preface: SETTINGS carries the stream window, WINDOW_UPDATE widens the
    // connection's from the protocol's 65,535 bytes.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        let mut preface = [0; 24];
        s.read_exact(&mut preface).unwrap();
        let (mut stream, mut connection) = (None, None);
        while stream.is_none() || connection.is_none() {
            let mut h = [0; 9];
            s.read_exact(&mut h).unwrap();
            let mut payload = vec![0; u32::from_be_bytes([0, h[0], h[1], h[2]]) as usize];
            s.read_exact(&mut payload).unwrap();
            match h[3] {
                4 => {
                    for c in payload.chunks(6) {
                        if u16::from_be_bytes([c[0], c[1]]) == 4 {
                            stream = Some(u32::from_be_bytes([c[2], c[3], c[4], c[5]]));
                        }
                    }
                }
                8 => connection = Some(u32::from_be_bytes(payload[..4].try_into().unwrap())),
                _ => {}
            }
        }
        (stream, connection)
    });
    let client = builder()
        .http2_prior_knowledge()
        .no_proxy()
        .build()
        .unwrap();
    let live = Live::default();
    let _ = live.runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(2), client.get(url).send()).await
    });
    let (stream, connection) = server.join().unwrap();
    assert_eq!(stream, Some(STREAM_WINDOW));
    assert_eq!(connection, Some(CONNECTION_WINDOW - 65_535));
}
