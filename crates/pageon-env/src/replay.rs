//! Replay: serves only what a recording contains; never touches the network.

use std::cell::{Cell, RefCell};
use std::path::Path;

use crate::{Env, Exchange, Log, NetError, Request, Response};

/// Serves a recording: exchanges matched by method and URL in recorded order, clock and
/// random values in order. Anything not recorded is a [`NetError::ReplayMiss`].
pub struct Replay {
    log: std::sync::Arc<Log>,
    preview_from: Option<Cell<usize>>,
    used: RefCell<Vec<bool>>,
    clock: Cell<usize>,
    random: Cell<usize>,
    realtime: RefCell<crate::realtime::RtServe>,
    /// Begun exchanges not yet delivered: (due on the page's clock, ticket, answer). Tickets
    /// rise, so they order exchanges due together as they were begun.
    due: RefCell<Vec<Due>>,
}

/// A begun exchange's answer: when it is due on the page's clock, its ticket, the answer.
type Due = (u64, u64, Result<Response, NetError>);

/// Errors loading a recording.
#[derive(Debug)]
pub enum LoadError {
    /// The file could not be read.
    Io(std::io::Error),
    /// The file is not a valid recording.
    Format(String),
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "cannot read the recording: {e}"),
            Self::Format(e) => write!(f, "not a pageon recording: {e}"),
        }
    }
}

impl std::error::Error for LoadError {}

fn selectors(response: &[(String, String)]) -> Option<Vec<String>> {
    let mut names = vec!["accept".to_string(), "content-type".to_string()];
    for (_, vary) in response
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("vary"))
    {
        for field in vary.split(',') {
            let name = field.trim().to_ascii_lowercase();
            // `*` names no header: such an answer is compared like one without `Vary`.
            if name.is_empty() || name == "*" {
                continue;
            }
            // A name must be an HTTP token.
            if !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
            {
                return None;
            }
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names.sort_unstable();
    Some(names)
}

/// Request headers whose values are public representation selectors: fingerprinted by value.
/// Any other header a response varies on is fingerprinted by whether the request sent it,
/// never by its value: it may be private, and a recording is a file people share.
const PUBLIC: [&str; 11] = [
    "accept",
    "accept-encoding",
    "accept-language",
    "access-control-request-headers",
    "access-control-request-method",
    "content-type",
    "origin",
    "sec-fetch-dest",
    "sec-fetch-mode",
    "sec-fetch-site",
    "user-agent",
];

/// Only fingerprint public representation selectors. Unknown Vary fields may
/// name private data. No credential value is needed to diagnose a mismatch.
pub(crate) fn identity(req: &Request, response: &[(String, String)]) -> Option<String> {
    use aws_lc_rs::digest::{Context, SHA256};
    use base64::Engine as _;
    if req.headers.iter().any(|(name, _)| {
        name.eq_ignore_ascii_case("authorization")
            || name.eq_ignore_ascii_case("proxy-authorization")
    }) {
        return None;
    }
    let names = selectors(response)?;
    let mut digest = Context::new(&SHA256);
    let mut field = |value: &[u8]| {
        digest.update(&(value.len() as u64).to_le_bytes());
        digest.update(value);
    };
    field(req.source.origin.as_bytes());
    field(req.source.destination.as_bytes());
    field(&req.source.frame.to_le_bytes());
    field(&req.source.generation.to_le_bytes());
    for name in &names {
        field(name.as_bytes());
        let public = PUBLIC.contains(&name.as_str());
        for (_, value) in req
            .headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(name))
        {
            if !public {
                // Sent, and its value stays out of the fingerprint.
                field(&[2]);
                continue;
            }
            if value.contains("[redacted]") || value.contains(char::is_control) {
                return None;
            }
            field(&[1]);
            field(value.as_bytes());
        }
        field(&[0]);
    }
    Some(base64::engine::general_purpose::STANDARD.encode(digest.finish().as_ref()))
}

impl Exchange {
    /// Compare only the next entry during step replay and reset. Fixture lookup is separate.
    pub(crate) fn check_request(&self, req: &Request) -> Result<(), &'static str> {
        use base64::Engine as _;
        if self.method != req.method {
            return Err("method");
        }
        if self.url != req.url || self.url.contains("[redacted]") {
            return Err("URL");
        }
        let matches = match (&self.request_body, &self.request_body_base64) {
            (None, None) => req.body.is_empty(),
            (Some(text), None) => !text.contains("[redacted]") && text.as_bytes() == req.body,
            (None, Some(encoded)) => {
                base64::engine::general_purpose::STANDARD.encode(&req.body) == *encoded
            }
            (Some(_), Some(_)) => false,
        };
        if !matches {
            return Err("request body");
        }
        if let Some(expected) = &self.identity
            && identity(req, &self.headers).as_ref() != Some(expected)
        {
            return Err("request context or headers");
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Import {
    Episode,
    Fixtures,
    Workflow,
}

impl Log {
    /// Reads a recording with a 64 MiB JSON limit. Error messages omit file contents.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, LoadError> {
        Self::load_with_limit(path, crate::import::DEFAULT_LIMIT)
    }

    /// Set the decoded import budget in bytes. The JSON file cap is always 64 MiB.
    pub fn load_with_limit(path: impl AsRef<Path>, limit: usize) -> Result<Self, LoadError> {
        Self::read(path, Import::Episode, limit)
    }

    /// Extract only the actions. A withheld vault submission has no replay
    /// identity, but a workflow may still refer to its secret by handle.
    pub fn load_workflow_steps(path: impl AsRef<Path>) -> Result<Vec<crate::Step>, LoadError> {
        Ok(Self::read(path, Import::Workflow, crate::import::DEFAULT_LIMIT)?.steps)
    }

    fn read(path: impl AsRef<Path>, purpose: Import, limit: usize) -> Result<Self, LoadError> {
        use std::io::Read as _;
        const LIMIT: u64 = crate::import::DEFAULT_LIMIT as u64;
        let oversized = || LoadError::Format("file exceeds 64 MiB".into());
        let file = std::fs::File::open(path).map_err(LoadError::Io)?;
        if file.metadata().map_err(LoadError::Io)?.len() > LIMIT {
            return Err(oversized());
        }
        let mut bytes = Vec::new();
        file.take(LIMIT + 1)
            .read_to_end(&mut bytes)
            .map_err(LoadError::Io)?;
        if bytes.len() as u64 > LIMIT {
            return Err(oversized());
        }
        crate::import::check(&bytes, limit)?;
        let log: Self = serde_json::from_slice(&bytes).map_err(crate::import::invalid)?;
        drop(bytes);
        log.validate_format(purpose).map_err(LoadError::Format)?;
        Ok(log)
    }

    pub(crate) fn validate(&self) -> Result<(), String> {
        self.validate_format(Import::Episode)
    }

    fn validate_format(&self, purpose: Import) -> Result<(), String> {
        match self.version {
            2 => (),
            1 if purpose == Import::Fixtures && self.complete.is_none() => (),
            1 => {
                return Err(
                    "legacy v1 file, record a new session or use --replay for fixture lookup"
                        .into(),
                );
            }
            _ => return Err("unsupported version".into()),
        }
        if self.truncated {
            return Err("truncated recording".into());
        }
        if self.user_agent.contains(char::is_control) {
            return Err("invalid user agent".into());
        }
        for (i, ex) in self.exchanges.iter().enumerate() {
            if self.version == 2 {
                use base64::Engine as _;
                let mut decoded = [0; 32];
                if selectors(&ex.headers).is_none() {
                    return Err(format!("exchange {i}: unsupported Vary"));
                }
                let withheld = purpose == Import::Workflow
                    && ex.identity.as_deref() == Some("withheld")
                    && ex.url == "[redacted]"
                    && ex.request_body.as_deref() == Some("[redacted]")
                    && ex.request_body_base64.is_none();
                if !withheld
                    && !ex.identity.as_deref().is_some_and(|id| {
                        id.len() == 44
                            && base64::engine::general_purpose::STANDARD
                                .decode_slice(id, &mut decoded)
                                == Ok(32)
                    })
                {
                    return Err(format!("exchange {i}: insufficient request identity"));
                }
            }
            if ex.method.contains(char::is_control)
                || ex.url.contains(char::is_control)
                || ex.headers.iter().any(|(name, value)| {
                    name.contains(char::is_control)
                        || value.contains(|c: char| c.is_control() && c != '\t')
                })
            {
                return Err(format!("exchange {i}: invalid metadata"));
            }
            for (plain, encoded) in [
                (&ex.body, &ex.body_base64),
                (&ex.request_body, &ex.request_body_base64),
            ] {
                use base64::Engine as _;
                if let Some(data) = encoded
                    && (plain.is_some()
                        || base64::engine::general_purpose::STANDARD
                            .decode(data)
                            .is_err())
                {
                    return Err(format!("exchange {i}: invalid body encoding"));
                }
            }
        }
        let mut prev = crate::Cursor::default();
        for (i, step) in self.steps.iter().enumerate() {
            if step.action.contains(char::is_control)
                || step.hash.contains(char::is_control)
                || step
                    .parts
                    .iter()
                    .any(|(name, _)| name.contains(char::is_control))
            {
                return Err(format!("step {i}: invalid metadata"));
            }
            let at = step.at;
            if !(prev.exchanges..=self.exchanges.len()).contains(&at.exchanges)
                || !(prev.clock..=self.clock.len()).contains(&at.clock)
                || !(prev.random..=self.random.len()).contains(&at.random)
                || !(prev.realtime..=self.realtime.len()).contains(&at.realtime)
            {
                return Err(format!("step {i}: invalid stream position"));
            }
            prev = at;
        }
        // Step-free fixture banks intentionally have no end cursor.
        if !self.steps.is_empty() && prev.exchanges != self.exchanges.len() {
            return Err(format!(
                "exchange {}: surplus after final step",
                prev.exchanges
            ));
        }
        if self.version == 2 && self.complete != Some(self.counts()) {
            return Err("incomplete recording or incorrect stream counts".into());
        }
        Ok(())
    }
}

impl Replay {
    /// Replays a log.
    pub fn new(log: Log) -> Self {
        let n = log.exchanges.len();
        Self {
            log: std::sync::Arc::new(log),
            preview_from: None,
            used: RefCell::new(vec![false; n]),
            clock: Cell::new(0),
            random: Cell::new(0),
            realtime: RefCell::default(),
            due: RefCell::default(),
        }
    }

    /// Opens a fixture bank, including v1 files. Use Log::load for step validation.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, LoadError> {
        Log::read(path, Import::Fixtures, crate::import::DEFAULT_LIMIT).map(Self::new)
    }

    /// The recorded exchanges.
    pub fn exchanges(&self) -> &[Exchange] {
        &self.log.exchanges
    }
}

impl Replay {
    /// The first unused exchange for `req` (method and URL), marked used.
    fn find(&self, req: &Request) -> Result<usize, NetError> {
        let mut used = self.used.borrow_mut();
        let i = self
            .log
            .exchanges
            .iter()
            .enumerate()
            .position(|(i, e)| {
                !used[i] && e.method == req.method && crate::redact::same_url(&e.url, &req.url)
            })
            .ok_or_else(|| {
                NetError::ReplayMiss(format!("response for {} {}", req.method, req.url))
            })?;
        used[i] = true;
        Ok(i)
    }
}

impl Env for Replay {
    fn preview(&self) -> Option<Self> {
        Some(Self {
            log: self.log.clone(),
            preview_from: Some(Cell::new(0)),
            used: self.used.clone(),
            clock: self.clock.clone(),
            random: self.random.clone(),
            realtime: RefCell::default(),
            due: RefCell::default(),
        })
    }

    /// An exchange recorded as begun (`ms` > 0) is delivered `ms` after `now_ms` on the
    /// page's clock; one recorded at once (or in an older recording) is answered at once.
    fn begin(&self, req: &Request, now_ms: u64) -> Option<crate::Begun> {
        if self.preview_from.is_some() {
            return None;
        }
        let (r, ms) = match self.find(req) {
            // A request that had no answer when the recording ended has none now either.
            Ok(i) if self.log.exchanges[i].pending() => {
                return Some(crate::Begun::Ticket(crate::next_ticket()));
            }
            Ok(i) => (self.log.exchanges[i].response(), self.log.exchanges[i].ms),
            Err(e) => (Err(e), 0),
        };
        if ms == 0 {
            return Some(crate::Begun::Done(r));
        }
        let ticket = crate::next_ticket();
        self.due
            .borrow_mut()
            .push((now_ms.saturating_add(ms), ticket, r));
        Some(crate::Begun::Ticket(ticket))
    }

    /// Answers due by `now_ms` all at once; else those due next within `wait_ms`, the
    /// page's clock moving on to them; ties in the order begun.
    fn arrivals(&self, now_ms: u64, wait_ms: u64) -> crate::Arrivals {
        let mut due = self.due.borrow_mut();
        if due.is_empty() {
            return crate::Arrivals::default();
        }
        due.sort_by_key(|(at, ticket, _)| (*at, *ticket));
        let first = due[0].0;
        let until = if first <= now_ms {
            now_ms
        } else if first <= now_ms.saturating_add(wait_ms) {
            first
        } else {
            return crate::Arrivals {
                answers: Vec::new(),
                waited_ms: wait_ms,
            };
        };
        let n = due.iter().take_while(|(at, ..)| *at <= until).count();
        let answers = due.drain(..n).map(|(_, t, r)| (t, r)).collect();
        crate::Arrivals {
            answers,
            waited_ms: until - now_ms,
        }
    }

    fn fetch(&self, req: &Request) -> Result<Response, NetError> {
        let Some(start) = &self.preview_from else {
            return self
                .find(req)
                .and_then(|i| self.log.exchanges[i].response());
        };
        let mut used = self.used.borrow_mut();
        let miss = || NetError::ReplayMiss("offline preview".into());
        let from = start.get();
        let i = from + used[from..].iter().position(|u| !u).ok_or_else(miss)?;
        let exchange = &self.log.exchanges[i];
        exchange.check_request(req).map_err(|_| miss())?;
        used[i] = true;
        start.set(i + 1);
        exchange.response()
    }

    fn now_ms(&self) -> Result<u64, NetError> {
        let i = self.clock.get();
        let v = *self
            .log
            .clock
            .get(i)
            .ok_or_else(|| NetError::ReplayMiss("clock reading".into()))?;
        self.clock.set(i + 1);
        Ok(v)
    }

    fn random_u64(&self) -> Result<u64, NetError> {
        let i = self.random.get();
        let v = *self
            .log
            .random
            .get(i)
            .ok_or_else(|| NetError::ReplayMiss("random value".into()))?;
        self.random.set(i + 1);
        Ok(v)
    }

    fn stream(&self, call: &crate::StreamCall) -> Result<crate::StreamReply, NetError> {
        self.realtime.borrow_mut().call(&self.log.realtime, call)
    }

    fn profile(&self) -> crate::Profile {
        self.log.profile
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vary(v: &str) -> Vec<(String, String)> {
        vec![("Vary".into(), v.into())]
    }

    /// Next.js and storage services vary on headers outside the public list: a request is
    /// fingerprinted by whether it sent them, not by what it sent.
    #[test]
    fn unknown_vary_names_fingerprint_only_their_absence() {
        let resp = vary("RSC, Next-Router-State-Tree, Cookie");
        let plain = Request::get("https://a.test/");
        assert!(identity(&plain, &resp).is_some());
        let mut cookie = Request::get("https://a.test/");
        cookie.headers.push(("Cookie".into(), "sid=private".into()));
        let sent = identity(&cookie, &resp);
        assert!(sent.is_some());
        assert_ne!(sent, identity(&plain, &resp));
        cookie.headers[0].1 = "sid=other".into();
        assert_eq!(sent, identity(&cookie, &resp));
        // A public selector is fingerprinted by value.
        let resp = vary("Access-Control-Request-Method, Origin");
        let mut a = Request::get("https://a.test/");
        a.headers.push(("Origin".into(), "https://a.test".into()));
        let mut b = a.clone();
        b.headers[0].1 = "https://b.test".into();
        assert_ne!(identity(&a, &resp), identity(&b, &resp));
        // `*` and malformed names are refused.
        assert_eq!(selectors(&vary("*")), selectors(&[]));
        assert_eq!(selectors(&vary("a b")), None);
    }
}
