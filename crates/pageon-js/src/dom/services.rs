//! `navigator.locks`, `cookieStore` and `navigator.storage`. Their classes and promises are
//! script (`services.js`, evaluated on first use); here is what that script asks the host: the
//! locks of the tab, the cookies a script may see, and how much is stored.
//!
//! Locks belong to a tab: one that is not used does not run, and a lock it held would stop the
//! used one for good.

use std::cell::RefCell;
use std::collections::VecDeque;

use super::broadcast::{site_key, storage_key};
use crate::cv::{self, Cx, Error, Out, R};
use crate::realm::{Mail, Shared};

/// The script side.
const SOURCE: &str = include_str!("../services.js");

/// Most locks held and asked for at once in a tab.
const MAX_LOCKS: usize = 1024;

/// A lock that is held or asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lock {
    id: u64,
    realm: usize,
    /// Whose it is, and its name.
    name: (String, String),
    shared: bool,
}

/// The locks of a tab.
#[derive(Debug, Default)]
pub struct Locks {
    held: Vec<Lock>,
    queue: VecDeque<Lock>,
    last: u64,
}

/// What the host tells the script side of a realm.
#[derive(Debug)]
pub enum News {
    /// About a lock it asked for: `granted`, `busy` (`ifAvailable`) or `stolen`.
    Lock(u64, &'static str),
    /// Cookies it sees changed: names and values set, names deleted.
    Cookies(Vec<(String, String)>, Vec<String>),
    /// What its service workers do.
    Service(Box<super::service_workers::Tell>),
}

impl Locks {
    /// Whether `l` could be held now, whoever waits.
    fn free(&self, l: &Lock) -> bool {
        let mut held = self.held.iter().filter(|h| h.name == l.name);
        if l.shared {
            held.all(|h| h.shared)
        } else {
            held.next().is_none()
        }
    }

    /// Gives the locks of `name` to those whose turn it is.
    fn grant(&mut self, name: &(String, String)) -> Vec<Lock> {
        let mut given = Vec::new();
        while let Some(i) = self.queue.iter().position(|l| l.name == *name)
            && self.free(&self.queue[i])
            && let Some(l) = self.queue.remove(i)
        {
            self.held.push(l.clone());
            given.push(l);
        }
        given
    }
}

fn tell(sh: &mut Shared, l: &Lock, what: &'static str) {
    sh.post(Mail::News {
        realm: l.realm,
        news: News::Lock(l.id, what),
    });
}

fn grant(sh: &mut Shared, name: &(String, String)) {
    for l in sh.locks.grant(name) {
        tell(sh, &l, "granted");
    }
}

/// A document or worker ended: its locks go to those who wait for them.
pub(crate) fn end(sh: &mut Shared, realm: usize) {
    let mut names: Vec<(String, String)> = Vec::new();
    let locks = &mut sh.locks;
    for l in locks.held.iter().chain(&locks.queue) {
        if l.realm == realm && !names.contains(&l.name) {
            names.push(l.name.clone());
        }
    }
    locks.held.retain(|l| l.realm != realm);
    locks.queue.retain(|l| l.realm != realm);
    for name in names {
        grant(sh, &name);
    }
}

/// `lock(name, shared, ifAvailable, steal)`: asks for a lock and returns its id (0: too many).
fn lock(scope: &mut v8::PinScope, args: v8::FunctionCallbackArguments, mut rv: v8::ReturnValue) {
    cv::call(scope, &args, &mut rv, |cx, args| {
        let name = (site_key(cx), cv::text(cx, args.get(0))?.0);
        let [shared, if_free, steal] = [1, 2, 3].map(|i| args.get(i).is_true());
        let mut sh = cx.realm.shared.borrow_mut();
        let sh = &mut *sh;
        if sh.locks.held.len() + sh.locks.queue.len() >= MAX_LOCKS {
            return Ok(Out::Num(0.0));
        }
        sh.locks.last += 1;
        let l = Lock {
            id: sh.locks.last,
            realm: cx.realm.id,
            name,
            shared,
        };
        if steal {
            let (stolen, kept) = std::mem::take(&mut sh.locks.held)
                .into_iter()
                .partition(|h| h.name == l.name);
            sh.locks.held = kept;
            let stolen: Vec<Lock> = stolen;
            for s in &stolen {
                tell(sh, s, "stolen");
            }
            sh.locks.queue.push_front(l.clone());
        } else if if_free && (!sh.locks.free(&l) || sh.locks.queue.iter().any(|q| q.name == l.name))
        {
            tell(sh, &l, "busy");
            return Ok(Out::Num(l.id as f64));
        } else {
            sh.locks.queue.push_back(l.clone());
        }
        grant(sh, &l.name);
        Ok(Out::Num(l.id as f64))
    });
}

/// `unlock(id)`: releases a lock, or takes back the wish for it.
fn unlock(scope: &mut v8::PinScope, args: v8::FunctionCallbackArguments, mut rv: v8::ReturnValue) {
    cv::call(scope, &args, &mut rv, |cx, args| {
        let id = args.get(0).number_value(cx.scope).unwrap_or(0.0) as u64;
        let mut sh = cx.realm.shared.borrow_mut();
        let locks = &mut sh.locks;
        let l = locks.held.iter().chain(&locks.queue).find(|l| l.id == id);
        if let Some(l) = l.cloned() {
            locks.held.retain(|h| h.id != id);
            locks.queue.retain(|q| q.id != id);
            grant(&mut sh, &l.name);
        }
        Ok(Out::Undefined)
    });
}

/// `locks()`: the locks of the site, as `[held, name, shared, client]`.
fn locks(scope: &mut v8::PinScope, args: v8::FunctionCallbackArguments, mut rv: v8::ReturnValue) {
    cv::call(scope, &args, &mut rv, |cx, _| {
        let key = site_key(cx);
        let sh = cx.realm.shared.borrow();
        let list = |held: bool, l: &Lock| {
            Out::List(vec![
                Out::Bool(held),
                Out::Text(l.name.1.clone()),
                Out::Bool(l.shared),
                Out::Str(format!("{:08x}-0000-4000-8000-{:012x}", sh.engine, l.realm)),
            ])
        };
        let held = sh.locks.held.iter().map(|l| (true, l));
        let all = held.chain(sh.locks.queue.iter().map(|l| (false, l)));
        let mine = all.filter(|(_, l)| l.name.0 == key);
        Ok(Out::List(mine.map(|(held, l)| list(held, l)).collect()))
    });
}

/// `cookies()`: the cookies this document's scripts may see: name, value, name, value, …
fn cookies(scope: &mut v8::PinScope, args: v8::FunctionCallbackArguments, mut rv: v8::ReturnValue) {
    cv::call(scope, &args, &mut rv, |cx, _| {
        crate::dom::opaque_storage(cx, "cookieStore")?;
        let seen = seen(&cx.realm);
        let pairs = seen.into_iter().flat_map(|c| [c.name, c.value]);
        Ok(Out::List(pairs.map(Out::Str).collect()))
    });
}

/// `setCookie(text)`: as `document.cookie = text`, whatever the page made of that.
fn set_cookie(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    cv::call(scope, &args, &mut rv, |cx, args| {
        let text = cv::string(cx, args.get(0))?;
        super::document::set_cookie(cx, crate::cv::Obj::Window, text)?;
        Ok(Out::Undefined)
    });
}

/// `watchCookies()`: from now on this realm is told of cookies that change.
fn watch_cookies(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    cv::call(scope, &args, &mut rv, |cx, _| {
        if cx.st().cookies_seen.is_none() {
            let now = seen(&cx.realm);
            let mut sh = cx.realm.shared.borrow_mut();
            let count = cx.st().net.borrow().cookie_changes();
            sh.cookie_watch.push((cx.realm.id, count));
            drop(sh);
            cx.st().cookies_seen = Some(now);
        }
        Ok(Out::Undefined)
    });
}

/// `usage()`: the bytes this site's databases and caches take, and the most they may.
fn usage(scope: &mut v8::PinScope, args: v8::FunctionCallbackArguments, mut rv: v8::ReturnValue) {
    cv::call(scope, &args, &mut rv, |cx, _| {
        crate::dom::opaque_storage(cx, "storage")?;
        let key = storage_key(&cx.realm);
        let net = cx.st().net.clone();
        let used: usize = net.borrow_mut().idb(&key).data().bytes();
        let caches = net.borrow_mut().caches(&key).bytes();
        let most = crate::indexeddb::MAX_BYTES + pageon_net::caches::MAX_BYTES;
        let all = [used, caches, most].map(|n| Out::Num(n as f64));
        Ok(Out::List(all.into()))
    });
}

/// `active()`: whether this document is shown still.
fn active(scope: &mut v8::PinScope, args: v8::FunctionCallbackArguments, mut rv: v8::ReturnValue) {
    cv::call(scope, &args, &mut rv, |cx, _| {
        Ok(Out::Bool(crate::frames::active(&cx.realm)))
    });
}

/// `news(f)`: the function that is told what the host has to say.
fn news(scope: &mut v8::PinScope, args: v8::FunctionCallbackArguments, mut rv: v8::ReturnValue) {
    cv::call(scope, &args, &mut rv, |cx, args| {
        let f = cv::value(cx, args.get(0));
        cx.st().news = Some(f);
        Ok(Out::Undefined)
    });
}

/// `host.services()`: evaluates the script side and returns what makes its objects.
pub(crate) fn load(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    cv::call(scope, &args, &mut rv, |cx, _| {
        let failed = || Error::Type("the platform services failed to load".into());
        let scope = &mut *cx.scope;
        let host = v8::Object::new(scope);
        for (name, f) in [
            ("lock", v8::Function::new(scope, lock)),
            ("unlock", v8::Function::new(scope, unlock)),
            ("locks", v8::Function::new(scope, locks)),
            ("cookies", v8::Function::new(scope, cookies)),
            ("setCookie", v8::Function::new(scope, set_cookie)),
            ("watchCookies", v8::Function::new(scope, watch_cookies)),
            ("usage", v8::Function::new(scope, usage)),
            ("active", v8::Function::new(scope, active)),
            ("news", v8::Function::new(scope, news)),
        ] {
            if let (Some(k), Some(f)) = (v8::String::new(scope, name), f) {
                host.set(scope, k.into(), f.into());
            }
        }
        let made = crate::engine::evaluate(scope, SOURCE)
            .and_then(|f| v8::Local::<v8::Function>::try_from(f).ok())
            .and_then(|f| {
                let this = v8::undefined(scope).into();
                f.call(scope, this, &[host.into()])
            })
            .ok_or_else(failed)?;
        Ok(Out::Value(v8::Global::new(scope, made)))
    });
}

/// Hands news to the script side.
pub(crate) fn deliver(cx: &mut Cx<'_, '_, '_>, news: News) -> R<()> {
    let news = match news {
        News::Service(what) => return super::service_workers::deliver(cx, *what),
        other => other,
    };
    let Some(f) = cx.st().news.clone() else {
        return Ok(());
    };
    let args = match news {
        News::Lock(id, what) => [Out::Num(id as f64), Out::Str(what.into())],
        News::Cookies(changed, deleted) => {
            let pairs = changed.into_iter().flat_map(|(n, v)| [n, v]);
            [pairs.collect(), deleted]
                .map(|l: Vec<String>| Out::List(l.into_iter().map(Out::Str).collect()))
        }
        News::Service(_) => return Ok(()),
    };
    let args = args.map(|a| cx.js_value(a));
    let this = v8::undefined(cx.scope).into();
    cx.invoke(&f, this, &args).map(|_| ())
}

/// The cookies the scripts of `realm` may see now.
fn seen(realm: &crate::realm::Realm) -> Vec<pageon_net::Cookie> {
    let now = realm.shared.borrow().now as u64;
    let st = realm.st.borrow();
    let net = st.net.borrow();
    net.script_cookies(&st.client, now)
}

/// Tells `realm`, which asked for it, what changed in the cookies it sees since it was last
/// told.
pub(crate) fn look_at_cookies(realm: &crate::realm::Realm) {
    if realm.st.borrow().cookies_seen.is_none() {
        return;
    }
    let now = seen(realm);
    let Some(before) = realm.st.borrow_mut().cookies_seen.replace(now.clone()) else {
        return;
    };
    let same = |a: &pageon_net::Cookie, b: &pageon_net::Cookie| {
        a.name == b.name && a.domain == b.domain && a.path == b.path
    };
    let changed: Vec<(String, String)> = now
        .iter()
        .filter(|c| !before.contains(c))
        .map(|c| (c.name.clone(), c.value.clone()))
        .collect();
    let deleted: Vec<String> = before
        .iter()
        .filter(|b| !now.iter().any(|n| same(b, n)))
        .map(|b| b.name.clone())
        .collect();
    if !changed.is_empty() || !deleted.is_empty() {
        realm.shared.borrow_mut().post(Mail::News {
            realm: realm.id,
            news: News::Cookies(changed, deleted),
        });
    }
}

/// Tells the realms that watch cookies about those that changed since they were last told.
pub(crate) fn cookies_moved(shared: &RefCell<Shared>, count: u64) {
    let mut behind = Vec::new();
    {
        let mut sh = shared.borrow_mut();
        let sh = &mut *sh;
        for (realm, at) in &mut sh.cookie_watch {
            if *at != count {
                *at = count;
                behind.push(sh.realms.get(*realm).cloned());
            }
        }
    }
    for r in behind.into_iter().flatten().filter_map(|r| r.upgrade()) {
        look_at_cookies(&r);
    }
}
