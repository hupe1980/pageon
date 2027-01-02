//! Main fetch: egress policy, request headers, cookies, redirects, CORS and response tainting
//! over the HTTP cache.

use pageon_env::Begun;
use pageon_env::CacheUse;
use pageon_env::{Env, NetError, Request, private_host_of};
use url::Url;

use crate::cookie::Context;
use crate::{
    Block, Client, Credentials, Dest, FetchError, FetchRequest, Fetched, Kind, Mode, Net, Outcome,
    Redirect, RequestEntry, site,
};

/// Whether a page may not set this request header (Fetch's "forbidden request-header").
pub fn forbidden_request_header(name: &str, value: &str) -> bool {
    let n = name.to_ascii_lowercase();
    if matches!(
        n.as_str(),
        "x-http-method" | "x-http-method-override" | "x-method-override"
    ) {
        return value.split(',').any(|m| {
            let m = m.trim();
            ["CONNECT", "TRACE", "TRACK"]
                .iter()
                .any(|f| m.eq_ignore_ascii_case(f))
        });
    }
    n.starts_with("proxy-")
        || n.starts_with("sec-")
        || matches!(
            n.as_str(),
            "accept-charset"
                | "accept-encoding"
                | "access-control-request-headers"
                | "access-control-request-method"
                | "connection"
                | "content-length"
                | "cookie"
                | "cookie2"
                | "date"
                | "dnt"
                | "expect"
                | "host"
                | "keep-alive"
                | "origin"
                | "referer"
                | "set-cookie"
                | "te"
                | "trailer"
                | "transfer-encoding"
                | "upgrade"
                | "via"
        )
}

/// Whether a script may set this header on a `no-cors` request, which no preflight asks for.
pub fn no_cors_header(name: &str, value: &str) -> bool {
    safelisted(name, value)
}

/// Whether a request header is CORS-safelisted.
fn safelisted(name: &str, value: &str) -> bool {
    if value.len() > 128 {
        return false;
    }
    match name.to_ascii_lowercase().as_str() {
        "accept" => !value.bytes().any(unsafe_byte),
        "accept-language" | "content-language" => value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b" *,-.;=".contains(&b)),
        "content-type" => {
            if value.bytes().any(unsafe_byte) {
                return false;
            }
            let essence = value
                .split(';')
                .next()
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase();
            matches!(
                essence.as_str(),
                "application/x-www-form-urlencoded" | "multipart/form-data" | "text/plain"
            )
        }
        _ => false,
    }
}

fn unsafe_byte(b: u8) -> bool {
    (b < 0x20 && b != b'\t') || b"\"():<>?@[\\]{}\x7f".contains(&b)
}

fn simple_method(m: &str) -> bool {
    matches!(m, "GET" | "HEAD" | "POST")
}

/// The reason phrase for a status (HTTP/2 has none; this keeps `statusText` deterministic).
pub(crate) fn status_text(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        206 => "Partial Content",
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        304 => "Not Modified",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        410 => "Gone",
        422 => "Unprocessable Content",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "",
    }
}

/// The `Accept` header of a request for `dest`.
pub fn accept(dest: Dest) -> &'static str {
    match dest {
        Dest::Document | Dest::Frame => {
            "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"
        }
        Dest::Style => "text/css,*/*;q=0.1",
        Dest::Image => "image/jxl,image/avif,image/webp,image/apng,image/svg+xml,image/*,*/*;q=0.8",
        Dest::Script
        | Dest::Worker
        | Dest::ServiceWorker
        | Dest::Fetch
        | Dest::Xhr
        | Dest::Beacon
        | Dest::Robots
        | Dest::WebSocket => "*/*",
        Dest::EventSource => "text/event-stream",
    }
}

fn sec_dest(dest: Dest) -> &'static str {
    match dest {
        Dest::Document => "document",
        Dest::Frame => "iframe",
        Dest::Script => "script",
        Dest::Worker => "worker",
        Dest::ServiceWorker => "serviceworker",
        Dest::Style => "style",
        Dest::Image => "image",
        Dest::Fetch | Dest::Xhr | Dest::Beacon | Dest::Robots | Dest::EventSource => "empty",
        Dest::WebSocket => "websocket",
    }
}

fn sec_mode(mode: Mode) -> &'static str {
    match mode {
        Mode::Navigate => "navigate",
        Mode::SameOrigin => "same-origin",
        Mode::Cors => "cors",
        Mode::NoCors => "no-cors",
    }
}

/// `Sec-Fetch-Site` levels, worst last.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Relation {
    None,
    SameOrigin,
    SameSite,
    CrossSite,
}

fn relation(client: Option<&Client>, url: &Url) -> Relation {
    match client {
        None => Relation::None,
        // An opaque origin is a site of its own.
        Some(c) if c.opaque() => Relation::CrossSite,
        Some(c) if site::same_origin(&c.url, url) => Relation::SameOrigin,
        Some(c) if site::site(&c.url) == site::site(url) => Relation::SameSite,
        Some(_) => Relation::CrossSite,
    }
}

/// Why a script or style whose answer has these headers is not used, as the Fetch standard says.
/// A module's type is checked where the module is read, more strictly.
fn wrong_type(req: &FetchRequest, headers: &[(String, String)]) -> Option<Block> {
    let wanted = match req.dest {
        Dest::Script | Dest::Worker | Dest::ServiceWorker if req.mode != Mode::Cors => "script",
        Dest::Style => "style",
        _ => return None,
    };
    let of = |name: &str| {
        let mut all = headers.iter().filter(|(k, _)| k.eq_ignore_ascii_case(name));
        all.next().map_or("", |(_, v)| v.as_str())
    };
    let first = |v: &str, end: char| {
        let v = v.split(end).next().unwrap_or_default();
        v.trim().to_ascii_lowercase()
    };
    // Of several types, the last one that is a type counts.
    let mut types = headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .flat_map(|(_, v)| v.split(','))
        .map(|v| first(v, ';'));
    let mime = types
        .rfind(|t| t.contains('/') && t != "*/*")
        .unwrap_or_default();
    let nosniff = first(of("x-content-type-options"), ',') == "nosniff";
    let never = wanted == "script"
        && (mime == "text/csv"
            || ["audio/", "image/", "video/"]
                .iter()
                .any(|t| mime.starts_with(t)));
    let right = match wanted {
        "style" => mime == "text/css",
        _ => is_script(&mime),
    };
    (never || (nosniff && !right)).then_some(Block::Type {
        wanted,
        mime,
        nosniff: !never,
    })
}

/// Whether `mime` is one of the types of JavaScript.
fn is_script(mime: &str) -> bool {
    const OLD: [&str; 6] = ["1.0", "1.1", "1.2", "1.3", "1.4", "1.5"];
    let Some((kind, name)) = mime.split_once('/') else {
        return false;
    };
    let name = match (kind, name.strip_prefix("x-")) {
        (_, Some("javascript" | "ecmascript")) => return true,
        ("text", None) => name,
        ("application", None) => return matches!(name, "javascript" | "ecmascript"),
        _ => return false,
    };
    matches!(name, "javascript" | "ecmascript" | "jscript" | "livescript")
        || name
            .strip_prefix("javascript")
            .is_some_and(|v| OLD.contains(&v))
}

/// Whether a navigation to `url` tries https: first (Chrome's HTTPS-Upgrades): http: on the
/// default port to a public, unique host name; never an IP address, `localhost` or a
/// reserved name.
fn upgradable(url: &Url) -> bool {
    const LOCAL: [&str; 8] = [
        ".localhost",
        ".local",
        ".test",
        ".internal",
        ".example",
        ".invalid",
        ".home.arpa",
        ".lan",
    ];
    let Some(url::Host::Domain(host)) = url.host() else {
        return false;
    };
    url.scheme() == "http"
        && url.port().is_none()
        && host.contains('.')
        && !LOCAL.iter().any(|s| host.ends_with(s))
}

pub(crate) fn preconnect(
    net: &Net,
    env: &dyn Env,
    client: &Client,
    urls: impl IntoIterator<Item = Url>,
) {
    let own = client.url.origin().ascii_serialization();
    let mut seen: Vec<String> = Vec::new();
    for url in urls {
        if seen.len() >= crate::MAX_PRECONNECTS {
            break;
        }
        if !matches!(url.scheme(), "http" | "https") {
            continue;
        }
        let origin = url.origin().ascii_serialization();
        if origin == own || seen.contains(&origin) {
            continue;
        }
        let req = FetchRequest::subresource(url.clone(), Dest::Fetch, client.clone());
        if egress(net, &req, &url).is_err() {
            continue;
        }
        seen.push(origin);
        let mut hint = Request::get(url.as_str());
        hint.source = pageon_env::RequestSource {
            origin: own.clone(),
            frame: client.frame_id,
            generation: client.generation,
            destination: String::new(),
            site: client.top_site.clone(),
            ..pageon_env::RequestSource::default()
        };
        hint.allow_private = net.allow_private;
        hint.loopback_only = !net.allow_private && net.loopback.allows(&url);
        env.preconnect(&hint);
    }
}

/// The browser's rules for where a request may go. `from` is the previous URL of a redirect
/// chain (`None` for the first hop).
fn egress(net: &Net, req: &FetchRequest, url: &Url) -> Result<(), FetchError> {
    // A web page never reaches the disk: `file:` is for local pages and their own files.
    // (Redirects lead only to http and https.)
    if url.scheme() == "file"
        && req
            .client
            .as_ref()
            .is_some_and(|c| c.url.scheme() != "file")
    {
        return Err(FetchError::Blocked {
            url: url.to_string(),
            reason: Block::LocalFile,
        });
    }
    if !net.allow_private
        && !net.loopback.allows(url)
        && let Some(host) = private_host_of(url.as_str())
    {
        return Err(FetchError::Blocked {
            url: url.to_string(),
            reason: Block::PrivateNetwork(format!("private network address {host}")),
        });
    }
    if req.dest != Dest::Document
        && let Some(c) = &req.client
        && c.url.scheme() == "https"
        && url.scheme() == "http"
        && !site::trustworthy(url)
    {
        return Err(FetchError::Blocked {
            url: url.to_string(),
            reason: Block::MixedContent,
        });
    }
    Ok(())
}

/// The content security policies of the page that asks; `redirected` when `url` is a later hop.
/// What they refuse is kept for the page, unless this only looks (`tell`).
fn policy(req: &FetchRequest, url: &Url, redirected: bool, tell: bool) -> Result<(), FetchError> {
    let Some(c) = &req.client else { return Ok(()) };
    let asked = if redirected { &req.url } else { url };
    let form = req.form.as_ref();
    let mut by = form.unwrap_or(&c.policies);
    let mut refused = form.map_or_else(Vec::new, |p| p.form(url, asked));
    if refused.is_empty() {
        by = &c.policies;
        refused = by.request(req.dest, url, asked, &req.pass);
    }
    let Some(directive) = refused.first().map(|v| v.directive) else {
        return Ok(());
    };
    if tell {
        for v in refused {
            by.refuse(v);
        }
    }
    Err(FetchError::Blocked {
        // Where a redirect led is not the page's to know.
        url: asked.to_string(),
        reason: Block::Policy(directive),
    })
}

/// Refuses a top-level document that the site's robots.txt disallows for `pageon` (RFC 9309).
/// robots.txt is fetched once per origin per session, without cookies, and logged.
fn robots_check(
    run: &mut Run<'_>,
    url: &Url,
    entries: &mut Vec<RequestEntry>,
) -> Result<(), FetchError> {
    if !matches!(url.scheme(), "http" | "https") {
        return Ok(());
    }
    let origin = url.origin().ascii_serialization();
    if !run.net.robots_txt.contains_key(&origin) {
        let robots = fetch_robots(run, url, entries)?;
        run.net.robots_txt.insert(origin.clone(), robots);
    }
    let path = match url.query() {
        Some(q) => format!("{}?{q}", url.path()),
        None => url.path().to_string(),
    };
    match run
        .net
        .robots_txt
        .get(&origin)
        .and_then(|r| r.disallowed(&path))
    {
        Some(why) => Err(FetchError::Blocked {
            url: url.to_string(),
            reason: Block::Robots(format!("robots.txt disallows {path} ({why})")),
        }),
        None => Ok(()),
    }
}

fn fetch_robots(
    run: &mut Run<'_>,
    page: &Url,
    entries: &mut Vec<RequestEntry>,
) -> Result<crate::Robots, FetchError> {
    let Ok(mut url) = page.join("/robots.txt") else {
        return Ok(crate::Robots::AllowAll);
    };
    // RFC 9309 2.3.1.2: follow at least five redirects.
    for _ in 0..=5 {
        if !run.net.allow_private
            && !run.net.loopback.allows(&url)
            && let Some(host) = private_host_of(url.as_str())
        {
            return Err(FetchError::Blocked {
                url: url.to_string(),
                reason: Block::PrivateNetwork(format!("private network address {host}")),
            });
        }
        let mut entry = RequestEntry {
            method: "GET".into(),
            url: url.to_string(),
            dest: Dest::Robots,
            status: None,
            final_url: None,
            outcome: Outcome::Ok,
            cookies_rejected: Vec::new(),
            from_cache: false,
            revalidated: false,
            timing: None,
        };
        let mut req = pageon_env::Request::get(url.as_str());
        req.allow_private = run.net.allow_private;
        req.loopback_only = !req.allow_private && run.net.loopback.allows(&url);
        req.headers.push(("accept".into(), "text/plain,*/*".into()));
        let res = match run.env.fetch(&req) {
            Ok(r) => r,
            // Not in the recording: the recorded session already decided (no egress anyway).
            Err(NetError::ReplayMiss(_)) => return Ok(crate::Robots::AllowAll),
            // Refused by the egress policy: the rules cannot be checked, so the page is not
            // loaded either (fail-closed), with the policy's own reason for it.
            Err(NetError::Blocked(m)) => {
                entry.outcome = Outcome::Failed(m.clone());
                entries.push(entry);
                return Err(net_error(page, NetError::Blocked(m)));
            }
            Err(e) => {
                entry.outcome = Outcome::Failed(e.to_string());
                entries.push(entry);
                // Stop before fetching the document. A transient failure must not
                // become a cached denial for every subsequent visit to this origin.
                if matches!(
                    e,
                    NetError::Network(_) | NetError::Timeout(_) | NetError::Tls(_)
                ) {
                    return Err(net_error(page, e));
                }
                return Ok(crate::Robots::DisallowAll(format!(
                    "robots.txt is unreachable ({e})"
                )));
            }
        };
        entry.status = Some(res.status);
        entries.push(entry);
        if (300..400).contains(&res.status)
            && let Some(next) = res.header("location").and_then(|l| url.join(l).ok())
        {
            url = next;
            continue;
        }
        return Ok(crate::Robots::from_status(res.status).unwrap_or_else(|| {
            crate::Robots::parse(&res.body, run.env.profile().robots_tokens())
        }));
    }
    // A redirect chain longer than RFC 9309's five: the rules cannot be read; fail closed.
    Ok(crate::Robots::DisallowAll(
        "robots.txt could not be checked: more than 5 redirects".into(),
    ))
}

fn net_error(url: &Url, e: NetError) -> FetchError {
    match e {
        NetError::Blocked(m) => FetchError::Blocked {
            url: url.to_string(),
            reason: Block::PrivateNetwork(m),
        },
        e => FetchError::Network(e),
    }
}

/// The cookie context of a request to `url`.
fn cookie_cx<'a>(req: &FetchRequest, url: &'a Url, top_site: &'a str) -> Context<'a> {
    match &req.client {
        // A top-level navigation a page started: the new page is the top level; it is
        // same-site when the initiator is.
        Some(c) if req.dest == Dest::Document => Context {
            url,
            top_site,
            same_site: !c.opaque() && site::site(&c.url) == site::site(url),
            top_level_safe_nav: matches!(req.method.as_str(), "GET" | "HEAD"),
            script: false,
        },
        None => Context {
            url,
            top_site,
            same_site: true,
            top_level_safe_nav: matches!(req.method.as_str(), "GET" | "HEAD"),
            script: false,
        },
        Some(c) => Context {
            url,
            top_site,
            same_site: c.same_site_to(url),
            top_level_safe_nav: false,
            script: false,
        },
    }
}

/// Whether a CORS response allows `origin`.
fn cors_check(
    headers: &[(String, String)],
    origin: &str,
    credentials: bool,
) -> Result<(), FetchError> {
    let get = |n: &str| headers.iter().find(|(k, _)| k == n).map(|(_, v)| v.trim());
    let Some(acao) = get("access-control-allow-origin") else {
        return Err(FetchError::Cors(
            "no Access-Control-Allow-Origin header".into(),
        ));
    };
    if credentials {
        if acao != origin {
            return Err(FetchError::Cors(format!(
                "Access-Control-Allow-Origin {acao} does not allow {origin} with credentials"
            )));
        }
        if get("access-control-allow-credentials") != Some("true") {
            return Err(FetchError::Cors(
                "credentials without Access-Control-Allow-Credentials: true".into(),
            ));
        }
    } else if acao != "*" && acao != origin {
        return Err(FetchError::Cors(format!(
            "Access-Control-Allow-Origin {acao} does not allow {origin}"
        )));
    }
    Ok(())
}

fn list(headers: &[(String, String)], name: &str) -> Vec<String> {
    headers
        .iter()
        .filter(|(k, _)| k == name)
        .flat_map(|(_, v)| v.split(','))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// The most answers kept for requests not yet asked for (as many as may be on their way).
const MAX_PRELOADED: usize = 256;

/// The most requests on their way at once (Lightpanda allows 40–256 transfers, Chromium
/// 1024 per frame); a fetch past it waits for the oldest to come back.
const MAX_IN_FLIGHT: usize = 256;

/// The most hops [`fetch_or_wait`] follows on kept answers before it fetches.
const MAX_HOPS: usize = 20;

/// How long a fetch that cannot wait (a document, a module, a worker) waits for the answer
/// already on its way before sending again, in ms; each poll waits at most `SYNC_POLL_MS`.
const SYNC_WAIT_MS: u64 = 30_000;
const SYNC_POLL_MS: u64 = 100;

/// Captures the first request a fetch would send, and sends nothing.
struct Probe<'a> {
    inner: &'a dyn Env,
    seen: std::cell::RefCell<Option<Request>>,
}

impl Env for Probe<'_> {
    fn fetch(&self, req: &Request) -> Result<pageon_env::Response, NetError> {
        self.seen.borrow_mut().get_or_insert_with(|| req.clone());
        Err(NetError::Network("preload probe".into()))
    }

    fn now_ms(&self) -> Result<u64, NetError> {
        self.inner.now_ms()
    }

    fn random_u64(&self) -> Result<u64, NetError> {
        self.inner.random_u64()
    }

    fn profile(&self) -> pageon_env::Profile {
        self.inner.profile()
    }
}

/// The same request, cookies aside: as in Chrome, a speculative fetch sent with the cookies
/// of its time answers the parser's request even when a script set a cookie in between. Nor do
/// the action it was sent for and what that allowed count: a request that outlives its action
/// is still the same one, and is not sent again.
fn same_but_cookies(a: &Request, b: &Request) -> bool {
    let rest = |r: &Request| {
        r.headers
            .iter()
            .filter(|(k, _)| !k.eq_ignore_ascii_case("cookie"))
            .cloned()
            .collect::<Vec<_>>()
    };
    a.url == b.url
        && a.method == b.method
        && a.body == b.body
        && a.source == b.source
        && a.cookie_scope == b.cookie_scope
        && rest(a) == rest(b)
}

/// The first request `req` would send that has no kept answer, following redirects on kept
/// answers; `None` when it would send nothing more (cached, refused, answered). Changes
/// nothing: cookies and the cache are left to the fetch.
fn probe(net: &mut Net, env: &dyn Env, req: &FetchRequest, now: u64) -> Option<Request> {
    let mut req = req.clone();
    if matches!(req.dest, Dest::Fetch | Dest::Xhr | Dest::Beacon) {
        req.headers.retain(|(k, v)| !forbidden_request_header(k, v));
    }
    let probe = Probe {
        inner: env,
        seen: Default::default(),
    };
    let mut run = Run {
        net,
        env: &probe,
        now,
        rejected: Vec::new(),
        cached: CacheUse::Network,
        probe: true,
    };
    let _ = main(&mut run, &req, &mut Vec::new());
    probe.seen.into_inner()
}

/// Requests that go out without holding the page: all but navigations. A write is sent
/// once: its answer is kept until its fetch takes it, and never asked for again.
fn waits(req: &FetchRequest) -> bool {
    req.dest != Dest::Document
}

fn is_read(method: &str) -> bool {
    matches!(method, "GET" | "HEAD" | "OPTIONS")
}

/// Notes when a request left ahead of its fetch, for its log entry's timing.
fn sent_ahead(net: &mut Net, url: &str) {
    const KEPT: usize = 256;
    net.ahead.push((url.to_string(), crate::tick(), None));
    let over = net.ahead.len().saturating_sub(KEPT);
    net.ahead.drain(..over);
}

fn keep(net: &mut Net, req: Request, answer: Result<pageon_env::Response, NetError>) {
    if let Some(a) = net
        .ahead
        .iter_mut()
        .find(|(u, _, done)| done.is_none() && *u == req.url)
    {
        a.2 = Some(crate::tick());
    }
    net.preloaded.push((req, answer));
    // Only reads are dropped for room: a dropped write would be sent again.
    let mut over = net.preloaded.len().saturating_sub(MAX_PRELOADED);
    net.preloaded.retain(|(q, _)| {
        let drop = over > 0 && is_read(&q.method);
        over -= usize::from(drop);
        !drop
    });
}

pub(crate) fn fetch_or_wait(
    net: &mut Net,
    env: &dyn Env,
    req: FetchRequest,
    now: u64,
) -> Result<Result<Fetched, FetchError>, u64> {
    if waits(&req) && !matches!(req.url.scheme(), "data" | "blob") {
        for _ in 0..MAX_HOPS {
            let Some(wire) = probe(net, env, &req, now) else {
                break;
            };
            if let Some((_, t, _)) = net
                .inflight
                .iter()
                .find(|(q, ..)| same_but_cookies(q, &wire))
            {
                return Err(*t);
            }
            if net.inflight.len() >= MAX_IN_FLIGHT {
                return Err(net.inflight[0].1);
            }
            match env.begin(&wire, now) {
                Some(Begun::Ticket(t)) => {
                    sent_ahead(net, &wire.url);
                    net.inflight.push((wire, t, now));
                    return Err(t);
                }
                Some(Begun::Done(answer)) => keep(net, wire, answer),
                None => break,
            }
        }
    }
    Ok(fetch(net, env, req, now))
}

/// How many answers keep the order they came in.
const MAX_WOKEN: usize = 1024;

pub(crate) fn poll(net: &mut Net, env: &dyn Env, now: u64, wait_ms: u64) -> (u64, bool) {
    if net.inflight.is_empty() {
        return (0, false);
    }
    let a = env.arrivals(now, wait_ms);
    let any = !a.answers.is_empty();
    for (t, answer) in a.answers {
        if let Some(i) = net.inflight.iter().position(|(_, x, _)| *x == t) {
            let (req, ..) = net.inflight.remove(i);
            keep(net, req, answer);
            if net.woken.len() >= MAX_WOKEN {
                net.woken.remove(0);
            }
            net.woken.push(t);
        }
    }
    (a.waited_ms, any)
}

pub(crate) fn preload(net: &mut Net, env: &dyn Env, reqs: Vec<FetchRequest>, now: u64) {
    let mut wire: Vec<Request> = Vec::new();
    for req in reqs {
        if !waits(&req) {
            continue;
        }
        let Some(r) = probe(net, env, &req, now) else {
            continue;
        };
        if net.inflight.len() >= MAX_IN_FLIGHT {
            break;
        }
        if wire.contains(&r)
            || net.preloaded.iter().any(|(q, _)| same_but_cookies(q, &r))
            || net.inflight.iter().any(|(q, ..)| same_but_cookies(q, &r))
        {
            continue;
        }
        match env.begin(&r, now) {
            Some(Begun::Ticket(t)) => {
                sent_ahead(net, &r.url);
                net.inflight.push((r, t, now));
            }
            Some(Begun::Done(answer)) => keep(net, r, answer),
            None => wire.push(r),
        }
    }
    // An environment that cannot begin: side by side, all answers at once. One request
    // gains nothing from going early.
    if wire.len() < 2 {
        return;
    }
    for r in &wire {
        sent_ahead(net, &r.url);
    }
    let answers = env.fetch_all(&wire);
    for (r, a) in wire.into_iter().zip(answers) {
        keep(net, r, a);
    }
}

/// State of one fetch across its redirects.
struct Run<'a> {
    net: &'a mut Net,
    env: &'a dyn Env,
    now: u64,
    rejected: Vec<String>,
    /// How a cache served the last request sent: the session's, or the environment's.
    cached: CacheUse,
    /// Building a request for [`preload`]: nothing is sent or taken.
    probe: bool,
}

impl Run<'_> {
    /// The answer to `request`: kept, waited for when it is on its way (answers to other
    /// requests that come meanwhile are kept for their fetches, not delivered here), or sent.
    fn answer(&mut self, request: &Request) -> Result<pageon_env::Response, NetError> {
        let kept = |net: &mut Net| {
            net.preloaded
                .iter()
                .position(|(q, _)| same_but_cookies(q, request))
                .map(|i| net.preloaded.remove(i).1)
        };
        if let Some(r) = kept(self.net) {
            return r;
        }
        if self
            .net
            .inflight
            .iter()
            .any(|(q, ..)| same_but_cookies(q, request))
        {
            let mut waited = 0;
            while waited < SYNC_WAIT_MS {
                let (w, any) = poll(self.net, self.env, self.now + waited, SYNC_POLL_MS);
                if let Some(r) = kept(self.net) {
                    return r;
                }
                if w == 0 && !any {
                    break;
                }
                waited += w;
            }
            // A write on its way is not sent a second time.
            if !is_read(&request.method) {
                return Err(NetError::Timeout(std::time::Duration::from_millis(waited)));
            }
        }
        self.env.fetch(request)
    }

    fn send(
        &mut self,
        req: &FetchRequest,
        method: &str,
        url: &Url,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
        credentials: bool,
    ) -> Result<pageon_env::Response, FetchError> {
        let top_site = match &req.client {
            Some(c) if req.dest != Dest::Document => c.top_site.clone(),
            _ => site::site(url),
        };
        let mut headers = headers;
        if credentials {
            let cookies = self
                .net
                .jar
                .header(&cookie_cx(req, url, &top_site), self.now);
            if !cookies.is_empty() {
                headers.push(("cookie".into(), cookies));
            }
        }
        for (k, v) in req.cache.headers() {
            if !headers.iter().any(|(n, _)| n == k) {
                headers.push(((*k).into(), (*v).into()));
            }
        }
        // The HTTP cache sits below Fetch: policy and robots already ran for this hop.
        // Chrome's cache partition: the frame site (the new document's, for a navigation) and
        // whether a page of another site started this top-level navigation.
        let navigation = matches!(req.dest, Dest::Document | Dest::Frame);
        let from = req.client.as_ref().map(|c| site::site(&c.url));
        let frame_site = match &from {
            Some(s) if !navigation => s.clone(),
            _ => site::site(url),
        };
        let cross_site_nav =
            req.dest == Dest::Document && from.as_ref().is_some_and(|s| *s != site::site(url));
        let key = (method == "GET").then(|| pageon_env::cache::Key {
            site: top_site.clone(),
            frame: frame_site.clone(),
            cross_site_nav,
            url: url.to_string(),
        });
        self.cached = CacheUse::Network;
        let plain = headers.clone();
        let mut validating = false;
        if let Some(k) = &key {
            match self.net.cache.lookup(k, &plain, self.now) {
                pageon_env::cache::Lookup::Fresh(e) => {
                    self.cached = CacheUse::Fresh;
                    return Ok(pageon_env::Response {
                        status: e.status,
                        headers: e.headers,
                        body: e.body,
                        cache: CacheUse::Fresh,
                    });
                }
                pageon_env::cache::Lookup::Validate(conditional) => {
                    headers.extend(conditional);
                    validating = true;
                }
                pageon_env::cache::Lookup::Miss => {}
            }
        }
        let request = Request {
            source: pageon_env::RequestSource {
                origin: req
                    .client
                    .as_ref()
                    .map(|c| c.origin().ascii_serialization())
                    .unwrap_or_default(),
                frame: req.client.as_ref().map_or(0, |c| c.frame_id),
                generation: req.client.as_ref().map_or(0, |c| c.generation),
                destination: req.dest.as_str().into(),
                site: top_site.clone(),
                frame_site,
                cross_site_nav,
                painting: self.net.painting,
            },
            method: method.to_string(),
            url: url.to_string(),
            headers,
            body,
            allow_private: self.net.allow_private,
            loopback_only: !self.net.allow_private && self.net.loopback.allows(url),
            labels: self.net.labels.clone(),
            cause: self.net.cause.clone(),
            shown_url: None,
            shown_body: None,
            cookie_scope: credentials.then(|| {
                let cx = cookie_cx(req, url, &top_site);
                pageon_env::CookieScope {
                    top_site: top_site.clone(),
                    same_site: cx.same_site,
                    top_level_safe_nav: cx.top_level_safe_nav,
                }
            }),
        };
        // A probe only looks: a kept answer stays for the request it was sent for, and lets
        // the probe follow a redirect to the next hop.
        if self.probe {
            let kept = self
                .net
                .preloaded
                .iter()
                .find(|(q, _)| same_but_cookies(q, &request))
                .map(|(_, r)| r.clone());
            return kept
                .unwrap_or_else(|| self.env.fetch(&request))
                .map_err(|e| net_error(url, e));
        }
        let r = self.answer(&request).map_err(|e| net_error(url, e))?;
        self.cached = r.cache;
        if credentials {
            for (k, v) in &r.headers {
                if k == "set-cookie"
                    && let Err(why) = self
                        .net
                        .jar
                        .set(v, &cookie_cx(req, url, &top_site), self.now)
                {
                    let name = v.split(['=', ';']).next().unwrap_or_default().trim();
                    self.rejected.push(format!("{name} ({why})"));
                }
            }
        }
        if let Some(k) = &key {
            if validating
                && r.status == 304
                && let Some(e) = self.net.cache.refresh(k, &plain, &r.headers, self.now)
            {
                self.cached = CacheUse::Revalidated;
                return Ok(pageon_env::Response {
                    status: e.status,
                    headers: e.headers,
                    body: e.body,
                    cache: CacheUse::Revalidated,
                });
            }
            if req.cache == crate::CacheMode::NoStore {
                // Nor is what was kept before any newer.
            } else if r.status != 304 && r.status != 206 {
                self.net
                    .cache
                    .store(k.clone(), &plain, r.status, &r.headers, &r.body, self.now);
            }
        } else if !matches!(method, "HEAD" | "OPTIONS" | "TRACE") && r.status < 400 {
            // An unsafe method that succeeded makes stored responses for its URL stale.
            self.net.cache.invalidate(url.as_str());
        }
        Ok(r)
    }
}

/// See [`Net::inline`]. A tab goes to no such address.
pub(crate) fn inline(net: &Net, req: &FetchRequest) -> Option<Result<Fetched, FetchError>> {
    if req.dest == Dest::Document || !matches!(req.url.scheme(), "blob" | "data") {
        return None;
    }
    if let Err(e) = policy(req, &req.url, false, true) {
        return Some(Err(e));
    }
    let mut headers = Vec::new();
    let (body, content_type) = match req.url.scheme() {
        "blob" => {
            let own = req
                .client
                .as_ref()
                .map(|c| c.origin().ascii_serialization());
            let found = net
                .object(req.url.as_str())
                .filter(|o| req.method == "GET" && own.as_ref() == Some(&o.origin));
            let Some(o) = found else {
                return Some(Err(FetchError::Cors("no such blob: URL".into())));
            };
            headers.push(("content-length".into(), o.bytes.len().to_string()));
            (o.bytes.to_vec(), o.content_type.clone())
        }
        "data" => match crate::data_url(req.url.as_str()) {
            Some((mime, body)) => (body, mime),
            None => return Some(Err(FetchError::Cors("malformed data: URL".into()))),
        },
        _ => return None,
    };
    if !content_type.is_empty() {
        headers.push(("content-type".into(), content_type));
    }
    Some(Ok(Fetched {
        kind: crate::Kind::Basic,
        status: 200,
        status_text: "OK".into(),
        headers,
        body,
        url: req.url.clone(),
        redirected: false,
        chain: vec![req.url.to_string()],
        referrer: String::new(),
        hidden: None,
        kept: None,
    }))
}

pub(crate) fn fetch(
    net: &mut Net,
    env: &dyn Env,
    mut req: FetchRequest,
    now: u64,
) -> Result<Fetched, FetchError> {
    if let Some(answer) = inline(net, &req) {
        return answer;
    }
    if matches!(req.dest, Dest::Fetch | Dest::Xhr | Dest::Beacon) {
        req.headers.retain(|(k, v)| !forbidden_request_header(k, v));
    }
    let mut run = Run {
        net,
        env,
        now,
        rejected: Vec::new(),
        cached: CacheUse::Network,
        probe: false,
    };
    let mut entries = Vec::new();
    let started = crate::tick();
    let result = main(&mut run, &req, &mut entries);
    let mut entry = RequestEntry {
        method: req.method.clone(),
        url: req.url.to_string(),
        dest: req.dest,
        status: None,
        final_url: None,
        outcome: Outcome::Ok,
        cookies_rejected: std::mem::take(&mut run.rejected),
        from_cache: run.cached == CacheUse::Fresh,
        revalidated: run.cached == CacheUse::Revalidated,
        timing: None,
    };
    // Sent ahead: timed from when it left to when its answer came, not from this fetch.
    let (sent, done) = match run.net.ahead.iter().position(|(u, ..)| *u == entry.url) {
        Some(i) => {
            let (_, sent, done) = run.net.ahead.remove(i);
            (sent.min(started), done.unwrap_or_else(crate::tick))
        }
        None => (started, crate::tick()),
    };
    let epoch = *run.net.epoch.get_or_insert(sent);
    let ms = |a: std::time::Instant, b: std::time::Instant| {
        u32::try_from(b.saturating_duration_since(a).as_millis()).unwrap_or(u32::MAX)
    };
    entry.timing = Some(crate::Timing {
        at_ms: ms(epoch, sent),
        took_ms: ms(sent, done),
    });
    match &result {
        Ok(f) => {
            entry.status = Some(f.status);
            if f.redirected {
                entry.final_url = Some(f.url.to_string());
            }
        }
        Err(FetchError::Blocked { reason, .. }) => {
            entry.outcome = Outcome::Blocked(reason.to_string());
        }
        Err(FetchError::Cors(m)) => entry.outcome = Outcome::Cors(m.clone()),
        Err(e) => entry.outcome = Outcome::Failed(e.to_string()),
    }
    run.net.log.extend(entries);
    run.net.log.push(entry);
    result
}

fn main(
    run: &mut Run<'_>,
    req: &FetchRequest,
    entries: &mut Vec<RequestEntry>,
) -> Result<Fetched, FetchError> {
    let client_origin = req.client.as_ref().map(Client::origin);
    let mut url = req.url.clone();
    let mut method = req.method.clone();
    let mut body = req.body.clone();
    let mut page_headers = req.headers.clone();
    let mut chain = vec![url.to_string()];
    let mut tainted = false;
    let mut worst = Relation::None;
    // http: URLs whose https: try failed: they load as they are.
    let mut plain: Vec<Url> = Vec::new();
    // What the next request may tell of the page's address, and under which policy: a redirect
    // may change the policy, and never tells more than the request before it.
    let mut from = req
        .client
        .as_ref()
        .and_then(|c| crate::referrer::source(c, req.referrer.as_ref()));
    let mut telling = req.pass.referrer.unwrap_or_else(|| {
        let own = req.client.as_ref().map(|c| c.policies.referrer());
        own.unwrap_or_default()
    });
    let upgrades =
        req.dest != Dest::Document && req.client.as_ref().is_some_and(|c| c.policies.upgrades());
    loop {
        if upgrades && url.scheme() == "http" && !site::trustworthy(&url) {
            let _ = url.set_scheme("https");
            if let Some(last) = chain.last_mut() {
                *last = url.to_string();
            }
        }
        // HTTPS-Upgrades, as Chrome: a navigation to http: tries https: first, and falls back
        // when that cannot connect or redirects back to http:. Only reads: a write whose https
        // try failed may have arrived, and must not go out a second time.
        let mut downgrade = None;
        if matches!(req.dest, Dest::Document | Dest::Frame)
            && matches!(method.as_str(), "GET" | "HEAD")
            && upgradable(&url)
            && !plain.contains(&url)
        {
            downgrade = Some(url.clone());
            let _ = url.set_scheme("https");
            if let Some(last) = chain.last_mut() {
                *last = url.to_string();
            }
        }
        if !matches!(url.scheme(), "http" | "https" | "file") {
            return Err(FetchError::Network(NetError::Network(format!(
                "unsupported scheme {}",
                url.scheme()
            ))));
        }
        policy(req, &url, chain.len() > 1, !run.probe)?;
        egress(run.net, req, &url)?;
        if req.dest == Dest::Document && run.net.robots {
            robots_check(run, &url, entries)?;
        }
        let same_origin = client_origin.as_ref().is_none_or(|o| *o == url.origin()) && !tainted;
        if req.mode == Mode::SameOrigin && !same_origin {
            return Err(FetchError::Cors(format!(
                "mode \"same-origin\" forbids the cross-origin request to {url}"
            )));
        }
        let cors = req.mode == Mode::Cors && !same_origin;
        let origin = match &req.client {
            Some(c) if !tainted => c.origin().ascii_serialization(),
            Some(_) => "null".into(),
            None => String::new(),
        };
        let include = req.credentials == Credentials::Include;
        let credentials = match req.credentials {
            Credentials::Include => true,
            Credentials::SameOrigin => same_origin,
            Credentials::Omit => false,
        };
        worst = worst.max(relation(req.client.as_ref(), &url));

        // Request headers: the page's, then the browser's. Under the Chrome
        // profile, Chrome's: client hints first, its document `accept`.
        let profile = run.env.profile();
        let chrome = matches!(profile, pageon_env::Profile::Chrome(_));
        let mut headers: Vec<(String, String)> = Vec::new();
        let has =
            |h: &[(String, String)], n: &str| h.iter().any(|(k, _)| k.eq_ignore_ascii_case(n));
        if site::trustworthy(&url) && url.scheme() != "file" {
            for (k, v) in profile.client_hints() {
                headers.push((k.into(), v));
            }
        }
        if chrome && req.dest == Dest::Document {
            headers.push(("upgrade-insecure-requests".into(), "1".into()));
        }
        if !has(&page_headers, "accept") {
            let value = if run.net.prefer_markdown && req.dest == Dest::Document {
                "text/markdown, text/html;q=0.9, */*;q=0.8"
            } else if chrome && matches!(req.dest, Dest::Document | Dest::Frame) {
                pageon_env::chrome::ACCEPT_DOCUMENT
            } else {
                accept(req.dest)
            };
            headers.push(("accept".into(), value.into()));
        }
        if !has(&page_headers, "accept-language") {
            headers.push(("accept-language".into(), "en-US,en;q=0.9".into()));
        }
        headers.extend(page_headers.iter().cloned());
        if req.client.is_some() && (cors || !matches!(method.as_str(), "GET" | "HEAD")) {
            headers.push(("origin".into(), origin.clone()));
        }
        let referrer = from.as_ref().and_then(|f| telling.sends(f, &url));
        if let Some(r) = &referrer {
            headers.push(("referer".into(), r.to_string()));
        }
        if site::trustworthy(&url) && url.scheme() != "file" {
            headers.push(("sec-fetch-dest".into(), sec_dest(req.dest).into()));
            headers.push(("sec-fetch-mode".into(), sec_mode(req.mode).into()));
            let s = match worst {
                Relation::None => "none",
                Relation::SameOrigin => "same-origin",
                Relation::SameSite => "same-site",
                Relation::CrossSite => "cross-site",
            };
            headers.push(("sec-fetch-site".into(), s.into()));
            if req.mode == Mode::Navigate && req.by_user {
                headers.push(("sec-fetch-user".into(), "?1".into()));
            }
        }

        if cors {
            let unsafe_names: Vec<String> = {
                let mut v: Vec<String> = page_headers
                    .iter()
                    .filter(|(k, v)| !safelisted(k, v))
                    .map(|(k, _)| k.to_ascii_lowercase())
                    .collect();
                v.sort();
                v.dedup();
                v
            };
            if !simple_method(&method) || !unsafe_names.is_empty() {
                preflight(
                    run,
                    req,
                    &url,
                    &origin,
                    &method,
                    &unsafe_names,
                    include,
                    referrer.as_ref(),
                    entries,
                )?;
            }
        }

        let sent = run.send(req, &method, &url, headers, body.clone(), credentials);
        let resp = match (sent, downgrade.take()) {
            (Err(FetchError::Network(_)), Some(http)) => {
                if let Some(last) = chain.last_mut() {
                    *last = http.to_string();
                }
                plain.push(http.clone());
                url = http;
                continue;
            }
            (r, d) => {
                downgrade = d;
                r?
            }
        };
        let location = resp
            .header("location")
            .filter(|_| matches!(resp.status, 301 | 302 | 303 | 307 | 308));
        if let Some(location) = location {
            // Another origin's redirect is an answer like any other: it must allow the page.
            if cors {
                cors_check(&resp.headers, &origin, include)?;
            }
            match req.redirect {
                Redirect::Error => {
                    return Err(FetchError::Redirect(format!(
                        "{url} redirects, and the request's redirect mode is \"error\""
                    )));
                }
                Redirect::Manual => {
                    return Ok(Fetched {
                        kind: Kind::OpaqueRedirect,
                        status: 0,
                        status_text: String::new(),
                        headers: Vec::new(),
                        body: Vec::new(),
                        url,
                        redirected: false,
                        chain,
                        referrer: String::new(),
                        hidden: None,
                        kept: None,
                    });
                }
                Redirect::Follow => {}
            }
            let next = url
                .join(location.trim())
                .map_err(|e| FetchError::Redirect(format!("bad Location {location:?}: {e}")))?;
            if !matches!(next.scheme(), "http" | "https") {
                return Err(FetchError::Redirect(format!(
                    "redirect to a {} URL",
                    next.scheme()
                )));
            }
            if downgrade.as_ref() == Some(&next) {
                plain.push(next.clone());
            }
            chain.push(next.to_string());
            if chain.len() > req.max_redirects + 1 {
                return Err(FetchError::TooManyRedirects(chain));
            }
            if cors && (!next.username().is_empty() || next.password().is_some()) {
                return Err(FetchError::Cors(
                    "redirect to a URL with credentials".into(),
                ));
            }
            if url.origin() != next.origin()
                && client_origin.as_ref().is_some_and(|o| *o != url.origin())
            {
                tainted = true;
            }
            // What the page proves itself with is for the origin it named.
            if url.origin() != next.origin() {
                page_headers.retain(|(k, _)| !k.eq_ignore_ascii_case("authorization"));
            }
            if (matches!(resp.status, 301 | 302) && method == "POST")
                || (resp.status == 303 && !matches!(method.as_str(), "GET" | "HEAD"))
            {
                method = "GET".into();
                body.clear();
                page_headers.retain(|(k, _)| {
                    !matches!(
                        k.to_ascii_lowercase().as_str(),
                        "content-type"
                            | "content-encoding"
                            | "content-language"
                            | "content-location"
                    )
                });
            }
            from = referrer;
            if let Some(p) = crate::ReferrerPolicy::of_headers(&resp.headers) {
                telling = p;
            }
            url = next;
            continue;
        }

        let exposed = list(&resp.headers, "access-control-expose-headers");
        if cors {
            cors_check(&resp.headers, &origin, include)?;
        }
        let read = req.again || matches!(req.dest, Dest::Fetch | Dest::Xhr | Dest::Beacon);
        // A service worker may read a document of its own origin only.
        let own = match req.mode {
            Mode::Navigate if req.again => req.url.origin() == url.origin(),
            _ => same_origin,
        };
        let kind = if own || !read {
            Kind::Basic
        } else if cors {
            Kind::Cors
        } else {
            Kind::Opaque
        };
        let headers = match kind {
            Kind::Basic => resp
                .headers
                .iter()
                .filter(|(k, _)| k != "set-cookie" && k != "set-cookie2")
                .cloned()
                .collect(),
            Kind::Cors => {
                let all = exposed.iter().any(|e| e == "*") && !include;
                resp.headers
                    .iter()
                    .filter(|(k, _)| {
                        k != "set-cookie"
                            && k != "set-cookie2"
                            && (all
                                || matches!(
                                    k.as_str(),
                                    "cache-control"
                                        | "content-language"
                                        | "content-length"
                                        | "content-type"
                                        | "expires"
                                        | "last-modified"
                                        | "pragma"
                                )
                                || exposed.iter().any(|e| e.eq_ignore_ascii_case(k)))
                    })
                    .cloned()
                    .collect()
            }
            Kind::Opaque | Kind::OpaqueRedirect | Kind::Made => Vec::new(),
        };
        if !run.probe
            && let Some(reason) = wrong_type(req, &resp.headers)
        {
            return Err(FetchError::Blocked {
                url: url.to_string(),
                reason,
            });
        }
        let whole = match req.dest {
            Dest::Script => req.pass.holds(&resp.body),
            // What a script may not read, it may not compare either.
            Dest::Fetch => {
                req.pass.integrity.is_none() || (kind != Kind::Opaque && req.pass.holds(&resp.body))
            }
            _ => true,
        };
        if !run.probe && !whole {
            return Err(FetchError::Blocked {
                url: url.to_string(),
                reason: Block::Integrity,
            });
        }
        let opaque = kind == Kind::Opaque;
        let (body, hidden) = if opaque {
            let sent = resp.headers.into_iter();
            let hidden = crate::Hidden {
                status: resp.status,
                headers: sent
                    .filter(|(k, _)| k != "set-cookie" && k != "set-cookie2")
                    .collect(),
                body: resp.body,
                document: req.mode == crate::Mode::Navigate,
            };
            (Vec::new(), Some(std::rc::Rc::new(hidden)))
        } else {
            (resp.body, None)
        };
        return Ok(Fetched {
            kind,
            status: if opaque { 0 } else { resp.status },
            status_text: if opaque {
                String::new()
            } else {
                status_text(resp.status).into()
            },
            headers,
            body,
            hidden,
            kept: None,
            redirected: chain.len() > 1,
            url,
            chain,
            referrer: referrer.map(String::from).unwrap_or_default(),
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn preflight(
    run: &mut Run<'_>,
    req: &FetchRequest,
    url: &Url,
    origin: &str,
    method: &str,
    unsafe_names: &[String],
    include: bool,
    referrer: Option<&Url>,
    entries: &mut Vec<RequestEntry>,
) -> Result<(), FetchError> {
    let mut headers = vec![
        ("accept".into(), "*/*".into()),
        ("access-control-request-method".into(), method.to_string()),
        ("origin".into(), origin.to_string()),
    ];
    if !unsafe_names.is_empty() {
        headers.push((
            "access-control-request-headers".into(),
            unsafe_names.join(","),
        ));
    }
    if let Some(r) = referrer {
        headers.push(("referer".into(), r.to_string()));
    }
    let mut entry = RequestEntry {
        method: "OPTIONS".into(),
        url: url.to_string(),
        dest: req.dest,
        status: None,
        final_url: None,
        outcome: Outcome::Ok,
        cookies_rejected: Vec::new(),
        from_cache: false,
        revalidated: false,
        timing: None,
    };
    let result = (|| {
        let r = run.send(req, "OPTIONS", url, headers, Vec::new(), false)?;
        entry.status = Some(r.status);
        if !(200..300).contains(&r.status) {
            return Err(FetchError::Cors(format!(
                "preflight answered {} (needs 2xx)",
                r.status
            )));
        }
        cors_check(&r.headers, origin, include)?;
        let methods = list(&r.headers, "access-control-allow-methods");
        if !simple_method(method)
            && !methods.iter().any(|m| m == method)
            && !(methods.iter().any(|m| m == "*") && !include)
        {
            return Err(FetchError::Cors(format!(
                "method {method} not allowed by Access-Control-Allow-Methods"
            )));
        }
        let allowed = list(&r.headers, "access-control-allow-headers");
        let star = allowed.iter().any(|h| h == "*") && !include;
        for name in unsafe_names {
            if !allowed.iter().any(|h| h.eq_ignore_ascii_case(name))
                && !(star && name != "authorization")
            {
                return Err(FetchError::Cors(format!(
                    "header {name} not allowed by Access-Control-Allow-Headers"
                )));
            }
        }
        Ok(())
    })();
    if let Err(e) = &result {
        entry.outcome = match e {
            FetchError::Cors(m) => Outcome::Cors(m.clone()),
            FetchError::Blocked { reason, .. } => Outcome::Blocked(reason.to_string()),
            e => Outcome::Failed(e.to_string()),
        };
    }
    entries.push(entry);
    result
}

/// The `http(s)` URL a `ws(s)` one stands for.
fn http_url(url: &Url) -> Option<Url> {
    match url.scheme() {
        "ws" => Url::parse(&url.as_str().replacen("ws://", "http://", 1)).ok(),
        "wss" => Url::parse(&url.as_str().replacen("wss://", "https://", 1)).ok(),
        "http" | "https" => Some(url.clone()),
        _ => None,
    }
}

fn stream_cx<'a>(client: &'a Client, url: &'a Url) -> Context<'a> {
    Context {
        url,
        top_site: &client.top_site,
        same_site: client.same_site_to(url),
        top_level_safe_nav: false,
        script: false,
    }
}

/// Stores the cookies of a realtime handshake that carried cookies, as for a fetch.
pub(crate) fn stream_cookies(
    net: &mut Net,
    client: &Client,
    url: &Url,
    with_credentials: bool,
    headers: &[(String, String)],
    now: u64,
) {
    let Some(http) = http_url(url) else { return };
    if !with_credentials && client.origin() != http.origin() {
        return;
    }
    for (_, v) in headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("set-cookie"))
    {
        let _ = net.jar.set(v, &stream_cx(client, &http), now);
    }
}

/// The handshake request of a realtime connection (see [`Net::stream_request`]).
pub(crate) fn stream_request(
    net: &mut Net,
    client: &Client,
    url: &Url,
    dest: Dest,
    with_credentials: bool,
    now: u64,
) -> Result<Request, FetchError> {
    // Cookies, mixed content and the private network as for the http(s) URL.
    let mut url = url.clone();
    let mut http = http_url(&url);
    if client.policies.upgrades()
        && let Some(h) = &mut http
        && h.scheme() == "http"
        && !site::trustworthy(h)
    {
        let _ = h.set_scheme("https");
        let _ = url.set_scheme(if url.scheme() == "ws" { "wss" } else { "https" });
    }
    let url = &url;
    let refuse = |net: &mut Net, reason: Block| {
        net.log_stream(
            "GET",
            url.as_str(),
            dest,
            None,
            Outcome::Blocked(reason.to_string()),
        );
        Err(FetchError::Blocked {
            url: url.to_string(),
            reason,
        })
    };
    let Some(http) = http else {
        let e = FetchError::Network(NetError::Network(format!(
            "unsupported scheme {}",
            url.scheme()
        )));
        return Err(e);
    };
    let refused = client
        .policies
        .request(dest, url, url, &crate::csp::Pass::default());
    if let Some(directive) = refused.first().map(|v| v.directive) {
        for v in refused {
            client.policies.refuse(v);
        }
        return refuse(net, Block::Policy(directive));
    }
    if !net.allow_private
        && !net.loopback.allows(&http)
        && let Some(host) = private_host_of(http.as_str())
    {
        return refuse(
            net,
            Block::PrivateNetwork(format!("private network address {host}")),
        );
    }
    if client.url.scheme() == "https" && http.scheme() == "http" && !site::trustworthy(&http) {
        return refuse(net, Block::MixedContent);
    }
    let same_origin = client.origin() == http.origin();
    let mut headers: Vec<(String, String)> = Vec::new();
    headers.push(("origin".into(), client.origin().ascii_serialization()));
    if dest == Dest::EventSource {
        headers.push(("accept".into(), "text/event-stream".into()));
        headers.push(("cache-control".into(), "no-cache".into()));
    }
    let credentials = dest == Dest::WebSocket || same_origin || with_credentials;
    let cx = stream_cx(client, &http);
    let mut req = Request::get(url.as_str());
    if credentials {
        let cookies = net.jar.header(&cx, now);
        if !cookies.is_empty() {
            headers.push(("cookie".into(), cookies));
        }
        req.cookie_scope = Some(pageon_env::CookieScope {
            top_site: client.top_site.clone(),
            same_site: cx.same_site,
            top_level_safe_nav: false,
        });
    }
    req.headers = headers;
    req.allow_private = net.allow_private;
    req.loopback_only = !req.allow_private && net.loopback.allows(&http);
    req.labels = vec![dest.as_str().to_string()];
    req.cause.clone_from(&net.cause);
    Ok(req)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_rules() {
        for name in ["Cookie", "sec-foo", "Proxy-Authorization"] {
            assert!(forbidden_request_header(name, ""), "{name}");
        }
        for name in ["x-requested-with", "Signature"] {
            assert!(!forbidden_request_header(name, ""), "{name}");
        }
        let name = "X-HTTP-Method-Override";
        assert!(forbidden_request_header(name, "GET, trace"));
        assert!(!forbidden_request_header(name, "DELETE"));
        assert!(safelisted("content-type", "text/plain;charset=UTF-8"));
        assert!(!safelisted("content-type", "application/json"));
        assert!(!safelisted("x-token", "1"));
        assert_eq!(status_text(404), "Not Found");
    }

    #[test]
    fn what_is_no_script_is_refused() {
        let url = Url::parse("https://a.test/x").unwrap();
        let why = |dest, mime: &str, nosniff: bool| {
            let req = FetchRequest::subresource(url.clone(), dest, Client::top(&url));
            let mut h = vec![("content-type".to_string(), mime.to_string())];
            if nosniff {
                h.push(("X-Content-Type-Options".into(), " NoSniff ,x".into()));
            }
            wrong_type(&req, &h).map(|b| b.to_string())
        };
        for mime in [
            "text/html",
            "",
            "text/plain; charset=utf-8",
            "application/json",
        ] {
            assert_eq!(why(Dest::Script, mime, false), None, "{mime}");
            assert!(why(Dest::Script, mime, true).is_some(), "{mime}");
        }
        for mime in ["image/png", "text/csv", "Video/mp4", "audio/ogg"] {
            assert!(why(Dest::Script, mime, false).is_some(), "{mime}");
        }
        for mime in [
            "text/javascript; charset=utf-8",
            "application/x-javascript",
            "text/javascript1.5",
            "text/jscript",
        ] {
            assert_eq!(why(Dest::Script, mime, true), None, "{mime}");
        }
        assert_eq!(why(Dest::Style, "text/html", false), None);
        assert_eq!(why(Dest::Style, "text/css", true), None);
        assert!(why(Dest::Style, "text/html", true).is_some());
        assert_eq!(why(Dest::Style, "text/html, text/css, */*", true), None);
        assert!(why(Dest::Style, "text/css, text/html", true).is_some());
        assert_eq!(why(Dest::Image, "text/html", true), None);
    }

    #[test]
    fn a_kept_write_is_never_dropped_for_room() {
        let mut net = Net::default();
        let answer = || Err(NetError::Network("x".into()));
        let mut write = Request::get("https://a.test/buy");
        write.method = "POST".into();
        keep(&mut net, write, answer());
        for i in 0..MAX_PRELOADED + 10 {
            keep(
                &mut net,
                Request::get(format!("https://a.test/{i}")),
                answer(),
            );
        }
        assert_eq!(net.preloaded.len(), MAX_PRELOADED);
        assert_eq!(net.preloaded[0].0.method, "POST");
        assert_eq!(net.preloaded[1].0.url, "https://a.test/11");
    }
}
