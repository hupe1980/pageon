//! Messages in and out, line by line.

use super::*;

/// Serves `b` on the transport the options name (stdio when none).
pub(super) fn transport(
    b: &mut dyn Backend,
    options: &McpOptions,
    input: impl BufRead + Send + 'static,
    output: impl Write + Send + 'static,
    otlp: Option<crate::otlp::Exporter>,
    permissions: Option<Permissions>,
) -> Result<(), String> {
    let extras = Extras {
        permissions,
        state_file: options.state_file.clone(),
        surface: options.surface,
        structured: options.structured,
        viewer: options.viewer.clone(),
        sign_ins: options.sign_ins.clone(),
        approvals: options.approvals.clone(),
        tools: options.tools.clone(),
        live: options.live.clone(),
        host: options.host.clone(),
    };
    #[cfg(unix)]
    if let Some(s) = &options.socket {
        // The command line drives every tool.
        let extras = Extras {
            tools: Tools::all(),
            ..extras
        };
        return socket::serve(b, s, otlp, extras);
    }
    match &options.http {
        Some(h) => http::serve(b, h, otlp, extras),
        None => {
            run(b, input, output, otlp, extras);
            Ok(())
        }
    }
}

pub(super) fn send(out: &mut impl Write, msg: &Value) {
    let mut line = serde_json::to_vec(msg).unwrap_or_default();
    line.push(b'\n');
    let _ = out.write_all(&line).and_then(|()| out.flush());
}

pub(super) fn error(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// Longest request line read (4 MiB): a longer one is answered with an error and skipped.
pub(super) const MAX_LINE: usize = 4 << 20;
/// The same where handlers of the client answer requests of pages: a body in base64.
const MAX_ANSWER: usize = 64 << 20;

/// Reads one line of at most `max` bytes into `line`: `None` at the end of input, `Some(false)`
/// when the line was longer (the rest of it is skipped, nothing is kept).
pub(super) fn read_line_bounded(
    input: &mut impl BufRead,
    line: &mut String,
    max: usize,
) -> Option<bool> {
    let mut bytes = Vec::new();
    let mut over = false;
    loop {
        let buf = match input.fill_buf() {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return None,
        };
        if buf.is_empty() {
            if bytes.is_empty() && !over {
                return None;
            }
            break;
        }
        let (chunk, done) = match buf.iter().position(|&b| b == b'\n') {
            Some(i) => (&buf[..=i], true),
            None => (buf, false),
        };
        let n = chunk.len();
        if !over {
            if bytes.len() + n > max {
                over = true;
                bytes = Vec::new();
            } else {
                bytes.extend_from_slice(chunk);
            }
        }
        input.consume(n);
        if done {
            break;
        }
    }
    *line = String::from_utf8_lossy(&bytes).into_owned();
    Some(!over)
}

/// What a message is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Request,
    Notification,
    Response,
}

/// What `msg` is, or the error that answers it.
pub(super) fn kind(msg: &Value) -> Result<Kind, Value> {
    let bad = |id: &Value, why: &str| Err(error(id.clone(), -32600, why));
    if !msg.is_object() {
        return bad(
            &Value::Null,
            "invalid request: a message is one JSON object, never a batch",
        );
    }
    let id = msg.get("id");
    let named = id.filter(|i| i.is_string() || i.is_i64() || i.is_u64());
    match msg.get("method") {
        Some(Value::String(_)) => match (id, named) {
            (None, _) => Ok(Kind::Notification),
            (_, Some(_)) => Ok(Kind::Request),
            _ => bad(
                &Value::Null,
                "invalid request: id is a string or a whole number",
            ),
        },
        None if named.is_some() && (msg.get("result").is_some() || msg.get("error").is_some()) => {
            Ok(Kind::Response)
        }
        _ => bad(named.unwrap_or(&Value::Null), "invalid request: no method"),
    }
}

/// Most messages read ahead of the one at work.
const AHEAD: usize = 64;

/// The calls a client has in flight, as the thread that reads its messages sees them.
#[derive(Default)]
struct Calls {
    /// The ids of requests that wait.
    waiting: Vec<Value>,
    /// The id of the request at work, and what stops it.
    running: Option<(Value, Stop)>,
}

impl Calls {
    /// The client wants `id` no more. One that waits is dropped; one that is finished or was
    /// never sent is nothing to cancel.
    fn cancel(&mut self, id: &Value) {
        self.waiting.retain(|w| w != id);
        if let Some((running, stop)) = &self.running
            && running == id
        {
            stop.now();
        }
    }
}

/// What the reading thread and the serving one share.
struct Shared<W> {
    output: std::sync::Mutex<W>,
    calls: std::sync::Mutex<Calls>,
    /// What the handlers of the client are asked.
    asks: std::sync::Arc<host::Asks>,
    /// The longest line to read.
    max: usize,
}

impl<W: Write> Shared<W> {
    fn send(&self, msg: &Value) {
        let output = self.output.lock();
        send(
            &mut *output.unwrap_or_else(std::sync::PoisonError::into_inner),
            msg,
        );
    }

    fn calls(&self) -> std::sync::MutexGuard<'_, Calls> {
        self.calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// Reads the client's messages until its input ends, while calls run: answers `ping` and what
/// is no message, notes cancellations, and hands on the rest in order.
fn read<W: Write>(
    mut input: impl BufRead,
    shared: &Shared<W>,
    next: &std::sync::mpsc::SyncSender<Value>,
) {
    let mut line = String::new();
    loop {
        let whole = match read_line_bounded(&mut input, &mut line, shared.max) {
            None => return,
            Some(whole) => whole,
        };
        if !whole {
            shared.send(&error(
                Value::Null,
                -32600,
                &format!("a line over {} MiB", shared.max >> 20),
            ));
            continue;
        }
        if line.trim().is_empty() {
            continue;
        }
        let mut msg: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                shared.send(&error(Value::Null, -32700, &format!("parse error: {e}")));
                continue;
            }
        };
        match kind(&msg) {
            Err(answer) => {
                shared.send(&answer);
                continue;
            }
            Ok(Kind::Notification) if msg["method"] == "notifications/cancelled" => {
                shared.calls().cancel(&msg["params"]["requestId"]);
            }
            // 2026-07-28 has no ping: the server says so.
            Ok(Kind::Request)
                if msg["method"] == "ping" && msg["params"]["_meta"][META_VERSION].is_null() =>
            {
                shared.send(&json!({"jsonrpc": "2.0", "id": msg["id"], "result": {}}));
                continue;
            }
            Ok(Kind::Request) => shared.calls().waiting.push(msg["id"].clone()),
            Ok(Kind::Response) => match shared.asks.answer(msg) {
                Some(other) => msg = other,
                None => continue,
            },
            Ok(_) => {}
        }
        if next.send(msg).is_err() {
            return;
        }
    }
}

/// The stdio transport: one JSON-RPC message per line each way.
struct Stdio<W> {
    input: std::sync::mpsc::Receiver<Value>,
    /// Calls that came while the client's user was asked something.
    later: std::collections::VecDeque<Value>,
    shared: std::sync::Arc<Shared<W>>,
}

impl<W: Write> Stdio<W> {
    /// The next message: `None` at the end of input.
    fn next(&mut self) -> Option<Value> {
        self.later.pop_front().or_else(|| self.input.recv().ok())
    }

    /// Makes the request `id` the one at work; `false` when it was cancelled before.
    fn begin(&self, id: &Value, stop: &Stop) -> bool {
        let mut calls = self.shared.calls();
        let Some(i) = calls.waiting.iter().position(|w| w == id) else {
            return false;
        };
        calls.waiting.remove(i);
        calls.running = Some((id.clone(), stop.clone()));
        true
    }

    /// Ends the call at work and sends its reply, unless the client cancelled it.
    fn end(&self, reply: Option<&Value>) {
        let running = self.shared.calls().running.take();
        if let Some(r) = reply
            && running.is_none_or(|(_, stop)| !stop.stopped())
        {
            self.shared.send(r);
        }
    }
}

impl<W: Write> Peer for Stdio<W> {
    fn notify(&mut self, msg: Value) {
        self.shared.send(&msg);
    }

    /// Waits for the response to `request`; a cancellation of the tool call `call` or the end
    /// of input ends the wait without one. Other calls wait for their turn.
    fn ask(&mut self, request: Value, call: &Value) -> Option<Value> {
        let id = request["id"].clone();
        self.shared.send(&request);
        loop {
            let msg = self.input.recv().ok()?;
            match kind(&msg) {
                Ok(Kind::Response) if msg["id"] == id => return Some(msg),
                Ok(Kind::Notification)
                    if msg["method"] == "notifications/cancelled"
                        && msg["params"]["requestId"] == *call =>
                {
                    return None;
                }
                Ok(Kind::Request) => self.later.push_back(msg),
                _ => {}
            }
        }
    }
}

fn run(
    b: &mut dyn Backend,
    input: impl BufRead + Send + 'static,
    output: impl Write + Send + 'static,
    otlp: Option<crate::otlp::Exporter>,
    extras: Extras,
) {
    let host = extras.host.clone();
    let mut server = Server::new(false, otlp, extras);
    let shared = std::sync::Arc::new(Shared {
        asks: std::sync::Arc::default(),
        max: if host.is_some() { MAX_ANSWER } else { MAX_LINE },
        output: std::sync::Mutex::new(output),
        calls: std::sync::Mutex::default(),
    });
    let (sender, receiver) = std::sync::mpsc::sync_channel(AHEAD);
    let ended = Stop::default();
    {
        let (shared, ended) = (shared.clone(), ended.clone());
        std::thread::spawn(move || {
            read(input, &shared, &sender);
            ended.now();
            shared.asks.close();
        });
    }
    if let Some(host) = &host {
        let (to, asks) = (shared.clone(), shared.asks.clone());
        let client = Client {
            stop: Stop::default(),
            ended: ended.clone(),
        };
        host.connect(Box::new(move |msg| to.send(msg)), asks, client);
    }
    let mut io = Stdio {
        input: receiver,
        later: std::collections::VecDeque::new(),
        shared,
    };
    while let Some(msg) = io.next() {
        let request = kind(&msg) == Ok(Kind::Request);
        let stop = Stop::default();
        if request && !io.begin(&msg["id"], &stop) {
            continue;
        }
        // The end of input alone stops no call: a script writes its calls and closes.
        let client = Client {
            stop,
            ended: ended.clone(),
        };
        if let Some(host) = &host {
            host.serves(client.clone());
        }
        *b.client() = client;
        let reply = server.handle(b, &msg, &mut io);
        io.end(reply.as_ref());
        server.save(b);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_message_is() {
        for (msg, want) in [
            (json!({"id": 1, "method": "tools/list"}), Ok(Kind::Request)),
            (json!({"id": "a", "method": "x"}), Ok(Kind::Request)),
            (json!({"method": "notifications/x"}), Ok(Kind::Notification)),
            (json!({"id": 1, "result": {}}), Ok(Kind::Response)),
            (json!({"id": 1, "error": {}}), Ok(Kind::Response)),
            (json!([{"id": 1, "method": "x"}]), Err(Value::Null)),
            (json!("x"), Err(Value::Null)),
            (json!({"id": null, "method": "x"}), Err(Value::Null)),
            (json!({"id": 1.5, "method": "x"}), Err(Value::Null)),
            (json!({"id": 1, "method": 2}), Err(json!(1))),
            (json!({"id": 1}), Err(json!(1))),
            (json!({"result": {}}), Err(Value::Null)),
        ] {
            let got = kind(&msg).map_err(|e| {
                assert_eq!(e["error"]["code"], -32600, "{msg}");
                e["id"].clone()
            });
            assert_eq!(got, want, "{msg}");
        }
    }
}
