//! The caged content process: its cage, its pipes and their deadlines.

use super::*;

#[derive(Clone, Copy)]
pub(super) struct Deadline {
    pub(super) start: Instant,
    pub(super) limit: Duration,
}

impl Deadline {
    #[allow(clippy::disallowed_methods)] // Broker time must be independent of page time.
    pub(super) fn new(limit: Duration, branch: Option<Instant>) -> Self {
        let start = Instant::now();
        let limit = branch.map_or(limit, |end| limit.min(end.saturating_duration_since(start)));
        Self { start, limit }
    }

    /// Time that does not count: a person was asked.
    pub(super) fn extend(&mut self, by: Duration) {
        self.start = self.start.checked_add(by).unwrap_or(self.start);
    }

    pub(super) fn remaining(self) -> Result<Duration, String> {
        self.after(self.start.elapsed())
    }

    pub(super) fn after(self, elapsed: Duration) -> Result<Duration, String> {
        let left = self.limit.saturating_sub(elapsed);
        if left.is_zero() {
            Err(self.message())
        } else {
            Ok(left)
        }
    }

    pub(super) fn message(self) -> String {
        format!(
            "the content process did not answer within {} s",
            self.limit.as_secs_f64()
        )
    }
}

/// Keep ordinary writes on the fast path. Wait only when the pipe fills.
pub(super) struct TimedPipe<'a> {
    pub(super) pipe: &'a mut ChildStdin,
    pub(super) deadline: Deadline,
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

/// Only the content program and its runtime may be loaded; it forks only for lookahead.
pub(super) fn policy(program: &AbsPath, fork: bool) -> Result<Policy, SandboxError> {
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
pub(super) struct Renderer {
    pub(super) child: Child,
    pub(super) input: ChildStdin,
    pub(super) output: Messages,
    pub(super) startup: SandboxStartup,
    pub(super) receipt: String,
    pub(super) run_memory_bytes: Option<u64>,
}

/// The content process's messages, read by a thread so a silent process can time out.
pub(super) type Messages = std::sync::mpsc::Receiver<Result<FromContent, String>>;

impl Renderer {
    /// Starts the process and waits for its greeting.
    #[allow(clippy::disallowed_methods)] // Host startup is measured independently of the page clock.
    pub(super) fn start(options: &SandboxOptions) -> Result<Self, SandboxError> {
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
    pub(super) fn failed(&mut self, why: String) -> SandboxError {
        let why = end_reason(why, self.child.kill());
        SandboxError::Protocol(
            match memory_reached(&mut self.child, self.run_memory_bytes) {
                Some(bytes) => memory_reason(bytes, &why),
                None => why,
            },
        )
    }
}

/// The pages of a session while another content process takes their place
/// ([`Sandbox::set_aside`]).
pub(crate) struct Aside {
    pub(super) child: Child,
    pub(super) input: ChildStdin,
    pub(super) output: Messages,
    pub(super) tabs: std::collections::HashMap<u32, Grant>,
    pub(super) born: std::collections::HashMap<u32, usize>,
    pub(super) used: std::collections::HashMap<u32, u64>,
    pub(super) receipts: crate::receipt::History,
    pub(super) jar: BrokerJar,
}
