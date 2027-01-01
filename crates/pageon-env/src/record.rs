//! Recording: a live environment that keeps a log of everything it served.

use std::cell::RefCell;
use std::io::{self, Write};
use std::path::Path;

use base64::Engine as _;
use serde::{Deserialize, Serialize};

use crate::steps::{Cursor, Divergence, Kind, Recorder, Step};
use crate::{Env, NetError, Request, Response, user_agent};

/// One recorded exchange.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Exchange {
    /// V2 request context and selected header fingerprint. Absent in fixture banks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<String>,
    /// Method.
    pub method: String,
    /// URL.
    pub url: String,
    /// Status.
    pub status: u16,
    /// Headers (lower-case names, arrival order).
    pub headers: Vec<(String, String)>,
    /// Body, when it is valid UTF-8.
    pub body: Option<String>,
    /// Body, base64, when it is not valid UTF-8.
    pub body_base64: Option<String>,
    /// The error, if the exchange failed (replayed as the same error).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The request body, when it is valid UTF-8 (absent when empty).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_body: Option<String>,
    /// The request body, base64, when it is not valid UTF-8.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_body_base64: Option<String>,
    /// Whether the live environment's HTTP cache answered (replayed the same way).
    #[serde(default, skip_serializing_if = "crate::CacheUse::is_network")]
    pub cache: crate::CacheUse,
    /// Milliseconds on the page's clock from sending to the answer, for an exchange the page
    /// did not wait for ([`Env::begin`]); a replay delivers it as late. `None`: at once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ms: Option<u64>,
    /// How many times the page had looked for answers in the millisecond it came in, for one
    /// that was there without the clock moving: the page may have run a task in between.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub poll: u32,
    /// Made for a picture of the page ([`crate::RequestSource::painting`]): no step needs it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub painting: bool,
}

#[allow(clippy::trivially_copy_pass_by_ref)] // The signature serde asks for.
fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// The error a recorded text stands for: the inverse of its [`Display`](std::fmt::Display), so
/// a replay says what the live run said. An unknown text is an error of the network.
pub(crate) fn recorded_error(e: &str) -> NetError {
    type Kind = fn(String) -> NetError;
    let kinds: [(&str, Kind); 8] = [
        ("could not reach the server: ", NetError::Network),
        ("TLS failed: ", NetError::Tls),
        ("blocked: ", NetError::Blocked),
        // A miss of the recording it was made from (robots.txt of an older recording) stays a
        // miss when served again.
        ("no recorded ", NetError::ReplayMiss),
        ("no such file: ", NetError::NoSuchFile),
        ("could not read the file: ", NetError::Io),
        ("converter ", NetError::Converter),
        ("no secret: ", NetError::NoSecret),
    ];
    for (prefix, kind) in kinds {
        if let Some(what) = e.strip_prefix(prefix) {
            return kind(what.to_string());
        }
    }
    let number = |before: &str, after: &str| {
        let n = e.strip_prefix(before)?.strip_suffix(after)?;
        n.parse::<u64>().ok()
    };
    if let Some(ms) = number("timed out after ", "ms") {
        NetError::Timeout(std::time::Duration::from_millis(ms))
    } else if let Some(secs) = number("timed out after ", "s") {
        NetError::Timeout(std::time::Duration::from_secs(secs))
    } else if let Some(n) = number("response larger than ", " bytes") {
        NetError::TooLarge(n)
    } else {
        NetError::Network(e.to_string())
    }
}

/// The error of an exchange whose request was still on its way when the recording ended.
pub(crate) const NOT_ANSWERED: &str = "not answered";

fn text_or_base64(bytes: &[u8]) -> (Option<String>, Option<String>) {
    if bytes.is_empty() {
        return (None, None);
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => (Some(s.to_string()), None),
        Err(_) => (
            None,
            Some(base64::engine::general_purpose::STANDARD.encode(bytes)),
        ),
    }
}

impl Exchange {
    fn from_response(req: &Request, r: &Response) -> Self {
        let (body, body_base64) = match std::str::from_utf8(&r.body) {
            Ok(s) => (Some(s.to_string()), None),
            Err(_) => (
                None,
                Some(base64::engine::general_purpose::STANDARD.encode(&r.body)),
            ),
        };
        let (request_body, request_body_base64) = text_or_base64(&req.body);
        Self {
            identity: None,
            method: req.method.clone(),
            url: req.url.clone(),
            status: r.status,
            headers: r.headers.clone(),
            body,
            body_base64,
            error: None,
            request_body,
            request_body_base64,
            cache: r.cache,
            ms: None,
            poll: 0,
            painting: req.source.painting,
        }
    }

    /// Whether its request was still on its way when the recording ended.
    pub(crate) fn pending(&self) -> bool {
        self.status == 0 && self.error.as_deref() == Some(NOT_ANSWERED)
    }

    /// The response this exchange recorded.
    pub fn response(&self) -> Result<Response, NetError> {
        if let Some(e) = &self.error {
            return Err(recorded_error(e));
        }
        let body = match (&self.body, &self.body_base64) {
            (Some(s), _) => s.as_bytes().to_vec(),
            (None, Some(b)) => base64::engine::general_purpose::STANDARD
                .decode(b)
                .map_err(|e| {
                    NetError::ReplayMiss(format!("valid body for {} (bad base64: {e})", self.url))
                })?,
            (None, None) => Vec::new(),
        };
        Ok(Response {
            status: self.status,
            headers: self.headers.clone(),
            body,
            cache: self.cache,
        })
    }
}

#[allow(clippy::trivially_copy_pass_by_ref)] // serde's signature
fn is_agent(p: &crate::Profile) -> bool {
    *p == crate::Profile::Agent
}

/// Final stream lengths at the time the writer completed a snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Completion {
    /// Number of completed steps.
    pub steps: usize,
    /// Length of every recorded stream.
    pub streams: Cursor,
}

/// A recording or synthetic fixture bank.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Log {
    /// Format version (2 for recordings, 1 for older fixtures).
    pub version: u32,
    /// The user agent the recording was made with.
    pub user_agent: String,
    /// The identity profile it was made with (absent: `agent`).
    #[serde(default, skip_serializing_if = "is_agent")]
    pub profile: crate::Profile,
    /// Exchanges in order.
    pub exchanges: Vec<Exchange>,
    /// Clock readings in order (ms since the Unix epoch).
    pub clock: Vec<u64>,
    /// Random draws in order.
    pub random: Vec<u64>,
    /// The agent's steps: what it did and what the page was after each step.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<Step>,
    /// Realtime connections (WebSocket, event streams): opens, messages with the virtual time
    /// they were delivered at, and sent frames, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub realtime: Vec<crate::Rt>,
    /// A size limit or interruption prevented a complete recording.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
    /// Written last. An interrupted writer cannot produce a complete snapshot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub complete: Option<Completion>,
}

impl Log {
    pub(crate) fn counts(&self) -> Completion {
        Completion {
            steps: self.steps.len(),
            streams: Cursor {
                exchanges: self.exchanges.len(),
                clock: self.clock.len(),
                random: self.random.len(),
                realtime: self.realtime.len(),
            },
        }
    }

    fn finish(&mut self) {
        if self.version == 2 && !self.truncated {
            self.complete = Some(self.counts());
        }
    }

    /// Where the streams end now.
    fn cursor(&self) -> Cursor {
        Cursor {
            exchanges: self.exchanges.len(),
            clock: self.clock.len(),
            random: self.random.len(),
            realtime: self.realtime.len(),
        }
    }

    /// The log as it was when step `k` ended (streams and steps cut there).
    pub fn cut(&self, k: usize) -> Option<Log> {
        self.validate().ok()?;
        self.steps.get(k)?;
        let mut log = self.clone();
        log.keep_steps(k + 1);
        Some(log)
    }

    /// The recorder already owns these buffers. Keep the requested prefix in place; the rest
    /// is returned.
    fn keep_steps(&mut self, count: usize) -> Rest {
        let steps = self.steps.split_off(count.min(self.steps.len()));
        let at = self.steps.last().map(|s| s.at).unwrap_or_default();
        fn rest<T>(v: &mut Vec<T>, at: usize) -> Vec<T> {
            v.split_off(at.min(v.len()))
        }
        let rest = Rest {
            steps,
            exchanges: rest(&mut self.exchanges, at.exchanges),
            clock: rest(&mut self.clock, at.clock),
            random: rest(&mut self.random, at.random),
            realtime: rest(&mut self.realtime, at.realtime),
        };
        self.finish();
        rest
    }
}

/// What [`Log::keep_steps`] cut off.
struct Rest {
    steps: Vec<Step>,
    exchanges: Vec<Exchange>,
    clock: Vec<u64>,
    random: Vec<u64>,
    realtime: Vec<crate::Rt>,
}

impl Default for Log {
    fn default() -> Self {
        Self {
            version: 1,
            complete: None,
            user_agent: user_agent(),
            profile: crate::Profile::Agent,
            exchanges: Vec::new(),
            clock: Vec::new(),
            random: Vec::new(),
            steps: Vec::new(),
            realtime: Vec::new(),
            truncated: false,
        }
    }
}

/// Wraps an environment and records everything it serves.
///
/// It can also **resume** a recording: the steps of a cut log are re-run, served
/// from it (no egress) or from `inner`, each checked against the recorded one; then it records
/// on. This one mechanism gives replay validation, `--live` divergence checks and reset.
pub struct Recording<E: Env> {
    inner: E,
    log: RefCell<Log>,
    redact: RefCell<Vec<String>>,
    resume: RefCell<Option<Resume>>,
    divergence: RefCell<Option<Divergence>>,
    /// While a lookahead runs: pass everything through, keep nothing.
    paused: std::cell::Cell<bool>,
    /// Most bytes of response bodies to keep (`usize::MAX`: no limit).
    body_limit: std::cell::Cell<usize>,
    body_bytes: std::cell::Cell<usize>,
    /// Over the body limit: nothing more is kept, for good (unlike `paused`).
    full: std::cell::Cell<bool>,
    interrupted: std::cell::Cell<bool>,
    /// Begun exchanges: ticket → (the log slot kept for it, the request, the page's clock).
    begun: RefCell<std::collections::HashMap<u64, Begun>>,
    /// Recorded answers still on their way to the page, also when the resume that began them
    /// is over.
    timeline: RefCell<crate::timeline::Timeline>,
    /// Exchange → fingerprint of a request whose content the log withholds (a typed secret).
    /// In memory only, so that this session can be reset past it.
    withheld: RefCell<std::collections::HashMap<usize, Vec<u8>>>,
    /// The last step was re-run and its window did not load when it was recorded.
    no_window: std::cell::Cell<bool>,
    /// Tabs let go of since the last step.
    let_go: RefCell<Vec<usize>>,
}

/// A begun exchange: the log slot kept for it, the request, and the page's clock then.
type Begun = (Option<usize>, Request, u64);

/// Re-running recorded steps.
struct Resume {
    /// Serve from the log (no egress), or ask `inner` (a live check).
    serve: bool,
    checked: usize,
    /// The step is checked and its window loads.
    window: bool,
    /// The step's first exchange.
    from: usize,
    /// Exchanges already served.
    used: Vec<bool>,
    /// What a rewind cut off: back in place if it is cancelled.
    rest: Option<Rest>,
    /// The answers on their way when it started, back as well.
    timeline: crate::timeline::Timeline,
    clock: usize,
    random: usize,
    realtime: crate::realtime::RtServe,
}

/// `Set-Cookie: sid=abc; Path=/` → `sid=pageon-redacted; Path=/`: the cookie and its scope
/// stay (a replayed page still has it), the value does not reach the disk.
fn redact_cookie(v: &str) -> String {
    let (pair, attrs) = v.split_once(';').map_or((v, ""), |(p, a)| (p, a));
    let name = pair.split_once('=').map_or(pair, |(n, _)| n).trim();
    if attrs.is_empty() {
        format!("{name}=pageon-redacted")
    } else {
        format!("{name}=pageon-redacted;{attrs}")
    }
}

impl<E: Env> Recording<E> {
    /// Starts recording.
    pub fn new(inner: E) -> Self {
        let profile = inner.profile();
        Self {
            inner,
            log: RefCell::new(Log {
                version: 2,
                user_agent: profile.user_agent(),
                profile,
                ..Log::default()
            }),
            redact: RefCell::new(Vec::new()),
            resume: RefCell::new(None),
            paused: std::cell::Cell::new(false),
            divergence: RefCell::new(None),
            body_limit: std::cell::Cell::new(usize::MAX),
            body_bytes: std::cell::Cell::new(0),
            full: std::cell::Cell::new(false),
            interrupted: std::cell::Cell::new(false),
            begun: RefCell::default(),
            timeline: RefCell::default(),
            withheld: RefCell::default(),
            no_window: std::cell::Cell::new(false),
            let_go: RefCell::default(),
        }
    }

    /// Keeps at most `bytes` of response bodies; past that, the recording stops for good
    /// (steps and exchanges after it are not kept) and [`Log::truncated`] is set.
    pub fn with_body_limit(self, bytes: usize) -> Self {
        self.body_limit.set(bytes);
        self
    }

    /// Whether a body limit or interruption stopped the recording.
    pub fn truncated(&self) -> bool {
        self.full.get()
    }

    /// Nothing is kept now (a lookahead, or over the body limit).
    fn off(&self) -> bool {
        self.paused.get() || self.full.get()
    }

    /// Resumes `log`: its steps `0..=upto` are re-run and checked, served from the log when
    /// `serve` (no egress; a request it lacks is refused) or from `inner` (a live check); then
    /// it records on.
    pub fn resume(log: Log, upto: usize, inner: E, serve: bool) -> Result<Self, String> {
        let r = Self::new(inner);
        *r.log.borrow_mut() = log;
        r.start(upto, serve, false)?;
        Ok(r)
    }

    fn start(&self, k: usize, serve: bool, keep: bool) -> Result<(), String> {
        let mut log = self.log.borrow_mut();
        if keep {
            log.validate_own()?;
        } else {
            log.validate()?;
        }
        let n = log.steps.len();
        log.steps.get(k).ok_or_else(|| match n {
            0 => "the recording has no steps".to_string(),
            n => format!("step {k} does not exist (steps 0 to {})", n - 1),
        })?;
        let rest = log.keep_steps(k + 1);
        *self.resume.borrow_mut() = Some(Resume {
            serve,
            checked: 0,
            window: false,
            from: 0,
            used: vec![false; log.exchanges.len()],
            rest: keep.then_some(rest),
            timeline: self.timeline.take(),
            clock: 0,
            random: 0,
            realtime: crate::realtime::RtServe::default(),
        });
        *self.divergence.borrow_mut() = None;
        Ok(())
    }

    /// Ends a resume early (after a divergence). After a rewind the recording is again as it
    /// was before it; else the steps checked so far stay, and it records on from there.
    pub fn cancel(&self) {
        let Some(r) = self.resume.borrow_mut().take() else {
            return;
        };
        self.timeline.borrow_mut().clear();
        let mut log = self.log.borrow_mut();
        match r.rest {
            Some(rest) => {
                *self.timeline.borrow_mut() = r.timeline;
                log.steps.extend(rest.steps);
                log.exchanges.extend(rest.exchanges);
                log.clock.extend(rest.clock);
                log.random.extend(rest.random);
                log.realtime.extend(rest.realtime);
                log.finish();
            }
            None => {
                log.keep_steps(r.checked);
                self.forget_cut(&log);
            }
        }
    }

    /// Drops what is kept beside the log for exchanges that are no longer in it.
    fn forget_cut(&self, log: &Log) {
        self.begun.borrow_mut().clear();
        let n = log.exchanges.len();
        self.withheld.borrow_mut().retain(|i, _| *i < n);
    }

    /// The step is checked: on to the next, or back to recording.
    fn checked(&self, resume: &mut Option<Resume>, log: &Log) {
        let Some(r) = resume.as_mut() else { return };
        r.from = log.steps[r.checked].at.exchanges;
        r.checked += 1;
        if r.checked >= log.steps.len() {
            *resume = None;
            self.forget_cut(log);
        }
    }

    /// The first recorded exchange of the step that `req` may be given.
    fn take(&self, r: &mut Resume, req: &Request) -> Result<usize, NetError> {
        if self.divergence.borrow().is_some() {
            return Err(NetError::ReplayMiss("previous divergence".into()));
        }
        let log = self.log.borrow();
        let withheld = self.withheld.borrow();
        let mut near = None;
        for i in r.from..log.steps[r.checked].at.exchanges {
            if r.used[i] {
                continue;
            }
            let ex = &log.exchanges[i];
            let differs = match withheld.get(&i) {
                Some(print) if *print == fingerprint(req) => None,
                _ => ex.check_request(req).err(),
            };
            match differs {
                None => {
                    r.used[i] = true;
                    return Ok(i);
                }
                Some(what) if ex.method == req.method && ex.url == req.url => {
                    near = near.or(Some(what));
                }
                Some(_) => {}
            }
        }
        let name = if has_secret(req) {
            "a request with a secret".to_string()
        } else {
            name(&req.method, &req.url)
        };
        Err(self.request_miss(
            r,
            &match near {
                Some(what) => format!("{name}: the {what} is not the recorded one"),
                None => format!("{name} is not in the recording"),
            },
        ))
    }

    /// Whether the step made every request it recorded; one that it did not make ends the
    /// replay.
    fn complete(&self, r: &Resume, log: &Log) -> bool {
        let to = log.steps[r.checked].at.exchanges;
        let Some(i) = (r.from..to).find(|&i| !r.used[i] && !log.exchanges[i].painting) else {
            return true;
        };
        let ex = &log.exchanges[i];
        self.request_miss(r, &format!("{} was not made", name(&ex.method, &ex.url)));
        false
    }

    fn diverge(&self, d: Divergence) {
        let mut slot = self.divergence.borrow_mut();
        if slot.is_none() {
            *slot = Some(d);
        }
    }

    fn request_miss(&self, r: &Resume, field: &str) -> NetError {
        let detail = field.to_string();
        self.diverge(Divergence {
            step: r.checked,
            action: "request".into(),
            kind: Kind::Request,
            detail: detail.clone(),
            expected: None,
            actual: None,
        });
        NetError::ReplayMiss(detail)
    }

    /// Values (secrets) to replace with `[redacted]` wherever they occur in the log: request
    /// and response bodies (text), headers and URLs. Applies to [`Recording::log`] and
    /// [`Recording::save`].
    pub fn redact(&self, values: impl IntoIterator<Item = String>) {
        let mut all = self.redact.borrow_mut();
        all.extend(values.into_iter().filter(|v| !v.is_empty()));
        // The longest first: a secret that starts another must not leave its rest behind.
        all.sort_by_key(|v| std::cmp::Reverse(v.len()));
    }

    /// The environment inside.
    pub fn inner(&self) -> &E {
        &self.inner
    }

    /// The log so far (redacted: secret values, credential URL parameters, and the value of
    /// every `HttpOnly` cookie a server set).
    pub fn log(&self) -> Log {
        Self::snapshot(self.log.borrow().clone(), &self.redact.borrow())
    }

    fn snapshot(mut log: Log, values: &[String]) -> Log {
        log.finish();
        // HttpOnly values: scripts never read them, so replays are unchanged.
        let handshakes = log.realtime.iter_mut().filter_map(|e| match e {
            crate::Rt::Open { headers, .. } => Some(headers),
            _ => None,
        });
        let answers = log.exchanges.iter_mut().map(|ex| &mut ex.headers);
        for (k, v) in answers.chain(handshakes).flatten() {
            if k.eq_ignore_ascii_case("set-cookie") && crate::is_http_only(v) {
                *v = redact_cookie(v);
            }
        }
        let mut values: Vec<String> = values.iter().flat_map(|v| crate::spellings(v)).collect();
        values.sort_by_key(|v| std::cmp::Reverse(v.len()));
        let secrets = |s: &mut String| {
            for v in &values {
                if s.contains(v.as_str()) {
                    *s = s.replace(v.as_str(), "[redacted]");
                }
            }
        };
        let clean = |s: &mut String| {
            secrets(s);
            if let std::borrow::Cow::Owned(r) = crate::redact_params(s) {
                *s = r;
            }
        };
        // Clean strings before JSON escaping. A quoted secret may not occur
        // verbatim in the serialized text, and editing JSON can break its syntax.
        fn clean_input(v: &mut serde_json::Value, clean: &impl Fn(&mut String)) {
            use serde_json::Value;
            match v {
                Value::String(s) => clean(s),
                Value::Array(values) => values.iter_mut().for_each(|v| clean_input(v, clean)),
                Value::Object(map) => map.values_mut().for_each(|v| clean_input(v, clean)),
                _ => {}
            }
        }
        for step in &mut log.steps {
            clean(&mut step.action);
            clean_input(&mut step.input, &clean);
            secrets(&mut step.view);
            for check in &mut step.checks {
                secrets(check);
            }
            if let Some(target) = &mut step.target {
                secrets(&mut target.name);
            }
        }
        for e in &mut log.realtime {
            match e {
                crate::Rt::Sent { text: Some(t), .. }
                | crate::Rt::Event {
                    event: crate::StreamEvent::Text(t),
                    ..
                } => clean(t),
                crate::Rt::Open { url, headers, .. } => {
                    clean(url);
                    headers.iter_mut().for_each(|(_, v)| secrets(v));
                }
                _ => {}
            }
        }
        for ex in &mut log.exchanges {
            clean(&mut ex.url);
            for (k, h) in &mut ex.headers {
                // Cookies are not URL parameters: scripts read them back as they were.
                if k.eq_ignore_ascii_case("set-cookie") || k.eq_ignore_ascii_case("cookie") {
                    secrets(h);
                } else {
                    clean(h);
                }
            }
            // Scripts, styles and modules are code, not URL text: a replay runs them exactly as
            // they came (secret values are still replaced).
            let code = ex.headers.iter().any(|(k, v)| {
                k.eq_ignore_ascii_case("content-type")
                    && ["javascript", "ecmascript", "css", "wasm"]
                        .iter()
                        .any(|t| v.to_ascii_lowercase().contains(t))
            });
            if let Some(b) = &mut ex.body {
                if code {
                    secrets(b);
                } else {
                    clean(b);
                }
            }
            for b in [&mut ex.request_body, &mut ex.error].into_iter().flatten() {
                clean(b);
            }
            for b in [&mut ex.body_base64, &mut ex.request_body_base64] {
                if let Some(b) = b
                    && !values.is_empty()
                {
                    blot(b, &values);
                }
            }
        }
        log
    }

    /// Atomically replaces a regular file with a private JSON snapshot (64 MiB maximum).
    pub fn save(&self, path: impl AsRef<Path>) -> io::Result<()> {
        self.save_with_limit(path, crate::import::DEFAULT_LIMIT)
    }

    /// Tighten the encoded size ceiling, including escaping and the final newline.
    /// On failure the previous recording remains in place.
    pub fn save_with_limit(&self, path: impl AsRef<Path>, bytes: usize) -> io::Result<()> {
        persist(self.log(), path.as_ref(), bytes)
    }

    /// Finish an owned recording without cloning its response bodies and views.
    pub fn finish_to(self, path: impl AsRef<Path>) -> io::Result<()> {
        let log = Self::snapshot(self.log.into_inner(), &self.redact.into_inner());
        persist(log, path.as_ref(), crate::import::DEFAULT_LIMIT)
    }
}

struct Limited<W> {
    out: W,
    left: usize,
}

impl<W: Write> Write for Limited<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.len() > self.left {
            return Err(io::Error::other("encoded recording exceeds byte limit"));
        }
        let written = self.out.write(buf)?;
        self.left -= written;
        Ok(written)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

fn persist(log: Log, path: &Path, bytes: usize) -> io::Result<()> {
    if log.truncated {
        return Err(io::Error::other(
            "incomplete recording (interruption or size limit)",
        ));
    }
    match path.symlink_metadata() {
        Ok(info) if !info.is_file() => {
            return Err(io::Error::other("expected a regular recording file"));
        }
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    {
        let mut writer = Limited {
            out: io::BufWriter::new(&mut tmp),
            left: bytes.min(crate::import::DEFAULT_LIMIT),
        };
        serde_json::to_writer(&mut writer, &log)?;
        writer.write_all(b"\n")?;
        writer.flush()?;
    }
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

/// A request in a message: method and address without its query, which may be private.
fn name(method: &str, url: &str) -> String {
    let url = url.split(['?', '#']).next().unwrap_or_default();
    let end = url.char_indices().nth(120).map_or(url.len(), |(i, _)| i);
    format!("{method} {}", &url[..end])
}

/// Takes `values` out of the bytes that `text` holds in base64.
fn blot(text: &mut String, values: &[String]) {
    let engine = base64::engine::general_purpose::STANDARD;
    let Ok(mut bytes) = engine.decode(text.as_bytes()) else {
        return;
    };
    let mut found = false;
    for v in values.iter().map(String::as_bytes) {
        let mut from = 0;
        while let Some(at) = memchr::memmem::find(&bytes[from..], v) {
            bytes[from + at..from + at + v.len()].fill(b'*');
            from += at + v.len();
            found = true;
        }
    }
    if found {
        *text = engine.encode(bytes);
    }
}

/// Whether the vault put a secret into the request.
fn has_secret(req: &Request) -> bool {
    req.labels.iter().any(|l| l.starts_with("secret:"))
}

/// Method, address and body of a request, not reversible.
fn fingerprint(req: &Request) -> Vec<u8> {
    use aws_lc_rs::digest::{Context, SHA256};
    let mut digest = Context::new(&SHA256);
    for part in [req.method.as_bytes(), req.url.as_bytes(), &req.body] {
        digest.update(&(part.len() as u64).to_le_bytes());
        digest.update(part);
    }
    digest.finish().as_ref().to_vec()
}

impl<E: Env> Recording<E> {
    /// Logs one exchange (redacted as its labels say) and returns its answer.
    fn log_exchange(
        &self,
        req: &Request,
        r: Result<Response, NetError>,
    ) -> Result<Response, NetError> {
        self.log_at(req, r, None, None)
    }

    /// Keeps the log's place for a begun exchange, so the log stays in the order requests
    /// were made (a resumed recording asks again in that order).
    fn reserve(&self, req: &Request) -> Option<usize> {
        if self.off() {
            return None;
        }
        let secret = has_secret(req);
        let (request_body, request_body_base64) = if secret {
            (Some("[redacted]".into()), None)
        } else {
            text_or_base64(&req.body)
        };
        let mut log = self.log.borrow_mut();
        // Complete as it stands: a request still on its way when the recording ends stays
        // like this, and the recording must load.
        log.exchanges.push(Exchange {
            identity: if secret {
                Some("withheld".into())
            } else {
                crate::replay::identity(req, &[])
            },
            method: req.method.clone(),
            url: if secret {
                "[redacted]".into()
            } else {
                req.url.clone()
            },
            request_body,
            request_body_base64,
            error: Some(NOT_ANSWERED.into()),
            ..Exchange::default()
        });
        Some(log.exchanges.len() - 1)
    }

    /// [`Recording::log_exchange`] into `slot` (kept by [`Recording::reserve`]): `came` so many
    /// milliseconds late, in that look for answers.
    fn log_at(
        &self,
        req: &Request,
        r: Result<Response, NetError>,
        slot: Option<usize>,
        came: Option<(u64, u32)>,
    ) -> Result<Response, NetError> {
        let mut ex = match &r {
            Ok(resp) => Exchange::from_response(req, resp),
            Err(e) => {
                let (request_body, request_body_base64) = text_or_base64(&req.body);
                Exchange {
                    identity: None,
                    method: req.method.clone(),
                    url: req.url.clone(),
                    status: 0,
                    headers: Vec::new(),
                    body: None,
                    body_base64: None,
                    error: Some(e.to_string()),
                    request_body,
                    request_body_base64,
                    cache: crate::CacheUse::Network,
                    ms: None,
                    poll: 0,
                    painting: false,
                }
            }
        };
        if has_secret(req) {
            // The vault may have matched an encoded value. Do not copy the URL,
            // binary bytes or any derived selector into a saved recording.
            ex.identity = Some("withheld".into());
            ex.url = "[redacted]".into();
            ex.request_body = Some("[redacted]".into());
            ex.request_body_base64 = None;
        } else {
            ex.identity = crate::replay::identity(req, &ex.headers);
        }
        ex.painting = req.source.painting;
        ex.ms = came.map(|(ms, _)| ms);
        ex.poll = came.map_or(0, |(_, poll)| poll);
        let bytes = ex.body.as_ref().map_or(0, String::len)
            + ex.body_base64.as_ref().map_or(0, String::len);
        let total = self.body_bytes.get().saturating_add(bytes);
        if total > self.body_limit.get() {
            self.full.set(true);
            self.log.borrow_mut().truncated = true;
            return r;
        }
        self.body_bytes.set(total);
        let mut log = self.log.borrow_mut();
        let at = slot.unwrap_or(log.exchanges.len());
        if ex.identity.as_deref() == Some("withheld") {
            self.withheld.borrow_mut().insert(at, fingerprint(req));
        }
        match log.exchanges.get_mut(at) {
            Some(kept) => *kept = ex,
            None => log.exchanges.push(ex),
        }
        r
    }
}

impl<E: Env> Env for Recording<E> {
    fn wraps(&self) -> Option<&dyn Env> {
        Some(&self.inner)
    }

    /// The recorded steps say what time passed.
    fn uptime_ms(&self) -> Option<u64> {
        (!self.replaying()).then(|| self.inner.uptime_ms())?
    }

    fn fetch(&self, req: &Request) -> Result<Response, NetError> {
        if self.off() && !self.replaying() {
            return self.inner.fetch(req);
        }
        let serving = self.resume.borrow().as_ref().map(|r| r.serve);
        match serving {
            Some(true) => {
                let mut guard = self.resume.borrow_mut();
                let r = guard.as_mut().ok_or(NetError::ReplayMiss(String::new()))?;
                let i = self.take(r, req)?;
                return self.log.borrow().exchanges[i].response();
            }
            Some(false) => return self.inner.fetch(req),
            None => {}
        }
        let r = self.inner.fetch(req);
        self.log_exchange(req, r)
    }

    fn fetch_all(&self, reqs: &[Request]) -> Vec<Result<Response, NetError>> {
        if self.off() && !self.replaying() {
            return self.inner.fetch_all(reqs);
        }
        // Serving from a recording: each request finds its own answer.
        if self.resume.borrow().is_some() {
            return reqs.iter().map(|r| self.fetch(r)).collect();
        }
        let answers = self.inner.fetch_all(reqs);
        reqs.iter()
            .zip(answers)
            .map(|(req, r)| self.log_exchange(req, r))
            .collect()
    }

    /// Passed on while live; a resumed recording answers as late as when it was made.
    fn begin(&self, req: &Request, now_ms: u64) -> Option<crate::Begun> {
        if self.off() && !self.replaying() {
            return self.inner.begin(req, now_ms);
        }
        if let Some(r) = self.resume.borrow_mut().as_mut() {
            if !r.serve {
                return self.inner.begin(req, now_ms);
            }
            return Some(match self.take(r, req) {
                Ok(i) => self
                    .timeline
                    .borrow_mut()
                    .begin(&self.log.borrow().exchanges[i], now_ms),
                Err(e) => crate::Begun::Done(Err(e)),
            });
        }
        match self.inner.begin(req, now_ms)? {
            crate::Begun::Done(r) => Some(crate::Begun::Done(self.log_exchange(req, r))),
            crate::Begun::Ticket(t) => {
                let slot = self.reserve(req);
                self.begun
                    .borrow_mut()
                    .insert(t, (slot, req.clone(), now_ms));
                Some(crate::Begun::Ticket(t))
            }
        }
    }

    /// Logs each answer in its request's place, with how late it came on the page's clock.
    fn arrivals(&self, now_ms: u64, wait_ms: u64) -> crate::Arrivals {
        if self.replaying() {
            return self.timeline.borrow_mut().arrivals(now_ms, wait_ms);
        }
        // Answers of a resume that is over come first; the network is not waited for past them.
        self.timeline.borrow_mut().look(now_ms);
        let next = self.timeline.borrow().next_ms();
        let until_due = next.map_or(u64::MAX, |due| due.saturating_sub(now_ms));
        if until_due == 0 {
            return self.timeline.borrow_mut().due(now_ms, wait_ms);
        }
        let mut a = self.inner.arrivals(now_ms, wait_ms.min(until_due));
        if a.answers.is_empty() && next.is_some() {
            let waited = a.waited_ms;
            let mut timeline = self.timeline.borrow_mut();
            timeline.at(now_ms.saturating_add(waited));
            let mut rest = timeline.due(
                now_ms.saturating_add(waited),
                wait_ms.saturating_sub(waited),
            );
            rest.waited_ms += waited;
            return rest;
        }
        // Those of one look are given in the order of their requests, as every replay does.
        a.answers.sort_by_key(|(ticket, _)| *ticket);
        let at = now_ms.saturating_add(a.waited_ms);
        let poll = self.timeline.borrow_mut().at(at);
        for (ticket, r) in &mut a.answers {
            let Some((slot, req, began)) = self.begun.borrow_mut().remove(ticket) else {
                continue;
            };
            let answer = std::mem::replace(r, Err(NetError::Network(String::new())));
            *r = self.log_at(&req, answer, slot, Some((at.saturating_sub(began), poll)));
        }
        a
    }

    /// Passed on while live; a replay or a resumed recording serving its log sends nothing.
    fn preconnect(&self, req: &Request) {
        let serving = self.resume.borrow().as_ref().is_some_and(|r| r.serve);
        if !serving && !self.replaying() {
            self.inner.preconnect(req);
        }
    }

    fn stream(&self, call: &crate::StreamCall) -> Result<crate::StreamReply, NetError> {
        use crate::{Rt, StreamCall, StreamReply};
        if self.off() && !self.replaying() {
            return self.inner.stream(call);
        }
        let serving = self.resume.borrow().as_ref().map(|r| r.serve);
        match serving {
            Some(true) => {
                let mut guard = self.resume.borrow_mut();
                let r = guard.as_mut().ok_or(NetError::ReplayMiss(String::new()))?;
                let log = self.log.borrow();
                return r.realtime.call(&log.realtime, call);
            }
            Some(false) => return self.inner.stream(call),
            None => {}
        }
        let reply = self.inner.stream(call);
        let mut entries = Vec::new();
        match (call, &reply) {
            (
                StreamCall::Open { req, .. },
                Ok(StreamReply::Opened {
                    id,
                    status,
                    headers,
                }),
            ) => {
                entries.push(Rt::Open {
                    id: *id,
                    url: req.url.clone(),
                    status: *status,
                    headers: headers.clone(),
                    error: None,
                });
            }
            (StreamCall::Open { req, .. }, Err(e)) => entries.push(Rt::Open {
                id: 0,
                url: req.url.clone(),
                status: 0,
                headers: Vec::new(),
                error: Some(e.to_string()),
            }),
            (StreamCall::Send { id, req, .. }, Ok(_)) => {
                entries.push(Rt::sent(*id, &req.body, None));
            }
            (StreamCall::Close { id, code, .. }, Ok(_)) => entries.push(Rt::Close {
                id: *id,
                code: *code,
            }),
            (StreamCall::Poll { now, .. }, Ok(StreamReply::Events(events))) => {
                for (id, event) in events {
                    entries.push(Rt::Event {
                        id: *id,
                        at: *now,
                        event: event.clone(),
                    });
                }
            }
            _ => {}
        }
        let bytes: usize = entries
            .iter()
            .map(|e| match e {
                Rt::Event {
                    event: crate::StreamEvent::Text(t),
                    ..
                } => t.len(),
                Rt::Event {
                    event: crate::StreamEvent::Binary(b),
                    ..
                } => b.len(),
                Rt::Sent { text, base64, .. } => {
                    text.as_ref().map_or(0, String::len) + base64.as_ref().map_or(0, String::len)
                }
                _ => 0,
            })
            .sum();
        let total = self.body_bytes.get().saturating_add(bytes);
        if total > self.body_limit.get() {
            self.full.set(true);
            self.log.borrow_mut().truncated = true;
            return reply;
        }
        self.body_bytes.set(total);
        self.log.borrow_mut().realtime.extend(entries);
        reply
    }

    fn now_ms(&self) -> Result<u64, NetError> {
        if self.off() && !self.replaying() {
            return self.inner.now_ms();
        }
        if let Some(r) = self.resume.borrow_mut().as_mut() {
            if !r.serve {
                return self.inner.now_ms();
            }
            if let Some(&t) = self.log.borrow().clock.get(r.clock) {
                r.clock += 1;
                return Ok(t);
            }
            return Err(self.request_miss(r, "clock exhausted"));
        }
        let t = self.inner.now_ms()?;
        self.log.borrow_mut().clock.push(t);
        Ok(t)
    }

    fn random_u64(&self) -> Result<u64, NetError> {
        if self.off() && !self.replaying() {
            return self.inner.random_u64();
        }
        if let Some(r) = self.resume.borrow_mut().as_mut() {
            if !r.serve {
                return self.inner.random_u64();
            }
            if let Some(&v) = self.log.borrow().random.get(r.random) {
                r.random += 1;
                return Ok(v);
            }
            return Err(self.request_miss(r, "random exhausted"));
        }
        let v = self.inner.random_u64()?;
        self.log.borrow_mut().random.push(v);
        Ok(v)
    }

    fn recorder(&self) -> Option<&dyn Recorder> {
        Some(self)
    }

    fn preview(&self) -> Option<crate::Replay> {
        if !self.replaying() {
            self.inner.preview()
        } else {
            None
        }
    }

    fn profile(&self) -> crate::Profile {
        self.log.borrow().profile
    }
}

impl<E: Env> Recorder for Recording<E> {
    fn interrupt(&self) {
        // Re-running steps after a rewind: the recording comes back when it is cancelled.
        if let Some(r) = self.resume.borrow().as_ref()
            && r.rest.is_some()
        {
            let _ = self.request_miss(r, "the steps could not be run again to the end");
            return;
        }
        self.interrupted.set(!self.full.replace(true));
        let mut log = self.log.borrow_mut();
        log.truncated = true;
        log.complete = None;
    }

    fn pause(&self, paused: bool) {
        self.paused.set(paused);
    }

    fn truncated(&self) -> bool {
        self.full.get()
    }

    fn interrupted(&self) -> bool {
        self.interrupted.get()
    }

    fn window_loads(&self) -> bool {
        !self.no_window.get()
    }

    fn next_stops(&self) -> Option<crate::turns::Stops> {
        let resume = self.resume.borrow();
        let r = resume.as_ref()?;
        let log = self.log.borrow();
        let step = log.steps.get(r.checked)?;
        Some(if r.window {
            step.window_stops.clone()
        } else {
            step.stops.clone()
        })
    }

    fn window_loaded(&self, stops: crate::turns::Stops) {
        let mut resume = self.resume.borrow_mut();
        let mut log = self.log.borrow_mut();
        if let Some(r) = resume.as_mut() {
            if !r.window || self.divergence.borrow().is_some() {
                return;
            }
            if r.serve && !self.complete(r, &log) {
                return;
            }
            r.window = false;
            self.checked(&mut resume, &log);
        } else if !self.off() {
            let at = log.cursor();
            if let Some(last) = log.steps.last_mut() {
                last.at = at;
                last.window = true;
                last.window_stops = stops;
            }
        }
    }

    fn step(&self, mut step: Step) -> Option<usize> {
        self.no_window.set(false);
        if self.off() && !self.replaying() {
            return None;
        }
        let mut resume = self.resume.borrow_mut();
        if let Some(r) = resume.as_mut() {
            if self.divergence.borrow().is_some() {
                return None;
            }
            let i = r.checked;
            let log = self.log.borrow();
            if r.window {
                let _ = self.request_miss(r, "the window it opened did not load");
                return None;
            }
            let window = log.steps[i].window;
            if r.serve && !window && !self.complete(r, &log) {
                return None;
            }
            if let Some(want) = log.steps.get(i) {
                let d = if want.action != step.action {
                    Some((Kind::Action, "the action differs".into()))
                } else if want.hash != step.hash {
                    // Which parts differ, when the recording has them.
                    let parts: Vec<&str> = want
                        .parts
                        .iter()
                        .filter(|(k, v)| step.parts.iter().any(|(k2, v2)| k2 == k && v2 != v))
                        .map(|(k, _)| k.as_str())
                        .collect();
                    let detail = if parts.is_empty() {
                        "the page differs".to_string()
                    } else {
                        format!("the page differs ({})", parts.join(", "))
                    };
                    Some((Kind::Page, detail))
                } else {
                    None
                };
                if let Some((kind, detail)) = d {
                    let page = kind == Kind::Page;
                    let d = Divergence {
                        step: i,
                        action: if page {
                            want.action.clone()
                        } else {
                            "action".into()
                        },
                        kind,
                        detail,
                        expected: page.then(|| want.view.clone()),
                        actual: page.then(|| step.view.clone()),
                    };
                    self.diverge(d);
                    return None;
                }
            }
            self.no_window.set(!window);
            if window {
                r.window = true;
            } else {
                self.checked(&mut resume, &log);
            }
            return Some(i);
        }
        drop(resume);
        let mut log = self.log.borrow_mut();
        step.at = log.cursor();
        let gone = self.let_go.take();
        if let Some(last) = log.steps.last_mut() {
            last.closed.extend(gone);
        }
        log.steps.push(step);
        Some(log.steps.len() - 1)
    }

    fn closed(&self, tab: usize, now: bool) {
        if self.off() || self.resume.borrow().is_some() {
            return;
        }
        if !now {
            self.let_go.borrow_mut().push(tab);
        } else if let Some(last) = self.log.borrow_mut().steps.last_mut() {
            last.closed.push(tab);
        }
    }

    fn steps(&self) -> Vec<Step> {
        self.log.borrow().steps.clone()
    }

    fn cost(&self, cost: crate::Cost) {
        if self.off() || self.resume.borrow().is_some() {
            return;
        }
        if let Some(last) = self.log.borrow_mut().steps.last_mut() {
            last.cost = Some(cost);
        }
    }

    fn checks(&self, checks: Vec<String>) {
        if self.off() || self.resume.borrow().is_some() {
            return;
        }
        if let Some(last) = self.log.borrow_mut().steps.last_mut() {
            last.checks.extend(checks);
        }
    }

    fn len(&self) -> usize {
        self.log.borrow().steps.len()
    }

    fn rewind(&self, k: usize) -> Result<(), String> {
        self.cancel();
        self.let_go.borrow_mut().clear();
        self.log.borrow_mut().finish();
        self.start(k, true, true)
    }

    fn cancel(&self) {
        Recording::cancel(self);
    }

    fn refused(&self, req: &Request, why: &str) {
        if !self.off() && self.resume.borrow().is_none() {
            let _ = self.log_exchange(req, Err(NetError::Blocked(why.to_string())));
        }
    }

    fn refused_stream(&self, call: &crate::StreamCall, why: &str) {
        use crate::{Rt, StreamCall};
        if self.off() || self.resume.borrow().is_some() {
            return;
        }
        let entry = match call {
            StreamCall::Open { req, .. } => Rt::Open {
                id: 0,
                url: req.url.clone(),
                status: 0,
                headers: Vec::new(),
                error: Some(NetError::Blocked(why.to_string()).to_string()),
            },
            StreamCall::Send { id, req, .. } => Rt::sent(*id, &req.body, Some(why.to_string())),
            _ => return,
        };
        self.log.borrow_mut().realtime.push(entry);
    }

    fn divergence(&self) -> Option<Divergence> {
        self.divergence.borrow().clone()
    }

    fn replaying(&self) -> bool {
        self.resume.borrow().as_ref().is_some_and(|r| r.serve)
    }
}

#[cfg(test)]
mod steps_tests {
    use super::*;
    use crate::Replay;

    #[test]
    fn a_recorded_error_is_the_error_it_was() {
        use std::time::Duration;
        for e in [
            NetError::Network("refused".into()),
            NetError::Tls("expired".into()),
            NetError::Timeout(Duration::from_secs(5)),
            NetError::Timeout(Duration::from_millis(1500)),
            NetError::TooLarge(7),
            NetError::Io("denied".into()),
            NetError::NoSuchFile("/a".into()),
            NetError::ReplayMiss("x".into()),
            NetError::Blocked("private".into()),
            NetError::Converter("failed".into()),
            NetError::NoSecret("secret://x".into()),
        ] {
            assert_eq!(recorded_error(&e.to_string()), e);
        }
        let unknown = recorded_error("timed out after a while");
        assert!(matches!(unknown, NetError::Network(_)));
    }

    #[test]
    fn interrupted_save_preserves_the_previous_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        std::fs::write(&path, "previous").unwrap();
        let rec = Recording::new(Replay::new(site()));
        rec.interrupt();
        assert!(rec.save(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"previous");
    }

    #[test]
    fn encoded_limit_includes_redaction_escaping_and_newline() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        let rec = Recording::new(Replay::new(site()));
        let mut edited = step("click e1", "hash");
        edited.input = serde_json::json!({"values": ["a\"b", "\n"]});
        edited.view = "a\"b".into();
        rec.step(edited);
        rec.redact(["a\"b".into()]);
        let log = rec.log();
        assert_eq!(log.steps[0].input["values"][0], "[redacted]");
        assert_eq!(log.steps[0].view, "[redacted]");
        let size = serde_json::to_vec(&log).unwrap().len() + 1;
        std::fs::write(&path, "previous").unwrap();
        let err = rec.save_with_limit(&path, size - 1).unwrap_err();
        assert!(err.to_string().contains("encoded recording exceeds"));
        assert_eq!(std::fs::read(&path).unwrap(), b"previous");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        rec.save_with_limit(&path, size).unwrap();
        assert_eq!(std::fs::read(&path).unwrap().len(), size);
        assert_eq!(Log::load(&path).unwrap(), log);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
            let link = dir.path().join("link");
            std::os::unix::fs::symlink(&path, &link).unwrap();
            assert!(rec.save(link).is_err());
        }
    }

    /// What a server echoes of a secret is out of the log in each spelling, also in a body
    /// that is no text.
    #[test]
    fn an_echoed_secret_is_out_of_the_log() {
        use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
        let secret = "hunter2/ü &x";
        let mut binary = vec![0u8, 255, 1];
        binary.extend_from_slice(secret.as_bytes());
        binary.push(0);
        let mut log = site();
        log.exchanges[0].body = Some(format!(
            "{secret} {} {} {}",
            STANDARD.encode(format!("ada:{secret}")),
            URL_SAFE_NO_PAD.encode(secret),
            "hunter2%2F%C3%BC%20%26x",
        ));
        log.exchanges[1].body = None;
        log.exchanges[1].body_base64 = Some(STANDARD.encode(&binary));
        let log = Recording::<Replay>::snapshot(log, &[secret.into()]);
        let text = log.exchanges[0].body.clone().unwrap();
        for part in ["hunter2", "aHVudGVy", "dW50ZXIy", "odW50"] {
            assert!(!text.contains(part), "{part} in {text}");
        }
        let kept = STANDARD
            .decode(log.exchanges[1].body_base64.clone().unwrap())
            .unwrap();
        assert_eq!(kept.len(), binary.len());
        assert!(memchr::memmem::find(&kept, b"hunter2").is_none());
        assert_eq!(kept[..3], binary[..3]);
    }

    fn site() -> Log {
        let page = |url: &str, body: &str| Exchange {
            method: "GET".into(),
            url: url.into(),
            status: 200,
            body: Some(body.into()),
            ..Exchange::default()
        };
        Log {
            exchanges: vec![
                page("https://a.test/", "one"),
                page("https://a.test/2", "two"),
            ],
            clock: (0..10).collect(),
            random: (0..10).collect(),
            ..Log::default()
        }
    }

    fn step(action: &str, hash: &str) -> Step {
        Step {
            action: action.into(),
            hash: hash.into(),
            view: format!("view {hash}"),
            ..Step::default()
        }
    }

    /// Records a two-step episode over a replay of `site()`.
    fn recorded() -> Log {
        let rec = Recording::new(Replay::new(site()));
        rec.fetch(&Request::get("https://a.test/")).unwrap();
        rec.now_ms().unwrap();
        rec.step(step("open https://a.test/", "h0"));
        rec.fetch(&Request::get("https://a.test/2")).unwrap();
        rec.random_u64().unwrap();
        rec.step(step("click e1", "h1"));
        rec.log()
    }

    /// A window's requests belong to the step that opened it, and are served with it. A step
    /// that opened none when it was recorded opens none when it is re-run.
    #[test]
    fn a_window_loads_with_its_step() {
        let mut two = site();
        two.exchanges.truncate(2);
        let rec = Recording::new(Replay::new(two));
        rec.fetch(&Request::get("https://a.test/")).unwrap();
        rec.step(step("open https://a.test/", "h0"));
        assert!(rec.window_loads());
        rec.step(step("click e1", "h1"));
        rec.fetch(&Request::get("https://a.test/2")).unwrap();
        rec.window_loaded(Vec::new());
        let log = rec.log();
        assert_eq!(log.steps[1].at.exchanges, 2);
        for upto in [0, 1] {
            let r = Recording::resume(log.clone(), upto, Nothing, true).unwrap();
            r.fetch(&Request::get("https://a.test/")).unwrap();
            r.step(step("open https://a.test/", "h0"));
            assert!(!r.window_loads());
            if upto == 1 {
                r.step(step("click e1", "h1"));
                assert!(r.window_loads() && r.replaying());
                r.fetch(&Request::get("https://a.test/2")).unwrap();
                r.window_loaded(Vec::new());
            }
            assert!(!r.replaying() && r.divergence().is_none());
        }
        let r = Recording::resume(log, 1, Nothing, true).unwrap();
        r.fetch(&Request::get("https://a.test/")).unwrap();
        r.step(step("open https://a.test/", "h0"));
        r.step(step("click e1", "h1"));
        r.window_loaded(Vec::new());
        assert!(r.divergence().is_some());
    }

    #[test]
    fn header_variants_are_not_interchangeable() {
        let mut fixture = site();
        fixture.exchanges[0]
            .headers
            .push(("vary".into(), "Accept-Language".into()));
        let mut req = Request::get("https://a.test/");
        req.headers.push(("Accept-Language".into(), "en".into()));
        let rec = Recording::new(Replay::new(fixture));
        rec.fetch(&req).unwrap();
        rec.step(step("open", "h"));
        let log = rec.log();
        for name in ["accept-language", "accept", "content-type"] {
            let r = Recording::resume(log.clone(), 0, Nothing, true).unwrap();
            let mut changed = req.clone();
            changed.headers.push((name.into(), "private-marker".into()));
            assert!(r.fetch(&changed).is_err(), "{name}");
            assert!(!r.divergence().unwrap().detail.contains("private-marker"));
        }
    }

    #[test]
    fn removing_an_entire_step_does_not_finalize_a_prefix() {
        let mut log = recorded();
        log.steps.pop();
        log.exchanges.pop();
        log.random.clear();
        assert!(Recording::resume(log, 0, Nothing, true).is_err());
    }

    #[test]
    fn source_identity_is_exact_and_private() {
        let mut req = Request::get("https://a.test/");
        req.source.origin = "https://private-marker.test".into();
        req.source.destination = "fetch".into();
        req.source.frame = 2;
        req.source.generation = 3;
        let rec = Recording::new(Replay::new(site()));
        rec.fetch(&req).unwrap();
        rec.step(step("open", "h"));
        let log = rec.log();
        assert!(
            !serde_json::to_string(&log)
                .unwrap()
                .contains("private-marker")
        );
        for field in 0..4 {
            let mut changed = req.clone();
            match field {
                0 => changed.source.origin.clear(),
                1 => changed.source.frame += 1,
                2 => changed.source.generation += 1,
                _ => changed.source.destination = "xhr".into(),
            }
            let r = Recording::resume(log.clone(), 0, Nothing, true).unwrap();
            assert!(r.fetch(&changed).is_err());
            assert_eq!(
                r.divergence().unwrap().detail,
                "GET https://a.test/: the request context or headers is not the recorded one"
            );
        }
    }

    #[test]
    fn labelled_binary_requests_never_persist_secret_material() {
        let rec = Recording::new(Replay::new(site()));
        let mut req = Request::get("https://a.test/");
        req.labels.push("secret:private-marker".into());
        req.body = b"\xffprivate-marker".to_vec();
        rec.fetch(&req).unwrap();
        rec.step(step("open", "h"));
        let log = rec.log();
        assert!(log.exchanges[0].request_body_base64.is_none());
        assert_eq!(log.exchanges[0].identity.as_deref(), Some("withheld"));
        assert!(
            !serde_json::to_string(&log)
                .unwrap()
                .contains("private-marker")
        );
        assert!(Recording::resume(log, 0, Nothing, true).is_err());
    }

    #[test]
    fn insufficient_identity_fails_before_playback() {
        let mut log = recorded();
        log.exchanges[0].identity = Some("private-marker".into());
        assert!(
            matches!(Recording::resume(log, 1, Nothing, true),Err(e) if !e.contains("private-marker"))
        );
    }

    /// What the recorder writes, it reads: a request that sent a header its response varies
    /// on (Next.js `RSC`, `X-Requested-With`, and `*`), and one still on its way at the end.
    #[test]
    fn varied_headers_and_pending_requests_replay() {
        struct Pending;
        impl Env for Pending {
            fn fetch(&self, _: &Request) -> Result<Response, NetError> {
                Ok(Response {
                    status: 200,
                    headers: vec![("vary".into(), "RSC, X-Requested-With, *".into())],
                    body: b"flight".to_vec(),
                    cache: crate::CacheUse::Network,
                })
            }
            fn now_ms(&self) -> Result<u64, NetError> {
                Ok(1000)
            }
            fn random_u64(&self) -> Result<u64, NetError> {
                Ok(7)
            }
            fn begin(&self, _: &Request, _: u64) -> Option<crate::Begun> {
                Some(crate::Begun::Ticket(1))
            }
        }
        let mut rsc = Request::get("https://a.test/page?_rsc=1");
        rsc.headers.push(("RSC".into(), "1".into()));
        let rec = Recording::new(Pending);
        assert_eq!(rec.fetch(&rsc).unwrap().body, b"flight");
        let mut late = Request::get("https://a.test/late");
        late.method = "POST".into();
        late.body = b"sent".to_vec();
        assert!(matches!(
            rec.begin(&late, 1000),
            Some(crate::Begun::Ticket(1))
        ));
        rec.step(step("open https://a.test/", "h0"));
        let log = rec.log();
        assert_eq!(log.exchanges.len(), 2);
        let r = Recording::resume(log, 0, Nothing, true).unwrap();
        assert_eq!(r.fetch(&rsc).unwrap().body, b"flight");
        // The request that had no answer has none in the replay: it stays on its way.
        assert!(matches!(
            r.begin(&late, 1000),
            Some(crate::Begun::Ticket(_))
        ));
        assert!(r.arrivals(1000, 5000).answers.is_empty());
        assert!(r.divergence().is_none());
        // The same request without the header is another one.
        let r = Recording::resume(rec.log(), 0, Nothing, true).unwrap();
        assert!(
            r.fetch(&Request::get("https://a.test/page?_rsc=1"))
                .is_err()
        );
    }

    #[test]
    fn posts_find_their_answer_in_any_order_and_stop_on_a_difference() {
        for count in [10, 1000] {
            let mut post = Request::get("https://a.test/?x=1&x=2");
            post.method = "POST".into();
            let mut log = recorded();
            log.steps.truncate(1);
            log.steps[0].at.exchanges = count;
            log.exchanges = (0..count)
                .map(|i| Exchange {
                    identity: crate::replay::identity(&post, &[]),
                    method: post.method.clone(),
                    url: post.url.clone(),
                    status: 200,
                    request_body: Some(format!("payload-{i}")),
                    body: Some(i.to_string()),
                    ..Exchange::default()
                })
                .collect();
            log.finish();
            let r = Recording::resume(log.clone(), 0, Nothing, true).unwrap();
            for i in (0..count).rev() {
                post.body = format!("payload-{i}").into_bytes();
                assert_eq!(r.fetch(&post).unwrap().body, i.to_string().as_bytes());
            }
            r.step(step("open https://a.test/", "h0"));
            assert!(r.divergence().is_none());
            r.rewind(0).unwrap();
            post.body = b"payload-x".to_vec();
            assert!(r.fetch(&post).is_err());
            let d = r.divergence().unwrap();
            assert_eq!(
                d.detail,
                "POST https://a.test/: the request body is not the recorded one"
            );
            assert!(!d.to_string().contains("x=1"), "queries may be private");
            assert!(r.fetch(&post).is_err());
            r.step(step("open https://a.test/", "h0"));
            assert!(r.replaying());
        }
    }

    #[test]
    fn offline_replay_never_borrows_live_entropy_or_time() {
        let r = Recording::resume(recorded(), 0, Nothing, true).unwrap();
        assert_eq!(r.now_ms().unwrap(), 0);
        assert!(r.now_ms().is_err());
        assert!(r.random_u64().is_err());
        assert!(r.divergence().unwrap().detail.ends_with("clock exhausted"));
    }

    #[test]
    fn binary_bodies_and_ordered_queries_are_exact() {
        let mut req = Request::get("https://shop.test/?a=1&a=2");
        req.method = "POST".into();
        req.body = vec![255, 0];
        let mut ex = Exchange {
            method: req.method.clone(),
            url: req.url.clone(),
            request_body_base64: Some("/wA=".into()),
            ..Exchange::default()
        };
        assert!(ex.check_request(&req).is_ok());
        req.url = "https://shop.test/?a=2&a=1".into();
        assert_eq!(ex.check_request(&req), Err("URL"));
        req.url.clone_from(&ex.url);
        req.body.push(1);
        assert_eq!(ex.check_request(&req), Err("request body"));
        ex.method = "PUT".into();
        assert_eq!(ex.check_request(&req), Err("method"));
    }

    /// A recording leaves the values of credential parameters out: any value fits there, and
    /// nothing else may differ. A request with a vault secret is left out whole: none fits.
    #[test]
    fn a_left_out_credential_fits_any_value() {
        let mut req = Request::get("https://a.test/in?sid=T0kenValue456789&a=1");
        req.method = "POST".into();
        req.body = b"password=hunter22&user=ada".to_vec();
        let mut ex = Exchange {
            method: "POST".into(),
            url: "https://a.test/in?sid=[redacted]&a=1".into(),
            request_body: Some("password=[redacted]&user=ada".into()),
            ..Exchange::default()
        };
        assert_eq!(ex.check_request(&req), Ok(()));
        req.body = b"password=hunter22&user=eve".to_vec();
        assert_eq!(ex.check_request(&req), Err("request body"));
        req.url = "https://a.test/in?sid=T0kenValue456789&a=2".into();
        assert_eq!(ex.check_request(&req), Err("URL"));
        ex.request_body = Some("[redacted]".into());
        req.url.clone_from(&ex.url);
        assert_eq!(ex.check_request(&req), Err("request body"));
        ex.url = "[redacted]".into();
        req.url = "[redacted]".into();
        assert_eq!(ex.check_request(&req), Err("URL"));
    }

    #[test]
    fn requests_cannot_cross_step_boundaries() {
        let r = Recording::resume(recorded(), 1, Nothing, true).unwrap();
        r.step(step("open https://a.test/", "h0"));
        assert_eq!(
            r.divergence().unwrap().detail,
            "GET https://a.test/ was not made"
        );
        let r = Recording::resume(recorded(), 1, Nothing, true).unwrap();
        r.fetch(&Request::get("https://a.test/")).unwrap();
        assert!(r.fetch(&Request::get("https://a.test/2")).is_err());
        assert_eq!(
            r.divergence().unwrap().detail,
            "GET https://a.test/2 is not in the recording"
        );
    }

    #[test]
    fn steps_mark_the_streams() {
        let log = recorded();
        assert_eq!(log.steps.len(), 2);
        assert_eq!(
            log.steps[0].at,
            Cursor {
                exchanges: 1,
                clock: 1,
                random: 0,
                realtime: 0
            }
        );
        assert_eq!(
            log.steps[1].at,
            Cursor {
                exchanges: 2,
                clock: 1,
                random: 1,
                realtime: 0
            }
        );
        // Old files (no steps) still load.
        let old: Log = serde_json::from_str(
            r#"{"version":1,"user_agent":"x","exchanges":[],"clock":[],"random":[]}"#,
        )
        .unwrap();
        assert!(old.steps.is_empty());
    }

    struct Nothing;
    impl Env for Nothing {
        fn fetch(&self, _: &Request) -> Result<Response, NetError> {
            panic!("no egress while serving")
        }
        fn now_ms(&self) -> Result<u64, NetError> {
            Ok(1000)
        }
        fn random_u64(&self) -> Result<u64, NetError> {
            Ok(7)
        }
    }

    #[test]
    fn resuming_and_rewinding_keep_the_original_buffers() {
        let log = recorded();
        let body = log.exchanges[0].body.as_ref().unwrap().as_ptr();
        let view = log.steps[0].view.as_ptr();
        let r = Recording::resume(log, 1, Nothing, true).unwrap();
        r.fetch(&Request::get("https://a.test/")).unwrap();
        r.step(step("open https://a.test/", "h0"));
        r.rewind(0).unwrap();
        let kept = r.log.borrow();
        assert_eq!(kept.exchanges[0].body.as_ref().unwrap().as_ptr(), body);
        assert_eq!(kept.steps[0].view.as_ptr(), view);
        assert_eq!(kept.complete, Some(kept.counts()));
    }

    #[test]
    fn requests_after_the_last_step_stay_and_hinder_no_replay() {
        let r = Recording::new(crate::Replay::new(recorded()));
        r.fetch(&Request::get("https://a.test/")).unwrap();
        r.step(step("open https://a.test/", "h0"));
        r.fetch(&Request::get("https://a.test/2")).unwrap();
        let log = r.log();
        assert_eq!(log.exchanges.len(), 2);
        // A step back and its end by the user leave them there.
        r.rewind(0).unwrap();
        r.cancel();
        assert_eq!(r.log(), log);
        let again = Recording::resume(log, 0, Nothing, true).unwrap();
        again.fetch(&Request::get("https://a.test/")).unwrap();
        again.step(step("open https://a.test/", "h0"));
        assert!(again.divergence().is_none() && !again.replaying());
    }

    #[test]
    fn resume_serves_checks_then_records() {
        let r = Recording::resume(recorded(), 1, Nothing, true).unwrap();
        assert!(r.replaying());
        assert_eq!(
            r.fetch(&Request::get("https://a.test/")).unwrap().body,
            b"one"
        );
        assert_eq!(r.now_ms().unwrap(), 0);
        r.step(step("open https://a.test/", "h0"));
        r.fetch(&Request::get("https://a.test/2")).unwrap();
        r.step(step("click e1", "h1"));
        assert!(r.divergence().is_none());
        assert!(!r.replaying(), "all steps re-run: recording on");
        assert_eq!(r.now_ms().unwrap(), 1000, "live after the last step");
        r.step(step("click e2", "h2"));
        assert_eq!(r.len(), 3);
    }

    #[test]
    fn a_paused_recording_keeps_nothing() {
        let r = Recording::new(Nothing);
        r.now_ms().unwrap();
        let before = r.log();
        r.pause(true);
        assert_eq!(r.now_ms().unwrap(), 1000);
        assert_eq!(r.random_u64().unwrap(), 7);
        r.step(step("click e1", "h1"));
        r.pause(false);
        assert_eq!(r.log(), before, "a lookahead leaves no trace");
        r.random_u64().unwrap();
        assert_eq!(r.log().random, [7]);
    }

    #[test]
    fn divergences_name_step_and_kind() {
        // A different page.
        let r = Recording::resume(recorded(), 1, Nothing, true).unwrap();
        r.fetch(&Request::get("https://a.test/")).unwrap();
        r.step(step("open https://a.test/", "XX"));
        let d = r.divergence().unwrap();
        assert_eq!((d.step, d.kind), (0, Kind::Page));
        assert_eq!(d.diff(), ["- view h0", "+ view XX"]);
        // A request the recording lacks.
        let r = Recording::resume(recorded(), 1, Nothing, true).unwrap();
        r.fetch(&Request::get("https://a.test/")).unwrap();
        r.step(step("open https://a.test/", "h0"));
        assert!(r.fetch(&Request::get("https://a.test/new")).is_err());
        let d = r.divergence().unwrap();
        assert_eq!((d.step, d.kind), (1, Kind::Request));
        assert_eq!(d.detail, "GET https://a.test/new is not in the recording");
        // A different action.
        let r = Recording::resume(recorded(), 1, Nothing, true).unwrap();
        r.fetch(&Request::get("https://a.test/")).unwrap();
        r.step(step("open https://a.test/", "h0"));
        r.fetch(&Request::get("https://a.test/2")).unwrap();
        r.step(step("click e9", "h1"));
        assert_eq!(r.divergence().unwrap().kind, Kind::Action);
    }

    #[test]
    fn rewind_cuts_and_cancel_keeps_checked_steps() {
        let r = Recording::new(Replay::new(site()));
        *r.log.borrow_mut() = recorded();
        r.rewind(0).unwrap();
        assert_eq!(r.len(), 1, "later steps are gone");
        assert_eq!(r.log().exchanges.len(), 1);
        r.fetch(&Request::get("https://a.test/")).unwrap();
        r.step(step("open https://a.test/", "h0"));
        assert!(!r.replaying());
        assert!(r.rewind(5).unwrap_err().contains("steps 0 to 0"));
        // A failed resume, cancelled: back to recording.
        let r = Recording::resume(recorded(), 1, Replay::new(site()), true).unwrap();
        r.fetch(&Request::get("https://a.test/")).unwrap();
        r.step(step("open https://a.test/", "h0"));
        r.cancel();
        assert!(!r.replaying());
        assert_eq!(r.len(), 1);
    }

    #[test]
    fn a_cancelled_rewind_gives_the_recording_back() {
        let r = Recording::new(Replay::new(site()));
        *r.log.borrow_mut() = recorded();
        let before = r.log();
        r.rewind(0).unwrap();
        assert!(r.fetch(&Request::get("https://a.test/else")).is_err());
        r.cancel();
        assert!(!r.replaying());
        assert_eq!(r.log().steps, before.steps);
        assert_eq!(r.log().exchanges, before.exchanges);
        assert!(r.log().validate().is_ok());
    }

    /// Two answers in one millisecond, the later request's first: the page looked twice.
    #[test]
    fn a_millisecond_keeps_its_order() {
        let entry = |path: &str, poll| Exchange {
            method: "GET".into(),
            url: format!("https://a.test/{path}"),
            status: 200,
            body: Some(path.into()),
            ms: Some(5),
            poll,
            ..Exchange::default()
        };
        let r = Recording::new(Replay::new(Log {
            exchanges: vec![entry("a", 2), entry("b", 0), entry("c", 1)],
            ..Log::default()
        }));
        let play = |r: &Recording<Replay>, wait| {
            for path in ["a", "b", "c"] {
                r.begin(&Request::get(format!("https://a.test/{path}")), 0);
            }
            let mut came = Vec::new();
            for (now, wait) in [(0, 0), (0, wait), (5, 0), (5, 9), (5, 0)] {
                let a = r.arrivals(now, wait);
                let bodies = a.answers.into_iter().map(|(_, r)| r.unwrap().body);
                came.push(bodies.collect::<Vec<_>>().concat());
            }
            r.step(step("open", "h"));
            came
        };
        // Whether the wait ends in that millisecond or later.
        for wait in [5, 9] {
            assert_eq!(play(&r, wait), [&b""[..], b"b", b"c", b"a", b""]);
            r.rewind(0).unwrap();
        }
    }

    /// Answers come live one by one, in another order than the requests; a resume gives them
    /// in that order and as late, and keeps those that come after its last step.
    #[test]
    fn answers_come_as_late_as_they_were_recorded() {
        let ask = |r: &Recording<Replay>, path: &str, now| match r
            .begin(&Request::get(format!("https://a.test/{path}")), now)
        {
            Some(crate::Begun::Ticket(t)) => t,
            other => panic!("{path}: {other:?}"),
        };
        let entry = |path: &str, ms| Exchange {
            method: "GET".into(),
            url: format!("https://a.test/{path}"),
            status: 200,
            body: Some(path.into()),
            ms: Some(ms),
            ..Exchange::default()
        };
        let live = Replay::new(Log {
            exchanges: vec![
                entry("a", 30),
                entry("b", 10),
                entry("c", 30),
                entry("now", 0),
                entry("late", 500),
            ],
            ..Log::default()
        });
        let r = Recording::new(live);
        let play = |r: &Recording<Replay>| {
            let mut names = std::collections::HashMap::new();
            for path in ["a", "b", "c", "now", "late"] {
                names.insert(ask(r, path, 100), path);
            }
            let mut came = Vec::new();
            let mut now = 100;
            for _ in 0..3 {
                let a = r.arrivals(now, 200);
                now += a.waited_ms;
                came.extend(a.answers.iter().map(|(t, _)| (names[t], now)));
            }
            r.step(step("open", "h"));
            let a = r.arrivals(now, 1000);
            came.extend(a.answers.iter().map(|(t, _)| (names[t], now + a.waited_ms)));
            came
        };
        let first = play(&r);
        assert_eq!(
            first,
            [
                ("now", 100),
                ("b", 110),
                ("a", 130),
                ("c", 130),
                ("late", 600)
            ]
        );
        r.rewind(0).unwrap();
        assert_eq!(play(&r), first);
        assert!(r.divergence().is_none() && !r.replaying());
    }

    #[test]
    fn a_refused_request_is_refused_again_in_the_same_words() {
        let r = Recording::new(Replay::new(site()));
        let req = Request::get("https://other.test/x");
        r.refused(&req, "not in the allowed sites");
        let open = crate::StreamCall::Open {
            req: Request::get("wss://other.test/"),
            kind: crate::StreamKind::WebSocket,
        };
        r.refused_stream(&open, "no sockets");
        r.step(step("open", "h"));
        r.rewind(0).unwrap();
        assert_eq!(
            r.fetch(&req).unwrap_err().to_string(),
            "blocked: not in the allowed sites"
        );
        assert_eq!(
            r.stream(&open).unwrap_err().to_string(),
            "blocked: no sockets"
        );
        r.step(step("open", "h"));
        assert!(r.divergence().is_none() && !r.replaying());
    }

    /// The file never holds a request with a secret; the session itself can go back past it.
    #[test]
    fn a_session_resets_past_a_typed_secret() {
        let mut log = site();
        log.exchanges[0].method = "POST".into();
        let r = Recording::new(Replay::new(log));
        let mut req = Request::get("https://a.test/");
        req.method = "POST".into();
        req.body = b"password=hunter2".to_vec();
        req.labels.push("secret:shop".into());
        r.fetch(&req).unwrap();
        r.step(step("click e3", "h"));
        r.rewind(0).unwrap();
        r.fetch(&req).unwrap();
        r.step(step("click e3", "h"));
        assert!(r.divergence().is_none());
        r.rewind(0).unwrap();
        req.body = b"password=hunter3".to_vec();
        assert!(r.fetch(&req).is_err());
        let d = r.divergence().unwrap().to_string();
        assert!(d.contains("a request with a secret is not in the recording"));
        assert!(!serde_json::to_string(&r.log()).unwrap().contains("hunter"));
    }

    /// P-08: cookie values a server set do not reach a saved recording; the cookie,
    /// its name and attributes do.
    #[test]
    fn cookie_values_are_not_recorded() {
        let mut log = site();
        log.exchanges[0].headers.push((
            "set-cookie".into(),
            "sid=s3cr3t-session; Path=/; HttpOnly".into(),
        ));
        log.exchanges[0]
            .headers
            .push(("Set-Cookie".into(), "theme=dark".into()));
        log.exchanges[0]
            .headers
            .push(("Set-Cookie".into(), "tok=abc; HTTPONLY".into()));
        let rec = Recording::new(crate::Replay::new(log));
        let _ = rec.fetch(&Request::get("https://a.test/"));
        let saved = serde_json::to_string(&rec.log()).unwrap_or_default();
        assert!(!saved.contains("s3cr3t-session"), "{saved}");
        assert!(
            saved.contains("sid=pageon-redacted; Path=/; HttpOnly"),
            "{saved}"
        );
        assert!(
            saved.contains("theme=dark"),
            "script-visible cookies stay: {saved}"
        );
        assert!(saved.contains("tok=pageon-redacted; HTTPONLY"), "{saved}");
    }

    /// Scripts and styles are recorded as they came (a replay runs them exactly); credential
    /// parameters in a page's text are redacted.
    #[test]
    fn code_is_recorded_as_it_came() {
        let js = "e7=1;this.initializeSessionAttributes=function(e){};u='/r?token=abcdef123456'";
        let mut log = site();
        log.exchanges[0].body = Some("<a href='/r?token=abcdef123456'>x</a>".into());
        log.exchanges[1].body = Some(js.into());
        log.exchanges[1].headers.push((
            "Content-Type".into(),
            "text/javascript; charset=utf-8".into(),
        ));
        let rec = Recording::new(crate::Replay::new(log));
        let _ = rec.fetch(&Request::get("https://a.test/"));
        let _ = rec.fetch(&Request::get("https://a.test/2"));
        let saved = rec.log();
        assert_eq!(
            saved.exchanges[0].body.as_deref(),
            Some("<a href='/r?token=[redacted]'>x</a>")
        );
        assert_eq!(saved.exchanges[1].body.as_deref(), Some(js));
    }

    /// An in-memory recording stops for good past its body limit.
    #[test]
    fn a_body_limit_stops_the_recording() {
        let rec = Recording::new(crate::Replay::new(site())).with_body_limit(2);
        let _ = rec.fetch(&Request::get("https://a.test/"));
        assert!(rec.truncated());
        rec.pause(false);
        let _ = rec.fetch(&Request::get("https://a.test/2"));
        let log = rec.log();
        assert!(log.truncated && log.exchanges.is_empty(), "{log:?}");
    }
}
