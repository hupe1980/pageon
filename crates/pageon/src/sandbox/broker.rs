//! What the host does for a page: requests, uploads, streams and cookies.

use super::*;

/// Where a page's requests may go beyond the public web, as the operator opened it.
#[derive(Debug, Default, Clone)]
pub(super) struct Grant {
    /// The private network.
    pub(super) private: bool,
    pub(super) loopback: pageon_env::Loopback,
    /// `file:` URLs: the operator allowed them, or named one to open.
    pub(super) files: bool,
}

impl Grant {
    pub(super) fn of(options: &LoadOptions) -> Self {
        Self {
            private: options.allow_private_network,
            loopback: options.loopback.clone(),
            files: options.allow_files,
        }
    }

    /// Sets what `req` may reach; a `file:` URL without the grant is refused.
    pub(super) fn apply(&self, req: &mut pageon_env::Request) -> Result<(), pageon_env::NetError> {
        req.allow_private = self.private;
        req.loopback_only = !self.private && self.loopback.allows_request(&req.url);
        // URL parsers skip spaces, tabs and line breaks here: the content process may write any.
        let skipped = |c: &char| !c.is_ascii_control() && *c != ' ';
        let scheme: String = req.url.chars().filter(skipped).take(5).collect();
        if scheme.eq_ignore_ascii_case("file:") && !self.files {
            return Err(pageon_env::NetError::Blocked("local files are off".into()));
        }
        Ok(())
    }
}

/// What the broker allows while it serves one command: decided from the command it sent,
/// never from what the content process says (P-04).
#[derive(Debug, Default)]
pub(super) struct Serving {
    pub(super) grant: Grant,
    /// Secret handles the command types, each released once.
    pub(super) secrets: Vec<String>,
    /// Staged files the command uploads, each released once.
    pub(super) files: Vec<String>,
    /// The step this command may record (action text, input), once.
    pub(super) step: Option<(String, serde_json::Value)>,
    /// The command is the agent's input: passkeys may be used (never on a load, a person's
    /// input or a lookahead).
    pub(super) passkeys: bool,
    /// Preconnect hints passed on for this command.
    pub(super) preconnects: usize,
    /// The step that opened the tab this command acts in.
    pub(super) tab: Option<usize>,
    /// The number of the step it recorded.
    pub(super) recorded: Option<usize>,
}

/// Most preconnect hints one command passes on: a renderer cannot make the broker open
/// connections without end.
pub(super) const MAX_PRECONNECTS: usize = 16;

/// BiDi's `storage.setCookie` as the content process gets it, and the `HttpOnly` cookie the
/// broker keeps from it.
pub(super) fn keep_http_only(
    message: &str,
    parsed: &serde_json::Value,
    now: u64,
) -> (String, Option<pageon_net::cookie::Cookie>) {
    if parsed["method"] != "storage.setCookie" || parsed["params"]["cookie"]["httpOnly"] != true {
        return (message.to_string(), None);
    }
    let kept = crate::bidi::context::bidi_to_cdp(&parsed["params"]["cookie"])
        .ok()
        .and_then(|c| crate::cdp::page::cdp_to_cookie(&c, None, now).ok());
    let mut m = parsed.clone();
    let cookie = &mut m["params"]["cookie"];
    if cookie["value"]["type"] == "string" {
        cookie["value"]["value"] = "".into();
    }
    cookie["expiry"] = 1.into();
    (m.to_string(), kept)
}

/// The staged files an upload action names (download handles are the tab's own).
pub(super) fn uploaded(action: &Action) -> Vec<String> {
    match action {
        Action::Upload(_, names) => names
            .iter()
            .filter(|n| !n.starts_with("download:"))
            .cloned()
            .collect(),
        _ => Vec::new(),
    }
}

/// The `secret://` handle a type action types, if any.
pub(super) fn typed_secret(action: &Action) -> Option<String> {
    match action {
        Action::WithDialog(inner, _) => typed_secret(inner),
        Action::Type(_, text) | Action::TypeFocused(text) => {
            text.strip_prefix("secret://").map(str::to_string)
        }
        _ => None,
    }
}

impl Serving {
    /// What `op` allows, given each open tab's private-network setting.
    pub(super) fn of(op: &Op, tabs: &std::collections::HashMap<u32, Grant>) -> Self {
        let tab = |t: &u32| tabs.get(t).cloned().unwrap_or_default();
        match op {
            Op::Open { url, options } => Self {
                grant: Grant::of(options),
                step: Some((
                    format!("open {url}"),
                    serde_json::json!({"open": {"url": url, "options": options}}),
                )),
                ..Self::default()
            },
            Op::Act {
                tab: t,
                action,
                person,
            } => Self {
                grant: tab(t),
                secrets: typed_secret(action).into_iter().collect(),
                files: uploaded(action),
                passkeys: !person,
                step: (!person).then(|| {
                    (
                        action.to_string(),
                        serde_json::to_value(action).unwrap_or_default(),
                    )
                }),
                ..Self::default()
            },
            Op::Lookahead { tab: t, actions } => Self {
                grant: tab(t),
                secrets: actions.iter().filter_map(typed_secret).collect(),
                files: actions.iter().flat_map(uploaded).collect(),
                ..Self::default()
            },
            Op::Cdp { message, options } | Op::Bidi { message, options } => Self {
                grant: Grant::of(options),
                passkeys: true,
                // `DOM.setFileInputFiles` / `input.setFiles`: staged paths or names.
                files: serde_json::from_str::<serde_json::Value>(message)
                    .ok()
                    .filter(|m| {
                        m["method"] == "DOM.setFileInputFiles" || m["method"] == "input.setFiles"
                    })
                    .and_then(|m| m["params"]["files"].as_array().cloned())
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|f| f.as_str().map(str::to_string))
                    .collect(),
                // pageon's own action method (`Pageon.act`) may type a handle.
                secrets: serde_json::from_str::<serde_json::Value>(message)
                    .ok()
                    .filter(|m| match op {
                        Op::Cdp { .. } => m["method"] == "Pageon.act",
                        Op::Bidi { .. } => m["method"] == "pageon:act",
                        _ => false,
                    })
                    .and_then(|m| Action::from_wire(&m["params"]["action"]).ok())
                    .and_then(|a| typed_secret(&a))
                    .into_iter()
                    .collect(),
                ..Self::default()
            },
            // What the pages do meanwhile, and nothing of the client's.
            Op::CdpIdle { options, .. } | Op::BidiIdle { options, .. } => Self {
                grant: Grant::of(options),
                ..Self::default()
            },
            Op::Observe { tab: t, .. }
            | Op::Popup { tab: t, .. }
            | Op::View { tab: t, .. }
            | Op::Read { tab: t, .. }
            | Op::Audit { tab: t }
            | Op::CrawlFacts { tab: t, .. }
            | Op::Status { tab: t }
            | Op::Screenshot { tab: t, .. }
            | Op::Crop { tab: t, .. }
            | Op::Url { tab: t }
            | Op::Download { tab: t, .. }
            | Op::Close { tab: t, .. } => Self {
                grant: tab(t),
                ..Self::default()
            },
            _ => Self::default(),
        }
    }
}

/// Most begun reads in flight per session (Lightpanda allows 40–256 transfers, Chromium 1024
/// per frame); past it, reads are fetched one by one.
pub(super) const MAX_IN_FLIGHT: usize = 256;

/// A begun request's URL and cookie scope: what its answer's cookies take.
pub(super) type Scope = (Option<url::Url>, Option<pageon_env::CookieScope>);

/// Prepares a request of the content process as the command being served allows: where it may
/// go is the broker's word, `secret:` labels are dropped, and the broker's cookies are
/// attached. Every request of the content process passes here.
pub(super) fn prepare(
    req: &mut pageon_env::Request,
    serving: &Serving,
    jar: &mut BrokerJar,
    branch: bool,
) -> Result<Scope, pageon_env::NetError> {
    serving.grant.apply(req)?;
    req.labels.retain(|l| !l.starts_with("secret:"));
    // The transport writes the message's framing and its host; a page's scripts may not either.
    req.headers.retain(|(k, _)| {
        ![
            "host",
            "content-length",
            "transfer-encoding",
            "connection",
            "upgrade",
            "te",
            "trailer",
        ]
        .iter()
        .any(|h| k.eq_ignore_ascii_case(h))
    });
    // A branch's reads do not make origins known: the real first request to an
    // origin keeps its `first-contact` label (and the guard's look).
    if branch {
        req.labels.push("lookahead".into());
    }
    // Cookies go along a realtime handshake as for its http(s) URL.
    let mut url = url::Url::parse(&req.url).ok();
    if let Some(u) = &mut url {
        let http = match u.scheme() {
            "ws" => Some("http"),
            "wss" => Some("https"),
            _ => None,
        };
        if let Some(http) = http {
            let _ = u.set_scheme(http);
        }
    }
    let scope = req.cookie_scope.clone();
    if let (Some(u), Some(sc)) = (&url, &scope) {
        jar.attach(req, u, sc);
    }
    Ok((url, scope))
}

/// Answers one `Env` call of the content process, deciding from the command being served
/// what the content process may have (P-04): never its word for the private network,
/// secrets, steps or `secret:` labels.
pub(super) fn answer<E: Env>(
    env: &E,
    serving: &mut Serving,
    jar: &mut BrokerJar,
    branch: bool,
    call: EnvCall,
) -> EnvReply {
    match call {
        // Reads only; each prepared as one `Fetch` would be.
        EnvCall::FetchAll(reqs) if reqs.iter().all(|r| r.method == "GET" && !r.is_write()) => {
            let mut scopes = Vec::with_capacity(reqs.len());
            let mut sent = Vec::with_capacity(reqs.len());
            for mut req in reqs {
                scopes.push(prepare(&mut req, serving, jar, branch).inspect(|_| sent.push(req)));
            }
            let mut answers = env.fetch_all(&sent).into_iter();
            let answers = scopes
                .into_iter()
                .map(|scope| {
                    let (url, scope) = scope?;
                    let mut r = answers
                        .next()
                        .unwrap_or_else(|| Err(pageon_env::NetError::Network("no answer".into())));
                    if let (Ok(resp), Some(u)) = (&mut r, &url) {
                        jar.take(&mut resp.headers, u, scope.as_ref());
                    }
                    r
                })
                .collect();
            EnvReply::FetchAll(Some(answers))
        }
        EnvCall::FetchAll(_) => EnvReply::FetchAll(None),
        // Prepared as a `Fetch` under the command that begins them; a lookahead decides
        // each request on its own.
        EnvCall::Begin { mut req, now } if !branch && jar.begun.len() < MAX_IN_FLIGHT => {
            let (url, scope) = match prepare(&mut req, serving, jar, branch) {
                Ok(s) => s,
                Err(e) => return EnvReply::Begun(Some(pageon_env::Begun::Done(Err(e)))),
            };
            let begun = env.begin(&req, now);
            match begun {
                Some(pageon_env::Begun::Ticket(t)) => {
                    jar.begun.insert(t, (url, scope));
                    EnvReply::Begun(Some(pageon_env::Begun::Ticket(t)))
                }
                Some(pageon_env::Begun::Done(mut r)) => {
                    if let (Ok(resp), Some(u)) = (&mut r, &url) {
                        jar.take(&mut resp.headers, u, scope.as_ref());
                    }
                    EnvReply::Begun(Some(pageon_env::Begun::Done(r)))
                }
                None => EnvReply::Begun(None),
            }
        }
        EnvCall::Begin { .. } => EnvReply::Begun(None),
        EnvCall::Arrivals { now, wait_ms } => {
            let mut a = env.arrivals(now, wait_ms);
            a.answers.retain_mut(|(t, r)| {
                let Some((url, scope)) = jar.begun.remove(t) else {
                    return false;
                };
                if let (Ok(resp), Some(u)) = (r, &url) {
                    jar.take(&mut resp.headers, u, scope.as_ref());
                }
                true
            });
            EnvReply::Arrivals(a)
        }
        EnvCall::Fetch(mut req) => {
            let (url, scope) = match prepare(&mut req, serving, jar, branch) {
                Ok(s) => s,
                Err(e) => return EnvReply::Fetch(Err(e)),
            };
            let mut r = env.fetch(&req);
            if let (Ok(resp), Some(u)) = (&mut r, &url) {
                jar.take(&mut resp.headers, u, scope.as_ref());
            }
            EnvReply::Fetch(r)
        }
        EnvCall::Now => {
            let now = env.now_ms();
            if let Ok(t) = &now {
                jar.now = *t;
            }
            EnvReply::Num(now)
        }
        EnvCall::Random => EnvReply::Num(env.random_u64()),
        EnvCall::Secret { name, origin } => match serving.secrets.iter().position(|n| *n == name) {
            Some(i) => {
                serving.secrets.remove(i);
                EnvReply::Secret(env.secret(&name, &origin))
            }
            None => EnvReply::Secret(Err(pageon_env::NetError::Blocked(format!(
                "secret://{name} was not asked for by the agent (only a type action may use it)"
            )))),
        },
        EnvCall::File { name, origin } => match serving.files.iter().position(|n| *n == name) {
            Some(i) => {
                serving.files.remove(i);
                EnvReply::File(env.file(&name, &origin))
            }
            None => EnvReply::File(Err(pageon_env::NetError::Blocked(format!(
                "file \"{name}\" was not asked for by the agent (only an upload may use it)"
            )))),
        },
        EnvCall::Passkey(call) => EnvReply::Passkey(match &*call {
            pageon_env::PasskeyCall::Available => env.passkey(&call),
            _ if serving.passkeys => env.passkey(&call),
            _ => Ok(pageon_env::PasskeyReply::Refused {
                name: "NotAllowedError".into(),
                message: "passkeys are used only during the agent's actions".into(),
            }),
        }),
        EnvCall::Stream(call) => EnvReply::Stream(stream(env, serving, jar, branch, *call)),
        EnvCall::Preconnect(req) => {
            // Only the URL and method come from the content process; the grant is the
            // command's. A lookahead opens nothing.
            if !branch && req.method == "GET" && serving.preconnects < MAX_PRECONNECTS {
                serving.preconnects += 1;
                let mut hint = pageon_env::Request::get(&req.url);
                hint.source = req.source.clone();
                if serving.grant.apply(&mut hint).is_ok() {
                    env.preconnect(&hint);
                }
            }
            EnvReply::Flag(true)
        }
        EnvCall::Hurry(mut tickets) => {
            // Only what this content process began and still waits for.
            tickets.retain(|t| jar.begun.contains_key(t));
            if !branch && !tickets.is_empty() {
                env.hurry(&tickets);
            }
            EnvReply::Flag(true)
        }
        EnvCall::Records => EnvReply::Flag(env.recorder().is_some()),
        EnvCall::Profile => EnvReply::Profile(env.profile()),
        EnvCall::Step(mut step) => {
            // One step per agent command, described by what the broker sent; the content
            // process supplies only what it observed.
            if let Some((action, input)) = serving.step.take()
                && let Some(r) = env.recorder()
            {
                let opens = input.get("open").is_some();
                step.action = action;
                step.input = input;
                step.tab = (!opens).then(|| serving.tab.unwrap_or(r.len()));
                step.closed.clear();
                serving.recorded = r.step(*step);
            }
            EnvReply::Flag(true)
        }
    }
}

/// A realtime connection call of the content process. A lookahead branch opens nothing,
/// receives nothing and closes nothing of the real page (its sends never get here: they are
/// held); otherwise as for a fetch: the broker's `allow_private`, its `HttpOnly` cookies on the
/// handshake, no labels from the content process.
pub(super) fn stream<E: Env>(
    env: &E,
    serving: &Serving,
    jar: &mut BrokerJar,
    branch: bool,
    call: pageon_env::StreamCall,
) -> Result<pageon_env::StreamReply, pageon_env::NetError> {
    use pageon_env::{StreamCall, StreamReply};
    match call {
        StreamCall::Open { mut req, kind } => {
            if branch {
                return Err(pageon_env::NetError::Blocked(
                    "a lookahead does not open realtime connections".into(),
                ));
            }
            let (http, scope) = prepare(&mut req, serving, jar, branch)?;
            let url = req.url.clone();
            let mut r = env.stream(&StreamCall::Open { req, kind });
            if let Ok(StreamReply::Opened { id, headers, .. }) = &mut r {
                jar.streams.insert(*id, url);
                if let Some(u) = &http {
                    jar.take(headers, u, scope.as_ref());
                }
            }
            r
        }
        StreamCall::Send { id, mut req, text } => {
            // The connection ID selects the real destination. Never let a renderer
            // substitute another origin or label a frame as a read.
            if req.method != "SEND" || jar.streams.get(&id) != Some(&req.url) {
                return Err(pageon_env::NetError::Blocked("invalid stream send".into()));
            }
            // Cookies belong to the handshake.
            req.cookie_scope = None;
            prepare(&mut req, serving, jar, branch)?;
            env.stream(&StreamCall::Send { id, req, text })
        }
        StreamCall::Close { .. } if branch => Ok(StreamReply::Done),
        StreamCall::Poll { .. } if branch => Ok(StreamReply::Events(Vec::new())),
        StreamCall::Close { id, code, reason } => {
            jar.streams.remove(&id);
            env.stream(&StreamCall::Close { id, code, reason })
        }
        poll @ StreamCall::Poll { .. } => env.stream(&poll),
    }
}

/// The `HttpOnly` cookies, kept by the broker only: the content process never sees them
/// (P-04). Its clock is the last time the broker gave the content process (deterministic
/// in replay).
#[derive(Debug, Default, Clone)]
pub(crate) struct BrokerJar {
    pub(super) jar: pageon_net::cookie::Jar,
    pub(super) now: u64,
    /// Begun reads in flight: ticket → the URL and cookie scope their answer's cookies take.
    pub(super) begun: std::collections::HashMap<u64, Scope>,
    /// Site and name of cookies servers set without `HttpOnly`: they live in the content
    /// process.
    pub(super) plain: std::collections::BTreeSet<(String, String)>,
    /// The realtime connections the broker holds for the session (closed on a clear).
    pub(super) streams: std::collections::BTreeMap<u64, String>,
}

impl BrokerJar {
    pub(super) fn cx<'a>(
        url: &'a url::Url,
        scope: &'a pageon_env::CookieScope,
    ) -> pageon_net::cookie::Context<'a> {
        pageon_net::cookie::Context {
            url,
            top_site: &scope.top_site,
            same_site: scope.same_site,
            top_level_safe_nav: scope.top_level_safe_nav,
            script: false,
        }
    }

    /// Adds the broker's cookies for `url` to a request that carries cookies. The two jars
    /// answer as one: a cookie a script made under the name of an `HttpOnly` one is not sent.
    pub(super) fn attach(
        &self,
        req: &mut pageon_env::Request,
        url: &url::Url,
        scope: &pageon_env::CookieScope,
    ) {
        let cx = Self::cx(url, scope);
        let ours = self.jar.header(&cx, self.now);
        if ours.is_empty() {
            return;
        }
        let names: Vec<&str> = self
            .jar
            .matching(&cx, self.now)
            .iter()
            .map(|c| c.name.as_str())
            .collect();
        let mut pairs: Vec<String> = Vec::new();
        let site = pageon_net::site::site(url);
        req.headers.retain(|(k, v)| {
            let cookie = k.eq_ignore_ascii_case("cookie");
            if cookie {
                pairs.extend(
                    v.split(';')
                        .map(str::trim)
                        .filter(|p| {
                            let name = p.split_once('=').map_or("", |(n, _)| n);
                            !p.is_empty()
                                && (!names.contains(&name)
                                    || self.plain.contains(&(site.clone(), name.to_owned())))
                        })
                        .map(str::to_string),
                );
            }
            !cookie
        });
        pairs.push(ours);
        req.headers.push(("cookie".into(), pairs.join("; ")));
    }

    /// Takes the `HttpOnly` cookies out of a response, stored when the request carried
    /// cookies. One jar's rules hold over both: the later of two cookies with the same name,
    /// domain and path replaces the other.
    pub(super) fn take(
        &mut self,
        headers: &mut Vec<(String, String)>,
        url: &url::Url,
        scope: Option<&pageon_env::CookieScope>,
    ) {
        let now = self.now;
        let site = pageon_net::site::site(url);
        headers.retain_mut(|(k, v)| {
            if !k.eq_ignore_ascii_case("set-cookie") {
                return true;
            }
            let ours = pageon_env::is_http_only(v);
            // Without credentials no cookie is stored, here or there.
            let Some(sc) = scope else { return !ours };
            let name = v
                .split(['=', ';'])
                .next()
                .unwrap_or_default()
                .trim()
                .to_string();
            let stored = self.jar.set(v, &Self::cx(url, sc), now).is_ok();
            self.jar.retain(|c| c.http_only);
            if !ours {
                if stored {
                    self.plain.insert((site.clone(), name));
                }
                return true;
            }
            if !stored || !self.plain.remove(&(site.clone(), name.clone())) {
                return false;
            }
            // The content process holds a cookie of that name: it goes, unnamed otherwise.
            let place: String = v
                .split(';')
                .skip(1)
                .filter(|a| {
                    let a = a.trim().to_ascii_lowercase();
                    ["domain=", "path=", "samesite=", "secure", "partitioned"]
                        .iter()
                        .any(|p| a.starts_with(p))
                })
                .map(|a| format!(";{a}"))
                .collect();
            *v = format!("{name}={place}; Max-Age=0");
            true
        });
    }
}

/// Appends `items` to the array at `path` of the reply with id `id` among `out`.
pub(super) fn merge_reply(
    out: &mut [String],
    id: &serde_json::Value,
    path: &[&str],
    items: Vec<serde_json::Value>,
) {
    if items.is_empty() {
        return;
    }
    for m in out.iter_mut() {
        let Ok(mut v) = serde_json::from_str::<serde_json::Value>(m) else {
            continue;
        };
        if v["id"] != *id {
            continue;
        }
        let mut at = &mut v;
        for k in path {
            at = &mut at[*k];
        }
        if let Some(a) = at.as_array_mut() {
            a.extend(items);
            *m = v.to_string();
        }
        return;
    }
}
