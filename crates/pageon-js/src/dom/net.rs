//! Script networking: `fetch`, `Headers`, `Request`, `Response`, `AbortController`,
//! `AbortSignal`, `XMLHttpRequest` and `ProgressEvent`.
//!
//! Requests are queued on the page's shared state and sent while the page settles, in issue
//! order, through the session's `pageon-net` state (cookies, CORS, the egress policy); see
//! `Engine::settle`. Responses arrive as tasks on the virtual clock.

use pageon_net::caches::Kept;
use pageon_net::csp::Pass;
use pageon_net::{
    CacheMode, Credentials, Dest, FetchError, FetchRequest, Fetched, Kind, Mode, Redirect,
    ReferrerPolicy,
};
use url::Url;

use crate::cv::{self, Cx, Error, Obj, Out, R, Value};
use crate::dom::bodies::{self, Body, utf8};
use crate::dom::event_target;
use crate::generated::{Iface, ProgressEventInit, RequestInit, ResponseInit};
use crate::realm::{Done, EventData, Mail, Parked, Pending, Realm, Slot, Target, Timer};

/// What may change a `Headers` object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Guard {
    /// Anything.
    None,
    /// A request's headers: forbidden names are ignored.
    Request,
    /// The headers of a `no-cors` request: only those any form could send are kept.
    RequestNoCors,
    /// A response's headers: `Set-Cookie` is ignored.
    Response,
    /// Nothing (fetched responses).
    Immutable,
}

/// A `Headers` list (lower-case names, in insertion order).
#[derive(Debug, Clone)]
pub struct HeaderList {
    /// The headers.
    pub list: Vec<(String, String)>,
    /// The guard.
    pub guard: Guard,
}

/// A `Request`.
#[derive(Debug, Clone)]
pub struct RequestData {
    method: String,
    url: Url,
    pub(super) headers: u32,
    pub(super) body: Body,
    mode: Mode,
    credentials: Credentials,
    redirect: Redirect,
    referrer: Referrer,
    referrer_policy: Option<ReferrerPolicy>,
    cache: CacheMode,
    integrity: String,
    keepalive: bool,
    signal: u32,
    /// The promise of the `fetch()` this request belongs to.
    pub(super) resolver: Option<v8::Global<v8::PromiseResolver>>,
    /// The request of a page that a service worker was asked for (its body is `body`).
    original: Option<Box<FetchRequest>>,
}

/// Whose address a request gives.
#[derive(Debug, Clone, Default)]
enum Referrer {
    /// The document's.
    #[default]
    Client,
    /// None.
    Nobody,
    /// Another one of its origin.
    Url(Url),
}

/// A `Response`.
#[derive(Debug, Clone)]
pub struct ResponseData {
    kind: &'static str,
    url: String,
    redirected: bool,
    status: u16,
    status_text: String,
    pub(super) headers: u32,
    pub(super) body: Body,
    /// What no script sees of an opaque one.
    hidden: Option<std::rc::Rc<pageon_net::Hidden>>,
    /// It was kept since then in a cache of the site.
    kept: Option<u64>,
}

/// An `AbortSignal`.
#[derive(Debug, Clone, Default)]
pub struct SignalData {
    aborted: bool,
    reason: Option<Value>,
    dependents: Vec<u32>,
    /// The promises of the `fetch()`es it can still abort.
    fetches: Vec<v8::Global<v8::PromiseResolver>>,
    /// The listeners it removes (`addEventListener(…, {signal})`): where, and their marks.
    listeners: Vec<(Target, std::rc::Rc<std::cell::Cell<bool>>)>,
}

impl SignalData {
    /// Whether the signal is aborted.
    pub(crate) fn is_aborted(&self) -> bool {
        self.aborted
    }

    /// The abort reason, once aborted.
    pub(crate) fn reason(&self) -> Option<&Value> {
        self.reason.as_ref()
    }
}

/// An `XMLHttpRequest`.
#[derive(Debug, Clone, Default)]
pub struct XhrData {
    state: u16,
    method: String,
    url: Option<Url>,
    headers: Vec<(String, String)>,
    sent: bool,
    response: Option<Fetched>,
    failed: bool,
    response_type: String,
    /// `overrideMimeType`.
    mime: Option<String>,
    /// The response as an object (JSON, a buffer, a blob, a document), once asked for: the
    /// same one each time.
    object: Option<(Value, Option<Obj>)>,
    with_credentials: bool,
    timeout: u32,
    /// `send` waits for the answer.
    sync: bool,
    /// Counts `open()`, `abort()` and timeouts: an answer to an earlier request finds
    /// another number and does nothing.
    generation: u32,
    /// When the request in flight was sent, and the timer of its `timeout`.
    in_flight: Option<(f64, u32)>,
    /// `upload`, once asked for.
    upload: Option<u32>,
    /// The size of a body whose sending `upload` was not told the end of.
    uploading: Option<f64>,
}

fn illegal() -> Error {
    Error::Type("Illegal invocation".into())
}

pub(crate) fn slot<T>(cx: &Cx<'_, '_, '_>, id: u32, f: impl FnOnce(&Slot) -> Option<T>) -> R<T> {
    cx.realm
        .st
        .borrow()
        .slot(id)
        .and_then(f)
        .ok_or_else(illegal)
}

fn slot_mut<T>(cx: &Cx<'_, '_, '_>, id: u32, f: impl FnOnce(&mut Slot) -> Option<T>) -> R<T> {
    cx.realm
        .st
        .borrow_mut()
        .slot_mut(id)
        .and_then(f)
        .ok_or_else(illegal)
}

fn dom_exception<'s>(
    cx: &mut Cx<'_, 's, '_>,
    name: &str,
    message: &str,
) -> v8::Local<'s, v8::Value> {
    let o = cx.alloc(
        Iface::DOMException,
        Slot::Exception {
            name: name.into(),
            message: message.into(),
        },
    );
    cx.wrap(o).into()
}

fn type_error<'s>(cx: &mut Cx<'_, 's, '_>, message: &str) -> v8::Local<'s, v8::Value> {
    let m = cx.str(message);
    v8::Exception::type_error(cx.scope, m)
}

/// A new promise and its resolver.
pub(crate) fn promise(cx: &mut Cx<'_, '_, '_>) -> R<(v8::Global<v8::PromiseResolver>, Value)> {
    let r = v8::PromiseResolver::new(cx.scope).ok_or(Error::Terminated)?;
    let p = r.get_promise(cx.scope);
    Ok((v8::Global::new(cx.scope, r), cx.keep(p.into())))
}

pub(crate) fn settle_promise(
    cx: &mut Cx<'_, '_, '_>,
    resolver: &v8::Global<v8::PromiseResolver>,
    result: Result<v8::Local<'_, v8::Value>, v8::Local<'_, v8::Value>>,
) {
    let r = v8::Local::new(cx.scope, resolver);
    let _ = match result {
        Ok(v) => r.resolve(cx.scope, v),
        Err(e) => r.reject(cx.scope, e),
    };
}

/// A promise resolved with `undefined` (`Ok`) or rejected (`Err`).
pub(crate) fn settled_unit(cx: &mut Cx<'_, '_, '_>, result: R<()>) -> R<Value> {
    match result {
        Ok(()) => {
            let u = v8::undefined(cx.scope).into();
            settled(cx, Ok(u))
        }
        Err(Error::Terminated) => Err(Error::Terminated),
        Err(e) => settled(cx, Err(e)),
    }
}

/// A new, unaborted `AbortSignal` (a tool call's).
pub(crate) fn fresh_signal(cx: &mut Cx<'_, '_, '_>) -> Obj {
    Obj::Slab(new_signal(cx))
}

/// A promise already resolved (`Ok`) or rejected (`Err`).
pub(crate) fn settled(
    cx: &mut Cx<'_, '_, '_>,
    result: Result<v8::Local<'_, v8::Value>, Error>,
) -> R<Value> {
    let (resolver, p) = promise(cx)?;
    match result {
        Ok(v) => settle_promise(cx, &resolver, Ok(v)),
        Err(e) => {
            let v = cv::error_value(cx, e).ok_or(Error::Terminated)?;
            settle_promise(cx, &resolver, Err(v));
        }
    }
    Ok(p)
}

// ----- header and body helpers -----

fn is_token(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

fn normalize_value(v: &str) -> R<String> {
    let v = v.trim_matches(|c| matches!(c, ' ' | '\t' | '\n' | '\r'));
    if v.contains(['\0', '\n', '\r']) {
        return Err(Error::Type(format!("Invalid header value {v:?}")));
    }
    Ok(v.to_string())
}

fn header_name(name: &str) -> R<String> {
    if !is_token(name) {
        return Err(Error::Type(format!("Invalid header name {name:?}")));
    }
    Ok(name.to_ascii_lowercase())
}

fn ignored(guard: Guard, name: &str, value: &str) -> R<bool> {
    match guard {
        Guard::Immutable => Err(Error::Type("Headers are immutable".into())),
        Guard::Request => Ok(pageon_net::forbidden_request_header(name, value)),
        Guard::RequestNoCors => Ok(!pageon_net::no_cors_header(name, value)),
        Guard::Response => Ok(name.eq_ignore_ascii_case("set-cookie")),
        Guard::None => Ok(false),
    }
}

/// The pairs of a `HeadersInit` (a `Headers`, a sequence of pairs or a record).
fn header_init(cx: &mut Cx<'_, '_, '_>, init: &Value) -> R<Vec<(String, String)>> {
    let v = cx.local(init);
    if v.is_null_or_undefined() {
        return Ok(Vec::new());
    }
    if let Some((Obj::Slab(id), Iface::Headers)) = cv::unwrap_any(cx, v) {
        return slot(cx, id, |s| match s {
            Slot::Headers(h) => Some(h.list.clone()),
            _ => None,
        });
    }
    cv::string_pairs(cx, v, "header")?
        .into_iter()
        .map(|(k, v)| Ok((header_name(&k)?, normalize_value(&v)?)))
        .collect()
}

fn new_headers(cx: &mut Cx<'_, '_, '_>, list: Vec<(String, String)>, guard: Guard) -> u32 {
    match cx.alloc(Iface::Headers, Slot::Headers(HeaderList { list, guard })) {
        Obj::Slab(i) => i,
        _ => 0,
    }
}

fn header_list(cx: &Cx<'_, '_, '_>, id: u32) -> Vec<(String, String)> {
    slot(cx, id, |s| match s {
        Slot::Headers(h) => Some(h.list.clone()),
        _ => None,
    })
    .unwrap_or_default()
}

fn new_signal(cx: &mut Cx<'_, '_, '_>) -> u32 {
    match cx.alloc(Iface::AbortSignal, Slot::Signal(SignalData::default())) {
        Obj::Slab(i) => i,
        _ => 0,
    }
}

fn normalize_method(m: &str) -> R<String> {
    if !is_token(m) {
        return Err(Error::Type(format!("'{m}' is not a valid HTTP method")));
    }
    let up = m.to_ascii_uppercase();
    if matches!(up.as_str(), "CONNECT" | "TRACE" | "TRACK") {
        return Err(Error::Type(format!("'{m}' HTTP method is unsupported")));
    }
    Ok(
        if matches!(
            up.as_str(),
            "DELETE" | "GET" | "HEAD" | "OPTIONS" | "POST" | "PUT"
        ) {
            up
        } else {
            m.to_string()
        },
    )
}

fn base_url(cx: &Cx<'_, '_, '_>) -> Option<Url> {
    crate::dom::document_base(cx)
}

fn parse_url(cx: &Cx<'_, '_, '_>, s: &str) -> Option<Url> {
    match base_url(cx) {
        Some(b) => b.join(s).ok(),
        None => Url::parse(s).ok(),
    }
}

/// Whether a response of this status never has a body.
fn null_body(status: u16) -> bool {
    matches!(status, 101 | 103 | 204 | 205 | 304)
}

/// A `Request` that a same-origin frame made: its data, headers and body, which is used from
/// now on.
fn foreign_request(
    cx: &mut Cx<'_, '_, '_>,
    v: v8::Local<'_, v8::Value>,
) -> Option<(RequestData, Vec<(String, String)>)> {
    let (realm, id) = cv::foreign_slab(cx, v, Iface::Request)?;
    let of = cx.realm.shared.borrow().realms.get(realm)?.upgrade()?;
    let mut st = of.st.borrow_mut();
    let Some(Slot::Request(r)) = st.slot_mut(id) else {
        return None;
    };
    let mut data = (**r).clone();
    data.body = r.body.take();
    // Its signal is the frame's.
    data.original = None;
    let Some(Slot::Headers(h)) = st.slot(data.headers) else {
        return None;
    };
    Some((data, h.list.clone()))
}

fn request_data(cx: &mut Cx<'_, '_, '_>, input: &Value, init: RequestInit) -> R<RequestData> {
    let iv = cx.local(input);
    let foreign = foreign_request(cx, iv);
    let base = match cv::unwrap_any(cx, iv) {
        Some((Obj::Slab(id), Iface::Request)) => Some(slot(cx, id, |s| match s {
            Slot::Request(r) => Some((**r).clone()),
            _ => None,
        })?),
        _ => foreign.as_ref().map(|(data, _)| data.clone()),
    };
    let url = match &base {
        Some(b) => b.url.clone(),
        None => {
            let s = cv::string(cx, iv)?;
            parse_url(cx, &s).ok_or_else(|| Error::Type(format!("Failed to parse URL from {s}")))?
        }
    };
    if !url.username().is_empty() || url.password().is_some() {
        return Err(Error::Type(
            "Request cannot be constructed from a URL that includes credentials".into(),
        ));
    }
    let mut method = base
        .as_ref()
        .map_or_else(|| "GET".to_string(), |b| b.method.clone());
    let mut headers = match &foreign {
        Some((_, list)) => list.clone(),
        None => base
            .as_ref()
            .map(|b| header_list(cx, b.headers))
            .unwrap_or_default(),
    };
    let mut mode = base.as_ref().map_or(Mode::Cors, |b| b.mode);
    let mut credentials = base
        .as_ref()
        .map_or(Credentials::SameOrigin, |b| b.credentials);
    // What a worker passes on as it is stays the page's request.
    let original = base.as_ref().and_then(|b| b.original.clone()).filter(|_| {
        init.method.is_none()
            && init.mode.is_none()
            && init.headers.is_none()
            && init.redirect.is_none()
            && init.referrer.is_none()
            && init.referrer_policy.is_none()
            && init.cache.is_none()
            && init.integrity.is_none()
            && !matches!(init.body, Some(Some(_)))
    });
    if original.is_none() && mode == Mode::Navigate {
        mode = Mode::SameOrigin;
    }
    let mut redirect = base.as_ref().map_or(Redirect::Follow, |b| b.redirect);
    let own = base.as_ref().filter(|_| foreign.is_none());
    let mut signal = own.map(|b| b.signal);
    if let Some(m) = &init.method {
        method = normalize_method(m)?;
    }
    if let Some(m) = &init.mode {
        mode = match m.as_str() {
            "same-origin" => Mode::SameOrigin,
            "no-cors" => Mode::NoCors,
            "cors" => Mode::Cors,
            other => {
                return Err(Error::Type(format!(
                    "Cannot construct a Request with mode {other:?}"
                )));
            }
        };
    }
    if let Some(c) = &init.credentials {
        credentials = match c.as_str() {
            "omit" => Credentials::Omit,
            "include" => Credentials::Include,
            _ => Credentials::SameOrigin,
        };
    }
    if let Some(r) = &init.redirect {
        redirect = match r.as_str() {
            "error" => Redirect::Error,
            "manual" => Redirect::Manual,
            _ => Redirect::Follow,
        };
    }
    if let Some(h) = &init.headers {
        headers = header_init(cx, h)?;
    }
    let mut referrer = base
        .as_ref()
        .map(|b| b.referrer.clone())
        .unwrap_or_default();
    let mut referrer_policy = base.as_ref().and_then(|b| b.referrer_policy);
    if let Some(r) = &init.referrer {
        referrer = if r.is_empty() {
            Referrer::Nobody
        } else {
            let url = parse_url(cx, r)
                .ok_or_else(|| Error::Type(format!("Referrer '{r}' is not a valid URL.")))?;
            let own = url.origin().ascii_serialization() == cx.st().origin;
            if own {
                Referrer::Url(url)
            } else {
                Referrer::Client
            }
        };
    }
    if let Some(p) = &init.referrer_policy {
        referrer_policy = ReferrerPolicy::parse(p);
        if referrer_policy.is_none() && !p.is_empty() {
            return Err(Error::Type(format!(
                "Failed to read the 'referrerPolicy' property from 'RequestInit': The provided value '{p}' is not a valid enum value of type ReferrerPolicy."
            )));
        }
    }
    let mut cache = base.as_ref().map_or(CacheMode::Default, |b| b.cache);
    if let Some(c) = &init.cache {
        cache = CacheMode::parse(c).unwrap_or_default();
    }
    if cache == CacheMode::OnlyIfCached && mode != Mode::SameOrigin {
        return Err(Error::Type(
            "'only-if-cached' can be set only with 'same-origin' mode".into(),
        ));
    }
    let integrity = init.integrity.clone().unwrap_or_else(|| {
        let own = base.as_ref().map(|b| b.integrity.clone());
        own.unwrap_or_default()
    });
    let keepalive = base.as_ref().is_some_and(|b| b.keepalive);
    let guard = if mode == Mode::NoCors {
        Guard::RequestNoCors
    } else {
        Guard::Request
    };
    headers.retain(|(k, v)| matches!(ignored(guard, k, v), Ok(false)));
    let mut body = Body::Null;
    if let Some(Some(b)) = &init.body {
        let v = cx.local(b);
        let (given, ct) = bodies::init(cx, v)?;
        if matches!(given, Body::Stream(_)) && init.duplex.is_none() {
            return Err(Error::Type(
                "The `duplex` member must be specified for a request with a streaming body".into(),
            ));
        }
        body = given;
        if let Some(ct) = ct
            && !headers.iter().any(|(k, _)| k == "content-type")
            && !ignored(guard, "content-type", &ct)?
        {
            headers.push(("content-type".into(), ct));
        }
    }
    let inherited = !body.some() && base.as_ref().is_some_and(|b| b.body.some());
    if (body.some() || inherited) && matches!(method.as_str(), "GET" | "HEAD") {
        return Err(Error::Type(
            "Request with GET/HEAD method cannot have body.".into(),
        ));
    }
    if mode == Mode::NoCors && !matches!(method.as_str(), "GET" | "HEAD" | "POST") {
        return Err(Error::Type(format!(
            "'{method}' is unsupported in no-cors mode"
        )));
    }
    match &init.signal {
        Some(Some(Obj::Slab(s))) => signal = Some(*s),
        Some(_) => signal = None,
        None => {}
    }
    let signal = match signal {
        Some(s) => s,
        None => new_signal(cx),
    };
    if inherited && let Some((data, _)) = foreign {
        if matches!(data.body, Body::Used) {
            return Err(Error::Type(
                "Cannot construct a Request with a Request object that has already been used."
                    .into(),
            ));
        }
        body = data.body;
    } else if inherited && let Some((from, _)) = cv::unwrap_any(cx, iv) {
        body = bodies::hand_over(cx, from)?;
    }
    let headers = new_headers(cx, headers, guard);
    Ok(RequestData {
        method,
        url,
        headers,
        body,
        mode,
        credentials,
        redirect,
        referrer,
        referrer_policy,
        cache,
        integrity,
        keepalive: init.keepalive.unwrap_or(keepalive),
        signal,
        resolver: None,
        original,
    })
}

fn signal_aborted(cx: &Cx<'_, '_, '_>, id: u32) -> Option<Value> {
    match cx.realm.st.borrow().slot(id) {
        Some(Slot::Signal(s)) if s.aborted => s.reason.clone(),
        _ => None,
    }
}

fn response_obj(cx: &mut Cx<'_, '_, '_>, f: Fetched) -> Obj {
    let headers = new_headers(cx, f.headers, Guard::Immutable);
    cx.alloc(
        Iface::Response,
        Slot::Response(Box::new(ResponseData {
            kind: f.kind.as_str(),
            url: f.url.to_string(),
            redirected: f.redirected,
            status: f.status,
            status_text: f.status_text,
            headers,
            body: if null_body(f.status) || f.status == 0 {
                Body::Null
            } else {
                Body::bytes(f.body)
            },
            hidden: f.hidden,
            kept: f.kept,
        })),
    )
}

/// Whether the body of the `Response` `id` is at hand, or a stream that has to be read.
pub(super) fn whole(cx: &Cx<'_, '_, '_>, id: u32) -> R<bool> {
    slot(cx, id, |s| match s {
        Slot::Response(r) => Some(!matches!(r.body, Body::Stream(_))),
        _ => None,
    })
}

/// The `Response` `id` as a cache keeps it, or a service worker answers with it: its body is
/// used then. `bytes`: what its stream gave. `at`: now, for a cache.
pub(super) fn keep(
    cx: &mut Cx<'_, '_, '_>,
    id: u32,
    bytes: Option<Vec<u8>>,
    at: Option<u64>,
) -> R<Kept> {
    let (body, r) = slot_mut(cx, id, |s| match s {
        Slot::Response(r) => {
            let body = r.body.take();
            let mut copy = (**r).clone();
            copy.body = Body::Null;
            Some((body, copy))
        }
        _ => None,
    })?;
    let body = match (bytes, body) {
        (Some(b), _) => Some(std::rc::Rc::new(b)),
        (None, Body::Bytes(b)) => Some(b),
        _ => None,
    };
    let kinds = [Kind::Basic, Kind::Cors, Kind::Opaque, Kind::OpaqueRedirect];
    Ok(Kept {
        kind: kinds
            .into_iter()
            .find(|k| k.as_str() == r.kind)
            .unwrap_or(Kind::Made),
        url: r.url,
        redirected: r.redirected,
        status: r.status,
        status_text: r.status_text,
        headers: header_list(cx, r.headers),
        body,
        hidden: r.hidden,
        at: r.kept.or(at).unwrap_or(0),
    })
}

/// The `Response` of an answer in a cache.
pub(super) fn kept_response(cx: &mut Cx<'_, '_, '_>, k: &Kept) -> Obj {
    let headers = new_headers(cx, k.headers.clone(), Guard::Immutable);
    let made = k.kind == Kind::Made && k.status == 0;
    cx.alloc(
        Iface::Response,
        Slot::Response(Box::new(ResponseData {
            kind: if made { "error" } else { k.kind.as_str() },
            url: k.url.clone(),
            redirected: k.redirected,
            status: k.status,
            status_text: k.status_text.clone(),
            headers,
            body: k.body.clone().map_or(Body::Null, Body::Bytes),
            hidden: k.hidden.clone(),
            kept: (k.at > 0).then_some(k.at),
        })),
    )
}

/// The `Request` of a `fetch` event: what the page asks for.
pub(super) fn asked_request(cx: &mut Cx<'_, '_, '_>, req: &FetchRequest) -> Obj {
    let mut list = req.headers.clone();
    if !list.iter().any(|(k, _)| k == "accept") {
        list.push(("accept".into(), pageon_net::accept(req.dest).into()));
    }
    let headers = new_headers(cx, list, Guard::Immutable);
    let signal = new_signal(cx);
    let mut original = req.clone();
    let body = std::mem::take(&mut original.body);
    let navigates = req.mode == Mode::Navigate;
    cx.alloc(
        Iface::Request,
        Slot::Request(Box::new(RequestData {
            method: req.method.clone(),
            url: req.url.clone(),
            headers,
            body: if body.is_empty() {
                Body::Null
            } else {
                Body::bytes(body)
            },
            mode: req.mode,
            credentials: req.credentials,
            redirect: if navigates {
                Redirect::Manual
            } else {
                req.redirect
            },
            referrer: match (&req.referrer, &req.client) {
                (Some(u), _) => Referrer::Url(u.clone()),
                (None, Some(c)) => Referrer::Url(c.url.clone()),
                _ => Referrer::Nobody,
            },
            referrer_policy: req.pass.referrer,
            cache: req.cache,
            integrity: req.pass.integrity.clone().unwrap_or_default(),
            keepalive: req.dest == Dest::Beacon,
            signal,
            resolver: None,
            original: Some(Box::new(original)),
        })),
    )
}

/// Whether nobody waits for this answer any more: its `fetch` was aborted, its
/// `XMLHttpRequest` aborted, reopened or timed out.
pub(crate) fn dropped(realm: &Realm, done: &Done) -> bool {
    let st = realm.st.borrow();
    match done {
        Done::Fetch { signal, .. } => {
            matches!(st.slot(*signal), Some(Slot::Signal(d)) if d.aborted)
        }
        Done::Xhr { id, generation } => {
            !matches!(st.slot(*id), Some(Slot::Xhr(x)) if x.generation == *generation)
        }
        Done::Service(..) => false,
    }
}

/// Drops the realm's requests whose completion `of` names, sent or not: an answer still on
/// its way holds nothing up and is not looked at.
fn cancel_requests(cx: &Cx<'_, '_, '_>, of: impl Fn(&Done) -> bool) {
    let realm = cx.realm.id;
    let gone = |p: &Pending| p.realm == realm && of(&p.done);
    let mut idle = Vec::new();
    {
        let mut sh = cx.realm.shared.borrow_mut();
        sh.requests.retain(|p| !gone(p));
        sh.mail
            .retain(|_, m| !matches!(m, Mail::Answer(p) if gone(p)));
        sh.waiting.retain(|ticket, jobs| {
            jobs.retain(|j| !matches!(j, Parked::Request(p) if gone(p)));
            if jobs.is_empty() {
                idle.push(*ticket);
            }
            !jobs.is_empty()
        });
    }
    if !idle.is_empty() {
        let net = cx.realm.st.borrow().net.clone();
        net.borrow_mut().abandon(&idle);
    }
}

/// Queues a request for the event loop.
fn queue(cx: &Cx<'_, '_, '_>, req: FetchRequest, done: Done) {
    // Answered now: the script may revoke a `blob:` address right after.
    let answer = {
        let net = cx.realm.st.borrow().net.clone();
        let net = net.borrow();
        match net.object(req.url.as_str()) {
            Some(o) if o.revoked.get() => Some(Err(FetchError::Cors("no such blob: URL".into()))),
            _ => net.inline(&req),
        }
    };
    cx.realm.shared.borrow_mut().requests.push_back(Pending {
        realm: cx.realm.id,
        req,
        arrived: false,
        again: false,
        answer,
        done,
    });
}

/// Runs a request's completion task.
pub(crate) fn complete(
    cx: &mut Cx<'_, '_, '_>,
    done: Done,
    result: Result<Fetched, FetchError>,
) -> R<()> {
    match done {
        Done::Fetch { resolver, signal } => {
            slot_mut(cx, signal, |s| match s {
                Slot::Signal(d) => {
                    d.fetches.retain(|f| *f != resolver);
                    Some(())
                }
                _ => None,
            })?;
            // The response is the fetching world's object.
            let r = v8::Local::new(cx.scope, &resolver);
            let world = cx.world_of_object(r.into());
            cx.in_world(world, |cx| match result {
                Ok(f) => {
                    let o = response_obj(cx, f);
                    let w = cx.wrap(o);
                    settle_promise(cx, &resolver, Ok(w.into()));
                }
                Err(_) => {
                    // The reason is in the request log; scripts see only a network error.
                    let e = type_error(cx, "Failed to fetch");
                    settle_promise(cx, &resolver, Err(e));
                }
            });
            Ok(())
        }
        Done::Xhr { id, generation } => xml_http_request::finish(cx, id, generation, result),
        Done::Service(id, import) => {
            super::service_workers::arrived(cx, id, import, result);
            Ok(())
        }
    }
}

/// Most requests one document makes in a step (`fetch`, XHR): past it they fail as network
/// errors and one page error says why.
pub const MAX_REQUESTS: u32 = 10_000;

/// Counts a request of the document: whether it may be made.
pub(crate) fn count_request(cx: &mut Cx<'_, '_, '_>) -> bool {
    let n = {
        let mut st = cx.st();
        st.requests_made = st.requests_made.saturating_add(1);
        st.requests_made
    };
    if n <= MAX_REQUESTS {
        return true;
    }
    crate::dom::internals::refuse(
        cx,
        "requests",
        format!("this document made {MAX_REQUESTS} requests in one step; further ones fail"),
    );
    false
}

/// `fetch()`.
pub(crate) fn fetch(cx: &mut Cx<'_, '_, '_>, input: Value, init: RequestInit) -> R<Value> {
    let mut data = match request_data(cx, &input, init) {
        Ok(d) => d,
        Err(e) => return settled(cx, Err(e)),
    };
    if let Some(reason) = signal_aborted(cx, data.signal) {
        let r = cx.local(&reason);
        return settled(cx, Err(Error::Thrown(cx.keep(r))));
    }
    if !count_request(cx) {
        return settled(cx, Err(Error::Type("Failed to fetch".into())));
    }
    let (resolver, p) = promise(cx)?;
    slot_mut(cx, data.signal, |s| match s {
        Slot::Signal(d) => {
            d.fetches.push(resolver.clone());
            Some(())
        }
        _ => None,
    })?;
    data.resolver = Some(resolver.clone());
    let stream = match &data.body {
        Body::Stream(s) => Some(s.clone()),
        _ => None,
    };
    let id = cx
        .alloc(Iface::Request, Slot::Request(Box::new(data)))
        .slab()?;
    match stream {
        Some(s) => bodies::upload(cx, id, &s)?,
        None => send(cx, id, resolver)?,
    }
    Ok(p)
}

/// `host.beacon(on)`: whether the `fetch()` that follows is one of `navigator.sendBeacon()`.
pub(crate) fn beacon(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    cv::call(scope, &args, &mut rv, |cx, args| {
        let on = args.get(0).is_true();
        cx.st().beacon = on;
        cx.ret(())
    });
}

/// Queues the request `id` (a `Request`'s slab id, its body no stream) of the `fetch()` that
/// `resolver` belongs to.
pub(super) fn send(
    cx: &mut Cx<'_, '_, '_>,
    id: u32,
    resolver: v8::Global<v8::PromiseResolver>,
) -> R<()> {
    let mut data = slot_mut(cx, id, |s| match s {
        Slot::Request(r) => {
            let body = r.body.take();
            let mut r = (**r).clone();
            r.body = body;
            Some(r)
        }
        _ => None,
    })?;
    if signal_aborted(cx, data.signal).is_some() {
        return Ok(());
    }
    let body = match data.body.take() {
        Body::Bytes(b) => std::rc::Rc::try_unwrap(b).unwrap_or_else(|b| (*b).clone()),
        _ => Vec::new(),
    };
    let signal = data.signal;
    if let Some(mut req) = data.original {
        // The worker's own policies hold for what it sends on, too.
        let own = cx.st().client.policies.clone();
        let refused = own.request(req.dest, &req.url, &req.url, &req.pass);
        if !refused.is_empty() {
            refused.into_iter().for_each(|v| own.refuse(v));
            let e = type_error(cx, "Failed to fetch");
            settle_promise(cx, &resolver, Err(e));
            return Ok(());
        }
        req.body = body;
        req.credentials = data.credentials;
        req.again = true;
        queue(cx, *req, Done::Fetch { resolver, signal });
        return Ok(());
    }
    let client = cx.realm.st.borrow().client.clone();
    let dest = if cx.st().beacon {
        Dest::Beacon
    } else {
        Dest::Fetch
    };
    let req = FetchRequest {
        headers: header_list(cx, data.headers),
        method: data.method,
        url: data.url,
        body,
        dest,
        mode: data.mode,
        credentials: data.credentials,
        redirect: data.redirect,
        max_redirects: 20,
        client: Some(client),
        pass: Pass {
            referrer: match data.referrer {
                Referrer::Nobody => Some(ReferrerPolicy::NoReferrer),
                _ => data.referrer_policy,
            },
            integrity: (!data.integrity.is_empty()).then_some(data.integrity),
            ..Pass::default()
        },
        form: None,
        referrer: match data.referrer {
            Referrer::Url(u) => Some(u),
            _ => None,
        },
        by_user: false,
        again: false,
        cache: data.cache,
    };
    queue(cx, req, Done::Fetch { resolver, signal });
    Ok(())
}

/// `Headers`.
pub mod headers {
    use super::*;

    fn with<T>(cx: &Cx<'_, '_, '_>, this: Obj, f: impl FnOnce(&mut HeaderList) -> R<T>) -> R<T> {
        let id = this.slab()?;
        let mut st = cx.realm.st.borrow_mut();
        match st.slot_mut(id) {
            Some(Slot::Headers(h)) => f(h),
            _ => Err(illegal()),
        }
    }

    pub fn constructor(cx: &mut Cx<'_, '_, '_>, init: Option<Value>) -> R<Obj> {
        let list = match &init {
            Some(v) => header_init(cx, v)?,
            None => Vec::new(),
        };
        Ok(cx.alloc(
            Iface::Headers,
            Slot::Headers(HeaderList {
                list,
                guard: Guard::None,
            }),
        ))
    }

    pub fn append(cx: &mut Cx<'_, '_, '_>, this: Obj, name: String, value: String) -> R<()> {
        let (n, v) = (header_name(&name)?, normalize_value(&value)?);
        with(cx, this, |h| {
            if !ignored(h.guard, &n, &v)? {
                h.list.push((n, v));
            }
            Ok(())
        })
    }

    pub fn delete(cx: &mut Cx<'_, '_, '_>, this: Obj, name: String) -> R<()> {
        let n = header_name(&name)?;
        with(cx, this, |h| {
            if !ignored(h.guard, &n, "")? {
                h.list.retain(|(k, _)| *k != n);
            }
            Ok(())
        })
    }

    pub fn get(cx: &mut Cx<'_, '_, '_>, this: Obj, name: String) -> R<Option<String>> {
        let n = header_name(&name)?;
        with(cx, this, |h| {
            let vals: Vec<&str> = h
                .list
                .iter()
                .filter(|(k, _)| *k == n)
                .map(|(_, v)| v.as_str())
                .collect();
            Ok((!vals.is_empty()).then(|| vals.join(", ")))
        })
    }

    pub fn get_set_cookie(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Vec<String>> {
        with(cx, this, |h| {
            Ok(h.list
                .iter()
                .filter(|(k, _)| k == "set-cookie")
                .map(|(_, v)| v.clone())
                .collect())
        })
    }

    pub fn has(cx: &mut Cx<'_, '_, '_>, this: Obj, name: String) -> R<bool> {
        let n = header_name(&name)?;
        with(cx, this, |h| Ok(h.list.iter().any(|(k, _)| *k == n)))
    }

    pub fn set(cx: &mut Cx<'_, '_, '_>, this: Obj, name: String, value: String) -> R<()> {
        let (n, v) = (header_name(&name)?, normalize_value(&value)?);
        with(cx, this, |h| {
            if ignored(h.guard, &n, &v)? {
                return Ok(());
            }
            match h.list.iter().position(|(k, _)| *k == n) {
                Some(i) => {
                    h.list[i].1 = v;
                    let mut j = i + 1;
                    while j < h.list.len() {
                        if h.list[j].0 == n {
                            h.list.remove(j);
                        } else {
                            j += 1;
                        }
                    }
                }
                None => h.list.push((n, v)),
            }
            Ok(())
        })
    }

    /// Sorted by name, values of a name combined (`Set-Cookie` kept apart).
    fn pairs(cx: &Cx<'_, '_, '_>, this: Obj) -> R<Vec<(String, String)>> {
        with(cx, this, |h| {
            let mut names: Vec<&String> = h.list.iter().map(|(k, _)| k).collect();
            names.sort();
            names.dedup();
            let mut out = Vec::new();
            for n in names {
                let vals = h
                    .list
                    .iter()
                    .filter(|(k, _)| k == n)
                    .map(|(_, v)| v.clone());
                if n == "set-cookie" {
                    out.extend(vals.map(|v| (n.clone(), v)));
                } else {
                    out.push((n.clone(), vals.collect::<Vec<_>>().join(", ")));
                }
            }
            Ok(out)
        })
    }

    /// The entry at `i` of [`pairs`].
    pub(crate) fn pair(cx: &mut Cx<'_, '_, '_>, this: Obj, i: usize) -> R<Option<(String, Out)>> {
        let e = pairs(cx, this)?.into_iter().nth(i);
        Ok(e.map(|(k, v)| (k, Out::Str(v))))
    }
}

/// `Request`.
pub mod request {
    use super::*;

    fn get<T>(cx: &Cx<'_, '_, '_>, this: Obj, f: impl FnOnce(&RequestData) -> T) -> R<T> {
        slot(cx, this.slab()?, |s| match s {
            Slot::Request(r) => Some(f(r)),
            _ => None,
        })
    }

    pub fn constructor(cx: &mut Cx<'_, '_, '_>, input: Value, init: RequestInit) -> R<Obj> {
        let data = request_data(cx, &input, init)?;
        Ok(cx.alloc(Iface::Request, Slot::Request(Box::new(data))))
    }

    pub fn get_method(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        get(cx, this, |r| r.method.clone())
    }

    pub fn get_url(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        get(cx, this, |r| r.url.to_string())
    }

    pub fn get_headers(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        get(cx, this, |r| Obj::Slab(r.headers))
    }

    pub fn get_destination(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        get(cx, this, |r| {
            match r.original.as_ref().map(|o| o.dest) {
                Some(Dest::Frame) => "iframe",
                Some(
                    d @ (Dest::Document | Dest::Script | Dest::Style | Dest::Image | Dest::Worker),
                ) => d.as_str(),
                _ => "",
            }
            .into()
        })
    }

    pub fn get_referrer(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        get(cx, this, |r| match &r.referrer {
            Referrer::Client => "about:client".into(),
            Referrer::Nobody => String::new(),
            Referrer::Url(u) => u.to_string(),
        })
    }

    pub fn get_referrer_policy(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        get(cx, this, |r| {
            r.referrer_policy.map_or("", ReferrerPolicy::as_str).into()
        })
    }

    pub fn get_mode(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        get(cx, this, |r| {
            match r.mode {
                Mode::Navigate => "navigate",
                Mode::SameOrigin => "same-origin",
                Mode::Cors => "cors",
                Mode::NoCors => "no-cors",
            }
            .into()
        })
    }

    pub fn get_credentials(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        get(cx, this, |r| {
            match r.credentials {
                Credentials::Omit => "omit",
                Credentials::SameOrigin => "same-origin",
                Credentials::Include => "include",
            }
            .into()
        })
    }

    pub fn get_cache(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        get(cx, this, |r| r.cache.as_str().into())
    }

    pub fn get_integrity(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        get(cx, this, |r| r.integrity.clone())
    }

    pub fn get_keepalive(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        get(cx, this, |r| r.keepalive)
    }

    /// A page that is loaded again is asked of its site, not of its worker.
    pub fn get_is_reload_navigation(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        get(cx, this, |_| false)
    }

    pub fn get_is_history_navigation(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        get(cx, this, |_| false)
    }

    pub fn get_redirect(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        get(cx, this, |r| {
            match r.redirect {
                Redirect::Follow => "follow",
                Redirect::Error => "error",
                Redirect::Manual => "manual",
            }
            .into()
        })
    }

    pub fn get_signal(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        get(cx, this, |r| Obj::Slab(r.signal))
    }

    pub fn clone(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        let body = bodies::copy(cx, this, "Request")?;
        let mut r = get(cx, this, Clone::clone)?;
        r.body = body;
        let list = header_list(cx, r.headers);
        r.headers = new_headers(cx, list, Guard::Request);
        Ok(cx.alloc(Iface::Request, Slot::Request(Box::new(r))))
    }
}

/// `Response`.
pub mod response {
    use super::*;

    fn get<T>(cx: &Cx<'_, '_, '_>, this: Obj, f: impl FnOnce(&ResponseData) -> T) -> R<T> {
        slot(cx, this.slab()?, |s| match s {
            Slot::Response(r) => Some(f(r)),
            _ => None,
        })
    }

    fn make(
        cx: &mut Cx<'_, '_, '_>,
        body: Body,
        content_type: Option<String>,
        init: &ResponseInit,
    ) -> R<Obj> {
        if !(200..=599).contains(&init.status) {
            return Err(Error::Range(format!(
                "The status provided ({}) is outside the range [200, 599].",
                init.status
            )));
        }
        if body.some() && null_body(init.status) {
            return Err(Error::Type(
                "Response with null body status cannot have body".into(),
            ));
        }
        let mut list = match &init.headers {
            Some(h) => header_init(cx, h)?,
            None => Vec::new(),
        };
        if let Some(ct) = content_type
            && !list.iter().any(|(k, _)| k == "content-type")
        {
            list.push(("content-type".into(), ct));
        }
        let headers = new_headers(cx, list, Guard::Response);
        Ok(cx.alloc(
            Iface::Response,
            Slot::Response(Box::new(ResponseData {
                kind: "default",
                url: String::new(),
                redirected: false,
                status: init.status,
                status_text: init.status_text.clone(),
                headers,
                body,
                hidden: None,
                kept: None,
            })),
        ))
    }

    pub fn constructor(cx: &mut Cx<'_, '_, '_>, body: Option<Value>, init: ResponseInit) -> R<Obj> {
        let (body, ct) = match &body {
            Some(b) => {
                let v = cx.local(b);
                bodies::init(cx, v)?
            }
            None => (Body::Null, None),
        };
        make(cx, body, ct, &init)
    }

    pub fn error(cx: &mut Cx<'_, '_, '_>) -> R<Obj> {
        let headers = new_headers(cx, Vec::new(), Guard::Immutable);
        Ok(cx.alloc(
            Iface::Response,
            Slot::Response(Box::new(ResponseData {
                kind: "error",
                url: String::new(),
                redirected: false,
                status: 0,
                status_text: String::new(),
                headers,
                body: Body::Null,
                hidden: None,
                kept: None,
            })),
        ))
    }

    pub fn redirect(cx: &mut Cx<'_, '_, '_>, url: String, status: u16) -> R<Obj> {
        let u = parse_url(cx, &url)
            .ok_or_else(|| Error::Type(format!("Failed to parse URL from {url}")))?;
        if !matches!(status, 301 | 302 | 303 | 307 | 308) {
            return Err(Error::Range(format!("Invalid status code {status}")));
        }
        let headers = new_headers(
            cx,
            vec![("location".into(), u.to_string())],
            Guard::Immutable,
        );
        Ok(cx.alloc(
            Iface::Response,
            Slot::Response(Box::new(ResponseData {
                kind: "default",
                url: String::new(),
                redirected: false,
                status,
                status_text: String::new(),
                headers,
                body: Body::Null,
                hidden: None,
                kept: None,
            })),
        ))
    }

    pub fn json(cx: &mut Cx<'_, '_, '_>, data: Value, init: ResponseInit) -> R<Obj> {
        let v = cx.local(&data);
        let s = v8::json::stringify(cx.scope, v)
            .ok_or_else(|| Error::Type("The data is not JSON-serializable".into()))?;
        let s = s.to_rust_string_lossy(cx.scope);
        make(
            cx,
            Body::bytes(s.into_bytes()),
            Some("application/json".into()),
            &init,
        )
    }

    pub fn get_type_(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        get(cx, this, |r| r.kind.to_string())
    }

    pub fn get_url(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        get(cx, this, |r| r.url.clone())
    }

    pub fn get_redirected(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        get(cx, this, |r| r.redirected)
    }

    pub fn get_status(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<u16> {
        get(cx, this, |r| r.status)
    }

    pub fn get_ok(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        get(cx, this, |r| (200..300).contains(&r.status))
    }

    pub fn get_status_text(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        get(cx, this, |r| r.status_text.clone())
    }

    pub fn get_headers(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        get(cx, this, |r| Obj::Slab(r.headers))
    }

    pub fn clone(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        let body = bodies::copy(cx, this, "Response")?;
        let mut r = get(cx, this, Clone::clone)?;
        r.body = body;
        let guard = slot(cx, r.headers, |s| match s {
            Slot::Headers(h) => Some(h.guard),
            _ => None,
        })?;
        let list = header_list(cx, r.headers);
        r.headers = new_headers(cx, list, guard);
        Ok(cx.alloc(Iface::Response, Slot::Response(Box::new(r))))
    }
}

/// Aborts a signal with an `AbortError` (a tool execution the caller abandoned).
pub(crate) fn abort(cx: &mut Cx<'_, '_, '_>, signal: u32) -> R<()> {
    let r = dom_exception(cx, "AbortError", "the tool call was cancelled");
    signal_abort(cx, signal, r)
}

/// Ties a listener of `t` to a signal: aborting it sets `removed` and removes the listener.
pub(super) fn follow(
    cx: &Cx<'_, '_, '_>,
    signal: Obj,
    t: Target,
    removed: std::rc::Rc<std::cell::Cell<bool>>,
) -> R<()> {
    slot_mut(cx, signal.slab()?, |s| match s {
        Slot::Signal(d) => {
            // Forget those already gone, now and then.
            if d.listeners.len().is_power_of_two() {
                d.listeners.retain(|(_, r)| !r.get());
            }
            d.listeners.push((t, removed));
            Some(())
        }
        _ => None,
    })
}

/// Aborts a signal and the signals that follow it: all are aborted before any script hears
/// of it, then each rejects its fetches and fires `abort`.
fn signal_abort(cx: &mut Cx<'_, '_, '_>, id: u32, reason: v8::Local<'_, v8::Value>) -> R<()> {
    let kept = cx.keep(reason);
    let mut aborted = Vec::new();
    let mut follow = std::collections::VecDeque::from([id]);
    while let Some(s) = follow.pop_front() {
        let held = slot_mut(cx, s, |x| match x {
            Slot::Signal(d) if !d.aborted => {
                d.aborted = true;
                d.reason = Some(kept.clone());
                follow.extend(std::mem::take(&mut d.dependents));
                Some(Some((
                    std::mem::take(&mut d.fetches),
                    std::mem::take(&mut d.listeners),
                )))
            }
            Slot::Signal(_) => Some(None),
            _ => None,
        })?;
        if let Some(held) = held {
            aborted.push((s, held));
        }
    }
    for (s, (fetches, listeners)) in aborted {
        for (t, removed) in listeners {
            removed.set(true);
            if let Some(list) = cx.st().listeners.get_mut(&t) {
                list.retain(|l| !l.removed.get());
            }
        }
        if !fetches.is_empty() {
            cancel_requests(
                cx,
                |d| matches!(d, Done::Fetch { signal, .. } if *signal == s),
            );
        }
        for f in &fetches {
            let r = cx.local(&kept);
            settle_promise(cx, f, Err(r));
        }
        event_target::fire(cx, Target::Object(s), "abort", false, false)?;
        // Aborting a registerTool signal unregisters its tools; an execute signal cancels.
        super::webmcp::signal_aborted(cx, s)?;
    }
    Ok(())
}

/// `AbortController`.
pub mod abort_controller {
    use super::*;

    pub fn constructor(cx: &mut Cx<'_, '_, '_>) -> R<Obj> {
        let s = new_signal(cx);
        Ok(cx.alloc(Iface::AbortController, Slot::Controller(s)))
    }

    pub fn get_signal(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        slot(cx, this.slab()?, |s| match s {
            Slot::Controller(id) => Some(Obj::Slab(*id)),
            _ => None,
        })
    }

    pub fn abort(cx: &mut Cx<'_, '_, '_>, this: Obj, reason: Option<Value>) -> R<()> {
        let Obj::Slab(id) = get_signal(cx, this)? else {
            return Err(illegal());
        };
        let r = match &reason {
            Some(v) if !cx.local(v).is_undefined() => cx.local(v),
            _ => dom_exception(cx, "AbortError", "signal is aborted without reason"),
        };
        signal_abort(cx, id, r)
    }
}

/// Runs `cb` in `ms`; the timer's id.
fn schedule(cx: &Cx<'_, '_, '_>, cb: Value, ms: f64) -> u32 {
    let realm = cx.realm.id;
    cx.realm.shared.borrow_mut().schedule(
        Timer {
            id: 0,
            realm,
            cb,
            args: Vec::new(),
            interval: None,
            frame: false,
            idle: false,
            caused: false,
            nesting: 0,
        },
        ms,
    )
}

fn timeout_fired(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    cv::call(scope, &args, &mut rv, |cx, args| {
        let id = args.data().uint32_value(cx.scope).unwrap_or(u32::MAX);
        let reason = dom_exception(cx, "TimeoutError", "signal timed out");
        signal_abort(cx, id, reason)?;
        cx.ret(())
    });
}

/// `AbortSignal`.
pub mod abort_signal {
    use super::*;

    fn get<T>(cx: &Cx<'_, '_, '_>, this: Obj, f: impl FnOnce(&SignalData) -> T) -> R<T> {
        slot(cx, this.slab()?, |s| match s {
            Slot::Signal(d) => Some(f(d)),
            _ => None,
        })
    }

    pub fn abort(cx: &mut Cx<'_, '_, '_>, reason: Option<Value>) -> R<Obj> {
        let id = new_signal(cx);
        let r = match &reason {
            Some(v) if !cx.local(v).is_undefined() => cx.local(v),
            _ => dom_exception(cx, "AbortError", "signal is aborted without reason"),
        };
        signal_abort(cx, id, r)?;
        Ok(Obj::Slab(id))
    }

    pub fn timeout(cx: &mut Cx<'_, '_, '_>, ms: u64) -> R<Obj> {
        let id = new_signal(cx);
        let data = v8::Integer::new_from_unsigned(cx.scope, id);
        let f = v8::Function::builder(timeout_fired)
            .data(data.into())
            .build(cx.scope)
            .ok_or(Error::Terminated)?;
        let cb = cx.keep(f.into());
        schedule(cx, cb, ms as f64);
        Ok(Obj::Slab(id))
    }

    pub fn any(cx: &mut Cx<'_, '_, '_>, signals: Vec<Obj>) -> R<Obj> {
        let id = new_signal(cx);
        let sources: Vec<u32> = signals.iter().map(|s| s.slab()).collect::<R<_>>()?;
        for &sid in &sources {
            if let Some(reason) = signal_aborted(cx, sid) {
                let r = cx.local(&reason);
                signal_abort(cx, id, r)?;
                return Ok(Obj::Slab(id));
            }
        }
        for sid in sources {
            slot_mut(cx, sid, |s| match s {
                Slot::Signal(d) => {
                    d.dependents.push(id);
                    Some(())
                }
                _ => None,
            })?;
        }
        Ok(Obj::Slab(id))
    }

    pub fn get_aborted(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        get(cx, this, |d| d.aborted)
    }

    pub fn get_reason(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Value> {
        match get(cx, this, |d| d.reason.clone())? {
            Some(r) => Ok(r),
            None => Ok(cv::undefined(cx)),
        }
    }

    pub fn throw_if_aborted(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<()> {
        match get(cx, this, |d| d.reason.clone())? {
            Some(r) => Err(Error::Thrown(r)),
            None => Ok(()),
        }
    }
}

/// Fires a `ProgressEvent` at a non-node event target (an XHR, a `FileReader`).
pub(crate) fn progress_event_at(
    cx: &mut Cx<'_, '_, '_>,
    id: u32,
    ty: &str,
    loaded: f64,
    total: f64,
) -> R<()> {
    progress(cx, id, ty, loaded, total)
}

fn progress(cx: &mut Cx<'_, '_, '_>, id: u32, ty: &str, loaded: f64, total: f64) -> R<()> {
    let now = {
        let sh = cx.realm.shared.borrow();
        sh.now - sh.origin
    };
    let data = EventData {
        ty: ty.into(),
        initialized: true,
        trusted: true,
        time: now,
        progress: (total > 0.0, loaded, total),
        ..EventData::default()
    };
    let e = cx.alloc(Iface::ProgressEvent, Slot::Event(Box::new(data)));
    event_target::dispatch(cx, Target::Object(id), e).map(|_| ())
}

/// `ProgressEvent`.
pub mod progress_event {
    use super::*;

    fn get<T>(cx: &Cx<'_, '_, '_>, this: Obj, f: impl FnOnce(&EventData) -> T) -> R<T> {
        slot(cx, this.slab()?, |s| match s {
            Slot::Event(e) => Some(f(e)),
            _ => None,
        })
    }

    pub fn constructor(cx: &mut Cx<'_, '_, '_>, ty: String, init: ProgressEventInit) -> R<Obj> {
        let now = {
            let sh = cx.realm.shared.borrow();
            sh.now - sh.origin
        };
        Ok(cx.alloc(
            Iface::ProgressEvent,
            Slot::Event(Box::new(EventData {
                ty,
                bubbles: init.bubbles,
                cancelable: init.cancelable,
                composed: init.composed,
                initialized: true,
                time: now,
                progress: (init.length_computable, init.loaded, init.total),
                ..EventData::default()
            })),
        ))
    }

    pub fn get_length_computable(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        get(cx, this, |e| e.progress.0)
    }

    pub fn get_loaded(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        get(cx, this, |e| e.progress.1)
    }

    pub fn get_total(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        get(cx, this, |e| e.progress.2)
    }
}

/// `XMLHttpRequest`.
pub mod xml_http_request {
    use super::*;

    fn with<T>(cx: &Cx<'_, '_, '_>, this: Obj, f: impl FnOnce(&mut XhrData) -> R<T>) -> R<T> {
        with_id(cx, this.slab()?, f)
    }

    fn with_id<T>(cx: &Cx<'_, '_, '_>, id: u32, f: impl FnOnce(&mut XhrData) -> R<T>) -> R<T> {
        let mut st = cx.realm.st.borrow_mut();
        match st.slot_mut(id) {
            Some(Slot::Xhr(x)) => f(x),
            _ => Err(illegal()),
        }
    }

    fn of_document(cx: &Cx<'_, '_, '_>) -> bool {
        cx.realm.worker.is_none()
    }

    /// A document that waits for its answer has neither `timeout` nor `responseType`.
    fn waits() -> Error {
        Error::dom(
            "InvalidAccessError",
            "Synchronous requests from a document must not set a timeout or a response type.",
        )
    }

    fn state_change(cx: &mut Cx<'_, '_, '_>, id: u32, state: u16) -> R<()> {
        with_id(cx, id, |x| {
            x.state = state;
            Ok(())
        })?;
        event_target::fire(cx, Target::Object(id), "readystatechange", false, false).map(|_| ())
    }

    /// Ends the request in flight, if any: its answer and its timer find nothing to do.
    fn stop(cx: &Cx<'_, '_, '_>, id: u32) -> R<()> {
        let timer = with_id(cx, id, |x| {
            x.generation += 1;
            Ok(x.in_flight.take())
        })?;
        if let Some((_, timer)) = timer {
            cancel_requests(cx, |d| matches!(d, Done::Xhr { id: x, .. } if *x == id));
            cx.realm.shared.borrow_mut().cancel(timer);
        }
        Ok(())
    }

    /// Starts the timer of `timeout` for the request in flight (again, when it changed).
    fn start_timer(cx: &mut Cx<'_, '_, '_>, id: u32) -> R<()> {
        let (generation, timeout, flight) =
            with_id(cx, id, |x| Ok((x.generation, x.timeout, x.in_flight)))?;
        let Some((sent, timer)) = flight else {
            return Ok(());
        };
        let left = {
            let mut sh = cx.realm.shared.borrow_mut();
            if timer != 0 {
                sh.cancel(timer);
            }
            (sent + f64::from(timeout) - sh.now).max(0.0)
        };
        let mut timer = 0;
        if timeout > 0 {
            let data = [id, generation].map(|n| v8::Integer::new_from_unsigned(cx.scope, n).into());
            let data = v8::Array::new_with_elements(cx.scope, &data);
            let f = v8::Function::builder(timed_out)
                .data(data.into())
                .build(cx.scope)
                .ok_or(Error::Terminated)?;
            let cb = cx.keep(f.into());
            timer = schedule(cx, cb, left);
        }
        with_id(cx, id, |x| {
            x.in_flight = Some((sent, timer));
            Ok(())
        })
    }

    fn timed_out(
        scope: &mut v8::PinScope,
        args: v8::FunctionCallbackArguments,
        mut rv: v8::ReturnValue,
    ) {
        cv::call(scope, &args, &mut rv, |cx, args| {
            let data = v8::Local::<v8::Array>::try_from(args.data()).map_err(|_| illegal())?;
            let [id, generation] = [0, 1].map(|i| {
                data.get_index(cx.scope, i)
                    .and_then(|v| v.uint32_value(cx.scope))
                    .unwrap_or(u32::MAX)
            });
            if with_id(cx, id, |x| Ok(x.generation == generation))? {
                stop(cx, id)?;
                fail(cx, id, "timeout")?;
            }
            cx.ret(())
        });
    }

    /// `upload` and the size of the body, if it waits for the end of its sending.
    fn sending(cx: &Cx<'_, '_, '_>, id: u32) -> R<Option<(u32, f64)>> {
        with_id(cx, id, |x| Ok(x.upload.zip(x.uploading.take())))
    }

    /// `upload`: who listens there hears how the body is sent.
    pub fn get_upload(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        if let Some(id) = with(cx, this, |x| Ok(x.upload))? {
            return Ok(Obj::Slab(id));
        }
        let made = cx.alloc(Iface::XMLHttpRequestUpload, Slot::Target);
        let id = made.slab()?;
        with(cx, this, |x| {
            x.upload = Some(id);
            Ok(made)
        })
    }

    /// The request ends without a response: `readystatechange`, `event`, `loadend`.
    fn fail(cx: &mut Cx<'_, '_, '_>, id: u32, event: &str) -> R<()> {
        with_id(cx, id, |x| {
            x.sent = false;
            x.response = None;
            x.failed = true;
            Ok(())
        })?;
        state_change(cx, id, 4)?;
        if let Some((upload, _)) = sending(cx, id)? {
            progress(cx, upload, event, 0.0, 0.0)?;
            progress(cx, upload, "loadend", 0.0, 0.0)?;
        }
        progress(cx, id, event, 0.0, 0.0)?;
        progress(cx, id, "loadend", 0.0, 0.0)
    }

    pub fn constructor(cx: &mut Cx<'_, '_, '_>) -> R<Obj> {
        Ok(cx.alloc(Iface::XMLHttpRequest, Slot::Xhr(Box::default())))
    }

    pub fn get_ready_state(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<u16> {
        with(cx, this, |x| Ok(x.state))
    }

    pub fn open(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        method: String,
        url: String,
        is_async: Option<bool>,
        _user: Option<String>,
        _password: Option<String>,
    ) -> R<()> {
        let method = normalize_method(&method).map_err(|_| {
            Error::dom(
                "SyntaxError",
                format!("'{method}' is not a valid HTTP method."),
            )
        })?;
        let u = parse_url(cx, &url)
            .ok_or_else(|| Error::dom("SyntaxError", format!("Invalid URL {url:?}")))?;
        let sync = is_async == Some(false);
        if sync
            && of_document(cx)
            && with(cx, this, |x| {
                Ok(x.timeout > 0 || !x.response_type.is_empty())
            })?
        {
            return Err(waits());
        }
        let id = this.slab()?;
        stop(cx, id)?;
        with(cx, this, |x| {
            let keep = (
                x.response_type.clone(),
                x.with_credentials,
                x.timeout,
                x.mime.take(),
            );
            *x = XhrData {
                method,
                url: Some(u),
                response_type: keep.0,
                with_credentials: keep.1,
                timeout: keep.2,
                mime: keep.3,
                generation: x.generation,
                sync,
                upload: x.upload,
                ..XhrData::default()
            };
            Ok(())
        })?;
        state_change(cx, id, 1)
    }

    pub fn set_request_header(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        name: String,
        value: String,
    ) -> R<()> {
        let n = header_name(&name)
            .map_err(|_| Error::dom("SyntaxError", format!("Invalid header name {name:?}")))?;
        let v = normalize_value(&value)
            .map_err(|_| Error::dom("SyntaxError", "Invalid header value"))?;
        with(cx, this, |x| {
            if x.state != 1 || x.sent {
                return Err(Error::dom(
                    "InvalidStateError",
                    "The object's state must be OPENED.",
                ));
            }
            if pageon_net::forbidden_request_header(&n, &v) {
                return Ok(());
            }
            match x.headers.iter_mut().find(|(k, _)| *k == n) {
                Some(h) => h.1 = format!("{}, {v}", h.1),
                None => x.headers.push((n, v)),
            }
            Ok(())
        })
    }

    pub fn get_timeout(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<u32> {
        with(cx, this, |x| Ok(x.timeout))
    }

    pub fn set_timeout(cx: &mut Cx<'_, '_, '_>, this: Obj, v: u32) -> R<()> {
        let doc = of_document(cx);
        with(cx, this, |x| {
            if doc && x.sync {
                return Err(waits());
            }
            x.timeout = v;
            Ok(())
        })?;
        start_timer(cx, this.slab()?)
    }

    pub fn get_with_credentials(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        with(cx, this, |x| Ok(x.with_credentials))
    }

    pub fn set_with_credentials(cx: &mut Cx<'_, '_, '_>, this: Obj, v: bool) -> R<()> {
        with(cx, this, |x| {
            if x.state > 1 || x.sent {
                return Err(Error::dom(
                    "InvalidStateError",
                    "The value may only be set before send().",
                ));
            }
            x.with_credentials = v;
            Ok(())
        })
    }

    pub fn send(cx: &mut Cx<'_, '_, '_>, this: Obj, body: Option<Value>) -> R<()> {
        let id = this.slab()?;
        let (method, url, mut headers, creds) = with(cx, this, |x| {
            if x.state != 1 || x.sent {
                return Err(Error::dom(
                    "InvalidStateError",
                    "The object's state must be OPENED.",
                ));
            }
            x.sent = true;
            Ok((
                x.method.clone(),
                x.url.clone(),
                x.headers.clone(),
                x.with_credentials,
            ))
        })?;
        let url = url.ok_or_else(illegal)?;
        if with(cx, this, |x| Ok(x.sync))? && cx.st().leaving {
            return Err(Error::dom(
                "NetworkError",
                "Failed to execute 'send' on 'XMLHttpRequest': a page that is left waits for no answer.",
            ));
        }
        if !with(cx, this, |x| Ok(x.sync))? && !count_request(cx) {
            return Err(Error::dom(
                "NetworkError",
                "Failed to execute 'send' on 'XMLHttpRequest': this document made too many requests.",
            ));
        }
        let mut bytes = Vec::new();
        if let Some(b) = &body
            && !matches!(method.as_str(), "GET" | "HEAD")
        {
            let v = cx.local(b);
            let (data, ct) = bodies::bytes_init(cx, v)?;
            bytes = data;
            if let Some(ct) = ct
                && !headers.iter().any(|(k, _)| k == "content-type")
            {
                headers.push(("content-type".into(), ct));
            }
        }
        let size = bytes.len() as f64;
        let client = cx.realm.st.borrow().client.clone();
        let req = FetchRequest {
            method,
            url,
            headers,
            body: bytes,
            dest: Dest::Xhr,
            mode: Mode::Cors,
            credentials: if creds {
                Credentials::Include
            } else {
                Credentials::SameOrigin
            },
            redirect: Redirect::Follow,
            max_redirects: 20,
            client: Some(client),
            pass: Pass::default(),
            form: None,
            referrer: None,
            by_user: false,
            again: false,
            cache: CacheMode::Default,
        };
        let now = cx.realm.shared.borrow().now;
        let generation = with(cx, this, |x| {
            x.in_flight = Some((now, 0));
            Ok(x.generation)
        })?;
        if with(cx, this, |x| Ok(x.sync))? {
            let result = crate::waited::fetch(cx, req);
            if result.is_err() {
                stop(cx, id)?;
                with(cx, this, |x| {
                    (x.state, x.sent, x.failed) = (4, false, true);
                    Ok(())
                })?;
                return Err(Error::dom(
                    "NetworkError",
                    "Failed to execute 'send' on 'XMLHttpRequest': Failed to load the resource.",
                ));
            }
            return finish(cx, id, generation, result);
        }
        queue(cx, req, Done::Xhr { id, generation });
        start_timer(cx, id)?;
        // Only who listens by now hears of the sending.
        let upload = with(cx, this, |x| Ok(x.upload))?.filter(|u| {
            let st = cx.st();
            let of = st.listeners.get(&Target::Object(*u));
            size > 0.0 && of.is_some_and(|l| !l.is_empty())
        });
        with(cx, this, |x| {
            x.uploading = upload.map(|_| size);
            Ok(())
        })?;
        progress(cx, id, "loadstart", 0.0, 0.0)?;
        match upload {
            Some(upload) => progress(cx, upload, "loadstart", 0.0, size),
            None => Ok(()),
        }
    }

    /// The completion task: `readystatechange` 2, 3 and 4, `progress`, `load`/`error`,
    /// `loadend`. A listener that aborts or reopens the request ends it.
    pub(crate) fn finish(
        cx: &mut Cx<'_, '_, '_>,
        id: u32,
        generation: u32,
        result: Result<Fetched, FetchError>,
    ) -> R<()> {
        let current = |cx: &Cx<'_, '_, '_>| with_id(cx, id, |x| Ok(x.generation == generation));
        if !current(cx)? {
            return Ok(());
        }
        let Ok(f) = result else {
            stop(cx, id)?;
            return fail(cx, id, "error");
        };
        if let Some((upload, size)) = sending(cx, id)? {
            for e in ["progress", "load", "loadend"] {
                progress(cx, upload, e, size, size)?;
            }
            if !current(cx)? {
                return Ok(());
            }
        }
        let len = f.body.len() as f64;
        with_id(cx, id, |x| {
            x.response = Some(f);
            Ok(())
        })?;
        let steps = [(2, &[][..]), (3, &["progress"]), (4, &["load", "loadend"])];
        let first = if with_id(cx, id, |x| Ok(x.sync))? {
            2
        } else {
            0
        };
        for (state, events) in steps.into_iter().skip(first) {
            if state == 4 {
                let timer = with_id(cx, id, |x| {
                    x.sent = false;
                    Ok(x.in_flight.take())
                })?;
                if let Some((_, timer)) = timer {
                    cx.realm.shared.borrow_mut().cancel(timer);
                }
            }
            state_change(cx, id, state)?;
            for e in events {
                if !current(cx)? {
                    return Ok(());
                }
                progress(cx, id, e, len, len)?;
            }
            if !current(cx)? {
                return Ok(());
            }
        }
        Ok(())
    }

    pub fn abort(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<()> {
        let id = this.slab()?;
        stop(cx, id)?;
        let active = with(cx, this, |x| {
            Ok((x.state == 1 && x.sent) || x.state == 2 || x.state == 3)
        })?;
        if active {
            fail(cx, id, "abort")?;
        }
        with(cx, this, |x| {
            if x.state == 4 {
                x.state = 0;
                x.response = None;
            }
            Ok(())
        })
    }

    pub fn get_response_url(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        with(cx, this, |x| {
            Ok(x.response
                .as_ref()
                .map(|f| f.url.to_string())
                .unwrap_or_default())
        })
    }

    pub fn get_status(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<u16> {
        with(cx, this, |x| {
            Ok(x.response.as_ref().map_or(0, |f| f.status))
        })
    }

    pub fn get_status_text(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        with(cx, this, |x| {
            Ok(x.response
                .as_ref()
                .map(|f| f.status_text.clone())
                .unwrap_or_default())
        })
    }

    pub fn get_response_header(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        name: String,
    ) -> R<Option<String>> {
        let n = name.to_ascii_lowercase();
        with(cx, this, |x| {
            let Some(f) = &x.response else {
                return Ok(None);
            };
            let vals: Vec<&str> = f
                .headers
                .iter()
                .filter(|(k, _)| *k == n)
                .map(|(_, v)| v.as_str())
                .collect();
            Ok((!vals.is_empty()).then(|| vals.join(", ")))
        })
    }

    pub fn get_all_response_headers(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        with(cx, this, |x| {
            let Some(f) = &x.response else {
                return Ok(String::new());
            };
            let mut names: Vec<&String> = f.headers.iter().map(|(k, _)| k).collect();
            names.sort();
            names.dedup();
            Ok(names
                .into_iter()
                .map(|n| {
                    let v: Vec<&str> = f
                        .headers
                        .iter()
                        .filter(|(k, _)| k == n)
                        .map(|(_, v)| v.as_str())
                        .collect();
                    format!("{n}: {}\r\n", v.join(", "))
                })
                .collect())
        })
    }

    pub fn override_mime_type(cx: &mut Cx<'_, '_, '_>, this: Obj, mime: String) -> R<()> {
        with(cx, this, |x| {
            x.mime = Some(mime);
            Ok(())
        })
    }

    pub fn get_response_type(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        with(cx, this, |x| Ok(x.response_type.clone()))
    }

    pub fn set_response_type(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        // An unknown value of the enumeration is ignored.
        if !matches!(
            v.as_str(),
            "" | "text" | "json" | "arraybuffer" | "blob" | "document"
        ) {
            return Ok(());
        }
        let doc = of_document(cx);
        with(cx, this, |x| {
            if doc && x.sync {
                return Err(waits());
            }
            if x.state >= 3 {
                return Err(Error::dom(
                    "InvalidStateError",
                    "The response type cannot be changed now.",
                ));
            }
            x.response_type = v;
            Ok(())
        })
    }

    pub fn get_response_text(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        with(cx, this, |x| {
            if !matches!(x.response_type.as_str(), "" | "text") {
                return Err(Error::dom(
                    "InvalidStateError",
                    "responseText is only available if responseType is '' or 'text'.",
                ));
            }
            Ok(match &x.response {
                Some(f) if x.state >= 3 => decoded(x, f),
                _ => String::new(),
            })
        })
    }

    pub fn get_response(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Value> {
        let (ty, state) = with(cx, this, |x| Ok((x.response_type.clone(), x.state)))?;
        if matches!(ty.as_str(), "" | "text") {
            let s = get_response_text(cx, this)?;
            return Ok(cv::string_value(cx, &s));
        }
        let body = with(cx, this, |x| {
            Ok(x.response.as_ref().map(|f| f.body.clone()))
        })?;
        match ty.as_str() {
            _ if state < 4 => Ok(cv::null(cx)),
            _ => Ok(object(cx, this, &ty, body)?.0),
        }
    }

    pub fn get_response_xml(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        let (ty, body, state) = with(cx, this, |x| {
            Ok((
                x.response_type.clone(),
                x.response.as_ref().map(|f| f.body.clone()),
                x.state,
            ))
        })?;
        if !matches!(ty.as_str(), "" | "document") {
            return Err(Error::dom(
                "InvalidStateError",
                "responseXML is only available if responseType is '' or 'document'.",
            ));
        }
        if state < 4 {
            return Ok(None);
        }
        Ok(object(cx, this, &ty, body)?.1)
    }

    /// The response as text, in the charset `overrideMimeType` or the response names.
    fn decoded(x: &XhrData, f: &Fetched) -> String {
        use pageon_dom::encoding::{charset_param, text};
        let own = x.mime.as_deref().and_then(charset_param);
        text(
            &f.body,
            own.or_else(|| charset_param(f.header("content-type")?)),
        )
    }

    /// The final MIME type: `overrideMimeType`, else the response's.
    fn mime(cx: &Cx<'_, '_, '_>, this: Obj) -> R<String> {
        with(cx, this, |x| {
            let header = x.response.as_ref().and_then(|f| f.header("content-type"));
            Ok(x.mime
                .as_deref()
                .or(header)
                .unwrap_or("text/xml")
                .to_ascii_lowercase())
        })
    }

    fn object(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        ty: &str,
        body: Option<Vec<u8>>,
    ) -> R<(Value, Option<Obj>)> {
        let Some(body) = body else {
            return Ok((cv::null(cx), None));
        };
        if let Some(v) = with(cx, this, |x| Ok(x.object.clone()))? {
            return Ok(v);
        }
        let mut document = None;
        let v = match ty {
            "json" => {
                let text = cx.str(&utf8(&body));
                let scope = &mut *cx.scope;
                v8::tc_scope!(let tc, scope);
                match v8::json::parse(tc, text) {
                    Some(v) => v8::Global::new(tc, v),
                    None => {
                        let n = v8::null(tc);
                        v8::Global::new(tc, v8::Local::<v8::Value>::from(n))
                    }
                }
            }
            "arraybuffer" => {
                let store = v8::ArrayBuffer::new_backing_store_from_vec(body).make_shared();
                let ab = v8::ArrayBuffer::with_backing_store(cx.scope, &store);
                cx.keep(ab.into())
            }
            "blob" => {
                let data = crate::dom::blobs::BlobData {
                    bytes: body.into(),
                    content_type: mime(cx, this)?,
                    file: None,
                };
                let o = crate::dom::blobs::wrap(cx, std::rc::Rc::new(data));
                let w = cx.wrap(o);
                cx.keep(w.into())
            }
            // A document: XML, or HTML when one was asked for.
            _ => {
                let mime = mime(cx, this)?;
                let essence = mime.split(';').next().unwrap_or_default().trim();
                let doc = if essence == "text/html" && ty == "document" {
                    crate::dom::basics::inert_document(cx, &utf8(&body))
                } else if matches!(essence, "text/xml" | "application/xml")
                    || essence.ends_with("+xml")
                {
                    let doc = crate::dom::xml::parse(cx, &utf8(&body), essence);
                    if crate::dom::xml::failed(&cx.dom(), doc) {
                        return Ok((cv::null(cx), None));
                    }
                    doc
                } else {
                    return Ok((cv::null(cx), None));
                };
                document = Some(Obj::Node(doc));
                let w = cx.wrap(Obj::Node(doc));
                cx.keep(w.into())
            }
        };
        let v = (v, document);
        with(cx, this, |x| {
            x.object = Some(v.clone());
            Ok(())
        })?;
        Ok(v)
    }
}
