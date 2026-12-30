//! Messages in and out, line by line.

use super::*;

/// Serves `b` on the transport the options name (stdio when none).
pub(super) fn transport(
    b: &mut dyn Backend,
    options: &McpOptions,
    input: impl BufRead,
    output: impl Write,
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
            #[cfg(unix)]
            if options.on_stdin {
                use std::os::fd::AsFd as _;
                b.client().watch(Some(std::io::stdin().as_fd()));
            }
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

/// The stdio transport: one JSON-RPC message per line each way.
pub(super) struct Stdio<R, W> {
    pub(super) input: R,
    pub(super) output: W,
}

impl<R: BufRead, W: Write> Stdio<R, W> {
    /// The next message: `None` at the end of input. Bad lines are answered and skipped.
    pub(super) fn next(&mut self) -> Option<Value> {
        let mut line = String::new();
        loop {
            line.clear();
            match read_line_bounded(&mut self.input, &mut line, MAX_LINE) {
                None => return None,
                Some(true) => {}
                Some(false) => {
                    send(
                        &mut self.output,
                        &error(Value::Null, -32600, "request line over 4 MiB"),
                    );
                    continue;
                }
            }
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str(&line) {
                Ok(v) => return Some(v),
                Err(e) => send(
                    &mut self.output,
                    &error(Value::Null, -32700, &format!("parse error: {e}")),
                ),
            }
        }
    }
}

impl<R: BufRead, W: Write> Peer for Stdio<R, W> {
    fn notify(&mut self, msg: Value) {
        send(&mut self.output, &msg);
    }

    /// Waits for the response to `request`, answering `ping` meanwhile; a cancellation of
    /// the tool call `call` or the end of input ends the wait without one.
    fn ask(&mut self, request: Value, call: &Value) -> Option<Value> {
        let id = request["id"].clone();
        send(&mut self.output, &request);
        loop {
            let msg = self.next()?;
            let Some(method) = msg.get("method").and_then(Value::as_str) else {
                if msg.get("id") == Some(&id) {
                    return Some(msg);
                }
                continue;
            };
            match (method, msg.get("id")) {
                ("notifications/cancelled", None) if msg["params"]["requestId"] == *call => {
                    return None;
                }
                ("ping", Some(i)) => {
                    send(
                        &mut self.output,
                        &json!({"jsonrpc": "2.0", "id": i, "result": {}}),
                    );
                }
                (_, Some(i)) => send(
                    &mut self.output,
                    &error(
                        i.clone(),
                        -32603,
                        "busy: waiting for the person to answer an approval question",
                    ),
                ),
                (_, None) => {}
            }
        }
    }
}

pub(super) fn run(
    b: &mut dyn Backend,
    input: impl BufRead,
    output: impl Write,
    otlp: Option<crate::otlp::Exporter>,
    extras: Extras,
) {
    let mut server = Server::new(false, otlp, extras);
    let mut io = Stdio { input, output };
    while let Some(msg) = io.next() {
        if let Some(r) = server.handle(b, &msg, &mut io) {
            send(&mut io.output, &r);
        }
        server.save(b);
    }
}
