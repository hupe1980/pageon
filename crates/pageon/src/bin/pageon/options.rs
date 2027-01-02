//! The options commands share, checked and turned into a session's configuration.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use clap::{Args, ValueEnum};
use pageon::replay::Driver;
use pageon::{
    Budget, Effect, Env, LoadError, LoadOptions, Sandbox, SandboxOptions, Session, StateFile,
    StorageState,
};
use serde_json::Value;

use crate::duration;
use crate::output::{Output, broken, config_failed, fail};

/// How pages are reached and run: what every command that loads pages needs.
#[derive(Args)]
pub struct NetworkArgs {
    /// Record everything the session used to this file.
    #[arg(long, value_name = "FILE")]
    pub record: Option<PathBuf>,
    /// How long a request may take (`30s`, `2m`); `fetch` gives the whole page this budget and answers with what loaded by then.
    #[arg(long, value_name = "DURATION", default_value = "30s", value_parser = duration::parse)]
    pub timeout: Duration,
    /// Maximum response size in bytes.
    #[arg(long, value_name = "BYTES", default_value_t = 50 * 1024 * 1024)]
    pub max_bytes: u64,
    /// Do not run the page's scripts.
    #[arg(long)]
    pub no_js: bool,
    /// Whether the page may reach the private network (localhost, 10.0.0.0/8, 169.254.0.0/16,
    /// …). Denied by default.
    #[arg(long, value_enum, value_name = "POLICY", default_value_t = PrivateNetwork::Deny)]
    pub private_network: PrivateNetwork,
    /// Run the page in-process instead of the sandbox (pages then run with your rights).
    #[arg(long)]
    pub no_sandbox: bool,
    /// Grant an HTTP(S) destination (repeatable). Live writes also require approval
    /// or a guard. With any --origin or --read-origin, other destinations are refused.
    #[arg(long, value_name = "ORIGIN")]
    pub origin: Vec<String>,
    /// Like --origin, and the agent's writes there are sent without asking anyone: for your own
    /// test server (repeatable). A --guard still decides.
    #[arg(long, value_name = "ORIGIN")]
    pub allow_writes: Vec<String>,
    /// An origin the task may only read (repeatable).
    #[arg(long, value_name = "ORIGIN")]
    pub read_origin: Vec<String>,
    /// Deny all network origins for page requests. File access is controlled separately.
    #[arg(long, conflicts_with_all = ["origin", "read_origin", "allow_writes"])]
    pub deny_network: bool,
    /// Refuse the requests an ad block list names (Adblock Plus syntax, such as EasyList;
    /// repeatable). The pages the agent opens are never refused.
    #[arg(long, value_name = "FILE")]
    pub block: Vec<PathBuf>,
    /// Add a plugin: a folder with `plugin.json` that takes part in requests, pages, actions and
    /// secrets, or gives tools (repeatable). Begin one with `pageon plugin new`.
    #[arg(long, value_name = "DIR")]
    pub plugin: Vec<PathBuf>,
    /// Send every request, WebSocket and event stream through this proxy: http://, https://,
    /// socks5:// (pageon resolves and vets names) or socks5h:// (the proxy resolves), with
    /// credentials in the URL. Without it HTTP_PROXY / HTTPS_PROXY / ALL_PROXY / NO_PROXY apply.
    #[arg(long, value_name = "URL")]
    pub proxy: Option<String>,
    /// Keep the HTTP cache in this directory across runs: revisits reuse fresh responses and
    /// validate stale ones (304) instead of downloading them again. Created readable by you
    /// only; one cache per profile.
    #[arg(long, value_name = "DIR")]
    pub state_dir: Option<PathBuf>,
    /// Ask this program about every request but reads of known origins: one JSON
    /// effect per line on its stdin, one JSON verdict with its id
    /// (`{"id": 7, "verdict": "allow"|"deny"|"ask"}`) per line on its stdout; it fails closed.
    #[arg(long, value_name = "COMMAND", env = "PAGEON_GUARD")]
    pub guard: Option<String>,
    /// Read opened files of a type with this program: it gets the file on its stdin and prints
    /// Markdown, such as `audio/*=transcribe` or `application/pdf=ocr` (repeatable).
    #[arg(long, value_name = "TYPE=COMMAND")]
    pub convert: Vec<String>,
    /// Sign every request with this identity (Web Bot Auth; `pageon identity new`).
    #[arg(long, value_name = "FILE", env = "PAGEON_IDENTITY")]
    pub identity: Option<PathBuf>,
    /// The tag request signatures carry (`web-bot-auth`; a payment network's agent program may
    /// name another, e.g. `agent-browser-auth`).
    #[arg(long, value_name = "TAG", env = "PAGEON_SIGNATURE_TAG")]
    pub signature_tag: Option<String>,
    /// Whether to honour robots.txt: single pages ignore it by default, like a browser; crawls
    /// respect it unless this says `ignore`.
    #[arg(long, value_enum, value_name = "POLICY")]
    pub robots: Option<RobotsArg>,
}

/// What a session adds to reach and run pages: who it is, what it holds and how it may act.
#[derive(Args)]
pub struct SessionArgs {
    #[command(flatten)]
    pub network: NetworkArgs,
    /// The size of the window, for scripts, layout and screenshots, e.g. 390x844 for a phone.
    /// `resize 390x844` changes it in an open tab [default: 1280x720].
    #[arg(long, value_name = "WxH")]
    pub viewport: Option<pageon::Viewport>,
    /// Default answer to confirm and prompt during this session [default: dismiss].
    #[arg(long, value_parser = ["accept", "dismiss"])]
    pub dialogs: Option<String>,
    /// Look up offline fixtures by method and URL (accepts v1). Use pageon replay for step validation.
    #[arg(long, value_name = "FILE", conflicts_with_all = ["record", "proxy", "state_dir", "convert"])]
    pub replay: Option<PathBuf>,
    /// Start with this state: a Playwright storageState file (cookies, localStorage and
    /// IndexedDB) or a cookie array.
    #[arg(long, value_name = "FILE")]
    pub state: Option<PathBuf>,
    /// Keep the session's cookies, localStorage and IndexedDB (Playwright storageState) in this
    /// file, up to date after each action.
    #[arg(long, value_name = "FILE")]
    pub save_state: Option<PathBuf>,
    /// Remember what sites leave with the browser (sign-ins, a check that a person passed) under
    /// this name, and start with it the next time. `pageon forget NAME` deletes it.
    #[arg(long, value_name = "NAME", value_parser = crate::remember::name,
          conflicts_with_all = ["state", "save_state", "replay"])]
    pub remember: Option<String>,
    /// Let sessions, clients, recordings and workflows open local files (file: URLs and paths)
    /// as pages. `fetch` opens the file you name without it; web pages never load local files.
    #[arg(long)]
    pub allow_files: bool,
    /// A secret for `type eN secret://NAME`, bound to ORIGIN (several comma-separated):
    /// NAME@ORIGIN, value from PAGEON_SECRET_<NAME>; NAME:totp@ORIGIN for a TOTP seed (repeatable).
    #[arg(long, value_name = "NAME@ORIGIN")]
    pub secret: Vec<String>,
    /// A file the agent may upload as NAME (`upload eN NAME`), to pages of ORIGIN (several
    /// comma-separated): NAME@ORIGIN=PATH (repeatable). Read when uploaded; never a path the
    /// agent chooses.
    #[arg(long = "file", id = "staged_file", value_name = "NAME@ORIGIN=PATH")]
    pub staged_file: Vec<String>,
    /// Sign in with the passkeys in this store (created 0600 when missing; passkeys a site
    /// creates are added). Keys never reach the page process.
    #[arg(long, value_name = "FILE", env = "PAGEON_PASSKEYS")]
    pub passkeys: Option<PathBuf>,
    /// Who pageon says it is: an automated agent, or a pinned, coherent Chrome.
    #[arg(long, value_enum, value_name = "PROFILE", default_value_t = ProfileArg::Agent, env = "PAGEON_PROFILE")]
    pub profile: ProfileArg,
    /// The Chrome profile's platform: the machine's own (`host`), or another.
    #[arg(long, value_enum, value_name = "PLATFORM", env = "PAGEON_PLATFORM")]
    pub platform: Option<PlatformArg>,
    /// Writes to a site after the agent read another site's content: `allow` (labelled for
    /// the guard and the approver) or `refuse` (unless the approver approves).
    #[arg(long, value_enum, value_name = "POLICY", default_value_t = CrossSiteArg::Allow, env = "PAGEON_CROSS_SITE_WRITES")]
    pub cross_site_writes: CrossSiteArg,
}

/// How much a view may say.
#[derive(Args)]
pub struct ViewBudget {
    /// Token budget (o200k) of the agent views (`ax`, `markdown`).
    #[arg(long, value_name = "TOKENS", default_value_t = 4000)]
    pub budget: usize,
}

impl ViewBudget {
    pub fn tokens(&self) -> Budget {
        Budget::o200k(self.budget)
    }
}

/// `--local` of a command that names its page.
#[derive(Args)]
pub struct Local {
    /// Allow the target's loopback origin, including its port (plus any --origin and
    /// --read-origin).
    #[arg(long, conflicts_with_all = ["private_network", "deny_network"])]
    local: bool,
}

impl Local {
    /// With `--local`: grants the origin of `target`.
    pub fn grant(
        &self,
        target: &str,
        network: &mut NetworkArgs,
        output: &mut Output,
    ) -> Result<(), ExitCode> {
        if self.local {
            network.grant(local_origin(target, output)?);
        }
        Ok(())
    }
}

/// `--local ADDRESS` of a server, whose pages are named later.
#[derive(Args)]
pub struct LocalAddress {
    /// The development server on this machine that pages may use (`localhost:3000`). Grants
    /// that one origin, like `open --local`; other origins of this machine stay refused.
    #[arg(long, value_name = "ADDRESS", conflicts_with = "private_network")]
    local: Option<String>,
}

impl LocalAddress {
    /// With `--local`: grants the origin of the address.
    pub fn grant(&self, network: &mut NetworkArgs, output: &mut Output) -> Result<(), ExitCode> {
        if let Some(address) = &self.local {
            network.grant(local_origin(&pageon::resolve_target(address), output)?);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ProfileArg {
    /// pageon, an automated agent (honest user agent, navigator.webdriver true).
    Agent,
    /// Chrome 159, coherent across TLS, HTTP/2, headers, client hints and scripts.
    Chrome,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CrossSiteArg {
    /// Allow them; the guard and the approver see which sites were read.
    Allow,
    /// Refuse them unless the approver approves.
    Refuse,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum PlatformArg {
    /// This machine's operating system.
    Host,
    /// Windows 11.
    Windows,
    /// macOS.
    Macos,
    /// Linux.
    Linux,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum RobotsArg {
    /// Honour robots.txt (RFC 9309, product token `pageon`).
    Respect,
    /// Do not check it (the default for single pages; crawls too when given).
    Ignore,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum PrivateNetwork {
    /// Refuse loopback, private and link-local destinations.
    Deny,
    /// Allow only localhost and literal loopback addresses in addition to public sites.
    Loopback,
    /// Allow them (local development).
    Allow,
}

/// Checked options: how pages load, the environment and the starting state.
pub struct Prepared {
    pub options: LoadOptions,
    pub config: pageon::Config,
    pub state: Option<StorageState>,
}

impl NetworkArgs {
    /// Grants one origin of this machine.
    fn grant(&mut self, origin: String) {
        self.private_network = PrivateNetwork::Loopback;
        self.origin.push(origin);
    }

    /// The origins that pages may reach.
    pub fn scoped_config(&self) -> pageon::Config {
        let mut config = pageon::Config::new();
        for origin in &self.allow_writes {
            config = config.allow_writes(origin);
        }
        if self.deny_network || !self.origin.is_empty() || !self.read_origin.is_empty() {
            config.origins(&self.origin, &self.read_origin)
        } else {
            config
        }
    }

    fn config(&self) -> Result<pageon::Config, ExitCode> {
        let mut config = self
            .scoped_config()
            .timeout(self.timeout)
            .max_bytes(self.max_bytes);
        if let Some(t) = &self.signature_tag {
            config = config.signature_tag(t);
        }
        for spec in &self.convert {
            config = config.convert(spec);
        }
        if let Some(g) = &self.guard {
            config = config.guard_command(g);
        }
        if !self.block.is_empty() {
            config = config.block(&self.block).map_err(|e| config_failed(&e))?;
        }
        for dir in &self.plugin {
            config = config.plugin(dir).map_err(|e| config_failed(&e))?;
        }
        if let Some(p) = &self.proxy {
            config = config.proxy(p);
        }
        if let Some(d) = &self.state_dir {
            config = config.state_dir(d);
        }
        if let Some(p) = &self.identity {
            config = config.identity(p);
        }
        if let Some(p) = &self.record {
            config = config.record(p);
        }
        Ok(config)
    }

    fn load(&self) -> LoadOptions {
        LoadOptions {
            scripts: !self.no_js,
            allow_private_network: self.private_network == PrivateNetwork::Allow,
            loopback: self.loopback(),
            robots: self.robots == Some(RobotsArg::Respect),
            ..LoadOptions::default()
        }
    }

    /// The local origin pages may use. One granted local origin is also mirrored at the broker
    /// boundary (with --local, other origins may be granted besides: they are not loopback).
    fn loopback(&self) -> pageon::Loopback {
        if self.private_network != PrivateNetwork::Loopback {
            return pageon::Loopback::None;
        }
        let mut local = self
            .origin
            .iter()
            .chain(&self.read_origin)
            .filter_map(|o| url::Url::parse(o).ok())
            .filter(|u| pageon::Loopback::Any.allows(u));
        match (local.next(), local.next()) {
            (Some(url), None) => pageon::Loopback::Origin(url.origin().ascii_serialization()),
            _ => pageon::Loopback::Any,
        }
    }

    /// Whether crawls respect robots.txt: unless told not to.
    pub fn crawl_robots(&self) -> bool {
        self.robots != Some(RobotsArg::Ignore)
    }

    /// These options alone, for a command that signs in nowhere.
    pub fn prepare(&self) -> Result<Prepared, ExitCode> {
        let config = self.config()?;
        check(&config, None)?;
        Ok(Prepared {
            options: self.load(),
            config,
            state: None,
        })
    }
}

impl SessionArgs {
    /// The identity profile these options ask for.
    fn profile(&self) -> pageon::Profile {
        let platform = match self.platform {
            None | Some(PlatformArg::Host) => pageon::Platform::host(),
            Some(PlatformArg::Windows) => pageon::Platform::Windows,
            Some(PlatformArg::Macos) => pageon::Platform::Macos,
            Some(PlatformArg::Linux) => pageon::Platform::Linux,
        };
        match self.profile {
            ProfileArg::Agent => pageon::Profile::agent(),
            ProfileArg::Chrome => pageon::Profile::Chrome(platform),
        }
    }

    /// Checks the options; a refused origin is also told to `output`.
    pub fn prepare(&self, output: Option<&mut Output>) -> Result<Prepared, ExitCode> {
        if self.platform.is_some() && self.profile == ProfileArg::Agent {
            eprintln!(
                "error: --platform applies to --profile chrome\n  add --profile chrome, or drop --platform"
            );
            return Err(ExitCode::from(2));
        }
        let mut config = self
            .network
            .config()?
            .profile(self.profile())
            .refuse_cross_site_writes(self.cross_site_writes == CrossSiteArg::Refuse);
        for spec in &self.secret {
            config = config.secret_spec(spec);
        }
        for spec in &self.staged_file {
            config = config.file_spec(spec);
        }
        if let Some(p) = &self.passkeys {
            config = config.passkeys(p);
        }
        if let Some(p) = &self.replay {
            config = config.replay(p);
        }
        check(&config, output)?;
        Ok(Prepared {
            options: LoadOptions {
                dialogs: if self.dialogs.as_deref() == Some("accept") {
                    pageon::DialogPolicy::Accept
                } else {
                    pageon::DialogPolicy::Dismiss
                },
                allow_files: self.allow_files,
                viewport: self.viewport.unwrap_or_default(),
                ..self.network.load()
            },
            config,
            state: self.starting_state()?,
        })
    }

    /// The state in `--state`.
    fn starting_state(&self) -> Result<Option<StorageState>, ExitCode> {
        if let Some(name) = &self.remember {
            return crate::remember::start(name, &self.profile().name()).map_err(|e| {
                eprintln!("error: --remember: {e}");
                ExitCode::from(2)
            });
        }
        let Some(path) = &self.state else {
            return Ok(None);
        };
        let text = std::fs::read_to_string(path)
            .map_err(|e| fail(&LoadError::Io(format!("{}: {e}", path.display()))))?;
        let state = StorageState::from_json(&text).map_err(|e| {
            fail(&LoadError::Io(format!(
                "{}: not a storageState file or cookie array: {e}",
                path.display()
            )))
        })?;
        let now = self.profile().name();
        if let Some(then) = state.profile.as_ref().filter(|p| **p != now) {
            eprintln!(
                "note: {} was saved under the {then} profile and loads under {now}: sites \
                 bind challenge clearances to the browser that earned them, so a person may \
                 have to clear a challenge again",
                path.display()
            );
        }
        Ok(Some(state))
    }

    /// The file of `--remember` or `--save-state`, with the profile the state is earned under.
    pub fn state_file(&self) -> Option<StateFile> {
        let remembered = self.remember.as_deref().and_then(crate::remember::file);
        let path = remembered.or_else(|| self.save_state.clone())?;
        Some(StateFile::new(path, Some(self.profile().name())))
    }

    /// Writes the state to `--remember` or `--save-state`, if given.
    pub fn save_state(
        &self,
        state: impl FnOnce() -> Result<StorageState, ExitCode>,
    ) -> Result<(), ExitCode> {
        let Some(mut file) = self.state_file() else {
            return Ok(());
        };
        let state = state()?;
        let left_out = file.follow(|_| Ok((0, Some(state))));
        for l in left_out.map_err(|e| fail(&LoadError::Io(e)))? {
            eprintln!("warning: the saved state leaves out {l}");
        }
        Ok(())
    }
}

/// Tells what of `--state` could not be read.
fn left_out(what: Vec<String>) {
    for l in what {
        eprintln!("warning: --state: {l}");
    }
}

/// Prints the warnings of a configuration, or why it is refused.
fn check(config: &pageon::Config, output: Option<&mut Output>) -> Result<(), ExitCode> {
    match config.check() {
        Ok(warnings) => {
            for w in warnings {
                eprintln!("warning: {w}");
            }
            Ok(())
        }
        Err(e) => {
            if let Some(output) = output
                && matches!(e, pageon::ConfigError::Origin(_))
            {
                output.error("invalid_origin", &e.to_string(), &e.guidance());
            }
            Err(config_failed(&e))
        }
    }
}

impl Prepared {
    /// Runs `job` over the session's environment, with the terminal approver when asked.
    pub fn run<T>(
        &self,
        approve: bool,
        job: impl FnOnce(&dyn Env) -> Result<T, ExitCode>,
    ) -> Result<T, ExitCode> {
        let config = if approve {
            self.config.clone().approver(ask)
        } else {
            self.config.clone()
        };
        config.run(job).map_err(|e| config_failed(&e))?
    }

    /// A content process with the starting state.
    pub fn sandbox<'e>(&self, env: &'e dyn Env) -> Result<Sandbox<&'e dyn Env>, ExitCode> {
        let mut sb = Sandbox::new(env, SandboxOptions::default()).map_err(broken)?;
        if let Some(s) = &self.state {
            left_out(sb.set_storage_state(s).map_err(broken)?);
        }
        Ok(sb)
    }

    /// A session in this process with the starting state.
    pub fn session<'e>(&self, env: &'e dyn Env) -> Session<&'e dyn Env> {
        let session = Session::new(env);
        if let Some(s) = &self.state {
            left_out(session.set_storage_state(s));
        }
        session
    }

    /// Runs `job` with a driver of steps: caged, or in this process with `--no-sandbox`.
    pub fn drive<T>(
        &self,
        env: &dyn Env,
        no_sandbox: bool,
        job: impl FnOnce(&mut dyn Driver) -> Result<T, ExitCode>,
    ) -> Result<T, ExitCode> {
        if no_sandbox {
            job(&mut pageon::replay::InProcess::new(&self.session(env)))
        } else {
            job(&mut pageon::replay::Caged::new(&mut self.sandbox(env)?))
        }
    }
}

/// Asks on the terminal whether a write may leave (deny without a terminal).
pub fn ask(effect: &Effect) -> bool {
    use std::io::Read as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    use std::time::Duration;
    let Ok(mut tty) = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open("/dev/tty")
    else {
        eprintln!("policy: {effect} refused (no terminal to ask on)");
        return false;
    };
    eprint!("{}\nallow it once? [y/N] ", effect.question());
    // macOS can report /dev/tty ready before a complete line is available.
    // Wait only while a person is being prompted. Partial input never approves.
    let mut line = [0; 128];
    loop {
        let left = pageon_env::command_remaining().unwrap_or(Duration::MAX);
        if left.is_zero() || pageon_env::PayloadBudget::current_stopped() {
            return false;
        }
        match tty.read(&mut line) {
            Ok(n) => {
                let Ok(answer) = std::str::from_utf8(&line[..n]) else {
                    return false;
                };
                return answer.ends_with('\n') && matches!(answer.trim(), "y" | "Y" | "yes");
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(left.min(Duration::from_millis(20)));
            }
            Err(_) => return false,
        }
    }
}

/// Bind the explicit local shortcut to one parsed HTTP origin before starting a session.
pub fn local_origin(target: &str, output: &mut Output) -> Result<String, ExitCode> {
    if let Ok(url) = url::Url::parse(target)
        && matches!(url.scheme(), "http" | "https")
        && url.username().is_empty()
        && url.password().is_none()
        && pageon::Loopback::Any.allows(&url)
    {
        return Ok(url.origin().ascii_serialization());
    }
    let message = "--local requires a loopback HTTP or HTTPS URL without credentials";
    let guidance = "use localhost:PORT, 127.0.0.1:PORT or [::1]:PORT";
    output.error("local_origin", message, guidance);
    eprintln!("error: {message}\n  {guidance}");
    Err(ExitCode::from(2))
}

pub fn local_options(origin: &str) -> [String; 2] {
    [
        "--private-network=loopback".into(),
        format!("--origin={origin}"),
    ]
}

/// A schema given as JSON text or `@FILE`, checked before it is sent.
pub fn read_schema(arg: &str) -> Result<Value, String> {
    let text = match arg.strip_prefix('@') {
        Some(path) => std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?,
        None => arg.to_string(),
    };
    let v: Value = serde_json::from_str(&text).map_err(|e| {
        format!("the schema is not JSON ({e})\n  pageon extract '{{\"items\": \".product\", \"fields\": {{\"name\": \"h2\"}}}}'")
    })?;
    pageon::data::Schema::parse(&v).map_err(|e| format!("schema refused: {e}"))?;
    Ok(v)
}
