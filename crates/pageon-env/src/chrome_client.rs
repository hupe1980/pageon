//! The browser-compatible network client (feature `chrome`): wreq over BoringSSL,
//! with wreq-util's Chrome 149 TLS and HTTP/2 configuration for the profile's platform. Headers are pageon's own, from
//! [`Profile::BrowserCompatible`](crate::Profile) (wreq-util's default headers are off), so
//! one definition feeds every layer. Requests, event streams and WebSockets all use it, so
//! a session shows one TLS ClientHello and one HTTP/2 preface.
#![allow(clippy::disallowed_methods, clippy::disallowed_types)]

use std::sync::Arc;

use futures_util::{SinkExt, StreamExt};
use tokio::sync::mpsc::{self, Sender};

use crate::live::{Connect, header_pairs};
use crate::realtime::{Head, MAX_MESSAGE, Out, Relay};
use crate::{Limits, NetError, Request, Response, StreamEvent, chrome as pin};

/// Two clients, as in [`crate::Live`]: one whose resolver drops non-public addresses.
pub(crate) struct Chrome {
    public: wreq::Client,
    open: wreq::Client,
    local: std::cell::OnceCell<Result<wreq::Client, NetError>>,
    verify: bool,
    platform: crate::Platform,
}

fn client(
    proxy: Option<&str>,
    public_only: bool,
    local: bool,
    verify: bool,
    platform: crate::Platform,
) -> Result<wreq::Client, NetError> {
    connector(proxy, public_only, local, verify, platform, false)
}

/// `websocket`: Chrome opens a `wss:` connection without ALPS (checked against Chrome 159:
/// ALPN `http/1.1` only, no application-settings extension), unlike its `https:` connections.
fn connector(
    proxy: Option<&str>,
    public_only: bool,
    local: bool,
    verify: bool,
    platform: crate::Platform,
    websocket: bool,
) -> Result<wreq::Client, NetError> {
    use wreq::IntoEmulation as _;
    let mut emulation = wreq_util::Emulation::builder()
        .profile(wreq_util::Profile::Chrome149)
        .platform(match platform {
            crate::Platform::Windows => wreq_util::Platform::Windows,
            crate::Platform::Macos => wreq_util::Platform::MacOS,
            crate::Platform::Linux => wreq_util::Platform::Linux,
        })
        .headers(false)
        .build()
        .into_emulation();
    if websocket && let Some(tls) = emulation.tls_options.as_mut() {
        tls.alps_protocols = None;
    }
    let mut b = wreq::Client::builder()
        .emulation(emulation)
        .user_agent(crate::Profile::BrowserCompatible(platform).user_agent())
        .redirect(wreq::redirect::Policy::none())
        .retry(wreq::retry::Policy::never())
        .tls_cert_verification(verify);
    if local {
        b = b
            .no_proxy()
            .resolve_to_addrs("localhost", crate::live::LOCAL);
    }
    b = b.dns_resolver(Arc::new(crate::dns::Resolver { public_only }));
    if let Some(p) = proxy {
        let p = wreq::Proxy::all(p).map_err(|e| NetError::Network(format!("proxy {p}: {e}")))?;
        b = b.proxy(p);
    }
    b.build()
        .map_err(|e| NetError::Network(format!("the Chrome-compatible client: {e}")))
}

impl Chrome {
    pub(crate) fn new(proxy: Option<&str>, platform: crate::Platform) -> Result<Self, NetError> {
        Ok(Self {
            local: Default::default(),
            verify: true,
            public: client(proxy, true, false, true, platform)?,
            open: client(proxy, false, false, true, platform)?,
            platform,
        })
    }

    /// Tests only: trust any certificate (a local TLS server with a test certificate).
    pub(crate) fn insecure(platform: crate::Platform) -> Result<Self, NetError> {
        Ok(Self {
            local: Default::default(),
            verify: false,
            public: client(None, true, false, false, platform)?,
            open: client(None, false, false, false, platform)?,
            platform,
        })
    }

    /// The platform it presents.
    pub(crate) fn platform(&self) -> crate::Platform {
        self.platform
    }

    /// Sends an event stream's request. Each stream gets its own client on its own runtime,
    /// with the same resolver rules and fingerprint as [`Chrome::fetch`].
    pub(crate) fn event_stream(&self) -> impl FnOnce(Request) -> Connect + Send + 'static {
        let (verify, platform) = (self.verify, self.platform);
        move |req: Request| -> Connect {
            Box::pin(async move {
                let c = stream_client(&req, verify, platform, false)?;
                let mut rb = c.get(&req.url);
                for (k, v) in &req.headers {
                    rb = rb.header(k.as_str(), v.as_str());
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
                Ok((head, Box::pin(body) as _))
            })
        }
    }

    /// Opens a WebSocket with wreq's HTTP/1.1 upgrade (Chrome offers only `http/1.1` in ALPN
    /// for a new WebSocket connection), then relays frames on the stream's own thread.
    /// Socket bytes below TLS are not visible here: the session's WebSocket TCP count becomes
    /// unavailable rather than wrong.
    pub(crate) fn websocket(
        &self,
        req: &Request,
        protocols: &[String],
        events: Sender<StreamEvent>,
    ) -> Result<(Head, Relay), NetError> {
        let scheme = req.url.split_once("://").map_or("", |(s, _)| s);
        if !matches!(scheme, "ws" | "wss") {
            return Err(NetError::Network(format!(
                "{scheme}: is not a WebSocket URL"
            )));
        }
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
        let (verify, platform) = (self.verify, self.platform);
        let (head_tx, head_rx) = std::sync::mpsc::channel();
        let (out_tx, out_rx) = mpsc::channel::<Out>(32);
        let (req, protocols) = (req.clone(), protocols.to_vec());
        let worker = std::thread::spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                let _ = head_tx.send(Err(NetError::Network("no runtime".into())));
                return;
            };
            // Dropping the socket is the cancellation: the page went away or the session stopped.
            let cancel = events.clone();
            let stop = budget.clone();
            let run = async move {
                // From the first byte on, this socket's traffic is invisible here.
                if let Some(budget) = &budget {
                    budget.websocket_uncounted();
                }
                let handshake = async {
                    let c = stream_client(&req, verify, platform, true)?;
                    let mut rb = c
                        .websocket(&req.url)
                        .max_message_size(MAX_MESSAGE)
                        .max_frame_size(MAX_MESSAGE);
                    if !protocols.is_empty() {
                        rb = rb.protocols(protocols);
                    }
                    for (k, v) in &req.headers {
                        rb = rb.header(k.as_str(), v.as_str());
                    }
                    let resp = rb
                        .send()
                        .await
                        .map_err(|e| classify(&e, Limits::default()))?;
                    let status = resp.status().as_u16();
                    let headers = header_pairs(
                        resp.headers()
                            .iter()
                            .map(|(k, v)| (k.as_str(), v.as_bytes())),
                    );
                    let ws = resp.into_websocket().await.map_err(|e| {
                        if status == 101 {
                            NetError::Network(format!("WebSocket handshake: {e}"))
                        } else {
                            NetError::Network(format!(
                                "the server refused the WebSocket (HTTP {status})"
                            ))
                        }
                    })?;
                    Ok(((status, headers), ws))
                };
                let (head, ws) = match tokio::time::timeout(timeout, handshake).await {
                    Ok(Ok(open)) => open,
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
                relay(ws, out_rx, events, budget).await;
            };
            rt.block_on(async {
                use futures_util::future::select;
                let cancelled = async {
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
                let _ = select(std::pin::pin!(cancelled), std::pin::pin!(run)).await;
            });
        });
        let head = head_rx
            .recv_timeout(timeout)
            .map_err(|_| NetError::Timeout(timeout))??;
        Ok((
            head,
            Relay {
                commands: out_tx,
                worker: worker.thread().clone(),
            },
        ))
    }

    pub(crate) async fn fetch(
        &self,
        req: &Request,
        signature: Option<[(String, String); 3]>,
        limits: Limits,
    ) -> Result<Response, NetError> {
        let client = if req.loopback_only {
            self.local
                .get_or_init(|| client(None, false, true, self.verify, self.platform))
                .as_ref()
                .map_err(Clone::clone)?
        } else if req.allow_private {
            &self.open
        } else {
            &self.public
        };
        let method = wreq::Method::from_bytes(req.method.as_bytes())
            .map_err(|_| NetError::Network(format!("invalid method {}", req.method)))?;
        let mut rb = client.request(method, &req.url);
        if !req
            .headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("accept-encoding"))
        {
            rb = rb.header("accept-encoding", pin::ACCEPT_ENCODING);
        }
        for (k, v) in req.headers.iter().chain(signature.iter().flatten()) {
            rb = rb.header(k.as_str(), v.as_str());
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
    }
}

/// A realtime connection's client: as [`Chrome::fetch`] picks one, built on the stream's own
/// runtime so its connection never depends on the session's idle runtime.
fn stream_client(
    req: &Request,
    verify: bool,
    platform: crate::Platform,
    websocket: bool,
) -> Result<wreq::Client, NetError> {
    connector(
        None,
        !req.allow_private && !req.loopback_only,
        req.loopback_only,
        verify,
        platform,
        websocket,
    )
}

/// Moves frames between the WebSocket and the channels until either side ends. It reads only
/// with a free queue slot, so a stalled page leaves the next frame in the transport.
async fn relay(
    mut ws: wreq::ws::WebSocket,
    mut out: mpsc::Receiver<Out>,
    events: Sender<StreamEvent>,
    budget: Option<crate::PayloadBudget>,
) {
    use futures_util::future::{Either, select};
    use wreq::ws::message::{CloseFrame, Message};
    let mut commands = true;
    let mut closing = false;
    loop {
        let next = {
            let command = async {
                if commands {
                    out.recv().await
                } else {
                    std::future::pending().await
                }
            };
            let message = async {
                let slot = events.reserve().await.ok()?;
                Some((slot, ws.next().await))
            };
            match select(std::pin::pin!(command), std::pin::pin!(message)).await {
                Either::Left((command, _)) => Either::Left(command),
                Either::Right((message, _)) => Either::Right(message),
            }
        };
        let (slot, message) = match next {
            Either::Left(command) => {
                let frame = match command {
                    Some(Out::Frame(bytes, true)) => {
                        Message::text(String::from_utf8_lossy(&bytes).into_owned())
                    }
                    Some(Out::Frame(bytes, false)) => Message::binary(bytes),
                    Some(Out::Close(code, reason)) => {
                        closing = true;
                        Message::Close(Some(CloseFrame {
                            code: code.into(),
                            reason: reason.into(),
                        }))
                    }
                    None => {
                        commands = false;
                        if closing {
                            continue;
                        }
                        closing = true;
                        Message::Close(None)
                    }
                };
                // A peer that stops reading cannot hold the relay past the write deadline.
                match tokio::time::timeout(crate::HANDSHAKE, ws.send(frame)).await {
                    Ok(_) => continue,
                    Err(_) => return,
                }
            }
            // The page is gone.
            Either::Right(None) => return,
            Either::Right(Some(next)) => next,
        };
        let event = match message {
            Some(Ok(Message::Text(t))) => {
                if budget.as_ref().is_some_and(|b| !b.reserve(t.len())) {
                    return;
                }
                StreamEvent::Text(t.as_str().to_owned())
            }
            Some(Ok(Message::Binary(bytes))) => {
                if budget.as_ref().is_some_and(|b| !b.reserve(bytes.len())) {
                    return;
                }
                StreamEvent::Binary(bytes.to_vec())
            }
            Some(Ok(Message::Close(f))) => {
                let (code, reason) = f.map_or((1005, String::new()), |f| {
                    (f.code.into(), f.reason.as_str().to_owned())
                });
                slot.send(StreamEvent::Closed {
                    code,
                    reason,
                    clean: true,
                });
                // Send the queued close reply.
                let _ = tokio::time::timeout(crate::HANDSHAKE, ws.flush()).await;
                return;
            }
            Some(Ok(_)) => continue,
            None => StreamEvent::Closed {
                code: 1000,
                reason: String::new(),
                clean: true,
            },
            Some(Err(e)) if too_big(&e) => {
                let _ = tokio::time::timeout(
                    crate::HANDSHAKE,
                    ws.send(Message::Close(Some(CloseFrame {
                        code: 1009u16.into(),
                        reason: "message too big".into(),
                    }))),
                )
                .await;
                StreamEvent::Closed {
                    code: 1009,
                    reason: format!("a message was over {} MiB", MAX_MESSAGE >> 20),
                    clean: false,
                }
            }
            Some(Err(_)) => StreamEvent::Closed {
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
}

/// Whether a read failed on the message size limit (tungstenite's capacity error).
fn too_big(e: &wreq::Error) -> bool {
    let mut src: Option<&dyn std::error::Error> = Some(e);
    while let Some(s) = src {
        if s.to_string().starts_with("Space limit exceeded") {
            return true;
        }
        src = s.source();
    }
    false
}

fn classify(e: &wreq::Error, limits: Limits) -> NetError {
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
    if detail.contains("Ssl") || detail.contains("certificate") || detail.contains("Tls") {
        NetError::Tls(msg)
    } else {
        NetError::Network(msg)
    }
}
