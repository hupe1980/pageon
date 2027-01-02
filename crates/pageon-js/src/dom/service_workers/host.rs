//! What `service-worker.js` asks the host: the caches of the site, its registrations, and, in a
//! worker, its answers and its life.

use std::rc::Rc;

use pageon_net::caches::{Entry, Query};
use pageon_net::service_workers::{Registration, State, Version, scope as scope_of};
use url::Url;

use super::{Answer, Job, Tell, Work};
use crate::cv::{self, Cx, Error, Obj, Out, R};
use crate::dom::broadcast::storage_key;
use crate::dom::net;
use crate::generated::Iface;
use crate::modules::ScriptJob;
use crate::realm::NavRequest;

/// The script side.
const SOURCE: &str = include_str!("../../service-worker.js");

type Args<'a, 'b> = &'a v8::FunctionCallbackArguments<'b>;

/// The host's functions: each takes the call and its arguments.
macro_rules! functions {
    ($($name:literal $f:ident),* $(,)?) => {
        fn host<'s>(scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Object> {
            let host = v8::Object::new(scope);
            $({
                fn call(
                    scope: &mut v8::PinScope,
                    args: v8::FunctionCallbackArguments,
                    mut rv: v8::ReturnValue,
                ) {
                    cv::call(scope, &args, &mut rv, |cx, args| $f(cx, args));
                }
                if let (Some(k), Some(f)) = (v8::String::new(scope, $name), v8::Function::new(scope, call)) {
                    host.set(scope, k.into(), f.into());
                }
            })*
            host
        }
    };
}

functions! {
    "open" open, "names" names, "drop" drop_cache, "find" find, "kept" kept, "keys" keys,
    "put" put, "remove" remove, "whole" whole,
    "news" news, "register" register, "registration" registration, "registrations" registrations,
    "ready" ready, "controller" controller, "update" update, "unregister" unregister, "post" post,
    "self" own, "skip" skip, "claim" claim, "clients" clients, "tell" tell, "navigate" navigate,
    "done" done, "respond" respond,
}

/// `host.workers(fetch)`: evaluates the script side and returns its interfaces.
pub(crate) fn load(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    cv::call(scope, &args, &mut rv, |cx, args| {
        let service = cx.st().service.is_some();
        let fetch = args.get(0);
        let scope = &mut *cx.scope;
        let host = host(scope);
        let service = v8::Boolean::new(scope, service);
        let made = crate::engine::evaluate(scope, SOURCE)
            .and_then(|f| v8::Local::<v8::Function>::try_from(f).ok())
            .and_then(|f| {
                let this = v8::undefined(scope).into();
                f.call(scope, this, &[host.into(), fetch, service.into()])
            })
            .ok_or_else(|| Error::Type("service workers failed to load".into()))?;
        Ok(Out::Value(v8::Global::new(scope, made)))
    });
}

// ----- Caches -----

/// Runs `f` with the caches of the site.
fn caches<T>(cx: &Cx<'_, '_, '_>, f: impl FnOnce(&mut pageon_net::caches::Caches) -> T) -> R<T> {
    if cx.st().client.opaque() || cx.st().origin == "null" {
        let why = "An attempt was made to break through the security policy of the user agent.";
        return Err(Error::dom("SecurityError", why));
    }
    let key = storage_key(&cx.realm);
    let net = cx.st().net.clone();
    let mut net = net.borrow_mut();
    Ok(f(net.caches(&key)))
}

fn number(cx: &mut Cx<'_, '_, '_>, args: Args<'_, '_>, i: i32) -> u64 {
    args.get(i).number_value(cx.scope).unwrap_or(0.0) as u64
}

fn name(cx: &mut Cx<'_, '_, '_>, args: Args<'_, '_>, i: i32) -> R<Option<String>> {
    let v = args.get(i);
    if v.is_undefined() {
        return Ok(None);
    }
    Ok(Some(cv::string(cx, v)?))
}

fn pairs(cx: &mut Cx<'_, '_, '_>, v: v8::Local<'_, v8::Value>) -> R<Vec<(String, String)>> {
    let flat = cv::seq(cx, v, cv::string)?;
    let (names, values) = (flat.iter().step_by(2), flat.iter().skip(1).step_by(2));
    Ok(names.cloned().zip(values.cloned()).collect())
}

/// The query at `i`: an address (none: everything), headers, `ignoreSearch`, `ignoreVary`.
fn query(cx: &mut Cx<'_, '_, '_>, args: Args<'_, '_>, i: i32) -> R<Option<Query>> {
    let Some(url) = name(cx, args, i)?.and_then(|u| Url::parse(&u).ok()) else {
        return Ok(None);
    };
    Ok(Some(Query {
        url,
        headers: pairs(cx, args.get(i + 1))?,
        ignore_search: args.get(i + 2).is_true(),
        ignore_vary: args.get(i + 3).is_true(),
    }))
}

fn open(cx: &mut Cx<'_, '_, '_>, args: Args<'_, '_>) -> R<Out> {
    let name = name(cx, args, 0)?.unwrap_or_default();
    Ok(Out::Num(caches(cx, |c| c.open(&name))?.unwrap_or(0) as f64))
}

fn names(cx: &mut Cx<'_, '_, '_>, _: Args<'_, '_>) -> R<Out> {
    let names = caches(cx, |c| c.names().map(str::to_string).collect::<Vec<_>>())?;
    Ok(Out::List(names.into_iter().map(Out::Str).collect()))
}

fn drop_cache(cx: &mut Cx<'_, '_, '_>, args: Args<'_, '_>) -> R<Out> {
    let name = name(cx, args, 0)?.unwrap_or_default();
    Ok(Out::Bool(caches(cx, |c| c.delete(&name))?))
}

fn find(cx: &mut Cx<'_, '_, '_>, args: Args<'_, '_>) -> R<Out> {
    let name = name(cx, args, 0)?;
    let Some(q) = query(cx, args, 1)? else {
        return Ok(Out::Undefined);
    };
    let found = caches(cx, |c| c.find(name.as_deref(), &q))?;
    Ok(found.map_or(Out::Undefined, |k| Out::Obj(net::kept_response(cx, &k))))
}

fn kept(cx: &mut Cx<'_, '_, '_>, args: Args<'_, '_>) -> R<Out> {
    let (id, q) = (number(cx, args, 0), query(cx, args, 1)?);
    let found: Vec<_> = caches(cx, |c| {
        c.entries(id, q.as_ref())
            .map(|e| e.answer.clone())
            .collect()
    })?;
    let made = found.iter().map(|k| Out::Obj(net::kept_response(cx, k)));
    Ok(Out::List(made.collect()))
}

fn keys(cx: &mut Cx<'_, '_, '_>, args: Args<'_, '_>) -> R<Out> {
    let (id, q) = (number(cx, args, 0), query(cx, args, 1)?);
    let found: Vec<(String, Vec<(String, String)>)> = caches(cx, |c| {
        let entries = c.entries(id, q.as_ref());
        entries
            .map(|e| (e.url.to_string(), e.headers.clone()))
            .collect()
    })?;
    let one = |(url, headers): (String, Vec<(String, String)>)| {
        let flat = headers.into_iter().flat_map(|(k, v)| [k, v]);
        Out::List(vec![Out::Str(url), Out::List(flat.map(Out::Str).collect())])
    };
    Ok(Out::List(found.into_iter().map(one).collect()))
}

fn response(cx: &mut Cx<'_, '_, '_>, args: Args<'_, '_>, i: i32) -> R<u32> {
    cv::unwrap(cx, args.get(i), Iface::Response)?.slab()
}

fn whole(cx: &mut Cx<'_, '_, '_>, args: Args<'_, '_>) -> R<Out> {
    let id = response(cx, args, 0)?;
    Ok(Out::Bool(net::whole(cx, id)?))
}

/// The bytes at `i`, if they were read for the host.
fn bytes(args: Args<'_, '_>, i: i32) -> Option<Vec<u8>> {
    let v = v8::Local::<v8::Uint8Array>::try_from(args.get(i)).ok()?;
    let mut b = vec![0; v.byte_length()];
    v.copy_contents(&mut b);
    Some(b)
}

fn put(cx: &mut Cx<'_, '_, '_>, args: Args<'_, '_>) -> R<Out> {
    let id = number(cx, args, 0);
    let url = name(cx, args, 1)?.and_then(|u| Url::parse(&u).ok());
    let url = url.ok_or_else(|| Error::Type("invalid URL".into()))?;
    let headers = pairs(cx, args.get(2))?;
    let of = response(cx, args, 3)?;
    let now = cx.realm.shared.borrow().now as u64;
    let answer = Rc::new(net::keep(cx, of, bytes(args, 4), Some(now))?);
    let e = Entry {
        url,
        headers,
        answer,
    };
    Ok(Out::Bool(caches(cx, |c| c.put(id, e))?.is_ok()))
}

fn remove(cx: &mut Cx<'_, '_, '_>, args: Args<'_, '_>) -> R<Out> {
    let id = number(cx, args, 0);
    let Some(q) = query(cx, args, 1)? else {
        return Ok(Out::Bool(false));
    };
    Ok(Out::Bool(caches(cx, |c| c.remove(id, &q))?))
}

// ----- Registrations -----

/// What the script side is told of a version: number, script, state.
pub(super) fn version_out(v: &Version) -> Out {
    info_out(version_info(v))
}

pub(super) fn info_out((id, url, state): Info) -> Out {
    Out::List(vec![
        Out::Num(id as f64),
        Out::Str(url),
        Out::Str(state.into()),
    ])
}

/// What it is told of a registration: number, scope, `updateViaCache` and its versions.
pub(super) fn registration_out(r: &Registration) -> Out {
    seen_out(seen(r))
}

/// A registration as it was when a script was told of it.
#[derive(Debug, Clone)]
pub struct Seen {
    id: u64,
    scope: String,
    via: String,
    versions: [Option<Info>; 3],
}

pub(super) fn seen(r: &Registration) -> Seen {
    let v = r.versions.borrow();
    let one = |v: Option<&Rc<Version>>| v.map(|v| version_info(v));
    Seen {
        id: r.id,
        scope: r.scope.to_string(),
        via: r.via.borrow().clone(),
        versions: [
            one(v.installing.upgrade().as_ref()),
            one(v.waiting.as_ref()),
            one(v.active.as_ref()),
        ],
    }
}

pub(super) fn seen_out(s: Seen) -> Out {
    let head = [Out::Num(s.id as f64), Out::Str(s.scope), Out::Str(s.via)];
    let versions = s.versions.map(|v| v.map_or(Out::Null, info_out));
    Out::List(head.into_iter().chain(versions).collect())
}

fn all(cx: &Cx<'_, '_, '_>) -> Vec<Rc<Registration>> {
    let (key, net) = (storage_key(&cx.realm), cx.st().net.clone());
    net.borrow_mut().workers.of(&key)
}

fn by_id(cx: &Cx<'_, '_, '_>, id: u64) -> Option<Rc<Registration>> {
    all(cx).into_iter().find(|r| r.id == id)
}

fn base(cx: &Cx<'_, '_, '_>) -> R<Url> {
    crate::dom::document_base(cx).ok_or_else(|| Error::Type("the document has no address".into()))
}

fn secure(cx: &Cx<'_, '_, '_>, what: &str) -> R<()> {
    let st = cx.st();
    let plain = Url::parse(&st.url).is_ok_and(|u| matches!(u.scheme(), "http" | "https"));
    if st.client.opaque() || !plain {
        let why = format!("Failed to {what}: The document is in an invalid state.");
        return Err(Error::dom("SecurityError", why));
    }
    Ok(())
}

fn news(cx: &mut Cx<'_, '_, '_>, args: Args<'_, '_>) -> R<Out> {
    let f = cv::value(cx, args.get(0));
    cx.st().service_news = Some(f);
    Ok(Out::Undefined)
}

fn job(cx: &Cx<'_, '_, '_>) -> Job {
    let id = cx.realm.shared.borrow_mut().service.number();
    Job {
        realm: cx.realm.id,
        id,
    }
}

fn work(cx: &Cx<'_, '_, '_>, w: Work) {
    let mut sh = cx.realm.shared.borrow_mut();
    sh.scripts.push_back(ScriptJob::Service(Box::new(w)));
}

/// `register(url, scope, module, updateViaCache)`: the number of the job its promise waits for.
fn register(cx: &mut Cx<'_, '_, '_>, args: Args<'_, '_>) -> R<Out> {
    secure(cx, "register a ServiceWorker")?;
    let base = base(cx)?;
    let given = name(cx, args, 0)?.unwrap_or_default();
    let scope = name(cx, args, 1)?;
    let module = args.get(2).is_true();
    let via = name(cx, args, 3)?.unwrap_or_default();
    let failed = "Failed to register a ServiceWorker: ";
    let mut url = base
        .join(given.trim())
        .map_err(|_| Error::Type(format!("{failed}The URL '{given}' is invalid.")))?;
    url.set_fragment(None);
    let scope = scope_of(&url, scope.as_deref(), &base)
        .map_err(|why| Error::Type(format!("{failed}{why}")))?;
    let origin = cx.st().origin.clone();
    for (what, u) in [("scriptURL", &url), ("scope", &scope)] {
        let of = u.origin().ascii_serialization();
        if of != origin {
            let why = format!(
                "{failed}The origin of the provided {what} ('{of}') does not match the current origin ('{origin}')."
            );
            return Err(Error::dom("SecurityError", why));
        }
    }
    let job = job(cx);
    // A visitor who leaves at once does not see it happen either: the promise stays open.
    if cx.st().net.borrow().service_workers != pageon_net::ServiceWorkers::Off {
        work(
            cx,
            Work::Register {
                job,
                url,
                scope,
                module,
                via,
            },
        );
    }
    Ok(Out::Num(job.id as f64))
}

fn registration(cx: &mut Cx<'_, '_, '_>, args: Args<'_, '_>) -> R<Out> {
    secure(cx, "get a ServiceWorkerRegistration")?;
    let given = name(cx, args, 0)?.unwrap_or_default();
    let url = base(cx)?
        .join(&given)
        .map_err(|_| Error::Type(format!("The URL '{given}' is invalid.")))?;
    if url.origin().ascii_serialization() != cx.st().origin {
        let why = "Failed to get a ServiceWorkerRegistration: the address is of another origin.";
        return Err(Error::dom("SecurityError", why));
    }
    let (key, net) = (storage_key(&cx.realm), cx.st().net.clone());
    let found = net.borrow_mut().workers.matching(&key, &url);
    Ok(found.map_or(Out::Undefined, |r| registration_out(&r)))
}

fn registrations(cx: &mut Cx<'_, '_, '_>, _: Args<'_, '_>) -> R<Out> {
    secure(cx, "get ServiceWorkerRegistrations")?;
    let list = all(cx);
    Ok(Out::List(
        list.iter().map(|r| registration_out(r)).collect(),
    ))
}

/// `ready()`: the registration of this document, once it has an active worker.
fn ready(cx: &mut Cx<'_, '_, '_>, _: Args<'_, '_>) -> R<Out> {
    let Ok(url) = Url::parse(&cx.st().url) else {
        return Ok(Out::Undefined);
    };
    let (key, net) = (storage_key(&cx.realm), cx.st().net.clone());
    let found = net.borrow_mut().workers.matching(&key, &url);
    let found = found.filter(|r| r.active().is_some());
    Ok(found.map_or(Out::Undefined, |r| registration_out(&r)))
}

fn controller(cx: &mut Cx<'_, '_, '_>, _: Args<'_, '_>) -> R<Out> {
    let generation = cx.st().client.generation;
    let sh = cx.realm.shared.borrow();
    let v = sh.service.controller(generation);
    Ok(v.map_or(Out::Null, |v| version_out(v)))
}

fn update(cx: &mut Cx<'_, '_, '_>, args: Args<'_, '_>) -> R<Out> {
    let id = number(cx, args, 0);
    let service = cx.st().service.clone();
    if service.is_some_and(|v| v.state.get() == State::Installing) {
        let why = "Failed to update a ServiceWorker: This service worker is being installed.";
        return Err(Error::dom("InvalidStateError", why));
    }
    let job = job(cx);
    work(
        cx,
        Work::Update {
            realm: cx.realm.id,
            registration: id,
            job: Some(job),
        },
    );
    Ok(Out::Num(job.id as f64))
}

fn unregister(cx: &mut Cx<'_, '_, '_>, args: Args<'_, '_>) -> R<Out> {
    let id = number(cx, args, 0);
    let Some(r) = by_id(cx, id) else {
        return Ok(Out::Bool(false));
    };
    r.ended.set(true);
    work(
        cx,
        Work::Promote {
            realm: cx.realm.id,
            registration: id,
            job: None,
        },
    );
    Ok(Out::Bool(true))
}

fn message(cx: &mut Cx<'_, '_, '_>, args: Args<'_, '_>, i: i32) -> R<(Vec<u8>, Vec<u64>)> {
    let data = cv::value(cx, args.get(i));
    let transfer = cv::seq(cx, args.get(i + 1), |cx, v| Ok(cv::value(cx, v)))?;
    crate::dom::basics::send(cx, &data, transfer, None)
}

/// `post(version, message, transfer)`: a message for a worker.
fn post(cx: &mut Cx<'_, '_, '_>, args: Args<'_, '_>) -> R<Out> {
    let id = number(cx, args, 0);
    let (data, ports) = message(cx, args, 1)?;
    let from = cx.realm.worker.is_none().then(|| cx.realm.id);
    work(
        cx,
        Work::Post {
            realm: cx.realm.id,
            version: id,
            data,
            ports,
            from,
        },
    );
    Ok(Out::Undefined)
}

// ----- In a worker -----

fn me(cx: &Cx<'_, '_, '_>) -> R<Rc<Version>> {
    let v = cx.st().service.clone();
    v.ok_or_else(|| Error::Type("Illegal invocation".into()))
}

/// `self()`: this version and its registration.
fn own(cx: &mut Cx<'_, '_, '_>, _: Args<'_, '_>) -> R<Out> {
    let v = me(cx)?;
    let r = by_id(cx, v.registration);
    Ok(Out::List(vec![
        version_out(&v),
        r.map_or(Out::Undefined, |r| registration_out(&r)),
    ]))
}

fn skip(cx: &mut Cx<'_, '_, '_>, _: Args<'_, '_>) -> R<Out> {
    let v = me(cx)?;
    v.hurried.set(true);
    let job = job(cx);
    work(
        cx,
        Work::Promote {
            realm: cx.realm.id,
            registration: v.registration,
            job: Some(job),
        },
    );
    Ok(Out::Num(job.id as f64))
}

fn claim(cx: &mut Cx<'_, '_, '_>, _: Args<'_, '_>) -> R<Out> {
    let v = me(cx)?;
    if !matches!(v.state.get(), State::Activating | State::Activated) {
        return Ok(Out::Bool(false));
    }
    super::claim(cx, &v);
    Ok(Out::Bool(true))
}

fn clients(cx: &mut Cx<'_, '_, '_>, _: Args<'_, '_>) -> R<Out> {
    let v = me(cx)?;
    let of = super::documents(&cx.realm);
    let sh = cx.realm.shared.borrow();
    let list = of.iter().map(|r| {
        let generation = r.st.borrow().client.generation;
        let by = sh.service.controller(generation);
        super::client_out(r, by.is_some_and(|b| b.id == v.id))
    });
    Ok(Out::List(list.collect()))
}

fn client(cx: &mut Cx<'_, '_, '_>, args: Args<'_, '_>) -> R<Option<Rc<crate::realm::Realm>>> {
    let id = name(cx, args, 0)?.unwrap_or_default();
    let all = super::documents(&cx.realm);
    let found = all
        .into_iter()
        .find(|r| super::client_id(r.st.borrow().client.generation) == id);
    Ok(found)
}

/// `tell(client, message, transfer)`: a message for a document.
fn tell(cx: &mut Cx<'_, '_, '_>, args: Args<'_, '_>) -> R<Out> {
    let (v, to) = (me(cx)?, client(cx, args)?);
    let (data, ports) = message(cx, args, 1)?;
    if let Some(to) = to {
        let from = version_info(&v);
        let mut sh = cx.realm.shared.borrow_mut();
        super::tell(&mut sh, to.id, Tell::Message { data, ports, from });
    }
    Ok(Out::Undefined)
}

pub(super) type Info = (u64, String, &'static str);

pub(super) fn version_info(v: &Version) -> Info {
    (v.id, v.url.to_string(), v.state.get().as_str())
}

/// `navigate(client, url)`: sends a document this worker controls to an address of its origin.
fn navigate(cx: &mut Cx<'_, '_, '_>, args: Args<'_, '_>) -> R<Out> {
    let (v, to) = (me(cx)?, client(cx, args)?);
    let url = name(cx, args, 1)?.unwrap_or_default();
    let Some(to) = to else {
        return Ok(Out::Bool(false));
    };
    let generation = to.st.borrow().client.generation;
    let by = {
        let sh = cx.realm.shared.borrow();
        sh.service.controller(generation).map(|b| b.id)
    };
    let own =
        Url::parse(&url).is_ok_and(|u| u.origin().ascii_serialization() == to.st.borrow().origin);
    if by != Some(v.id) || !own {
        return Ok(Out::Bool(false));
    }
    let mut st = to.st.borrow_mut();
    // The same address again is a reload: its history entry stays.
    let same = st.url == url;
    st.navigation = Some(NavRequest {
        reload: same,
        ..NavRequest::get(url, same)
    });
    Ok(Out::Bool(true))
}

/// `done(version, what, ok)`: the `install` or `activate` event and all it waited for is over.
fn done(cx: &mut Cx<'_, '_, '_>, args: Args<'_, '_>) -> R<Out> {
    let v = me(cx)?;
    let install = name(cx, args, 1)?.is_some_and(|w| w == "install");
    let ok = args.get(2).is_true();
    let (realm, version) = (cx.realm.id, v.id);
    work(
        cx,
        Work::Done {
            realm,
            version,
            install,
            ok,
        },
    );
    Ok(Out::Undefined)
}

/// `respond(event, how, response, bytes, why)`: 0: the request goes to the network; 1: this
/// answer; 2: it fails.
fn respond(cx: &mut Cx<'_, '_, '_>, args: Args<'_, '_>) -> R<Out> {
    me(cx)?;
    let id = number(cx, args, 0);
    let answer = match number(cx, args, 1) {
        0 => Answer::Network,
        1 => {
            let of = response(cx, args, 2)?;
            Answer::Kept(Box::new(net::keep(cx, of, bytes(args, 3), None)?))
        }
        _ => Answer::Failed(name(cx, args, 4)?.unwrap_or_default()),
    };
    let mut sh = cx.realm.shared.borrow_mut();
    sh.service.answer(id, answer);
    Ok(Out::Undefined)
}

/// The `Request` of a `fetch` event.
pub(super) fn request(cx: &mut Cx<'_, '_, '_>, req: &pageon_net::FetchRequest) -> Obj {
    net::asked_request(cx, req)
}
