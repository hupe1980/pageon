//! The broker: pages run in a caged content process. The broker keeps the network, the
//! clock, randomness, secrets and policy (its `Env`), and serves them to the content process
//! over the content process's standard input and output.

use std::fmt;
use std::io::{self, BufReader, Write};
use std::path::PathBuf;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use pageon_env::Env;
use procage::policy::{AbsPath, Access, Base, Exec, FsRule, FsTarget, Network, Policy};
use procage::{Cage, CageOptions, Child};
use serde::de::DeserializeOwned;

use crate::protocol::{self, EnvCall, EnvReply, FromContent, Op, ToContent};
use crate::{Action, ActionError, Budget, Dump, LoadError, LoadOptions, Outcome, StorageState};

mod broker;
mod lookahead;
mod remote;
mod renderer;
mod stop;
mod tabs;

pub(crate) use broker::*;
pub use lookahead::*;
pub use remote::*;
pub(crate) use renderer::*;
pub use stop::*;

/// Elapsed time on the host from entry to [`Sandbox::new`] through a valid greeting.
/// These consecutive intervals include scheduling delays and exclude page loading.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SandboxStartup {
    /// Resolve the program, prepare the policy and cage, and build the command.
    pub prepare: Duration,
    /// Time inside the cage's process launch call.
    pub spawn: Duration,
    /// Set up the broker and receive the renderer's protocol greeting.
    pub handshake: Duration,
}

impl SandboxStartup {
    /// Time until the sandbox was ready for commands.
    pub fn total(self) -> Duration {
        self.prepare + self.spawn + self.handshake
    }
}

/// A required Linux cgroup v2 memory budget shared by the renderer and its forks.
/// The broker and other sandbox instances are outside this group.
#[derive(Debug, Clone)]
pub struct RunMemoryLimit {
    /// An empty, delegated parent. Relative paths start at the host's cgroup.
    pub cgroup: PathBuf,
    /// Positive limit in mebibytes. Swap is disabled for this run.
    pub mib: u32,
}

/// What one command may send and load. Past it the page's requests fail; the session goes on.
const COMMAND_REQUESTS: usize = 10_000;
const COMMAND_PAYLOAD_BYTES: usize = 256 << 20;

/// Where the content process comes from.
#[derive(Debug, Clone)]
pub struct SandboxOptions {
    /// The program to start as `<program> content`; default: this binary. Binaries that are
    /// not `pageon` call [`crate::content::serve`] when started with the argument `content`,
    /// or point here at an installed `pageon`.
    pub program: Option<PathBuf>,
    /// Elapsed budget for a command (default 60 s). Messages never renew it.
    /// A synchronous host callback can delay termination until it returns.
    pub command_timeout: std::time::Duration,
    /// Require aggregate memory enforcement. Unsupported hosts reject startup.
    pub run_memory: Option<RunMemoryLimit>,
    /// The content process may fork, for [`Sandbox::lookahead_tab`] (default off: the cage
    /// denies fork, and the content process starts and ends faster).
    pub lookahead: bool,
}

impl Default for SandboxOptions {
    fn default() -> Self {
        Self {
            program: None,
            run_memory: None,
            command_timeout: std::time::Duration::from_secs(60),
            lookahead: false,
        }
    }
}

/// Why the sandbox could not start or broke.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SandboxError {
    /// The host cannot cage the content process.
    Cage(String),
    /// The content process could not be started.
    Spawn(String),
    /// The content process broke the protocol, or died.
    Protocol(String),
}

impl SandboxError {
    /// What to do next.
    pub fn guidance(&self) -> String {
        match self {
            Self::Cage(_) => {
                "check the sandbox requirements for this host and the reported policy error".into()
            }
            Self::Spawn(_) => "check that the pageon binary can be executed".into(),
            Self::Protocol(_) => {
                "restart the sandbox or start a new session, then open the page again".into()
            }
        }
    }
}

impl fmt::Display for SandboxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cage(m) => write!(f, "cannot sandbox the content process: {m}"),
            Self::Spawn(m) => write!(f, "cannot start the content process: {m}"),
            Self::Protocol(m) => write!(f, "the content process failed: {m}"),
        }
    }
}

impl std::error::Error for SandboxError {}

/// A caged session. The broker supplies page data through its `Env`.
/// The content process can load its runtime but has no direct network access.
///
/// ```no_run
/// use pageon::{Live, LoadOptions, Sandbox, SandboxOptions};
///
/// let mut sandbox = Sandbox::new(Live::default(), SandboxOptions::default())?;
/// eprintln!("{}", sandbox.receipt());
/// let mut tab = sandbox.open("https://example.com", LoadOptions::default())?;
/// println!("{}", tab.observe()?);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub struct Sandbox<E: Env> {
    startup: SandboxStartup,
    env: E,
    child: Arc<Mutex<Child>>,
    input: ChildStdin,
    output: Messages,
    timeout: std::time::Duration,
    /// How long a page may work on one command (`None`: half of its time, so that a last long
    /// task and the view fit).
    work: Option<Duration>,
    requests: usize,
    /// `requests` when the running command began.
    requests_before: usize,
    request_limit: usize,
    payload: pageon_env::PayloadBudget,
    next: u64,
    receipt: String,
    broken: Option<(String, SandboxStop, SessionTotals)>,
    run_memory_bytes: Option<u64>,
    /// While a lookahead runs: what its branch did so far, and the request it was
    /// stopped at.
    branch: Option<Branch>,
    live_preview: bool,
    options: SandboxOptions,
    /// Each open tab's private-network setting (from the `open` the broker sent).
    tabs: std::collections::HashMap<u32, Grant>,
    /// The recorded step that opened each tab, which names it.
    born: std::collections::HashMap<u32, usize>,
    /// The last recorded step: a window that opens now is its.
    last_step: Option<usize>,
    /// When the last command of a tab ended ([`Env::uptime_ms`]).
    used: std::collections::HashMap<u32, u64>,
    /// What the command being served allows.
    serving: Serving,
    pub(crate) receipts: crate::receipt::History,
    /// The `HttpOnly` cookies.
    jar: BrokerJar,
}

impl<E: Env> fmt::Debug for Sandbox<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Sandbox")
            .field("receipt", &self.receipt)
            .finish_non_exhaustive()
    }
}

impl<E: Env> Sandbox<E> {
    /// Starts a caged content process serving pages through `env`.
    pub fn new(env: E, options: SandboxOptions) -> Result<Self, SandboxError> {
        let renderer = Renderer::start(&options)?;
        Ok(Self {
            startup: renderer.startup,
            env,
            child: Arc::new(Mutex::new(renderer.child)),
            input: renderer.input,
            output: renderer.output,
            timeout: options.command_timeout,
            work: None,
            requests: 0,
            requests_before: 0,
            request_limit: usize::MAX,
            payload: pageon_env::PayloadBudget::new(usize::MAX),
            next: 1,
            receipt: renderer.receipt,
            broken: None,
            run_memory_bytes: renderer.run_memory_bytes,
            branch: None,
            live_preview: false,
            options,
            tabs: std::collections::HashMap::new(),
            born: std::collections::HashMap::new(),
            last_step: None,
            used: Default::default(),
            serving: Serving::default(),
            receipts: Default::default(),
            jar: BrokerJar::default(),
        })
    }

    /// Starts a second content process, without pages or storage, that takes the place of the
    /// first. [`Sandbox::settle`] ends one of the two.
    pub(crate) fn set_aside(&mut self) -> Result<Aside, SandboxError> {
        let renderer = Renderer::start(&self.options)?;
        Ok(self.swap(Aside {
            child: renderer.child,
            input: renderer.input,
            output: renderer.output,
            tabs: Default::default(),
            born: Default::default(),
            used: Default::default(),
            receipts: Default::default(),
            jar: BrokerJar::default(),
        }))
    }

    /// Drops all pages and storage: a new content process takes over. The session keeps its
    /// budgets and what they have used.
    pub fn clear(&mut self) -> Result<(), SandboxError> {
        let pages = self.set_aside()?;
        self.settle(pages, false);
        Ok(())
    }

    /// Starts a new content process when the last one ran out of time or memory, or died:
    /// `false` if nothing had to be done. Its pages are gone, and with them their storage and
    /// the cookies scripts can read; `HttpOnly` cookies, budgets and receipts stay. A recording
    /// has ended. After a cancelled session or an operator's limit this is an error.
    pub fn restart(&mut self) -> Result<bool, SandboxError> {
        let Some((why, stop, _)) = &self.broken else {
            return Ok(false);
        };
        if !stop.kind.recoverable() || self.payload.stopped() {
            return Err(SandboxError::Protocol(why.clone()));
        }
        let renderer = Renderer::start(&self.options)?;
        *self.child.lock().unwrap() = renderer.child;
        self.input = renderer.input;
        self.output = renderer.output;
        self.receipt = renderer.receipt;
        self.run_memory_bytes = renderer.run_memory_bytes;
        self.tabs.clear();
        self.born.clear();
        self.used.clear();
        self.jar.begun.clear();
        self.branch = None;
        self.broken = None;
        Ok(true)
    }

    /// The child is replaced behind its handle, so a [`SandboxControl`] reaches the running one.
    fn swap(&mut self, mut other: Aside) -> Aside {
        std::mem::swap(&mut *self.child.lock().unwrap(), &mut other.child);
        std::mem::swap(&mut self.input, &mut other.input);
        std::mem::swap(&mut self.output, &mut other.output);
        std::mem::swap(&mut self.tabs, &mut other.tabs);
        std::mem::swap(&mut self.born, &mut other.born);
        std::mem::swap(&mut self.used, &mut other.used);
        std::mem::swap(&mut self.receipts, &mut other.receipts);
        std::mem::swap(&mut self.jar, &mut other.jar);
        other
    }

    /// Ends the pages set aside, or, with `back`, puts them in their place again and ends the
    /// others.
    pub(crate) fn settle(&mut self, aside: Aside, back: bool) {
        let mut ended = if back {
            // What ended the other process does not concern this one; a cancelled session or a
            // spent budget does.
            if !self.payload.stopped() {
                self.broken = None;
            }
            self.swap(aside)
        } else {
            aside
        };
        let _ = ended.child.kill();
        // Their streams end with them, outside the recording of the pages that stay.
        let recorder = self.env.recorder();
        recorder.inspect(|r| r.pause(true));
        for id in ended.jar.streams.into_keys() {
            let _ = self.env.stream(&pageon_env::StreamCall::Close {
                id,
                code: 1001,
                reason: String::new(),
            });
        }
        recorder.inspect(|r| r.pause(false));
    }

    /// Sets the hard limit for subsequent commands. Expiry ends the content process (see
    /// [`Sandbox::restart`]).
    pub fn set_command_timeout(&mut self, timeout: std::time::Duration) {
        self.timeout = timeout;
    }

    /// How long a page may work on one command (default: half the command timeout): then no further task of it
    /// starts, requests still open fail, and it answers with what it has
    /// ([`Outcome::busy`]). Give the command timeout room past this for the page to finish.
    pub fn set_work_budget(&mut self, budget: std::time::Duration) {
        self.work = Some(budget);
    }

    /// Limits the session's requests (default: none). Counts fetches, stream opens
    /// and sends, including attempts in previews and redirects. A higher value
    /// never restores spent requests. Exceeding the limit ends the session.
    pub fn limit_requests(&mut self, max: usize) {
        self.request_limit = self.request_limit.min(max);
    }

    fn totals(&self) -> (SessionTotals, bool) {
        let (used, limit, socket_bytes, stopping) = self.payload.snapshot();
        let set = |limit| (limit != usize::MAX).then_some(limit);
        (
            SessionTotals {
                requests: Allowance {
                    used: self.requests,
                    limit: set(self.request_limit),
                },
                payload_bytes: Allowance {
                    used,
                    limit: set(limit),
                },
                socket_bytes,
            },
            stopping,
        )
    }

    /// Inspect broker counters without issuing a command to the renderer.
    pub fn usage(&self) -> Usage {
        if let Some((_, sandbox_stop, totals)) = &self.broken {
            return Usage::Stopped {
                totals: *totals,
                sandbox_stop: *sandbox_stop,
            };
        }
        let (totals, stopping) = self.totals();
        if stopping {
            Usage::Unavailable
        } else {
            Usage::Active(totals)
        }
    }

    /// Requests admitted across all tabs and previews since startup.
    pub fn requests_used(&self) -> usize {
        self.requests
    }

    /// Limits the session's request and response bodies and stream messages (default: no
    /// limit). Counts application bytes at the broker, excluding headers and framing.
    pub fn limit_payload_bytes(&mut self, max: usize) {
        self.payload.tighten(max);
    }

    /// Payload bytes admitted across tabs, redirects and previews.
    pub fn payload_bytes_used(&self) -> usize {
        self.payload.used()
    }

    /// Bytes read and written on every socket of the session (HTTP fetches, event streams,
    /// WebSockets), below TLS: headers, framing, TLS records and read-ahead included, in
    /// both profiles. A diagnostic independent of the payload limit.
    pub fn socket_bytes(&self) -> u64 {
        self.payload.socket_bytes()
    }

    fn payload_error(&mut self) -> SandboxError {
        self.fail(
            StopKind::PayloadLimit,
            format!(
                "session payload limit reached ({} bytes used)",
                self.payload.used()
            ),
        )
    }

    fn charge(&mut self, bytes: usize) -> Result<(), SandboxError> {
        if !self.payload.reserve_local(bytes) {
            return Err(self.payload_error());
        }
        Ok(())
    }

    /// A request of the host itself, such as a crawl's for robots.txt. It counts like those of a
    /// page, and past a limit it ends the session as they do.
    pub(crate) fn fetch(
        &mut self,
        req: &pageon_env::Request,
    ) -> Result<pageon_env::Response, pageon_env::NetError> {
        let ended = |e: SandboxError| pageon_env::NetError::Network(e.to_string());
        self.requests_before = self.requests;
        self.payload.begin_command(COMMAND_PAYLOAD_BYTES);
        self.admit(&EnvCall::Fetch(Box::new(req.clone())))
            .map_err(ended)?;
        let (reply, prepaid) = self.payload.scope(|| self.env.fetch(req));
        if self.payload.stopped() {
            return Err(ended(self.payload_error()));
        }
        let reply = reply?;
        self.charge(reply.body.len().saturating_sub(prepaid))
            .map_err(ended)?;
        Ok(reply)
    }

    /// Counts what other sandboxes used that work for this session.
    pub(crate) fn spend(&mut self, requests: usize, payload_bytes: usize) {
        self.requests += requests;
        self.requests_before = self.requests;
        self.payload.reserve_local(payload_bytes);
    }

    /// Host PID of procage's supervised child. On Linux T1 this is the waiter,
    /// not the renderer inside the PID namespace. Valid only during this run.
    pub fn process_id(&self) -> u32 {
        self.child.lock().unwrap().id()
    }

    /// The running renderer's host PID for a debugger, if available.
    /// Use [`SandboxControl::signal_renderer`] to avoid targeting a reused PID.
    pub fn renderer_id(&self) -> Option<u32> {
        self.child.lock().unwrap().program_id()
    }

    /// Obtain a handle before starting a command to allow cancellation
    /// from a different thread, even while the broker is in host code.
    pub fn control(&self) -> SandboxControl {
        SandboxControl {
            child: Arc::downgrade(&self.child),
            budget: self.payload.clone(),
        }
    }

    /// Host timings for this sandbox's launch, unchanged by subsequent commands.
    pub fn startup(&self) -> SandboxStartup {
        self.startup
    }

    /// How the content process is caged (one line).
    pub fn receipt(&self) -> &str {
        &self.receipt
    }

    /// Whether the kernel ended this renderer run for exceeding its own memory limit.
    /// An unrelated signal or a missing receipt does not count.
    pub fn memory_limit_reached(&self) -> bool {
        self.stop_report()
            .is_some_and(|stop| stop.kind == StopKind::MemoryLimit)
    }

    /// The first terminal failure observed by the broker. Recoverable errors
    /// leave this empty. After cancellation, wait for the command to return.
    pub fn stop_report(&self) -> Option<SandboxStop> {
        self.broken.as_ref().map(|(_, stop, _)| *stop)
    }

    /// The environment.
    pub fn env(&self) -> &E {
        &self.env
    }

    fn fail(&mut self, mut kind: StopKind, why: String) -> SandboxError {
        self.receipts.stopped();
        if let Some(recorder) = self.env.recorder() {
            recorder.interrupt();
        }
        let why = if self.payload.cancelled() {
            kind = StopKind::Cancelled;
            "session cancelled by host".into()
        } else {
            why
        };
        let why = if self.receipts.write_possible {
            format!("{why}. Write outcome unknown. Check the destination before retrying")
        } else {
            why
        };
        let mut child = self.child.lock().unwrap();
        let mut why = end_reason(why, child.kill());
        if let Some(bytes) = memory_reached(&mut child, self.run_memory_bytes) {
            kind = StopKind::MemoryLimit;
            self.receipt.push_str("; run memory limit reached");
            why = memory_reason(bytes, &why);
        }
        drop(child);
        let (totals, _) = self.totals();
        let stop = SandboxStop {
            kind,
            usage: StopUsage {
                requests: self.requests,
                payload_bytes: totals.payload_bytes.used,
            },
            dispatch: if self.receipts.write_possible {
                StopDispatch::Unknown
            } else {
                StopDispatch::None
            },
        };
        self.broken = Some((why.clone(), stop, totals));
        self.close_streams();
        SandboxError::Protocol(why)
    }

    fn receive(&self, deadline: Deadline) -> Result<FromContent, (StopKind, String)> {
        let remaining = || {
            deadline
                .remaining()
                .map_err(|why| (StopKind::Deadline, why))
        };
        let msg = self
            .output
            .recv_timeout(remaining()?)
            .map_err(|e| match e {
                std::sync::mpsc::RecvTimeoutError::Timeout => {
                    (StopKind::Deadline, deadline.message())
                }
                std::sync::mpsc::RecvTimeoutError::Disconnected => {
                    (StopKind::Renderer, "the content process exited".into())
                }
            })?;
        // A ready message can win recv_timeout even after the clock runs out.
        remaining()?;
        msg.map_err(|why| (StopKind::Renderer, why))
    }

    fn send(&mut self, deadline: Deadline, msg: &ToContent) -> Result<(), SandboxError> {
        if self.payload.stopped() {
            return Err(self.payload_error());
        }
        let mut writer = TimedPipe {
            pipe: &mut self.input,
            deadline,
        };
        let result = protocol::send(&mut writer, msg);
        if let Err(why) = deadline.remaining() {
            return Err(self.fail(StopKind::Deadline, why));
        }
        result.map_err(|e| self.fail(StopKind::Renderer, content_error(e)))
    }

    // The broker serializes admissions across tabs and forks. Charge attempts
    // before fixture lookup, guard evaluation or live I/O. What a command may not send any
    // more is answered here.
    fn admit(&mut self, call: &EnvCall) -> Result<Option<EnvReply>, SandboxError> {
        use pageon_env::StreamCall;
        if let EnvCall::FetchAll(reqs) = call {
            // Close to the limit, each on its own.
            if self.requests - self.requests_before + reqs.len() > COMMAND_REQUESTS {
                return Ok(Some(EnvReply::FetchAll(None)));
            }
            for req in reqs {
                self.admit(&EnvCall::Fetch(Box::new(req.clone())))?;
            }
            return Ok(None);
        }
        let request = match call {
            EnvCall::Fetch(req) | EnvCall::Begin { req, .. } => req.as_ref(),
            EnvCall::Stream(c) => match c.as_ref() {
                StreamCall::Open { req, .. } | StreamCall::Send { req, .. } => req,
                StreamCall::Close { reason, .. } => {
                    return self.charge(reason.len()).map(|()| None);
                }
                StreamCall::Poll { .. } => return Ok(None),
            },
            _ => return Ok(None),
        };
        // A replay has its refusals in the recording.
        let replaying = self.env.recorder().is_some_and(|r| r.replaying());
        if self.requests - self.requests_before >= COMMAND_REQUESTS && !replaying {
            let why = format!("limit: one step may send {COMMAND_REQUESTS} requests");
            if let Some(r) = self.env.recorder() {
                match call {
                    EnvCall::Stream(c) => r.refused_stream(c, &why),
                    _ => r.refused(request, &why),
                }
            }
            let refused = pageon_env::NetError::Blocked(why);
            return Ok(Some(match call {
                EnvCall::Begin { .. } => {
                    EnvReply::Begun(Some(pageon_env::Begun::Done(Err(refused))))
                }
                EnvCall::Stream(_) => EnvReply::Stream(Err(refused)),
                _ => EnvReply::Fetch(Err(refused)),
            }));
        }
        if self.requests >= self.request_limit {
            return Err(self.fail(
                StopKind::RequestLimit,
                format!("session request limit reached ({})", self.requests),
            ));
        }
        self.charge(request.body.len())?;
        self.requests += 1;
        Ok(None)
    }

    /// Answers one `Env` call of the content process (see [`answer`]).
    fn answer(&mut self, call: EnvCall) -> Result<EnvReply, SandboxError> {
        let branch = self.branch.is_some();
        let observe = !branch
            && crate::receipt::History::observes(&call)
            && !self.env.recorder().is_some_and(|r| r.replaying());
        let (reply, prepaid) = self
            .payload
            .scope(|| answer(&self.env, &mut self.serving, &mut self.jar, branch, call));
        if observe {
            self.receipts.record(&reply);
        }
        // A declined read is counted when the content process fetches it.
        if matches!(reply, EnvReply::Begun(None)) {
            self.requests = self.requests.saturating_sub(1);
        }
        // Live chunks were charged at intake, including failed transfers.
        // Settle fixture, replay and synthetic bytes before crossing IPC.
        let bytes = match &reply {
            EnvReply::Fetch(Ok(response)) => response.body.len(),
            EnvReply::FetchAll(Some(all)) => all
                .iter()
                .map(|r| r.as_ref().map_or(0, |r| r.body.len()))
                .sum(),
            EnvReply::Begun(Some(pageon_env::Begun::Done(Ok(response)))) => response.body.len(),
            EnvReply::Arrivals(a) => a
                .answers
                .iter()
                .map(|(_, r)| r.as_ref().map_or(0, |r| r.body.len()))
                .sum(),
            EnvReply::Stream(Ok(pageon_env::StreamReply::Events(events))) => events
                .iter()
                .map(|(_, event)| {
                    use pageon_env::StreamEvent;
                    match event {
                        StreamEvent::Binary(bytes) => bytes.len(),
                        StreamEvent::Text(text) => text.len(),
                        StreamEvent::Closed { reason, .. } => reason.len(),
                    }
                })
                .sum(),
            _ => 0,
        };
        self.charge(bytes.saturating_sub(prepaid))?;
        Ok(reply)
    }

    /// Runs one command, serving the content process's `Env` calls until it is done.
    fn call<T: DeserializeOwned>(&mut self, op: Op) -> Result<T, SandboxError> {
        if let Some((why, ..)) = &self.broken {
            return Err(SandboxError::Protocol(why.clone()));
        }
        self.receipts.write_possible = false;
        // What was waited for before this command is not its time.
        pageon_env::take_held();
        // A cooperative branch gets a short interval to acknowledge Stop.
        // Never extend the command budget, even for cleanup.
        let mut deadline = Deadline::new(
            self.timeout,
            self.branch
                .as_ref()
                .map(|b| b.until + Duration::from_millis(250)),
        );
        let work = self.work.unwrap_or(deadline.limit / 2).min(deadline.limit);
        let mut work_end = deadline.start.checked_add(work);
        if let Some(b) = &self.branch {
            work_end = Some(work_end.map_or(b.until, |end| end.min(b.until)));
        }
        let id = self.next;
        self.next += 1;
        self.serving = Serving::of(&op, &self.tabs);
        if let Op::Act { tab, .. } = &op {
            self.serving.tab = self.born.get(tab).copied();
        }
        self.requests_before = self.requests;
        // Where a step is cut is the recording's word when it is run again.
        let steps = matches!(op, Op::Open { .. } | Op::Act { .. } | Op::Popup { .. });
        let recorder = self.env.recorder().filter(|_| steps);
        let stops = recorder.and_then(|r| r.next_stops());
        let limit = match &stops {
            Some(_) => usize::MAX,
            None => COMMAND_PAYLOAD_BYTES,
        };
        self.payload.begin_command(limit);
        // Reading a page has the whole command: a view must not change what a step finds.
        let works = steps || matches!(op, Op::Cdp { .. } | Op::Bidi { .. });
        let work_ms = (works && stops.is_none()).then_some(work.as_millis() as u64);
        let cmd = ToContent::Cmd {
            id,
            op,
            work_ms,
            stops,
        };
        self.send(deadline, &cmd)?;
        loop {
            let msg = match self.receive(deadline) {
                Ok(m) => m,
                Err((kind, e)) => return Err(self.fail(kind, e)),
            };
            if self.payload.stopped() {
                return Err(self.payload_error());
            }
            let refused = match &msg {
                FromContent::Env(call) => self.admit(call)?,
                _ => None,
            };
            if let Some(b) = self.branch.as_mut()
                && b.expired()
            {
                b.timed_out = true;
            }
            // A lookahead branch may read, never write: a request that may change something
            // is held (never sent, never answered) and the branch ends. Past its deadline, the
            // branch is stopped at its next request the same way.
            // A lookahead branch decides each request on its own: batches are declined.
            // Nor are reads begun in it, and the session's begun reads never arrive in it: their
            // answers belong to the page the branch was forked from.
            if self.branch.is_some() {
                let declined = match &msg {
                    FromContent::Env(EnvCall::FetchAll(_)) => Some(EnvReply::FetchAll(None)),
                    FromContent::Env(EnvCall::Begin { .. }) => Some(EnvReply::Begun(None)),
                    FromContent::Env(EnvCall::Arrivals { wait_ms, .. }) => {
                        Some(EnvReply::Arrivals(pageon_env::Arrivals {
                            answers: Vec::new(),
                            waited_ms: *wait_ms,
                        }))
                    }
                    _ => None,
                };
                if let Some(reply) = declined {
                    // A declined read is counted when the content process fetches it.
                    if matches!(reply, EnvReply::Begun(None)) {
                        self.requests = self.requests.saturating_sub(1);
                    }
                    self.send(deadline, &ToContent::Reply(reply))?;
                    continue;
                }
            }
            if let (Some(b), FromContent::Env(call)) = (self.branch.as_mut(), &msg) {
                let late = b.timed_out;
                let write = match call {
                    EnvCall::Fetch(req) => req.is_write(),
                    // A sent frame is a write.
                    EnvCall::Stream(c) => matches!(**c, pageon_env::StreamCall::Send { .. }),
                    _ => false,
                };
                // Only an embedding operator can enable live reads. A renderer
                // cannot ask for credentials, files or new streams in either mode.
                let unavailable = match call {
                    EnvCall::Fetch(_) | EnvCall::Random => {
                        !self.live_preview && b.fixture.is_none()
                    }
                    EnvCall::Secret { .. } | EnvCall::File { .. } | EnvCall::Passkey(_) => true,
                    EnvCall::Stream(c) => matches!(**c, pageon_env::StreamCall::Open { .. }),
                    _ => false,
                };
                if late || write || unavailable {
                    b.unavailable |= unavailable && !write && !late;
                    let held = match call {
                        EnvCall::Fetch(req) => Some(req.as_ref()),
                        EnvCall::Stream(c) => match &**c {
                            pageon_env::StreamCall::Send { req, .. } => Some(req),
                            _ => None,
                        },
                        _ => None,
                    };
                    if let (Some(req), false, true) = (held, late, write) {
                        b.pending = Some(Pending {
                            method: req.method.clone(),
                            url: req.url.clone(),
                        });
                    }
                    self.send(deadline, &ToContent::Stop)?;
                    continue;
                }
                if !self.live_preview
                    && let FromContent::Env(
                        call @ (EnvCall::Fetch(_) | EnvCall::Random | EnvCall::Now),
                    ) = msg
                {
                    let reply = match &b.fixture {
                        Some(env) => answer(env, &mut self.serving, &mut self.jar, true, call),
                        None => EnvReply::Num(Ok(self.jar.now)),
                    };
                    let msg = if b.expired() {
                        b.timed_out = true;
                        ToContent::Stop
                    } else if matches!(reply, EnvReply::Fetch(Err(_)) | EnvReply::Num(Err(_))) {
                        b.unavailable = true;
                        ToContent::Stop
                    } else {
                        ToContent::Reply(reply)
                    };
                    if let ToContent::Reply(EnvReply::Fetch(Ok(response))) = &msg {
                        self.charge(response.body.len())?;
                    }
                    self.send(deadline, &msg)?;
                    continue;
                }
            }
            if let Some(refused) = refused {
                self.send(deadline, &ToContent::Reply(refused))?;
                continue;
            }
            let reply = match msg {
                FromContent::Ran(o) => {
                    if let Some(b) = self.branch.as_mut() {
                        b.outcomes.push(*o);
                    }
                    continue;
                }
                FromContent::Env(call) => match work_end {
                    Some(end) => pageon_env::with_deadline(end, || self.answer(call)),
                    None => self.answer(call),
                }?,
                FromContent::Done { id: got, value } if got == id => {
                    let out = serde_json::from_value(value).map_err(|_| {
                        self.fail(StopKind::Renderer, "invalid command result".into())
                    })?;
                    deadline
                        .remaining()
                        .map_err(|why| self.fail(StopKind::Deadline, why))?;
                    if self.payload.stopped() {
                        return Err(self.payload_error());
                    }
                    return Ok(out);
                }
                FromContent::Failed { id: got, message } if got == id => {
                    return Err(SandboxError::Protocol(message));
                }
                _ => return Err(self.fail(StopKind::Renderer, "unexpected content message".into())),
            };
            let held = pageon_env::take_held();
            if !held.is_zero() {
                deadline.extend(held);
                work_end = work_end.and_then(|end| end.checked_add(held));
                self.send(deadline, &ToContent::Held(held.as_millis() as u64))?;
            }
            if let Some(b) = self.branch.as_mut()
                && b.expired()
            {
                b.timed_out = true;
                self.send(deadline, &ToContent::Stop)?;
            } else {
                self.send(deadline, &ToContent::Reply(reply))?;
            }
        }
    }

    /// Handles one CDP client message in the content process; returns the
    /// messages to send back. The CDP session starts with the first message, with `options`.
    pub fn cdp(
        &mut self,
        message: &str,
        options: LoadOptions,
    ) -> Result<Vec<String>, SandboxError> {
        let parsed: serde_json::Value = serde_json::from_str(message).unwrap_or_default();
        let method = parsed["method"].as_str().unwrap_or_default().to_string();
        if let Some(note) = crate::policy::protocol_note(&method) {
            self.env.note(note);
        }
        let mut message = message.to_string();
        // HttpOnly cookies are the broker's: writes are kept here, reads merged (P-04).
        match method.as_str() {
            "Network.setCookie" if parsed["params"]["httpOnly"] == true => {
                if let Ok(c) =
                    crate::cdp::page::cdp_to_cookie(&parsed["params"], None, self.jar.now)
                {
                    self.jar.jar.add(&[c]);
                }
                let mut reply =
                    serde_json::json!({"id": parsed["id"], "result": {"success": true}});
                if let Some(sid) = parsed.get("sessionId") {
                    reply["sessionId"] = sid.clone();
                }
                return Ok(vec![reply.to_string()]);
            }
            "Network.setCookies" | "Storage.setCookies" => {
                let mut p = parsed.clone();
                if let Some(list) = p["params"]["cookies"].as_array_mut() {
                    let now = self.jar.now;
                    let (ours, theirs): (Vec<_>, Vec<_>) =
                        list.drain(..).partition(|c| c["httpOnly"] == true);
                    let kept: Vec<_> = ours
                        .iter()
                        .filter_map(|c| crate::cdp::page::cdp_to_cookie(c, None, now).ok())
                        .collect();
                    self.jar.jar.add(&kept);
                    *list = theirs;
                }
                message = p.to_string();
            }
            "Network.deleteCookies" => {
                let name = parsed["params"]["name"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
                let domain = parsed["params"]["domain"]
                    .as_str()
                    .map(|d| d.trim_start_matches('.').to_ascii_lowercase())
                    .or_else(|| {
                        parsed["params"]["url"]
                            .as_str()
                            .and_then(|u| url::Url::parse(u).ok())
                            .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
                    });
                self.jar.jar.retain(|c| {
                    !(c.name == name
                        && domain
                            .as_deref()
                            .is_none_or(|d| pageon_net::cookie::domain_match(d, &c.domain)))
                });
            }
            "Network.clearBrowserCookies" | "Storage.clearCookies" => self.jar.jar.clear(),
            _ => {}
        }
        let mut out: Vec<String> = self.call(Op::Cdp { message, options })?;
        if matches!(
            method.as_str(),
            "Network.getCookies" | "Network.getAllCookies" | "Storage.getCookies"
        ) {
            let urls: Option<Vec<url::Url>> = parsed["params"]["urls"].as_array().map(|a| {
                a.iter()
                    .filter_map(|u| u.as_str().and_then(|u| url::Url::parse(u).ok()))
                    .collect()
            });
            let ours: Vec<serde_json::Value> = self
                .jar
                .jar
                .all(self.jar.now)
                .iter()
                .filter(|c| {
                    urls.as_ref()
                        .is_none_or(|us| us.iter().any(|u| crate::cdp::page::applies(c, u)))
                })
                .map(crate::cdp::page::cookie_to_cdp)
                .collect();
            merge_reply(&mut out, &parsed["id"], &["result", "cookies"], ours);
        }
        Ok(out)
    }

    /// Tells the CDP session the client has been idle `elapsed_ms` (real time); returns the
    /// messages to send.
    pub fn cdp_idle(
        &mut self,
        elapsed_ms: u64,
        options: LoadOptions,
    ) -> Result<Vec<String>, SandboxError> {
        self.call(Op::CdpIdle {
            elapsed_ms,
            options,
        })
    }

    /// One WebDriver BiDi client message; returns the messages to send.
    pub fn bidi(
        &mut self,
        message: &str,
        options: LoadOptions,
    ) -> Result<Vec<String>, SandboxError> {
        let parsed: serde_json::Value = serde_json::from_str(message).unwrap_or_default();
        let method = parsed["method"].as_str().unwrap_or_default().to_string();
        if let Some(note) = crate::policy::protocol_note(&method) {
            self.env.note(note);
        }
        let filter = parsed["params"]["filter"].clone();
        // The broker's HttpOnly cookies, as BiDi cookies matching the request's filter.
        let ours = |jar: &BrokerJar| -> Vec<(pageon_net::cookie::Cookie, serde_json::Value)> {
            jar.jar
                .all(jar.now)
                .into_iter()
                .map(|c| {
                    let b = crate::bidi::context::cdp_to_bidi(&crate::cdp::page::cookie_to_cdp(&c));
                    (c, b)
                })
                .filter(|(_, b)| {
                    filter.is_null() || crate::bidi::context::cookie_matches(b, &filter)
                })
                .collect()
        };
        if method == "storage.deleteCookies" {
            let gone: Vec<pageon_net::cookie::Cookie> =
                ours(&self.jar).into_iter().map(|(c, _)| c).collect();
            self.jar.jar.retain(|c| !gone.contains(c));
        }
        // An HttpOnly cookie is the broker's: the content process checks the command and drops
        // a cookie of that name of its own, without the value.
        let (message, kept) = keep_http_only(message, &parsed, self.jar.now);
        let mut out: Vec<String> = self.call(Op::Bidi { message, options })?;
        if let Some(c) = kept
            && out.iter().any(|m| {
                serde_json::from_str::<serde_json::Value>(m)
                    .is_ok_and(|m| m["id"] == parsed["id"] && m["type"] == "success")
            })
        {
            self.jar.jar.add(&[c]);
        }
        if method == "storage.getCookies" {
            let list = ours(&self.jar).into_iter().map(|(_, b)| b).collect();
            merge_reply(&mut out, &parsed["id"], &["result", "cookies"], list);
        }
        Ok(out)
    }

    /// Tells the BiDi session the client has been idle `elapsed_ms` (real time).
    pub fn bidi_idle(
        &mut self,
        elapsed_ms: u64,
        options: LoadOptions,
    ) -> Result<Vec<String>, SandboxError> {
        self.call(Op::BidiIdle {
            elapsed_ms,
            options,
        })
    }

    /// The session's cookies, `localStorage` and databases (Playwright `storageState`).
    /// [`StorageState::left_out`] names what the format has no place for.
    pub fn storage_state(&mut self) -> Result<StorageState, SandboxError> {
        let (_, state) = self.storage_state_since(None)?;
        Ok(state.unwrap_or_default())
    }

    /// The state and its mark, or no state when nothing changed since the one with the mark
    /// `seen`: cheap enough to ask after every action.
    pub fn storage_state_since(
        &mut self,
        seen: Option<u64>,
    ) -> Result<(u64, Option<StorageState>), SandboxError> {
        // The HttpOnly cookies are the broker's (the content process never had them).
        let ours = self.jar.jar.all(self.jar.now);
        let text = serde_json::to_string(&ours).unwrap_or_default();
        let own = u64::from_str_radix(&pageon_env::fnv64(&text), 16).unwrap_or_default();
        let theirs = seen.map(|m| m ^ own);
        let (mark, state): (u64, Option<String>) = self.call(Op::GetState { seen: theirs })?;
        let state = match state {
            None => None,
            Some(text) => {
                let mut s = StorageState::from_json(&text).map_err(SandboxError::Protocol)?;
                s.cookies.retain(|c| !c.http_only);
                s.cookies.extend(ours);
                Some(s)
            }
        };
        Ok((mark ^ own, state))
    }

    fn close_streams(&mut self) {
        for (id, _) in std::mem::take(&mut self.jar.streams) {
            let _ = self.env.stream(&pageon_env::StreamCall::Close {
                id,
                code: 1001,
                reason: String::new(),
            });
        }
    }

    /// Adds cookies, `localStorage` and databases to the session; says what of these it could
    /// not read.
    pub fn set_storage_state(&mut self, state: &StorageState) -> Result<Vec<String>, SandboxError> {
        if !state.cookies.is_empty() || !state.origins.is_empty() {
            self.env.note(pageon_env::Note::Identity);
        }
        // HttpOnly cookies stay in the broker; the rest goes to the content process.
        let (ours, theirs): (Vec<_>, Vec<_>) =
            state.cookies.iter().cloned().partition(|c| c.http_only);
        self.jar.jar.add(&ours);
        let mut state = state.clone();
        state.cookies = theirs;
        let state = serde_json::to_string(&state).unwrap_or_default();
        self.call(Op::SetState { state })
    }

    /// The cage self-test, run inside the content process: `js=ok read-home=denied …`.
    pub fn probe(&mut self) -> Result<String, SandboxError> {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/root".into());
        self.call(Op::Probe { home })
    }
}

#[cfg(test)]
mod tests;
