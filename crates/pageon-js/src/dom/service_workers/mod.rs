//! Service workers. A worker runs in the engine of the page that uses it, on its thread and
//! virtual clock, in a context of its own: a browser may stop a worker that has nothing to do
//! and start it again, so each page having an instance is what sites are written for. What
//! outlives a page (registrations, scripts, caches) is the session's
//! ([`pageon_net::service_workers`], [`pageon_net::caches`]).
//!
//! Requests of a document it controls are asked of it first ([`Engine::request`]); what the
//! loader waits for runs the worker alone until it answers ([`Engine::get`]).

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use pageon_env::Env;
use pageon_net::caches::Kept;
use pageon_net::service_workers::{Registration, State, Version, allowed};
use pageon_net::{Client, Dest, FetchError, FetchRequest, Fetched, Mode, Redirect, ServiceWorkers};
use url::Url;

use crate::cv::{Cx, Out};
use crate::dom::broadcast::storage_key;
use crate::dom::services::News;
use crate::modules::{ScriptJob, is_js_mime};
use crate::realm::{Done, Due, Mail, Parked, Pending, Realm, Shared, Target};
use crate::{Engine, PageErrorKind, RealmConfig};

mod host;
pub(crate) use host::load;

/// The longest a worker may take over an answer while it waits for no request of its own
/// (ms, the page's clock); then the request goes to the network.
pub const LIMIT_MS: f64 = 5_000.0;

/// Most tasks a worker runs for one answer.
const MAX_TASKS: usize = 10_000;

/// Requests asked of workers at once in one engine; further ones go to the network.
const MAX_ASKED: usize = 4_096;

/// Marks the tickets of requests that a worker was asked for.
const TICKET: u64 = 1 << 63;

/// The generations of workers as network clients: no document has one of these.
const GENERATIONS: u64 = 1 << 40;

/// Whether `ticket` waits for a worker.
pub(crate) fn asked(ticket: u64) -> bool {
    ticket & TICKET != 0
}

/// A promise of a realm that waits for a registration.
#[derive(Debug, Clone, Copy)]
pub struct Job {
    realm: usize,
    id: u64,
}

/// What the engine does for the script side.
#[derive(Debug)]
pub enum Work {
    /// `register()`.
    Register {
        /// Whose promise.
        job: Job,
        /// The script.
        url: Url,
        /// The start of the addresses.
        scope: Url,
        /// `type: "module"`.
        module: bool,
        /// `updateViaCache`.
        via: String,
    },
    /// Looks for a new version of a registration.
    Update {
        /// The realm that asked.
        realm: usize,
        /// The registration.
        registration: u64,
        /// Whose promise, if there is one.
        job: Option<Job>,
    },
    /// The scripts of a new version are here.
    Install(u64),
    /// An `install` or `activate` event is over.
    Done {
        /// The worker's realm.
        realm: usize,
        /// The version.
        version: u64,
        /// `install`, or `activate`.
        install: bool,
        /// Everything it waited for went well.
        ok: bool,
    },
    /// Looks whether the waiting version may take over.
    Promote {
        /// The realm that asked.
        realm: usize,
        /// The registration.
        registration: u64,
        /// Whose promise (`skipWaiting()`), if there is one.
        job: Option<Job>,
    },
    /// A message for a worker.
    Post {
        /// The sender.
        realm: usize,
        /// The version.
        version: u64,
        /// The message.
        data: Vec<u8>,
        /// Its ports.
        ports: Vec<u64>,
        /// The document that sent it.
        from: Option<usize>,
    },
}

/// What the script side of a realm is told.
#[derive(Debug)]
pub enum Tell {
    /// A promise's registration, or the name and text of its error.
    Job(u64, Result<host::Seen, (&'static str, String)>),
    /// The versions of a registration changed; whether a new one was found.
    Registration(host::Seen, bool),
    /// The state of a version.
    State(host::Info),
    /// The version that controls the document, and whether it is an event.
    Controller(Option<host::Info>, bool),
    /// A message of a worker for a document.
    Message {
        /// The message.
        data: Vec<u8>,
        /// Its ports.
        ports: Vec<u64>,
        /// The worker.
        from: host::Info,
    },
    /// A message for the worker.
    Post {
        /// The message.
        data: Vec<u8>,
        /// Its ports.
        ports: Vec<u64>,
        /// The document that sent it.
        from: Option<usize>,
    },
    /// The worker's `install` or `activate` event.
    Run(u64, &'static str),
}

/// How a worker answered.
#[derive(Debug)]
pub enum Answer {
    /// Not yet.
    Waiting,
    /// It leaves the request to the network.
    Network,
    /// With this response.
    Kept(Box<Kept>),
    /// It failed.
    Failed(String),
}

/// A request a worker was asked for.
#[derive(Debug)]
struct Asked {
    id: u64,
    req: FetchRequest,
    /// The worker's realm.
    realm: usize,
    since: f64,
    answer: Answer,
}

/// A new version whose scripts are on their way.
#[derive(Debug)]
struct Coming {
    id: u64,
    realm: usize,
    jobs: Vec<Job>,
    key: String,
    url: Url,
    scope: Url,
    module: bool,
    via: String,
    /// The version it replaces, if its script is another one.
    old: Option<Rc<Version>>,
    script: String,
    headers: Vec<(String, String)>,
    imports: BTreeMap<String, (String, String)>,
    /// Imports that are not here yet.
    missing: usize,
}

/// The service workers of an engine.
#[derive(Debug, Default)]
pub struct Service {
    last: u64,
    /// The versions that run here, each with its realm.
    running: Vec<(Rc<Version>, usize)>,
    /// Which version controls a document, by its generation as a network client.
    controlled: BTreeMap<u64, (Rc<Version>, Rc<()>)>,
    asked: Vec<Asked>,
    coming: Vec<Coming>,
    /// What waits for an installation at the same scope: the site, the scope and the work.
    later: Vec<(String, Url, Work)>,
}

impl Service {
    fn number(&mut self) -> u64 {
        self.last += 1;
        self.last
    }

    fn controller(&self, generation: u64) -> Option<&Rc<Version>> {
        self.controlled.get(&generation).map(|(v, _)| v)
    }

    fn control(&mut self, generation: u64, v: &Rc<Version>) -> Option<Work> {
        let held = (v.clone(), v.users.clone());
        let before = self.controlled.insert(generation, held);
        self.released(before)
    }

    /// A document has left the version `held`: what there is to do when it was the last.
    fn released(&self, held: Option<(Rc<Version>, Rc<()>)>) -> Option<Work> {
        let (v, user) = held?;
        drop(user);
        (!v.used()).then_some(())?;
        Some(Work::Promote {
            realm: self.realm_of(v.id)?,
            registration: v.registration,
            job: None,
        })
    }

    fn realm_of(&self, version: u64) -> Option<usize> {
        let mut all = self.running.iter();
        all.find(|(v, _)| v.id == version).map(|(_, r)| *r)
    }

    fn answer(&mut self, id: u64, answer: Answer) {
        if let Some(a) = self.asked.iter_mut().find(|a| a.id == id)
            && matches!(a.answer, Answer::Waiting)
        {
            a.answer = answer;
        }
    }

    /// Whether the worker of `realm` owes an answer.
    fn owes(&self, realm: usize) -> bool {
        let mut all = self.asked.iter();
        all.any(|a| a.realm == realm && matches!(a.answer, Answer::Waiting))
    }

    /// Whether `realm` runs a service worker.
    fn runs(&self, realm: usize) -> bool {
        self.running.iter().any(|(_, r)| *r == realm)
    }

    /// Whether the answer to `ticket` is here.
    pub(crate) fn answered(&self, ticket: u64) -> bool {
        let id = ticket & !TICKET;
        let asked = self.asked.iter().find(|a| a.id == id);
        asked.is_none_or(|a| !matches!(a.answer, Answer::Waiting))
    }

    /// Whether nothing on the page waits for what `p` asks: a version being installed, or a
    /// worker that owes no answer.
    pub(crate) fn behind(&self, p: &Pending) -> bool {
        matches!(p.done, Done::Service(..)) || (self.runs(p.realm) && !self.owes(p.realm))
    }

    /// The document of `generation` is gone.
    fn leave(&mut self, generation: u64) -> Option<Work> {
        let held = self.controlled.remove(&generation);
        let of = |r: &FetchRequest| r.client.as_ref().map_or(0, |c| c.generation);
        self.asked.retain(|a| of(&a.req) != generation);
        self.released(held)
    }
}

impl Shared {
    fn do_service(&mut self, work: Option<Work>) {
        let work = work.map(|w| ScriptJob::Service(Box::new(w)));
        self.scripts.extend(work);
    }

    /// The document of `generation` is gone.
    pub(crate) fn leave_service(&mut self, generation: u64) {
        let work = self.service.leave(generation);
        self.do_service(work);
    }

    fn control(&mut self, generation: u64, v: &Rc<Version>) {
        let work = self.service.control(generation, v);
        self.do_service(work);
    }

    /// An installation at `scope` is over: the next one's turn.
    fn next_service(&mut self, key: &str, scope: &Url) {
        let later = &mut self.service.later;
        if let Some(i) = later.iter().position(|(k, s, _)| k == key && s == scope) {
            let work = later.remove(i).2;
            self.do_service(Some(work));
        }
    }
}

/// The name of a document for its worker.
pub(super) fn client_id(generation: u64) -> String {
    format!("{generation:08x}-0000-4000-8000-000000000000")
}

/// The engine's documents a worker of their site may see.
pub(super) fn documents(of: &Realm) -> Vec<Rc<Realm>> {
    let key = storage_key(of);
    let sh = of.shared.borrow();
    let all = sh.realms.iter().filter_map(std::rc::Weak::upgrade);
    all.filter(|r| r.worker.is_none())
        .filter(|r| {
            let st = r.st.borrow();
            !st.closed && !st.client.opaque() && st.url.starts_with("http")
        })
        .filter(|r| storage_key(r) == key)
        .collect()
}

/// What a worker is told of a document: name, address, frame type, focus, whether it controls
/// it.
fn client_out(r: &Realm, controlled: bool) -> Out {
    let st = r.st.borrow();
    let top = st.frame.as_ref().is_none_or(|(_, own)| *own == 0);
    let kind = if top { "top-level" } else { "nested" };
    Out::List(vec![
        Out::Str(client_id(st.client.generation)),
        Out::Str(st.url.clone()),
        Out::Str(kind.into()),
        Out::Bool(top),
        Out::Bool(controlled),
    ])
}

fn tell(sh: &mut Shared, realm: usize, what: Tell) {
    sh.post(Mail::News {
        realm,
        news: News::Service(Box::new(what)),
    });
}

/// Hands news to the script side: a function's name and its arguments.
pub(crate) fn deliver(cx: &mut Cx<'_, '_, '_>, news: Tell) -> crate::cv::R<()> {
    let Some(f) = cx.st().service_news.clone() else {
        return Ok(());
    };
    let info = host::info_out;
    let open = |cx: &mut Cx<'_, '_, '_>, data: &[u8], ports: &[u64]| {
        let (data, ports) = crate::dom::basics::receive(cx, data, ports)?;
        let ports = ports
            .into_iter()
            .map(|p| Out::Obj(crate::cv::Obj::Slab(p)))
            .collect();
        Ok::<_, crate::cv::Error>((Out::Value(data), Out::List(ports)))
    };
    let (kind, args) = match news {
        Tell::Job(id, Ok(r)) => ("job", vec![Out::Num(id as f64), host::seen_out(r)]),
        Tell::Job(id, Err((name, text))) => (
            "job",
            vec![
                Out::Num(id as f64),
                Out::Null,
                Out::Str(name.into()),
                Out::Str(text),
            ],
        ),
        Tell::Registration(r, found) => ("registration", vec![host::seen_out(r), Out::Bool(found)]),
        Tell::State(v) => ("state", vec![info(v)]),
        Tell::Controller(v, event) => (
            "controller",
            vec![v.map_or(Out::Null, info), Out::Bool(event)],
        ),
        Tell::Message { data, ports, from } => {
            let (data, ports) = open(cx, &data, &ports)?;
            ("message", vec![data, ports, info(from)])
        }
        Tell::Post { data, ports, from } => {
            let (data, ports) = open(cx, &data, &ports)?;
            let from = from.and_then(|from| {
                let all = documents(&cx.realm);
                let of = all.iter().find(|r| r.id == from)?;
                Some(client_out(of, true))
            });
            ("message", vec![data, ports, from.unwrap_or(Out::Null)])
        }
        Tell::Run(id, what) => (what, vec![Out::Num(id as f64)]),
    };
    call(cx, &f, kind, args)
}

fn call(
    cx: &mut Cx<'_, '_, '_>,
    f: &crate::cv::Value,
    kind: &str,
    args: Vec<Out>,
) -> crate::cv::R<()> {
    let mut all = vec![cx.str(kind).into()];
    all.extend(args.into_iter().map(|a| cx.js_value(a)));
    let this = v8::undefined(cx.scope).into();
    // As in a browser, microtasks run after each listener, while the event is still on its way.
    crate::cv::engine_script(|| cx.invoke(f, this, &all)).map(|_| ())
}

/// `clients.claim()`: the worker controls the documents its registration is the one for.
fn claim(cx: &Cx<'_, '_, '_>, v: &Rc<Version>) {
    let key = storage_key(&cx.realm);
    let net = cx.st().net.clone();
    if net.borrow().service_workers != ServiceWorkers::On {
        return;
    }
    for r in documents(&cx.realm) {
        let (url, generation) = {
            let st = r.st.borrow();
            (Url::parse(&st.url), st.client.generation)
        };
        let Ok(url) = url else { continue };
        let of = net.borrow_mut().workers.matching(&key, &url);
        if of.is_none_or(|of| of.id != v.registration) {
            continue;
        }
        let mut sh = cx.realm.shared.borrow_mut();
        if sh
            .service
            .controller(generation)
            .is_some_and(|c| c.id == v.id)
        {
            continue;
        }
        sh.control(generation, v);
        let info = host::version_info(v);
        tell(&mut sh, r.id, Tell::Controller(Some(info), true));
    }
}

/// An answer of the network for a version that comes: its script (`None`) or an import.
pub(crate) fn arrived(
    cx: &mut Cx<'_, '_, '_>,
    id: u64,
    import: Option<String>,
    result: Result<Fetched, FetchError>,
) {
    let mut sh = cx.realm.shared.borrow_mut();
    let Some(i) = sh.service.coming.iter().position(|c| c.id == id) else {
        return;
    };
    let c = &mut sh.service.coming[i];
    if let Some(asked) = import {
        c.missing -= 1;
        // One that did not load is asked for again when the script runs, and fails there.
        if let Ok(f) = result
            && (200..300).contains(&f.status)
            && is_js_mime(f.header("content-type").unwrap_or_default())
        {
            let text = String::from_utf8_lossy(&f.body).into_owned();
            c.imports.insert(asked, (f.url.to_string(), text));
        }
    } else {
        let what = format!(
            "Failed to register a ServiceWorker for scope ('{}') with script ('{}'): ",
            c.scope, c.url
        );
        match checked(&c.url, &c.scope, result) {
            Err((name, why)) => {
                let c = sh.service.coming.remove(i);
                sh.next_service(&c.key, &c.scope);
                for j in c.jobs {
                    let error = Err((name, format!("{what}{why}")));
                    tell(&mut sh, j.realm, Tell::Job(j.id, error));
                }
                return;
            }
            Ok((text, headers)) => (c.script, c.headers) = (text, headers),
        }
        let same = |old: &Rc<Version>| old.url == c.url && old.script == c.script;
        if !c.old.as_ref().is_some_and(same) && !c.module {
            let mut client = cx.realm.st.borrow().client.clone();
            let (realm, wanted) = (c.realm, imports(&c.script, &c.url));
            c.missing = wanted.len();
            client.generation = 0;
            client.policies = policies(&client, &c.url, &c.headers);
            let fresh = c.via == "none";
            for url in wanted {
                let asked = Some(url.to_string());
                let mut req = FetchRequest::subresource(url, Dest::Script, client.clone());
                if fresh {
                    req.cache = pageon_net::CacheMode::NoCache;
                }
                sh.requests.push_back(Pending {
                    realm,
                    req,
                    arrived: false,
                    again: false,
                    answer: None,
                    done: Done::Service(id, asked),
                });
            }
        }
    }
    if sh.service.coming[i].missing == 0 {
        let w = Box::new(Work::Install(id));
        sh.scripts.push_back(ScriptJob::Service(w));
    }
}

/// The headers of an answer, as sent.
type Headers = Vec<(String, String)>;

/// The text of a worker's script and its headers, if its server lets it be one for `scope`.
fn checked(
    url: &Url,
    scope: &Url,
    result: Result<Fetched, FetchError>,
) -> Result<(String, Headers), (&'static str, String)> {
    let f = result.map_err(|e| {
        let (name, why) = match e {
            FetchError::Redirect(_) => (
                "SecurityError",
                "The script resource is behind a redirect, which is disallowed.",
            ),
            e if e.by_policy() => ("SecurityError", "The page's policy refuses the script."),
            _ => (
                "TypeError",
                "An unknown error occurred when fetching the script.",
            ),
        };
        (name, why.to_string())
    })?;
    if !(200..300).contains(&f.status) {
        let why = format!(
            "A bad HTTP response code ({}) was received when fetching the script.",
            f.status
        );
        return Err(("TypeError", why));
    }
    let mime = f.header("content-type").unwrap_or_default();
    let mime = mime.split(';').next().unwrap_or_default().trim();
    if !is_js_mime(mime) {
        let why = if mime.is_empty() {
            "The script does not have a MIME type.".into()
        } else {
            format!("The script has an unsupported MIME type ('{mime}').")
        };
        return Err(("SecurityError", why));
    }
    allowed(url, scope, f.header("service-worker-allowed")).map_err(|most| {
        let why = format!(
            "The path of the provided scope ('{}') is not under the max scope allowed ('{most}'). Adjust the scope, move the Service Worker script, or use the Service-Worker-Allowed HTTP header to allow the scope.",
            scope.path()
        );
        ("SecurityError", why)
    })?;
    Ok((String::from_utf8_lossy(&f.body).into_owned(), f.headers))
}

/// The addresses that `importScripts("…")` calls name in `script`: asked for before the script
/// runs, so that it does not hold the page for them. A guess: one it misses is fetched by the
/// call.
fn imports(script: &str, base: &Url) -> Vec<Url> {
    let mut found = Vec::new();
    for (at, call) in script.match_indices("importScripts(") {
        let mut rest = &script[at + call.len()..];
        while found.len() < 64 {
            rest = rest.trim_start_matches([' ', '\n', '\r', '\t', ',']);
            let Some(quote) = rest.chars().next().filter(|q| matches!(q, '"' | '\'')) else {
                break;
            };
            let Some(end) = rest[1..].find(quote) else {
                break;
            };
            let url = base.join(&rest[1..=end]).ok();
            found.extend(url.filter(|u| matches!(u.scheme(), "http" | "https")));
            rest = &rest[end + 2..];
        }
    }
    found.dedup();
    found
}

/// What a request gets for a worker's answer.
fn fetched(k: Kept, req: &FetchRequest) -> Result<Fetched, String> {
    let document = req.mode == Mode::Navigate;
    let cached = k.at > 0;
    let reads = matches!(req.dest, Dest::Fetch | Dest::Xhr | Dest::Beacon);
    let url = Url::parse(&k.url).ok();
    // A document is the one asked for, whichever file the worker gave; what the network gave
    // for a navigation that was sent on is of its own address.
    let url = match url {
        Some(u) if !document || (k.redirected && !cached) => u,
        _ => req.url.clone(),
    };
    let mut f = Fetched {
        kind: k.kind,
        status: k.status,
        status_text: k.status_text,
        headers: k.headers,
        body: k.body.map_or_else(Vec::new, |b| {
            Rc::try_unwrap(b).unwrap_or_else(|b| b.to_vec())
        }),
        redirected: k.redirected && !document,
        chain: vec![url.to_string()],
        url,
        referrer: String::new(),
        hidden: k.hidden.clone(),
        kept: cached.then_some(k.at),
    };
    if document {
        // What another site lets a script read is not its document.
        if k.redirected && k.kind == pageon_net::Kind::Cors {
            return Err("a redirected response of another site was used for a page".into());
        }
    } else if k.redirected && req.redirect != Redirect::Follow {
        return Err(
            "a redirected response was used for a request whose redirect mode is not \"follow\""
                .into(),
        );
    } else if f.sends_to().is_some() {
        if req.redirect != Redirect::Manual {
            return Err("a redirect was given for a request that is not a page's".into());
        }
        f.kind = pageon_net::Kind::OpaqueRedirect;
        (f.status, f.status_text) = (0, String::new());
        (f.headers, f.body) = (Vec::new(), Vec::new());
        return Ok(f);
    }
    match k.kind {
        pageon_net::Kind::Opaque => {
            let Some(h) = k.hidden else {
                return Err("the opaque response is empty".into());
            };
            // Another site's document is shown at its own address, or not at all.
            let may = if document {
                h.document && !cached
            } else {
                req.mode == Mode::NoCors
            };
            if !may {
                return Err(
                    "an \"opaque\" response was used for a request whose type is not no-cors"
                        .into(),
                );
            }
            if !reads {
                f.kind = pageon_net::Kind::Basic;
                f.status = h.status;
                f.headers = h.headers.clone();
                f.body = h.body.clone();
                f.hidden = None;
            }
        }
        pageon_net::Kind::OpaqueRedirect if req.redirect != Redirect::Manual => {
            return Err("a redirect was used for a request that does not follow one".into());
        }
        pageon_net::Kind::Cors if req.mode == Mode::SameOrigin => {
            return Err(
                "a \"cors\" response was used for a request whose type is same-origin".into(),
            );
        }
        pageon_net::Kind::OpaqueRedirect => {}
        _ if k.status == 0 => return Err("an error response was given".into()),
        _ => {}
    }
    if !req.pass.holds(&f.body) {
        return Err("the answer does not match the request's integrity".into());
    }
    Ok(f)
}

/// Whether two requests are the same one, asked for again.
fn same(a: &FetchRequest, b: &FetchRequest) -> bool {
    let of = |r: &FetchRequest| r.client.as_ref().map_or(0, |c| c.generation);
    a.url == b.url
        && a.method == b.method
        && a.dest == b.dest
        && a.mode == b.mode
        && of(a) == of(b)
        && a.headers == b.headers
        && a.body == b.body
}

impl Engine {
    /// Whether any document of the engine has a worker.
    pub fn serves(&self) -> bool {
        !self.shared.borrow().service.controlled.is_empty()
    }

    /// The worker that answers `req`, and its realm.
    fn server(&self, req: &FetchRequest) -> Option<(Rc<Version>, usize)> {
        let sh = self.shared.borrow();
        let s = &sh.service;
        if s.controlled.is_empty() || req.again || !matches!(req.url.scheme(), "http" | "https") {
            return None;
        }
        if matches!(
            req.dest,
            Dest::Document
                | Dest::Frame
                | Dest::Robots
                | Dest::WebSocket
                | Dest::EventSource
                | Dest::ServiceWorker
        ) {
            return None;
        }
        let client = req.client.as_ref()?;
        let v = s
            .controller(client.generation)
            .filter(|v| v.fetches.get())?;
        let refused = client
            .policies
            .request(req.dest, &req.url, &req.url, &req.pass);
        // What the page's policy refuses is refused, and told, on the way to the network.
        if !refused.is_empty() {
            return None;
        }
        Some((v.clone(), s.realm_of(v.id)?))
    }

    /// Asks the worker in `realm` for `req`; the number of the question.
    fn ask(&mut self, realm: usize, v: &Version, req: &FetchRequest, next: String) -> u64 {
        let id = {
            let mut sh = self.shared.borrow_mut();
            let (id, since) = (sh.service.number(), sh.now);
            sh.service.asked.push(Asked {
                id,
                req: req.clone(),
                realm,
                since,
                answer: Answer::Waiting,
            });
            id
        };
        let from = req.client.as_ref().filter(|_| req.mode != Mode::Navigate);
        let from = from.map(|c| client_id(c.generation)).unwrap_or_default();
        let (_, fired) = self.guarded(|e| {
            e.with_cx(realm, |cx| {
                let Some(f) = cx.st().service_news.clone() else {
                    return;
                };
                let request = Out::Obj(host::request(cx, req));
                let args = vec![Out::Num(id as f64), request, Out::Str(from), Out::Str(next)];
                let _ = call(cx, &f, "fetch", args);
            });
        });
        self.terminated(fired, v.url.as_str());
        if fired {
            self.shared.borrow_mut().service.answer(id, Answer::Network);
        }
        id
    }

    /// Where the question for `req` stands: `Err(ticket)` while the worker works on it, its
    /// answer, or `None` when the network is to be asked.
    fn served(&mut self, req: &FetchRequest) -> Option<Result<Result<Fetched, FetchError>, u64>> {
        let (v, realm) = self.server(req)?;
        let find = |s: &Service| s.asked.iter().position(|a| same(&a.req, req));
        let at = find(&self.shared.borrow().service);
        let at = match at {
            Some(i) => i,
            None => {
                if self.shared.borrow().service.asked.len() >= MAX_ASKED {
                    return None;
                }
                self.ask(realm, &v, req, String::new());
                find(&self.shared.borrow().service)?
            }
        };
        let asked = {
            let mut sh = self.shared.borrow_mut();
            match sh.service.asked[at].answer {
                Answer::Waiting => return Some(Err(sh.service.asked[at].id | TICKET)),
                // It stays until the network has answered.
                Answer::Network => return None,
                _ => sh.service.asked.remove(at),
            }
        };
        Some(Ok(self.given(asked, &v)))
    }

    fn given(&mut self, asked: Asked, v: &Version) -> Result<Fetched, FetchError> {
        let answer = match asked.answer {
            Answer::Kept(k) => fetched(*k, &asked.req),
            Answer::Failed(why) => Err(why),
            _ => Err("no answer".into()),
        };
        answer.map_err(|why| {
            let why = format!("the service worker {} gave no response: {why}", v.url);
            let mut sh = self.shared.borrow_mut();
            sh.error(PageErrorKind::Load, why.clone(), asked.req.url.as_str());
            FetchError::Cors(why)
        })
    }

    /// The network has answered what the worker left to it (not what the worker sent on, which
    /// looks the same and whose question is still open).
    fn forget(&mut self, req: &FetchRequest) {
        let mut sh = self.shared.borrow_mut();
        let asked = &mut sh.service.asked;
        if let Some(i) = asked.iter().position(|a| same(&a.req, req)) {
            asked.remove(i);
        }
    }

    /// The answer to a document's request: its worker's, or the network's. `Err(ticket)`: it
    /// is on its way.
    pub(crate) fn request(
        &mut self,
        net: &RefCell<pageon_net::Net>,
        req: FetchRequest,
        env: &dyn Env,
    ) -> Result<Result<Fetched, FetchError>, u64> {
        if let Some(s) = self.served(&req) {
            return s;
        }
        let now = self.shared.borrow().now as u64;
        let asked = (self.serves() && !req.again).then(|| req.clone());
        let r = net.borrow_mut().fetch_or_wait(env, req, now)?;
        if let Some(req) = asked {
            self.forget(&req);
        }
        Ok(r)
    }

    /// A request that waits for its answer: the worker runs, the page does not.
    pub fn get(
        &mut self,
        net: &RefCell<pageon_net::Net>,
        req: FetchRequest,
        env: &dyn Env,
        now: u64,
    ) -> Result<Fetched, FetchError> {
        loop {
            match self.served(&req) {
                Some(Ok(answer)) => return answer,
                Some(Err(ticket)) => self.attend(ticket, env),
                None => break,
            }
        }
        let asked = (self.serves() && !req.again).then(|| req.clone());
        let r = net.borrow_mut().fetch(env, req, now);
        if let Some(req) = asked {
            self.forget(&req);
        }
        r
    }

    /// Asks the worker for what a document will need, side by side; what it leaves to the
    /// network is given back.
    pub fn ahead(&mut self, reqs: Vec<FetchRequest>, env: &dyn Env) -> Vec<FetchRequest> {
        if !self.serves() {
            return reqs;
        }
        let rest: Vec<_> = reqs
            .into_iter()
            .filter(|r| self.served_later(r).is_none())
            .collect();
        self.send_of_workers(env);
        rest
    }

    fn served_later(&mut self, req: &FetchRequest) -> Option<()> {
        let (v, realm) = self.server(req)?;
        let there = {
            let sh = self.shared.borrow();
            sh.service.asked.iter().any(|a| same(&a.req, req))
        };
        if !there {
            self.ask(realm, &v, req, String::new());
        }
        let sh = self.shared.borrow();
        let a = sh.service.asked.iter().find(|a| same(&a.req, req))?;
        (!matches!(a.answer, Answer::Network)).then_some(())
    }

    /// Sends what the workers ask of the network.
    fn send_of_workers(&mut self, env: &dyn Env) -> bool {
        let of: std::collections::VecDeque<Pending> = {
            let mut sh = self.shared.borrow_mut();
            let sh = &mut *sh;
            let all = std::mem::take(&mut sh.requests);
            let (of, rest) = all.into_iter().partition(|p| sh.service.runs(p.realm));
            sh.requests = rest;
            of
        };
        let any = !of.is_empty();
        for p in of {
            self.send(p, env);
        }
        any
    }

    /// Runs the worker asked with `ticket` until it has answered, or its time is up: then the
    /// network is asked.
    fn attend(&mut self, ticket: u64, env: &dyn Env) {
        let id = ticket & !TICKET;
        let (realm, since) = {
            let sh = self.shared.borrow();
            let Some(a) = sh.service.asked.iter().find(|a| a.id == id) else {
                return;
            };
            (a.realm, a.since)
        };
        let done = move |e: &Self| e.shared.borrow().service.answered(ticket);
        if !self.work(realm, since + LIMIT_MS, done, env) {
            self.give_up(id);
        }
    }

    fn give_up(&mut self, id: u64) {
        let mut sh = self.shared.borrow_mut();
        let Some(a) = sh.service.asked.iter().find(|a| a.id == id) else {
            return;
        };
        let url = a.req.url.to_string();
        sh.service.answer(id, Answer::Network);
        let what = "the service worker gave no answer in time; the network was asked";
        sh.error(PageErrorKind::Load, what, url);
    }

    /// Runs the tasks of one worker until `done`; `false`: nothing it waits for can come, or
    /// the clock is past `limit` and it waits for no request.
    fn work(
        &mut self,
        realm: usize,
        limit: f64,
        done: impl Fn(&Self) -> bool,
        env: &dyn Env,
    ) -> bool {
        for _ in 0..MAX_TASKS {
            if done(self) {
                return true;
            }
            if self.exhausted() {
                return false;
            }
            if self.send_of_workers(env) {
                continue;
            }
            let (next, now, waits) = {
                let sh = self.shared.borrow();
                let waits = sh.waiting.values().flatten();
                let waits = waits
                    .into_iter()
                    .any(|j| matches!(j, Parked::Request(p) if p.realm == realm));
                (sh.next_task_of(realm), sh.now, waits)
            };
            let due = |k: &(Due, bool)| k.0.0 as f64 / 1000.0;
            match next {
                Some(k) if due(&k) <= now => self.one(k),
                _ if waits => {
                    let until = next.as_ref().map_or(now + 60_000.0, due);
                    let wait = (until as u64).saturating_sub(now as u64).max(1);
                    let (waited, came) = self.arrivals(env, wait);
                    let mut sh = self.shared.borrow_mut();
                    sh.now = if came {
                        now + waited.min(wait) as f64
                    } else {
                        now + wait as f64
                    };
                }
                Some(k) if due(&k) <= limit => {
                    self.shared.borrow_mut().now = due(&k);
                    self.one(k);
                }
                _ => return done(self),
            }
        }
        false
    }

    fn one(&mut self, (key, mail): (Due, bool)) {
        if mail {
            self.mail(key);
        } else {
            self.timer(key);
        }
    }

    /// Leaves to the network what no worker will answer any more: whether there was any.
    /// Called when nothing else is due on the page.
    pub(crate) fn unanswered(&mut self) -> bool {
        let lost: Vec<u64> = {
            let sh = self.shared.borrow();
            let waits = |realm: usize| {
                let mut all = sh.waiting.values().flatten();
                all.any(|j| matches!(j, Parked::Request(p) if p.realm == realm))
            };
            let asked = sh.service.asked.iter();
            asked
                .filter(|a| matches!(a.answer, Answer::Waiting) && !waits(a.realm))
                // What it does next comes too late.
                .filter(|a| {
                    let next = sh.next_task_of(a.realm);
                    next.is_none_or(|(k, _)| k.0 as f64 / 1000.0 > a.since + LIMIT_MS)
                })
                .map(|a| a.id)
                .collect()
        };
        for id in &lost {
            self.give_up(*id);
        }
        !lost.is_empty()
    }

    // ----- A document -----

    /// What the worker of `r` gives for the document `req` asks for; `None`: the network is
    /// asked. `cfg`: the settings of its realm, when it has to be started. `next`: the
    /// generation the document will have.
    pub fn document(
        &mut self,
        r: &Rc<Registration>,
        cfg: impl FnOnce(&Version) -> Option<RealmConfig>,
        req: &FetchRequest,
        next: u64,
        env: &dyn Env,
    ) -> Option<Fetched> {
        let v = self.active(r, cfg, env)?;
        let realm = self.shared.borrow().service.realm_of(v.id)?;
        if !v.fetches.get() {
            return None;
        }
        let id = self.ask(realm, &v, req, client_id(next));
        self.attend(id | TICKET, env);
        let asked = {
            let mut sh = self.shared.borrow_mut();
            let i = sh.service.asked.iter().position(|a| a.id == id)?;
            sh.service.asked.remove(i)
        };
        if matches!(asked.answer, Answer::Network | Answer::Waiting) {
            return None;
        }
        // One that fails is no reason to show nothing.
        self.given(asked, &v).ok()
    }

    /// The document of `generation` is controlled by the active worker of `r` (`cfg`: as for
    /// [`Engine::document`]): its requests go through it from now on.
    pub fn control(
        &mut self,
        r: &Rc<Registration>,
        cfg: impl FnOnce(&Version) -> Option<RealmConfig>,
        generation: u64,
        env: &dyn Env,
    ) {
        if let Some(v) = self.active(r, cfg, env) {
            self.shared.borrow_mut().control(generation, &v);
        }
    }

    /// A document without an address of its own has the worker of the one around it.
    pub fn inherit(&mut self, from: u64, generation: u64) {
        let mut sh = self.shared.borrow_mut();
        if let Some(v) = sh.service.controller(from).cloned() {
            sh.control(generation, &v);
        }
    }

    /// Looks for a new version of the worker that controls `realm`, behind the page.
    pub fn renew(&mut self, realm: usize) {
        let Some(r) = self.realm(realm).cloned() else {
            return;
        };
        let generation = r.st.borrow().client.generation;
        let mut sh = self.shared.borrow_mut();
        if let Some(v) = sh.service.controller(generation).cloned() {
            sh.scripts
                .push_back(ScriptJob::Service(Box::new(Work::Update {
                    realm,
                    registration: v.registration,
                    job: None,
                })));
        }
    }

    /// The active version of `r`, running here: a waiting one takes over when no page uses the
    /// one before it.
    fn active(
        &mut self,
        r: &Rc<Registration>,
        cfg: impl FnOnce(&Version) -> Option<RealmConfig>,
        env: &dyn Env,
    ) -> Option<Rc<Version>> {
        let took = take_over(r).is_some();
        let v = r.active()?;
        let there = self.shared.borrow().service.realm_of(v.id);
        let realm = match there {
            Some(realm) => realm,
            None => {
                let cfg = cfg(&v)?;
                self.start(&v, cfg, env)?
            }
        };
        // It was left while it was activated.
        if took || (v.state.get() == State::Activating && there.is_none()) {
            let limit = {
                let mut sh = self.shared.borrow_mut();
                tell(&mut sh, realm, Tell::Run(v.id, "activate"));
                sh.now + LIMIT_MS
            };
            let ended = v.clone();
            let over = Rc::new(Cell::new(false));
            let seen = over.clone();
            self.work(
                realm,
                limit,
                move |e| {
                    let sh = e.shared.borrow();
                    let is = |j: &ScriptJob| {
                        matches!(j, ScriptJob::Service(w) if matches!(**w, Work::Done { version, .. } if version == ended.id))
                    };
                    seen.set(sh.scripts.iter().any(is));
                    seen.get()
                },
                env,
            );
            v.state.set(State::Activated);
        }
        Some(v)
    }

    /// Starts a version in a realm of its own; `None`: its script threw.
    fn start(&mut self, v: &Rc<Version>, cfg: RealmConfig, env: &dyn Env) -> Option<usize> {
        let link = crate::dom::workers::Link {
            owner: crate::dom::workers::NOBODY,
            handle: 0,
        };
        let realm = self.add_worker_realm(cfg, link);
        let r = self.realm(realm).cloned()?;
        r.st.borrow_mut().service = Some(v.clone());
        {
            let mut sh = self.shared.borrow_mut();
            sh.workers += 1;
            sh.service.running.push((v.clone(), realm));
        }
        // Its own interfaces take the place of a dedicated worker's.
        self.with_cx(realm, |cx| {
            crate::cv::engine_script(|| crate::engine::evaluate(cx.scope, "void caches").is_some())
        });
        let before = self.shared.borrow().errors.len();
        let ran = if v.module {
            self.run_module(realm, &v.url, None, None, &Default::default(), env)
        } else {
            self.run_script(realm, &v.script, v.url.as_str(), None);
            true
        };
        let threw = {
            let sh = self.shared.borrow();
            let mut new = sh.errors.iter().skip(before);
            new.any(|e| {
                !matches!(e.kind, PageErrorKind::Load | PageErrorKind::Policy)
                    && !e.message.starts_with("Uncaught (in promise)")
            })
        };
        if !ran || threw {
            self.stop(v.id);
            return None;
        }
        let fetches = {
            let st = r.st.borrow();
            let of = st.listeners.get(&Target::Window);
            of.is_some_and(|l| l.iter().any(|l| l.ty == "fetch" && !l.removed.get()))
        };
        v.fetches.set(fetches);
        Some(realm)
    }

    /// Ends the instance of a version.
    fn stop(&mut self, version: u64) {
        let realm = self.shared.borrow().service.realm_of(version);
        if let Some(realm) = realm {
            crate::dom::workers::end(&self.shared, realm);
            let mut sh = self.shared.borrow_mut();
            sh.service.running.retain(|(_, r)| *r != realm);
            for a in &mut sh.service.asked {
                if a.realm == realm && matches!(a.answer, Answer::Waiting) {
                    a.answer = Answer::Network;
                }
            }
        }
    }

    // ----- Life -----

    /// The settings of a worker that `owner` starts.
    fn worker_config(&self, owner: usize, v: &Version) -> Option<RealmConfig> {
        let o = self.realm(owner)?;
        let mut key = [0u8; 32];
        o.st.borrow_mut().crypto.fill(&mut key);
        let st = o.st.borrow();
        Some(RealmConfig {
            url: v.url.to_string(),
            origin: st.origin.clone(),
            navigator: st.navigator.clone(),
            viewport: st.screen,
            stylesheets: Vec::new(),
            client: worker_client(&st.client, v),
            net: st.net.clone(),
            accept_dialogs: false,
            crypto_key: key,
        })
    }

    /// Tells every realm of the site.
    fn tell_all(&self, of: &Realm, what: impl Fn() -> Tell) {
        let key = storage_key(of);
        let mut sh = self.shared.borrow_mut();
        let all: Vec<_> = sh
            .realms
            .iter()
            .filter_map(std::rc::Weak::upgrade)
            .collect();
        for r in all {
            let st = r.st.borrow();
            let listens = st.service_news.is_some() && !st.closed;
            drop(st);
            if listens && storage_key(&r) == key {
                tell(&mut sh, r.id, what());
            }
        }
    }

    fn state(&self, of: &Realm, v: &Version, state: State) {
        if v.state.get() != state {
            v.state.set(state);
            self.tell_all(of, || Tell::State(host::version_info(v)));
        }
    }

    /// Does one piece of work the script side asked for.
    pub(crate) fn service(&mut self, work: Work, env: &dyn Env) {
        let realm = match &work {
            Work::Register { job, .. } => job.realm,
            Work::Update { realm, .. }
            | Work::Done { realm, .. }
            | Work::Promote { realm, .. }
            | Work::Post { realm, .. } => *realm,
            Work::Install(id) => {
                let sh = self.shared.borrow();
                let Some(c) = sh.service.coming.iter().find(|c| c.id == *id) else {
                    return;
                };
                c.realm
            }
        };
        let Some(r) = self.realm(realm).cloned() else {
            return;
        };
        let (key, net) = (storage_key(&r), r.st.borrow().net.clone());
        let by_id = |id: u64| net.borrow().workers.by_id(&key, id);
        let Some(work) = self.in_turn(work, &key, &net) else {
            return;
        };
        match work {
            Work::Register {
                job,
                url,
                scope,
                module,
                via,
            } => {
                let all = net.borrow_mut().workers.of(&key);
                let there = all.into_iter().find(|r| r.scope == scope);
                let newest = there.as_ref().and_then(|r| r.newest());
                let same = |v: &Rc<Version>| v.url == url && v.module == module;
                if let (Some(reg), Some(v)) = (&there, &newest)
                    && same(v)
                    && *reg.via.borrow() == via
                {
                    let mut sh = self.shared.borrow_mut();
                    tell(&mut sh, job.realm, Tell::Job(job.id, Ok(host::seen(reg))));
                    return;
                }
                self.fetch_version(&r, Some(job), key, url, scope, module, via, newest);
            }
            Work::Update {
                registration, job, ..
            } => {
                let reg = by_id(registration).filter(|r| !r.ended.get());
                let Some((reg, v)) = reg.and_then(|r| Some((r.clone(), r.newest()?))) else {
                    if let Some(j) = job {
                        let why = "Failed to update a ServiceWorker: No newest worker.";
                        let error = Err(("InvalidStateError", why.to_string()));
                        tell(
                            &mut self.shared.borrow_mut(),
                            j.realm,
                            Tell::Job(j.id, error),
                        );
                    }
                    return;
                };
                let (url, scope) = (v.url.clone(), reg.scope.clone());
                let (module, via) = (v.module, reg.via.borrow().clone());
                self.fetch_version(&r, job, key, url, scope, module, via, Some(v));
            }
            Work::Install(id) => self.install(&r, id, env),
            Work::Done {
                version,
                install,
                ok,
                ..
            } => {
                let v = {
                    let sh = self.shared.borrow();
                    let mut all = sh.service.running.iter();
                    all.find(|(v, _)| v.id == version).map(|(v, _)| v.clone())
                };
                let Some((v, reg)) = v.and_then(|v| Some((v.clone(), by_id(v.registration)?)))
                else {
                    return;
                };
                if v.state.get() == State::Redundant {
                    return;
                }
                if !install {
                    self.state(&r, &v, State::Activated);
                    self.clear(&r, &reg, &key);
                    return;
                }
                let mut sh = self.shared.borrow_mut();
                sh.next_service(&key, &reg.scope);
                drop(sh);
                let old = {
                    let mut versions = reg.versions.borrow_mut();
                    versions.installing = Default::default();
                    if ok {
                        versions.waiting.replace(v.clone())
                    } else {
                        None
                    }
                };
                if let Some(old) = old {
                    self.state(&r, &old, State::Redundant);
                    self.stop(old.id);
                }
                self.tell_all(&r, || Tell::Registration(host::seen(&reg), false));
                if !ok {
                    self.state(&r, &v, State::Redundant);
                    self.stop(v.id);
                    return;
                }
                self.state(&r, &v, State::Installed);
                self.promote(&r, &reg);
                self.clear(&r, &reg, &key);
            }
            Work::Promote {
                registration, job, ..
            } => {
                if let Some(reg) = by_id(registration) {
                    self.promote(&r, &reg);
                    if let Some(j) = job {
                        let done = Tell::Job(j.id, Ok(host::seen(&reg)));
                        tell(&mut self.shared.borrow_mut(), j.realm, done);
                    }
                    self.clear(&r, &reg, &key);
                }
            }
            Work::Post {
                version,
                data,
                ports,
                from,
                ..
            } => {
                let there = self.shared.borrow().service.realm_of(version);
                let to = there.or_else(|| {
                    let all = net.borrow_mut().workers.of(&key);
                    let mut of = all.iter().flat_map(|r| {
                        let v = r.versions.borrow();
                        [v.installing.upgrade(), v.waiting.clone(), v.active.clone()]
                    });
                    let v = of.find(|v| v.as_ref().is_some_and(|v| v.id == version))??;
                    let cfg = self.worker_config(realm, &v)?;
                    self.start(&v, cfg, env)
                });
                if let Some(to) = to {
                    tell(
                        &mut self.shared.borrow_mut(),
                        to,
                        Tell::Post { data, ports, from },
                    );
                }
            }
        }
    }

    /// Installations at one scope happen one after another, in the order asked for: `work`, if
    /// it is its turn.
    fn in_turn(&mut self, work: Work, key: &str, net: &RefCell<pageon_net::Net>) -> Option<Work> {
        let (scope, url, module) = match &work {
            Work::Register {
                scope, url, module, ..
            } => (scope.clone(), url.clone(), *module),
            Work::Update { registration, .. } => {
                let reg = net.borrow().workers.by_id(key, *registration);
                let Some((reg, v)) = reg.and_then(|r| Some((r.clone(), r.newest()?))) else {
                    return Some(work);
                };
                (reg.scope.clone(), v.url.clone(), v.module)
            }
            _ => return Some(work),
        };
        let all = net.borrow_mut().workers.of(key);
        let there = all.into_iter().find(|r| r.scope == scope);
        let installing = there.and_then(|r| r.versions.borrow().installing.upgrade());
        let mut sh = self.shared.borrow_mut();
        let s = &mut sh.service;
        let mut coming = s.coming.iter().filter(|c| c.key == key && c.scope == scope);
        let busy = match coming.next() {
            // Two that ask for the same get the same.
            Some(c) => c.url != url || c.module != module,
            // One that another tab installs is not waited for.
            None => installing.is_some_and(|v| {
                let again = matches!(work, Work::Register { .. }) && v.url == url;
                s.realm_of(v.id).is_some() && !(again && v.module == module)
            }),
        };
        if !busy {
            return Some(work);
        }
        // Looking for a new version while there is one is no use.
        if !matches!(work, Work::Update { job: None, .. }) {
            s.later.push((key.to_string(), scope, work));
        }
        None
    }

    #[expect(clippy::too_many_arguments, reason = "a registration's parts")]
    fn fetch_version(
        &mut self,
        r: &Realm,
        job: Option<Job>,
        key: String,
        url: Url,
        scope: Url,
        module: bool,
        via: String,
        old: Option<Rc<Version>>,
    ) {
        // The worker that controls the page is not asked for its own successor.
        let mut client = r.st.borrow().client.clone();
        client.generation = 0;
        let mut sh = self.shared.borrow_mut();
        let mut all = sh.service.coming.iter_mut();
        // Two that ask for the same get the same.
        if let Some(c) = all.find(|c| c.scope == scope && c.url == url && c.module == module) {
            c.jobs.extend(job);
            return;
        }
        let id = sh.service.number();
        let fresh = via != "all";
        sh.service.coming.push(Coming {
            id,
            realm: r.id,
            jobs: job.into_iter().collect(),
            key,
            url: url.clone(),
            scope,
            module,
            via,
            old,
            script: String::new(),
            headers: Vec::new(),
            imports: BTreeMap::new(),
            missing: 0,
        });
        let mut req = FetchRequest::subresource(url, Dest::ServiceWorker, client);
        req.headers.push(("service-worker".into(), "script".into()));
        req.mode = Mode::SameOrigin;
        req.credentials = pageon_net::Credentials::SameOrigin;
        req.redirect = Redirect::Error;
        if fresh {
            req.cache = pageon_net::CacheMode::NoCache;
        }
        sh.requests.push_back(Pending {
            realm: r.id,
            req,
            arrived: false,
            again: false,
            answer: None,
            done: Done::Service(id, None),
        });
    }

    /// Runs the script of a version that came and sends its `install` event.
    fn install(&mut self, r: &Rc<Realm>, id: u64, env: &dyn Env) {
        let c = {
            let mut sh = self.shared.borrow_mut();
            let coming = &mut sh.service.coming;
            let Some(i) = coming.iter().position(|c| c.id == id) else {
                return;
            };
            coming.remove(i)
        };
        let net = r.st.borrow().net.clone();
        let settle = |e: &Self, result: Result<&Rc<Registration>, (&'static str, String)>| {
            let result = result.map(|r| host::seen(r));
            let mut sh = e.shared.borrow_mut();
            for j in &c.jobs {
                tell(&mut sh, j.realm, Tell::Job(j.id, result.clone()));
            }
        };
        let reg = net.borrow_mut().workers.register(&c.key, &c.scope, &c.via);
        // Unless its `install` event is sent, this installation is over here.
        let over = |e: &Self| e.shared.borrow_mut().next_service(&c.key, &c.scope);
        let Some(reg) = reg else {
            over(self);
            let why = "Failed to register a ServiceWorker: this site has too many.";
            return settle(self, Err(("QuotaExceededError", why.into())));
        };
        if let Some(old) = &c.old
            && old.url == c.url
            && old.script == c.script
            && old.module == c.module
        {
            over(self);
            return settle(self, Ok(&reg));
        }
        let v = Rc::new(Version {
            id: net.borrow_mut().workers.number(),
            registration: reg.id,
            url: c.url.clone(),
            module: c.module,
            script: c.script.clone(),
            headers: c.headers.clone(),
            imports: RefCell::new(c.imports.clone()),
            state: Cell::new(State::Installing),
            fetches: Cell::new(false),
            hurried: Cell::new(false),
            users: Rc::new(()),
        });
        let before = reg.versions.borrow().installing.upgrade();
        reg.versions.borrow_mut().installing = Rc::downgrade(&v);
        let cfg = self.worker_config(r.id, &v);
        let Some(realm) = cfg.and_then(|cfg| self.start(&v, cfg, env)) else {
            reg.versions.borrow_mut().installing =
                before.as_ref().map(Rc::downgrade).unwrap_or_default();
            v.state.set(State::Redundant);
            over(self);
            let why = format!(
                "Failed to register a ServiceWorker for scope ('{}') with script ('{}'): ServiceWorker script evaluation failed",
                c.scope, c.url
            );
            return settle(self, Err(("TypeError", why)));
        };
        if let Some(before) = before {
            self.state(r, &before, State::Redundant);
            self.stop(before.id);
        }
        settle(self, Ok(&reg));
        self.tell_all(r, || Tell::Registration(host::seen(&reg), true));
        tell(
            &mut self.shared.borrow_mut(),
            realm,
            Tell::Run(v.id, "install"),
        );
    }

    /// Ends a registration that was unregistered, once no page uses it and no event is running.
    fn clear(&mut self, r: &Rc<Realm>, reg: &Rc<Registration>, key: &str) {
        let versions = {
            let v = reg.versions.borrow();
            [v.installing.upgrade(), v.waiting.clone(), v.active.clone()]
        };
        let busy = |v: &Rc<Version>| {
            v.used() || matches!(v.state.get(), State::Installing | State::Activating)
        };
        if !reg.ended.get() || versions.iter().flatten().any(busy) {
            return;
        }
        *reg.versions.borrow_mut() = Default::default();
        self.tell_all(r, || Tell::Registration(host::seen(reg), false));
        for v in versions.iter().flatten() {
            self.state(r, v, State::Redundant);
        }
        r.st.borrow().net.borrow_mut().workers.remove(key, reg.id);
    }

    /// Lets the waiting version take over, when it may.
    fn promote(&mut self, r: &Rc<Realm>, reg: &Rc<Registration>) {
        let Some(old) = take_over(reg) else { return };
        let Some(v) = reg.active() else { return };
        self.tell_all(r, || Tell::Registration(host::seen(reg), false));
        if let Some(old) = old {
            self.tell_all(r, || Tell::State(host::version_info(&old)));
            let moved: Vec<u64> = {
                let sh = self.shared.borrow();
                let all = sh.service.controlled.iter();
                all.filter(|(_, (c, _))| c.id == old.id)
                    .map(|(g, _)| *g)
                    .collect()
            };
            let docs = documents(r);
            let mut sh = self.shared.borrow_mut();
            for g in moved {
                sh.control(g, &v);
                if let Some(d) = docs.iter().find(|d| d.st.borrow().client.generation == g) {
                    let info = host::version_info(&v);
                    tell(&mut sh, d.id, Tell::Controller(Some(info), true));
                }
            }
        }
        self.tell_all(r, || Tell::State(host::version_info(&v)));
        let there = self.shared.borrow().service.realm_of(v.id);
        if let Some(realm) = there {
            tell(
                &mut self.shared.borrow_mut(),
                realm,
                Tell::Run(v.id, "activate"),
            );
        }
    }
}

/// The waiting version of `r` becomes the active one when it asked for it or no page uses the
/// one before, which is given back.
fn take_over(r: &Registration) -> Option<Option<Rc<Version>>> {
    let mut v = r.versions.borrow_mut();
    let free = v.active.as_ref().is_none_or(|a| !a.used());
    let next = v.waiting.take_if(|w| free || w.hurried.get())?;
    next.state.set(State::Activating);
    let old = v.active.replace(next);
    if let Some(old) = &old {
        old.state.set(State::Redundant);
    }
    Some(old)
}

/// The policies of a worker whose script came from `url` with `headers`.
fn policies(of: &Client, url: &Url, headers: &[(String, String)]) -> pageon_net::csp::Policies {
    let own = pageon_net::csp::Policies::default();
    if of.policies.bypassed() {
        own.bypass();
    }
    own.add_headers(headers, url, 200);
    own
}

/// A worker as a network client: of the site of `of`, under policies of its own.
pub fn worker_client(of: &Client, v: &Version) -> Client {
    let mut c = of.clone();
    c.url = v.url.clone();
    c.made_at = None;
    c.policies = policies(of, &v.url, &v.headers);
    c.generation = GENERATIONS | v.id;
    c.frame_id = u32::MAX;
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_are_found_before_the_script_runs() {
        let base = Url::parse("https://a.test/sw/w.js").unwrap_or_else(|e| panic!("{e}"));
        let of = |s: &str| -> Vec<String> {
            let found = imports(s, &base).into_iter();
            found.map(String::from).collect()
        };
        assert_eq!(
            of("importScripts('a.js', \"/b.js\");\nimportScripts(`c`, 'd'); importScripts(x, 'e')"),
            ["https://a.test/sw/a.js", "https://a.test/b.js"]
        );
        assert_eq!(of("importScripts('open"), Vec::<String>::new());
    }
}
