//! pageon's browser networking, over [`pageon_env::Env`].
//!
//! One place applies the browser's rules to every request a page makes (document, stylesheet,
//! script, frame, `fetch`, XHR):
//! - the egress policy: the private network is refused unless allowed; mixed content is
//!   blocked;
//! - honest request headers (`Accept`, `Origin`, `Referer`, `Sec-Fetch-*`, `Cookie`);
//! - redirects, CORS (with preflight) and response tainting, per the Fetch standard;
//! - an RFC 6265bis cookie jar ([`cookie`]) and Web Storage ([`storage`]);
//! - a request log, so callers see what a page fetched and what was refused.
//!
//! It is deterministic: time is passed in, and the only I/O is the `Env` argument.
//!
//! ```
//! use pageon_env::{Exchange, Log, Replay};
//! use pageon_net::{Client, Dest, FetchRequest, Net};
//!
//! let mut log = Log::default();
//! log.exchanges.push(Exchange {
//!     method: "GET".into(),
//!     url: "https://a.test/".into(),
//!     status: 200,
//!     headers: vec![("set-cookie".into(), "sid=1; Secure".into())],
//!     body: Some("hi".into()),
//!     ..Exchange::default()
//! });
//! let mut net = Net::default();
//! let req = FetchRequest::navigate(url::Url::parse("https://a.test/").unwrap());
//! let res = net.fetch(&Replay::new(log), req, 0).unwrap();
//! assert_eq!(res.body, b"hi");
//! assert_eq!(net.cookies(0)[0].name, "sid");
//! ```

pub mod aipref;
pub mod caches;
pub mod code;
pub mod cookie;
pub mod csp;
mod fetch;
pub mod hints;
pub mod idb;
mod referrer;
pub mod refusal;
pub mod robots;
pub mod service_workers;
pub mod site;
pub mod state;
pub mod storage;

use std::collections::{BTreeMap, HashMap};
use std::fmt;

pub use cookie::{Cookie, SameSite};
pub use fetch::{accept, forbidden_request_header, no_cors_header};
pub use referrer::ReferrerPolicy;
pub use refusal::{Refusal, RefusalKind};
pub use robots::Robots;
pub use state::{
    DatabaseState, IndexState, Item, OriginState, Raw, RecordState, StorageState, StoreState,
};
pub use storage::{QuotaExceeded, Storage};

/// The MIME type and the bytes of a `data:` URL, its fragment left out (Fetch, "data: URL
/// processor").
pub fn data_url(url: &str) -> Option<(String, Vec<u8>)> {
    let data = data_url::DataUrl::process(url).ok()?;
    let (body, _) = data.decode_to_vec().ok()?;
    Some((data.mime_type().to_string(), body))
}
use url::Url;

/// Most origins one document hints to preconnect.
pub const MAX_PRECONNECTS: usize = 6;

/// What a request is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Dest {
    /// A top-level document.
    Document,
    /// A frame's document.
    Frame,
    /// A classic script.
    Script,
    /// A stylesheet.
    Style,
    /// An image (fetched when a tab is first painted).
    Image,
    /// `fetch()`.
    Fetch,
    /// `XMLHttpRequest`.
    Xhr,
    /// `navigator.sendBeacon()`: a report whose answer no script gets.
    Beacon,
    /// The site's robots.txt, fetched before its first page.
    Robots,
    /// A WebSocket's handshake (`GET`) and frames (`SEND`).
    WebSocket,
    /// An `EventSource`'s stream.
    EventSource,
    /// A worker's script.
    Worker,
    /// A service worker's script.
    ServiceWorker,
}

impl Dest {
    /// The name in the request log.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Document => "document",
            Self::Frame => "frame",
            Self::Script => "script",
            Self::Style => "style",
            Self::Image => "image",
            Self::Fetch => "fetch",
            Self::Xhr => "xhr",
            Self::Beacon => "beacon",
            Self::Robots => "robots",
            Self::WebSocket => "websocket",
            Self::EventSource => "eventsource",
            Self::Worker => "worker",
            Self::ServiceWorker => "serviceworker",
        }
    }
}

/// What service workers do for pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ServiceWorkers {
    /// None is installed: the site is not visited again.
    Off,
    /// They are installed, and the requests of pages do not go through them.
    Bypassed,
    /// As in a browser.
    #[default]
    On,
}

/// Request mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// A navigation.
    Navigate,
    /// Same-origin only.
    SameOrigin,
    /// CORS.
    Cors,
    /// No CORS: cross-origin responses are opaque to script.
    NoCors,
}

/// Credentials mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Credentials {
    /// Never send or store cookies.
    Omit,
    /// Only for same-origin requests (the `fetch` default).
    SameOrigin,
    /// Always.
    Include,
}

/// Redirect mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Redirect {
    /// Follow (up to `max_redirects`).
    Follow,
    /// A redirect is a network error.
    Error,
    /// Return an opaque-redirect response.
    Manual,
}

/// How a request uses the HTTP cache (`fetch(…, {cache})`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CacheMode {
    /// As HTTP says.
    #[default]
    Default,
    /// Neither read nor kept.
    NoStore,
    /// Not read.
    Reload,
    /// The server is asked whether what is kept still holds.
    NoCache,
    /// What is kept is used, however old.
    ForceCache,
    /// Nothing is asked of the network.
    OnlyIfCached,
}

impl CacheMode {
    const ALL: [(Self, &str); 6] = [
        (Self::Default, "default"),
        (Self::NoStore, "no-store"),
        (Self::Reload, "reload"),
        (Self::NoCache, "no-cache"),
        (Self::ForceCache, "force-cache"),
        (Self::OnlyIfCached, "only-if-cached"),
    ];

    /// The mode called `name`.
    pub fn parse(name: &str) -> Option<Self> {
        let mut all = Self::ALL.iter();
        all.find(|(_, n)| *n == name).map(|(m, _)| *m)
    }

    /// Its name.
    pub fn as_str(self) -> &'static str {
        let mut all = Self::ALL.iter();
        all.find(|(m, _)| *m == self).map_or("default", |(_, n)| n)
    }

    /// What is sent with it.
    pub(crate) fn headers(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::NoStore | Self::Reload => {
                &[("pragma", "no-cache"), ("cache-control", "no-cache")]
            }
            Self::NoCache => &[("cache-control", "max-age=0")],
            _ => &[],
        }
    }
}

/// The page that makes a request.
#[derive(Debug, Clone)]
pub struct Client {
    /// Browsing context and document instance for recording and replay.
    pub frame_id: u32,
    /// Monotonic within a network session, including same-URL reloads.
    pub generation: u64,
    /// The requesting document's URL (origin, referrer, mixed content).
    pub url: Url,
    /// The base address a document without one of its own (`about:blank`, `about:srcdoc`) has
    /// from the document that made it.
    pub made_at: Option<Url>,
    /// The top-level site (`https://example.com`), for `SameSite` and partitioned cookies.
    pub top_site: String,
    /// Whether every frame from the top down to this document is same-site with the top.
    pub same_site_ancestors: bool,
    /// The top-level document's origin.
    pub top_origin: String,
    /// Whether the "tools" permissions-policy feature (WebMCP) is allowed here: the
    /// top-level document and same-origin frames; cross-origin frames only when delegated
    /// with `<iframe allow="tools">`.
    pub tools: bool,
    /// The sandbox of the document's frame (`<iframe sandbox>`, inherited by nested frames).
    pub sandbox: Option<Sandbox>,
    /// The document's content security policies and its referrer policy.
    pub policies: csp::Policies,
    /// The addresses of the documents around it, the top one first; `None` for one of an opaque
    /// origin.
    pub ancestors: Vec<Option<Url>>,
    /// `document.referrer`: the address its own request carried.
    pub referrer: std::rc::Rc<str>,
}

/// What a sandboxed frame may do (`<iframe sandbox="allow-…">`): everything not allowed is
/// off. Without `allow-same-origin` the document has an opaque origin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Sandbox {
    /// `allow-same-origin`: the document keeps its origin.
    pub same_origin: bool,
    /// `allow-scripts`.
    pub scripts: bool,
    /// `allow-forms`.
    pub forms: bool,
    /// `allow-popups`.
    pub popups: bool,
    /// `allow-modals`.
    pub modals: bool,
    /// `allow-top-navigation`.
    pub top: bool,
    /// `allow-top-navigation-by-user-activation`.
    pub top_by_user: bool,
    /// `allow-downloads`.
    pub downloads: bool,
}

impl Sandbox {
    /// The flags of a `sandbox` attribute's value.
    pub fn parse(value: &str) -> Self {
        let mut s = Self::default();
        for t in value.split_ascii_whitespace() {
            match t.to_ascii_lowercase().as_str() {
                "allow-same-origin" => s.same_origin = true,
                "allow-scripts" => s.scripts = true,
                "allow-forms" => s.forms = true,
                "allow-popups" => s.popups = true,
                "allow-modals" => s.modals = true,
                "allow-top-navigation" => s.top = true,
                "allow-top-navigation-by-user-activation" => s.top_by_user = true,
                "allow-downloads" => s.downloads = true,
                _ => {}
            }
        }
        s
    }

    /// What both allow (a nested frame keeps its ancestors' restrictions).
    #[must_use]
    pub fn and(self, o: Self) -> Self {
        Self {
            same_origin: self.same_origin && o.same_origin,
            scripts: self.scripts && o.scripts,
            forms: self.forms && o.forms,
            popups: self.popups && o.popups,
            modals: self.modals && o.modals,
            top: self.top && o.top,
            top_by_user: self.top_by_user && o.top_by_user,
            downloads: self.downloads && o.downloads,
        }
    }
}

impl Client {
    /// The top-level document at `url`.
    pub fn top(url: &Url) -> Self {
        Self {
            frame_id: 0,
            generation: 0,
            url: url.clone(),
            made_at: None,
            top_site: site::site(url),
            same_site_ancestors: true,
            top_origin: url.origin().ascii_serialization(),
            tools: true,
            sandbox: None,
            policies: csp::Policies::default(),
            ancestors: Vec::new(),
            referrer: "".into(),
        }
    }

    /// The document's origin: opaque (unique) in a sandbox without `allow-same-origin`.
    pub fn origin(&self) -> url::Origin {
        if self.opaque() {
            url::Origin::new_opaque()
        } else {
            self.url.origin()
        }
    }

    /// Whether the document's origin is opaque: a `data:` address, or a sandbox without
    /// `allow-same-origin`.
    pub fn opaque(&self) -> bool {
        self.url.scheme() == "data" || self.sandbox.is_some_and(|s| !s.same_origin)
    }

    /// Whether `SameSite` cookies go to `url`: every document from the top down to this one is
    /// of its site. An opaque origin is of no site.
    pub fn same_site_to(&self, url: &Url) -> bool {
        !self.opaque() && self.same_site_ancestors && site::site(url) == self.top_site
    }

    /// This client inside a frame sandboxed with `attr` (on top of its own sandbox).
    #[must_use]
    pub fn sandboxed(mut self, attr: Option<&str>) -> Self {
        if let Some(a) = attr {
            let s = Sandbox::parse(a);
            self.sandbox = Some(self.sandbox.map_or(s, |own| own.and(s)));
        }
        self
    }

    /// This client in the sandboxes its policies ask for.
    #[must_use]
    pub fn confined(self) -> Self {
        let all = self.policies.sandboxes();
        all.iter().fold(self, |c, s| c.sandboxed(Some(s)))
    }

    /// A frame at `url` inside this document; `delegated` when its `<iframe>` allows "tools".
    pub fn frame(&self, url: &Url) -> Self {
        let own = (!self.opaque()).then(|| self.url.clone());
        Self {
            ancestors: self.ancestors.iter().cloned().chain([own]).collect(),
            referrer: "".into(),
            frame_id: 0,
            generation: 0,
            url: url.clone(),
            made_at: None,
            top_site: self.top_site.clone(),
            same_site_ancestors: self.same_site_ancestors && site::site(url) == self.top_site,
            top_origin: self.top_origin.clone(),
            tools: self.tools && !self.opaque() && url.origin() == self.url.origin(),
            sandbox: self.sandbox,
            policies: csp::Policies::default(),
        }
    }

    /// What the document's relative addresses are resolved against, but for a `<base>`.
    pub fn base(&self) -> &Url {
        self.made_at.as_ref().unwrap_or(&self.url)
    }

    /// The client of a document made without a request by this one: with a copy of its
    /// policies, which are its own from then on.
    #[must_use]
    pub fn heir(&self) -> Self {
        Self {
            policies: self.policies.copy(),
            ..self.clone()
        }
    }

    /// Whose storage a document of `origin` with this client uses: the origin's, or, when a
    /// document of another site is among those from the top down to it, what the origin has
    /// under this top-level site (`origin^site`). A widget embedded in two sites cannot tell
    /// that they have the same visitor.
    pub fn storage_key(&self, origin: &str) -> String {
        if self.same_site_ancestors || self.opaque() {
            origin.to_string()
        } else {
            format!("{origin}^{}", self.top_site)
        }
    }

    /// Whether this document's origin differs from the top-level document's.
    pub fn third_party(&self) -> bool {
        self.url.origin().ascii_serialization() != self.top_origin
    }
}

/// A request.
#[derive(Debug, Clone)]
pub struct FetchRequest {
    /// Method (upper-case for the standard ones).
    pub method: String,
    /// URL.
    pub url: Url,
    /// Headers set by the page (forbidden names are dropped).
    pub headers: Vec<(String, String)>,
    /// Body.
    pub body: Vec<u8>,
    /// Destination.
    pub dest: Dest,
    /// Mode.
    pub mode: Mode,
    /// Credentials mode.
    pub credentials: Credentials,
    /// Redirect mode.
    pub redirect: Redirect,
    /// Maximum redirects followed.
    pub max_redirects: usize,
    /// The requesting page; `None` for a load the caller asked for.
    pub client: Option<Client>,
    /// What vouches for a script, for the client's content security policies.
    pub pass: csp::Pass,
    /// A form's submission: the client's `form-action` decides, also on a redirect.
    pub form: Option<csp::Policies>,
    /// The address to give in place of the client's (`fetch(…, {referrer})`).
    pub referrer: Option<Url>,
    /// A navigation that a person or an agent caused, not a script alone.
    pub by_user: bool,
    /// A service worker sends it again for its page: what the page could load but no script may
    /// read is opaque ([`Fetched::hidden`]).
    pub again: bool,
    /// How it uses the HTTP cache.
    pub cache: CacheMode,
}

impl FetchRequest {
    /// A top-level navigation the caller asked for.
    pub fn navigate(url: Url) -> Self {
        Self {
            method: "GET".into(),
            url,
            headers: Vec::new(),
            body: Vec::new(),
            dest: Dest::Document,
            mode: Mode::Navigate,
            credentials: Credentials::Include,
            redirect: Redirect::Follow,
            max_redirects: 20,
            client: None,
            pass: csp::Pass::default(),
            form: None,
            referrer: None,
            by_user: true,
            again: false,
            cache: CacheMode::Default,
        }
    }

    /// A subresource of `client` (script, stylesheet, frame): `GET`, no CORS, with cookies.
    pub fn subresource(url: Url, dest: Dest, client: Client) -> Self {
        Self {
            mode: if dest == Dest::Frame {
                Mode::Navigate
            } else {
                Mode::NoCors
            },
            dest,
            client: Some(client),
            by_user: false,
            ..Self::navigate(url)
        }
    }
}

/// Response type, as script sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Same-origin.
    Basic,
    /// Cross-origin, allowed by CORS.
    Cors,
    /// Cross-origin `no-cors`: no status, headers or body.
    Opaque,
    /// `redirect: "manual"`.
    OpaqueRedirect,
    /// Made by a script (a service worker's answer).
    Made,
}

impl Kind {
    /// `Response.type`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Basic => "basic",
            Self::Cors => "cors",
            Self::Opaque => "opaque",
            Self::OpaqueRedirect => "opaqueredirect",
            Self::Made => "default",
        }
    }
}

/// A response.
#[derive(Debug, Clone)]
pub struct Fetched {
    /// Type.
    pub kind: Kind,
    /// Status (0 for opaque responses).
    pub status: u16,
    /// Status text (`""` for opaque responses).
    pub status_text: String,
    /// Headers visible for `kind` (never `Set-Cookie`).
    pub headers: Vec<(String, String)>,
    /// Body (empty for opaque responses).
    pub body: Vec<u8>,
    /// Final URL.
    pub url: Url,
    /// Whether a redirect was followed.
    pub redirected: bool,
    /// Every URL visited, the first included.
    pub chain: Vec<String>,
    /// The `Referer` of the last request; empty for none.
    pub referrer: String,
    /// What no script sees of an opaque response.
    pub hidden: Option<std::rc::Rc<Hidden>>,
    /// It was kept since then (ms since the Unix epoch) in a cache of the site.
    pub kept: Option<u64>,
}

/// What an opaque response holds: a cache keeps it and a service worker answers with it, but
/// no script reads it.
#[derive(Debug)]
pub struct Hidden {
    /// Status.
    pub status: u16,
    /// Headers.
    pub headers: Vec<(String, String)>,
    /// Body.
    pub body: Vec<u8>,
    /// It answered a navigation, and is a document of its own address.
    pub document: bool,
}

impl Fetched {
    /// Where an answer that is a redirect leads.
    pub fn sends_to(&self) -> Option<Url> {
        if !matches!(self.status, 301 | 302 | 303 | 307 | 308) {
            return None;
        }
        self.url.join(self.header("location")?).ok()
    }

    /// The first header with this (lower-case) name.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

/// Why a request was refused before it was sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    /// The host is on the private network (`private network address 10.0.0.5`, or what DNS
    /// answered).
    PrivateNetwork(String),
    /// An `http:` subresource of an `https:` page.
    MixedContent,
    /// The site's robots.txt disallows the page for pageon (`robots.txt disallows /x (rule
    /// "Disallow: /x")`).
    Robots(String),
    /// A `file:` URL requested by a web page, or reached by a redirect from the web.
    LocalFile,
    /// The page's own content security policy: the directive that refused.
    Policy(&'static str),
    /// A script that is not what its `integrity` says.
    Integrity,
    /// A script or style whose answer says that it is something else.
    Type {
        /// `script` or `style`.
        wanted: &'static str,
        /// What the answer says it is.
        mime: String,
        /// Refused only because of `X-Content-Type-Options: nosniff`.
        nosniff: bool,
    },
}

impl fmt::Display for Block {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PrivateNetwork(why) => f.write_str(why),
            Self::MixedContent => f.write_str("mixed content (http from an https page)"),
            Self::Robots(why) => f.write_str(why),
            Self::Integrity => f.write_str("not what its integrity attribute says"),
            Self::Type {
                wanted,
                mime,
                nosniff,
            } => {
                write!(f, "its type '{mime}' is no {wanted}")?;
                if *nosniff {
                    f.write_str(
                        " and the site forbids guessing (X-Content-Type-Options: nosniff)",
                    )?;
                }
                Ok(())
            }
            Self::Policy(d) => write!(f, "the page's content security policy ({d})"),
            Self::LocalFile => {
                f.write_str("file URL from a web page (only local pages may load local files)")
            }
        }
    }
}

impl FetchError {
    /// Whether the page's own content security policy refused the request.
    pub fn by_policy(&self) -> bool {
        matches!(
            self,
            Self::Blocked {
                reason: Block::Policy(_),
                ..
            }
        )
    }
}

/// A failed request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchError {
    /// Refused by the egress policy.
    Blocked {
        /// The refused URL.
        url: String,
        /// Why.
        reason: Block,
    },
    /// CORS refused the response (or the preflight).
    Cors(String),
    /// More redirects than allowed.
    TooManyRedirects(Vec<String>),
    /// Any other redirect failure (`redirect: "error"`, a bad `Location`).
    Redirect(String),
    /// The transport failed.
    Network(pageon_env::NetError),
}

impl fmt::Display for FetchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Blocked { url, reason } => write!(f, "blocked {url}: {reason}"),
            Self::Cors(m) => write!(f, "CORS: {m}"),
            Self::TooManyRedirects(c) => write!(f, "too many redirects ({})", c.len() - 1),
            Self::Redirect(m) => write!(f, "redirect: {m}"),
            Self::Network(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for FetchError {}

/// How a logged request ended.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Outcome {
    /// A response arrived (any status).
    Ok,
    /// Refused by the egress policy.
    Blocked(String),
    /// Refused by CORS.
    Cors(String),
    /// Failed (network, redirects).
    Failed(String),
}

/// One request a load made.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RequestEntry {
    /// Method.
    pub method: String,
    /// URL requested.
    pub url: String,
    /// Destination.
    pub dest: Dest,
    /// Final status, if a response arrived.
    pub status: Option<u16>,
    /// Final URL, when redirected.
    pub final_url: Option<String>,
    /// Outcome.
    pub outcome: Outcome,
    /// `Set-Cookie` headers that were not stored: `name (reason)`.
    pub cookies_rejected: Vec<String>,
    /// Served from the session's HTTP cache (no request was sent).
    pub from_cache: bool,
    /// Served from the HTTP cache after the server confirmed it (`304 Not Modified`).
    #[serde(default)]
    pub revalidated: bool,
    /// When it was sent and how long its answer took (`{:#}` prints it).
    #[serde(default)]
    pub timing: Option<Timing>,
}

/// When a request was sent, from the session's first request, and how long it took: for
/// the operator's request list, never visible to a page. Two entries that differ only in
/// timing are equal, so recorded and replayed loads compare equal.
#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
pub struct Timing {
    /// Sent this many ms after the session's first request.
    pub at_ms: u32,
    /// Ms until the answer was complete.
    pub took_ms: u32,
}

impl PartialEq for Timing {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for Timing {}

/// The operator's clock for request timing.
#[allow(clippy::disallowed_methods)] // diagnostics only; pages read time through the Env
pub(crate) fn tick() -> std::time::Instant {
    std::time::Instant::now()
}

impl fmt::Display for RequestEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let status = match (&self.outcome, self.status) {
            (Outcome::Ok, Some(s)) => s.to_string(),
            // A frame a page sent: no response of its own.
            (Outcome::Ok, None) if self.method == "SEND" => "sent".into(),
            (Outcome::Blocked(_), _) => "blocked".into(),
            (Outcome::Cors(_), _) => "cors-blocked".into(),
            _ => "failed".into(),
        };
        write!(
            f,
            "{} {status} {} {}",
            self.method,
            self.dest.as_str(),
            self.url
        )?;
        if let Some(to) = &self.final_url {
            write!(f, " → {to}")?;
        }
        if self.from_cache {
            f.write_str(" (cache)")?;
        } else if self.revalidated {
            f.write_str(" (revalidated)")?;
        }
        match &self.outcome {
            Outcome::Ok => {}
            Outcome::Blocked(r) | Outcome::Cors(r) | Outcome::Failed(r) => write!(f, " ({r})")?,
        }
        if let (true, Some(t)) = (f.alternate(), self.timing) {
            write!(
                f,
                " · {} ms at {}.{:02} s",
                t.took_ms,
                t.at_ms / 1000,
                t.at_ms % 1000 / 10
            )?;
        }
        for c in &self.cookies_rejected {
            write!(f, "\n  cookie rejected: {c}")?;
        }
        Ok(())
    }
}

/// What a `blob:` address stands for. The document that made it owns it; [`Net`] finds it.
#[derive(Debug)]
pub struct Object {
    /// The origin that made it, as text.
    pub origin: String,
    /// Its bytes.
    pub bytes: std::rc::Rc<[u8]>,
    /// Its MIME type, or nothing.
    pub content_type: String,
    /// Revoked: only requests made before may still read it.
    pub revoked: std::cell::Cell<bool>,
}

/// The label of a request that a page sends while it is left.
pub const LEAVING: &str = "leaving";

/// A session's network state: cookies, Web Storage, the egress policy and the request log.
#[derive(Debug, Clone, Default)]
pub struct Net {
    generation: u64,
    /// The `blob:` addresses of the documents that are open.
    objects: HashMap<String, std::rc::Weak<Object>>,
    jar: cookie::Jar,
    pub(crate) cache: pageon_env::cache::Cache,
    /// Compiled scripts, for the next page of a site.
    pub code: code::CodeCache,
    local: HashMap<String, Storage>,
    session: HashMap<String, Storage>,
    /// Whether requests may reach the private network (default: no).
    pub allow_private: bool,
    /// Which literal loopback URLs may be reached.
    pub loopback: pageon_env::Loopback,
    /// Whether top-level documents honour robots.txt (`LoadOptions::robots`).
    pub robots: bool,
    /// Top-level documents ask for Markdown first (`Accept: text/markdown`): read-only crawls
    /// only (`LoadOptions::prefer_markdown`).
    pub prefer_markdown: bool,
    /// The agent action being performed, copied into every request it causes.
    pub cause: Option<pageon_env::Cause>,
    /// A picture of the page is being made: its requests are not the page's.
    pub painting: bool,
    /// Engine labels for the requests of the current action (`tool:NAME`, `consequential`
    /// for WebMCP tool calls).
    pub labels: Vec<String>,
    /// robots.txt per origin, fetched once per session.
    pub(crate) robots_txt: HashMap<String, robots::Robots>,
    log: Vec<RequestEntry>,
    /// The databases of IndexedDB, by storage key.
    idb: BTreeMap<String, idb::turns::Site>,
    /// What sites keep with the Cache API, by storage key.
    caches: BTreeMap<String, caches::Caches>,
    /// The service workers of the sites.
    pub workers: service_workers::Workers,
    /// What service workers do for pages.
    pub service_workers: ServiceWorkers,
    /// Answers that came before their fetch asked (sent ahead by [`Net::preload`], begun
    /// by [`Net::fetch_or_wait`]), each kept for the one identical request.
    pub(crate) preloaded: Vec<(
        pageon_env::Request,
        Result<pageon_env::Response, pageon_env::NetError>,
    )>,
    /// Requests on their way ([`pageon_env::Env::begin`]): the request, its ticket, and when
    /// it was sent (ms, the page's clock).
    pub(crate) inflight: Vec<(pageon_env::Request, u64, u64)>,
    /// The last tickets whose answers came in, in that order.
    pub(crate) woken: Vec<u64>,
    /// The session's first request, for [`Timing`].
    pub(crate) epoch: Option<std::time::Instant>,
    /// Requests sent ahead of their fetch: URL, when sent, when answered.
    pub(crate) ahead: Vec<(String, std::time::Instant, Option<std::time::Instant>)>,
}

impl Net {
    /// Bind a newly created document to a stable, session-local replay identity.
    pub fn bind_document(&mut self, client: &mut Client, frame: u32) {
        self.generation += 1;
        client.generation = self.generation;
        client.frame_id = frame;
        self.objects.retain(|_, o| o.strong_count() > 0);
        // The frame's previous document is gone, and with it the requests it would send.
        self.preloaded.retain(|(r, _)| r.source.frame != frame);
        self.inflight.retain(|(r, ..)| r.source.frame != frame);
    }

    /// Makes `url` (`blob:`) stand for `object` while its owner keeps it.
    pub fn name_object(&mut self, url: String, object: &std::rc::Rc<Object>) {
        self.objects.insert(url, std::rc::Rc::downgrade(object));
    }

    /// The number [`Net::bind_document`] gives to the next document.
    pub fn next_generation(&self) -> u64 {
        self.generation + 1
    }

    /// What the site with this storage key keeps with the Cache API.
    pub fn caches(&mut self, key: &str) -> &mut caches::Caches {
        self.caches.entry(key.to_string()).or_default()
    }

    /// What a `blob:` address stands for, with its fragment left out.
    pub fn object(&self, url: &str) -> Option<std::rc::Rc<Object>> {
        let key = url.split('#').next().unwrap_or(url);
        self.objects.get(key)?.upgrade()
    }

    /// The answer to a request whose address holds the content or names it (`data:`,
    /// `blob:`); `None` for any other. Nothing is sent or logged.
    pub fn inline(&self, req: &FetchRequest) -> Option<Result<Fetched, FetchError>> {
        fetch::inline(self, req)
    }

    /// The `Content-Usage` preferences robots.txt states for `url`, when it was read.
    pub fn content_usage(&self, url: &Url) -> Option<String> {
        let robots = self.robots_txt.get(&url.origin().ascii_serialization())?;
        let path = match url.query() {
            Some(q) => format!("{}?{q}", url.path()),
            None => url.path().to_string(),
        };
        robots.usage(&path).map(str::to_string)
    }

    /// Performs `req` through `env` at `now` (ms since the Unix epoch), and logs it.
    pub fn fetch(
        &mut self,
        env: &dyn pageon_env::Env,
        req: FetchRequest,
        now: u64,
    ) -> Result<Fetched, FetchError> {
        fetch::fetch(self, env, req, now)
    }

    /// [`Net::fetch`], or `Err(ticket)` while the answer `req` needs is on its way: ask again
    /// once [`Net::landed`] names the ticket. Each hop is built and checked as
    /// [`Net::fetch`] would; only a `GET` that is not a document waits this way, and only in an
    /// environment that can begin requests ([`pageon_env::Env::begin`]).
    pub fn fetch_or_wait(
        &mut self,
        env: &dyn pageon_env::Env,
        req: FetchRequest,
        now: u64,
    ) -> Result<Result<Fetched, FetchError>, u64> {
        fetch::fetch_or_wait(self, env, req, now)
    }

    /// Collects the answers that are in, waiting up to `wait_ms` for the first; returns how
    /// long it waited (on the page's clock) and whether any came.
    pub fn poll(&mut self, env: &dyn pageon_env::Env, now: u64, wait_ms: u64) -> (u64, bool) {
        fetch::poll(self, env, now, wait_ms)
    }

    /// Which of these tickets are not on their way any more, in the order their answers came.
    /// All documents of a session share this state and two may wait for one ticket, so each
    /// asks about its own.
    pub fn landed(&self, tickets: impl IntoIterator<Item = u64>) -> Vec<u64> {
        let on_the_way = |t: &u64| self.inflight.iter().any(|(_, x, _)| x == t);
        let mut landed: Vec<u64> = tickets.into_iter().filter(|t| !on_the_way(t)).collect();
        landed.sort_by_cached_key(|t| (self.woken.iter().position(|w| w == t), *t));
        landed
    }

    /// The document in `frame` can be read without the scripts it still waits for: one that
    /// has sent nothing for 5 s is given up ([`pageon_env::Env::hurry`]).
    pub fn hurry_scripts(&self, env: &dyn pageon_env::Env, frame: u32) {
        let scripts: Vec<u64> = (self.inflight.iter())
            .filter(|(r, ..)| r.source.frame == frame)
            .filter(|(r, ..)| r.source.destination == Dest::Script.as_str())
            .map(|(_, ticket, _)| *ticket)
            .collect();
        if !scripts.is_empty() {
            env.hurry(&scripts);
        }
    }

    /// Stops waiting for these answers: nobody asks for them any more.
    pub fn abandon(&mut self, tickets: &[u64]) {
        self.inflight.retain(|(_, t, _)| !tickets.contains(t));
    }

    /// The requests still on their way: ticket, URL, and when it was sent (ms, the page's
    /// clock).
    pub fn in_flight(&self) -> impl Iterator<Item = (u64, &str, u64)> {
        (self.inflight.iter()).map(|(r, ticket, since)| (*ticket, r.url.as_str(), *since))
    }

    /// Sends the first hop of these `GET`s side by side, ahead of the fetches that will ask
    /// for them (a document's stylesheets and scripts, a level of module imports, the page's
    /// queued `fetch()`es). Each is built as [`Net::fetch`] would build it, past the same
    /// egress, cookie, cache and CORS rules; an answer is kept only for a later request that
    /// is byte-for-byte the same (cookies changed in between: it is sent again). Requests
    /// that need a preflight, robots.txt or another method are left to their fetch.
    pub fn preload(&mut self, env: &dyn pageon_env::Env, reqs: Vec<FetchRequest>, now: u64) {
        fetch::preload(self, env, reqs, now);
    }

    /// Hints that `client`'s document will soon request these URLs (its stylesheets, scripts,
    /// `rel=preconnect` links): the environment may open connections to their origins now, at
    /// most [`MAX_PRECONNECTS`] distinct origins and never the document's own. A URL a fetch
    /// would refuse (private network, mixed content, `file:`) gives no hint. Nothing is sent
    /// or logged, so recordings and replays are unchanged.
    pub fn preconnect(
        &self,
        env: &dyn pageon_env::Env,
        client: &Client,
        urls: impl IntoIterator<Item = Url>,
    ) {
        fetch::preconnect(self, env, client, urls);
    }

    /// The handshake request of a realtime connection a document opens: a WebSocket
    /// (`ws:`/`wss:`, cookies as for its `http(s):` URL, always with `Origin`) or an event
    /// stream (`http(s):`, cookies when same-origin or `with_credentials`). The egress checks
    /// of a fetch apply (private network, mixed content); a refusal is logged and returned.
    pub fn stream_request(
        &mut self,
        client: &Client,
        url: &Url,
        dest: Dest,
        with_credentials: bool,
        now: u64,
    ) -> Result<pageon_env::Request, FetchError> {
        fetch::stream_request(self, client, url, dest, with_credentials, now)
    }

    /// Stores the cookies a realtime handshake's answer set.
    pub fn stream_cookies(
        &mut self,
        client: &Client,
        url: &Url,
        with_credentials: bool,
        headers: &[(String, String)],
        now: u64,
    ) {
        fetch::stream_cookies(self, client, url, with_credentials, headers, now);
    }

    /// Logs a realtime connection's handshake or a frame (`SEND`, no status).
    pub fn log_stream(
        &mut self,
        method: &str,
        url: &str,
        dest: Dest,
        status: Option<u16>,
        outcome: Outcome,
    ) {
        self.log.push(RequestEntry {
            method: method.into(),
            url: url.into(),
            dest,
            status,
            final_url: None,
            outcome,
            cookies_rejected: Vec::new(),
            from_cache: false,
            revalidated: false,
            timing: None,
        });
    }

    /// The requests logged since the last call.
    pub fn take_log(&mut self) -> Vec<RequestEntry> {
        std::mem::take(&mut self.log)
    }

    /// The cookies still valid at `now`.
    pub fn cookies(&self, now: u64) -> Vec<Cookie> {
        self.jar.all(now)
    }

    /// Adds cookies as they are (an import), replacing cookies with the same name, domain and
    /// path.
    pub fn add_cookies(&mut self, cookies: &[Cookie]) {
        self.jar.add(cookies);
    }

    /// Removes every cookie.
    pub fn clear_cookies(&mut self) {
        self.jar.clear();
    }

    /// `document.cookie` for a document of `client` at `now`.
    pub fn document_cookie(&self, client: &Client, now: u64) -> String {
        self.jar.header(&script_cx(client), now)
    }

    /// `document.cookie = value` (ignored silently when rejected, as in browsers).
    pub fn set_document_cookie(&mut self, client: &Client, value: &str, now: u64) {
        let _ = self.jar.set(value, &script_cx(client), now);
    }

    /// How often the cookies changed: a number that moved says to look again.
    pub fn cookie_changes(&self) -> u64 {
        self.jar.changes()
    }

    /// The cookies that scripts of a document of `client` see at `now`, as
    /// [`document_cookie`](Self::document_cookie) lists them.
    pub fn script_cookies(&self, client: &Client, now: u64) -> Vec<Cookie> {
        let seen = self.jar.matching(&script_cx(client), now);
        seen.into_iter().cloned().collect()
    }

    /// The `localStorage` area of a [storage key](Client::storage_key).
    pub fn local_storage(&mut self, origin: &str) -> &mut Storage {
        self.local.entry(origin.to_string()).or_default()
    }

    /// The `sessionStorage` area of a storage key, for pages outside a tab (each tab has areas
    /// of its own).
    pub fn session_storage(&mut self, origin: &str) -> &mut Storage {
        self.session.entry(origin.to_string()).or_default()
    }

    /// The IndexedDB databases of a storage key (name → snapshot).
    pub fn idb(&mut self, key: &str) -> &mut idb::turns::Site {
        self.idb.entry(key.to_string()).or_default()
    }

    /// The storage keys with databases, and how often their data changed.
    pub fn idb_keys(&self) -> Vec<(String, u64)> {
        let sites = self.idb.iter();
        sites.map(|(k, s)| (k.clone(), s.changed)).collect()
    }

    /// Undoes the transactions of other windows that ones of `window` wait for; what is to be
    /// told, by storage key.
    pub fn idb_free(&mut self, window: u32) -> Vec<(String, idb::turns::Notice)> {
        let mut told = Vec::new();
        for (key, site) in &mut self.idb {
            if site.free(window) {
                told.extend(site.take_notices().into_iter().map(|n| (key.clone(), n)));
            }
        }
        told
    }
}

fn script_cx(client: &Client) -> cookie::Context<'_> {
    cookie::Context {
        url: &client.url,
        top_site: &client.top_site,
        same_site: client.same_site_ancestors && site::site(&client.url) == client.top_site,
        top_level_safe_nav: false,
        script: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_urls_as_fetch_reads_them() {
        for (url, mime, body) in [
            ("data:,a%20b#c", "text/plain;charset=US-ASCII", &b"a b"[..]),
            (
                "data:text/javascript,%+1%zz%4",
                "text/javascript",
                b"%+1%zz%4",
            ),
            ("data:image/png;base64,/+ 8=", "image/png", b"\xff\xef"),
            ("DATA:image/png,%ff%00", "image/png", b"\xff\x00"),
        ] {
            let want = Some((mime.to_string(), body.to_vec()));
            assert_eq!(data_url(url), want, "{url}");
        }
        assert_eq!(data_url("data:nothing"), None);
        assert_eq!(data_url("https://a.test/"), None);
    }

    #[test]
    fn sandbox_flags_parse_and_nest() {
        let s = Sandbox::parse(" allow-scripts\tALLOW-FORMS allow-unknown ");
        assert!(s.scripts && s.forms && !s.same_origin && !s.popups && !s.modals);
        let top = Url::parse("https://a.test/").unwrap_or_else(|e| panic!("{e}"));
        let frame = Client::top(&top)
            .sandboxed(Some("allow-scripts allow-same-origin"))
            .frame(&top);
        assert!(!frame.opaque());
        // A nested sandbox keeps the outer restrictions: no `allow-same-origin` anywhere above.
        let inner = Client::top(&top)
            .sandboxed(Some("allow-scripts"))
            .frame(&top)
            .sandboxed(Some("allow-scripts allow-same-origin"));
        assert!(inner.opaque());
        assert_eq!(inner.origin().ascii_serialization(), "null");
        assert!(Client::top(&top).sandboxed(None).sandbox.is_none());
    }
}
