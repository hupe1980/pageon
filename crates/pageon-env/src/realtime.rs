//! Realtime connections: WebSocket and server-sent events, through [`Env::stream`].
//!
//! Opening and sending carry ordinary [`Request`]s (`GET` with the `websocket` or
//! `eventsource` label; `SEND` with the frame as body), so every layer that judges requests
//! (policy, secrets, guard, recording) judges these too. Messages are collected by
//! [`StreamCall::Poll`] at the engine's idle points and stamped with its virtual time, so a
//! replay delivers them at the same points.
//!
//! [`Env::stream`]: crate::Env::stream

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use pageon_transport::{Route, Transport};
use tokio::sync::mpsc::{self, Sender};

use crate::live::net_error;
use crate::{NetError, Request, b64};

/// What a connection is.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StreamKind {
    /// A WebSocket. The subprotocols it offers are the request's `sec-websocket-protocol`.
    WebSocket,
    /// A `text/event-stream` response, delivered as body chunks.
    EventSource,
}

/// A call on realtime connections.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StreamCall {
    /// Opens a connection (the handshake runs now).
    Open {
        /// `GET` of the `ws(s):` or `http(s):` URL, with the handshake's extra headers.
        req: Request,
        /// WebSocket or event stream.
        kind: StreamKind,
    },
    /// Sends a WebSocket frame.
    Send {
        /// The connection.
        id: u64,
        /// `SEND` of the connection's URL, the frame as body.
        req: Request,
        /// A text frame (else binary).
        text: bool,
    },
    /// Closes a connection (the page's `close()`, or its document going away).
    Close {
        /// The connection.
        id: u64,
        /// Close code (1000 normal, 1001 going away).
        code: u16,
        /// Close reason.
        reason: String,
    },
    /// Messages that arrived, stamped with the virtual time `now`; a live environment may
    /// block up to `wait_ms` of real time for the first.
    Poll {
        /// Virtual time (ms since the Unix epoch).
        now: u64,
        /// Real time to wait for a first message (0: do not wait).
        wait_ms: u64,
        /// Wait also when no connection is open: the world gets time.
        #[serde(default)]
        idle: bool,
    },
}

/// The answer to a [`StreamCall`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StreamReply {
    /// The connection is open.
    Opened {
        /// Its id.
        id: u64,
        /// The handshake's status (101, or 200 for an event stream).
        status: u16,
        /// The handshake's response headers (lower-case names).
        headers: Vec<(String, String)>,
    },
    /// Done (a send or a close).
    Done,
    /// Messages in arrival order, per connection.
    Events(Vec<(u64, StreamEvent)>),
}

/// Something that arrived on a connection.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StreamEvent {
    /// A text message.
    Text(String),
    /// A binary message (WebSocket), or a body chunk (event stream).
    Binary(#[serde(with = "b64")] Vec<u8>),
    /// The connection ended.
    Closed {
        /// Close code (1006 when it broke without a close frame).
        code: u16,
        /// Close reason.
        reason: String,
        /// A clean close (a close handshake, or the end of an event stream).
        clean: bool,
    },
}

/// Most connections a session holds open.
pub const MAX_STREAMS: usize = 16;
/// Largest message received (bytes); a larger one closes the connection with 1009.
pub const MAX_MESSAGE: usize = 4 << 20;
/// Longest wait for the server's answer to a close frame.
const CLOSING: Duration = Duration::from_secs(5);
/// Longest handshake.
pub const HANDSHAKE: Duration = Duration::from_secs(30);

pub(crate) fn handshake_timeout() -> Result<Duration, NetError> {
    let timeout = HANDSHAKE.min(crate::command_remaining().unwrap_or(HANDSHAKE));
    if timeout.is_zero() {
        return Err(NetError::Timeout(timeout));
    }
    Ok(timeout)
}

/// The label of a WebSocket's requests.
pub const WEBSOCKET: &str = "websocket";
/// The label of an event stream's request.
pub const EVENTSOURCE: &str = "eventsource";

/// What a live connection's thread is told.
pub(crate) enum Out {
    Frame(Vec<u8>, bool),
    Close(u16, String),
}

/// A handshake's status and response headers.
pub(crate) type Head = (u16, Vec<(String, String)>);

/// Opens a connection of either kind, sending what arrives to the channel. A WebSocket also
/// returns the relay that carries the page's frames.
pub(crate) type OpenStream<'a> = dyn Fn(&Request, &StreamKind, Sender<StreamEvent>) -> Result<(Head, Option<Relay>), NetError>
    + 'a;

/// The page's side of a WebSocket's relay: its frames and close.
pub(crate) struct Relay {
    commands: Sender<Out>,
}

impl Relay {
    fn try_send(&self, command: Out) -> Result<(), mpsc::error::TrySendError<Out>> {
        self.commands.try_send(command)
    }
}

struct Conn {
    budget: Option<crate::PayloadBudget>,
    events: mpsc::Receiver<StreamEvent>,
    out: Option<Relay>,
    open: bool,
    /// The page closed it: it stays until the server's close arrives or [`CLOSING`] passes.
    closing: bool,
}

/// Live connections, one thread each.
#[derive(Default)]
pub(crate) struct Streams {
    conns: HashMap<u64, Conn>,
    next: u64,
}

impl Streams {
    /// Serves one call against the network.
    pub(crate) fn call(
        &mut self,
        call: &StreamCall,
        open: &OpenStream<'_>,
    ) -> Result<StreamReply, NetError> {
        if !matches!(call, StreamCall::Close { .. })
            && let Some(reason) = crate::PayloadBudget::current_stop_reason()
        {
            return Err(NetError::Blocked(reason.into()));
        }
        match call {
            StreamCall::Open { req, kind } => {
                if self.conns.values().filter(|c| c.open && !c.closing).count() >= MAX_STREAMS {
                    return Err(NetError::Blocked(format!(
                        "{MAX_STREAMS} realtime connections are open, the most a session holds"
                    )));
                }
                let (tx, rx) = mpsc::channel(8);
                let ((status, headers), out) = open(req, kind, tx)?;
                self.next += 1;
                let id = self.next;
                self.conns.insert(
                    id,
                    Conn {
                        events: rx,
                        budget: crate::PayloadBudget::current(),
                        out,
                        open: true,
                        closing: false,
                    },
                );
                Ok(StreamReply::Opened {
                    id,
                    status,
                    headers,
                })
            }
            StreamCall::Send { id, req, text } => {
                if let Some(out) = self.conns.get(id).and_then(|c| c.out.as_ref()) {
                    out.try_send(Out::Frame(req.body.clone(), *text))
                        .map_err(|_| {
                            NetError::Network("WebSocket send queue full or closed".into())
                        })?;
                }
                Ok(StreamReply::Done)
            }
            StreamCall::Close { id, code, reason } => {
                let relay = self.conns.get_mut(id).and_then(|c| {
                    c.closing = true;
                    c.out.take()
                });
                // An event stream has no closing handshake; a relay that takes no more
                // commands cannot make one.
                let told =
                    relay.is_some_and(|r| r.try_send(Out::Close(*code, reason.clone())).is_ok());
                if !told {
                    self.conns.remove(id);
                }
                Ok(StreamReply::Done)
            }
            StreamCall::Poll { wait_ms, idle, .. } => {
                Ok(StreamReply::Events(self.poll(*wait_ms, *idle)))
            }
        }
    }

    #[allow(clippy::disallowed_methods)] // waiting for the network is real time
    fn poll(&mut self, wait_ms: u64, idle: bool) -> Vec<(u64, StreamEvent)> {
        let start = Instant::now();
        let wait =
            Duration::from_millis(wait_ms).min(crate::command_remaining().unwrap_or(Duration::MAX));
        loop {
            let mut out = Vec::new();
            let mut ids: Vec<u64> = self.conns.keys().copied().collect();
            ids.sort_unstable();
            for id in ids {
                let Some(c) = self.conns.get_mut(&id) else {
                    continue;
                };
                // A busy peer cannot monopolize a poll or build an unbounded IPC reply.
                for _ in 0..8 {
                    match c.events.try_recv() {
                        Ok(e) => {
                            if let Some(budget) = &c.budget {
                                match &e {
                                    StreamEvent::Text(t) => budget.delivered(t.len()),
                                    StreamEvent::Binary(b) => budget.delivered(b.len()),
                                    StreamEvent::Closed { .. } => {}
                                }
                            }
                            let end = matches!(e, StreamEvent::Closed { .. });
                            out.push((id, e));
                            if end {
                                c.open = false;
                                break;
                            }
                        }
                        Err(mpsc::error::TryRecvError::Empty) => break,
                        Err(mpsc::error::TryRecvError::Disconnected) => {
                            if c.open {
                                out.push((
                                    id,
                                    StreamEvent::Closed {
                                        code: 1006,
                                        reason: String::new(),
                                        clean: false,
                                    },
                                ));
                            }
                            c.open = false;
                            break;
                        }
                    }
                }
            }
            self.conns.retain(|_, c| c.open);
            let hopeless = !idle && !self.conns.values().any(|c| c.open);
            if !out.is_empty() || start.elapsed() >= wait || hopeless {
                return out;
            }
            std::thread::sleep(Duration::from_millis(5).min(wait.saturating_sub(start.elapsed())));
        }
    }
}

impl Drop for Streams {
    fn drop(&mut self) {
        for c in self.conns.values_mut() {
            c.events.close();
            if let Some(out) = c.out.take() {
                let _ = out.try_send(Out::Close(1001, String::new()));
            }
        }
    }
}

/// Opens a connection of either kind on a thread with its own runtime: the handshake's head
/// now, then events until the connection ends, the page goes away or the session stops (which
/// drops the socket). Each connection is fresh: the session's pooled ones live on its runtime.
#[allow(clippy::disallowed_types)] // the live environment's transport, handed over by `Live`
pub(crate) fn open(
    transport: Arc<Transport>,
    req: pageon_transport::Request,
    route: Route,
    kind: &StreamKind,
    events: Sender<StreamEvent>,
) -> Result<(Head, Option<Relay>), NetError> {
    let timeout = handshake_timeout()?;
    let budget = crate::PayloadBudget::current();
    let (head_tx, head_rx) = std::sync::mpsc::channel();
    let (page_side, commands) = match kind {
        StreamKind::WebSocket => {
            let (tx, rx) = mpsc::channel::<Out>(32);
            (Some(Relay { commands: tx }), Some(rx))
        }
        StreamKind::EventSource => (None, None),
    };
    let stop = budget.clone();
    let worker = move || {
        let Ok(rt) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            let _ = head_tx.send(Err(NetError::Network("no runtime".into())));
            return;
        };
        let cancel = events.clone();
        let run = async move {
            let send = |head: Result<Head, NetError>| head_tx.send(head).is_ok();
            if let Some(commands) = commands {
                let handshake = transport.websocket(req, &route, MAX_MESSAGE);
                match tokio::time::timeout(timeout, handshake).await {
                    Ok(Ok((status, headers, ws))) => {
                        if send(Ok((status, headers))) {
                            relay(ws, commands, events, budget).await;
                        }
                    }
                    Ok(Err(e)) => _ = send(Err(net_error(e))),
                    Err(_) => _ = send(Err(NetError::Timeout(timeout))),
                }
            } else {
                match tokio::time::timeout(timeout, transport.send_unpooled(req, &route)).await {
                    Ok(Ok(resp)) => {
                        if send(Ok((resp.status, resp.headers))) {
                            pump(resp.body, events, budget).await;
                        }
                    }
                    Ok(Err(e)) => _ = send(Err(net_error(e))),
                    Err(_) => _ = send(Err(NetError::Timeout(timeout))),
                }
            }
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
    };
    std::thread::Builder::new()
        .name("pageon-stream".into())
        .spawn(worker)
        .map_err(|e| NetError::Network(format!("no thread for the connection: {e}")))?;
    let head = match head_rx.recv_timeout(timeout) {
        Ok(head) => head?,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => return Err(NetError::Timeout(timeout)),
        // The worker ended without an answer: the session stopped during the handshake.
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            return Err(NetError::Blocked(
                crate::PayloadBudget::current_stop_reason()
                    .unwrap_or("session stopped")
                    .into(),
            ));
        }
    };
    Ok((head, page_side))
}

/// Moves an event stream's body chunks to the channel. It reads only with a free queue slot,
/// so a stalled page leaves the rest in the transport.
async fn pump(
    mut body: pageon_transport::Body,
    events: Sender<StreamEvent>,
    budget: Option<crate::PayloadBudget>,
) {
    while let Ok(slot) = events.reserve().await {
        let Some(chunk) = body.chunk().await else {
            slot.send(StreamEvent::Closed {
                code: 1000,
                reason: String::new(),
                clean: true,
            });
            return;
        };
        let Ok(chunk) = chunk else {
            slot.send(StreamEvent::Closed {
                code: 1006,
                reason: String::new(),
                clean: false,
            });
            return;
        };
        if budget.as_ref().is_some_and(|b| !b.reserve(chunk.len())) {
            slot.send(too_much());
            return;
        }
        slot.send(StreamEvent::Binary(chunk.to_vec()));
    }
}

/// The end of a stream that brought more than a step may load.
fn too_much() -> StreamEvent {
    StreamEvent::Closed {
        code: 1006,
        reason: String::new(),
        clean: false,
    }
}

/// Moves frames between the WebSocket and the channels until either side ends. It reads only
/// with a free queue slot, so a stalled page leaves the next frame in the transport.
async fn relay(
    mut ws: pageon_transport::WebSocket,
    mut out: mpsc::Receiver<Out>,
    events: Sender<StreamEvent>,
    budget: Option<crate::PayloadBudget>,
) {
    use futures_util::future::{Either, select};
    use pageon_transport::tungstenite::protocol::CloseFrame;
    use pageon_transport::tungstenite::{Error, Message};
    let mut commands = true;
    let mut closing = false;
    let mut deadline = None;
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
            let (command, message) = (std::pin::pin!(command), std::pin::pin!(message));
            let next = select(command, message);
            let next = match deadline {
                Some(at) => tokio::time::timeout_at(at, next).await.ok(),
                None => Some(next.await),
            };
            match next {
                Some(Either::Left((command, _))) => Either::Left(command),
                Some(Either::Right((message, _))) => Either::Right(message),
                // The server did not answer the close.
                None => {
                    let _ = events.try_send(StreamEvent::Closed {
                        code: 1006,
                        reason: String::new(),
                        clean: false,
                    });
                    return;
                }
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
                if closing && deadline.is_none() {
                    deadline = Some(tokio::time::Instant::now() + CLOSING);
                }
                // A peer that stops reading cannot hold the relay past the write deadline.
                match tokio::time::timeout(HANDSHAKE, ws.send(frame)).await {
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
                    slot.send(too_much());
                    return;
                }
                StreamEvent::Text(t.as_str().to_owned())
            }
            Some(Ok(Message::Binary(bytes))) => {
                if budget.as_ref().is_some_and(|b| !b.reserve(bytes.len())) {
                    slot.send(too_much());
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
                let _ = tokio::time::timeout(HANDSHAKE, ws.flush()).await;
                return;
            }
            Some(Ok(_)) => continue,
            None | Some(Err(Error::ConnectionClosed)) => StreamEvent::Closed {
                code: 1000,
                reason: String::new(),
                clean: true,
            },
            Some(Err(Error::Capacity(_))) => {
                let close = Message::Close(Some(CloseFrame {
                    code: 1009u16.into(),
                    reason: "message too big".into(),
                }));
                let _ = tokio::time::timeout(HANDSHAKE, ws.send(close)).await;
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

/// One realtime entry of a recording, in the order they happened.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rt {
    /// A connection opened (or failed to).
    Open {
        /// The connection's id.
        id: u64,
        /// Its URL.
        url: String,
        /// The handshake's status.
        #[serde(default)]
        status: u16,
        /// The handshake's response headers.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        headers: Vec<(String, String)>,
        /// Why it failed, if it did.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// A message delivered to the page at virtual time `at`.
    Event {
        /// The connection.
        id: u64,
        /// Virtual time it was delivered at (ms since the Unix epoch).
        at: u64,
        /// What arrived.
        #[serde(flatten)]
        event: StreamEvent,
    },
    /// A frame the page sent (kept for the record; replay sends nothing).
    Sent {
        /// The connection.
        id: u64,
        /// The frame, as text.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        /// The frame, as base64 (binary).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base64: Option<String>,
        /// Why the policy refused it, if it did not leave.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        refused: Option<String>,
    },
    /// The page closed a connection.
    Close {
        /// The connection.
        id: u64,
        /// The close code.
        code: u16,
    },
}

impl Rt {
    /// A sent frame's entry.
    pub(crate) fn sent(id: u64, body: &[u8], refused: Option<String>) -> Self {
        use base64::Engine as _;
        match std::str::from_utf8(body) {
            Ok(t) => Rt::Sent {
                id,
                text: Some(t.to_string()),
                base64: None,
                refused,
            },
            Err(_) => Rt::Sent {
                id,
                text: None,
                base64: Some(base64::engine::general_purpose::STANDARD.encode(body)),
                refused,
            },
        }
    }
}

/// Serves realtime calls from recorded entries: opens matched by URL in order; messages of
/// the opened connections delivered once their virtual time has come and, per connection, in
/// log order: a message recorded after a frame the page sent (or a close) waits until the
/// replayed page has sent it, so a reply never comes before its question.
#[derive(Debug, Default)]
pub(crate) struct RtServe {
    used: Vec<bool>,
    opened: Vec<u64>,
}

impl RtServe {
    pub(crate) fn call(&mut self, log: &[Rt], call: &StreamCall) -> Result<StreamReply, NetError> {
        if self.used.len() < log.len() {
            self.used.resize(log.len(), false);
        }
        match call {
            StreamCall::Open { req, .. } => {
                let i = log
                    .iter()
                    .enumerate()
                    .position(|(i, e)| {
                        !self.used[i] && matches!(e, Rt::Open { url, .. } if *url == req.url)
                    })
                    .ok_or_else(|| {
                        NetError::ReplayMiss(format!("realtime connection to {}", req.url))
                    })?;
                self.used[i] = true;
                let Rt::Open {
                    id,
                    status,
                    headers,
                    error,
                    ..
                } = &log[i]
                else {
                    return Err(NetError::ReplayMiss(req.url.clone()));
                };
                if let Some(e) = error {
                    return Err(crate::record::recorded_error(e));
                }
                self.opened.push(*id);
                Ok(StreamReply::Opened {
                    id: *id,
                    status: *status,
                    headers: headers.clone(),
                })
            }
            StreamCall::Poll { now, .. } => {
                let mut out = Vec::new();
                let mut held: Vec<u64> = Vec::new();
                for (i, e) in log.iter().enumerate() {
                    if self.used[i] {
                        continue;
                    }
                    match e {
                        Rt::Sent { id, .. } | Rt::Close { id, .. } => held.push(*id),
                        Rt::Event { id, at, event } if self.opened.contains(id) => {
                            if *at <= *now && !held.contains(id) {
                                self.used[i] = true;
                                out.push((*id, event.clone()));
                            } else {
                                held.push(*id);
                            }
                        }
                        _ => {}
                    }
                }
                Ok(StreamReply::Events(out))
            }
            StreamCall::Send { id, .. } | StreamCall::Close { id, .. } => {
                let sent = matches!(call, StreamCall::Send { .. });
                if let Some(i) = log.iter().enumerate().position(|(i, e)| {
                    !self.used[i]
                        && match e {
                            Rt::Sent { id: x, .. } => sent && x == id,
                            Rt::Close { id: x, .. } => !sent && x == id,
                            _ => false,
                        }
                }) {
                    self.used[i] = true;
                    if let Rt::Sent {
                        refused: Some(why), ..
                    } = &log[i]
                    {
                        return Err(NetError::Blocked(why.clone()));
                    }
                }
                Ok(StreamReply::Done)
            }
        }
    }
}
