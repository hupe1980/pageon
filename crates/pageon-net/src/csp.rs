//! The content security policies of a document (CSP Level 3): what its scripts, requests, forms
//! and `<base>` may do. Where Chromium differs from the specification, Chromium's reading
//! counts. Directives on looks (`style-src`, `font-src`, …) are not enforced.

use std::cell::RefCell;
use std::rc::Rc;

use base64::Engine as _;
use sha2::Digest as _;
use url::Url;

use crate::{Dest, ReferrerPolicy};

/// Most bytes of a policy that are read.
const MAX_POLICY: usize = 64 << 10;
/// Most refusals kept until they are told: a page can cause any number.
const MAX_REFUSED: usize = 100;

/// What a policy decides on; each has its chain of directives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum About {
    Script,
    ScriptAttr,
    Eval,
    Worker,
    Connect,
    Frame,
    Image,
    Form,
    Base,
}

impl About {
    /// The directives that decide, the first present one counts.
    fn chain(self) -> &'static [&'static str] {
        match self {
            Self::Script => &["script-src-elem", "script-src", "default-src"],
            Self::ScriptAttr => &["script-src-attr", "script-src", "default-src"],
            Self::Eval => &["script-src", "default-src"],
            Self::Worker => &["worker-src", "child-src", "script-src", "default-src"],
            Self::Connect => &["connect-src", "default-src"],
            Self::Frame => &["frame-src", "child-src", "default-src"],
            Self::Image => &["img-src", "default-src"],
            Self::Form => &["form-action"],
            Self::Base => &["base-uri"],
        }
    }
}

/// Code found in a document or handed to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Code {
    /// The text of a `<script>`.
    Script,
    /// An `on…` attribute.
    Handler,
    /// A `javascript:` address.
    Address,
}

/// What vouches for a script: its element's attributes and how it came.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pass {
    /// `nonce`.
    pub nonce: Option<String>,
    /// `integrity`.
    pub integrity: Option<String>,
    /// The parser made the element (not a script).
    pub parsed: bool,
    /// Asked for by code that runs already (`import()`), whose own nonce is not known here: a
    /// policy that lets scripts in by nonce lets this in.
    pub trusted: bool,
    /// The referrer policy its element or `fetch()` asks for.
    pub referrer: Option<ReferrerPolicy>,
}

/// Something a policy refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    /// `effectiveDirective`: the specific name, also when a general one decided.
    pub directive: &'static str,
    /// The whole policy.
    pub policy: String,
    /// `blockedURI`: an address, `inline`, `eval` or `wasm-eval`.
    pub blocked: String,
    /// The start of the refused code, when the directive asks for it (`'report-sample'`).
    pub sample: String,
    /// What Chrome writes to the console.
    pub message: String,
}

/// One policy: directives in order, and the address of the document it came with (`'self'`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Policy {
    text: String,
    directives: Vec<(String, Vec<String>)>,
    own: Url,
    meta: bool,
}

#[derive(Debug, Clone, Default)]
struct State {
    list: Vec<Policy>,
    refused: Vec<Violation>,
    /// The document's HTTP status, which a refusal is told with.
    status: u16,
    /// The client asked to bypass policies: none is added.
    off: bool,
    /// The document's referrer policy.
    referrer: ReferrerPolicy,
}

/// The policies of one document: all must allow. Clones share them; [`Policies::copy`] is for
/// a document that inherits them.
#[derive(Debug, Clone, Default)]
pub struct Policies(Rc<RefCell<State>>);

impl Policies {
    /// None for this document, whatever it says (the client asked for that).
    pub fn bypass(&self) {
        self.0.borrow_mut().off = true;
    }

    /// Whether the client asked for none.
    pub fn bypassed(&self) -> bool {
        self.0.borrow().off
    }

    /// What the `sandbox` directives of the response allow, as in an `<iframe sandbox>`: one
    /// value for each policy that has one.
    pub fn sandboxes(&self) -> Vec<String> {
        let st = self.0.borrow();
        let headers = st.list.iter().filter(|p| !p.meta);
        let all = headers.flat_map(|p| &p.directives);
        all.filter(|(n, _)| n == "sandbox")
            .map(|(_, words)| words.join(" "))
            .collect()
    }

    /// The document's HTTP status.
    pub fn status(&self) -> u16 {
        self.0.borrow().status
    }

    /// The document's referrer policy.
    pub fn referrer(&self) -> ReferrerPolicy {
        self.0.borrow().referrer
    }

    /// Another referrer policy, as a `<meta name="referrer">` says.
    pub fn set_referrer(&self, policy: ReferrerPolicy) {
        self.0.borrow_mut().referrer = policy;
    }

    /// Adds the policies of a response's `Content-Security-Policy` and `Referrer-Policy` headers.
    pub fn add_headers(&self, headers: &[(String, String)], own: &Url, status: u16) {
        self.0.borrow_mut().status = status;
        if let Some(p) = ReferrerPolicy::of_headers(headers) {
            self.set_referrer(p);
        }
        for (k, v) in headers {
            if k.eq_ignore_ascii_case("content-security-policy") {
                for one in v.split(',') {
                    self.add(one, own, false);
                }
            }
        }
    }

    /// Adds the policy of a `<meta http-equiv>`; whether it is a new one.
    pub fn add_meta(&self, content: &str, own: &Url) -> bool {
        let before = self.0.borrow().list.len();
        for one in content.split(',') {
            self.add(one, own, true);
        }
        self.0.borrow().list.len() > before
    }

    fn add(&self, text: &str, own: &Url, meta: bool) {
        let text = text.trim();
        if text.is_empty() || text.len() > MAX_POLICY {
            return;
        }
        let mut directives: Vec<(String, Vec<String>)> = Vec::new();
        for d in text.split(';').filter(|d| d.is_ascii()) {
            let mut words = d.split_ascii_whitespace();
            let Some(name) = words.next().map(str::to_ascii_lowercase) else {
                continue;
            };
            if directives.iter().all(|(n, _)| *n != name) {
                directives.push((name, words.map(str::to_string).collect()));
            }
        }
        if directives.is_empty() {
            return;
        }
        let policy = Policy {
            text: text.to_string(),
            directives,
            own: own.clone(),
            meta,
        };
        let mut st = self.0.borrow_mut();
        // The same `<meta>` read again.
        if !st.off && !(meta && st.list.contains(&policy)) {
            st.list.push(policy);
        }
    }

    /// The same policies for a document or worker that inherits them.
    #[must_use]
    pub fn copy(&self) -> Self {
        let st = self.0.borrow();
        Self(Rc::new(RefCell::new(State {
            list: st.list.clone(),
            refused: Vec::new(),
            ..*st
        })))
    }

    /// Whether there is none.
    pub fn is_empty(&self) -> bool {
        self.0.borrow().list.is_empty()
    }

    /// Whether `http:` subresources are fetched over `https:` (`upgrade-insecure-requests`).
    pub fn upgrades(&self) -> bool {
        let st = self.0.borrow();
        let has = |p: &Policy| {
            p.directives
                .iter()
                .any(|(n, _)| n == "upgrade-insecure-requests")
        };
        st.list.iter().any(has)
    }

    /// What was refused since the last call, to be told to the page.
    pub fn take_refused(&self) -> Vec<Violation> {
        std::mem::take(&mut self.0.borrow_mut().refused)
    }

    /// Keeps a refusal until it is told.
    pub fn refuse(&self, v: Violation) {
        let mut st = self.0.borrow_mut();
        if st.refused.len() < MAX_REFUSED {
            st.refused.push(v);
        }
    }

    /// Asks every policy; the violations of those that refuse.
    fn ask(
        &self,
        about: About,
        allows: impl Fn(&Policy, &[String]) -> bool,
        blocked: &str,
        sample: &str,
        say: impl Fn(&str) -> String,
    ) -> Vec<Violation> {
        let st = self.0.borrow();
        let mut out = Vec::new();
        for p in &st.list {
            let Some((name, list)) = p.deciding(about) else {
                continue;
            };
            if allows(p, list) {
                continue;
            }
            let directive = match about {
                About::Eval => "script-src",
                _ => about.chain()[0],
            };
            let mut shown = name.to_string();
            for w in list {
                shown.push(' ');
                shown.push_str(w);
            }
            let mut message = say(&shown);
            if name != directive {
                message.push_str(&format!(
                    " Note that '{directive}' was not explicitly set, so '{name}' is used as a fallback."
                ));
            }
            let sampled = has(list, "'report-sample'");
            out.push(Violation {
                directive,
                policy: p.text.clone(),
                blocked: blocked.to_string(),
                sample: sample.chars().take(if sampled { 40 } else { 0 }).collect(),
                message,
            });
        }
        out
    }

    /// Whether a request to `url` may be sent. `asked` is the address before redirects.
    pub fn request(&self, dest: Dest, url: &Url, asked: &Url, pass: &Pass) -> Vec<Violation> {
        let (about, what) = match dest {
            Dest::Script => (About::Script, "Loading the script"),
            Dest::Worker | Dest::ServiceWorker => (About::Worker, "Creating a worker from"),
            Dest::Fetch | Dest::Xhr | Dest::Beacon | Dest::WebSocket | Dest::EventSource => {
                (About::Connect, "Connecting to")
            }
            Dest::Frame => (About::Frame, "Framing"),
            Dest::Image => (About::Image, "Loading the image"),
            Dest::Document | Dest::Style | Dest::Robots => return Vec::new(),
        };
        let redirected = url != asked;
        let allows = |p: &Policy, list: &[String]| {
            (about == About::Script && pass.opens(list))
                || (!(about == About::Script && has(list, "'strict-dynamic'"))
                    && p.lists(list, url, redirected))
        };
        self.address(about, what, asked, allows)
    }

    /// Whether a form may be sent to `url`. `asked` is the address before redirects.
    pub fn form(&self, url: &Url, asked: &Url) -> Vec<Violation> {
        let allows = |p: &Policy, list: &[String]| p.lists(list, url, url != asked);
        self.address(About::Form, "Sending form data to", asked, allows)
    }

    /// Whether a `<base>` may name `url`.
    pub fn base(&self, url: &Url) -> Vec<Violation> {
        let allows = |p: &Policy, list: &[String]| p.lists(list, url, false);
        self.address(
            About::Base,
            "Setting the document's base URI to",
            url,
            allows,
        )
    }

    fn address(
        &self,
        about: About,
        what: &str,
        url: &Url,
        allows: impl Fn(&Policy, &[String]) -> bool,
    ) -> Vec<Violation> {
        if self.is_empty() {
            return Vec::new();
        }
        let blocked = reported(url);
        self.ask(about, allows, &blocked, "", |d| {
            format!(
                "{what} '{blocked}' violates the following Content Security Policy directive: \"{d}\". The action has been blocked."
            )
        })
    }

    /// Whether code of the document may run. Only a `<script>` has a `pass`.
    pub fn code(&self, kind: Code, text: &str, pass: &Pass) -> Vec<Violation> {
        if self.is_empty() {
            return Vec::new();
        }
        let (about, what) = match kind {
            Code::Script => (About::Script, "inline script"),
            Code::Handler => (About::ScriptAttr, "inline event handler"),
            Code::Address => (About::Script, "a JavaScript URL"),
        };
        let allows = |_: &Policy, list: &[String]| {
            let dynamic = has(list, "'strict-dynamic'");
            let strict = dynamic || list.iter().any(|s| nonce(s).is_some() || hash(s).is_some());
            if has(list, "'unsafe-inline'") && !strict {
                return true;
            }
            let hashes = kind == Code::Script || has(list, "'unsafe-hashes'");
            (kind == Code::Script && (pass.nonced(list) || (dynamic && !pass.parsed)))
                || (hashes && list.iter().any(|s| hash(s).is_some_and(|h| h.is_of(text))))
        };
        self.ask(about, allows, "inline", text, |d| {
            let own = digest("sha256", text.as_bytes()).unwrap_or_default();
            format!(
                "Executing {what} violates the following Content Security Policy directive '{d}'. Either the 'unsafe-inline' keyword, a hash ('sha256-{own}'), or a nonce ('nonce-...') is required to enable inline execution. The action has been blocked."
            )
        })
    }

    /// Whether strings may become code (`eval`, `new Function`, timers).
    pub fn strings(&self, text: &str) -> Vec<Violation> {
        let allows = |_: &Policy, list: &[String]| has(list, "'unsafe-eval'");
        self.ask(About::Eval, allows, "eval", text, |d| {
            format!(
                "Evaluating a string as JavaScript violates the following Content Security Policy directive because 'unsafe-eval' is not an allowed source of script: \"{d}\"."
            )
        })
    }

    /// Whether WebAssembly may be compiled.
    pub fn wasm(&self) -> Vec<Violation> {
        let allows = |_: &Policy, list: &[String]| {
            has(list, "'unsafe-eval'") || has(list, "'wasm-unsafe-eval'")
        };
        self.ask(About::Eval, allows, "wasm-eval", "", |d| {
            format!(
                "Compiling or instantiating WebAssembly module violates the following Content Security policy directive because neither 'wasm-unsafe-eval' nor 'unsafe-eval' is an allowed source of script: \"{d}\"."
            )
        })
    }
}

impl Pass {
    fn nonced(&self, list: &[String]) -> bool {
        let own = self.nonce.as_deref().filter(|n| !n.is_empty());
        let mut nonces = list.iter().filter_map(|s| nonce(s));
        nonces.any(|n| self.trusted || Some(n) == own)
    }

    /// Whether every hash of `integrity` is listed (the body is then held to it).
    pub fn hashed(&self, list: &[String]) -> bool {
        let Some(integrity) = &self.integrity else {
            return false;
        };
        let own: Vec<Hash<'_>> = integrity
            .split_ascii_whitespace()
            .filter_map(bare)
            .collect();
        !own.is_empty()
            && own
                .iter()
                .all(|h| list.iter().any(|s| hash(s).as_ref() == Some(h)))
    }

    /// Whether the script may load from anywhere.
    fn opens(&self, list: &[String]) -> bool {
        self.nonced(list) || self.hashed(list) || (has(list, "'strict-dynamic'") && !self.parsed)
    }

    /// Whether `body` is what `integrity` says; one with no hash known here says nothing.
    pub fn holds(&self, body: &[u8]) -> bool {
        let Some(integrity) = &self.integrity else {
            return true;
        };
        let own: Vec<Hash<'_>> = integrity
            .split_ascii_whitespace()
            .filter_map(bare)
            .collect();
        // The strongest kind counts: sha256 < sha384 < sha512.
        let Some(best) = own.iter().map(|h| h.kind).max() else {
            return true;
        };
        own.iter()
            .filter(|h| h.kind == best)
            .any(|h| digest(h.kind, body).is_some_and(|d| d == h.value))
    }
}

/// Whether the site of a document that came with `headers` from `url` refuses to be shown inside
/// `ancestors` ([`crate::Client::ancestors`]): `frame-ancestors`, or else `X-Frame-Options`,
/// asked for each of them.
pub fn refuses_framing(headers: &[(String, String)], url: &Url, ancestors: &[Option<Url>]) -> bool {
    if ancestors.is_empty() {
        return false;
    }
    let policies = Policies::default();
    policies.add_headers(headers, url, 0);
    let st = policies.0.borrow();
    let mut lists = st
        .list
        .iter()
        .filter_map(|p| {
            let (_, list) = p.directives.iter().find(|(n, _)| n == "frame-ancestors")?;
            Some((p, list))
        })
        .peekable();
    if lists.peek().is_some() {
        // A source without a scheme is of the document's own; an opaque origin is of no source.
        // An ancestor is an origin: a source with a path is never one.
        let origin = |a: &Url| a.join("/").unwrap_or_else(|_| a.clone());
        return !lists.all(|(p, list)| {
            ancestors
                .iter()
                .all(|a| a.as_ref().is_some_and(|a| p.lists(list, &origin(a), false)))
        });
    }
    let mut said: Vec<String> = headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("x-frame-options"))
        .flat_map(|(_, v)| v.split(','))
        .map(|v| v.trim().to_ascii_lowercase())
        .collect();
    said.sort();
    said.dedup();
    let known = |v: &str| matches!(v, "deny" | "sameorigin" | "allowall");
    match said.as_slice() {
        [one] if one == "deny" => true,
        [one] if one == "sameorigin" => !ancestors
            .iter()
            .all(|a| a.as_ref().is_some_and(|a| crate::site::same_origin(a, url))),
        [] | [_] => false,
        // Values that contradict each other forbid it; unknown ones alone say nothing.
        several => several.iter().any(|v| known(v)),
    }
}

impl Policy {
    fn deciding(&self, about: About) -> Option<(&str, &[String])> {
        about.chain().iter().find_map(|n| {
            let found = self.directives.iter().find(|(k, _)| k == n)?;
            Some((found.0.as_str(), found.1.as_slice()))
        })
    }

    /// Whether `url` matches one of the sources.
    fn lists(&self, list: &[String], url: &Url, redirected: bool) -> bool {
        list.iter().any(|s| self.source(s, url, redirected))
    }

    fn source(&self, source: &str, url: &Url, redirected: bool) -> bool {
        let own = &self.own;
        if source == "*" {
            return matches!(url.scheme(), "http" | "https" | "ws" | "wss")
                || url.scheme() == own.scheme();
        }
        if source.eq_ignore_ascii_case("'self'") {
            return is_own(own, url);
        }
        if source.starts_with('\'') {
            return false;
        }
        let (scheme, rest) = match source.split_once("://") {
            Some((s, rest)) => (Some(s), rest),
            // `https:`, `data:`: any address of the scheme.
            None => match source.strip_suffix(':') {
                Some(s)
                    if s.chars()
                        .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c)) =>
                {
                    return scheme_ok(&s.to_ascii_lowercase(), url.scheme());
                }
                _ => (None, source),
            },
        };
        let scheme = scheme.map_or_else(|| own.scheme().to_string(), str::to_ascii_lowercase);
        if !scheme_ok(&scheme, url.scheme()) {
            return false;
        }
        let (address, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, ""),
        };
        let (host, port) = match address.rsplit_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (address, None),
        };
        let host = host.to_ascii_lowercase();
        let theirs = url.host_str().unwrap_or_default();
        let host_ok = match host.strip_prefix('*') {
            Some("") => true,
            Some(end) => end.starts_with('.') && theirs.len() > end.len() && theirs.ends_with(end),
            None => !host.is_empty() && host == theirs,
        };
        host_ok && port_ok(port, &scheme, url) && (redirected || path_ok(path, url.path()))
    }
}

/// `'self'`: the same origin, or its secure form.
fn is_own(own: &Url, url: &Url) -> bool {
    if own.scheme() == "file" || url.scheme() == "file" {
        return own.scheme() == url.scheme();
    }
    if url.scheme() == "blob" || own.host_str().is_none() || own.host_str() != url.host_str() {
        return false;
    }
    let default = |u: &Url| u.port().is_none();
    let same_port = own.port_or_known_default() == url.port_or_known_default()
        || (default(own) && default(url));
    let secure = matches!(url.scheme(), "https" | "wss");
    same_port
        && (own.scheme() == url.scheme()
            || secure
            || (own.scheme(), url.scheme()) == ("http", "ws"))
}

fn scheme_ok(listed: &str, theirs: &str) -> bool {
    listed == theirs || matches!((listed, theirs), ("http", "https") | ("ws", "wss"))
}

fn port_ok(listed: Option<&str>, scheme: &str, url: &Url) -> bool {
    match listed {
        Some("*") => true,
        None => url.port().is_none(),
        Some(p) => {
            let theirs = url.port_or_known_default();
            let listed = p.parse::<u16>().ok();
            listed.is_some()
                && (listed == theirs
                    || (listed == Some(80) && theirs == Some(443) && scheme != url.scheme()))
        }
    }
}

fn path_ok(listed: &str, theirs: &str) -> bool {
    if listed.is_empty() {
        return true;
    }
    let plain = |s: &str| {
        percent_encoding::percent_decode_str(s)
            .decode_utf8_lossy()
            .into_owned()
    };
    let (listed, theirs) = (plain(listed), plain(theirs));
    if listed.ends_with('/') {
        theirs.starts_with(&listed)
    } else {
        theirs == listed
    }
}

fn has(list: &[String], keyword: &str) -> bool {
    list.iter().any(|s| s.eq_ignore_ascii_case(keyword))
}

/// The value of `'nonce-…'`.
fn nonce(source: &str) -> Option<&str> {
    let inner = source.strip_prefix('\'')?.strip_suffix('\'')?;
    let (key, value) = (inner.get(..6)?, inner.get(6..)?);
    (key.eq_ignore_ascii_case("nonce-") && !value.is_empty()).then_some(value)
}

/// A hash, its value in the usual base64 alphabet.
#[derive(Debug, PartialEq, Eq)]
struct Hash<'a> {
    kind: &'static str,
    value: std::borrow::Cow<'a, str>,
}

impl Hash<'_> {
    fn is_of(&self, text: &str) -> bool {
        digest(self.kind, text.as_bytes()).is_some_and(|d| d == self.value)
    }
}

fn hash(source: &str) -> Option<Hash<'_>> {
    bare(source.strip_prefix('\'')?.strip_suffix('\'')?)
}

/// `sha256-…`, as in `integrity`.
fn bare(s: &str) -> Option<Hash<'_>> {
    let kind = ["sha256", "sha384", "sha512"]
        .into_iter()
        .find(|k| s.get(..6).is_some_and(|x| x.eq_ignore_ascii_case(k)))?;
    let value = s.get(6..)?.strip_prefix('-')?;
    // Options after `?` in `integrity`.
    let value = value.split('?').next().filter(|v| !v.is_empty())?;
    Some(Hash {
        kind,
        value: if value.contains(['-', '_']) {
            value.replace('-', "+").replace('_', "/").into()
        } else {
            value.into()
        },
    })
}

fn digest(kind: &str, bytes: &[u8]) -> Option<String> {
    let raw = match kind {
        "sha256" => sha2::Sha256::digest(bytes).to_vec(),
        "sha384" => sha2::Sha384::digest(bytes).to_vec(),
        "sha512" => sha2::Sha512::digest(bytes).to_vec(),
        _ => return None,
    };
    Some(base64::engine::general_purpose::STANDARD.encode(raw))
}

/// An address as a violation tells it: without fragment and credentials; of others than web
/// addresses only the scheme.
fn reported(url: &Url) -> String {
    if !matches!(url.scheme(), "http" | "https" | "ws" | "wss") {
        return url.scheme().to_string();
    }
    let mut u = url.clone();
    u.set_fragment(None);
    let _ = u.set_username("");
    let _ = u.set_password(None);
    u.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWN: &str = "https://shop.test/page";

    fn url(s: &str) -> Url {
        Url::parse(s).unwrap_or_else(|e| panic!("{s}: {e}"))
    }

    fn policies(text: &str) -> Policies {
        let p = Policies::default();
        p.add_headers(
            &[("content-security-policy".into(), text.into())],
            &url(OWN),
            200,
        );
        p
    }

    fn sent(policy: &str, dest: Dest, to: &str) -> bool {
        let u = url(to);
        policies(policy)
            .request(dest, &u, &u, &Pass::default())
            .is_empty()
    }

    #[test]
    fn sources_match_as_in_chrome() {
        for (sources, to, allowed) in [
            ("'self'", "https://shop.test/x", true),
            ("'self'", "wss://shop.test/x", true),
            ("'self'", "http://shop.test/x", false),
            ("'self'", "https://shop.test:8443/x", false),
            ("'self'", "https://cdn.shop.test/x", false),
            ("'SELF'", "https://shop.test/x", true),
            ("'none'", "https://shop.test/x", false),
            ("", "https://shop.test/x", false),
            ("*", "https://other.test/x", true),
            ("*", "wss://other.test/x", true),
            ("*", "data:text/plain,x", false),
            ("data:", "data:text/plain,x", true),
            ("https:", "https://other.test/x", true),
            ("https:", "http://other.test/x", false),
            ("http:", "https://other.test/x", true),
            ("wss:", "wss://other.test/x", true),
            ("https:", "wss://other.test/x", false),
            ("other.test", "https://other.test/x", true),
            ("OTHER.test", "https://other.test/x", true),
            ("other.test", "http://other.test/x", false),
            ("http://other.test", "https://other.test/x", true),
            ("https://other.test", "https://sub.other.test/", false),
            ("*.other.test", "https://a.b.other.test/", true),
            ("*.other.test", "https://other.test/", false),
            ("https://*", "https://any.test/", true),
            ("https://*:*", "https://any.test:99/", true),
            ("other.test:*", "https://other.test:99/", true),
            ("other.test:99", "https://other.test:99/", true),
            ("other.test:99", "https://other.test/", false),
            ("other.test:443", "https://other.test/", true),
            ("http://other.test:80", "https://other.test/", true),
            ("other.test", "https://other.test:99/", false),
            ("other.test/js/", "https://other.test/js/a.js", true),
            ("other.test/js/", "https://other.test/j", false),
            ("other.test/js", "https://other.test/js/a.js", false),
            ("other.test/a%20b", "https://other.test/a%20b?q", true),
            ("other.test/", "https://other.test/deep/er", true),
            ("localhost:3000", "https://localhost:3000/", true),
            ("'nonce-abc'", "https://shop.test/x", false),
        ] {
            let policy = format!("connect-src {sources}");
            assert_eq!(sent(&policy, Dest::Fetch, to), allowed, "{sources} {to}");
        }
    }

    #[test]
    fn a_redirect_is_held_to_host_and_not_to_path() {
        let p = policies("script-src cdn.test/js/ other.test");
        let ask = |to: &str| {
            p.request(
                Dest::Script,
                &url(to),
                &url("https://cdn.test/js/a"),
                &Pass::default(),
            )
        };
        assert!(ask("https://cdn.test/elsewhere").is_empty());
        assert!(ask("https://other.test/x").is_empty());
        let v = ask("https://evil.test/js/");
        assert_eq!(
            v[0].blocked, "https://cdn.test/js/a",
            "the first address is told"
        );
    }

    #[test]
    fn the_first_directive_of_a_chain_decides() {
        for (policy, dest, to, allowed) in [
            ("default-src 'none'", Dest::Fetch, OWN, false),
            (
                "default-src 'none'; connect-src 'self'",
                Dest::Fetch,
                OWN,
                true,
            ),
            (
                "default-src 'self'; connect-src 'none'",
                Dest::Xhr,
                OWN,
                false,
            ),
            ("script-src 'none'", Dest::Worker, OWN, false),
            (
                "script-src 'none'; child-src 'self'",
                Dest::Worker,
                OWN,
                true,
            ),
            ("child-src 'none'", Dest::Frame, OWN, false),
            ("child-src 'none'; frame-src 'self'", Dest::Frame, OWN, true),
            (
                "script-src 'none'; script-src-elem 'self'",
                Dest::Script,
                OWN,
                true,
            ),
            (
                "script-src 'self'; script-src 'none'",
                Dest::Script,
                OWN,
                true,
            ),
            ("default-src 'none'", Dest::Style, OWN, true),
            ("img-src 'none'", Dest::Fetch, OWN, true),
            // Two policies: both must allow.
            (
                "connect-src 'self', connect-src 'none'",
                Dest::Fetch,
                OWN,
                false,
            ),
        ] {
            assert_eq!(sent(policy, dest, to), allowed, "{policy} {dest:?}");
        }
        // Forms and the base have no fallback.
        let p = policies("default-src 'none'");
        assert!(p.form(&url(OWN), &url(OWN)).is_empty() && p.base(&url(OWN)).is_empty());
        let p = policies("form-action 'self'; base-uri 'none'");
        assert!(p.form(&url(OWN), &url(OWN)).is_empty() && !p.base(&url(OWN)).is_empty());
        assert!(
            !p.form(&url("https://evil.test/"), &url("https://evil.test/"))
                .is_empty()
        );
    }

    fn pass(nonce: &str, integrity: &str, parsed: bool) -> Pass {
        let some = |s: &str| (!s.is_empty()).then(|| s.to_string());
        Pass {
            nonce: some(nonce),
            integrity: some(integrity),
            parsed,
            trusted: false,
            referrer: None,
        }
    }

    #[test]
    fn scripts_from_an_address() {
        let hash = format!("sha256-{}", digest("sha256", b"x").unwrap_or_default());
        let listed = format!("script-src '{hash}'");
        let both = format!("{hash} sha384-AAAA");
        for (policy, pass, allowed) in [
            ("script-src 'nonce-n1'", pass("n1", "", true), true),
            ("script-src 'nonce-n1'", pass("N1", "", true), false),
            ("script-src 'nonce-n1'", pass("", "", false), false),
            (
                "script-src 'strict-dynamic' 'nonce-n1' https:",
                pass("", "", true),
                false,
            ),
            (
                "script-src 'strict-dynamic' 'nonce-n1' 'self'",
                pass("", "", false),
                true,
            ),
            ("script-src 'nonce-n1' https:", pass("", "", true), true),
            (listed.as_str(), pass("", &hash, true), true),
            (listed.as_str(), pass("", &both, true), false),
            (listed.as_str(), pass("", "", true), false),
        ] {
            let u = url("https://cdn.test/a.js");
            let refused = policies(policy).request(Dest::Script, &u, &u, &pass);
            assert_eq!(refused.is_empty(), allowed, "{policy} {pass:?}");
        }
        assert!(pass("", &hash, true).holds(b"x") && !pass("", &hash, true).holds(b"y"));
        assert!(!pass("", &format!("{hash} sha512-AAAA"), true).holds(b"x"));
        assert!(pass("", "md5-xyz", true).holds(b"y") && pass("", "", true).holds(b"y"));
    }

    #[test]
    fn code_in_the_document() {
        let hash = digest("sha256", b"go()").unwrap_or_default();
        let web = hash.replace('+', "-").replace('/', "_");
        let hashed = format!("script-src 'sha256-{hash}'");
        let web = format!("script-src 'SHA256-{web}'");
        let unsafe_hashed = format!("{hashed} 'unsafe-hashes'");
        let mixed = format!("{hashed} 'unsafe-inline'");
        use Code::{Address, Handler, Script};
        for (policy, kind, pass, allowed) in [
            ("script-src 'self'", Script, pass("", "", true), false),
            (
                "script-src 'unsafe-inline'",
                Script,
                pass("", "", true),
                true,
            ),
            (
                "script-src 'unsafe-inline'",
                Handler,
                pass("", "", true),
                true,
            ),
            (
                "script-src 'unsafe-inline'",
                Address,
                pass("", "", true),
                true,
            ),
            (
                "script-src 'unsafe-inline' 'nonce-n'",
                Script,
                pass("", "", true),
                false,
            ),
            (
                "script-src 'unsafe-inline' 'nonce-n'",
                Script,
                pass("n", "", true),
                true,
            ),
            ("script-src 'nonce-n'", Handler, pass("n", "", true), false),
            (
                "script-src 'unsafe-inline' 'strict-dynamic'",
                Handler,
                pass("", "", true),
                false,
            ),
            (
                "script-src 'strict-dynamic'",
                Script,
                pass("", "", true),
                false,
            ),
            (
                "script-src 'strict-dynamic'",
                Script,
                pass("", "", false),
                true,
            ),
            (hashed.as_str(), Script, pass("", "", true), true),
            (web.as_str(), Script, pass("", "", true), true),
            (mixed.as_str(), Script, pass("", "", true), true),
            (hashed.as_str(), Handler, pass("", "", true), false),
            (unsafe_hashed.as_str(), Handler, pass("", "", true), true),
            (unsafe_hashed.as_str(), Address, pass("", "", true), true),
            (
                "script-src 'none'; script-src-attr 'unsafe-inline'",
                Handler,
                pass("", "", true),
                true,
            ),
            ("connect-src 'none'", Script, pass("", "", true), true),
        ] {
            let refused = policies(policy).code(kind, "go()", &pass);
            assert_eq!(refused.is_empty(), allowed, "{policy} {kind:?} {pass:?}");
        }
        assert!(!policies("script-src 'self'").strings("1").is_empty());
        assert!(policies("script-src 'unsafe-eval'").strings("1").is_empty());
        assert!(
            !policies("default-src 'wasm-unsafe-eval'")
                .strings("1")
                .is_empty()
        );
        assert!(policies("default-src 'wasm-unsafe-eval'").wasm().is_empty());
    }

    #[test]
    fn a_refusal_says_what_chrome_says() {
        let p = policies("default-src 'self' 'report-sample'");
        let v = &p.code(Code::Script, &"x".repeat(60), &Pass::default())[0];
        assert_eq!(v.directive, "script-src-elem");
        assert_eq!((v.blocked.as_str(), v.sample.len()), ("inline", 40));
        assert!(
            v.message.starts_with("Executing inline script violates the following Content Security Policy directive 'default-src 'self' 'report-sample''.")
                && v.message.ends_with("Note that 'script-src-elem' was not explicitly set, so 'default-src' is used as a fallback."),
            "{}",
            v.message
        );
        let u = url("https://me:pw@evil.test/a#b");
        let v = &p.request(Dest::Fetch, &u, &u, &Pass::default())[0];
        assert_eq!(v.blocked, "https://evil.test/a");
    }

    #[test]
    fn odd_policies() {
        for odd in ["", ";;", " , ", "\u{e4}"] {
            assert!(policies(odd).is_empty(), "{odd:?}");
        }
        assert!(policies(&format!("script-src {}", "x ".repeat(40_000))).is_empty());
        // Only the words that are not ASCII are left out.
        assert!(!sent("connect-src 'none'; \u{e4} x", Dest::Fetch, OWN));
        let p = Policies::default();
        assert!(p.add_meta("connect-src 'none'", &url(OWN)));
        assert!(!p.add_meta("connect-src 'none'", &url(OWN)), "read again");
        // A copy goes its own way.
        let copy = p.copy();
        copy.add_meta("script-src 'none'", &url(OWN));
        assert_eq!(p.0.borrow().list.len(), 1);
        assert!(policies("upgrade-insecure-requests").upgrades());
    }
}
