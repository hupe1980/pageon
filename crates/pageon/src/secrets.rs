//! The secrets vault: `secret://name` handles, resolved in the broker and only for the
//! origins a secret is bound to. Values never appear in views, outcomes, logs or recordings.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt;
use std::rc::Rc;

use hmac::{Hmac, KeyInit, Mac};
use pageon_env::{Env, NetError, Request, Response};

use crate::hooks::Plugins;

#[derive(Clone)]
enum Kind {
    Value(String),
    Totp(Otp),
}

/// How one-time codes are made (RFC 6238).
#[derive(Clone)]
struct Otp {
    key: Vec<u8>,
    digits: u32,
    period: u64,
    hash: Hash,
}

#[derive(Clone, Copy)]
enum Hash {
    Sha1,
    Sha256,
    Sha512,
}

impl Otp {
    /// A base32 seed, or the `otpauth:` address of an authenticator's picture.
    fn parse(text: &str) -> Result<Self, String> {
        let mut otp = Self {
            key: Vec::new(),
            digits: 6,
            period: 30,
            hash: Hash::Sha1,
        };
        let text = text.trim();
        if !text
            .get(..8)
            .is_some_and(|s| s.eq_ignore_ascii_case("otpauth:"))
        {
            otp.key = base32(text)?;
            return Ok(otp);
        }
        let url = url::Url::parse(text).map_err(|_| "not an otpauth: address")?;
        if url.host_str() != Some("totp") {
            return Err("only otpauth://totp/ gives codes by time".into());
        }
        for (name, value) in url.query_pairs() {
            match &*name {
                "secret" => otp.key = base32(&value)?,
                "digits" => {
                    otp.digits = value
                        .parse()
                        .ok()
                        .filter(|d| (6..=8).contains(d))
                        .ok_or("an otpauth: address with other than 6 to 8 digits")?;
                }
                "period" => {
                    otp.period = value
                        .parse()
                        .ok()
                        .filter(|p| (1..=3600).contains(p))
                        .ok_or("an otpauth: address with an unknown period")?;
                }
                "algorithm" => {
                    otp.hash = match value.to_ascii_uppercase().as_str() {
                        "SHA1" => Hash::Sha1,
                        "SHA256" => Hash::Sha256,
                        "SHA512" => Hash::Sha512,
                        _ => return Err("an otpauth: address with an unknown algorithm".into()),
                    };
                }
                _ => {}
            }
        }
        if otp.key.is_empty() {
            return Err("an otpauth: address without a secret".into());
        }
        Ok(otp)
    }

    fn code(&self, unix_seconds: u64) -> String {
        let counter = (unix_seconds / self.period).to_be_bytes();
        let mac = match self.hash {
            Hash::Sha1 => mac::<Hmac<sha1::Sha1>>(&self.key, &counter),
            Hash::Sha256 => mac::<Hmac<sha2::Sha256>>(&self.key, &counter),
            Hash::Sha512 => mac::<Hmac<sha2::Sha512>>(&self.key, &counter),
        };
        truncated(&mac, self.digits)
    }
}

fn mac<M: Mac + KeyInit>(key: &[u8], text: &[u8]) -> Vec<u8> {
    let Ok(mut mac) = <M as KeyInit>::new_from_slice(key) else {
        return Vec::new();
    };
    mac.update(text);
    mac.finalize().into_bytes().to_vec()
}

/// A secret: a value (or a TOTP seed) and the origins it may be typed into.
#[derive(Clone)]
pub struct Secret {
    kind: Kind,
    origins: Vec<String>,
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Secret")
            .field("totp", &matches!(self.kind, Kind::Totp(_)))
            .field("origins", &self.origins)
            .finish_non_exhaustive()
    }
}

impl Secret {
    /// A static value.
    pub fn value(value: impl Into<String>) -> Self {
        Self {
            kind: Kind::Value(value.into()),
            origins: Vec::new(),
        }
    }

    /// Where it may be typed.
    pub(crate) fn bound_to(&self) -> &[String] {
        &self.origins
    }

    /// One-time codes from a base32 seed or an `otpauth://totp/` address (as authenticator apps
    /// show them).
    pub fn totp(seed: &str) -> Result<Self, String> {
        Ok(Self {
            kind: Kind::Totp(Otp::parse(seed)?),
            origins: Vec::new(),
        })
    }

    /// The origins it may be used on (`https://shop.test`, `https://*.shop.test`).
    pub fn origins<S: Into<String>>(mut self, origins: impl IntoIterator<Item = S>) -> Self {
        self.origins.extend(origins.into_iter().map(Into::into));
        self
    }
}

/// Decodes RFC 4648 base32 (case-insensitive; spaces and padding ignored).
fn base32(s: &str) -> Result<Vec<u8>, String> {
    let mut bits = 0u64;
    let mut n = 0;
    let mut out = Vec::new();
    for c in s.chars().filter(|c| !c.is_whitespace() && *c != '=') {
        let v = match c.to_ascii_uppercase() {
            c @ 'A'..='Z' => c as u64 - 'A' as u64,
            c @ '2'..='7' => c as u64 - '2' as u64 + 26,
            other => return Err(format!("{other:?} is not base32")),
        };
        bits = (bits << 5) | v;
        n += 5;
        if n >= 8 {
            n -= 8;
            out.push((bits >> n) as u8);
            bits &= (1 << n) - 1;
        }
    }
    Ok(out)
}

/// The code in an HMAC (RFC 4226, 5.3).
fn truncated(h: &[u8], digits: u32) -> String {
    if h.is_empty() {
        return String::new();
    }
    let off = (h[h.len() - 1] & 0x0f) as usize;
    let bin = (u32::from(h[off] & 0x7f) << 24)
        | (u32::from(h[off + 1]) << 16)
        | (u32::from(h[off + 2]) << 8)
        | u32::from(h[off + 3]);
    format!(
        "{:0width$}",
        bin % 10u32.pow(digits),
        width = digits as usize
    )
}

/// An `Env` with a secrets vault.
///
/// ```
/// use pageon::{Replay, Secret, Secrets};
/// use pageon_env::{Env, Log};
///
/// let vault = Secrets::new(Replay::new(Log::default()))
///     .with("shop", Secret::value("hunter2").origins(["https://shop.test"]));
/// assert_eq!(vault.secret("shop", "https://shop.test").ok().as_deref(), Some("hunter2"));
/// assert!(vault.secret("shop", "https://evil.test").is_err());
/// ```
pub struct Secrets<E: Env> {
    inner: E,
    secrets: BTreeMap<String, Secret>,
    /// Every value handed out, by secret name (TOTP codes change; each one is kept).
    resolved: RefCell<Vec<(String, String)>>,
    plugins: Rc<Plugins>,
    /// Where each value of a plugin may go, by secret name: the origins it was typed on.
    lent: RefCell<BTreeMap<String, Vec<String>>>,
}

impl<E: Env> fmt::Debug for Secrets<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Secrets")
            .field("names", &self.secrets.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl<E: Env> Secrets<E> {
    /// An empty vault around `inner`.
    pub fn new(inner: E) -> Self {
        Self {
            inner,
            secrets: BTreeMap::new(),
            resolved: RefCell::new(Vec::new()),
            plugins: Rc::default(),
            lent: RefCell::default(),
        }
    }

    /// Adds a secret under `name` (`secret://name`).
    pub fn with(mut self, name: &str, secret: Secret) -> Self {
        self.secrets.insert(name.to_string(), secret);
        self
    }

    /// `secret://PLUGIN/NAME` is asked of these plugins.
    pub(crate) fn with_plugins(mut self, plugins: Rc<Plugins>) -> Self {
        self.plugins = plugins;
        self
    }

    /// The value that a plugin gives, or `None` when `name` is of no plugin. An `otpauth:`
    /// address stands for its code of now.
    fn lend(&self, name: &str, origin: &str) -> Option<Result<String, NetError>> {
        let refused = |why: String| NetError::NoSecret(format!("secret://{name}: {why}"));
        let value = self.plugins.secret(name, origin)?.map_err(refused);
        let value = value.and_then(|v| {
            if !v.starts_with("otpauth:") {
                return Ok(v);
            }
            let otp = Otp::parse(&v).map_err(refused)?;
            Ok(otp.code(self.inner.now_ms()? / 1000))
        });
        Some(value.inspect(|_| {
            let mut lent = self.lent.borrow_mut();
            let origins = lent.entry(name.to_owned()).or_default();
            if !origins.iter().any(|o| o == origin) {
                origins.push(origin.to_owned());
            }
        }))
    }

    /// Every value handed out so far (static values and TOTP codes), to redact recordings with.
    pub fn values(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .secrets
            .values()
            .filter_map(|s| match &s.kind {
                Kind::Value(v) => Some(v.clone()),
                Kind::Totp(_) => None,
            })
            .collect();
        v.extend(self.resolved.borrow().iter().map(|(_, v)| v.clone()));
        v.sort();
        v.dedup();
        v
    }

    /// The environment inside.
    pub fn inner(&self) -> &E {
        &self.inner
    }
}

impl<E: Env> Secrets<E> {
    /// `url` with every value handed out replaced by its handle, raw and URL-encoded.
    fn shown(&self, url: &str) -> String {
        let mut out = url.to_string();
        let resolved = self.resolved.borrow();
        let mut values: Vec<_> = resolved.iter().collect();
        // The longest first: a secret that starts another must not leave its rest behind.
        values.sort_by_key(|(_, v)| std::cmp::Reverse(v.len()));
        for (name, v) in values {
            hide(&mut out, v, &format!("secret://{name}"));
        }
        out
    }

    /// A decoded name or value of a body with handles in place of secrets; the whole of it when
    /// it carries one in another form.
    fn hidden(&self, text: &str) -> String {
        let mut out = self.shown(text);
        let mut forms = vec![out.clone(), json_unescape(&out)];
        for _ in 0..2 {
            let last = forms.last().map_or("", String::as_str);
            let next = percent_encoding::percent_decode_str(last).decode_utf8_lossy();
            forms.push(next.into_owned());
        }
        for (name, v) in self.resolved.borrow().iter() {
            if carries(&forms, v) {
                out = format!("secret://{name} in another form");
                break;
            }
        }
        out
    }

    fn holds_secret(&self, text: &str) -> bool {
        let texts = [text.to_string()];
        self.resolved
            .borrow()
            .iter()
            .any(|(_, v)| carries(&texts, v))
    }

    /// The secrets whose value `req` carries, with the origins each is bound to.
    fn carried(&self, req: &Request) -> Vec<(String, Vec<String>)> {
        let resolved = self.resolved.borrow();
        let mut out: Vec<(String, Vec<String>)> = Vec::new();
        if resolved.is_empty() {
            return out;
        }
        let texts = haystacks(req);
        let lent = self.lent.borrow();
        let own = self.secrets.iter().map(|(n, s)| (n, &s.origins));
        for (name, origins) in own.chain(lent.iter()) {
            let carries = resolved
                .iter()
                .filter(|(n, _)| n == name)
                .any(|(_, v)| carries(&texts, v));
            if carries {
                out.push((name.clone(), origins.clone()));
            }
        }
        out
    }
}

/// Bodies above this are checked raw only (no decoded forms).
const DECODE_LIMIT: usize = 1 << 20;

/// The request's text in the forms a page could send a value in: raw URL, body and headers,
/// and the URL and body percent-decoded (with and without `+` as space) and JSON-unescaped.
/// Replaces `value` in `text` by `handle`: as it is, and as forms, `encodeURIComponent` and
/// the URL parser write it.
pub(crate) fn hide(text: &mut String, value: &str, handle: &str) {
    if value.is_empty() {
        return;
    }
    let form: String = url::form_urlencoded::byte_serialize(value.as_bytes()).collect();
    let spaced = form.replace('+', "%20");
    // What `encodeURIComponent` leaves as it is, beyond a form's `*-._`.
    let component = ["!", "'", "(", ")", "~"]
        .iter()
        .fold(spaced.clone(), |s, c| {
            s.replace(&format!("%{:02X}", c.as_bytes()[0]), c)
        });
    for form in [value, &form, &spaced, &component] {
        if text.contains(form) {
            *text = text.replace(form, handle);
        }
    }
}

fn haystacks(req: &Request) -> Vec<String> {
    let body = String::from_utf8_lossy(&req.body).into_owned();
    let mut out = vec![
        req.url.clone(),
        req.headers
            .iter()
            .map(|(k, v)| format!("{k}: {v}\n"))
            .collect(),
    ];
    let decode_body = req.body.len() <= DECODE_LIMIT;
    for t in [Some(req.url.as_str()), decode_body.then_some(body.as_str())]
        .into_iter()
        .flatten()
    {
        out.push(json_unescape(t));
        // Percent-decoded up to three times: a value encoded by the page, then form-encoded.
        for plus in [false, true] {
            let mut d = t.to_string();
            for _ in 0..3 {
                let spaced = if plus { d.replace('+', " ") } else { d.clone() };
                let next = percent_encoding::percent_decode_str(&spaced)
                    .decode_utf8_lossy()
                    .into_owned();
                if next == d {
                    break;
                }
                out.push(next.clone());
                d = next;
            }
        }
    }
    out.push(body);
    out
}

/// Whether one of `texts` holds `value`, raw or base64-encoded (at any byte alignment).
fn carries(texts: &[String], value: &str) -> bool {
    if value.is_empty() {
        return false;
    }
    if texts.iter().any(|t| t.contains(value)) {
        return true;
    }
    // `btoa` encodes Latin-1 bytes, `TextEncoder` UTF-8: both forms are searched.
    let latin1: Option<Vec<u8>> = value
        .chars()
        .map(|c| u8::try_from(u32::from(c)).ok())
        .collect();
    let mut cores = base64_cores(value.as_bytes());
    if let Some(l) = latin1.filter(|l| l.as_slice() != value.as_bytes()) {
        cores.extend(base64_cores(&l));
    }
    cores
        .iter()
        .any(|core| texts.iter().any(|t| t.contains(core.as_str())))
}

/// The base64 text that encodes `v` whatever bytes precede it: for each of the three
/// alignments, the characters that depend on `v`'s bytes only (standard and URL-safe).
fn base64_cores(v: &[u8]) -> Vec<String> {
    use base64::Engine as _;
    let mut out = Vec::new();
    for k in 0..3 {
        let mut bytes = vec![0u8; k];
        bytes.extend_from_slice(v);
        let s = base64::engine::general_purpose::STANDARD_NO_PAD.encode(&bytes);
        let start = (8 * k).div_ceil(6);
        let end = (8 * bytes.len()) / 6;
        if end > start + 3 {
            let core = s[start..end].to_string();
            out.push(core.replace('+', "-").replace('/', "_"));
            out.push(core);
        }
    }
    out
}

fn json_unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('b') => out.push('\u{8}'),
            Some('f') => out.push('\u{c}'),
            Some('u') => {
                let hex: String = chars.by_ref().take(4).collect();
                let unit = |s: &str| u16::from_str_radix(s, 16).ok();
                let mut units: Vec<u16> = unit(&hex).into_iter().collect();
                // Above U+FFFF a character is two escapes, a surrogate pair.
                if matches!(units[..], [0xD800..=0xDBFF])
                    && let Some(low) = chars.as_str().strip_prefix("\\u").and_then(|t| t.get(..4))
                    && let Some(low @ 0xDC00..=0xDFFF) = unit(low)
                {
                    units.push(low);
                    chars = chars.as_str()[6..].chars();
                }
                match char::decode_utf16(units).next() {
                    Some(Ok(ch)) => out.push(ch),
                    _ => out.push_str(&hex),
                }
            }
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

impl<E: Env> Secrets<E> {
    /// Refuses `req` when it carries a secret to an origin the secret is not bound to; the
    /// request labelled with the secrets it carries (and their handles in its shown URL), or
    /// `None` when it carries none.
    fn checked(&self, req: &Request) -> Result<Option<Request>, NetError> {
        let carried = self.carried(req);
        if carried.is_empty() {
            return Ok(None);
        }
        // A secret leaves only for the origins it is bound to: checked here, where
        // every value handed out is known, independent of the page and of the model.
        let origin = url::Url::parse(&req.url)
            .map(|u| u.origin().ascii_serialization())
            .unwrap_or_else(|_| req.url.clone());
        for (name, bound) in &carried {
            if !crate::policy::origin_allowed(bound, &req.url) {
                return Err(NetError::Blocked(format!(
                    "secret://{name} would leave for {origin} (it is bound to {})",
                    if bound.is_empty() {
                        "no origin".to_string()
                    } else {
                        bound.join(", ")
                    }
                )));
            }
        }
        let mut labelled = req.clone();
        labelled
            .labels
            .extend(carried.iter().map(|(n, _)| format!("secret:{n}")));
        labelled.shown_url = Some(self.shown(&req.url));
        labelled.shown_body = Some(crate::sends::read(req, &|t| self.hidden(t)));
        Ok(Some(labelled))
    }
}

impl<E: Env> Env for Secrets<E> {
    fn wraps(&self) -> Option<&dyn Env> {
        Some(&self.inner)
    }

    fn fetch(&self, req: &Request) -> Result<Response, NetError> {
        match self.checked(req)? {
            Some(labelled) => self.inner.fetch(&labelled),
            None => self.inner.fetch(req),
        }
    }

    fn fetch_all(&self, reqs: &[Request]) -> Vec<Result<Response, NetError>> {
        let checked: Vec<_> = reqs.iter().map(|r| self.checked(r)).collect();
        if checked.iter().any(Result::is_err) {
            return reqs.iter().map(|r| self.fetch(r)).collect();
        }
        let labelled: Vec<Request> = checked
            .into_iter()
            .zip(reqs)
            .map(|(c, r)| c.ok().flatten().unwrap_or_else(|| r.clone()))
            .collect();
        self.inner.fetch_all(&labelled)
    }

    /// Checked and labelled as [`Env::fetch`] would be.
    fn begin(&self, req: &Request, now_ms: u64) -> Option<pageon_env::Begun> {
        match self.checked(req) {
            Err(e) => Some(pageon_env::Begun::Done(Err(e))),
            Ok(Some(labelled)) => self.inner.begin(&labelled, now_ms),
            Ok(None) => self.inner.begin(req, now_ms),
        }
    }

    fn arrivals(&self, now_ms: u64, wait_ms: u64) -> pageon_env::Arrivals {
        self.inner.arrivals(now_ms, wait_ms)
    }

    fn preconnect(&self, req: &Request) {
        if let Ok(checked) = self.checked(req) {
            self.inner.preconnect(checked.as_ref().unwrap_or(req));
        }
    }

    /// A connection's URL and every frame are checked like a request's URL and body.
    fn stream(&self, call: &pageon_env::StreamCall) -> Result<pageon_env::StreamReply, NetError> {
        use pageon_env::StreamCall;
        let labelled = match call {
            StreamCall::Open { req, kind } => self.checked(req)?.map(|req| StreamCall::Open {
                req,
                kind: kind.clone(),
            }),
            StreamCall::Send { id, req, text } => self.checked(req)?.map(|req| StreamCall::Send {
                id: *id,
                req,
                text: *text,
            }),
            // Up to 123 bytes for the server: a secret among them stays here.
            StreamCall::Close { id, code, reason } if self.holds_secret(reason) => {
                Some(StreamCall::Close {
                    id: *id,
                    code: *code,
                    reason: String::new(),
                })
            }
            _ => None,
        };
        self.inner.stream(labelled.as_ref().unwrap_or(call))
    }

    fn now_ms(&self) -> Result<u64, NetError> {
        self.inner.now_ms()
    }

    fn random_u64(&self) -> Result<u64, NetError> {
        self.inner.random_u64()
    }

    fn secret(&self, name: &str, origin: &str) -> Result<String, NetError> {
        let Some(s) = self.secrets.get(name) else {
            if let Some(value) = self.lend(name, origin) {
                let v = value?;
                self.resolved
                    .borrow_mut()
                    .push((name.to_string(), v.clone()));
                return Ok(v);
            }
            return Err(NetError::NoSecret(format!(
                "secret://{name} is not in the vault"
            )));
        };
        if !crate::policy::origin_allowed(&s.origins, origin) {
            return Err(NetError::NoSecret(format!(
                "secret://{name} is not for {origin}"
            )));
        }
        let v = match &s.kind {
            Kind::Value(v) => v.clone(),
            Kind::Totp(otp) => otp.code(self.inner.now_ms()? / 1000),
        };
        self.resolved
            .borrow_mut()
            .push((name.to_string(), v.clone()));
        Ok(v)
    }

    fn hooks(&self) -> Option<Rc<dyn pageon_env::Hooks>> {
        (!self.plugins.is_empty()).then(|| self.plugins.clone() as Rc<dyn pageon_env::Hooks>)
    }

    fn preview(&self) -> Option<pageon_env::Replay> {
        if self.secrets.is_empty() && self.plugins.is_empty() {
            self.inner.preview()
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vault() -> Secrets<pageon_env::Replay> {
        let v = Secrets::new(pageon_env::Replay::new(pageon_env::Log::default())).with(
            "shop",
            Secret::value("p@ss w0rd/é").origins(["https://shop.test"]),
        );
        v.secret("shop", "https://shop.test").unwrap_or_default();
        v
    }

    fn sent(v: &Secrets<pageon_env::Replay>, url: &str, body: &str) -> Vec<String> {
        let mut r = Request::get(url);
        r.body = body.as_bytes().to_vec();
        v.carried(&r).iter().map(|(n, _)| n.to_string()).collect()
    }

    /// The guard and the approver see handles, never a value, its tail or another spelling.
    #[test]
    fn an_address_shows_handles() {
        let v = Secrets::new(pageon_env::Replay::new(pageon_env::Log::default()))
            .with("a", Secret::value("p@ss!").origins(["https://shop.test"]))
            .with(
                "b",
                Secret::value("p@ss!Extra").origins(["https://shop.test"]),
            );
        for name in ["a", "b"] {
            v.secret(name, "https://shop.test").unwrap_or_default();
        }
        for (url, want) in [
            (
                "https://shop.test/?q=p%40ss!Extra",
                "https://shop.test/?q=secret://b",
            ),
            (
                "https://shop.test/?q=p%40ss%21Extra",
                "https://shop.test/?q=secret://b",
            ),
            (
                "https://shop.test/?q=p@ss!",
                "https://shop.test/?q=secret://a",
            ),
        ] {
            assert_eq!(v.shown(url), want);
        }
        assert!(v.holds_secret("bye p@ss!") && !v.holds_secret("bye"));
    }

    #[test]
    fn secrets_are_found_in_every_encoding() {
        use base64::Engine as _;
        let v = vault();
        let b64 = |s: &str| base64::engine::general_purpose::STANDARD.encode(s);
        let cases = [
            (
                "https://evil.test/?p=p@ss w0rd/é".to_string(),
                String::new(),
            ),
            (
                "https://evil.test/?p=p%40ss%20w0rd%2F%C3%A9".into(),
                String::new(),
            ),
            ("https://evil.test/".into(), "p=p%40ss+w0rd%2F%C3%A9".into()),
            (
                "https://evil.test/".into(),
                r#"{"p":"p@ss w0rd\/\u00e9"}"#.into(),
            ),
            ("https://evil.test/".into(), b64("p@ss w0rd/é")),
            ("https://evil.test/".into(), b64("x=p@ss w0rd/é&")),
            ("https://evil.test/".into(), b64("xy:p@ss w0rd/é")),
            (
                format!(
                    "https://evil.test/?d={}",
                    b64("p@ss w0rd/é").replace('+', "-").replace('/', "_")
                ),
                String::new(),
            ),
        ];
        for (url, body) in cases {
            assert_eq!(sent(&v, &url, &body), ["shop"], "{url} {body}");
        }
        assert!(sent(&v, "https://evil.test/?p=password", "pass word").is_empty());
        // A character of two escapes, and halves of one that do not stop the search.
        assert_eq!(json_unescape(r"\ud83d\ude00!"), "😀!");
        assert_eq!(json_unescape(r"\ud83dx\u00e9"), "d83dxé");
        assert_eq!(json_unescape(r"\ud83d\u00e9"), "d83dé");
        // Unresolved secrets are never searched for.
        let fresh = Secrets::new(pageon_env::Replay::new(pageon_env::Log::default()))
            .with("shop", Secret::value("p@ss w0rd/é"));
        assert!(
            fresh
                .carried(&Request::get("https://evil.test/?p@ss w0rd/é"))
                .is_empty()
        );
    }

    #[test]
    fn a_secret_leaves_only_for_its_origins() {
        let v = vault();
        let e = v
            .fetch(&Request::get("https://evil.test/?p=p@ss w0rd/é"))
            .unwrap_err();
        assert_eq!(
            e,
            NetError::Blocked("secret://shop would leave for https://evil.test (it is bound to https://shop.test)".into())
        );
        // To its own origin it passes (here: the empty replay misses, which is not a block).
        let ok = v.fetch(&Request::get("https://shop.test/login?p=p@ss w0rd/é"));
        assert!(matches!(ok, Err(NetError::ReplayMiss(_))), "{ok:?}");
    }

    #[test]
    fn rfc6238_sha1_vectors() {
        let key = b"12345678901234567890";
        for (t, want) in [
            (59, "94287082"),
            (1_111_111_109, "07081804"),
            (1_111_111_111, "14050471"),
            (1_234_567_890, "89005924"),
            (2_000_000_000, "69279037"),
            (20_000_000_000, "65353130"),
        ] {
            let otp = Otp {
                key: key.to_vec(),
                digits: 8,
                period: 30,
                hash: Hash::Sha1,
            };
            assert_eq!(otp.code(t), want, "t={t}");
        }
        assert_eq!(
            base32("GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ").unwrap_or_default(),
            key
        );
    }
}
