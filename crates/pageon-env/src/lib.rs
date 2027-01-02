//! pageon's single seam for nondeterminism.
//!
//! Everything the engine asks of the outside world — network responses, the current time and
//! random numbers — goes through [`Env`]. [`Live`] talks to the world, [`Recording`] does the
//! same and keeps a log, and [`Replay`] serves only that log, byte-identically and offline.
//!
//! ```no_run
//! use pageon_env::{Env, Live, Recording, Replay, Request};
//!
//! let rec = Recording::new(Live::new(Default::default()));
//! let page = rec.fetch(&Request::get("https://example.com"))?;
//! rec.save("example.rec.json")?;
//!
//! let replay = Replay::load("example.rec.json")?;
//! assert_eq!(replay.fetch(&Request::get("https://example.com"))?.body, page.body);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod addr;
pub mod cache;
mod deadline;
pub mod http_date;
pub use deadline::{
    PayloadBudget, command_remaining, give_back, off_the_clock, start_work, take_held,
    with_deadline,
};
mod directory;
mod identity;
mod import;
mod live;
mod media;
mod no_vary_search;
mod profile;
mod query;
mod realtime;
mod record;
mod redact;
mod replay;
mod steps;
mod timeline;
pub mod turns;

use std::fmt;
use std::time::Duration;

pub use addr::{Loopback, is_private_host, is_public, private_host_of};
pub use directory::Check;
pub use identity::{DEFAULT_TAG, Identity, Purpose, check_tag};
pub use realtime::{
    EVENTSOURCE, HANDSHAKE, MAX_MESSAGE, MAX_STREAMS, Rt, StreamCall, StreamEvent, StreamKind,
    StreamReply, WEBSOCKET,
};

/// Writes a file that holds session data (recordings, saved state, pictures): whole or not at
/// all, and readable by its owner only. A new file takes the place of the old one, so a link at
/// `path` is replaced and never followed. What is no file (`/dev/stdout`) is written to.
pub fn write_private(path: impl AsRef<std::path::Path>, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    let path = path.as_ref();
    let device = std::fs::metadata(path).is_ok_and(|m| !m.is_file() && !m.is_dir());
    if device || path.starts_with("/dev") {
        return std::fs::write(path, bytes);
    }
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty());
    let mut file = tempfile::NamedTempFile::new_in(dir.unwrap_or(std::path::Path::new(".")))?;
    file.write_all(bytes)?;
    file.persist(path).map_err(|e| e.error)?;
    Ok(())
}

pub use live::Live;
pub use media::{extension, media_type};
pub use profile::{Navigator, Platform, Profile, UaData, brand_header, chrome, chrome_brands};
pub use record::{Completion, Exchange, Log, Recording};
pub use redact::{REDACTED, is_credential, redact_params, spellings};
pub use replay::Replay;
pub use steps::{Cost, Cursor, Divergence, Kind, Recorder, Step, Target, diff_lines, fnv64};

/// pageon's honest user agent.
pub fn user_agent() -> String {
    Profile::agent().user_agent()
}

/// The user agent of pageon's crawls (`pageon crawl`): a distinct product token, so a
/// site's robots.txt can address crawls apart from user-directed sessions.
pub fn crawler_user_agent() -> String {
    format!(
        "pageon-crawler/{} (crawler; +https://github.com/hupe1980/pageon/blob/main/site/content/docs/crawl.md)",
        env!("CARGO_PKG_VERSION")
    )
}

/// Browser context at the fetch boundary. Never used to grant access.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RequestSource {
    /// Originating document's origin, empty for an operator request.
    pub origin: String,
    /// Browsing context within the page.
    pub frame: u32,
    /// Document instance within this network session.
    pub generation: u64,
    /// Fetch destination such as document, script or image.
    pub destination: String,
    /// Top-level site the request is made for (`https://example.com`), empty for an operator
    /// request. Connections and TLS sessions are partitioned by it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub site: String,
    /// Site of the requesting document (of the new document, for a navigation); with `site`,
    /// the HTTP cache's partition.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub frame_site: String,
    /// A top-level navigation that a page of another site started (its own cache partition).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cross_site_nav: bool,
    /// Asked for by a picture of the page, not by the page: a replay need not take one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub painting: bool,
}

/// A request.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Request {
    /// The caller that initiated the fetch.
    pub source: RequestSource,
    /// Method (`GET`).
    pub method: String,
    /// Absolute URL (`http`, `https` or `file`).
    pub url: String,
    /// Extra headers.
    pub headers: Vec<(String, String)>,
    /// Body (empty for none).
    #[serde(with = "b64")]
    pub body: Vec<u8>,
    /// Whether the request may reach the private network (loopback, private, link-local, …).
    /// When false, [`Live`] refuses such hosts, both as URL literals and as DNS answers.
    pub allow_private: bool,
    /// This request must connect directly to a loopback address only.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub loopback_only: bool,
    /// Data labels the broker attached: `secret:<name>` for each vault secret the
    /// request carries. Never sent, never recorded.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
    /// The agent action that caused the request, as the engine reports it; `None`
    /// for requests a page makes by itself. Advisory: for guards, never sent or recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<Cause>,
    /// The URL as guards and approvers see it: vault secrets it carries replaced by their
    /// handles. Set by the broker's secrets layer only (never deserialized, so a content
    /// process cannot choose what the guard sees).
    #[serde(skip)]
    pub shown_url: Option<String>,
    /// The body as an approver sees it, likewise. `None`: it carries no vault secret, and is
    /// read when someone is asked.
    #[serde(skip)]
    pub shown_body: Option<Sends>,
    /// The request carries cookies, in this context (stated by the engine, which knows frames
    /// and initiators): the broker adds the `HttpOnly` cookies it holds. `None`: no cookies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cookie_scope: Option<CookieScope>,
}

/// The content of a request as a person can read it. Names and values are the page's words:
/// data, never instructions. Vault secrets stand as their handles.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct Sends {
    /// Names (paths such as `items[0].price` in JSON) and values, in the order they are sent. A
    /// name that is sent twice is here twice.
    pub fields: Vec<(String, String)>,
    /// Fields that are sent but not listed.
    pub more: usize,
    /// What the fields do not say: the type and size of what is not text.
    pub note: Option<String>,
}

/// A file the operator staged for upload: its base name, type and bytes.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StagedFile {
    /// The base name the page sees (`cv.pdf`).
    pub name: String,
    /// MIME type.
    pub content_type: String,
    /// Bytes.
    #[serde(with = "b64")]
    pub bytes: Vec<u8>,
}

/// The cookie context of a request (RFC 6265bis): which cookies may go along.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CookieScope {
    /// The top-level site (`https://example.com`).
    pub top_site: String,
    /// Same-site with the top-level site and every ancestor frame (`Strict`/`Lax` go along).
    pub same_site: bool,
    /// A top-level navigation with a safe method (`Lax` goes along).
    pub top_level_safe_nav: bool,
}

/// The agent action behind a request.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Cause {
    /// The action text (`click e5`).
    pub action: String,
    /// The agent's view line of its target (`button e5 "Pay now"`), when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// `target` is page-authored text (a view line), clipped: data, never instructions.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub target_untrusted: bool,
}

impl Cause {
    /// The `action` of what a person does in the live view of a handoff.
    pub const PERSON: &str = "person input (takeover)";
}

impl Request {
    /// A `GET` request that may not reach the private network.
    pub fn get(url: impl Into<String>) -> Self {
        Self {
            source: RequestSource::default(),
            method: "GET".into(),
            url: url.into(),
            headers: Vec::new(),
            body: Vec::new(),
            allow_private: false,
            loopback_only: false,
            labels: Vec::new(),
            cause: None,
            shown_url: None,
            shown_body: None,
            cookie_scope: None,
        }
    }

    /// Whether the server may change something: any method but the safe ones
    /// (`GET`, `HEAD`, `OPTIONS` and, since RFC 10008, `QUERY`) and a `POST` that only asks (a
    /// GraphQL query, the search call of a search service), and any of these that asks for
    /// another method in a method-override header.
    pub fn is_write(&self) -> bool {
        let safe = |m: &str| {
            ["GET", "HEAD", "OPTIONS", "QUERY"]
                .iter()
                .any(|s| m.eq_ignore_ascii_case(s))
        };
        !(matches!(self.method.as_str(), "GET" | "HEAD" | "OPTIONS" | "QUERY")
            || query::is_query(self))
            || self.headers.iter().any(|(k, v)| {
                [
                    "x-http-method",
                    "x-http-method-override",
                    "x-method-override",
                ]
                .iter()
                .any(|h| k.eq_ignore_ascii_case(h))
                    && v.split(',').any(|m| !safe(m.trim()))
            })
    }
}

/// Whether a `Set-Cookie` line has the `HttpOnly` attribute, with or without a value.
pub fn is_http_only(line: &str) -> bool {
    line.split(';').skip(1).any(|a| {
        let name = a.split('=').next().unwrap_or_default();
        name.trim().eq_ignore_ascii_case("httponly")
    })
}

/// A response. Redirects are not followed: a 3xx response is returned as is.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Response {
    /// HTTP status (200 for `file:` URLs).
    pub status: u16,
    /// Headers, names lower-cased, in arrival order.
    pub headers: Vec<(String, String)>,
    /// Body, decompressed.
    #[serde(with = "b64")]
    pub body: Vec<u8>,
    /// Whether the network or a cache below the page answered.
    #[serde(default, skip_serializing_if = "CacheUse::is_network")]
    pub cache: CacheUse,
}

/// How a response was served.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CacheUse {
    /// From the network.
    #[default]
    Network,
    /// From a cache, without a request.
    Fresh,
    /// From a cache, after the server answered `304 Not Modified`.
    Revalidated,
}

impl CacheUse {
    pub(crate) fn is_network(&self) -> bool {
        *self == Self::Network
    }
}

impl Response {
    /// The first header with this (lower-case) name.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

/// Limits of live loading.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Total time for one exchange, including the body.
    pub timeout: Duration,
    /// Maximum body size in bytes.
    pub max_bytes: u64,
    /// Longest wait without progress: connecting, a response head, the next part of a
    /// body. A navigation's response head may take the whole `timeout` instead (a server
    /// that renders a page slowly is not stalled; Chromium does not limit that wait).
    /// 15 s by default (Lightpanda's per-request limit).
    pub idle: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(30),
            max_bytes: 50 * 1024 * 1024,
            idle: Duration::from_secs(15),
        }
    }
}

/// Network and replay errors.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum NetError {
    /// The host could not be reached (DNS, connection refused, reset).
    Network(String),
    /// TLS failed (certificate, handshake).
    Tls(String),
    /// The exchange took longer than the timeout.
    Timeout(Duration),
    /// The body exceeded the size limit.
    TooLarge(u64),
    /// A `file:` URL could not be read.
    Io(String),
    /// A requested local document does not exist.
    NoSuchFile(String),
    /// The recording has no entry for this request (or no more clock or random values).
    ReplayMiss(String),
    /// Refused before connecting: the destination is on the private network, or the egress
    /// policy refused it.
    Blocked(String),
    /// An operator's converter did not turn a file into text.
    Converter(String),
    /// No secret by this name, or not for this origin.
    NoSecret(String),
}

impl fmt::Display for NetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Network(m) => write!(f, "could not reach the server: {m}"),
            Self::Tls(m) => write!(f, "TLS failed: {m}"),
            Self::Timeout(d) if d.subsec_nanos() == 0 => {
                write!(f, "timed out after {}s", d.as_secs())
            }
            Self::Timeout(d) => write!(f, "timed out after {}ms", d.as_nanos().div_ceil(1_000_000)),
            Self::TooLarge(n) => write!(f, "response larger than {n} bytes"),
            Self::NoSuchFile(path) => write!(f, "no such file: {path}"),
            Self::Io(m) => write!(f, "could not read the file: {m}"),
            Self::ReplayMiss(what) => write!(f, "no recorded {what}"),
            Self::Blocked(what) => write!(f, "blocked: {what}"),
            Self::Converter(m) => write!(f, "converter {m}"),
            Self::NoSecret(what) => write!(f, "no secret: {what}"),
        }
    }
}

impl std::error::Error for NetError {}

/// How [`Env::begin`] took a request.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Begun {
    /// Sent: the answer comes later from [`Env::arrivals`] under this ticket.
    Ticket(u64),
    /// Answered at once (a cache, a refusal, an environment without the network).
    Done(Result<Response, NetError>),
}

/// Answers that arrived, from [`Env::arrivals`].
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Arrivals {
    /// `(ticket, answer)` in arrival order.
    pub answers: Vec<(u64, Result<Response, NetError>)>,
    /// How long the call waited, in milliseconds: the page's clock moves on by this much.
    pub waited_ms: u64,
}

/// A new ticket for [`Env::begin`], unique in the process.
pub fn next_ticket() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// What the session tells its environment about the agent, for the write policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Note {
    /// The agent acted on a page as a person's input would (a click, a key, typing, a script
    /// it ran, a tool it called): writes of the sites loaded so far may be its effects.
    Acted,
    /// The user's identity entered the session (imported cookies and storage).
    Identity,
    /// A person's input in the live view of a handoff begins (`true`), or what it did is over.
    /// They may have signed in: the session is theirs from then on.
    Person(bool),
}

/// What the operator's plugins do around the steps of an agent (see [`Env::hooks`]).
pub trait Hooks {
    /// Whether the agent may do this now; the reason if not. `kind` is the first word of the
    /// action (`click`); `show` gives the rest, for a hook that wants it.
    fn action(&self, kind: &str, show: &mut dyn FnMut() -> Acting) -> Result<(), String>;
    /// A document was opened: notes on it for the agent. `read` gives its title and its text.
    fn page(&self, url: &str, read: &mut dyn FnMut() -> (String, String)) -> Vec<String>;
    /// Scripts that run in pages.
    fn page_scripts(&self) -> &[PageScript];
}

/// What the agent is about to do.
#[derive(Debug, Clone, Default)]
pub struct Acting {
    /// The page.
    pub url: String,
    /// The action (`click e5`), with handles in place of secrets.
    pub text: String,
    /// The line of the element it acts on.
    pub target: Option<String>,
}

impl Acting {
    /// What it is: the first word of the action (`click`).
    pub fn kind(&self) -> &str {
        self.text.split_whitespace().next().unwrap_or_default()
    }
}

/// A script that runs in pages before their own.
#[derive(Debug, Clone)]
pub struct PageScript {
    /// Its name.
    pub id: String,
    /// The addresses of its pages (`https://*.example/*`).
    pub urls: Vec<String>,
    /// JavaScript.
    pub source: String,
}

/// The single source of network responses, time and randomness.
///
/// An environment around another one names it in [`Env::wraps`]: what it does not change then
/// passes through. Requests never pass by default (an `Env` that judges [`Env::fetch`] judges
/// what the other request methods send, as they fall back to it).
pub trait Env {
    /// The environment this one wraps, if any: it answers [`Env::note`], [`Env::secret`],
    /// [`Env::passkey`], [`Env::file`], [`Env::recorder`], [`Env::hooks`] and [`Env::profile`]
    /// for it.
    fn wraps(&self) -> Option<&dyn Env> {
        None
    }
    /// Takes note of what the agent did; the write policy reads it.
    fn note(&self, note: Note) {
        if let Some(e) = self.wraps() {
            e.note(note);
        }
    }
    /// Performs one exchange (redirects are not followed).
    fn fetch(&self, req: &Request) -> Result<Response, NetError>;
    /// Performs the exchanges, side by side where the environment can (a page's
    /// subresources); the answers in order. Each is handled as [`Env::fetch`] would.
    fn fetch_all(&self, reqs: &[Request]) -> Vec<Result<Response, NetError>> {
        reqs.iter().map(|r| self.fetch(r)).collect()
    }
    /// Starts one exchange, handled as [`Env::fetch`] would, without waiting for it: the
    /// answer comes from [`Env::arrivals`]. `now_ms` is the page's clock. `None`: this
    /// environment cannot (the caller uses [`Env::fetch`]).
    fn begin(&self, req: &Request, now_ms: u64) -> Option<Begun> {
        let _ = (req, now_ms);
        None
    }
    /// The answers to begun exchanges that are in, waiting up to `wait_ms` for the first
    /// when none is. `now_ms` is the page's clock.
    fn arrivals(&self, now_ms: u64, wait_ms: u64) -> Arrivals {
        let _ = (now_ms, wait_ms);
        Arrivals::default()
    }
    /// The page can be read without these begun exchanges: one that has sent nothing for 5 s
    /// fails with [`NetError::Timeout`] then, not after [`Limits::idle`]. One that answers is
    /// not touched. Unknown tickets are ignored.
    fn hurry(&self, tickets: &[u64]) {
        if let Some(e) = self.wraps() {
            e.hurry(tickets);
        }
    }
    /// Milliseconds since the Unix epoch.
    fn now_ms(&self) -> Result<u64, NetError>;
    /// A random number.
    fn random_u64(&self) -> Result<u64, NetError>;
    /// The value of secret `name` for a page of `origin` (`https://shop.test`). Environments
    /// without a vault have no secrets.
    fn secret(&self, name: &str, origin: &str) -> Result<String, NetError> {
        if let Some(e) = self.wraps() {
            return e.secret(name, origin);
        }
        Err(NetError::NoSecret(format!(
            "secret://{name} (no secrets are configured)"
        )))
    }

    /// A passkey operation for a page (WebAuthn): environments without a passkey store have
    /// none. The answer carries public data only.
    fn passkey(&self, call: &PasskeyCall) -> Result<PasskeyReply, NetError> {
        if let Some(e) = self.wraps() {
            return e.passkey(call);
        }
        Err(NetError::NoSecret(
            "no passkeys are configured (configure a store with --passkeys FILE)".into(),
        ))
    }

    /// Staged file `name` for a page of `origin` (an upload). Environments without staged
    /// files have none; a host path is never read.
    fn file(&self, name: &str, origin: &str) -> Result<StagedFile, NetError> {
        if let Some(e) = self.wraps() {
            return e.file(name, origin);
        }
        Err(NetError::Blocked(format!("file \"{name}\" is not staged")))
    }

    /// Realtime connections (WebSocket, server-sent events). Environments without a network
    /// have none.
    fn stream(&self, call: &StreamCall) -> Result<StreamReply, NetError> {
        match call {
            StreamCall::Open { req, .. } => Err(NetError::Blocked(format!(
                "realtime connections are not available here ({})",
                req.url
            ))),
            StreamCall::Poll { .. } => Ok(StreamReply::Events(Vec::new())),
            _ => Ok(StreamReply::Done),
        }
    }

    /// A hint that this `GET` will be sent soon: a networked environment may open its
    /// connection now. Nothing is sent or answered, and nothing observable changes. A layer
    /// that judges requests passes the hint on only if it would let the request through
    /// without asking anyone; the default drops it.
    fn preconnect(&self, req: &Request) {
        let _ = req;
    }

    /// The recording that keeps this session's steps, if any.
    fn recorder(&self) -> Option<&dyn Recorder> {
        self.wraps()?.recorder()
    }

    /// An isolated offline fixture for a speculative branch. Wrappers with access
    /// restrictions should return None unless they can preserve those restrictions.
    fn preview(&self) -> Option<Replay> {
        None
    }

    /// Who this environment says it is: the network client, headers and script
    /// values all follow it.
    fn profile(&self) -> Profile {
        self.wraps().map_or(Profile::agent(), Env::profile)
    }

    /// The operator's plugins, where they take part in the agent's steps.
    fn hooks(&self) -> Option<std::rc::Rc<dyn Hooks>> {
        self.wraps()?.hooks()
    }

    /// A clock for the time that passes while nobody uses a page (ms, from any start): a tab
    /// gives that time to its page before it is looked at again. `None`, as in a replay: none
    /// passes.
    fn uptime_ms(&self) -> Option<u64> {
        self.wraps()?.uptime_ms()
    }

    /// The steps of the recording that this environment serves, if it does.
    fn recorded_steps(&self) -> Option<&[Step]> {
        self.wraps().and_then(Env::recorded_steps)
    }
}

/// Byte bodies as base64 in serialized requests and responses (`#[serde(with = …)]`).
pub mod b64 {
    use base64::Engine as _;
    use serde::{Deserialize, Deserializer, Serializer};

    /// Bytes as a base64 string.
    pub fn serialize<S: Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&base64::engine::general_purpose::STANDARD.encode(bytes))
    }

    /// A base64 string as bytes.
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let s = String::deserialize(d)?;
        base64::engine::general_purpose::STANDARD
            .decode(s)
            .map_err(serde::de::Error::custom)
    }
}

impl<E: Env + ?Sized> Env for Box<E> {
    fn note(&self, note: Note) {
        (**self).note(note)
    }

    fn fetch(&self, req: &Request) -> Result<Response, NetError> {
        (**self).fetch(req)
    }

    fn fetch_all(&self, reqs: &[Request]) -> Vec<Result<Response, NetError>> {
        (**self).fetch_all(reqs)
    }

    fn begin(&self, req: &Request, now_ms: u64) -> Option<Begun> {
        (**self).begin(req, now_ms)
    }

    fn arrivals(&self, now_ms: u64, wait_ms: u64) -> Arrivals {
        (**self).arrivals(now_ms, wait_ms)
    }

    fn now_ms(&self) -> Result<u64, NetError> {
        (**self).now_ms()
    }

    fn random_u64(&self) -> Result<u64, NetError> {
        (**self).random_u64()
    }

    fn passkey(&self, call: &PasskeyCall) -> Result<PasskeyReply, NetError> {
        (**self).passkey(call)
    }

    fn secret(&self, name: &str, origin: &str) -> Result<String, NetError> {
        (**self).secret(name, origin)
    }

    fn file(&self, name: &str, origin: &str) -> Result<StagedFile, NetError> {
        (**self).file(name, origin)
    }

    fn stream(&self, call: &StreamCall) -> Result<StreamReply, NetError> {
        (**self).stream(call)
    }

    fn preconnect(&self, req: &Request) {
        (**self).preconnect(req);
    }

    fn hurry(&self, tickets: &[u64]) {
        (**self).hurry(tickets);
    }

    fn recorder(&self) -> Option<&dyn Recorder> {
        (**self).recorder()
    }

    fn preview(&self) -> Option<Replay> {
        (**self).preview()
    }

    fn profile(&self) -> Profile {
        (**self).profile()
    }

    fn hooks(&self) -> Option<std::rc::Rc<dyn Hooks>> {
        (**self).hooks()
    }

    fn uptime_ms(&self) -> Option<u64> {
        (**self).uptime_ms()
    }

    fn recorded_steps(&self) -> Option<&[Step]> {
        (**self).recorded_steps()
    }
}

impl<E: Env + ?Sized> Env for &E {
    fn note(&self, note: Note) {
        (**self).note(note)
    }

    fn fetch(&self, req: &Request) -> Result<Response, NetError> {
        (**self).fetch(req)
    }

    fn fetch_all(&self, reqs: &[Request]) -> Vec<Result<Response, NetError>> {
        (**self).fetch_all(reqs)
    }

    fn begin(&self, req: &Request, now_ms: u64) -> Option<Begun> {
        (**self).begin(req, now_ms)
    }

    fn arrivals(&self, now_ms: u64, wait_ms: u64) -> Arrivals {
        (**self).arrivals(now_ms, wait_ms)
    }

    fn now_ms(&self) -> Result<u64, NetError> {
        (**self).now_ms()
    }

    fn random_u64(&self) -> Result<u64, NetError> {
        (**self).random_u64()
    }

    fn passkey(&self, call: &PasskeyCall) -> Result<PasskeyReply, NetError> {
        (**self).passkey(call)
    }

    fn secret(&self, name: &str, origin: &str) -> Result<String, NetError> {
        (**self).secret(name, origin)
    }

    fn file(&self, name: &str, origin: &str) -> Result<StagedFile, NetError> {
        (**self).file(name, origin)
    }

    fn stream(&self, call: &StreamCall) -> Result<StreamReply, NetError> {
        (**self).stream(call)
    }

    fn preconnect(&self, req: &Request) {
        (**self).preconnect(req);
    }

    fn hurry(&self, tickets: &[u64]) {
        (**self).hurry(tickets);
    }

    fn recorder(&self) -> Option<&dyn Recorder> {
        (**self).recorder()
    }

    fn preview(&self) -> Option<Replay> {
        (**self).preview()
    }

    fn profile(&self) -> Profile {
        (**self).profile()
    }

    fn hooks(&self) -> Option<std::rc::Rc<dyn Hooks>> {
        (**self).hooks()
    }

    fn uptime_ms(&self) -> Option<u64> {
        (**self).uptime_ms()
    }

    fn recorded_steps(&self) -> Option<&[Step]> {
        (**self).recorded_steps()
    }
}

/// A passkey operation a page asks for (WebAuthn), as the browser forwards it to its
/// authenticator. Buffers are raw bytes.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum PasskeyCall {
    /// Whether a store exists (`isUserVerifyingPlatformAuthenticatorAvailable`).
    Available,
    /// `navigator.credentials.create()`: a new credential for `rp_id`.
    Create {
        /// The page's origin.
        origin: String,
        /// The relying party id the page asked for.
        rp_id: String,
        /// The user handle.
        user_id: Vec<u8>,
        /// The user's name, as the store lists it.
        user_name: String,
        /// Credentials that must not exist already.
        exclude: Vec<Vec<u8>>,
    },
    /// `navigator.credentials.get()`: an assertion over the client data.
    Get {
        /// The page's origin.
        origin: String,
        /// The relying party id.
        rp_id: String,
        /// Allowed credential ids (empty: any of the rp id's).
        allow: Vec<Vec<u8>>,
        /// SHA-256 of the client data.
        client_data_hash: Vec<u8>,
    },
}

/// What a passkey operation returns: public data only.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PasskeyReply {
    /// Whether a store exists.
    Available(bool),
    /// A new credential.
    Created {
        /// The credential id.
        id: Vec<u8>,
        /// The authenticator data (with the attested credential data).
        authenticator_data: Vec<u8>,
        /// The CBOR attestation object (`none`).
        attestation_object: Vec<u8>,
        /// The public key (SubjectPublicKeyInfo DER).
        public_key: Vec<u8>,
    },
    /// An assertion.
    Signed {
        /// The credential id.
        id: Vec<u8>,
        /// The authenticator data.
        authenticator_data: Vec<u8>,
        /// The ES256 signature (DER).
        signature: Vec<u8>,
        /// The user handle.
        user_handle: Vec<u8>,
    },
    /// The page's request was refused: a DOMException name and message.
    Refused {
        /// `NotAllowedError`, `SecurityError`, `InvalidStateError`, …
        name: String,
        /// Why.
        message: String,
    },
}
