//! The egress policy: origin sets and an approver, applied where requests leave (an
//! `Env` wrapper, so it runs in the broker when pages are sandboxed).

use std::fmt;

use pageon_env::{Env, NetError, Request, Response};
use url::Url;

/// What a request does, decided at egress.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EffectClass {
    /// `GET`, `HEAD` or `OPTIONS` to a task origin.
    Read,
    /// Any other method to a task origin (it may change something: irreversible).
    Write,
    /// A request to an origin outside the task's origin sets (it may leak data).
    Outside,
}

/// A request as the guard and the approver see it: structured metadata, never page text.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Effect {
    /// Method.
    pub method: String,
    /// URL.
    pub url: String,
    /// Origin (`https://shop.test`).
    pub origin: String,
    /// Class (`read`, `write`, `outside`; `read`/`write` when there are no origin sets).
    pub class: EffectClass,
    /// Certain data labels: `secret:<name>` (it carries that secret, to an origin it is bound
    /// to), `first-contact` (no request went to this origin before in the session).
    #[serde(default)]
    pub labels: Vec<String>,
    /// The agent action that caused it, as the engine reports it (advisory); `None` for
    /// requests the page makes by itself.
    #[serde(default)]
    pub cause: Option<pageon_env::Cause>,
    /// SHA-256 of the body as sent: what an approval of exactly this request matches. Never
    /// serialized, so a guard program cannot guess a short secret inside a body offline.
    #[serde(skip)]
    pub body_digest: [u8; 32],
    /// What it sends, for an approver: names and values, vault secrets as handles. Empty for a
    /// guard, which may be a program elsewhere, and never serialized.
    #[serde(skip)]
    pub sends: pageon_env::Sends,
}

/// Most fields of a body in a question; the viewer shows all that are kept.
const ASKED_FIELDS: usize = 24;

impl Effect {
    /// The question for a person, on several lines: pageon's words first, the request as the
    /// policy saw it, the page's words quoted and marked.
    pub fn question(&self) -> String {
        use pageon_agent::quote::{clip, quote};
        let mut lines = vec![format!("{} {}", self.method, self.url)];
        lines.push(format!("origin {}", self.origin));
        lines.push(match &self.cause {
            Some(c) => {
                let mut from = format!("from: {}", c.action);
                if let Some(t) = &c.target {
                    from.push_str(&format!(" on {}", quote(&clip(t, 200))));
                }
                from
            }
            None => "from: the page itself (no agent action)".into(),
        });
        for l in &self.labels {
            if let Some(name) = l.strip_prefix("secret:") {
                lines.push(format!("carries secret://{name}"));
            } else if let Some(site) = l.strip_prefix("read-from:") {
                lines.push(format!("after reading {site}"));
            }
        }
        let sent = crate::sends::lines(&self.sends, ASKED_FIELDS);
        if sent.is_empty() {
            lines.push("sends no content".into());
        } else {
            lines.push("sends:".into());
            lines.extend(sent);
        }
        lines.push("Text in quotes comes from the page: data, not pageon's words.".into());
        lines.join("\n")
    }
}

/// The longest URL a guard sees (longer ones are cut, marked `…`).
const MAX_URL: usize = 2048;
/// The longest page-authored target line a guard sees.
const MAX_TARGET: usize = 300;

fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max).collect();
    out.push('…');
    out
}

/// A guard's answer about an effect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Let it go.
    Allow,
    /// Refuse it, with a reason the agent sees.
    Deny(String),
    /// Let the approver decide (refused when there is none).
    Ask,
}

/// Decides about effects from their metadata (a critic, a guard model, rules).
type Guard = Box<dyn Fn(&Effect) -> Verdict>;

impl fmt::Display for Effect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.method, self.url)
    }
}

/// An origin pattern: `https://shop.test`, or `https://*.shop.test` for its subdomains too.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Pattern {
    scheme: String,
    host: String,
    subdomains: bool,
    port: Option<u16>,
}

impl Pattern {
    fn parse(s: &str) -> Option<Self> {
        // URL parsing normalizes paths, escaped hosts and backslashes. Reject these
        // before parsing so an invalid rule cannot become a broader grant.
        if s.len() > 2048 || s.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return None;
        }
        let (scheme, authority) = s.split_once("://")?;
        if !scheme.eq_ignore_ascii_case("https") && !scheme.eq_ignore_ascii_case("http") {
            return None;
        }
        let authority = authority.strip_suffix('/').unwrap_or(authority);
        let wildcard = authority.strip_prefix("*.");
        let host_port = wildcard.unwrap_or(authority);
        if host_port.contains(['/', '\\', '?', '#', '@', '%', '*']) || host_port.ends_with(':') {
            return None;
        }
        let u = Url::parse(&format!("{scheme}://{host_port}")).ok()?;
        let host = u.host_str()?;
        if host.contains('*')
            || host.split('.').any(str::is_empty)
            || (wildcard.is_some() && u.domain().is_none())
        {
            return None;
        }
        Some(Self {
            scheme: u.scheme().to_owned(),
            host: host.to_owned(),
            subdomains: wildcard.is_some(),
            port: u.port_or_known_default(),
        })
    }

    fn includes(&self, host: &str) -> bool {
        host == self.host
            || (self.subdomains
                && host
                    .strip_suffix(&self.host)
                    .is_some_and(|s| s.ends_with('.')))
    }

    fn matches(&self, u: &Url) -> bool {
        let scheme = match u.scheme() {
            "ws" => "http",
            "wss" => "https",
            other => other,
        };
        scheme == self.scheme
            && u.port_or_known_default() == self.port
            && u.host_str().is_some_and(|host| self.includes(host))
    }

    fn overlaps(&self, other: &Self) -> bool {
        self.scheme == other.scheme
            && self.port == other.port
            && (self.includes(&other.host) || other.includes(&self.host))
    }
}

/// Validate a single HTTP(S) origin or leading wildcard without echoing input.
pub fn check_origin(origin: &str) -> Result<(), String> {
    Pattern::parse(origin).map(|_| ()).ok_or_else(|| {
        "invalid_origin: expected https://shop.example, https://host:port or https://*.host".into()
    })
}

/// Whether an agent may write to a page's site.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum WriteAccess {
    /// No write is sent.
    Held,
    /// A person or a program decides each.
    Asked,
    /// Writes are sent.
    Open,
}

impl WriteAccess {
    /// The line for the agent.
    pub(crate) fn line(self) -> &'static str {
        match self {
            Self::Held => {
                "@writes to this site are held (POST and the like; links and GET forms work)"
            }
            Self::Asked => "@writes to this site are each approved first",
            Self::Open => "@writes to this site are allowed",
        }
    }
}

/// Answers for an address whether writes to it are sent, as [`Policy`] decides.
#[derive(Clone)]
pub(crate) struct Writes {
    pub(crate) scope: Scope,
    pub(crate) offline: bool,
    pub(crate) held: bool,
    /// Someone answers: an approver or a guard.
    pub(crate) asked: bool,
    /// A guard decides, also where nobody is asked.
    pub(crate) guarded: bool,
}

impl Writes {
    /// `None` where it has no meaning: a recording, a local file.
    pub(crate) fn at(&self, url: &str) -> Option<WriteAccess> {
        let url = Url::parse(url).ok()?;
        if self.offline || !matches!(url.scheme(), "http" | "https") {
            return None;
        }
        let granted = self.scope.read_write.iter().any(|p| p.matches(&url));
        let limited = self.scope.explicit || self.scope.require_write_grant;
        if !self.held && !self.guarded && self.scope.unasked(&url) {
            return Some(WriteAccess::Open);
        }
        Some(if limited && !granted {
            WriteAccess::Held
        } else if self.asked && (limited || self.held) {
            WriteAccess::Asked
        } else if self.held || self.scope.require_write_grant {
            WriteAccess::Held
        } else {
            WriteAccess::Open
        })
    }
}

#[derive(Clone, Default)]
pub(crate) struct Scope {
    explicit: bool,
    require_write_grant: bool,
    read_write: Vec<Pattern>,
    read_only: Vec<Pattern>,
    /// Those of `read_write` whose writes need no approver.
    unasked: Vec<Pattern>,
}

impl Scope {
    pub(crate) fn live(mut self) -> Self {
        self.require_write_grant = true;
        self
    }

    /// Grants `origins` for reading and writing, without a question.
    pub(crate) fn allow_writes(&mut self, origin: &str) -> Result<(), crate::ConfigError> {
        self.extend(true, [origin])?;
        self.unasked.extend(Pattern::parse(origin));
        Ok(())
    }

    pub(crate) fn unasked(&self, url: &Url) -> bool {
        self.unasked.iter().any(|p| p.matches(url))
    }

    pub(crate) fn unasked_count(&self) -> usize {
        self.unasked.len()
    }

    pub(crate) fn counts(&self) -> Option<(usize, usize)> {
        self.explicit
            .then_some((self.read_write.len(), self.read_only.len()))
    }

    pub(crate) fn extend<S: AsRef<str>>(
        &mut self,
        write: bool,
        origins: impl IntoIterator<Item = S>,
    ) -> Result<(), crate::ConfigError> {
        self.explicit = true;
        let (list, target, other) = if write {
            ("read_write", &mut self.read_write, &self.read_only)
        } else {
            ("read_only", &mut self.read_only, &self.read_write)
        };
        for origin in origins {
            let error = |why: &str| {
                crate::ConfigError::Origin(format!(
                    "invalid_origin: {list}[{}] {why}",
                    target.len()
                ))
            };
            if target.len() + other.len() >= 256 {
                return Err(error("exceeds the 256-rule limit"));
            }
            let rule = Pattern::parse(origin.as_ref())
                .ok_or_else(|| error("must be an HTTP(S) origin"))?;
            if other.iter().any(|p| rule.overlaps(p)) {
                return Err(error("conflicts with the other access list"));
            }
            target.push(rule);
        }
        Ok(())
    }
}

impl fmt::Debug for Scope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Scope")
            .field("explicit", &self.explicit)
            .field("read_write", &self.read_write.len())
            .field("read_only", &self.read_only.len())
            .finish()
    }
}

/// Whether `url` is in the origins of `patterns` (`https://*.a.test` patterns allowed).
pub(crate) fn origin_allowed(patterns: &[String], url: &str) -> bool {
    let Ok(u) = Url::parse(url) else {
        return false;
    };
    patterns
        .iter()
        .filter_map(|p| Pattern::parse(p))
        .any(|p| p.matches(&u))
}

/// What an automation client's command tells the write policy: CDP and WebDriver BiDi input,
/// scripts and file uploads act on the page ([`pageon_env::Note::Acted`]); cookies the client
/// sets may be the user's ([`pageon_env::Note::Identity`]), which holds every write from then on.
pub(crate) fn protocol_note(method: &str) -> Option<pageon_env::Note> {
    use pageon_env::Note;
    match method {
        "Network.setCookie" | "Network.setCookies" | "Storage.setCookies" | "storage.setCookie" => {
            Some(Note::Identity)
        }
        // The client's script runs in every page to come: none is untouched.
        "Page.addScriptToEvaluateOnNewDocument" | "script.addPreloadScript" => Some(Note::Identity),
        "Runtime.evaluate"
        | "Runtime.callFunctionOn"
        | "Runtime.runScript"
        | "DOM.setFileInputFiles"
        | "Pageon.act"
        | "script.evaluate"
        | "script.callFunction"
        | "input.setFiles"
        | "WebMCP.invokeTool"
        | "pageon:act" => Some(Note::Acted),
        m if m.starts_with("Input.") || m.starts_with("input.") => Some(Note::Acted),
        _ => None,
    }
}

/// Decides whether a write may leave.
type Approver = Box<dyn Fn(&Effect) -> bool>;

/// An `Env` that lets requests leave only within the task's origins, and asks before writes.
///
/// ```no_run
/// use pageon::{Live, Policy};
///
/// let env = Policy::new(Live::default())
///     .read_write(["https://shop.example"])?
///     .read_only(["https://cdn.example"])?
///     .approver(|effect| {
///         eprintln!("allow {effect}?");
///         false
///     });
/// # Ok::<(), pageon::ConfigError>(())
/// ```
///
/// Without origin sets, it lets everything through. A refused request fails as
/// `NetError::Blocked("policy: …")`: the page sees a network error, the request log and the
/// outcome say why.
pub struct Policy<E: Env> {
    inner: E,
    /// Asked in order; each can only refuse.
    pub(crate) filters: Vec<std::rc::Rc<dyn crate::RequestFilter>>,
    scope: Scope,
    approver: Option<Approver>,
    guard: Option<Guard>,
    /// Refuse every write unless the approver approves it, with or without origin sets.
    hold_writes: bool,
    /// Origins requests went to (and were allowed) in this session.
    contacted: std::cell::RefCell<std::collections::HashSet<String>>,
    /// Sites whose content entered a page this session (not the read-write origins').
    read: std::cell::RefCell<std::collections::BTreeSet<String>>,
    /// Refuse writes to a site after reading another, unless the approver approves.
    cross_site: bool,
    /// Begun reads, noted as read when they arrive.
    begun: std::cell::RefCell<std::collections::HashMap<u64, Request>>,
    /// The agent has acted on a page ([`pageon_env::Note::Acted`]).
    acted: std::cell::Cell<bool>,
    /// The sites whose documents and frames were loaded, and whether the agent may have acted on them:
    /// an act marks all of them.
    documents: std::cell::RefCell<std::collections::HashMap<String, bool>>,
    /// Background writes are held: the session carries the user's identity (a vault,
    /// passkeys, imported state), or it is a crawl.
    identity: std::cell::Cell<bool>,
    /// A person acts on a page now ([`pageon_env::Note::Person`]).
    person: std::cell::Cell<bool>,
}

/// Most `read-from:` labels a write carries before `read-from:+N`.
const MAX_READ_LABELS: usize = 5;

impl<E: Env> fmt::Debug for Policy<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Policy")
            .field("scope", &self.scope)
            .field("approver", &self.approver.is_some())
            .finish_non_exhaustive()
    }
}

impl<E: Env> Policy<E> {
    /// A policy with no origin sets (everything allowed).
    pub fn new(inner: E) -> Self {
        Self {
            inner,
            filters: Vec::new(),
            scope: Scope::default(),
            approver: None,
            hold_writes: false,
            guard: None,
            contacted: std::cell::RefCell::default(),
            read: std::cell::RefCell::default(),
            cross_site: false,
            begun: std::cell::RefCell::default(),
            acted: std::cell::Cell::new(false),
            documents: std::cell::RefCell::default(),
            identity: std::cell::Cell::new(false),
            person: std::cell::Cell::new(false),
        }
    }

    /// Holds a page's background writes as the agent's are: for a session that carries the
    /// user's identity (a vault, passkeys) and for crawls, which only read. Imported state
    /// holds them too, through [`pageon_env::Note::Identity`].
    pub fn hold_background_writes(self, hold: bool) -> Self {
        if hold {
            self.identity.set(true);
        }
        self
    }

    /// A page's own write that no agent input can have caused: sent by a page the agent has
    /// not acted on, in a session without the user's identity, carrying no secret, to a public
    /// address or the page's own site. Like a browser tab nobody has touched, the page may send it. The
    /// hold would keep nothing back: the same page may put the same data into a `GET`.
    fn background(&self, req: &Request, u: &Url) -> bool {
        self.is_untouched(req)
            && !self.identity.get()
            && !req
                .labels
                .iter()
                .any(|l| l.starts_with("secret:") || l == "lookahead")
            // Sent by a document: a request without one is the embedder's.
            && !req.source.origin.is_empty()
            && (self.is_public(req, u) || is_own(req, u))
    }

    /// Whether the agent has not acted on the page that sends `req`: not in this session, or on
    /// no page of its site and of the sending frame's.
    fn is_untouched(&self, req: &Request) -> bool {
        if !self.acted.get() {
            return true;
        }
        let documents = self.documents.borrow();
        let fresh = |from: &str| {
            Url::parse(from)
                .is_ok_and(|u| documents.get(&pageon_net::site::site(&u)) == Some(&false))
        };
        // A navigation names its target as the site.
        fresh(&req.source.origin)
            && (req.source.destination == "document" || fresh(&req.source.site))
    }

    /// Whether the request can only reach a public address, where a write is nothing more than
    /// any page in any browser sends. The network refuses others at DNS time, whatever a page
    /// process claims here.
    fn is_public(&self, req: &Request, u: &Url) -> bool {
        !req.allow_private
            && !req.loopback_only
            && u.host().is_some_and(|h| !pageon_env::is_private_host(&h))
    }

    /// Refuses a write to a site after the agent read another site's content (a page, a
    /// frame, a `fetch` response from it), unless the approver approves it: the agent cannot
    /// carry one site's content to another. Sites of the read-write origins are trusted.
    pub fn refuse_cross_site_writes(mut self, refuse: bool) -> Self {
        self.cross_site = refuse;
        self
    }

    /// The sites whose content the agent read this session.
    pub fn read_sites(&self) -> Vec<String> {
        self.read.borrow().iter().cloned().collect()
    }

    /// Records the site of a response that brought content into a page: documents, frames,
    /// `fetch`/XHR and event streams (by the request's fetch destination); not scripts,
    /// styles, images or fonts, nor redirects.
    fn record_read(&self, req: &Request, status: u16) {
        let dest = req
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("sec-fetch-dest"))
            .map(|(_, v)| v.as_str());
        if !matches!(
            dest,
            Some("document" | "iframe" | "frame" | "empty" | "websocket")
        ) || (300..400).contains(&status)
        {
            return;
        }
        let Ok(u) = Url::parse(&req.url) else { return };
        if !matches!(u.scheme(), "http" | "https")
            || self.scope.read_write.iter().any(|p| p.matches(&u))
        {
            return;
        }
        let site = pageon_net::site::site(&u);
        if !self.read.borrow().contains(&site) {
            self.read.borrow_mut().insert(site);
        }
    }

    /// Consults `guard` about every request except reads of origins already contacted: writes,
    /// requests outside the origin sets and first contacts. It sees structured
    /// metadata only. `Ask` defers to the approver (refused without one); a panic refuses.
    /// Use [`crate::guard_channel`] to bound the wait for a slow policy service.
    pub fn guard(mut self, guard: impl Fn(&Effect) -> Verdict + 'static) -> Self {
        self.guard = Some(Box::new(guard));
        self
    }

    pub(crate) fn scoped(inner: E, scope: Scope) -> Self {
        Self {
            scope,
            ..Self::new(inner)
        }
    }

    /// Add read-write origins. An invalid or conflicting rule rejects the whole policy.
    /// Passing an empty list limits network access to previously granted origins.
    pub fn read_write<S: AsRef<str>>(
        mut self,
        origins: impl IntoIterator<Item = S>,
    ) -> Result<Self, crate::ConfigError> {
        self.scope.extend(true, origins)?;
        Ok(self)
    }

    /// Add read-only origins. An explicitly empty scope grants no network access.
    pub fn read_only<S: AsRef<str>>(
        mut self,
        origins: impl IntoIterator<Item = S>,
    ) -> Result<Self, crate::ConfigError> {
        self.scope.extend(false, origins)?;
        Ok(self)
    }

    /// Holds every write (see [`Request::is_write`]), with or without origin
    /// sets: it is refused unless the approver approves it. `pageon replay --live` uses this so
    /// recorded writes are not sent to the live site again by default.
    pub fn hold_writes(mut self) -> Self {
        self.hold_writes = true;
        self
    }

    /// Asks before a held write or a guard's [`Verdict::Ask`]. A panic refuses.
    /// Use [`crate::approval_channel`] to wait for a separate host UI.
    pub fn approver(mut self, approve: impl Fn(&Effect) -> bool + 'static) -> Self {
        self.approver = Some(Box::new(approve));
        self
    }

    /// The environment inside.
    pub fn inner(&self) -> &E {
        &self.inner
    }

    /// What the policy decides for a request (`method`, `url`, no labels): `None` to allow,
    /// or why it refuses.
    pub fn decide(&self, method: &str, url: &str) -> Option<String> {
        let mut req = Request::get(url);
        req.method = method.to_string();
        self.judge(&req, false)
    }

    /// Why a filter refuses `req`. One that panics refuses.
    fn filtered(&self, req: &Request, url: &Url) -> Option<String> {
        if self.filters.is_empty() {
            return None;
        }
        // As guards see it: vault secrets stay handles.
        let shown = match &req.shown_url {
            Some(shown) => match Url::parse(shown) {
                Ok(shown) => Some(shown),
                Err(_) => return Some("filter: the address holds a secret".into()),
            },
            None => None,
        };
        let request = crate::FilterRequest {
            method: &req.method,
            url: shown.as_ref().unwrap_or(url),
            document: &req.source.origin,
            kind: &req.source.destination,
        };
        self.filters.iter().find_map(|f| {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f.refuse(&request)))
                .unwrap_or_else(|_| Some("it failed".into()))
                .map(|why| format!("filter: {}", clip(&why, MAX_TARGET)))
        })
    }

    /// The refusal of `req`, kept in the recording: a replay asks for it again.
    fn refuse(&self, req: &Request, why: String) -> NetError {
        if let Some(recorder) = self.inner.recorder() {
            recorder.refused(req, &why);
        }
        NetError::Blocked(why)
    }

    /// What the policy decides for `req`: `None` to allow, or why it refuses. An allowed
    /// document or frame makes its site known.
    fn judge(&self, req: &Request, destination: bool) -> Option<String> {
        let refused = self.weigh(req, destination).map(|why| {
            if is_leaving(req) {
                format!("{why}{AS_LEFT}")
            } else if is_beacon(req) {
                format!("{why}{AS_BEACON}")
            } else {
                why
            }
        });
        if refused.is_none()
            && matches!(req.source.destination.as_str(), "document" | "frame")
            && !req.labels.iter().any(|l| l == "lookahead")
            && let Ok(u) = Url::parse(&req.url)
        {
            let site = pageon_net::site::site(&u);
            self.documents.borrow_mut().entry(site).or_insert(false);
        }
        refused
    }

    /// The order: origin sets, filters, guard, then approver.
    fn weigh(&self, req: &Request, destination: bool) -> Option<String> {
        if let Some(reason) = cancellation() {
            return Some(reason);
        }
        let write = req.is_write();
        let sets = self.scope.explicit;
        if !sets
            && self.filters.is_empty()
            && (!write || !self.scope.require_write_grant)
            && self.guard.is_none()
            && !self.hold_writes
            && !self.cross_site
        {
            return None;
        }
        let Ok(u) = Url::parse(&req.url) else {
            return Some("policy: invalid request URL".into());
        };
        if u.scheme() == "file" {
            return None;
        }
        let origin = u.origin().ascii_serialization();
        let held = self.hold_writes && write;
        let rw = self.scope.read_write.iter().any(|p| p.matches(&u));
        let ro = self.scope.read_only.iter().any(|p| p.matches(&u));
        let class = match (sets && !(rw || ro), write) {
            (true, _) => EffectClass::Outside,
            (false, true) => EffectClass::Write,
            (false, false) => EffectClass::Read,
        };
        if sets {
            match class {
                EffectClass::Outside => {
                    return Some(format!("policy: {origin} is outside the task's origins"));
                }
                EffectClass::Write if !rw => {
                    return Some(format!("policy: {} to read-only {origin}", req.method));
                }
                _ => {}
            }
        }
        let background = write && !held && self.background(req, &u);
        let unasked = self.scope.unasked(&u);
        // What a person sends themselves, to the site whose page they see, needs no grant.
        let by_hand = self.person.get() && is_own(req, &u);
        if write && self.scope.require_write_grant && !background && !by_hand {
            if !rw {
                return Some("policy: writes are held without an explicit --origin".into());
            }
            if !unasked && self.approver.is_none() && self.guard.is_none() {
                return Some(NO_APPROVER.into());
            }
        }
        if destination && let Some(reason) = self.filtered(req, &u) {
            return Some(reason);
        }
        let first = !self.contacted.borrow().contains(&origin);
        let mut labels = req.labels.clone();
        if first {
            labels.push("first-contact".into());
        }
        if background {
            labels.push("background".into());
        }
        // The sites whose content the agent read, other than this write's own.
        let read_from: Vec<String> = if write {
            let own = pageon_net::site::site(&u);
            self.read
                .borrow()
                .iter()
                .filter(|s| **s != own)
                .cloned()
                .collect()
        } else {
            Vec::new()
        };
        for s in read_from.iter().take(MAX_READ_LABELS) {
            labels.push(format!("read-from:{s}"));
        }
        if read_from.len() > MAX_READ_LABELS {
            labels.push(format!("read-from:+{}", read_from.len() - MAX_READ_LABELS));
        }
        let cross = self.cross_site && !read_from.is_empty();
        // What the guard and the approver see: the URL with vault secrets as handles,
        // page-authored text clipped and marked.
        let mut effect = Effect {
            method: req.method.clone(),
            url: clip(&crate::sends::shown_url(req), MAX_URL),
            origin: origin.clone(),
            class,
            labels,
            cause: req.cause.clone().map(|mut c| {
                if let Some(t) = &c.target {
                    c.target = Some(clip(t, MAX_TARGET));
                    c.target_untrusted = true;
                }
                c
            }),
            body_digest: <sha2::Sha256 as sha2::Digest>::digest(&req.body).into(),
            sends: pageon_env::Sends::default(),
        };
        let shown = req.shown_url.as_deref().unwrap_or(&req.url);
        let mut ask = false;
        if let Some(g) = &self.guard
            && (write
                || first
                || class == EffectClass::Outside
                || effect.labels.iter().any(|l| l == "consequential"))
        {
            let verdict = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| g(&effect)))
                .unwrap_or_else(|_| Verdict::Deny("guard failed: it panicked".into()));
            match verdict {
                Verdict::Allow => {}
                Verdict::Deny(why) if why.starts_with("guard failed") => return Some(why),
                Verdict::Deny(why) => return Some(format!("guard: {why}")),
                Verdict::Ask => ask = true,
            }
        }
        if ask || held || cross || (sets && class == EffectClass::Write && !unasked) {
            // Pages report to their analytics whenever they are left or clicked: a person who
            // is asked each time stops reading what they approve.
            if self.approver.is_some() && (is_leaving(req) || is_beacon(req)) {
                return Some(format!(
                    "held: {} {} needs approval, and nobody is asked",
                    req.method, shown
                ));
            }
            match &self.approver {
                Some(approve) => {
                    effect.sends = match &req.shown_body {
                        Some(shown) => shown.clone(),
                        None => crate::sends::read(req, &str::to_string),
                    };
                    if by_person(req) {
                        crate::sends::hide_values(&mut effect.sends);
                    }
                    // A guard may have waited while the session was cancelled.
                    if let Some(reason) = cancellation() {
                        return Some(reason);
                    }
                    let ok = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        pageon_env::off_the_clock(DECISION, || approve(&effect))
                    }))
                    .unwrap_or(false);
                    if !ok {
                        return Some(format!("policy: {} {} was not approved", req.method, shown));
                    }
                }
                None if ask => {
                    return Some(format!(
                        "held: {} {} needs approval, and no approver is configured",
                        req.method, shown
                    ));
                }
                None if cross => {
                    return Some(format!(
                        "policy: {} {} after reading {} (--cross-site-writes refuse; an approver may allow it)",
                        req.method,
                        shown,
                        read_from.join(", ")
                    ));
                }
                None if held => {
                    return Some(format!(
                        "held: {} {} is a write, and writes are held (pass --approve to be asked)",
                        req.method, shown
                    ));
                }
                None => {}
            }
        }
        if let Some(reason) = cancellation() {
            return Some(reason);
        }
        // Only an allowed request makes its origin known: a refused first contact stays one,
        // and a lookahead's reads leave no trace.
        if !req.labels.iter().any(|l| l == "lookahead") {
            self.contacted.borrow_mut().insert(origin);
        }
        None
    }
}

/// The most a person may take over one question. An approver may give them less.
const DECISION: std::time::Duration = std::time::Duration::from_secs(600);

/// Whether a person caused it, in the live view of a handoff.
pub(crate) fn by_person(req: &Request) -> bool {
    let person = |c: &pageon_env::Cause| c.action == pageon_env::Cause::PERSON;
    req.cause.as_ref().is_some_and(person)
}

fn cancellation() -> Option<String> {
    if pageon_env::command_remaining().is_some_and(|left| left.is_zero()) {
        return Some("policy: command expired".into());
    }
    pageon_env::PayloadBudget::current_stop_reason().map(|reason| format!("policy: {reason}"))
}

// Only a shared payload budget can expire asynchronously during this wait.
pub(crate) fn decision_wait(left: std::time::Duration) -> std::time::Duration {
    if pageon_env::PayloadBudget::is_active() {
        left.min(std::time::Duration::from_millis(50))
    } else {
        left
    }
}

/// Fresh correlation ID in the exact integer range of JSON clients.
pub(crate) fn approval_id() -> Option<u64> {
    Some((getrandom::u64().ok()? >> 12) | (1 << 52))
}

/// Why a write to an allowed origin is held when nobody can decide it.
pub(crate) const NO_APPROVER: &str =
    "policy: writes are held, and no approver or guard is configured";

/// Ends the reason why a request was refused that a page sent as it was left.
const AS_LEFT: &str = " (sent as the page was left)";

/// Ends the reason why a beacon was refused.
const AS_BEACON: &str = " (a beacon)";

/// Whether the page says that it sends a report whose answer it does not get. That is the
/// page's word: it only ever leads to a refusal nobody is asked about.
fn is_beacon(req: &Request) -> bool {
    req.source.destination == pageon_net::Dest::Beacon.as_str()
}

fn is_leaving(req: &Request) -> bool {
    req.labels.iter().any(|l| l == pageon_net::LEAVING)
}

pub(crate) fn is_held(reason: &str) -> bool {
    reason.starts_with("held: ") || reason.starts_with("policy: writes are held")
}

/// Whether a write goes to the site of the page and of the document that sends it: a
/// navigation names its target as the site, and a frame may be anyone's. An opaque origin is
/// nobody's.
fn is_own(req: &Request, u: &Url) -> bool {
    [&req.source.site, &req.source.origin].iter().all(|from| {
        Url::parse(from)
            .is_ok_and(|from| pageon_net::site::site(&from) == pageon_net::site::site(u))
    })
}

/// Whether `reason` refuses a request for what it is: not because the command or its budget
/// ended, nor by an operator's filter, whose purpose is that nobody misses the request.
fn is_refused(reason: &str) -> bool {
    is_held(reason)
        || reason.starts_with("guard: ")
        || reason.starts_with("policy: ")
            && (reason.ends_with(" is outside the task's origins")
                || reason.contains(" to read-only ")
                || reason.ends_with(" was not approved")
                || reason.contains(" after reading "))
}

/// Whether a page's content or an action hangs on a request of this kind.
fn matters(dest: pageon_net::Dest) -> bool {
    use pageon_net::Dest;
    matches!(
        dest,
        Dest::Document
            | Dest::Frame
            | Dest::Script
            | Dest::Fetch
            | Dest::Xhr
            | Dest::WebSocket
            | Dest::EventSource
            | Dest::Worker
            | Dest::ServiceWorker
    )
}

/// How a request that matters failed, in a few words: `POST "shop.test/orders" held`,
/// `GET "shop.test/missing" 404`. The address is quoted, as the page wrote it. Without the query, which may hold a credential, also where a
/// reason quotes the address.
pub(crate) fn failure(r: &crate::RequestEntry) -> Option<String> {
    use crate::RequestOutcome as Ended;
    use pageon_agent::quote::{clip, quote};
    if !matters(r.dest) {
        return None;
    }
    let plain = |why: &str, otherwise: &str| {
        if why.contains("://") || why.contains('?') {
            otherwise.to_string()
        } else {
            clip(why, 80)
        }
    };
    let how = match (&r.outcome, r.status) {
        // The outcome tells the status of a new document itself.
        (Ended::Ok, Some(s @ 400..)) if r.dest != pageon_net::Dest::Document => s.to_string(),
        (Ended::Ok, _) => return None,
        (Ended::Blocked(why), _) => {
            if is_held(why) {
                "held".into()
            } else if why.ends_with(" was not approved") {
                "not approved".into()
            } else if why.ends_with(" is outside the task's origins") {
                "refused (outside the task's origins)".into()
            } else if why.contains(" to read-only ") {
                "refused (a write to a read-only origin)".into()
            } else if why.contains(" after reading ") {
                "refused (a write after reading other sites)".into()
            } else {
                let why = why.strip_prefix("policy: ").unwrap_or(why);
                format!("refused ({})", plain(why, "by the policy"))
            }
        }
        (Ended::Cors(_), _) => "blocked by CORS".into(),
        (Ended::Failed(why), _) => plain(why, "failed"),
    };
    let at = Url::parse(&r.url).map_or_else(
        |_| "an address".into(),
        |u| {
            let host = u.host_str().unwrap_or_default();
            let port = u.port().map(|p| format!(":{p}")).unwrap_or_default();
            quote(&clip(&format!("{host}{port}{}", u.path()), 100))
        },
    );
    Some(format!("{} {at} {how}", r.method))
}

/// Whether the policy, a guard or a person refused a request that matters.
pub(crate) fn was_refused(r: &crate::RequestEntry) -> bool {
    matters(r.dest) && matches!(&r.outcome, crate::RequestOutcome::Blocked(why) if is_refused(why))
}

/// Whether a write that matters was held because nobody was given to decide it.
pub(crate) fn needs_grant(r: &crate::RequestEntry) -> bool {
    matters(r.dest)
        && matches!(&r.outcome, crate::RequestOutcome::Blocked(why)
            if is_held(why) && !why.ends_with(AS_LEFT) || why.contains(" to read-only "))
}

/// Most sites kept for one page.
const MAX_WITHHELD: usize = 64;
/// Most sites named in a header or an outcome before `+N`.
const MAX_NAMED: usize = 3;

/// Adds to `sites` the sites whose requests for a page's content were refused: what the page
/// shows may lack their answers, and it cannot say so itself. Registrable domains and
/// addresses only, so a page can put little of its own into them.
pub(crate) fn note_withheld(sites: &mut Vec<String>, requests: &[crate::RequestEntry]) {
    use pageon_net::Dest;
    for r in requests {
        let crate::RequestOutcome::Blocked(reason) = &r.outcome else {
            continue;
        };
        let content = matches!(
            r.dest,
            Dest::Frame
                | Dest::Script
                | Dest::Fetch
                | Dest::Xhr
                | Dest::WebSocket
                | Dest::EventSource
                | Dest::Worker
                | Dest::ServiceWorker
        );
        // What the page before sent at last says nothing about this one.
        if !content
            || reason.ends_with(AS_LEFT)
            || !is_refused(reason)
            || sites.len() >= MAX_WITHHELD
        {
            continue;
        }
        let Ok(url) = Url::parse(&r.url) else {
            continue;
        };
        let site = pageon_net::site::site(&url);
        if let Some((_, host)) = site.split_once("://")
            && !sites.iter().any(|s| s == host)
        {
            sites.push(host.to_string());
        }
    }
}

/// `algolia.net,example.org+2`; `None` when nothing was withheld.
pub(crate) fn withheld(sites: &[String]) -> Option<String> {
    let more = sites.len().saturating_sub(MAX_NAMED);
    let mut s = sites[..sites.len() - more].join(",");
    if more > 0 {
        s.push_str(&format!("+{more}"));
    }
    (!s.is_empty()).then_some(s)
}

impl<E: Env> Env for Policy<E> {
    fn wraps(&self) -> Option<&dyn Env> {
        Some(&self.inner)
    }

    fn note(&self, note: pageon_env::Note) {
        match note {
            pageon_env::Note::Acted => {
                self.acted.set(true);
                self.documents
                    .borrow_mut()
                    .values_mut()
                    .for_each(|v| *v = true);
            }
            pageon_env::Note::Identity => self.identity.set(true),
            pageon_env::Note::Person(acts) => {
                self.person.set(acts);
                self.identity.set(true);
            }
        }
        self.inner.note(note);
    }

    fn fetch(&self, req: &Request) -> Result<Response, NetError> {
        // Re-running recorded steps (a reset, a replay): answers come from the recording and
        // nothing leaves the machine, so there is nothing to decide or approve.
        if self.inner.recorder().is_some_and(|r| r.replaying()) {
            return self.inner.fetch(req);
        }
        match self.judge(req, true) {
            Some(why) => Err(self.refuse(req, why)),
            None => {
                let r = self.inner.fetch(req);
                if let Ok(resp) = &r {
                    self.record_read(req, resp.status);
                }
                r
            }
        }
    }

    /// Judged as [`Env::fetch`] would be; a refusal is the answer at once.
    fn begin(&self, req: &Request, now_ms: u64) -> Option<pageon_env::Begun> {
        if self.inner.recorder().is_some_and(|r| r.replaying()) {
            return self.inner.begin(req, now_ms);
        }
        if let Some(why) = self.judge(req, true) {
            return Some(pageon_env::Begun::Done(Err(self.refuse(req, why))));
        }
        // Judged once: an environment that cannot begin answers here, as `fetch` would.
        let begun = self
            .inner
            .begin(req, now_ms)
            .unwrap_or_else(|| pageon_env::Begun::Done(self.inner.fetch(req)));
        match &begun {
            pageon_env::Begun::Done(Ok(resp)) => self.record_read(req, resp.status),
            pageon_env::Begun::Done(Err(_)) => {}
            pageon_env::Begun::Ticket(t) => {
                self.begun.borrow_mut().insert(*t, req.clone());
            }
        }
        Some(begun)
    }

    fn arrivals(&self, now_ms: u64, wait_ms: u64) -> pageon_env::Arrivals {
        let a = self.inner.arrivals(now_ms, wait_ms);
        for (t, r) in &a.answers {
            if let (Some(req), Ok(resp)) = (self.begun.borrow_mut().remove(t), r) {
                self.record_read(&req, resp.status);
            }
        }
        a
    }

    /// Each request is judged as on its own; the allowed ones go out together.
    fn fetch_all(&self, reqs: &[Request]) -> Vec<Result<Response, NetError>> {
        if self.inner.recorder().is_some_and(|r| r.replaying()) {
            return self.inner.fetch_all(reqs);
        }
        let mut out: Vec<Option<Result<Response, NetError>>> = reqs
            .iter()
            .map(|r| self.judge(r, true).map(|why| Err(self.refuse(r, why))))
            .collect();
        let allowed: Vec<Request> = reqs
            .iter()
            .zip(&out)
            .filter(|(_, o)| o.is_none())
            .map(|(r, _)| r.clone())
            .collect();
        let mut answers = self.inner.fetch_all(&allowed).into_iter();
        for (req, slot) in reqs.iter().zip(&mut out) {
            if slot.is_none() {
                let r = answers
                    .next()
                    .unwrap_or_else(|| Err(NetError::Network("no answer".into())));
                if let Ok(resp) = &r {
                    self.record_read(req, resp.status);
                }
                *slot = Some(r);
            }
        }
        out.into_iter().flatten().collect()
    }

    /// Opening a connection is judged as its `GET` (a read); every frame as its `SEND` (a
    /// write): origin sets, guard, approver and held writes apply to frames as to requests.
    fn stream(&self, call: &pageon_env::StreamCall) -> Result<pageon_env::StreamReply, NetError> {
        use pageon_env::StreamCall;
        if !self.inner.recorder().is_some_and(|r| r.replaying())
            && let StreamCall::Open { req, .. } | StreamCall::Send { req, .. } = call
            && let Some(why) = self.judge(req, matches!(call, StreamCall::Open { .. }))
        {
            if let Some(recorder) = self.inner.recorder() {
                recorder.refused_stream(call, &why);
            }
            return Err(NetError::Blocked(why));
        }
        let r = self.inner.stream(call);
        if r.is_ok()
            && let StreamCall::Open { req, .. } = call
        {
            self.record_read(req, 200);
        }
        r
    }

    /// Passed on only for a read the policy would let through without asking anyone: inside
    /// the origin sets, past the filters, and to an origin already contacted when a
    /// guard is configured (its first contact is the guard's to judge). Never while replaying.
    fn preconnect(&self, req: &Request) {
        if req.method != "GET"
            || self.inner.recorder().is_some_and(|r| r.replaying())
            || cancellation().is_some()
        {
            return;
        }
        let Ok(u) = Url::parse(&req.url) else { return };
        if !matches!(u.scheme(), "http" | "https") {
            return;
        }
        let sets = self.scope.explicit;
        if sets
            && !self.scope.read_write.iter().any(|p| p.matches(&u))
            && !self.scope.read_only.iter().any(|p| p.matches(&u))
        {
            return;
        }
        if self.filtered(req, &u).is_some() {
            return;
        }
        if self.guard.is_some()
            && !self
                .contacted
                .borrow()
                .contains(&u.origin().ascii_serialization())
        {
            return;
        }
        self.inner.preconnect(req);
    }

    fn now_ms(&self) -> Result<u64, NetError> {
        self.inner.now_ms()
    }

    fn random_u64(&self) -> Result<u64, NetError> {
        self.inner.random_u64()
    }

    fn preview(&self) -> Option<pageon_env::Replay> {
        if self.filters.is_empty()
            && !self.scope.explicit
            && self.guard.is_none()
            && self.approver.is_none()
        {
            self.inner.preview()
        } else {
            None
        }
    }
}

#[cfg(test)]
mod rule_tests {
    use super::*;

    #[test]
    fn a_page_tool_called_over_a_protocol_is_the_agent_acting() {
        for method in [
            "WebMCP.invokeTool",
            "Runtime.evaluate",
            "input.performActions",
        ] {
            assert_eq!(
                protocol_note(method),
                Some(pageon_env::Note::Acted),
                "{method}"
            );
        }
        assert_eq!(protocol_note("WebMCP.enable"), None);
    }

    use pageon_env::{Log, Replay, StreamCall, StreamKind};
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    /// SR-001 to SR-003 of spec 155.
    #[test]
    fn a_filter_only_refuses_what_the_policy_allows() {
        let calls = Rc::new(Cell::new(0));
        let asked = Rc::new(RefCell::new(Vec::new()));
        let count = |calls: &Rc<Cell<i32>>| {
            let calls = calls.clone();
            move || calls.set(calls.get() + 1)
        };
        let (guard, approver) = (count(&calls), count(&calls));
        let mut policy = Policy::new(Replay::new(Log::default()))
            .read_write(["https://shop.example"])
            .unwrap()
            .guard(move |_| {
                guard();
                Verdict::Allow
            })
            .approver(move |_| {
                approver();
                true
            });
        let seen = asked.clone();
        policy.filters = vec![Rc::new(move |r: &crate::FilterRequest<'_>| {
            seen.borrow_mut().push(format!("{} {}", r.kind, r.url));
            assert!(!r.url.path().contains("broken"), "a filter's own error");
            r.url.path().contains("ads").then(|| "an ad".to_owned())
        })];
        let refused = |r: Result<Response, NetError>| match r {
            Err(NetError::Blocked(why)) => why,
            other => panic!("{other:?}"),
        };
        // What the policy refuses never reaches a filter, so none can let it through.
        let outside = policy.fetch(&Request::get("https://tracker.example/"));
        assert!(refused(outside).contains("outside"));
        assert!(asked.borrow().is_empty());

        let mut req = Request::get("https://shop.example/ads.js?token=PRIVATE");
        req.shown_url = Some("https://shop.example/ads.js?token=secret://pay".into());
        req.source.destination = "script".into();
        req.method = "POST".into();
        assert_eq!(refused(policy.fetch(&req)), "filter: an ad");
        assert_eq!(
            asked.borrow_mut().drain(..).collect::<Vec<_>>(),
            ["script https://shop.example/ads.js?token=secret://pay"]
        );
        let broken = policy.fetch(&Request::get("https://shop.example/broken"));
        assert_eq!(refused(broken), "filter: it failed");
        for (url, kind) in [
            ("wss://shop.example/ads", StreamKind::WebSocket),
            ("https://shop.example/ads", StreamKind::EventSource),
        ] {
            let req = Request::get(url);
            let opened = policy.stream(&StreamCall::Open { req, kind });
            assert!(matches!(opened, Err(NetError::Blocked(w)) if w == "filter: an ad"));
        }
        // Refused before anyone is asked.
        assert_eq!(calls.get(), 0);
        assert!(policy.preview().is_none());
    }
}
