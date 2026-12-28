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
use crate::{
    Action, ActionError, Budget, Dump, LoadError, LoadOptions, Outcome, StorageState, Viewport,
};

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

pub(crate) const MAX_SESSION_REQUESTS: usize = 10_000;
pub(crate) const MAX_SESSION_PAYLOAD_BYTES: usize = 256 << 20;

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
            Self::Protocol(_) => "start a new session and reopen the page".into(),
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

/// One admission counter. Remaining capacity is `limit.saturating_sub(used)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Allowance {
    /// Admitted units across the session.
    pub used: usize,
    /// Effective ceiling after host restrictions.
    pub limit: usize,
}

/// Broker totals captured together, without reading the current page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct SessionTotals {
    /// Request admissions across all tabs and previews.
    pub requests: Allowance,
    /// Application payload, including queued stream data.
    pub payload_bytes: Allowance,
    /// Bytes read and written on the session's sockets (HTTP, event streams, WebSockets),
    /// below TLS: headers, framing, TLS records and read-ahead included. Both profiles.
    pub socket_bytes: u64,
}

/// Session usage at the instant of inspection. No capacity is reserved.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Usage {
    /// Broker still accepts commands.
    Active(SessionTotals),
    /// Frozen when the original command failed.
    Stopped {
        /// Totals at failure.
        #[serde(flatten)]
        totals: SessionTotals,
        /// May describe an uncertain write. Never infer that retry is safe.
        sandbox_stop: SandboxStop,
    },
    /// No sandbox or a stop has been requested but has yet to settle.
    Unavailable,
}

/// Terminal failure observed by the broker. Contains no request or error text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct SandboxStop {
    /// Cause observed at teardown.
    pub kind: StopKind,
    /// Session counters shared across tabs and previews.
    pub usage: StopUsage,
    /// Whether the interrupted command may have sent a write.
    pub dispatch: StopDispatch,
}

/// Session totals when the broker recorded the failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct StopUsage {
    /// Admitted requests, including redirects and fixture lookups.
    pub requests: usize,
    /// Application bytes charged against the payload budget.
    pub payload_bytes: usize,
}

/// Cause of a terminal sandbox failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum StopKind {
    /// The command ran out of time.
    Deadline,
    /// The next request exceeded the session allowance.
    RequestLimit,
    /// The session exceeded its application byte allowance.
    PayloadLimit,
    /// The kernel confirmed a renderer group memory limit kill.
    MemoryLimit,
    /// The host cancelled the session through its control handle.
    Cancelled,
    /// Renderer exit, IPC failure or invalid protocol data.
    Renderer,
}

/// Write uncertainty for the interrupted command only.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StopDispatch {
    /// The broker recorded no possible write in this command.
    None,
    /// A write may have reached its destination. Inspect before retrying.
    Unknown,
}

/// A host-only handle for one sandbox. Cloning it never prolongs the run.
#[derive(Clone)]
pub struct SandboxControl {
    child: Weak<Mutex<Child>>,
    budget: pageon_env::PayloadBudget,
}

impl SandboxControl {
    /// Stop admissions and terminate the renderer and its descendants. Safe to
    /// repeat after teardown. A running host callback owns its own return.
    /// Check the destination before retrying an interrupted write.
    pub fn cancel(&self) -> io::Result<()> {
        self.budget.cancel();
        if let Some(child) = self.child.upgrade() {
            child.lock().unwrap().kill()?;
        }
        Ok(())
    }

    /// Send a Unix signal to this renderer alone for host diagnostics.
    /// Returns an error if the program cannot be identified safely.
    /// Use [`Self::cancel`] to stop the whole session.
    pub fn signal_renderer(&self, signal: i32) -> io::Result<()> {
        let child = self.child.upgrade().ok_or(io::ErrorKind::NotConnected)?;
        child.lock().unwrap().signal_program(signal)
    }
}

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
    /// How long one command's requests may run (`None`: the whole command budget).
    work_budget: Option<std::time::Duration>,
    requests: usize,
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

#[derive(Clone, Copy)]
struct Deadline {
    start: Instant,
    limit: Duration,
}

impl Deadline {
    #[allow(clippy::disallowed_methods)] // Broker time must be independent of page time.
    fn new(limit: Duration, branch: Option<Instant>) -> Self {
        let start = Instant::now();
        let limit = branch.map_or(limit, |end| limit.min(end.saturating_duration_since(start)));
        Self { start, limit }
    }

    fn remaining(self) -> Result<Duration, String> {
        self.after(self.start.elapsed())
    }

    fn after(self, elapsed: Duration) -> Result<Duration, String> {
        let left = self.limit.saturating_sub(elapsed);
        if left.is_zero() {
            Err(self.message())
        } else {
            Ok(left)
        }
    }

    fn message(self) -> String {
        format!(
            "the content process did not answer within {} s; open a new session",
            self.limit.as_secs_f64()
        )
    }
}

/// Keep ordinary writes on the fast path. Wait only when the pipe fills.
struct TimedPipe<'a> {
    pipe: &'a mut ChildStdin,
    deadline: Deadline,
}

impl Write for TimedPipe<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        use rustix::event::{PollFd, PollFlags, poll};
        loop {
            self.deadline
                .remaining()
                .map_err(|_| io::ErrorKind::TimedOut)?;
            match self.pipe.write(bytes) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                result => return result,
            }
            let left = self
                .deadline
                .remaining()
                .map_err(|_| io::ErrorKind::TimedOut)?;
            let timeout = left
                .min(Duration::from_secs(60))
                .try_into()
                .map_err(|_| io::ErrorKind::InvalidInput)?;
            let mut fds = [PollFd::new(&*self.pipe, PollFlags::OUT)];
            poll(&mut fds, Some(&timeout))?;
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        self.pipe.flush()
    }
}

fn end_reason(why: String, result: std::io::Result<()>) -> String {
    match result {
        Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {
            format!("{why}. The content process did not end within 5 s")
        }
        Err(e) => format!("{why}. Could not stop the content process: {e}"),
        Ok(()) => why,
    }
}

fn content_error(e: protocol::ProtocolError) -> String {
    match e {
        protocol::ProtocolError::Closed => "the content process exited".into(),
        other => other.to_string(),
    }
}

/// Only the content program and its runtime may be loaded; it forks only for lookahead.
fn policy(program: &AbsPath, fork: bool) -> Result<Policy, SandboxError> {
    let mut p = Policy::default();
    p.base = Base::None;
    p.net = Network::None;
    p.process.fork = fork;
    #[cfg(target_os = "macos")]
    {
        use procage::policy::seatbelt::{Effect, Filter, Layer, Operation, Rule};
        // Exec::Never needs the broad System base here. Grant only this executable
        // and allow dyld to map system libraries without granting them execution.
        p.process.exec = Exec::Granted;
        p.fs.push(FsRule::new(
            Access::Exec,
            FsTarget::Literal(program.clone()),
        ));
        let mut libraries = Vec::new();
        for path in ["/System/Library", "/usr/lib"] {
            let path = AbsPath::new(path).map_err(|e| SandboxError::Cage(e.to_string()))?;
            p.fs.push(FsRule::new(Access::Read, FsTarget::Subpath(path.clone())));
            libraries.push(Filter::Subpath(path));
        }
        p.seatbelt = Some(Layer::new(vec![
            Rule::new(Effect::Allow, vec![Operation::SysctlRead], vec![]),
            Rule::new(Effect::Allow, vec![Operation::FileMapExecutable], libraries),
            Rule::new(
                Effect::Allow,
                vec![Operation::FileReadAll],
                vec![Filter::Literal(
                    AbsPath::new("/").map_err(|e| SandboxError::Cage(e.to_string()))?,
                )],
            ),
        ]));
    }
    #[cfg(target_os = "linux")]
    {
        p.process.exec = Exec::Never;
        p.fs.push(FsRule::new(
            Access::Read,
            FsTarget::Literal(program.clone()),
        ));
        // glibc multiarch and lib64 layouts. Resolve only runtime sonames, never
        // a caller-supplied library path or the whole /usr or /etc tree.
        let arch = std::env::consts::ARCH;
        for dir in [
            format!("/lib/{arch}-linux-gnu"),
            "/lib64".into(),
            "/lib".into(),
        ] {
            for name in [
                "libc.so.6",
                "libm.so.6",
                "libgcc_s.so.1",
                "libstdc++.so.6",
                "ld-linux-x86-64.so.2",
                "ld-linux-aarch64.so.1",
            ] {
                let Ok(path) = std::fs::canonicalize(std::path::Path::new(&dir).join(name)) else {
                    continue;
                };
                let path = AbsPath::new(path.as_os_str().as_encoded_bytes().to_vec())
                    .map_err(|e| SandboxError::Cage(e.to_string()))?;
                p.fs.push(FsRule::new(Access::Read, FsTarget::Literal(path)));
            }
        }
    }
    Ok(p)
}

/// A caged content process and its channel.
struct Renderer {
    child: Child,
    input: ChildStdin,
    output: Messages,
    startup: SandboxStartup,
    receipt: String,
    run_memory_bytes: Option<u64>,
}

/// The content process's messages, read by a thread so a silent process can time out.
type Messages = std::sync::mpsc::Receiver<Result<FromContent, String>>;

impl Renderer {
    /// Starts the process and waits for its greeting.
    #[allow(clippy::disallowed_methods)] // Host startup is measured independently of the page clock.
    fn start(options: &SandboxOptions) -> Result<Self, SandboxError> {
        let start = Instant::now();
        if let Some(limit) = &options.run_memory {
            if limit.mib == 0 || limit.cgroup.as_os_str().is_empty() {
                return Err(SandboxError::Cage(
                    "run memory requires a delegated cgroup and positive MiB".into(),
                ));
            }
            if !cfg!(target_os = "linux") {
                return Err(SandboxError::Cage(
                    "run memory requires Linux with delegated cgroup v2".into(),
                ));
            }
        }
        let program = match &options.program {
            Some(p) => p.clone(),
            None => std::env::current_exe().map_err(|e| SandboxError::Spawn(e.to_string()))?,
        };
        // The cage names the binary literally: no `..`, no symlinks (an installed symlink, or a
        // path like `bin/../pageon`).
        let program = std::fs::canonicalize(&program)
            .map_err(|e| SandboxError::Spawn(format!("{}: {e}", program.display())))?;
        let abs = AbsPath::new(program.as_os_str().as_encoded_bytes().to_vec())
            .map_err(|e| SandboxError::Spawn(e.to_string()))?;
        // Only relaxations that make the cage stricter are accepted; any is named in the receipt.
        let relax = procage::policy::lower::Relax::new().no_unix_sockets();
        // Landlock binds the binary's read rule to its inode at spawn: a rename-replace of the
        // file loses the rule (stricter, never broader). Accepted by name; exact on macOS.
        let lower = procage::policy::lower::LowerOptions::default()
            .allow(procage::policy::lower::Construct::FsLiteral);
        let cage_options = CageOptions::default().with_lower(lower);
        // The link check guards protected files a cage could reach under another name. This
        // cage writes nothing and reads only system libraries and its own binary (macOS):
        // nothing to guard, and the walk costs ~0.6 ms a start. Turn it back on if the policy
        // ever grants a user directory (D124).
        #[cfg(target_os = "macos")]
        let cage_options = cage_options.with_link_audit(procage::LinkAudit::Off);
        #[cfg(target_os = "linux")]
        let cage_options = match &options.run_memory {
            Some(limit) => {
                use procage::linux::CageOptionsExt as _;
                cage_options.with_cgroup(&limit.cgroup)
            }
            None => cage_options,
        };
        let run_memory_bytes = options
            .run_memory
            .as_ref()
            .map(|limit| u64::from(limit.mib) << 20);
        let mut policy = policy(&abs, options.lookahead)?;
        policy.limits.run_memory_bytes = run_memory_bytes;
        // Procage errors can contain the host's delegated directory.
        let cage_error = |error: &dyn fmt::Display| {
            SandboxError::Cage(if run_memory_bytes.is_some() {
                "cannot start sandbox with required run memory limit. Check cgroup v2 delegation and memory controller access".into()
            } else {
                format!("{error:#}")
            })
        };
        // One-shot commands spend most of a cage's start compiling its profile (macOS): keep
        // compiled profiles in the user's cache. A cache directory procage cannot trust costs
        // the cache, never the run.
        let cached = crate::cache_home()
            .filter(|_| cfg!(target_os = "macos"))
            .map(|dir| cage_options.clone().with_profile_cache(dir));
        let fitted = match cached {
            Some(cached) => match Cage::fit(&policy, &cached, &relax) {
                Err(procage::CageError::ProfileCache { .. }) => {
                    Cage::fit(&policy, &cage_options, &relax)
                }
                fitted => fitted,
            },
            None => Cage::fit(&policy, &cage_options, &relax),
        };
        let (cage, relaxed) = fitted.map_err(|e| cage_error(&e))?;
        let mut cmd = Command::new(&program);
        cmd.arg("content")
            // Pages see UTC: the same zone caged and in-process, on every machine, and no
            // hint of where the operator is.
            .env("TZ", "UTC")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        let prepared = Instant::now();
        let mut child = cage.spawn(&mut cmd).map_err(|e| cage_error(&e))?;
        let spawned = Instant::now();
        let (Some(input), Some(output)) = (child.take_stdin(), child.take_stdout()) else {
            return Err(SandboxError::Spawn("no standard input or output".into()));
        };
        #[cfg(target_os = "macos")]
        let backend = "Seatbelt";
        #[cfg(target_os = "linux")]
        let backend = {
            use procage::linux::CageExt as _;
            let isolated = cage.plan().namespaces.is_some_and(|ns| ns.pid);
            format!(
                "Landlock ABI {} + seccomp ({:?}, PID namespace {})",
                cage.landlock_abi(),
                cage.tier(),
                if isolated { "on" } else { "off" }
            )
        };
        // Do not let a stalled renderer block a large command or reply.
        use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
        fcntl_getfl(&input)
            .and_then(|flags| fcntl_setfl(&input, flags | OFlags::NONBLOCK))
            .map_err(|e| SandboxError::Spawn(e.to_string()))?;
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let mut output = BufReader::new(output);
            loop {
                let msg = protocol::recv::<FromContent>(&mut output).map_err(content_error);
                let end = msg.is_err();
                if tx.send(msg).is_err() || end {
                    break;
                }
            }
        });
        let mut receipt = format!(
            "sandbox: {backend}, base none, runtime policy v1; reads runtime libraries and {}{}; no direct network or file writes{}",
            program.display(),
            if cfg!(target_os = "linux") {
                " (bound to its inode at spawn)"
            } else {
                ""
            },
            relaxed
                .iter()
                .map(|r| format!("; {}", r.relaxation))
                .collect::<String>()
        );
        if let Some(bytes) = run_memory_bytes {
            receipt.push_str(&format!(
                "; renderer and descendants: {bytes} bytes shared memory limit"
            ));
        }
        let mut renderer = Self {
            child,
            input,
            output: rx,
            startup: SandboxStartup {
                prepare: prepared.duration_since(start),
                spawn: spawned.duration_since(prepared),
                handshake: Duration::ZERO,
            },
            receipt,
            run_memory_bytes,
        };
        match renderer.output.recv_timeout(options.command_timeout) {
            Ok(Ok(FromContent::Hello { pageon })) if pageon == protocol::VERSION => {
                renderer.startup.handshake = spawned.elapsed();
                Ok(renderer)
            }
            Ok(Ok(FromContent::Hello { pageon })) => Err(SandboxError::Protocol(format!(
                "content process speaks protocol {pageon}, expected {}",
                protocol::VERSION
            ))),
            Ok(Ok(_)) => Err(SandboxError::Protocol("no greeting".into())),
            Ok(Err(why)) => Err(renderer.failed(why)),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                Err(renderer.failed("the content process exited".into()))
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                Err(renderer.failed(Deadline::new(options.command_timeout, None).message()))
            }
        }
    }

    /// Ends a process that did not greet.
    fn failed(&mut self, why: String) -> SandboxError {
        let why = end_reason(why, self.child.kill());
        SandboxError::Protocol(
            match memory_reached(&mut self.child, self.run_memory_bytes) {
                Some(bytes) => memory_reason(bytes, &why),
                None => why,
            },
        )
    }
}

/// The limit in bytes, if the kernel ended the process for exceeding it.
fn memory_reached(child: &mut Child, limit: Option<u64>) -> Option<u64> {
    limit.filter(|_| {
        child
            .receipt()
            .and_then(|r| r.run_memory)
            .is_some_and(|m| m.limit_reached)
    })
}

fn memory_reason(bytes: u64, why: &str) -> String {
    format!("renderer memory limit reached ({bytes} bytes including descendants). {why}")
}

/// The pages of a session while another content process takes their place
/// ([`Sandbox::set_aside`]).
pub(crate) struct Aside {
    child: Child,
    input: ChildStdin,
    output: Messages,
    tabs: std::collections::HashMap<u32, Grant>,
    receipts: crate::receipt::History,
    jar: BrokerJar,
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
            work_budget: None,
            requests: 0,
            request_limit: MAX_SESSION_REQUESTS,
            payload: pageon_env::PayloadBudget::new(MAX_SESSION_PAYLOAD_BYTES),
            next: 1,
            receipt: renderer.receipt,
            broken: None,
            run_memory_bytes: renderer.run_memory_bytes,
            branch: None,
            live_preview: false,
            options,
            tabs: std::collections::HashMap::new(),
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

    /// The child is replaced behind its handle, so a [`SandboxControl`] reaches the running one.
    fn swap(&mut self, mut other: Aside) -> Aside {
        std::mem::swap(&mut *self.child.lock().unwrap(), &mut other.child);
        std::mem::swap(&mut self.input, &mut other.input);
        std::mem::swap(&mut self.output, &mut other.output);
        std::mem::swap(&mut self.tabs, &mut other.tabs);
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

    /// Sets the elapsed budget for subsequent commands. Expiry ends the session.
    pub fn set_command_timeout(&mut self, timeout: std::time::Duration) {
        self.timeout = timeout;
    }

    /// Bounds how long one command's requests may run: those still open then fail, and the
    /// page answers with what it has. The command budget stays the hard limit; give it room
    /// past this one for the page to finish.
    pub fn set_work_budget(&mut self, budget: std::time::Duration) {
        self.work_budget = Some(budget);
    }

    /// Tighten the session ceiling (default 10,000). Counts fetches, stream opens
    /// and sends, including attempts in previews and redirects. A higher value
    /// never restores spent requests. Exceeding the ceiling ends the session.
    pub fn limit_requests(&mut self, max: usize) {
        self.request_limit = self.request_limit.min(max);
    }

    fn totals(&self) -> (SessionTotals, bool) {
        let (used, limit, socket_bytes, stopping) = self.payload.snapshot();
        (
            SessionTotals {
                requests: Allowance {
                    used: self.requests,
                    limit: self.request_limit,
                },
                payload_bytes: Allowance { used, limit },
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

    /// Tighten the shared budget for request and response bodies and stream
    /// messages. Counts application bytes at the broker, excluding headers and framing.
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
                "session payload limit reached ({} bytes used). Open a new session",
                self.payload.used()
            ),
        )
    }

    fn charge(&mut self, bytes: usize) -> Result<(), SandboxError> {
        if !self.payload.reserve(bytes) {
            return Err(self.payload_error());
        }
        Ok(())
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
            "session cancelled by host. Open a new session".into()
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
    // before fixture lookup, guard evaluation or live I/O.
    fn admit(&mut self, call: &EnvCall) -> Result<(), SandboxError> {
        use pageon_env::StreamCall;
        if let EnvCall::FetchAll(reqs) = call {
            for req in reqs {
                self.admit(&EnvCall::Fetch(Box::new(req.clone())))?;
            }
            return Ok(());
        }
        let request = match call {
            EnvCall::Fetch(req) | EnvCall::Begin { req, .. } => req.as_ref(),
            EnvCall::Stream(c) => match c.as_ref() {
                StreamCall::Open { req, .. } | StreamCall::Send { req, .. } => req,
                StreamCall::Close { reason, .. } => return self.charge(reason.len()),
                StreamCall::Poll { .. } => return Ok(()),
            },
            _ => return Ok(()),
        };
        if self.requests >= self.request_limit {
            return Err(self.fail(
                StopKind::RequestLimit,
                format!(
                    "session request limit reached ({}). Open a new session",
                    self.requests
                ),
            ));
        }
        self.charge(request.body.len())?;
        self.requests += 1;
        Ok(())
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
        // A cooperative branch gets a short interval to acknowledge Stop.
        // Never extend the command budget, even for cleanup.
        let deadline = Deadline::new(
            self.timeout,
            self.branch
                .as_ref()
                .map(|b| b.until + Duration::from_millis(250)),
        );
        let work = self
            .work_budget
            .map_or(deadline.limit, |b| b.min(deadline.limit));
        let mut work_end = deadline.start.checked_add(work);
        if let Some(b) = &self.branch {
            work_end = Some(work_end.map_or(b.until, |end| end.min(b.until)));
        }
        let id = self.next;
        self.next += 1;
        self.serving = Serving::of(&op, &self.tabs);
        self.send(deadline, &ToContent::Cmd { id, op })?;
        loop {
            let msg = match self.receive(deadline) {
                Ok(m) => m,
                Err((kind, e)) => return Err(self.fail(kind, e)),
            };
            if self.payload.stopped() {
                return Err(self.payload_error());
            }
            if let FromContent::Env(call) = &msg {
                self.admit(call)?;
            }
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

    /// Allow read requests during lookahead under the session policy. Even a GET
    /// can have external effects. By default previews use only local data.
    pub fn allow_live_lookahead(&mut self, allow: bool) {
        self.live_preview = allow;
    }

    /// Looks ahead on tab `id`: the content process forks, the copy runs `actions`
    /// and is observed, then ends. The tab is unchanged; nothing is recorded; a request that
    /// may change something is held (never sent) and the lookahead stops there, as `pending`.
    pub fn lookahead_tab(
        &mut self,
        id: u32,
        actions: Vec<Action>,
    ) -> Result<Lookahead, SandboxError> {
        if !self.options.lookahead {
            return Err(SandboxError::Protocol(
                "this sandbox was started without lookahead (SandboxOptions::lookahead): its \
                 content process may not fork"
                    .into(),
            ));
        }
        if self.env.recorder().is_some_and(|r| r.replaying()) {
            return Err(SandboxError::Protocol(
                "a lookahead cannot run while the session is being re-run (a reset or replay)"
                    .into(),
            ));
        }
        #[allow(clippy::disallowed_methods)] // the lookahead's own duration, never page-visible
        let start = std::time::Instant::now();
        if let Some(r) = self.env.recorder() {
            r.pause(true);
        }
        let parent_jar = self.jar.clone();
        self.branch = Some(Branch {
            unavailable: false,
            fixture: if self.live_preview {
                None
            } else {
                self.env.preview()
            },
            outcomes: Vec::new(),
            pending: None,
            until: start + BRANCH_DEADLINE,
            timed_out: false,
        });
        let r: Result<Option<Lookahead>, SandboxError> =
            self.call(Op::Lookahead { tab: id, actions });
        self.jar = parent_jar;
        let (ran, pending, timed_out, unavailable) = self
            .branch
            .take()
            .map(|b| (b.outcomes, b.pending, b.timed_out, b.unavailable))
            .unwrap_or_default();
        if let Some(rec) = self.env.recorder() {
            rec.pause(false);
        }
        let mut la = r?.unwrap_or(Lookahead {
            outcomes: ran,
            ..Lookahead::default()
        });
        la.unavailable = unavailable;
        la.live_reads = self.live_preview;
        if pending.is_some() || timed_out || unavailable {
            la.observation = None;
        }
        la.pending = pending;
        la.timed_out = timed_out;
        la.ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
        Ok(la)
    }

    /// Opens a page in a new tab in the content process.
    pub fn open(&mut self, url: &str, options: LoadOptions) -> Result<RemoteTab<'_, E>, LoadError> {
        let (id, opened) = self.open_tab(url, options)?;
        Ok(RemoteTab {
            sandbox: self,
            id,
            opened,
        })
    }

    /// Opens a page in a new tab; returns the tab's id and what opening did (the id-based API
    /// behind [`RemoteTab`], for servers that keep tabs by id).
    pub fn open_tab(
        &mut self,
        url: &str,
        options: LoadOptions,
    ) -> Result<(u32, Outcome), LoadError> {
        let grant = Grant::of(&options);
        let r: Result<(u32, Outcome), LoadError> = self
            .call(Op::Open {
                url: url.to_string(),
                options,
            })
            .map_err(|e| LoadError::Sandbox(e.to_string()))?;
        if let Ok((id, _)) = &r {
            self.tabs.insert(*id, grant);
        }
        r
    }

    /// Loads the window the last action in tab `id` opened (see [`crate::Tab::popup`]).
    pub(crate) fn popup_tab(
        &mut self,
        id: u32,
        handle: u32,
    ) -> Option<Result<crate::protocol::PopupLoaded, LoadError>> {
        if self.env.recorder().is_some_and(|r| !r.window_loads()) {
            return None;
        }
        let grant = self.tabs.get(&id).cloned().unwrap_or_default();
        let r: Option<Result<_, LoadError>> = match self.call(Op::Popup { tab: id, handle }) {
            Ok(r) => r,
            Err(e) => return Some(Err(LoadError::Sandbox(e.to_string()))),
        };
        if r.is_some()
            && let Some(rec) = self.env.recorder()
        {
            rec.window_loaded();
        }
        if let Some(Ok(crate::protocol::PopupLoaded::Tab(new, _))) = &r {
            self.tabs.insert(*new, grant);
        }
        r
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
    pub fn cdp_idle(&mut self, elapsed_ms: u64) -> Result<Vec<String>, SandboxError> {
        self.call(Op::CdpIdle { elapsed_ms })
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
    pub fn bidi_idle(&mut self, elapsed_ms: u64) -> Result<Vec<String>, SandboxError> {
        self.call(Op::BidiIdle { elapsed_ms })
    }

    /// The agent view of tab `id` (`full`: complete, refs kept).
    pub fn observe_tab(&mut self, id: u32, full: bool) -> Result<String, SandboxError> {
        self.call(Op::Observe {
            tab: id,
            full,
            detail: None,
            budget: None,
        })
    }

    /// [`observe_tab`](Self::observe_tab) at a detail level and budget, which stay for later
    /// views.
    pub fn observe_tab_at(
        &mut self,
        id: u32,
        full: bool,
        detail: pageon_agent::Detail,
        budget: Budget,
    ) -> Result<String, SandboxError> {
        self.call(Op::Observe {
            tab: id,
            full,
            detail: Some(detail),
            budget: Some(budget),
        })
    }

    /// Performs an action in tab `id`.
    pub fn act_tab(&mut self, id: u32, action: Action) -> Result<Outcome, ActionError> {
        self.act_tab_as(id, action, false)
    }

    /// Performs a person's input in tab `id` (see [`crate::Tab::act_as_person`]).
    pub fn act_tab_as_person(&mut self, id: u32, action: Action) -> Result<Outcome, ActionError> {
        self.act_tab_as(id, action, true)
    }

    fn act_tab_as(
        &mut self,
        id: u32,
        action: Action,
        person: bool,
    ) -> Result<Outcome, ActionError> {
        // The broker's own record of the act; which page sends a request is the process's word.
        if action.activates() {
            self.env.note(pageon_env::Note::Acted);
            // What a person does may sign the session in as them.
            if person {
                self.env.note(pageon_env::Note::Identity);
            }
        }
        let r: Result<Result<Outcome, ActionError>, SandboxError> = self.call(Op::Act {
            tab: id,
            action,
            person,
        });
        let result = r.map_err(|e| ActionError::Engine(e.to_string()))?;
        if matches!(result, Err(ActionError::InterruptedDrag))
            && let Some(recorder) = self.env.recorder()
        {
            recorder.interrupt();
        }
        result
    }

    /// A view of tab `id`.
    pub fn view_tab(
        &mut self,
        id: u32,
        kind: Dump,
        viewport: Viewport,
        budget: Budget,
    ) -> Result<String, SandboxError> {
        self.call(Op::View {
            tab: id,
            kind,
            width: viewport.width,
            height: viewport.height,
            budget,
        })
    }

    /// The audit facts of tab `id` (see [`crate::Tab::audit`]).
    pub fn audit_tab(&mut self, id: u32) -> Result<crate::audit::PageFacts, SandboxError> {
        self.call(Op::Audit { tab: id })
    }

    /// The crawl facts of tab `id` (see [`crate::Tab::crawl_facts`]).
    pub fn crawl_facts_tab(
        &mut self,
        id: u32,
        read: &crate::crawl::CrawlRead,
    ) -> Result<crate::crawl::CrawlFacts, SandboxError> {
        self.call(Op::CrawlFacts {
            tab: id,
            read: read.clone(),
        })
    }

    /// A read of tab `id` with the agent's refs (see [`crate::Tab::read`]).
    pub fn read_tab(&mut self, id: u32, read: crate::Read) -> Result<String, ActionError> {
        let r: Result<Result<String, ActionError>, SandboxError> =
            self.call(Op::Read { tab: id, read });
        r.map_err(|e| ActionError::Engine(e.to_string()))?
    }

    /// Paints tab `id` (see [`crate::Tab::screenshot`]).
    pub fn screenshot_tab(
        &mut self,
        id: u32,
        options: &crate::ScreenshotOptions,
    ) -> Result<crate::Image, crate::PaintError> {
        let r: Result<Result<crate::Image, crate::PaintError>, SandboxError> =
            self.call(Op::Screenshot {
                tab: id,
                options: *options,
            });
        r.map_err(|e| crate::PaintError::Engine(e.to_string()))?
    }

    /// Paints one element of tab `id` (see [`crate::Tab::crop`]).
    pub fn crop_tab(
        &mut self,
        id: u32,
        reference: &str,
        margin: f32,
        format: crate::Format,
        scale: f32,
    ) -> Result<crate::Image, crate::PaintError> {
        let r: Result<Result<crate::Image, crate::PaintError>, SandboxError> =
            self.call(Op::Crop {
                tab: id,
                reference: reference.to_string(),
                margin,
                format,
                scale,
            });
        r.map_err(|e| crate::PaintError::Engine(e.to_string()))?
    }

    /// Tab `id`'s status line and HTTP status.
    pub fn status_tab(
        &mut self,
        id: u32,
    ) -> Result<(String, u16, Option<crate::Refusal>), SandboxError> {
        self.call(Op::Status { tab: id })
    }

    /// Tab `id`'s URL and title (secrets redacted).
    pub fn page_tab(&mut self, id: u32) -> Result<(String, String), SandboxError> {
        self.call(Op::Url { tab: id })
    }

    /// Closes tab `id`.
    pub fn close_tab(&mut self, id: u32) {
        self.end_tab(id, false);
    }

    fn end_tab(&mut self, id: u32, exit: bool) {
        self.tabs.remove(&id);
        if self.broken.is_none() {
            let _: Result<serde_json::Value, _> = self.call(Op::Close { tab: id, exit });
        }
    }

    /// The content process's cookies and `localStorage` (Playwright `storageState`).
    pub fn storage_state(&mut self) -> Result<StorageState, SandboxError> {
        let mut state: StorageState = self.call(Op::GetState)?;
        // The HttpOnly cookies are the broker's (the content process never had them).
        state.cookies.retain(|c| !c.http_only);
        state.cookies.extend(self.jar.jar.all(self.jar.now));
        Ok(state)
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

    /// Adds cookies and `localStorage` to the content process's session.
    pub fn set_storage_state(&mut self, state: &StorageState) -> Result<(), SandboxError> {
        if !state.cookies.is_empty() || !state.origins.is_empty() {
            self.env.note(pageon_env::Note::Identity);
        }
        // HttpOnly cookies stay in the broker; the rest goes to the content process.
        let (ours, theirs): (Vec<_>, Vec<_>) =
            state.cookies.iter().cloned().partition(|c| c.http_only);
        self.jar.jar.add(&ours);
        let mut state = state.clone();
        state.cookies = theirs;
        let _: serde_json::Value = self.call(Op::SetState { state })?;
        Ok(())
    }

    /// The cage self-test, run inside the content process: `js=ok read-home=denied …`.
    pub fn probe(&mut self) -> Result<String, SandboxError> {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/root".into());
        self.call(Op::Probe { home })
    }
}

/// A tab in a [`Sandbox`]: the same operations as [`crate::Tab`], across the cage.
pub struct RemoteTab<'s, E: Env> {
    sandbox: &'s mut Sandbox<E>,
    id: u32,
    opened: Outcome,
}

impl<E: Env> fmt::Debug for RemoteTab<'_, E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RemoteTab")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl<E: Env> RemoteTab<'_, E> {
    /// The tab's id in its sandbox.
    pub fn id(&self) -> u32 {
        self.id
    }

    /// What opening the tab did.
    pub fn opened(&self) -> &Outcome {
        &self.opened
    }

    /// The agent view (see [`crate::Tab::observe`]).
    pub fn observe(&mut self) -> Result<String, SandboxError> {
        self.sandbox.observe_tab(self.id, false)
    }

    /// The complete agent view, refs kept (see [`crate::Tab::observe_full`]).
    pub fn observe_full(&mut self) -> Result<String, SandboxError> {
        self.sandbox.observe_tab(self.id, true)
    }

    /// Performs an action (see [`crate::Tab::act`]).
    pub fn act(&mut self, action: Action) -> Result<Outcome, ActionError> {
        self.sandbox.act_tab(self.id, action)
    }

    /// What the page shows an agent, for the audit (see [`crate::Tab::audit`]).
    pub fn audit(&mut self) -> Result<crate::audit::PageFacts, SandboxError> {
        self.sandbox.audit_tab(self.id)
    }

    /// What a crawl reads from the page (see [`crate::Tab::crawl_facts`]).
    pub fn crawl_facts(
        &mut self,
        read: &crate::crawl::CrawlRead,
    ) -> Result<crate::crawl::CrawlFacts, SandboxError> {
        self.sandbox.crawl_facts_tab(self.id, read)
    }

    /// A read with the agent's refs (see [`crate::Tab::read`]).
    pub fn read(&mut self, read: crate::Read) -> Result<String, ActionError> {
        self.sandbox.read_tab(self.id, read)
    }

    /// A person's input (see [`crate::Tab::act_as_person`]).
    pub fn act_as_person(&mut self, action: Action) -> Result<Outcome, ActionError> {
        self.sandbox.act_tab_as_person(self.id, action)
    }

    /// Paints the tab (see [`crate::Tab::screenshot`]).
    pub fn screenshot(
        &mut self,
        options: &crate::ScreenshotOptions,
    ) -> Result<crate::Image, crate::PaintError> {
        self.sandbox.screenshot_tab(self.id, options)
    }

    /// Paints one element (see [`crate::Tab::crop`]).
    pub fn crop(
        &mut self,
        reference: &str,
        margin: f32,
        format: crate::Format,
        scale: f32,
    ) -> Result<crate::Image, crate::PaintError> {
        self.sandbox
            .crop_tab(self.id, reference, margin, format, scale)
    }

    /// A view at a viewport and budget (see [`crate::Tab::view`]).
    pub fn view(
        &mut self,
        kind: Dump,
        viewport: Viewport,
        budget: Budget,
    ) -> Result<String, SandboxError> {
        self.sandbox.view_tab(self.id, kind, viewport, budget)
    }

    /// What `actions` would do here, without doing it: see
    /// [`Sandbox::lookahead_tab`].
    pub fn lookahead(&mut self, actions: Vec<Action>) -> Result<Lookahead, SandboxError> {
        self.sandbox.lookahead_tab(self.id, actions)
    }

    /// The page's status line, HTTP status and the site's refusal.
    pub fn status(&mut self) -> Result<(String, u16, Option<crate::Refusal>), SandboxError> {
        self.sandbox.status_tab(self.id)
    }
}

impl<E: Env> RemoteTab<'_, E> {
    /// Ends the page when its sandbox is about to end (see [`Tab::leave`](crate::Tab::leave)).
    pub fn leave(self) {
        let mut tab = std::mem::ManuallyDrop::new(self);
        let id = tab.id;
        tab.sandbox.end_tab(id, true);
    }
}

impl<E: Env> Drop for RemoteTab<'_, E> {
    fn drop(&mut self) {
        self.sandbox.close_tab(self.id);
    }
}

/// What a lookahead found: the actions ran on a fork of the content process, which
/// then ended; the tab itself is unchanged, nothing was recorded, and no write was sent (reads
/// were, and the summary counts them).
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Lookahead {
    /// One per action that ran, in order.
    pub outcomes: Vec<crate::Outcome>,
    /// The first action that failed (the rest did not run).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<crate::ActionError>,
    /// The agent view after the actions: the diff against what the agent last saw. Absent when
    /// the branch was stopped at a held request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observation: Option<String>,
    /// The request the branch was stopped at: never sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<Pending>,
    /// The branch ran past its deadline (10 s) and was stopped.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub timed_out: bool,
    /// The branch needed input the broker could not supply.
    #[serde(default)]
    pub unavailable: bool,
    /// The embedding operator allowed live reads.
    #[serde(default)]
    pub live_reads: bool,
    /// Wall time (ms).
    pub ms: u64,
}

/// Where a page's requests may go beyond the public web, as the operator opened it.
#[derive(Debug, Default, Clone)]
struct Grant {
    /// The private network.
    private: bool,
    loopback: pageon_env::Loopback,
    /// `file:` URLs: the operator allowed them, or named one to open.
    files: bool,
}

impl Grant {
    fn of(options: &LoadOptions) -> Self {
        Self {
            private: options.allow_private_network,
            loopback: options.loopback.clone(),
            files: options.allow_files,
        }
    }

    /// Sets what `req` may reach; a `file:` URL without the grant is refused.
    fn apply(&self, req: &mut pageon_env::Request) -> Result<(), pageon_env::NetError> {
        req.allow_private = self.private;
        req.loopback_only = !self.private && self.loopback.allows_request(&req.url);
        // URL parsers skip spaces, tabs and line breaks here: the content process may write any.
        let skipped = |c: &char| !c.is_ascii_control() && *c != ' ';
        let scheme: String = req.url.chars().filter(skipped).take(5).collect();
        if scheme.eq_ignore_ascii_case("file:") && !self.files {
            return Err(pageon_env::NetError::Blocked("local files are off".into()));
        }
        Ok(())
    }
}

/// What the broker allows while it serves one command: decided from the command it sent,
/// never from what the content process says (P-04).
#[derive(Debug, Default)]
struct Serving {
    grant: Grant,
    /// Secret handles the command types, each released once.
    secrets: Vec<String>,
    /// Staged files the command uploads, each released once.
    files: Vec<String>,
    /// The step this command may record (action text, input), once.
    step: Option<(String, serde_json::Value)>,
    /// The command is the agent's input: passkeys may be used (never on a load, a person's
    /// input or a lookahead).
    passkeys: bool,
    /// Preconnect hints passed on for this command.
    preconnects: usize,
}

/// Most preconnect hints one command passes on: a renderer cannot make the broker open
/// connections without end.
const MAX_PRECONNECTS: usize = 16;

/// BiDi's `storage.setCookie` as the content process gets it, and the `HttpOnly` cookie the
/// broker keeps from it.
fn keep_http_only(
    message: &str,
    parsed: &serde_json::Value,
    now: u64,
) -> (String, Option<pageon_net::cookie::Cookie>) {
    if parsed["method"] != "storage.setCookie" || parsed["params"]["cookie"]["httpOnly"] != true {
        return (message.to_string(), None);
    }
    let kept = crate::bidi::context::bidi_to_cdp(&parsed["params"]["cookie"])
        .ok()
        .and_then(|c| crate::cdp::page::cdp_to_cookie(&c, None, now).ok());
    let mut m = parsed.clone();
    let cookie = &mut m["params"]["cookie"];
    if cookie["value"]["type"] == "string" {
        cookie["value"]["value"] = "".into();
    }
    cookie["expiry"] = 1.into();
    (m.to_string(), kept)
}

/// The staged files an upload action names (download handles are the tab's own).
fn uploaded(action: &Action) -> Vec<String> {
    match action {
        Action::Upload(_, names) => names
            .iter()
            .filter(|n| !n.starts_with("download:"))
            .cloned()
            .collect(),
        _ => Vec::new(),
    }
}

/// The `secret://` handle a type action types, if any.
fn typed_secret(action: &Action) -> Option<String> {
    match action {
        Action::WithDialog(inner, _) => typed_secret(inner),
        Action::Type(_, text) | Action::TypeFocused(text) => {
            text.strip_prefix("secret://").map(str::to_string)
        }
        _ => None,
    }
}

impl Serving {
    /// What `op` allows, given each open tab's private-network setting.
    fn of(op: &Op, tabs: &std::collections::HashMap<u32, Grant>) -> Self {
        let tab = |t: &u32| tabs.get(t).cloned().unwrap_or_default();
        match op {
            Op::Open { url, options } => Self {
                grant: Grant::of(options),
                step: Some((
                    format!("open {url}"),
                    serde_json::json!({"open": {"url": url, "options": options}}),
                )),
                ..Self::default()
            },
            Op::Act {
                tab: t,
                action,
                person,
            } => Self {
                grant: tab(t),
                secrets: typed_secret(action).into_iter().collect(),
                files: uploaded(action),
                passkeys: !person,
                step: (!person).then(|| {
                    (
                        action.to_string(),
                        serde_json::to_value(action).unwrap_or_default(),
                    )
                }),
                preconnects: 0,
            },
            Op::Lookahead { tab: t, actions } => Self {
                grant: tab(t),
                secrets: actions.iter().filter_map(typed_secret).collect(),
                files: actions.iter().flat_map(uploaded).collect(),
                step: None,
                passkeys: false,
                preconnects: 0,
            },
            Op::Cdp { message, options } | Op::Bidi { message, options } => Self {
                grant: Grant::of(options),
                passkeys: true,
                preconnects: 0,
                // `DOM.setFileInputFiles` / `input.setFiles`: staged paths or names.
                files: serde_json::from_str::<serde_json::Value>(message)
                    .ok()
                    .filter(|m| {
                        m["method"] == "DOM.setFileInputFiles" || m["method"] == "input.setFiles"
                    })
                    .and_then(|m| m["params"]["files"].as_array().cloned())
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|f| f.as_str().map(str::to_string))
                    .collect(),
                // pageon's own action method (`Pageon.act`) may type a handle.
                secrets: serde_json::from_str::<serde_json::Value>(message)
                    .ok()
                    .filter(|m| match op {
                        Op::Cdp { .. } => m["method"] == "Pageon.act",
                        Op::Bidi { .. } => m["method"] == "pageon:act",
                        _ => false,
                    })
                    .and_then(|m| Action::from_wire(&m["params"]["action"]).ok())
                    .and_then(|a| typed_secret(&a))
                    .into_iter()
                    .collect(),
                step: None,
            },
            Op::Observe { tab: t, .. }
            | Op::Popup { tab: t, .. }
            | Op::View { tab: t, .. }
            | Op::Read { tab: t, .. }
            | Op::Audit { tab: t }
            | Op::CrawlFacts { tab: t, .. }
            | Op::Status { tab: t }
            | Op::Screenshot { tab: t, .. }
            | Op::Crop { tab: t, .. }
            | Op::Url { tab: t }
            | Op::Close { tab: t, .. } => Self {
                grant: tab(t),
                ..Self::default()
            },
            _ => Self::default(),
        }
    }
}

/// Most begun reads in flight per session (Lightpanda allows 40–256 transfers, Chromium 1024
/// per frame); past it, reads are fetched one by one.
const MAX_IN_FLIGHT: usize = 256;

/// A begun request's URL and cookie scope: what its answer's cookies take.
type Scope = (Option<url::Url>, Option<pageon_env::CookieScope>);

/// Prepares a request of the content process as the command being served allows: where it may
/// go is the broker's word, `secret:` labels are dropped, and the broker's cookies are
/// attached. Every request of the content process passes here.
fn prepare(
    req: &mut pageon_env::Request,
    serving: &Serving,
    jar: &mut BrokerJar,
    branch: bool,
) -> Result<Scope, pageon_env::NetError> {
    serving.grant.apply(req)?;
    req.labels.retain(|l| !l.starts_with("secret:"));
    // The transport writes the message's framing and its host; a page's scripts may not either.
    req.headers.retain(|(k, _)| {
        ![
            "host",
            "content-length",
            "transfer-encoding",
            "connection",
            "upgrade",
            "te",
            "trailer",
        ]
        .iter()
        .any(|h| k.eq_ignore_ascii_case(h))
    });
    // A branch's reads do not make origins known: the real first request to an
    // origin keeps its `first-contact` label (and the guard's look).
    if branch {
        req.labels.push("lookahead".into());
    }
    // Cookies go along a realtime handshake as for its http(s) URL.
    let mut url = url::Url::parse(&req.url).ok();
    if let Some(u) = &mut url {
        let http = match u.scheme() {
            "ws" => Some("http"),
            "wss" => Some("https"),
            _ => None,
        };
        if let Some(http) = http {
            let _ = u.set_scheme(http);
        }
    }
    let scope = req.cookie_scope.clone();
    if let (Some(u), Some(sc)) = (&url, &scope) {
        jar.attach(req, u, sc);
    }
    Ok((url, scope))
}

/// Answers one `Env` call of the content process, deciding from the command being served
/// what the content process may have (P-04): never its word for the private network,
/// secrets, steps or `secret:` labels.
fn answer<E: Env>(
    env: &E,
    serving: &mut Serving,
    jar: &mut BrokerJar,
    branch: bool,
    call: EnvCall,
) -> EnvReply {
    match call {
        // Reads only; each prepared as one `Fetch` would be.
        EnvCall::FetchAll(reqs) if reqs.iter().all(|r| r.method == "GET" && !r.is_write()) => {
            let mut scopes = Vec::with_capacity(reqs.len());
            let mut sent = Vec::with_capacity(reqs.len());
            for mut req in reqs {
                scopes.push(prepare(&mut req, serving, jar, branch).inspect(|_| sent.push(req)));
            }
            let mut answers = env.fetch_all(&sent).into_iter();
            let answers = scopes
                .into_iter()
                .map(|scope| {
                    let (url, scope) = scope?;
                    let mut r = answers
                        .next()
                        .unwrap_or_else(|| Err(pageon_env::NetError::Network("no answer".into())));
                    if let (Ok(resp), Some(u)) = (&mut r, &url) {
                        jar.take(&mut resp.headers, u, scope.as_ref());
                    }
                    r
                })
                .collect();
            EnvReply::FetchAll(Some(answers))
        }
        EnvCall::FetchAll(_) => EnvReply::FetchAll(None),
        // Prepared as a `Fetch` under the command that begins them; a lookahead decides
        // each request on its own.
        EnvCall::Begin { mut req, now } if !branch && jar.begun.len() < MAX_IN_FLIGHT => {
            let (url, scope) = match prepare(&mut req, serving, jar, branch) {
                Ok(s) => s,
                Err(e) => return EnvReply::Begun(Some(pageon_env::Begun::Done(Err(e)))),
            };
            let begun = env.begin(&req, now);
            match begun {
                Some(pageon_env::Begun::Ticket(t)) => {
                    jar.begun.insert(t, (url, scope));
                    EnvReply::Begun(Some(pageon_env::Begun::Ticket(t)))
                }
                Some(pageon_env::Begun::Done(mut r)) => {
                    if let (Ok(resp), Some(u)) = (&mut r, &url) {
                        jar.take(&mut resp.headers, u, scope.as_ref());
                    }
                    EnvReply::Begun(Some(pageon_env::Begun::Done(r)))
                }
                None => EnvReply::Begun(None),
            }
        }
        EnvCall::Begin { .. } => EnvReply::Begun(None),
        EnvCall::Arrivals { now, wait_ms } => {
            let mut a = env.arrivals(now, wait_ms);
            a.answers.retain_mut(|(t, r)| {
                let Some((url, scope)) = jar.begun.remove(t) else {
                    return false;
                };
                if let (Ok(resp), Some(u)) = (r, &url) {
                    jar.take(&mut resp.headers, u, scope.as_ref());
                }
                true
            });
            EnvReply::Arrivals(a)
        }
        EnvCall::Fetch(mut req) => {
            let (url, scope) = match prepare(&mut req, serving, jar, branch) {
                Ok(s) => s,
                Err(e) => return EnvReply::Fetch(Err(e)),
            };
            let mut r = env.fetch(&req);
            if let (Ok(resp), Some(u)) = (&mut r, &url) {
                jar.take(&mut resp.headers, u, scope.as_ref());
            }
            EnvReply::Fetch(r)
        }
        EnvCall::Now => {
            let now = env.now_ms();
            if let Ok(t) = &now {
                jar.now = *t;
            }
            EnvReply::Num(now)
        }
        EnvCall::Random => EnvReply::Num(env.random_u64()),
        EnvCall::Secret { name, origin } => match serving.secrets.iter().position(|n| *n == name) {
            Some(i) => {
                serving.secrets.remove(i);
                EnvReply::Secret(env.secret(&name, &origin))
            }
            None => EnvReply::Secret(Err(pageon_env::NetError::Blocked(format!(
                "secret://{name} was not asked for by the agent (only a type action may use it)"
            )))),
        },
        EnvCall::File { name, origin } => match serving.files.iter().position(|n| *n == name) {
            Some(i) => {
                serving.files.remove(i);
                EnvReply::File(env.file(&name, &origin))
            }
            None => EnvReply::File(Err(pageon_env::NetError::Blocked(format!(
                "file \"{name}\" was not asked for by the agent (only an upload may use it)"
            )))),
        },
        EnvCall::Passkey(call) => EnvReply::Passkey(match &*call {
            pageon_env::PasskeyCall::Available => env.passkey(&call),
            _ if serving.passkeys => env.passkey(&call),
            _ => Ok(pageon_env::PasskeyReply::Refused {
                name: "NotAllowedError".into(),
                message: "passkeys are used only during the agent's actions".into(),
            }),
        }),
        EnvCall::Stream(call) => EnvReply::Stream(stream(env, serving, jar, branch, *call)),
        EnvCall::Preconnect(req) => {
            // Only the URL and method come from the content process; the grant is the
            // command's. A lookahead opens nothing.
            if !branch && req.method == "GET" && serving.preconnects < MAX_PRECONNECTS {
                serving.preconnects += 1;
                let mut hint = pageon_env::Request::get(&req.url);
                hint.source = req.source.clone();
                if serving.grant.apply(&mut hint).is_ok() {
                    env.preconnect(&hint);
                }
            }
            EnvReply::Flag(true)
        }
        EnvCall::Records => EnvReply::Flag(env.recorder().is_some()),
        EnvCall::Profile => EnvReply::Profile(env.profile()),
        EnvCall::Step(mut step) => {
            // One step per agent command, described by what the broker sent; the content
            // process supplies only what it observed.
            if let Some((action, input)) = serving.step.take()
                && let Some(r) = env.recorder()
            {
                step.action = action;
                step.input = input;
                r.step(*step);
            }
            EnvReply::Flag(true)
        }
    }
}

/// A realtime connection call of the content process. A lookahead branch opens nothing,
/// receives nothing and closes nothing of the real page (its sends never get here: they are
/// held); otherwise as for a fetch: the broker's `allow_private`, its `HttpOnly` cookies on the
/// handshake, no labels from the content process.
fn stream<E: Env>(
    env: &E,
    serving: &Serving,
    jar: &mut BrokerJar,
    branch: bool,
    call: pageon_env::StreamCall,
) -> Result<pageon_env::StreamReply, pageon_env::NetError> {
    use pageon_env::{StreamCall, StreamReply};
    match call {
        StreamCall::Open { mut req, kind } => {
            if branch {
                return Err(pageon_env::NetError::Blocked(
                    "a lookahead does not open realtime connections".into(),
                ));
            }
            let (http, scope) = prepare(&mut req, serving, jar, branch)?;
            let url = req.url.clone();
            let mut r = env.stream(&StreamCall::Open { req, kind });
            if let Ok(StreamReply::Opened { id, headers, .. }) = &mut r {
                jar.streams.insert(*id, url);
                if let Some(u) = &http {
                    jar.take(headers, u, scope.as_ref());
                }
            }
            r
        }
        StreamCall::Send { id, mut req, text } => {
            // The connection ID selects the real destination. Never let a renderer
            // substitute another origin or label a frame as a read.
            if req.method != "SEND" || jar.streams.get(&id) != Some(&req.url) {
                return Err(pageon_env::NetError::Blocked("invalid stream send".into()));
            }
            // Cookies belong to the handshake.
            req.cookie_scope = None;
            prepare(&mut req, serving, jar, branch)?;
            env.stream(&StreamCall::Send { id, req, text })
        }
        StreamCall::Close { .. } if branch => Ok(StreamReply::Done),
        StreamCall::Poll { .. } if branch => Ok(StreamReply::Events(Vec::new())),
        StreamCall::Close { id, code, reason } => {
            jar.streams.remove(&id);
            env.stream(&StreamCall::Close { id, code, reason })
        }
        StreamCall::Poll { now, wait_ms } => env.stream(&StreamCall::Poll { now, wait_ms }),
    }
}

/// The `HttpOnly` cookies, kept by the broker only: the content process never sees them
/// (P-04). Its clock is the last time the broker gave the content process (deterministic
/// in replay).
#[derive(Debug, Default, Clone)]
pub(crate) struct BrokerJar {
    jar: pageon_net::cookie::Jar,
    now: u64,
    /// Begun reads in flight: ticket → the URL and cookie scope their answer's cookies take.
    begun: std::collections::HashMap<u64, Scope>,
    /// Names of cookies servers set without `HttpOnly`: they live in the content process.
    plain: std::collections::BTreeSet<String>,
    /// The realtime connections the broker holds for the session (closed on a clear).
    streams: std::collections::BTreeMap<u64, String>,
}

impl BrokerJar {
    fn cx<'a>(
        url: &'a url::Url,
        scope: &'a pageon_env::CookieScope,
    ) -> pageon_net::cookie::Context<'a> {
        pageon_net::cookie::Context {
            url,
            top_site: &scope.top_site,
            same_site: scope.same_site,
            top_level_safe_nav: scope.top_level_safe_nav,
            script: false,
        }
    }

    /// Adds the broker's cookies for `url` to a request that carries cookies. The two jars
    /// answer as one: a cookie a script made under the name of an `HttpOnly` one is not sent.
    fn attach(
        &self,
        req: &mut pageon_env::Request,
        url: &url::Url,
        scope: &pageon_env::CookieScope,
    ) {
        let cx = Self::cx(url, scope);
        let ours = self.jar.header(&cx, self.now);
        if ours.is_empty() {
            return;
        }
        let names: Vec<&str> = self
            .jar
            .matching(&cx, self.now)
            .iter()
            .map(|c| c.name.as_str())
            .collect();
        let mut pairs: Vec<String> = Vec::new();
        req.headers.retain(|(k, v)| {
            let cookie = k.eq_ignore_ascii_case("cookie");
            if cookie {
                pairs.extend(
                    v.split(';')
                        .map(str::trim)
                        .filter(|p| {
                            let name = p.split_once('=').map_or("", |(n, _)| n);
                            !p.is_empty() && (!names.contains(&name) || self.plain.contains(name))
                        })
                        .map(str::to_string),
                );
            }
            !cookie
        });
        pairs.push(ours);
        req.headers.push(("cookie".into(), pairs.join("; ")));
    }

    /// Takes the `HttpOnly` cookies out of a response, stored when the request carried
    /// cookies. One jar's rules hold over both: the later of two cookies with the same name,
    /// domain and path replaces the other.
    fn take(
        &mut self,
        headers: &mut Vec<(String, String)>,
        url: &url::Url,
        scope: Option<&pageon_env::CookieScope>,
    ) {
        let now = self.now;
        headers.retain_mut(|(k, v)| {
            if !k.eq_ignore_ascii_case("set-cookie") {
                return true;
            }
            let ours = pageon_env::is_http_only(v);
            // Without credentials no cookie is stored, here or there.
            let Some(sc) = scope else { return !ours };
            let name = v
                .split(['=', ';'])
                .next()
                .unwrap_or_default()
                .trim()
                .to_string();
            let stored = self.jar.set(v, &Self::cx(url, sc), now).is_ok();
            self.jar.retain(|c| c.http_only);
            if !ours {
                if stored {
                    self.plain.insert(name);
                }
                return true;
            }
            if !stored || !self.plain.remove(&name) {
                return false;
            }
            // The content process holds a cookie of that name: it goes, unnamed otherwise.
            let place: String = v
                .split(';')
                .skip(1)
                .filter(|a| {
                    let a = a.trim().to_ascii_lowercase();
                    ["domain=", "path=", "samesite=", "secure", "partitioned"]
                        .iter()
                        .any(|p| a.starts_with(p))
                })
                .map(|a| format!(";{a}"))
                .collect();
            *v = format!("{name}={place}; Max-Age=0");
            true
        });
    }
}

/// Appends `items` to the array at `path` of the reply with id `id` among `out`.
fn merge_reply(
    out: &mut [String],
    id: &serde_json::Value,
    path: &[&str],
    items: Vec<serde_json::Value>,
) {
    if items.is_empty() {
        return;
    }
    for m in out.iter_mut() {
        let Ok(mut v) = serde_json::from_str::<serde_json::Value>(m) else {
            continue;
        };
        if v["id"] != *id {
            continue;
        }
        let mut at = &mut v;
        for k in path {
            at = &mut at[*k];
        }
        if let Some(a) = at.as_array_mut() {
            a.extend(items);
            *m = v.to_string();
        }
        return;
    }
}

/// A lookahead branch in progress.
struct Branch {
    fixture: Option<pageon_env::Replay>,
    unavailable: bool,
    outcomes: Vec<crate::Outcome>,
    pending: Option<Pending>,
    /// Cutoff for work, before the bounded wait for stop acknowledgement.
    until: std::time::Instant,
    timed_out: bool,
}

impl Branch {
    #[allow(clippy::disallowed_methods)] // Wall time, independent of the page clock.
    fn expired(&self) -> bool {
        Instant::now() >= self.until
    }
}

/// How long a lookahead branch may run (wall time).
const BRANCH_DEADLINE: std::time::Duration = std::time::Duration::from_secs(10);

/// A request a lookahead held back (`POST https://shop.test/orders`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Pending {
    /// Method.
    pub method: String,
    /// URL.
    pub url: String,
}

impl fmt::Display for Lookahead {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.display_for(crate::Surface::Rust).fmt(f)
    }
}

impl Lookahead {
    pub(crate) fn display_for(&self, surface: crate::Surface) -> impl fmt::Display + '_ {
        fmt::from_fn(move |f| {
            if self.live_reads {
                let sent = self
                    .outcomes
                    .iter()
                    .flat_map(|o| &o.requests)
                    .filter(|r| {
                        !r.from_cache && !matches!(r.outcome, pageon_net::Outcome::Blocked(_))
                    })
                    .count();
                write!(
                    f,
                    "lookahead (the page is unchanged; writes were held, {sent} read(s) sent)"
                )?;
            } else {
                f.write_str(
                    "lookahead (the page is unchanged; writes were held, offline prediction)",
                )?;
            }
            if self.unavailable {
                f.write_str(
                    "
preview unavailable: the branch needed an unavailable resource",
                )?;
            }
            // The observation starts with the actions' outcome lines; without one, list them.
            if self.observation.is_none() {
                for o in &self.outcomes {
                    write!(f, "\n{o}")?;
                }
            }
            if let Some(e) = &self.error {
                write!(f, "\nerror: {e}\n  {}", e.guidance_for(surface))?;
            }
            if let Some(p) = &self.pending {
                write!(
                    f,
                    "\npending: {} {} (held; do the action for real to send it)",
                    p.method, p.url
                )?;
            }
            if self.timed_out {
                f.write_str("\ntimed out: the lookahead ran past 10 s and was stopped")?;
            }
            if let Some(o) = &self.observation {
                write!(f, "\n{o}")?;
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The macOS cage runs without procage's link check (D124): that is sound only while it
    /// grants no write and reads nothing beyond system libraries and its own binary. Fork is
    /// granted only for lookahead.
    #[test]
    fn the_cage_writes_nothing_and_forks_only_for_lookahead() {
        let program = AbsPath::new("/opt/pageon/bin/pageon").unwrap();
        for fork in [false, true] {
            let p = policy(&program, fork).unwrap();
            assert_eq!(p.process.fork, fork);
            for rule in &p.fs {
                assert!(
                    matches!(rule.access, Access::Read | Access::Exec),
                    "{rule:?}"
                );
                let allowed = match &rule.target {
                    FsTarget::Literal(path) => path == &program || cfg!(target_os = "linux"),
                    FsTarget::Subpath(path) => {
                        ["/System/Library", "/usr/lib"].contains(&path.to_string().as_str())
                    }
                    _ => false,
                };
                assert!(allowed, "{rule:?}");
            }
        }
    }

    #[test]
    fn exact_deadline_is_expired() {
        let budget = Duration::from_secs(2);
        let deadline = Deadline::new(budget, None);
        let tick = Duration::from_nanos(1);
        assert_eq!(deadline.after(budget - tick), Ok(tick));
        assert!(deadline.after(budget).is_err());
        assert!(deadline.after(budget + tick).is_err());
        assert!(
            Deadline::new(budget, Some(deadline.start))
                .remaining()
                .is_err()
        );
    }

    use std::cell::RefCell;

    #[test]
    fn slow_cleanup_keeps_the_original_failure() {
        let timeout = Err(std::io::ErrorKind::TimedOut.into());
        assert_eq!(
            end_reason("lost channel".into(), timeout),
            "lost channel. The content process did not end within 5 s"
        );
    }

    /// An environment that keeps every request it is asked for.
    #[derive(Default)]
    struct Seen(RefCell<Vec<pageon_env::Request>>);

    impl Env for Seen {
        fn fetch(
            &self,
            req: &pageon_env::Request,
        ) -> Result<pageon_env::Response, pageon_env::NetError> {
            self.0.borrow_mut().push(req.clone());
            Err(pageon_env::NetError::ReplayMiss(String::new()))
        }
        fn now_ms(&self) -> Result<u64, pageon_env::NetError> {
            Ok(0)
        }
        fn random_u64(&self) -> Result<u64, pageon_env::NetError> {
            Ok(0)
        }
        fn preconnect(&self, req: &pageon_env::Request) {
            let mut hint = req.clone();
            hint.method = "PRECONNECT".into();
            self.0.borrow_mut().push(hint);
        }
    }

    /// A renderer's preconnect hints carry the command's grant, are capped per command, and
    /// open nothing from a lookahead.
    #[test]
    fn preconnect_hints_are_the_brokers_to_shape() {
        let env = Seen::default();
        let mut tabs = std::collections::HashMap::new();
        tabs.insert(1, Grant::default());
        let mut serving = Serving::of(&act(1, "click e1", false), &tabs);
        for i in 0..100 {
            let mut req = pageon_env::Request::get(format!("https://o{i}.test/"));
            req.allow_private = true;
            req.headers.push(("cookie".into(), "stolen=1".into()));
            let call = EnvCall::Preconnect(Box::new(req));
            let _ = answer(&env, &mut serving, &mut BrokerJar::default(), false, call);
        }
        let call = EnvCall::Preconnect(Box::new(pageon_env::Request::get("https://late.test/")));
        let mut fresh = Serving::of(&act(1, "click e1", false), &tabs);
        let _ = answer(&env, &mut fresh, &mut BrokerJar::default(), true, call);
        let seen = env.0.borrow();
        assert_eq!(seen.len(), MAX_PRECONNECTS);
        assert!(
            seen.iter()
                .all(|r| !r.allow_private && r.headers.is_empty())
        );
    }

    fn act(tab: u32, a: &str, person: bool) -> Op {
        Op::Act {
            tab,
            action: a.parse().unwrap_or_else(|e| panic!("{e}")),
            person,
        }
    }

    fn private_req() -> EnvCall {
        let mut r = pageon_env::Request::get("http://127.0.0.1:9/admin");
        r.allow_private = true;
        r.loopback_only = true;
        r.labels = vec!["secret:pw".into(), "tool:x".into()];
        EnvCall::Fetch(Box::new(r))
    }

    #[test]
    fn broker_checks_frame_identity_before_policy() {
        use pageon_env::{NetError, Request, StreamCall};
        let env = Seen::default();
        let mut jar = BrokerJar::default();
        let url = "wss://shop.test/updates";
        jar.streams.insert(1, url.into());
        for (id, method, target) in [
            (1, "GET", url),
            (1, "SEND", "wss://other.test/updates"),
            (2, "SEND", url),
        ] {
            let mut req = Request::get(target);
            req.method = method.into();
            let call = StreamCall::Send {
                id,
                req,
                text: true,
            };
            assert!(
                matches!(stream(&env, &Serving::default(), &mut jar, false, call),
                Err(NetError::Blocked(reason)) if reason == "invalid stream send")
            );
        }
    }

    #[test]
    fn loopback_permissions_are_checked_again_by_the_broker() {
        let env = Seen::default();
        for (origin, want) in [
            ("http://127.0.0.1:9", true),
            ("http://127.0.0.1:10", false),
            ("https://127.0.0.1:9", false),
            ("http://localhost:9", false),
        ] {
            let tabs = std::collections::HashMap::from([(
                1,
                Grant {
                    loopback: pageon_env::Loopback::Origin(origin.into()),
                    ..Grant::default()
                },
            )]);
            let mut serving = Serving::of(&act(1, "click e1", false), &tabs);
            let _ = answer(
                &env,
                &mut serving,
                &mut BrokerJar::default(),
                false,
                private_req(),
            );
            let seen = env
                .0
                .borrow_mut()
                .pop()
                .unwrap_or_else(|| panic!("no request"));
            assert!(!seen.allow_private);
            assert_eq!(seen.loopback_only, want, "{origin}");
        }
    }

    /// P-04: the private network is the broker's decision, per tab.
    #[test]
    fn allow_private_comes_from_the_served_command() {
        let env = Seen::default();
        let mut tabs = std::collections::HashMap::new();
        tabs.insert(1, Grant::default());
        tabs.insert(
            2,
            Grant {
                private: true,
                loopback: Default::default(),
                ..Grant::default()
            },
        );
        for (op, want) in [
            (act(1, "click e1", false), false),
            (act(2, "click e1", false), true),
            (
                Op::Observe {
                    tab: 9,
                    full: false,
                    detail: None,
                    budget: None,
                },
                false,
            ),
            (
                Op::Open {
                    url: "http://127.0.0.1/".into(),
                    options: LoadOptions {
                        allow_private_network: true,
                        ..LoadOptions::default()
                    },
                },
                true,
            ),
        ] {
            let mut serving = Serving::of(&op, &tabs);
            let _ = answer(
                &env,
                &mut serving,
                &mut BrokerJar::default(),
                false,
                private_req(),
            );
            let seen = env
                .0
                .borrow_mut()
                .pop()
                .unwrap_or_else(|| panic!("no request"));
            assert_eq!(seen.allow_private, want, "{op:?}");
            assert!(!seen.loopback_only);
            assert_eq!(
                seen.labels,
                vec!["tool:x".to_string()],
                "secret labels dropped"
            );
        }
    }

    /// P-04: a secret only for the handle a served type action types, once.
    #[test]
    fn secrets_only_for_the_typed_handle_once() {
        let env = crate::Secrets::new(Seen::default())
            .with(
                "pw",
                crate::Secret::value("hunter2").origins(["https://a.test"]),
            )
            .with(
                "other",
                crate::Secret::value("x").origins(["https://a.test"]),
            );
        let tabs = std::collections::HashMap::new();
        let ask = |name: &str| EnvCall::Secret {
            name: name.into(),
            origin: "https://a.test".into(),
        };
        let got = |r: EnvReply| match r {
            EnvReply::Secret(r) => r.map_err(|e| e.to_string()),
            other => panic!("{other:?}"),
        };
        for op in [
            Op::Observe {
                tab: 1,
                full: false,
                detail: None,
                budget: None,
            },
            act(1, "click e1", false),
            act(1, "type e3 \"ada\"", false),
        ] {
            let mut serving = Serving::of(&op, &tabs);
            let e = got(answer(
                &env,
                &mut serving,
                &mut BrokerJar::default(),
                false,
                ask("pw"),
            ))
            .unwrap_err();
            assert!(e.contains("not asked for by the agent"), "{op:?}: {e}");
        }
        let mut serving = Serving::of(&act(1, "type e3 secret://pw", false), &tabs);
        assert!(
            got(answer(
                &env,
                &mut serving,
                &mut BrokerJar::default(),
                false,
                ask("other")
            ))
            .is_err(),
            "another name"
        );
        assert_eq!(
            got(answer(
                &env,
                &mut serving,
                &mut BrokerJar::default(),
                false,
                ask("pw")
            ))
            .as_deref(),
            Ok("hunter2")
        );
        assert!(
            got(answer(
                &env,
                &mut serving,
                &mut BrokerJar::default(),
                false,
                ask("pw")
            ))
            .is_err(),
            "once per action"
        );
        let cdp = Op::Cdp {
            message: r#"{"id":1,"method":"Pageon.act","params":{"action":"type e3 secret://pw"}}"#
                .into(),
            options: LoadOptions::default(),
        };
        let structured = Op::Cdp {
            message: r#"{"id":1,"method":"Pageon.act","params":{"action":{"Type":["e3","secret://pw"]}}}"#.into(),
            options: LoadOptions::default(),
        };
        assert_eq!(Serving::of(&structured, &tabs).secrets, ["pw"]);
        let mut serving = Serving::of(&cdp, &tabs);
        assert!(
            got(answer(
                &env,
                &mut serving,
                &mut BrokerJar::default(),
                false,
                ask("pw")
            ))
            .is_ok()
        );
    }

    /// P-04: one step per recordable command, described by the broker.
    #[test]
    fn steps_come_from_the_served_command() {
        let env = pageon_env::Recording::new(Seen::default());
        let tabs = std::collections::HashMap::new();
        let forged = || {
            EnvCall::Step(Box::new(pageon_env::Step {
                action: "click e666 (forged)".into(),
                hash: "0123456789abcdef".into(),
                ..pageon_env::Step::default()
            }))
        };
        for op in [
            Op::Observe {
                tab: 1,
                full: false,
                detail: None,
                budget: None,
            },
            act(1, "press Enter", true),
        ] {
            let mut serving = Serving::of(&op, &tabs);
            let _ = answer(
                &env,
                &mut serving,
                &mut BrokerJar::default(),
                false,
                forged(),
            );
        }
        let mut serving = Serving::of(&act(1, "click e5", false), &tabs);
        let _ = answer(
            &env,
            &mut serving,
            &mut BrokerJar::default(),
            false,
            forged(),
        );
        let _ = answer(
            &env,
            &mut serving,
            &mut BrokerJar::default(),
            false,
            forged(),
        );
        let steps = env.log().steps;
        assert_eq!(steps.len(), 1, "{steps:#?}");
        assert_eq!(steps[0].action, "click e5");
        assert_eq!(steps[0].input, serde_json::json!({"Click": "e5"}));
        assert_eq!(
            steps[0].hash, "0123456789abcdef",
            "what it observed is kept"
        );
    }

    /// An environment answering every request with cookies, keeping the requests.
    #[derive(Default)]
    struct Sets(RefCell<Vec<pageon_env::Request>>);

    impl Env for Sets {
        fn fetch(
            &self,
            req: &pageon_env::Request,
        ) -> Result<pageon_env::Response, pageon_env::NetError> {
            self.0.borrow_mut().push(req.clone());
            Ok(pageon_env::Response {
                status: 200,
                headers: vec![
                    (
                        "set-cookie".into(),
                        "sid=s3cr3t; Path=/; HttpOnly; Secure".into(),
                    ),
                    ("set-cookie".into(), "theme=dark; Path=/".into()),
                ],
                body: Vec::new(),
                cache: Default::default(),
            })
        }
        fn now_ms(&self) -> Result<u64, pageon_env::NetError> {
            Ok(1_000)
        }
        fn random_u64(&self) -> Result<u64, pageon_env::NetError> {
            Ok(0)
        }
    }

    /// P-04: an HttpOnly cookie never reaches the content process, and goes along
    /// with later requests that carry cookies.
    #[test]
    fn http_only_cookies_stay_in_the_broker() {
        let env = Sets::default();
        let mut jar = BrokerJar::default();
        let mut serving = Serving::default();
        let scope = pageon_env::CookieScope {
            top_site: "https://a.test".into(),
            same_site: true,
            top_level_safe_nav: true,
        };
        let req = |cookie: Option<&str>, scope: Option<pageon_env::CookieScope>| {
            let mut r = pageon_env::Request::get("https://a.test/account");
            if let Some(c) = cookie {
                r.headers.push(("cookie".into(), c.into()));
            }
            r.cookie_scope = scope;
            EnvCall::Fetch(Box::new(r))
        };
        let _ = answer(&env, &mut serving, &mut jar, false, EnvCall::Now);
        let reply = answer(
            &env,
            &mut serving,
            &mut jar,
            false,
            req(None, Some(scope.clone())),
        );
        let EnvReply::Fetch(Ok(resp)) = reply else {
            panic!("{reply:?}")
        };
        let text = format!("{:?}", resp.headers);
        assert!(
            !text.contains("s3cr3t") && text.contains("theme=dark"),
            "{text}"
        );
        // The next request with cookies carries the broker's sid after the page's own.
        let _ = answer(
            &env,
            &mut serving,
            &mut jar,
            false,
            req(Some("theme=dark"), Some(scope)),
        );
        let sent = env
            .0
            .borrow()
            .last()
            .cloned()
            .unwrap_or_else(|| panic!("no request"));
        let cookie = sent
            .headers
            .iter()
            .find(|(k, _)| k == "cookie")
            .map(|(_, v)| v.clone());
        assert_eq!(cookie.as_deref(), Some("theme=dark; sid=s3cr3t"));
        // A request without cookies (credentials omitted) gets none, and the content process does
        // not frame messages.
        let mut bare = pageon_env::Request::get("https://a.test/account");
        for (k, v) in [
            ("Transfer-Encoding", "chunked"),
            ("host", "b.test"),
            ("accept", "*/*"),
        ] {
            bare.headers.push((k.into(), v.into()));
        }
        let bare = EnvCall::Fetch(Box::new(bare));
        let _ = answer(&env, &mut serving, &mut jar, false, bare);
        let sent = env
            .0
            .borrow()
            .last()
            .cloned()
            .unwrap_or_else(|| panic!("no request"));
        assert_eq!(sent.headers, [("accept".to_string(), "*/*".to_string())]);
    }

    /// Neither jar shadows the other: the later cookie of a name, domain and path is the one
    /// sent, a script's cookie does not stand beside the server's, and paths count.
    #[test]
    fn two_jars_answer_as_one() {
        let url = url::Url::parse("https://a.test/account/x").unwrap();
        let scope = pageon_env::CookieScope {
            top_site: "https://a.test".into(),
            same_site: true,
            top_level_safe_nav: true,
        };
        let set = |jar: &mut BrokerJar, line: &str, sc: Option<&pageon_env::CookieScope>| {
            let mut r = pageon_env::Response {
                status: 200,
                headers: vec![("set-cookie".into(), line.into())],
                body: Vec::new(),
                cache: pageon_env::CacheUse::Network,
            };
            jar.take(&mut r.headers, &url, sc);
            r.headers.pop().map(|(_, v)| v)
        };
        let sent = |jar: &BrokerJar, own: &str| {
            let mut r = pageon_env::Request::get(url.as_str());
            r.headers.push(("cookie".into(), own.into()));
            jar.attach(&mut r, &url, &scope);
            r.headers.pop().map(|(_, v)| v).unwrap_or_default()
        };
        let mut jar = BrokerJar::default();
        assert_eq!(set(&mut jar, "sid=S; Path=/; HttpOnly", Some(&scope)), None);
        // A script's `sid` is not sent beside it.
        assert_eq!(sent(&jar, "sid=fake; theme=dark"), "theme=dark; sid=S");
        // With a value the attribute counts too, here as in the page's jar.
        assert_eq!(
            set(&mut jar, "sid=S; Path=/; HttpOnly=true", Some(&scope)),
            None
        );
        // Another path's cookie, or one answered without credentials, replaces nothing.
        assert!(set(&mut jar, "sid=P; Path=/account", Some(&scope)).is_some());
        assert!(set(&mut jar, "sid=N; Path=/", None).is_some());
        assert_eq!(sent(&jar, "sid=P"), "sid=P; sid=S");
        // The same cookie without HttpOnly replaces the broker's.
        assert!(set(&mut jar, "sid=O; Path=/", Some(&scope)).is_some());
        assert_eq!(sent(&jar, "sid=O"), "sid=O");
        // And back: the content process is told to drop its own, without the value.
        let told = set(&mut jar, "sid=T0P; Path=/; Secure; HttpOnly", Some(&scope)).unwrap();
        assert_eq!(told, "sid=; Path=/; Secure; Max-Age=0");
        assert_eq!(sent(&jar, ""), "sid=T0P");
    }

    #[test]
    fn an_http_only_cookie_set_over_bidi_is_not_told() {
        let set = |http_only: bool| {
            let m = serde_json::json!({"id": 1, "method": "storage.setCookie", "params": {"cookie":
                {"name": "sid", "value": {"type": "string", "value": "S3"}, "domain": "a.test",
                 "httpOnly": http_only}}});
            keep_http_only(&m.to_string(), &m, 1_000)
        };
        let (told, kept) = set(true);
        assert!(!told.contains("S3"), "{told}");
        assert_eq!(kept.map(|c| c.value).as_deref(), Some("S3"));
        let (told, kept) = set(false);
        assert!(told.contains("S3") && kept.is_none(), "{told}");
    }

    /// A content process asks for the disk in every way it can send a request: the broker
    /// refuses, unless the operator allowed files.
    #[test]
    fn no_request_reads_the_disk_unasked() {
        use pageon_env::{Request, StreamCall, StreamKind};
        let ask = |grant: Grant| {
            let env = Seen::default();
            let mut serving = Serving {
                grant,
                ..Serving::default()
            };
            for url in [
                "file:///etc/passwd",
                "FILE:///etc/passwd",
                " file:/etc/passwd",
                "fi\nle:///etc/passwd",
            ] {
                let get = || Request::get(url);
                for call in [
                    EnvCall::Fetch(Box::new(get())),
                    EnvCall::FetchAll(vec![get()]),
                    EnvCall::Begin {
                        req: Box::new(get()),
                        now: 0,
                    },
                    EnvCall::Preconnect(Box::new(get())),
                    EnvCall::Stream(Box::new(StreamCall::Open {
                        req: get(),
                        kind: StreamKind::EventSource,
                    })),
                ] {
                    let _ = answer(&env, &mut serving, &mut BrokerJar::default(), false, call);
                }
            }
            env.0.into_inner().len()
        };
        assert_eq!(ask(Grant::default()), 0);
        let allowed = LoadOptions {
            allow_files: true,
            ..LoadOptions::default()
        };
        assert!(ask(Grant::of(&allowed)) > 0);
    }

    /// [`Sets`] that sends nothing until asked for what arrived.
    #[derive(Default)]
    struct Later(Sets, RefCell<Vec<(u64, pageon_env::Request)>>);

    impl Env for Later {
        fn fetch(
            &self,
            req: &pageon_env::Request,
        ) -> Result<pageon_env::Response, pageon_env::NetError> {
            self.0.fetch(req)
        }
        fn begin(&self, req: &pageon_env::Request, _: u64) -> Option<pageon_env::Begun> {
            let t = pageon_env::next_ticket();
            self.1.borrow_mut().push((t, req.clone()));
            Some(pageon_env::Begun::Ticket(t))
        }
        fn arrivals(&self, _: u64, _: u64) -> pageon_env::Arrivals {
            let answers = self
                .1
                .borrow_mut()
                .drain(..)
                .map(|(t, r)| (t, self.0.fetch(&r)))
                .collect();
            pageon_env::Arrivals {
                answers,
                waited_ms: 0,
            }
        }
        fn now_ms(&self) -> Result<u64, pageon_env::NetError> {
            Ok(1_000)
        }
        fn random_u64(&self) -> Result<u64, pageon_env::NetError> {
            Ok(0)
        }
    }

    /// A read the content process begins is prepared as a `Fetch` (the command's word on the
    /// private network, no `secret:` labels), its HttpOnly cookie stays in the broker, and
    /// writes, lookaheads and unknown tickets get nothing.
    #[test]
    fn begun_reads_are_prepared_by_the_broker_and_keep_cookies_in_it() {
        let env = Later::default();
        let mut jar = BrokerJar::default();
        let mut serving = Serving::default();
        let scope = pageon_env::CookieScope {
            top_site: "https://a.test".into(),
            same_site: true,
            top_level_safe_nav: true,
        };
        let begin = |method: &str, url: &str, scope: Option<pageon_env::CookieScope>| {
            let mut r = pageon_env::Request::get(url);
            r.method = method.into();
            r.allow_private = true;
            r.labels.push("secret:pin".into());
            r.cookie_scope = scope;
            EnvCall::Begin {
                req: Box::new(r),
                now: 0,
            }
        };
        let _ = answer(&env, &mut serving, &mut jar, false, EnvCall::Now);
        let reply = answer(
            &env,
            &mut serving,
            &mut jar,
            false,
            begin("GET", "https://a.test/account", Some(scope.clone())),
        );
        assert!(
            matches!(reply, EnvReply::Begun(Some(pageon_env::Begun::Ticket(_)))),
            "{reply:?}"
        );
        let sent = env.1.borrow()[0].1.clone();
        assert!(
            !sent.allow_private,
            "the page cannot grant itself the private network"
        );
        assert!(!sent.labels.iter().any(|l| l.starts_with("secret:")));
        let reply = answer(
            &env,
            &mut serving,
            &mut jar,
            false,
            EnvCall::Arrivals { now: 0, wait_ms: 0 },
        );
        let EnvReply::Arrivals(a) = reply else {
            panic!("{reply:?}")
        };
        let text = format!("{:?}", a.answers);
        assert!(
            !text.contains("s3cr3t") && text.contains("theme=dark"),
            "{text}"
        );
        // The broker's sid goes along with the next request with cookies.
        let _ = answer(
            &env,
            &mut serving,
            &mut jar,
            false,
            EnvCall::Fetch(Box::new({
                let mut r = pageon_env::Request::get("https://a.test/next");
                r.headers.push(("cookie".into(), "theme=dark".into()));
                r.cookie_scope = Some(scope.clone());
                r
            })),
        );
        let last = env.0.0.borrow().last().cloned();
        let cookie = last.and_then(|r| {
            r.headers
                .iter()
                .find(|(k, _)| k == "cookie")
                .map(|(_, v)| v.clone())
        });
        assert_eq!(cookie.as_deref(), Some("theme=dark; sid=s3cr3t"));
        // A lookahead begins nothing, read or write: it decides each request on its own.
        for method in ["POST", "GET"] {
            let reply = answer(
                &env,
                &mut serving,
                &mut jar,
                true,
                begin(method, "https://a.test/x", None),
            );
            assert!(matches!(reply, EnvReply::Begun(None)), "{reply:?}");
        }
        // An answer for a ticket the broker did not hand out is dropped.
        env.1
            .borrow_mut()
            .push((u64::MAX, pageon_env::Request::get("https://a.test/other")));
        let reply = answer(
            &env,
            &mut serving,
            &mut jar,
            false,
            EnvCall::Arrivals { now: 0, wait_ms: 0 },
        );
        assert!(
            matches!(&reply, EnvReply::Arrivals(a) if a.answers.is_empty()),
            "{reply:?}"
        );
    }

    /// A staged file only for the upload action naming it, once.
    #[test]
    fn files_only_for_the_upload_once() {
        let path = std::env::temp_dir().join(format!("pageon-sb-file-{}.txt", std::process::id()));
        std::fs::write(&path, b"cv").unwrap_or_else(|e| panic!("{e}"));
        let env = crate::Files::new(Seen::default()).with("cv", &path, ["https://a.test"]);
        let tabs = std::collections::HashMap::new();
        let ask = || EnvCall::File {
            name: "cv".into(),
            origin: "https://a.test".into(),
        };
        let ok = |r: EnvReply| matches!(r, EnvReply::File(Ok(_)));
        let mut jar = BrokerJar::default();
        for op in [act(1, "click e1", false), act(1, "type e3 cv", false)] {
            let mut serving = Serving::of(&op, &tabs);
            assert!(
                !ok(answer(&env, &mut serving, &mut jar, false, ask())),
                "{op:?}"
            );
        }
        let mut serving = Serving::of(&act(1, "upload e7 cv", false), &tabs);
        assert!(ok(answer(&env, &mut serving, &mut jar, false, ask())));
        assert!(
            !ok(answer(&env, &mut serving, &mut jar, false, ask())),
            "once per action"
        );
        let cdp = Op::Cdp {
            message: format!(
                r#"{{"id":1,"method":"DOM.setFileInputFiles","params":{{"files":[{:?}],"nodeId":3}}}}"#,
                path.to_string_lossy()
            ),
            options: LoadOptions::default(),
        };
        let mut serving = Serving::of(&cdp, &tabs);
        let by_path = EnvCall::File {
            name: path.to_string_lossy().into_owned(),
            origin: "https://a.test".into(),
        };
        assert!(
            ok(answer(&env, &mut serving, &mut jar, false, by_path)),
            "a staged path"
        );
        let _ = std::fs::remove_file(&path);
    }
}
