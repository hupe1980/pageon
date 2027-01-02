//! One conversation: requests, approvals and what waits for an answer.

use super::*;

/// The OpenTelemetry server span of one `tools/call` (MCP conventions): no arguments,
/// results or page text.
pub(super) fn span(
    b: &mut dyn Backend,
    id: &Value,
    params: &Value,
    reply: &Result<Value, Value>,
    version: &str,
    http: bool,
    start: u64,
) -> crate::otlp::Span {
    let tool = params["name"].as_str().unwrap_or_default().to_string();
    let parent = params
        .pointer("/_meta/traceparent")
        .and_then(Value::as_str)
        .and_then(crate::otlp::parent);
    let (trace_id, parent) = match parent {
        Some((t, p)) => (t, Some(p)),
        None => (crate::otlp::random_id(16), None),
    };
    let request_id = match id {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    let mut attributes = vec![
        ("mcp.method.name", "tools/call".to_string()),
        ("gen_ai.tool.name", tool.clone()),
        ("gen_ai.operation.name", "execute_tool".to_string()),
        ("jsonrpc.request.id", request_id),
        ("mcp.protocol.version", version.to_string()),
        (
            "network.transport",
            if http { "tcp" } else { "pipe" }.to_string(),
        ),
    ];
    if http {
        attributes.push(("network.protocol.name", "http".to_string()));
    }
    let error = match reply {
        Err(e) => {
            let code = e["code"].as_i64().unwrap_or_default();
            attributes.push(("error.type", code.to_string()));
            attributes.push(("rpc.response.status_code", code.to_string()));
            Some(e["message"].as_str().unwrap_or_default().to_string())
        }
        Ok(r) if r["isError"] == true => {
            attributes.push(("error.type", "tool_error".to_string()));
            Some("the tool reported an error".to_string())
        }
        Ok(_) => None,
    };
    if let Some(url) = b.current_url()
        && let Ok(u) = url::Url::parse(&url)
    {
        attributes.push(("pageon.url.origin", u.origin().ascii_serialization()));
    }
    if let Ok(r) = reply
        && let Some(tokens) = r["structuredContent"]["cost"]["tokens"].as_u64()
    {
        attributes.push(("pageon.reply.tokens", tokens.to_string()));
    }
    crate::otlp::Span {
        trace_id,
        span_id: crate::otlp::random_id(8),
        parent,
        name: if tool.is_empty() {
            "tools/call".into()
        } else {
            format!("tools/call {tool}")
        },
        start,
        end: crate::otlp::now_ns(),
        attributes,
        error,
    }
}

pub(super) fn server_info() -> Value {
    json!({"name": "pageon", "title": "pageon", "version": env!("CARGO_PKG_VERSION")})
}

/// A takeover waiting for the client to show its URL (a multi-round-trip request).
pub(super) struct Pending {
    /// The `requestState` the retry must carry: a random id of this view.
    pub(super) state: String,
    pub(super) live: crate::takeover::Live,
    pub(super) secs: u64,
    pub(super) message: String,
}

/// The protocol state shared by the transports: both eras, one browser.
pub(super) struct Server {
    state_file: Option<crate::StateFile>,
    pub(super) permissions: Option<Permissions>,
    /// What the client was last told about writes.
    pub(super) writes_told: std::cell::Cell<Option<crate::policy::WriteAccess>>,
    /// The origins whose handles the agent knows.
    pub(super) handles_told: std::cell::RefCell<std::collections::HashSet<String>>,
    /// What plugins said about handles, by the origin of the page.
    pub(super) noted: std::cell::RefCell<std::collections::HashMap<String, Vec<String>>>,
    pub(super) surface: crate::Surface,
    /// Fields go to every client.
    structured: bool,
    /// The client was told that the recording is full.
    full_told: bool,
    /// It was said how the operator can allow writes.
    held_told: bool,
    /// What the last cancelled call did, until the client is told.
    cancelled: Option<String>,
    /// Serve 2026-07-28 only (Streamable HTTP).
    pub(super) modern_only: bool,
    /// The vendor toolsets' pointer and read buffers.
    pub(super) toolset: toolset::State,
    /// Legacy: the client initialized with URL-mode elicitation (2025-11-25).
    pub(super) url_elicitation: bool,
    pub(super) elicitations: u64,
    pub(super) pending: Option<Pending>,
    pub(super) live: crate::takeover::LiveOptions,
    /// Spans for tool calls (`--otlp`).
    pub(super) otlp: Option<crate::otlp::Exporter>,
    /// The protocol version the legacy handshake agreed on.
    pub(super) version: &'static str,
    /// The supervision page, when one is served.
    pub(super) viewer: Option<crate::viewer::Viewer>,
    /// Sign-in workflows, by site.
    pub(super) sign_ins: Vec<crate::sign_in::SignIn>,
    /// Renewals in a row per origin (reset by an action that stayed signed in).
    pub(super) renewals: std::collections::HashMap<String, u32>,
    /// Client approvals (`--approve=client`).
    pub(super) approvals: Option<ClientApprovals>,
    /// Legacy: the client initialized with form elicitation (2025-06-18 or later).
    pub(super) form_elicitation: bool,
    /// A 2026-07-28 approval question waiting for its retry.
    pub(super) asking: Option<Asking>,
    /// The tools listed and served.
    pub(super) tools: Tools,
}

/// An approval question sent as `input_required`, waiting for the retry with its state.
pub(super) struct Asking {
    pub(super) state: String,
    /// The tool call to run again once approved.
    pub(super) call: Call,
    pub(super) asked: approve::Asked,
    pub(super) deadline: std::time::Instant,
}

/// A tool call that a question may interrupt.
pub(super) struct Call {
    /// What is to run: after a question, without the steps that ran before it.
    pub(super) params: Value,
    /// Steps that ran before it.
    pub(super) earlier: usize,
}

impl Call {
    pub(super) fn new(params: &Value) -> Self {
        Self {
            params: params.clone(),
            earlier: 0,
        }
    }
}

/// How a tool call may ask the client's user.
#[derive(Clone, Copy)]
pub(super) enum Ask {
    /// 2026-07-28: answer `input_required`; the retry carries the answer.
    Interim,
    /// 2025-06-18 and 2025-11-25: send `elicitation/create` and wait (`mode` on 2025-11-25).
    Request { mode: bool },
    /// The client cannot ask its user.
    Never,
}

/// What a transport sends besides replies: notifications, and (stdio) requests whose answer
/// the server waits for.
pub(super) trait Peer {
    fn notify(&mut self, msg: Value);
    /// Sends `request` and returns the client's response to it; `None` when the transport
    /// cannot wait, the tool call `call` was cancelled, or input ended.
    fn ask(&mut self, _request: Value, _call: &Value) -> Option<Value> {
        None
    }
}

impl<F: FnMut(Value)> Peer for F {
    fn notify(&mut self, msg: Value) {
        self(msg);
    }
}

/// What a transport hands the server besides the backend.
#[derive(Clone, Default)]
pub(crate) struct Extras {
    pub(super) permissions: Option<Permissions>,
    pub(super) state_file: Option<crate::StateFile>,
    pub(super) surface: crate::Surface,
    pub(super) structured: bool,
    pub(crate) viewer: Option<crate::viewer::Viewer>,
    pub(crate) sign_ins: Vec<crate::sign_in::SignIn>,
    pub(crate) approvals: Option<ClientApprovals>,
    pub(crate) tools: Tools,
    pub(super) live: crate::takeover::LiveOptions,
    pub(super) host: Option<Host>,
}

impl Server {
    /// How this session reaches people.
    fn people<'a>(&'a self, elicit: Option<&'a str>) -> People<'a> {
        People {
            elicit,
            who: crate::takeover::People {
                plugins: self.permissions.as_ref().map(|p| &*p.plugins),
                live: &self.live,
            },
        }
    }

    /// Saves the state if the last message changed it. After the reply: nobody waits for it.
    pub(super) fn save(&mut self, b: &mut dyn Backend) {
        if let Some(file) = &mut self.state_file {
            file.follow_or_warn(|seen| b.state(seen));
        }
    }

    pub(super) fn new(
        modern_only: bool,
        otlp: Option<crate::otlp::Exporter>,
        extras: Extras,
    ) -> Self {
        Self {
            permissions: extras.permissions,
            state_file: extras.state_file,
            writes_told: std::cell::Cell::new(None),
            handles_told: std::cell::RefCell::default(),
            noted: std::cell::RefCell::default(),
            surface: extras.surface,
            structured: extras.structured,
            full_told: false,
            held_told: false,
            cancelled: None,
            viewer: extras.viewer,
            sign_ins: extras.sign_ins,
            renewals: std::collections::HashMap::new(),
            approvals: extras.approvals,
            tools: extras.tools,
            live: extras.live,
            form_elicitation: false,
            asking: None,
            modern_only,
            toolset: toolset::State::default(),
            url_elicitation: false,
            elicitations: 0,
            pending: None,
            otlp,
            version: VERSIONS[0],
        }
    }

    /// After an agent's action: when it ran into a sign-out of a configured site, runs that
    /// site's sign-in workflow on the agent's path, opens again the page a GET asked for, and
    /// says so at the top of the reply (`signed_in` in the structured content). One renewal
    /// per action; a site that needs more than [`crate::sign_in::MAX_IN_A_ROW`] in a row is
    /// left signed out, so a broken sign-in cannot lock the account.
    pub(super) fn renew(&mut self, b: &mut dyn Backend, params: &Value, result: &mut Value) {
        let tool = params["name"].as_str().unwrap_or_default();
        if matches!(
            tool,
            "browser_observe"
                | "browser_find"
                | "browser_view"
                | "browser_screenshot"
                | "browser_lookahead"
                | "browser_reset"
                | "browser_workflow_run"
                | "browser_workflow_save"
                | "browser_takeover"
                | "browser_wait"
        ) {
            return;
        }
        let outcome = &result["structuredContent"]["outcome"];
        let Some(out) = crate::sign_in::signed_out(outcome, &self.sign_ins) else {
            if !result["isError"].as_bool().unwrap_or(false) && !outcome.is_null() {
                self.renewals.clear();
            }
            return;
        };
        let s = self.sign_ins[out.sign_in].clone();
        let host = url::Url::parse(&s.origin)
            .map(|u| u[url::Position::BeforeHost..url::Position::AfterPort].to_string())
            .unwrap_or_else(|_| s.origin.clone());
        let head = format!("signed out of {host} ({})", out.why);
        let in_a_row = self.renewals.entry(s.origin.clone()).or_default();
        if *in_a_row >= crate::sign_in::MAX_IN_A_ROW {
            let note = format!(
                "{head}; not signing in again: {} sign-ins in a row did not hold (check {} and the account)",
                crate::sign_in::MAX_IN_A_ROW,
                s.name
            );
            prepend(
                result,
                &note,
                json!({"origin": s.origin, "workflow": s.name, "why": out.why, "stopped": true}),
            );
            return;
        }
        *in_a_row += 1;
        let report = crate::workflow::run(
            &mut Steps(b),
            &s.workflow,
            &std::collections::HashMap::new(),
            LoadOptions::default(),
            &mut |_| {},
        );
        let failed = match &report {
            Err(e) => Some(e.clone()),
            Ok(r) if r.status != crate::workflow::Status::Done => Some(r.to_string()),
            Ok(_) => b
                .current_url()
                .and_then(|u| url::Url::parse(&u).ok())
                .filter(|u| s.is_sign_in_page(u))
                .map(|_| "it ended on the sign-in page again".to_string()),
        };
        if let Some(why) = failed {
            let note = format!("{head}; signing in again with {} failed: {why}", s.name);
            let reply = b.observe(true).unwrap_or_default();
            *result = stepped(
                b,
                text_result(
                    format!("{note}\n\n{reply}"),
                    json!({"signed_in": {"origin": s.origin, "workflow": s.name, "why": out.why, "failed": why}}),
                ),
            );
            return;
        }
        // The workflow's own steps (its start page opening is not one).
        let ran = s.workflow.steps.len();
        let done = format!("{head}; signed in again with {} ({ran} steps)", s.name);
        let signed = json!({"origin": s.origin, "workflow": s.name, "why": out.why, "steps": ran});
        if out.method == "GET" {
            let path = url::Url::parse(&out.url)
                .map(|u| u[url::Position::BeforePath..].to_string())
                .unwrap_or_else(|_| out.url.clone());
            let open = json!({"name": "browser_open", "arguments": {"url": out.url}});
            if let Ok(mut again) = call(self.surface, b, &open, self.people(None), &mut |_| {}) {
                let mut signed = signed;
                signed["reopened"] = json!(pageon_env::redact_params(&out.url));
                prepend(
                    &mut again,
                    &format!("{done}, reopened {}", pageon_env::redact_params(&path)),
                    signed,
                );
                *result = again;
                return;
            }
            prepend(result, &done, signed);
        } else {
            let mut signed = signed;
            signed["not_sent"] = json!(out.method);
            let note = format!("{done}; the {} was not sent again: do it again", out.method);
            let reply = b.observe(true).unwrap_or_default();
            *result = stepped(
                b,
                text_result(format!("{note}\n\n{reply}"), json!({"signed_in": signed})),
            );
        }
    }

    /// The versions this transport serves, newest first.
    pub(super) fn supported(&self) -> Vec<&'static str> {
        let mut v = vec![MODERN];
        if !self.modern_only {
            v.extend_from_slice(VERSIONS);
        }
        v
    }

    /// Answers one message: `None` for notifications and responses. `peer` sends what goes
    /// out before the reply (progress, legacy elicitation requests).
    pub(super) fn handle(
        &mut self,
        b: &mut dyn Backend,
        msg: &Value,
        peer: &mut dyn Peer,
    ) -> Option<Value> {
        let id = msg.get("id").cloned()?; // a notification: nothing to answer
        // A response to one of our requests (legacy elicitation): never answered.
        if msg.get("method").is_none()
            && (msg.get("result").is_some() || msg.get("error").is_some())
        {
            return None;
        }
        let Some(method) = msg.get("method").and_then(Value::as_str) else {
            return Some(error(id, -32600, "invalid request: no method"));
        };
        let params = msg.get("params").cloned().unwrap_or(Value::Null);
        // Reads of what pageon itself keeps.
        let lookup = method == "tools/call"
            && (params["name"] == "browser_receipt"
                || (params["name"] == "browser_tabs" && params["arguments"]["action"] == "usage"));
        let watch = (method == "tools/call" && !lookup || method == "pageon/toolset/run")
            .then(|| self.viewer.clone())
            .flatten();
        if let Some(v) = &watch {
            let token = params.pointer("/_meta/progressToken").cloned();
            let client = b.client().clone();
            v.wait_if_paused(&|| client.stopped(), &mut |note| {
                if let Some(t) = &token {
                    peer.notify(json!({"jsonrpc": "2.0", "method": "notifications/progress",
                        "params": {"progressToken": t, "progress": 0, "message": note}}));
                }
            });
        }
        if b.client().stopped() {
            return Some(error(id, -32800, "cancelled before it began"));
        }
        // The vendor toolsets: pageon's own methods, never in `tools/list`, served on either
        // era with or without `_meta`.
        if let Some(op) = method.strip_prefix("pageon/toolset/") {
            return Some(match self.toolset_method(b, op, &params) {
                Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
                Err(m) => error(id, -32602, &m),
            });
        }
        // The tools for a model that a client library drives: only the library asks for them.
        if method == "pageon/tools" {
            let set = params["set"].as_str().unwrap_or("core");
            return Some(match Tools::parse(set) {
                // Their replies are text, and a screenshot is none.
                Ok(tools) => json!({"jsonrpc": "2.0", "id": id, "result": {"tools": tools
                    .list()
                    .into_iter()
                    .filter(|t| t["name"] != "browser_screenshot")
                    .collect::<Vec<_>>()}}),
                Err(m) => error(id, -32602, &m),
            });
        }
        // The bytes of a download, for the caller's program: never for a model to read.
        if method == "pageon/download" {
            use base64::Engine as _;
            let handle = params["handle"].as_str().unwrap_or_default();
            return Some(match b.download(handle) {
                Ok(d) => json!({"jsonrpc": "2.0", "id": id, "result": {
                    "name": crate::file_name(&d.filename),
                    "content_type": d.content_type,
                    "data": base64::engine::general_purpose::STANDARD.encode(&d.bytes),
                }}),
                Err(m) => error(id, -32602, &m),
            });
        }
        if method == "tools/call"
            && let Some(name) = params["name"].as_str()
            && let Some(permissions) = &self.permissions
            && let Some(mut result) = permissions.call(name, &params["arguments"])
        {
            result["resultType"] = json!("complete");
            return Some(json!({"jsonrpc": "2.0", "id": id, "result": result}));
        }
        // A tool outside the set is refused before anything else looks at the call.
        if method == "tools/call"
            && let Some(name) = params["name"].as_str()
            && !self.tools.serves(name)
        {
            return Some(error(id, -32602, &self.tools.refusal(name)));
        }
        // Nor does a step do what the set leaves out.
        if method == "tools/call"
            && params["name"] == "browser_act"
            && let Some(tool) = params["arguments"]["steps"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|s| run::tool_of(s.as_str()?))
                .find(|t| !self.tools.serves(t))
        {
            return Some(error(id, -32602, &self.tools.refusal(tool)));
        }
        let version = params
            .get("_meta")
            .and_then(|m| m.get(META_VERSION))
            .map(|v| v.as_str().unwrap_or_default().to_string());
        let start = crate::otlp::now_ns();
        let began = viewer_clock();
        let steps_before = b.recorder().map_or(0, |r| r.len());
        let written: Vec<String> = if method == "tools/call" && !lookup {
            params
                .pointer("/arguments/expect")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let expects = match crate::verify::parse_all(&written) {
            Ok(e) => e,
            Err(e) => {
                let guidance = "nothing was done: correct expect and call again";
                let result = tool_error("bad_expectation", e, guidance.into());
                return Some(json!({"jsonrpc": "2.0", "id": id, "result": self.given(result)}));
            }
        };
        let name = params["name"].as_str().unwrap_or_default();
        let track = method == "tools/call"
            && name != "browser_open"
            && ACTING.contains(&name)
            && self
                .permissions
                .as_ref()
                .is_some_and(|p| p.told["offline"] == false);
        if track && let Some(history) = b.receipts() {
            history.begin();
        }
        // A receipt lookup after failure must not inherit the interrupted call's dispatch.
        let running = method == "tools/call" && b.stop_report().is_none();
        let reply = match &version {
            Some(v) => self.modern(b, &id, method, &params, v, peer),
            None if self.modern_only => Err(self.legacy_refused(method, &params)),
            None => self
                .legacy(b, &id, method, &params, peer)
                .map_err(|(c, m)| json!({"code": c, "message": m})),
        };
        let mut reply = reply;
        // A question for the client's user: the call has not finished.
        let interim = reply
            .as_ref()
            .is_ok_and(|r| r["resultType"] == "input_required");
        // End the observation window before sign-in renewals and verification reads.
        let observed = if track {
            b.receipts().and_then(|h| h.end())
        } else {
            None
        };
        if method == "tools/call"
            && !lookup
            && !interim
            && !self.sign_ins.is_empty()
            && !b.client().stopped()
            && let Ok(result) = &mut reply
        {
            self.renew(b, &params, result);
        }
        if !expects.is_empty()
            && !interim
            && let Ok(result) = &mut reply
        {
            verify(self.surface, b, &expects, &written, result);
        }
        if method == "tools/call"
            && !interim
            && let Ok(result) = &mut reply
        {
            if running && let Some(stop) = b.stop_report() {
                report_stop(self.surface, result, stop);
            }
            if let Some(lost) = b.lost() {
                tell(result, &lost);
            }
            for line in std::mem::take(&mut b.keep().told) {
                tell(result, &line);
            }
            if b.client().stopped() {
                self.cancelled = Some(did(params["name"].as_str().unwrap_or_default(), result));
            } else if let Some(did) = self.cancelled.take() {
                tell(result, &did);
                // It may have opened or closed a tab, and nobody was told.
                result["structuredContent"]["tabs"] = tab_fields(b);
            }
            if let Some(url) = b.current_url()
                && result["structuredContent"]["outcome"].is_object()
                && let Some(writes) = self.permissions.as_ref().and_then(|p| p.writes.at(&url))
                && match self.writes_told.replace(Some(writes)) {
                    None => writes != crate::policy::WriteAccess::Open,
                    Some(told) => told != writes,
                }
            {
                tell_writes(result, writes);
            }
            if let Some(url) = b.current_url()
                && let Some(permissions) = &self.permissions
            {
                let origin = crate::frames::origin_of(&url);
                let handles = permissions.handles_at(&origin);
                let kind = result["structuredContent"]["error"]["kind"].as_str();
                let said = &result["structuredContent"]["outcome"]["notes"];
                let said = said.as_array().into_iter().flatten();
                let said = said.filter_map(|n| n.as_str().map(str::to_string));
                let said: Vec<String> = said.filter(|n| n.contains("secret://")).collect();
                if !said.is_empty() {
                    self.noted.borrow_mut().insert(origin.clone(), said);
                }
                let noted = self
                    .noted
                    .borrow()
                    .get(&origin)
                    .cloned()
                    .unwrap_or_default();
                if handles.is_empty() && noted.is_empty() {
                } else if matches!(kind, Some("password_requires_secret" | "secret")) {
                    advise(result, &type_handle(&handles));
                    for note in noted {
                        tell(result, &format!("@{note}"));
                    }
                    self.handles_told.borrow_mut().insert(origin);
                } else if handles.is_empty() {
                } else if result["structuredContent"]["outcome"].is_object()
                    && self.handles_told.borrow_mut().insert(origin)
                {
                    let line = format!("@secrets to type on this site: {}", handles.join(", "));
                    tell(result, &line);
                }
            }
            let notes = &result["structuredContent"]["outcome"]["notes"];
            for note in notes.as_array().cloned().unwrap_or_default() {
                tell(result, &format!("@{}", note.as_str().unwrap_or_default()));
            }
            if let Some(trace) = observed
                && let Some(history) = b.receipts()
            {
                history.finish(trace, result);
            }
            if params["name"] == "browser_tabs"
                && params["arguments"]["action"] == "list"
                && result["structuredContent"]["tabs"].is_array()
                && let Some(permissions) = &self.permissions
            {
                result["structuredContent"]["permissions"] = permissions.told.clone();
                if self.surface == crate::Surface::Mcp {
                    tell(result, &format!("permissions {}", permissions.told));
                }
            }
            if !self.held_told
                && let Ok(outcome) = serde_json::from_value::<crate::Outcome>(
                    result["structuredContent"]["outcome"].clone(),
                )
                && outcome.requests.iter().any(crate::policy::needs_grant)
            {
                self.held_told = true;
                let fix = crate::error::write_fix(self.surface);
                tell(
                    result,
                    &format!("writes: only the person who runs pageon can allow them: {fix}"),
                );
            }
            if !self.full_told
                && let Some(rec) = b.recorder().filter(|r| r.truncated())
            {
                self.full_told = true;
                tell(
                    result,
                    &format!(
                        "the session's recording {}: pages go on, but browser_reset and workflows end at step {}",
                        if rec.interrupted() {
                            "stops at the interrupted drag"
                        } else {
                            "is full"
                        },
                        rec.len().saturating_sub(1)
                    ),
                );
            }
            let cost = cost(result, began);
            result["structuredContent"]["cost"] = json!(cost);
            if let Some(rec) = b.recorder()
                && rec.len() > steps_before
            {
                rec.cost(cost);
            }
        }
        if let Some(v) = &watch {
            record(v, b, &params, &reply, began);
        }
        if method == "tools/call"
            && !lookup
            && let Some(otlp) = &self.otlp
        {
            let version = version.as_deref().unwrap_or(self.version);
            otlp.send(span(
                b,
                &id,
                &params,
                &reply,
                version,
                self.modern_only,
                start,
            ));
        }
        if method == "tools/call" {
            reply = reply.map(|r| self.given(r));
        }
        Some(match reply {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err(e) => json!({"jsonrpc": "2.0", "id": id, "error": e}),
        })
    }

    /// The result as the client gets it. Claude Code gives its model only the fields when there
    /// are any, without the text and its marks; others give only the text. So a model's client
    /// gets one form.
    fn given(&self, mut result: Value) -> Value {
        if self.surface == crate::Surface::Mcp
            && !self.structured
            && let Some(r) = result.as_object_mut()
        {
            r.remove("structuredContent");
        }
        weigh(&mut result);
        result
    }

    /// `pageon/toolset/definition {toolset, console?, network?}` and
    /// `pageon/toolset/run {toolset, calls, console?, network?, confirmed?}`.
    pub(super) fn toolset_method(
        &mut self,
        b: &mut dyn Backend,
        op: &str,
        params: &Value,
    ) -> Result<Value, String> {
        let name = params["toolset"].as_str().unwrap_or_default();
        let kind = toolset::Kind::parse(name).ok_or_else(|| {
            format!("toolset {name:?}: use browser_toolset_20260801, computer_toolset_20260801 or computer")
        })?;
        let offer = toolset::Offer {
            console: params["console"].as_bool().unwrap_or(false),
            network: params["network"].as_bool().unwrap_or(false),
            ..b.offer()
        };
        match op {
            "definition" => Ok(toolset::definition(kind, offer)),
            "run" => {
                let calls = params["calls"]
                    .as_array()
                    .ok_or("pageon/toolset/run needs calls: the vendor's tool calls")?;
                let confirmed: Vec<String> = params["confirmed"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|c| c.as_str().map(str::to_string))
                    .collect();
                let results = toolset::run(kind, b, offer, &mut self.toolset, calls, &confirmed);
                Ok(json!({"results": results}))
            }
            other => Err(format!("method not found: pageon/toolset/{other}")),
        }
    }

    /// A transport that serves 2026-07-28 only refuses the handshake and requests without
    /// `_meta`, naming the version it serves.
    pub(super) fn legacy_refused(&self, method: &str, params: &Value) -> Value {
        if method == "initialize" {
            let asked = params
                .get("protocolVersion")
                .cloned()
                .unwrap_or(Value::Null);
            return json!({"code": -32022, "message": format!("Unsupported protocol version: this endpoint serves MCP {MODERN} (no initialize; send the version in _meta), or use pageon mcp over stdio"),
                "data": {"supported": self.supported(), "requested": asked}});
        }
        json!({"code": -32602, "message": format!("missing params._meta[\"{META_VERSION}\"]: this endpoint serves MCP {MODERN}")})
    }

    /// The `initialize` handshake revisions (2024-11-05 … 2025-11-25), unchanged.
    pub(super) fn legacy(
        &mut self,
        b: &mut dyn Backend,
        id: &Value,
        method: &str,
        params: &Value,
        peer: &mut dyn Peer,
    ) -> Reply {
        match method {
            "initialize" => {
                let asked = params
                    .get("protocolVersion")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let version = VERSIONS
                    .iter()
                    .find(|v| **v == asked)
                    .unwrap_or(&VERSIONS[0]);
                self.version = version;
                // Untrusted transport metadata selects wording only.
                if self.surface == crate::Surface::Mcp {
                    self.surface = match params["clientInfo"]["name"].as_str() {
                        Some("pageon-python") => crate::Surface::Python,
                        Some("pageon-typescript") => crate::Surface::TypeScript,
                        _ => crate::Surface::Mcp,
                    };
                }
                self.url_elicitation = *version == "2025-11-25"
                    && params
                        .pointer("/capabilities/elicitation/url")
                        .is_some_and(Value::is_object);
                // Elicitation came with 2025-06-18.
                self.form_elicitation = matches!(*version, "2025-06-18" | "2025-11-25")
                    && approve::form_capable(params.pointer("/capabilities/elicitation"));
                Ok(json!({
                    "protocolVersion": version,
                    "capabilities": {"tools": {"listChanged": false}},
                    "serverInfo": server_info(),
                    "instructions": self.tools.instructions(),
                }))
            }
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({"tools": self.tool_list()})),
            "tools/call" => {
                self.pending = None;
                let elicit = self.url_elicitation.then(|| {
                    self.elicitations += 1;
                    format!("takeover-{}", self.elicitations)
                });
                let ask = if self.form_elicitation {
                    Ask::Request {
                        mode: self.version == "2025-11-25",
                    }
                } else {
                    Ask::Never
                };
                self.asked_call(b, id, Call::new(params), elicit.as_deref(), ask, peer)
            }
            _ => Err((-32601, format!("method not found: {method}"))),
        }
    }

    /// pageon's tools, then those of the plugins.
    fn tool_list(&self) -> Vec<Value> {
        let mut all: Vec<Value> = self.tools.list().into_iter().collect();
        all.extend(self.permissions.iter().flat_map(|p| p.plugins.tools()));
        all
    }

    /// One 2026-07-28 request: validated on its own, answered with `resultType` and
    /// `serverInfo`.
    pub(super) fn modern(
        &mut self,
        b: &mut dyn Backend,
        id: &Value,
        method: &str,
        params: &Value,
        version: &str,
        peer: &mut dyn Peer,
    ) -> Result<Value, Value> {
        if version != MODERN {
            let hint = if VERSIONS.contains(&version) && !self.modern_only {
                format!(" ({version} starts with initialize, without _meta)")
            } else {
                String::new()
            };
            return Err(
                json!({"code": -32022, "message": format!("Unsupported protocol version{hint}"),
                "data": {"supported": self.supported(), "requested": version}}),
            );
        }
        let Some(caps) = params
            .get("_meta")
            .and_then(|m| m.get(META_CAPS))
            .filter(|c| c.is_object())
        else {
            return Err(
                json!({"code": -32602, "message": format!("missing params._meta[\"{META_CAPS}\"] (send {{}} for none)")}),
            );
        };
        let url_elicitation = caps
            .pointer("/elicitation/url")
            .is_some_and(Value::is_object);
        let ask = if approve::form_capable(caps.get("elicitation")) {
            Ask::Interim
        } else {
            Ask::Never
        };
        let mut result = match method {
            "server/discover" => json!({
                "supportedVersions": self.supported(),
                "capabilities": {"tools": {}},
                "instructions": self.tools.instructions(),
                "ttlMs": TTL_MS,
                "cacheScope": "public",
            }),
            "tools/list" => {
                json!({"tools": self.tool_list(), "ttlMs": TTL_MS, "cacheScope": "public"})
            }
            "tools/call" => {
                let name = params.get("name").and_then(Value::as_str);
                let own = self.people(None).own();
                let r = if name == Some("browser_takeover") && url_elicitation && !own {
                    self.takeover_rounds(b, params)
                } else if let Some(r) = self.approval_retry(b, id, params, peer) {
                    r
                } else {
                    self.pending = None;
                    self.asking = None;
                    self.asked_call(b, id, Call::new(params), None, ask, peer)
                };
                r.map_err(|(c, m)| json!({"code": c, "message": m}))?
            }
            _ => {
                return Err(
                    json!({"code": -32601, "message": format!("method not found: {method}")}),
                );
            }
        };
        if result.get("resultType").is_none() {
            result["resultType"] = json!("complete");
        }
        result["_meta"] = json!({META_SERVER: server_info()});
        Ok(result)
    }

    /// `browser_takeover` as a multi-round-trip request: the first call starts the live view
    /// and asks the client to show its URL; the retry with the same `requestState` waits for
    /// the person (accept) or closes the view (decline, cancel). Any other state starts anew.
    pub(super) fn takeover_rounds(&mut self, b: &mut dyn Backend, params: &Value) -> Reply {
        let state = params.get("requestState").and_then(Value::as_str);
        if let Some(p) = self.pending.take()
            && state == Some(p.state.as_str())
        {
            return match params
                .pointer("/inputResponses/takeover/action")
                .and_then(Value::as_str)
            {
                Some("accept") => {
                    let had = crate::takeover::challenged(&mut Drive(b));
                    let r = p.live.wait(
                        std::time::Duration::from_secs(p.secs),
                        &mut Drive(b),
                        &mut || None,
                    );
                    let r =
                        r.map(|t| (crate::takeover::Helped::after(t, &mut Drive(b), had), false));
                    Ok(takeover_done(self.surface, b, r, p.secs))
                }
                Some(_) => Ok(tool_error(
                    "declined",
                    "the person declined to take over".into(),
                    "continue without them, or call browser_takeover again with a clearer reason"
                        .into(),
                )),
                None => {
                    // No answer yet: ask again for the same view.
                    let r = input_required(&p);
                    self.pending = Some(p);
                    Ok(r)
                }
            };
        }
        let args = params.get("arguments").cloned().unwrap_or(json!({}));
        let (reason, secs) = match takeover_args(self.surface, b, &args) {
            Ok(x) => x,
            Err(r) => return r,
        };
        let live = crate::takeover::Live::start(&reason, &self.live)
            .map_err(|e| (-32603, format!("browser_takeover: {e}")))?;
        let why = pageon_agent::quote::quote(&pageon_agent::quote::clip(&reason, 200));
        eprintln!("takeover: open {} (reason {why})", live.url());
        let p = Pending {
            state: crate::loopback::token().map_err(|e| (-32603, e))?,
            live,
            secs,
            message: takeover_message(&why),
        };
        let r = input_required(&p);
        self.pending = Some(p);
        Ok(r)
    }
}

impl Server {
    /// One tool call. Under client approvals, a write the policy refused to ask about is
    /// followed by an exact rebuild of the tab and a question; an approval runs the call
    /// again with a grant for exactly that request.
    pub(super) fn asked_call(
        &mut self,
        b: &mut dyn Backend,
        id: &Value,
        what: Call,
        elicit: Option<&str>,
        ask: Ask,
        peer: &mut dyn Peer,
    ) -> Reply {
        let Some(approvals) = self.approvals.clone() else {
            return call(
                self.surface,
                b,
                &what.params,
                self.people(elicit),
                &mut |n| {
                    peer.notify(n);
                },
            );
        };
        let Call {
            mut params,
            mut earlier,
        } = what;
        loop {
            approvals.begin();
            let before = b.recorder().map_or(0, |r| r.len());
            let result = call(self.surface, b, &params, self.people(elicit), &mut |n| {
                peer.notify(n);
            });
            // Always: a grant never outlives the call it was made for.
            let asked = approvals.finish();
            let mut result = result?;
            if earlier > 0 {
                let text = result["content"][0]["text"].as_str().unwrap_or_default();
                result["content"][0]["text"] = json!(format!("{}\n{text}", ran_before(earlier)));
            }
            let Some(asked) = asked.filter(|_| !b.client().stopped()) else {
                return Ok(result);
            };
            // The steps recorded: those that ran, and a last one whose navigation was refused.
            let run = &result["structuredContent"]["run"];
            let ran = run["ran"].as_u64().map_or(1, |n| {
                usize::try_from(n).unwrap_or(0) + usize::from(result["isError"] == true)
            });
            let why_not = if asked.after_sent {
                Some(
                    "an approved write was already sent by this action, and asking would mean repeating it",
                )
            } else if matches!(ask, Ask::Never) {
                Some("this MCP client cannot ask its user (no form elicitation)")
            } else if asked.effect.cause.is_none() {
                Some("the page sent it by itself, with no agent action to repeat")
            } else if b.recorder().map_or(0, |r| r.len()) != before + ran {
                Some("only the last step can be rebuilt exactly")
            } else {
                None
            };
            if let Some(why) = why_not {
                return Ok(not_asked(result, &asked.effect, why));
            }
            // The action runs again in the tab it ran in.
            let tab = b.tabs().current_id();
            let rebuilt = reset(self.surface, b, None);
            if rebuilt["isError"] == true || !tab.is_some_and(|h| b.select(h)) {
                let why = "the tab could not be rebuilt exactly to ask";
                return Ok(not_asked(rebuilt, &asked.effect, why));
            }
            params = run::rest(&params, ran);
            earlier += ran.saturating_sub(1);
            let message = approve::message(&asked);
            match ask {
                Ask::Interim => {
                    let state = crate::loopback::token().map_err(|e| (-32603, e))?;
                    let r = approval_required(&state, &message);
                    self.asking = Some(Asking {
                        state,
                        call: Call { params, earlier },
                        asked,
                        deadline: deadline(approvals.timeout()),
                    });
                    return Ok(r);
                }
                Ask::Request { mode } => {
                    self.elicitations += 1;
                    let mut p = json!({"message": message, "requestedSchema": approve::schema()});
                    if mode {
                        p["mode"] = json!("form");
                    }
                    let request = json!({"jsonrpc": "2.0", "id": format!("approve-{}", self.elicitations),
                        "method": "elicitation/create", "params": p});
                    let by = deadline(approvals.timeout());
                    let answer = peer.ask(request, id);
                    let late = now() > by;
                    match answer {
                        Some(a) if !late && approve::approves(&a["result"]) => {
                            approvals.grant(asked.effect);
                        }
                        _ => {
                            return Ok(declined(
                                &asked.effect,
                                late.then_some(approvals.timeout()),
                                earlier,
                            ));
                        }
                    }
                }
                Ask::Never => unreachable!("refused above"),
            }
        }
    }

    /// A 2026-07-28 retry that answers the pending approval question (its `requestState`);
    /// `None` for any other call.
    pub(super) fn approval_retry(
        &mut self,
        b: &mut dyn Backend,
        id: &Value,
        params: &Value,
        peer: &mut dyn Peer,
    ) -> Option<Reply> {
        let state = params.get("requestState").and_then(Value::as_str)?;
        if self.asking.as_ref().is_none_or(|a| a.state != state) {
            return None;
        }
        let a = self.asking.take()?;
        let Some(answer) = params.pointer("/inputResponses/approve") else {
            // No answer yet: ask again.
            let r = approval_required(&a.state, &approve::message(&a.asked));
            self.asking = Some(a);
            return Some(Ok(r));
        };
        let late = now() > a.deadline;
        if late || !approve::approves(answer) {
            let after = late.then(|| self.approvals.as_ref().map(ClientApprovals::timeout));
            return Some(Ok(declined(
                &a.asked.effect,
                after.flatten(),
                a.call.earlier,
            )));
        }
        let approvals = self.approvals.as_ref()?;
        approvals.grant(a.asked.effect);
        Some(self.asked_call(b, id, a.call, None, Ask::Interim, peer))
    }
}

/// What a call that the client cancelled had done by then, for the next reply.
fn did(tool: &str, result: &Value) -> String {
    let run = &result["structuredContent"]["run"];
    let how = match (run["ran"].as_u64(), run["steps"].as_u64()) {
        (Some(ran), Some(steps)) => format!("{ran} of its {steps} steps had run"),
        _ if ACTING.contains(&tool) && result["isError"] != true => "its action had run".into(),
        _ if tool == "browser_takeover" => "the person may have used the page".into(),
        _ if ACTING.contains(&tool) => {
            "it may have acted: see the page before you repeat it".into()
        }
        _ => "it changed nothing on the page".into(),
    };
    format!("note: the last call, {tool}, was cancelled; {how}")
}

/// When an answer must have come.
pub(super) fn deadline(within: std::time::Duration) -> std::time::Instant {
    now() + within
}

/// The interim result that asks the client's user to approve a write.
pub(super) fn approval_required(state: &str, message: &str) -> Value {
    json!({
        "resultType": "input_required",
        "inputRequests": {"approve": {"method": "elicitation/create", "params": {
            "mode": "form",
            "message": message,
            "requestedSchema": approve::schema(),
        }}},
        "requestState": state,
    })
}

#[allow(clippy::disallowed_methods)] // A person's answer is measured in wall time.
pub(super) fn now() -> std::time::Instant {
    std::time::Instant::now()
}

/// The person did not approve (or answered after `late`): nothing was sent, the tab is as
/// before.
pub(super) fn declined(
    e: &crate::Effect,
    late: Option<std::time::Duration>,
    earlier: usize,
) -> Value {
    let before = match earlier {
        0 => String::new(),
        n => format!(" ({})", ran_before(n)),
    };
    let why = if let Some(t) = late {
        format!(
            "the approval of {} {} came after the {:?} limit",
            e.method, e.url, t
        )
    } else {
        format!("the person did not approve {} {}", e.method, e.url)
    };
    tool_error(
        "declined",
        format!("{why}; nothing was sent, and the tab is as it was before the action{before}"),
        "continue without it, or say why it is needed and try again".into(),
    )
}

pub(super) fn ran_before(steps: usize) -> String {
    match steps {
        1 => "the step before it ran".into(),
        n => format!("the {n} steps before it ran"),
    }
}

/// A held write that could not be asked about: the call's own reply, with why on top.
pub(super) fn not_asked(mut result: Value, e: &crate::Effect, why: &str) -> Value {
    let line = format!(
        "held: {} {} needs approval, and {why}; it was not sent",
        e.method, e.url
    );
    let text = result["content"][0]["text"].as_str().unwrap_or_default();
    result["content"][0]["text"] = json!(format!("{line}\n{text}"));
    result["structuredContent"]["approval"] = json!({"asked": false, "why": why});
    result
}

/// The interim result that asks the client to show the takeover URL to its user.
pub(super) fn input_required(p: &Pending) -> Value {
    json!({
        "resultType": "input_required",
        "inputRequests": {"takeover": {"method": "elicitation/create", "params": {
            "mode": "url",
            "url": p.live.url(),
            "message": p.message,
        }}},
        "requestState": p.state,
    })
}
