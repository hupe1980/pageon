//! The session's environment as a library ([`Config`]).

use std::fmt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use pageon_env::{Env, Identity, Limits, Live, Profile, Recording, Replay};

use crate::policy::Scope;
use crate::{Effect, Files, Policy, Secret, Secrets};

/// A configuration the session cannot start with, and how to fix it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigError {
    /// A block list that cannot be read.
    Block(String),
    /// A converter that names no type or no command.
    Converter(String),
    /// An origin without a scheme, or not an origin.
    Origin(String),
    /// A secret spec, or its value missing from the environment.
    Secret(String),
    /// A staged-file spec.
    File(String),
    /// A recording and a replay together, or a replay that cannot be read.
    Replay(String),
    /// An identity that cannot be loaded.
    Identity(String),
    /// A proxy URL.
    Proxy(String),
    /// A plugin that cannot be loaded.
    Plugin(String),
    /// A profile this build does not have.
    Profile(String),
    /// The recording could not be written.
    Recording(String),
    /// A passkey store that cannot be read.
    Passkeys(String),
    /// A state directory that cannot be used.
    StateDir(String),
}

impl ConfigError {
    /// What to do about it.
    pub fn guidance(&self) -> String {
        match self {
            Self::Block(_) => {
                "name a list in Adblock Plus syntax, such as EasyList (https://easylist.to)".into()
            }
            Self::Plugin(_) => {
                "name a folder with a plugin.json, such as plugins/adblock (https://hupe1980.github.io/pageon/docs/plugins/)".into()
            }
            Self::Converter(_) => {
                "write converters as TYPE=COMMAND, e.g. 'audio/*=transcribe'".into()
            }
            Self::Origin(_) => "write origins with their scheme: https://shop.example".into(),
            Self::Secret(_) => {
                "write secrets as NAME@ORIGIN and set PAGEON_SECRET_<NAME> to the value".into()
            }
            Self::File(_) => {
                "write files as NAME@ORIGIN=PATH, e.g. cv@https://jobs.example=./cv.pdf".into()
            }
            Self::Replay(_) => "record one with `pageon fetch <url> --record FILE`".into(),
            Self::Passkeys(_) => {
                "point --passkeys at a passkey store, or at a new file pageon creates".into()
            }
            Self::Identity(_) => "create one with `pageon identity new`".into(),
            Self::Proxy(_) => {
                "pass a proxy URL such as http://127.0.0.1:3128 or socks5://127.0.0.1:1080".into()
            }
            Self::Profile(_) => "use the agent profile, or a build with the chrome feature".into(),
            Self::StateDir(_) => {
                "pass a directory only you can read, or a new path pageon creates".into()
            }
            Self::Recording(_) => {
                "check the destination and the 64 MiB limit. Verify any writes before retrying"
                    .into()
            }
        }
    }

    /// Whether the error is about a file (exit code 3 in the CLI) rather than the
    /// configuration (2).
    pub fn is_io(&self) -> bool {
        matches!(
            self,
            Self::Replay(_) | Self::Recording(_) | Self::Passkeys(_) | Self::StateDir(_)
        )
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Converter(spec) => write!(f, "{spec:?} is no TYPE=COMMAND"),
            Self::Block(m)
            | Self::Origin(m)
            | Self::Secret(m)
            | Self::Plugin(m)
            | Self::File(m)
            | Self::Replay(m)
            | Self::Identity(m)
            | Self::Proxy(m)
            | Self::Profile(m)
            | Self::Recording(m)
            | Self::Passkeys(m)
            | Self::StateDir(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for ConfigError {}

/// An approver: asked about every write the policy holds; `true` lets it leave.
type Approver = Rc<dyn Fn(&Effect) -> bool>;

#[derive(Clone)]
enum Guard {
    Command(String),
    Host(Rc<dyn Fn(&Effect) -> crate::Verdict>),
}

/// A session's environment, configured as the CLI's session flags configure it: what the
/// session may reach (origins), with what (secrets, staged files, an identity), who decides
/// (a guard, an approver), and where it is kept (a recording) or comes from (a replay).
///
/// The `pageon` binary assembles every command from a [`Config`]; a program that embeds pageon
/// gets exactly the same stack:
///
/// ```no_run
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let config = pageon::Config::new()
///     .origin("https://shop.example")
///     .secret_spec("shop@https://shop.example") // its value from PAGEON_SECRET_SHOP
///     .file_spec("cv@https://jobs.example=./cv.pdf")
///     .record("session.rec.json");
/// for warning in config.check()? {
///     eprintln!("warning: {warning}");
/// }
/// let stdin = std::io::BufReader::new(std::io::stdin());
/// pageon::mcp::serve_with(&config, Default::default(), stdin, std::io::stdout())?;
/// # Ok(())
/// # }
/// ```
#[derive(Clone)]
pub struct Config {
    scope: Result<Scope, ConfigError>,
    secrets: Vec<(String, Secret)>,
    secret_specs: Vec<String>,
    files: Vec<(String, PathBuf, Vec<String>)>,
    file_specs: Vec<String>,
    guard: Option<Guard>,
    converters: Vec<String>,
    approver: Option<Approver>,
    hold_writes: bool,
    /// A page's own background writes may leave; off for crawls, which only read.
    page_writes: bool,
    cross_site_writes: bool,
    filters: Vec<Rc<dyn crate::RequestFilter>>,
    plugins: Vec<Rc<crate::plugin::Plugin>>,
    extensions: Vec<crate::hooks::Member>,
    /// Runs beside a session with the same extensions: its end is not theirs.
    beside: bool,
    record: Option<PathBuf>,
    replay: Option<PathBuf>,
    identity: Option<PathBuf>,
    passkeys: Option<PathBuf>,
    signature_tag: Option<String>,
    profile: Profile,
    proxy: Option<String>,
    state_dir: Option<PathBuf>,
    timeout: Duration,
    max_bytes: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            scope: Ok(Scope::default()),
            secrets: Vec::new(),
            secret_specs: Vec::new(),
            files: Vec::new(),
            file_specs: Vec::new(),
            guard: None,
            converters: Vec::new(),
            approver: None,
            hold_writes: false,
            page_writes: true,
            cross_site_writes: false,
            filters: Vec::new(),
            plugins: Vec::new(),
            extensions: Vec::new(),
            beside: false,
            record: None,
            replay: None,
            identity: None,
            passkeys: None,
            signature_tag: None,
            profile: Profile::agent(),
            proxy: None,
            state_dir: None,
            timeout: Duration::from_secs(30),
            max_bytes: 50 * 1024 * 1024,
        }
    }
}

// Secrets show as their names and origins, never their values.
impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("scope", &self.scope)
            .field("secrets", &self.secrets)
            .field("secret_specs", &self.secret_specs)
            .field("files", &self.files)
            .field("file_specs", &self.file_specs)
            .field("guard", &self.guard.is_some())
            .field("converters", &self.converters)
            .field("approver", &self.approver.is_some())
            .field("hold_writes", &self.hold_writes)
            .field("record", &self.record)
            .field("replay", &self.replay)
            .field("identity", &self.identity)
            .field("profile", &self.profile)
            .field("proxy", &self.proxy)
            .field("state_dir", &self.state_dir)
            .field("timeout", &self.timeout)
            .field("max_bytes", &self.max_bytes)
            .finish()
    }
}

impl Config {
    /// Live reads only until a write origin and an approver or guard are configured.
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a read-write origin. Wildcards include the apex and its subdomains.
    pub fn origin(self, origin: impl Into<String>) -> Self {
        self.origins([origin.into()], [])
    }

    /// Add a read-only origin.
    pub fn read_origin(self, origin: impl Into<String>) -> Self {
        self.origins([], [origin.into()])
    }

    /// Add an origin the agent reads and writes without anyone being asked: an own test server.
    /// A guard still decides, and [`Config::refuse_cross_site_writes`] still holds.
    pub fn allow_writes(mut self, origin: impl AsRef<str>) -> Self {
        self.scope = self.scope.and_then(|mut scope| {
            scope.allow_writes(origin.as_ref())?;
            Ok(scope)
        });
        self
    }

    /// Add both grant lists. Calling this with two empty lists on a new configuration
    /// denies network access. Invalid input prevents the configuration from running.
    pub fn origins<S: AsRef<str>>(
        mut self,
        write: impl IntoIterator<Item = S>,
        read: impl IntoIterator<Item = S>,
    ) -> Self {
        self.scope = self.scope.and_then(|mut scope| {
            scope.extend(true, write)?;
            scope.extend(false, read)?;
            Ok(scope)
        });
        self
    }

    /// Whether something answers for the writes the policy holds.
    fn asks(&self) -> bool {
        let approve = crate::extension::Event::Approve;
        self.approver.is_some()
            || self.extensions.iter().any(|m| m.has(approve))
            || self.plugins.iter().any(|p| p.has(approve))
    }

    /// Whether writes to an address are sent.
    pub(crate) fn writes(&self) -> Result<crate::policy::Writes, ConfigError> {
        let mut scope = self.scope.clone()?;
        if self.replay.is_none() {
            scope = scope.live();
        }
        Ok(crate::policy::Writes {
            scope,
            offline: self.replay.is_some(),
            held: self.hold_writes,
            asked: self.asks() || self.guard.is_some(),
            guarded: self.guard.is_some(),
        })
    }

    /// Summarize the configured origin policy without disclosing any destinations.
    pub fn permissions(&self) -> Result<serde_json::Value, ConfigError> {
        let counts = self.scope.as_ref().map_err(Clone::clone)?.counts();
        let mode = match counts {
            None if self.replay.is_some() => "offline",
            None => "read_only",
            Some((0, 0)) => "denied",
            Some(_) => "scoped",
        };
        let (write, read) = counts.unwrap_or_default();
        let unasked = self.scope.as_ref().map_or(0, Scope::unasked_count);
        Ok(serde_json::json!({
            "mode": mode, "offline": self.replay.is_some(), "read_write_count": write, "read_only_count": read,
            "unasked_write_count": unasked,
            "approver": self.asks(), "guard": self.guard.is_some(),
            "hold_writes": self.hold_writes, "cross_site_writes_refused": self.cross_site_writes,
        }))
    }

    /// A secret for `type eN secret://NAME`, with the origins it may be typed into.
    pub fn secret(mut self, name: impl Into<String>, secret: Secret) -> Self {
        self.secrets.push((name.into(), secret));
        self
    }

    /// A secret as the CLI writes it: `NAME@ORIGIN[,ORIGIN…]`, or `NAME:totp@ORIGIN` for a TOTP seed; the
    /// value is read from `PAGEON_SECRET_<NAME>` when checked.
    pub fn secret_spec(mut self, spec: impl Into<String>) -> Self {
        self.secret_specs.push(spec.into());
        self
    }

    /// A file the agent may upload as `name` (`upload eN NAME`), to pages of `origins`. Read
    /// when uploaded; never a path the agent chooses.
    pub fn file<S: Into<String>>(
        mut self,
        name: impl Into<String>,
        path: impl Into<PathBuf>,
        origins: impl IntoIterator<Item = S>,
    ) -> Self {
        self.files.push((
            name.into(),
            path.into(),
            origins.into_iter().map(Into::into).collect(),
        ));
        self
    }

    /// A staged file as the CLI writes it: `NAME@ORIGIN[,ORIGIN…]=PATH`.
    pub fn file_spec(mut self, spec: impl Into<String>) -> Self {
        self.file_specs.push(spec.into());
        self
    }

    /// A program that turns opened files of a type into Markdown: `TYPE=COMMAND`, such as
    /// `audio/*=transcribe`. The first that takes a type is used.
    pub fn convert(mut self, spec: impl Into<String>) -> Self {
        self.converters.push(spec.into());
        self
    }

    fn all_converters(&self) -> Result<Vec<crate::Converter>, ConfigError> {
        let one = |s: &String| {
            crate::Converter::parse(s).ok_or_else(|| ConfigError::Converter(s.clone()))
        };
        self.converters.iter().map(one).collect()
    }

    /// A program asked about every request but reads of known origins (see the guard
    /// protocol). Fails closed. Replaces any previously selected guard.
    pub fn guard_command(mut self, command: impl Into<String>) -> Self {
        self.guard = Some(Guard::Command(command.into()));
        self
    }

    /// A function asked about every request but reads of known origins, as
    /// [`crate::Policy::guard`]. Replaces any previously selected guard. Use [`crate::guard_channel`]
    /// for slow decisions. An inline callback must return promptly.
    pub fn guard(mut self, guard: impl Fn(&Effect) -> crate::Verdict + 'static) -> Self {
        self.guard = Some(Guard::Host(Rc::new(guard)));
        self
    }

    /// Ask about writes to granted origins and requests referred by a guard.
    /// Approval cannot expand the origin list. For a separate host UI, use
    /// [`crate::approval_channel`] to bound the wait.
    pub fn approver(mut self, approve: impl Fn(&Effect) -> bool + 'static) -> Self {
        self.approver = Some(Rc::new(approve));
        self
    }

    /// Holds every write and reports it as pending, never sending it (checking a site against
    /// a recording).
    pub fn hold_writes(mut self, hold: bool) -> Self {
        self.hold_writes = hold;
        self
    }

    /// Adds a filter: it is asked about each request the origins allow, before the guard and the
    /// approver, and can only refuse it. Filters are asked in the order they were added.
    pub fn filter(mut self, filter: impl crate::RequestFilter + 'static) -> Self {
        self.filters.push(Rc::new(filter));
        self
    }

    /// Refuses the requests that ad block lists name (Adblock Plus syntax, such as EasyList).
    pub fn block<P: AsRef<Path>>(
        self,
        lists: impl IntoIterator<Item = P>,
    ) -> Result<Self, ConfigError> {
        let list = crate::BlockList::load(lists).map_err(ConfigError::Block)?;
        Ok(self.filter(list))
    }

    /// Adds a plugin: a folder with `plugin.json`, whose module takes part in what happens by
    /// handlers for events and gives tools. It runs in a sandbox of its own, started when it is
    /// first needed. The settings it names are read from the environment now.
    pub fn plugin(mut self, dir: impl AsRef<Path>) -> Result<Self, ConfigError> {
        let plugin = crate::plugin::Plugin::load(dir.as_ref()).map_err(ConfigError::Plugin)?;
        self.free_name(plugin.name())?;
        let rules = plugin.rules();
        self.plugins.push(Rc::new(plugin));
        if rules.is_empty() {
            return Ok(self);
        }
        let list = crate::BlockList::load(rules).map_err(ConfigError::Plugin)?;
        Ok(self.filter(list))
    }

    /// Adds code of yours: it is asked at the events it names (see [`crate::extension`]).
    pub fn extension(
        mut self,
        extension: impl crate::extension::Extension + 'static,
    ) -> Result<Self, ConfigError> {
        let member = crate::hooks::Member::of(extension);
        crate::extension::check_name(member.name()).map_err(ConfigError::Plugin)?;
        self.free_name(member.name())?;
        self.extensions.push(member);
        Ok(self)
    }

    fn free_name(&self, name: &str) -> Result<(), ConfigError> {
        let plugins = self.plugins.iter().map(|p| p.name());
        let mut names = plugins.chain(self.extensions.iter().map(|m| m.name()));
        if names.any(|n| n == name) {
            return Err(ConfigError::Plugin(format!(
                "two plugins or extensions have the name {name}"
            )));
        }
        Ok(())
    }

    /// Calls `f` when the agent needs a person: send the link of the
    /// [`Handoff`](crate::extension::Handoff) to somebody and return. An extension of its own,
    /// with the name `person`.
    ///
    /// ```
    /// let config = pageon::Config::new()
    ///     .on_handoff(|handoff| println!("{}: {}", handoff.reason, handoff.link))
    ///     .unwrap();
    /// ```
    pub fn on_handoff(
        self,
        f: impl Fn(crate::extension::Handoff) + 'static,
    ) -> Result<Self, ConfigError> {
        self.extension(crate::extension::OnHandoff(f))
    }

    /// Hands `page` to a person, and looks afterwards what is left of its challenge. The link
    /// goes to the handler of [`Config::on_handoff`], an extension or a plugin; `ready` gets it
    /// when there is none.
    pub fn hand_over(
        &self,
        page: &mut dyn crate::takeover::Driver,
        reason: &str,
        at: &str,
        timeout: std::time::Duration,
        ready: &mut dyn FnMut(&str),
    ) -> Result<crate::takeover::Helped, String> {
        let plugins = self.plugins().map_err(|e| e.to_string())?;
        let who = crate::takeover::People {
            plugins: Some(&plugins),
            live: &crate::takeover::LiveOptions::default(),
        };
        crate::takeover::hand_over(who, reason, at.into(), timeout, page, ready).map(|(h, _)| h)
    }

    /// Whether a handler takes the pages that need a person.
    pub fn takes_handoffs(&self) -> bool {
        let handoff = crate::extension::Event::Handoff;
        self.plugins().is_ok_and(|p| p.has(handoff))
    }

    /// The plugins and extensions together.
    pub(crate) fn plugins(&self) -> Result<Rc<crate::hooks::Plugins>, ConfigError> {
        let all = crate::hooks::Plugins::new(self.plugins.clone(), &self.extensions);
        Ok(Rc::new(all.map_err(ConfigError::Plugin)?))
    }

    /// The names of the secrets, and where each may be typed.
    pub(crate) fn handles(&self) -> Result<Vec<(String, Vec<String>)>, ConfigError> {
        let all = self.all_secrets()?.into_iter();
        Ok(all.map(|(n, s)| (n, s.bound_to().to_vec())).collect())
    }

    /// Save a private, redacted recording (up to 64 MiB). A failed save
    /// leaves an existing regular file untouched.
    pub fn record(mut self, path: impl Into<PathBuf>) -> Self {
        self.record = Some(path.into());
        self
    }

    /// Serves the session from a recording, offline.
    pub fn replay(mut self, path: impl Into<PathBuf>) -> Self {
        self.replay = Some(path.into());
        self
    }

    /// Signs every request with this identity (Web Bot Auth; `pageon identity new`).
    pub fn identity(mut self, path: impl Into<PathBuf>) -> Self {
        self.identity = Some(path.into());
        self
    }

    /// Refuses a write to a site after the agent read another site's content, unless the
    /// approver approves it (see [`Policy::refuse_cross_site_writes`]).
    pub fn refuse_cross_site_writes(mut self, refuse: bool) -> Self {
        self.cross_site_writes = refuse;
        self
    }

    /// The tag request signatures carry (default `web-bot-auth`, or the identity file's).
    pub fn signature_tag(mut self, tag: impl Into<String>) -> Self {
        self.signature_tag = Some(tag.into());
        self
    }

    /// Signs in with the passkeys in this store (created with mode 0600 when missing; new
    /// passkeys a site creates are added). Keys never leave the broker.
    pub fn passkeys(mut self, path: impl Into<PathBuf>) -> Self {
        self.passkeys = Some(path.into());
        self
    }

    /// Who the session says it is.
    pub fn profile(mut self, profile: Profile) -> Self {
        self.profile = profile;
        self
    }

    /// Sends every request through this proxy.
    pub fn proxy(mut self, url: impl Into<String>) -> Self {
        self.proxy = Some(url.into());
        self
    }

    /// Keeps the HTTP cache in this directory across runs (created readable by its owner
    /// only), so revisits reuse fresh responses and validate stale ones. Replays ignore it.
    pub fn state_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.state_dir = Some(dir.into());
        self
    }

    /// How long a request may take (default 30 s).
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// The largest response in bytes (default 50 MiB).
    pub fn max_bytes(mut self, max: u64) -> Self {
        self.max_bytes = max;
        self
    }

    /// Whether files are staged (the vendor toolsets then offer `file_upload`).
    pub fn has_files(&self) -> bool {
        !self.files.is_empty() || !self.file_specs.is_empty()
    }

    /// Checks the configuration (origins, secrets and their values, files, the identity); returns
    /// warnings to show (an identity readable by others). The network and a replay are checked
    /// when the session runs.
    pub fn check(&self) -> Result<Vec<String>, ConfigError> {
        self.scope.as_ref().map_err(Clone::clone)?;
        self.all_secrets()?;
        self.all_files()?;
        if self.record.is_some() && self.replay.is_some() {
            return Err(ConfigError::Replay(
                "a session records or replays, not both".into(),
            ));
        }
        self.all_converters()?;
        let mut warnings = Vec::new();
        if let Some(t) = &self.signature_tag {
            pageon_env::check_tag(t).map_err(ConfigError::Identity)?;
            if self.identity.is_none() {
                warnings.push("--signature-tag has no effect without --identity".into());
            }
        }
        if let Some(p) = &self.passkeys {
            crate::passkeys::check_store(p).map_err(|e| ConfigError::Passkeys(e.to_string()))?;
            if crate::Passkeys::<pageon_env::Replay>::exposed(p) {
                warnings.push(format!(
                    "{} is readable by others; run `chmod 600 {}`",
                    p.display(),
                    p.display()
                ));
            }
        }
        if let Some(p) = &self.identity {
            Identity::load(p).map_err(|e| ConfigError::Identity(e.to_string()))?;
            if Identity::exposed(p) {
                warnings.push(format!(
                    "{} is readable by others; run `chmod 600 {}`",
                    p.display(),
                    p.display()
                ));
            }
        }
        Ok(warnings)
    }

    /// Runs `job` over the session's environment: the vault and staged files around the
    /// origin policy (with its guard and approver) around the network (live, recorded or
    /// replayed). A recording is saved afterwards, every secret value handed out redacted.
    pub fn run<T>(&self, job: impl FnOnce(&dyn Env) -> T) -> Result<T, ConfigError> {
        self.run_with(false, job)
    }

    /// [`run`](Self::run), keeping the session's steps in memory even without a recording
    /// (MCP's resets rebuild steps from them).
    pub fn run_keeping<T>(&self, job: impl FnOnce(&dyn Env) -> T) -> Result<T, ConfigError> {
        self.run_with(true, job)
    }

    /// [`run`](Self::run) for a crawl: steps are not kept in memory.
    /// With `archive`, every exchange below the policy is archived (WARC): refused requests
    /// never reach it, and signatures are added below it.
    pub(crate) fn run_crawl<T>(
        &self,
        archive: Option<Rc<crate::crawl::warc::Archive>>,
        job: impl FnOnce(&dyn Env) -> T,
    ) -> Result<T, ConfigError> {
        if self.page_writes {
            let mut quiet = self.clone();
            quiet.page_writes = false;
            return quiet.run_crawl(archive, job);
        }
        let Some(archive) = archive else {
            return self.run_with(false, job);
        };
        if self.replay.is_some() || self.record.is_some() {
            return Err(ConfigError::Replay(
                "an archived crawl reads the live network: drop --replay and --record".into(),
            ));
        }
        let scope = self.scope.clone()?.live();
        let secrets = self.all_secrets()?;
        let files = self.all_files()?;
        let plugins = self.plugins()?;
        let env = crate::crawl::warc::Warc::new(self.live()?, archive);
        let env = crate::hooks::Hooked::new(env, plugins.clone());
        let env = crate::Converters::new(env, self.all_converters()?);
        Ok(self
            .guarded(scope, &env, &secrets, &files, &plugins, job)?
            .0)
    }

    /// The selected profile.
    pub(crate) fn selected_profile(&self) -> Profile {
        self.profile
    }

    /// This configuration for crawls a server runs beside its session: no recording (the
    /// session's file is the session's) and the crawler identity, if any.
    pub(crate) fn for_crawls(&self, identity: Option<PathBuf>) -> Self {
        let mut c = self.clone();
        c.record = None;
        c.identity = identity;
        c.signature_tag = None;
        c.beside = true;
        c
    }

    /// Runs `job` with the vault, staged files and origin policy around an environment of the
    /// caller's (a resumed recording, an embedder's own network); nothing is saved. Extensions
    /// see its requests and answers, except in a recording, which holds what they did.
    pub fn run_on<T>(
        &self,
        base: &dyn Env,
        job: impl FnOnce(&dyn Env) -> T,
    ) -> Result<T, ConfigError> {
        let scope = self.scope.clone()?;
        let secrets = self.all_secrets()?;
        let files = self.all_files()?;
        let plugins = self.plugins()?;
        self.passkey_store()?;
        let hooked;
        let base: &dyn Env = if plugins.is_empty() || base.recorder().is_some() {
            base
        } else {
            hooked = crate::hooks::Hooked::new(base, plugins.clone());
            &hooked
        };
        Ok(self
            .guarded(scope.live(), base, &secrets, &files, &plugins, job)?
            .0)
    }

    /// Raw network with the selected profile, proxy and identity. Use `run` for policy enforcement.
    pub fn network(&self) -> Result<Live, ConfigError> {
        self.scope.as_ref().map_err(Clone::clone)?;
        self.live()
    }

    fn passkey_store(&self) -> Result<(), ConfigError> {
        match &self.passkeys {
            Some(p) => {
                crate::passkeys::check_store(p).map_err(|e| ConfigError::Passkeys(e.to_string()))
            }
            None => Ok(()),
        }
    }

    fn run_with<T>(&self, keep: bool, job: impl FnOnce(&dyn Env) -> T) -> Result<T, ConfigError> {
        let scope = self.scope.clone()?;
        let secrets = self.all_secrets()?;
        let files = self.all_files()?;
        let plugins = self.plugins()?;
        self.passkey_store()?;
        if let Some(path) = &self.replay {
            if self.record.is_some() {
                return Err(ConfigError::Replay(
                    "a session records or replays, not both".into(),
                ));
            }
            let env = Replay::load(path).map_err(|e| ConfigError::Replay(e.to_string()))?;
            if keep {
                let rec = Recording::new(env).with_body_limit(KEEP_LIMIT);
                return Ok(self
                    .guarded(scope, &rec, &secrets, &files, &plugins, job)?
                    .0);
            }
            return Ok(self
                .guarded(scope, &env, &secrets, &files, &plugins, job)?
                .0);
        }
        let scope = scope.live();
        let live = crate::hooks::Hooked::new(self.live()?, plugins.clone());
        let live = crate::Converters::new(live, self.all_converters()?);
        let Some(path) = &self.record else {
            if keep {
                let rec = Recording::new(live).with_body_limit(KEEP_LIMIT);
                return Ok(self
                    .guarded(scope, &rec, &secrets, &files, &plugins, job)?
                    .0);
            }
            return Ok(self
                .guarded(scope, &live, &secrets, &files, &plugins, job)?
                .0);
        };
        let env = Recording::new(live).with_body_limit(KEEP_LIMIT);
        let (r, values) = self.guarded(scope, &env, &secrets, &files, &plugins, job)?;
        env.redact(values);
        env.finish_to(path).map_err(|e| {
            ConfigError::Recording(format!(
                "could not write the recording {}: {e}",
                path.display()
            ))
        })?;
        Ok(r)
    }

    /// The vault and staged files around the policy around `base`; the result and every
    /// secret value handed out.
    fn guarded<T>(
        &self,
        scope: Scope,
        base: &dyn Env,
        secrets: &[(String, Secret)],
        files: &[(String, PathBuf, Vec<String>)],
        plugins: &Rc<crate::hooks::Plugins>,
        job: impl FnOnce(&dyn Env) -> T,
    ) -> Result<(T, Vec<String>), ConfigError> {
        let mut policy = Policy::scoped(base, scope).hold_background_writes(
            !self.page_writes
                || !secrets.is_empty()
                || self.passkeys.is_some()
                || plugins.has(crate::extension::Event::Secret),
        );
        policy.filters = self.filters.clone();
        let asked = plugins.has(crate::extension::Event::Approve);
        if asked || self.approver.is_some() {
            let (own, plugins) = (self.approver.clone(), plugins.clone());
            policy = policy.approver(move |e| {
                own.as_ref().is_none_or(|a| a(e))
                    && (!asked || plugins.approve(crate::extension::Approval::Send(e)))
            });
        }
        if self.hold_writes {
            policy = policy.hold_writes();
        }
        policy = policy.refuse_cross_site_writes(self.cross_site_writes);
        policy = match &self.guard {
            Some(Guard::Command(cmd)) => {
                let guard = crate::CommandGuard::new(cmd.clone());
                policy.guard(move |e| guard.verdict(e))
            }
            Some(Guard::Host(guard)) => {
                let guard = guard.clone();
                policy.guard(move |e| guard(e))
            }
            None => policy,
        };
        let mut vault = Secrets::new(&policy).with_plugins(plugins.clone());
        for (name, secret) in secrets {
            vault = vault.with(name, secret.clone());
        }
        let mut staged = Files::new(&vault);
        for (name, path, origins) in files {
            staged = staged.with(name, path.clone(), origins.clone());
        }
        let r = match &self.passkeys {
            Some(p) => {
                let keys = crate::Passkeys::open(&staged, p)
                    .map_err(|e| ConfigError::Passkeys(e.to_string()))?;
                job(&keys)
            }
            None => job(&staged),
        };
        if !self.beside {
            plugins.end();
        }
        Ok((r, vault.values()))
    }

    /// The live network: its profile, proxy and identity.
    fn live(&self) -> Result<Live, ConfigError> {
        let limits = Limits {
            timeout: self.timeout,
            max_bytes: self.max_bytes,
            ..Limits::default()
        };
        let mut live = match self.profile {
            Profile::Agent(_) => Live::new(limits),
            Profile::Crawler => Live::crawler(limits),
            Profile::Chrome(platform) => {
                Live::chrome(limits, platform).map_err(|e| ConfigError::Profile(e.to_string()))?
            }
        };
        if let Some(p) = &self.proxy {
            live = live
                .with_proxy(p)
                .map_err(|e| ConfigError::Proxy(e.to_string()))?;
        }
        if let Some(path) = &self.identity {
            let mut id = Identity::load(path).map_err(|e| ConfigError::Identity(e.to_string()))?;
            match (self.profile, id.purpose()) {
                (Profile::Crawler, crate::Purpose::Agent) => {
                    return Err(ConfigError::Identity(format!(
                        "{}: sign crawls with a crawler identity: `pageon identity new --crawler --agent https://…`",
                        path.display()
                    )));
                }
                (Profile::Agent(_) | Profile::Chrome(_), crate::Purpose::Crawler) => {
                    return Err(ConfigError::Identity(format!(
                        "{}: this identity is for crawls; make a session identity with `pageon identity new --agent https://…`",
                        path.display()
                    )));
                }
                _ => {}
            }
            if let Some(t) = &self.signature_tag {
                id = id
                    .with_tag(t)
                    .map_err(|e| ConfigError::Identity(e.to_string()))?;
            }
            live = live.with_identity(id);
        }
        if let Some(dir) = &self.state_dir {
            live = live
                .with_state_dir(dir)
                .map_err(|e| ConfigError::StateDir(e.to_string()))?;
        }
        Ok(live)
    }

    fn all_secrets(&self) -> Result<Vec<(String, Secret)>, ConfigError> {
        let mut out = self.secrets.clone();
        for spec in &self.secret_specs {
            out.push(parse_secret(spec).map_err(ConfigError::Secret)?);
        }
        let mut names = std::collections::BTreeSet::new();
        for (name, _) in &out {
            if !names.insert(name) {
                return Err(ConfigError::Secret(format!(
                    "secret {name} is given twice: name every origin at once, {name}@ORIGIN,ORIGIN"
                )));
            }
        }
        Ok(out)
    }

    fn all_files(&self) -> Result<Vec<(String, PathBuf, Vec<String>)>, ConfigError> {
        let mut out = Vec::new();
        for (name, path, origins) in &self.files {
            check_file(name, path, origins).map_err(ConfigError::File)?;
            out.push((name.clone(), path.clone(), origins.clone()));
        }
        for spec in &self.file_specs {
            out.push(parse_file(spec).map_err(ConfigError::File)?);
        }
        Ok(out)
    }
}

/// Early cap on retained response bodies. File output separately caps all encoded bytes.
const KEEP_LIMIT: usize = 64 << 20;

/// `NAME@ORIGIN[,ORIGIN…]` (or `NAME:totp@ORIGIN`), its value from `PAGEON_SECRET_<NAME>`.
fn parse_secret(spec: &str) -> Result<(String, Secret), String> {
    let (name, origins) = spec
        .split_once('@')
        .ok_or_else(|| format!("{spec:?}: expected NAME@ORIGIN, e.g. shop@https://shop.example"))?;
    let (name, totp) = match name.strip_suffix(":totp") {
        Some(n) => (n, true),
        None => (name, false),
    };
    let origins: Vec<String> = origins.split(',').map(|o| o.trim().to_string()).collect();
    for o in &origins {
        crate::check_origin(o).map_err(|e| format!("secret {name}: {e}"))?;
    }
    let var = format!(
        "PAGEON_SECRET_{}",
        name.to_ascii_uppercase().replace(['-', '.'], "_")
    );
    let value = std::env::var(&var).map_err(|_| {
        format!("secret {name}: set {var} to its value (it never reaches the page's text)")
    })?;
    let secret = if totp {
        Secret::totp(&value).map_err(|e| format!("{var}: {e}"))?
    } else {
        Secret::value(value)
    };
    Ok((name.to_string(), secret.origins(origins)))
}

/// `NAME@ORIGIN[,ORIGIN…]=PATH`.
fn parse_file(spec: &str) -> Result<(String, PathBuf, Vec<String>), String> {
    let help =
        || format!("{spec:?}: expected NAME@ORIGIN=PATH, e.g. cv@https://jobs.example=./cv.pdf");
    let (head, path) = spec.split_once('=').ok_or_else(help)?;
    let (name, origins) = head.split_once('@').ok_or_else(help)?;
    if path.is_empty() {
        return Err(help());
    }
    let origins: Vec<String> = origins.split(',').map(|o| o.trim().to_string()).collect();
    check_file(name, Path::new(path), &origins)?;
    Ok((name.to_string(), path.into(), origins))
}

fn check_file(name: &str, path: &Path, origins: &[String]) -> Result<(), String> {
    if name.is_empty() || name.starts_with("download:") || path.as_os_str().is_empty() {
        return Err(format!(
            "file {name:?}: a name (not download:N) and a path, e.g. cv@https://jobs.example=./cv.pdf"
        ));
    }
    for o in origins {
        crate::check_origin(o).map_err(|e| format!("--file {name}: {e}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn specs_and_errors_name_the_fix() {
        let e = Config::new().origin("shop.example").check().unwrap_err();
        assert!(matches!(e, ConfigError::Origin(_)), "{e:?}");
        let e = Config::new().file_spec("cv=./cv.pdf").check().unwrap_err();
        assert!(e.to_string().contains("NAME@ORIGIN=PATH"), "{e}");
        let e = Config::new()
            .secret_spec("pageon-test-unset@https://a.test")
            .check()
            .unwrap_err();
        assert!(
            e.to_string().contains("PAGEON_SECRET_PAGEON_TEST_UNSET"),
            "{e}"
        );
        let e = Config::new().record("a").replay("b").check().unwrap_err();
        assert!(e.is_io());
    }

    #[test]
    fn a_secret_given_twice_is_refused() {
        let secret = |origin: &str| Secret::value("hunter2-value").origins([origin]);
        let e = Config::new()
            .secret("shop", secret("https://shop.test"))
            .secret("shop", secret("https://pay.test"))
            .check()
            .unwrap_err()
            .to_string();
        assert!(e.contains("shop@ORIGIN,ORIGIN"), "{e}");
    }

    #[test]
    fn secrets_never_show_in_debug() {
        let c = Config::new().secret(
            "shop",
            Secret::value("hunter2-value").origins(["https://shop.test"]),
        );
        let d = format!("{c:?}");
        assert!(d.contains("shop") && !d.contains("hunter2"), "{d}");
    }

    #[test]
    fn crawls_sign_with_the_crawler_key_and_sessions_refuse_it() {
        let dir = std::env::temp_dir().join(format!("pageon-config-crawl-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let crawler = dir.join("crawler.json");
        let session = dir.join("session.json");
        let key =
            |agent: &str| Identity::from_seed([7; 32], agent).unwrap_or_else(|e| panic!("{e}"));
        key("https://crawler.example")
            .with_purpose(crate::Purpose::Crawler)
            .save(&crawler)
            .unwrap_or_else(|e| panic!("{e}"));
        key("https://bot.example")
            .save(&session)
            .unwrap_or_else(|e| panic!("{e}"));
        // The server's session key is dropped for crawls; the crawler key signs them.
        let base = Config::new()
            .identity(&session)
            .signature_tag("agent-browser-auth");
        let crawls = base
            .for_crawls(Some(crawler.clone()))
            .profile(Profile::Crawler);
        let live = crawls.live().unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!(live.profile(), Profile::Crawler);
        assert!(live.profile().user_agent().starts_with("pageon-crawler/"));
        let id = live.identity().unwrap_or_else(|| panic!("signed"));
        let [(_, agent), (_, input), _] = id.sign("docs.example", 1_800_000_000, &[1; 32]);
        assert_eq!(
            agent, "\"https://crawler.example\"",
            "Signature-Agent is the crawler's"
        );
        assert!(
            input.contains("tag=\"web-bot-auth\""),
            "the session's tag is not carried: {input}"
        );
        assert!(
            base.for_crawls(Some(session.clone()))
                .profile(Profile::Crawler)
                .live()
                .is_err(),
            "a session key cannot sign crawls"
        );
        assert!(
            Config::new().identity(&crawler).live().is_err(),
            "a session refuses a crawler key"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
