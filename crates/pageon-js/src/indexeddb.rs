//! IndexedDB. Its classes and events are script (`indexeddb.js`, evaluated on first use); here
//! is what that script asks the host: keys and values as bytes, the records, and whose turn it
//! is. The databases are the session's ([`pageon_net::idb`]), one set for each storage key, so
//! every document, frame, worker and tab of a site works on the same ones.

use std::cell::{Cell, RefCell};
use std::ops::Bound;
use std::rc::{Rc, Weak};

use pageon_net::idb::turns::{Notice, Owner, Site, What};
use pageon_net::idb::{
    Changes, Databases, Direction, Index, Key, KeyBytes, KeyPath, Name, Range, Refused,
};

use crate::cv::{self, Cx, Error, Out, R};
use crate::dom::broadcast::{Cast, storage_key};
use crate::realm::{Mail, Shared};
use crate::windows::Windows;

pub(crate) use pageon_net::idb::MAX_BYTES;

/// The script side.
const SOURCE: &str = include_str!("indexeddb.js");

/// Reads the value at a key path.
pub(crate) const KEY_PATH: &str = include_str!("keypath.js");

/// Most keys in an array key, with those inside them.
pub(crate) const MAX_KEYS: usize = 100_000;

/// What the script side of a realm is told.
#[derive(Debug, Clone, Copy)]
pub enum News {
    /// A task it asked for.
    Task(u64),
    /// From the databases.
    Notice(Notice),
}

/// A document's place at the databases of its site. Dropping it undoes its transactions and
/// closes its connections.
#[derive(Debug)]
pub struct Seat {
    net: Rc<RefCell<pageon_net::Net>>,
    key: String,
    owner: Owner,
    shared: Weak<RefCell<Shared>>,
    windows: Option<Rc<RefCell<Windows>>>,
    /// The function that takes [`News`].
    news: RefCell<Option<cv::Value>>,
    /// A script made a transaction that is active until it is over.
    fresh: Cell<bool>,
}

impl Seat {
    /// Does something at the databases, and passes on what it has to say.
    fn at<T>(&self, f: impl FnOnce(&mut Site) -> T) -> T {
        let mut net = self.net.borrow_mut();
        let site = net.idb(&self.key);
        let result = f(site);
        let notices = site.take_notices();
        drop(net);
        for n in notices {
            if n.to.engine == self.owner.engine {
                if let Some(sh) = self.shared.upgrade() {
                    sh.borrow_mut().post(Mail::Idb {
                        realm: n.to.realm,
                        news: News::Notice(n),
                    });
                }
            } else if let (Some(w), Some(windows)) = (n.to.window, &self.windows) {
                windows.borrow_mut().tell(w, &self.key, n);
            }
        }
        result
    }

    /// Wakes the tabs whose transactions one of this tab waits for.
    fn hurry(&self) {
        let Some(windows) = &self.windows else { return };
        let owners = self.net.borrow_mut().idb(&self.key).in_the_way(&self.owner);
        for to in owners {
            if let Some(w) = to.window {
                let (id, what) = (0, What::Hurry);
                windows
                    .borrow_mut()
                    .tell(w, &self.key, Notice { to, id, what });
            }
        }
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        // A session that ends has nobody left to tell.
        if self.net.try_borrow_mut().is_ok() {
            let owner = self.owner;
            self.at(|s| s.leave(|o| *o == owner));
        }
    }
}

/// Gives the turn of tabs that are not used to window `own`, which waits for it; whether there
/// was any to give.
pub fn free(net: &RefCell<pageon_net::Net>, windows: &RefCell<Windows>, own: u32) -> bool {
    let told = net.borrow_mut().idb_free(own);
    let any = !told.is_empty();
    for (key, n) in told {
        if let Some(w) = n.to.window {
            windows.borrow_mut().tell(w, &key, n);
        }
    }
    any
}

fn seat(cx: &Cx<'_, '_, '_>) -> R<Rc<Seat>> {
    cx.st().idb.clone().ok_or(Error::Terminated)
}

// ----- What passes between the script and the host -----

/// A string whose units are bytes.
fn bytes(cx: &mut Cx<'_, '_, '_>, v: v8::Local<'_, v8::Value>) -> Option<Vec<u8>> {
    let s = v8::Local::<v8::String>::try_from(v).ok()?;
    let mut out = vec![0; s.length()];
    s.write_one_byte_v2(cx.scope, 0, &mut out, v8::WriteFlags::empty());
    Some(out)
}

fn key_bytes(cx: &mut Cx<'_, '_, '_>, v: v8::Local<'_, v8::Value>) -> R<KeyBytes> {
    bytes(cx, v).map(Into::into).ok_or(Error::Terminated)
}

fn from_bytes(cx: &mut Cx<'_, '_, '_>, b: &[u8]) -> Out {
    let s = v8::String::new_from_one_byte(cx.scope, b, v8::NewStringType::Normal);
    s.map_or(Out::Undefined, |s| Out::Value(cx.keep(s.into())))
}

fn name(cx: &mut Cx<'_, '_, '_>, v: v8::Local<'_, v8::Value>) -> Name {
    units(cx.scope, v)
}

fn units(scope: &mut v8::PinScope<'_, '_>, v: v8::Local<'_, v8::Value>) -> Name {
    let Ok(s) = v8::Local::<v8::String>::try_from(v) else {
        return Name::new();
    };
    let mut out = vec![0; s.length()];
    s.write_v2(scope, 0, &mut out, v8::WriteFlags::empty());
    out
}

fn from_name(n: &[u16]) -> Out {
    Out::Text(crate::wide::encode(n))
}

fn number(cx: &mut Cx<'_, '_, '_>, v: v8::Local<'_, v8::Value>) -> u64 {
    v.number_value(cx.scope).unwrap_or(0.0) as u64
}

fn id(cx: &mut Cx<'_, '_, '_>, v: v8::Local<'_, v8::Value>) -> u32 {
    number(cx, v) as u32
}

fn path(cx: &mut Cx<'_, '_, '_>, v: v8::Local<'_, v8::Value>) -> Option<KeyPath> {
    if let Ok(all) = v8::Local::<v8::Array>::try_from(v) {
        let parts = (0..all.length()).filter_map(|i| {
            let part = all.get_index(cx.scope, i)?;
            Some(name(cx, part))
        });
        return Some(KeyPath::Many(parts.collect()));
    }
    v.is_string().then(|| KeyPath::One(name(cx, v)))
}

fn from_path(p: &KeyPath) -> Out {
    match p {
        KeyPath::One(n) => from_name(n),
        KeyPath::Many(all) => Out::List(all.iter().map(|n| from_name(n)).collect()),
    }
}

/// The range that arguments `i` to `i + 2` are: the bounds, and which of them are open.
fn range(cx: &mut Cx<'_, '_, '_>, args: &v8::FunctionCallbackArguments, i: i32) -> (Range, u32) {
    let flags = id(cx, args.get(i + 2));
    let mut bound = |at: i32, open: u32| match bytes(cx, args.get(at)) {
        Some(k) if flags & open != 0 => Bound::Excluded(k.into()),
        Some(k) => Bound::Included(k.into()),
        None => Bound::Unbounded,
    };
    let (lower, upper) = (bound(i, 1), bound(i + 1, 2));
    (Range { lower, upper }, flags)
}

const fn direction(flags: u32) -> Direction {
    Direction {
        back: flags & 4 != 0,
        unique: flags & 8 != 0,
    }
}

const fn refusal(r: Refused) -> &'static str {
    match r {
        Refused::Constraint => "ConstraintError",
        Refused::Quota => "QuotaExceededError",
        Refused::Gone => "InvalidStateError",
    }
}

fn said<T>(r: Result<T, Refused>, f: impl FnOnce(T) -> Out) -> Out {
    r.map_or_else(|r| Out::Str(refusal(r).into()), f)
}

/// Does something for the running transaction that the first argument names.
fn work<T>(
    cx: &mut Cx<'_, '_, '_>,
    args: &v8::FunctionCallbackArguments,
    f: impl FnOnce(&mut Databases, &Name, &mut Changes) -> Result<T, Refused>,
) -> R<Result<T, Refused>> {
    let tx = number(cx, args.get(0));
    Ok(seat(cx)?.at(|s| {
        let (data, db, done) = s.work(tx).ok_or(Refused::Gone)?;
        f(data, db, done)
    }))
}

// ----- Keys -----

/// The key that a value is; `None` if it is none.
pub(crate) fn to_key(
    scope: &mut v8::PinScope<'_, '_>,
    v: v8::Local<'_, v8::Value>,
    depth: usize,
    left: &mut usize,
) -> R<Option<Key>> {
    if *left == 0 || depth > 64 {
        return Ok(None);
    }
    *left -= 1;
    if v.is_number() {
        let n = v.number_value(scope).unwrap_or(f64::NAN);
        return Ok((!n.is_nan()).then_some(Key::Number(n)));
    }
    if let Ok(d) = v8::Local::<v8::Date>::try_from(v) {
        let n = d.value_of();
        return Ok((!n.is_nan()).then_some(Key::Date(n)));
    }
    if v.is_string() {
        return Ok(Some(Key::Text(units(scope, v))));
    }
    if let Ok(view) = v8::Local::<v8::ArrayBufferView>::try_from(v) {
        let whole = view.buffer(scope);
        if whole.is_none_or(|b| b.was_detached()) {
            return Ok(None);
        }
        let mut out = vec![0; view.byte_length()];
        view.copy_contents(&mut out);
        return Ok(Some(Key::Binary(out)));
    }
    if let Ok(b) = v8::Local::<v8::ArrayBuffer>::try_from(v) {
        if b.was_detached() {
            return Ok(None);
        }
        let Some(view) = v8::Uint8Array::new(scope, b, 0, b.byte_length()) else {
            return Ok(None);
        };
        let mut out = vec![0; view.byte_length()];
        view.copy_contents(&mut out);
        return Ok(Some(Key::Binary(out)));
    }
    let Ok(all) = v8::Local::<v8::Array>::try_from(v) else {
        return Ok(None);
    };
    let mut keys = Vec::new();
    for i in 0..all.length() {
        let item = {
            v8::tc_scope!(let tc, scope);
            let at = v8::String::new(tc, &i.to_string()).ok_or(Error::Terminated)?;
            let there = all.has_own_property(tc, at.into());
            let item = match there {
                Some(true) => all.get_index(tc, i),
                Some(false) => return Ok(None),
                None => None,
            };
            match item {
                Some(v) => v8::Global::new(tc, v),
                None => return Err(cv::rethrow(tc)),
            }
        };
        let item = v8::Local::new(scope, &item);
        match to_key(scope, item, depth + 1, left)? {
            Some(k) => keys.push(k),
            None => return Ok(None),
        }
    }
    Ok(Some(Key::Array(keys)))
}

pub(crate) fn from_key<'s>(scope: &mut v8::PinScope<'s, '_>, k: &Key) -> v8::Local<'s, v8::Value> {
    match k {
        Key::Number(n) => v8::Number::new(scope, *n).into(),
        Key::Date(n) => match v8::Date::new(scope, *n) {
            Some(d) => d.into(),
            None => v8::undefined(scope).into(),
        },
        Key::Text(t) => v8::String::new_from_two_byte(scope, t, v8::NewStringType::Normal)
            .unwrap_or_else(|| v8::String::empty(scope))
            .into(),
        Key::Binary(b) => {
            let store = v8::ArrayBuffer::new_backing_store_from_vec(b.clone()).make_shared();
            v8::ArrayBuffer::with_backing_store(scope, &store).into()
        }
        Key::Array(all) => {
            let all: Vec<_> = all.iter().map(|k| from_key(scope, k)).collect();
            v8::Array::new_with_elements(scope, &all).into()
        }
    }
}

fn key_out(cx: &mut Cx<'_, '_, '_>, b: &[u8]) -> Out {
    match Key::decode(b) {
        Some(k) => {
            let v = from_key(cx.scope, &k);
            Out::Value(cx.keep(v))
        }
        None => Out::Undefined,
    }
}

/// Makes the functions of the host: each a name, and what it does with its arguments.
macro_rules! host {
    ($($(#[$doc:meta])* $name:ident $js:literal |$cx:ident, $args:ident| $body:block)*) => {
        $($(#[$doc])* fn $name(
            scope: &mut v8::PinScope,
            args: v8::FunctionCallbackArguments,
            mut rv: v8::ReturnValue,
        ) {
            cv::call(scope, &args, &mut rv, |$cx, $args| $body);
        })*

        fn functions(scope: &mut v8::PinScope, host: v8::Local<'_, v8::Object>) {
            $(if let (Some(k), Some(f)) = (v8::String::new(scope, $js), v8::Function::new(scope, $name)) {
                host.set(scope, k.into(), f.into());
            })*
        }
    };
}
pub(crate) use host;

host! {
    /// The key that a value is, as bytes; `undefined` if it is none.
    host_key "key" |cx, args| {
        let k = to_key(cx.scope, args.get(0), 0, &mut { MAX_KEYS })?;
        Ok(match k.and_then(|k| k.encode()) {
            Some(b) => from_bytes(cx, &b),
            None => Out::Undefined,
        })
    }
    /// The value of a key.
    host_unkey "unkey" |cx, args| {
        let b = key_bytes(cx, args.get(0))?;
        Ok(key_out(cx, &b))
    }
    /// A value's structured clone, as bytes.
    host_clone "clone" |cx, args| {
        let v = cv::value(cx, args.get(0));
        let b = crate::dom::session::serialize(cx, &v)?;
        Ok(from_bytes(cx, &b))
    }
    /// The value that such bytes are.
    host_read "read" |cx, args| {
        let b = key_bytes(cx, args.get(0))?;
        crate::dom::session::deserialize(cx, &b).map(Out::Value)
    }
    /// Asks for a task: `news('task', id)`.
    host_task "task" |cx, args| {
        let id = number(cx, args.get(0));
        let realm = cx.realm.id;
        let news = News::Task(id);
        cx.realm.shared.borrow_mut().post(Mail::Idb { realm, news });
        Ok(Out::Undefined)
    }
    /// The function that takes the news.
    host_news "news" |cx, args| {
        let f = cv::value(cx, args.get(0));
        *seat(cx)?.news.borrow_mut() = Some(f);
        Ok(Out::Undefined)
    }
    /// Calls a listener: 1 if it threw, 2 if it is a handler that returned `false`.
    host_listen "listen" |cx, args| {
        let f = cv::value(cx, args.get(0));
        let (this, event) = (cx.keep(args.get(1)), cx.keep(args.get(2)));
        let (this, event) = (cx.local(&this), cx.local(&event));
        let handler = args.get(3).is_true();
        // `handleEvent` is for listeners only.
        let f = if handler && !args.get(0).is_function() { None } else { cx.invoke(&f, this, &[event])? };
        cv::clean_up_after_listener(cx);
        settle(cx);
        Ok(Out::Num(match f {
            None if !handler || args.get(0).is_function() => 1.0,
            Some(v) if handler && cx.local(&v).is_false() => 2.0,
            _ => 0.0,
        }))
    }
    /// The engine fired this event, not the page.
    host_trust "trust" |cx, args| {
        let e = cv::obj(cx, args.get(0), crate::generated::Iface::Event)?;
        crate::dom::event_target::trust(cx, e)?;
        Ok(Out::Undefined)
    }
    /// Whether `stopImmediatePropagation()` ran.
    host_stopped "stopped" |cx, args| {
        let e = cv::obj(cx, args.get(0), crate::generated::Iface::Event)?;
        crate::dom::event_target::stopped(cx, e).map(Out::Bool)
    }
    /// `request(name, open, version)`: its id; 0: too many wait.
    host_request "request" |cx, args| {
        crate::dom::opaque_storage(cx, "indexedDB")?;
        let db = name(cx, args.get(0));
        let version = number(cx, args.get(2));
        let open = args.get(1).is_true().then_some((version > 0).then_some(version));
        let seat = seat(cx)?;
        let id = seat.at(|s| s.request(seat.owner, db, open));
        Ok(Out::Num(id.unwrap_or(0) as f64))
    }
    /// A connection heard `versionchange`.
    host_heard "heard" |cx, args| {
        let c = number(cx, args.get(0));
        seat(cx)?.at(|s| s.heard(c));
        Ok(Out::Undefined)
    }
    /// `close()`.
    host_close "close" |cx, args| {
        let c = number(cx, args.get(0));
        seat(cx)?.at(|s| s.close(c));
        Ok(Out::Undefined)
    }
    /// `begin(connection, stores, writes)`: a transaction's id; 0: too many wait.
    host_begin "begin" |cx, args| {
        let c = number(cx, args.get(0));
        let stores = match v8::Local::<v8::Array>::try_from(args.get(1)) {
            Ok(all) => (0..all.length())
                .filter_map(|i| {
                    let v = all.get_index(cx.scope, i)?;
                    Some(id(cx, v))
                })
                .collect(),
            Err(_) => Vec::new(),
        };
        let write = args.get(2).is_true();
        let seat = seat(cx)?;
        let id = seat.at(|s| s.transaction(c, stores, write));
        seat.fresh.set(true);
        seat.hurry();
        Ok(Out::Num(id.unwrap_or(0) as f64))
    }
    /// `end(transaction, keep)`.
    host_end "end" |cx, args| {
        let (tx, keep) = (number(cx, args.get(0)), args.get(1).is_true());
        seat(cx)?.at(|s| s.end(tx, keep));
        Ok(Out::Undefined)
    }
    /// The databases: name, version, …
    host_list "list" |cx, _args| {
        crate::dom::opaque_storage(cx, "indexedDB")?;
        let all = seat(cx)?.at(|s| s.list());
        let pairs = all.into_iter().flat_map(|(n, v)| [from_name(&n), Out::Num(v as f64)]);
        Ok(Out::List(pairs.collect()))
    }
    /// The stores of a database, each `[id, name, path, auto, [[id, name, path, unique, multi]]]`.
    host_schema "schema" |cx, args| {
        let db = name(cx, args.get(0));
        Ok(seat(cx)?.at(|s| {
            let stores = s.data().get(&db).map(|d| {
                let index = |(n, i): (&u32, &Index)| {
                    let id = Out::Num(f64::from(*n));
                    Out::List(vec![id, from_name(&i.name), from_path(&i.path), Out::Bool(i.unique), Out::Bool(i.multi)])
                };
                let store = |(n, s): (&u32, &pageon_net::idb::Store)| {
                    let path = s.path.as_ref().map_or(Out::Null, from_path);
                    let indexes = Out::List(s.indexes.iter().map(index).collect());
                    Out::List(vec![Out::Num(f64::from(*n)), from_name(&s.name), path, Out::Bool(s.auto), indexes])
                };
                d.stores.iter().map(store).collect()
            });
            Out::List(stores.unwrap_or_default())
        }))
    }
    /// `makeStore(transaction, name, path, auto)`: its id.
    host_make_store "makeStore" |cx, args| {
        let (n, p, auto) = (name(cx, args.get(1)), path(cx, args.get(2)), args.get(3).is_true());
        let made = work(cx, args, |d, db, done| d.make_store(db, n, p, auto, done))?;
        Ok(said(made, |n| Out::Num(f64::from(n))))
    }
    /// `dropStore(transaction, store)`.
    host_drop_store "dropStore" |cx, args| {
        let s = id(cx, args.get(1));
        let _ = work(cx, args, |d, db, done| { d.remove_store(db, s, done); Ok(()) })?;
        Ok(Out::Undefined)
    }
    /// `nameStore(transaction, store, name)`.
    host_name_store "nameStore" |cx, args| {
        let (s, n) = (id(cx, args.get(1)), name(cx, args.get(2)));
        let done = work(cx, args, |d, db, done| d.name_store(db, s, n, done))?;
        Ok(said(done, |()| Out::Undefined))
    }
    /// `makeIndex(transaction, store, name, path, unique, multi)`: its id.
    host_make_index "makeIndex" |cx, args| {
        let (s, n) = (id(cx, args.get(1)), name(cx, args.get(2)));
        let p = path(cx, args.get(3)).unwrap_or(KeyPath::One(Name::new()));
        let index = Index::new(n, p, args.get(4).is_true(), args.get(5).is_true());
        let made = work(cx, args, |d, db, done| d.make_index(db, s, index, done))?;
        Ok(said(made, |n| Out::Num(f64::from(n))))
    }
    /// `dropIndex(transaction, store, index)`.
    host_drop_index "dropIndex" |cx, args| {
        let (s, i) = (id(cx, args.get(1)), id(cx, args.get(2)));
        let _ = work(cx, args, |d, db, done| { d.remove_index(db, s, i, done); Ok(()) })?;
        Ok(Out::Undefined)
    }
    /// `nameIndex(transaction, store, index, name)`.
    host_name_index "nameIndex" |cx, args| {
        let (s, i, n) = (id(cx, args.get(1)), id(cx, args.get(2)), name(cx, args.get(3)));
        let done = work(cx, args, |d, db, done| d.name_index(db, (s, i), n, done))?;
        Ok(said(done, |()| Out::Undefined))
    }
    /// `enter(transaction, store, index, primaryKey, keys)`: a record's keys in a new index.
    host_enter "enter" |cx, args| {
        let (s, i) = (id(cx, args.get(1)), id(cx, args.get(2)));
        let primary = key_bytes(cx, args.get(3))?;
        let keys = strings(cx, args.get(4)).into_iter().map(Into::into).collect();
        let done = work(cx, args, |d, db, _| d.enter(db, (s, i), &primary, keys))?;
        Ok(said(done, |()| Out::Undefined))
    }
    /// `nextKey(transaction, store)`: the next key it makes.
    host_next_key "nextKey" |cx, args| {
        let s = id(cx, args.get(1));
        let n = work(cx, args, |d, db, _| Ok(store(d, db, s)?.next))?;
        Ok(said(n, |n| Out::Num(n as f64)))
    }
    /// `setNextKey(transaction, store, next)`.
    host_set_next_key "setNextKey" |cx, args| {
        let (s, n) = (id(cx, args.get(1)), number(cx, args.get(2)));
        let _ = work(cx, args, |d, db, done| { d.set_next(db, s, n, done); Ok(()) })?;
        Ok(Out::Undefined)
    }
    /// `put(transaction, store, key, value, [index, key, …], add)`.
    host_put "put" |cx, args| {
        let s = id(cx, args.get(1));
        let record = (key_bytes(cx, args.get(2))?, key_bytes(cx, args.get(3))?);
        let mut keys = Vec::new();
        if let Ok(all) = v8::Local::<v8::Array>::try_from(args.get(4)) {
            for i in (0..all.length()).step_by(2) {
                if let (Some(n), Some(k)) = (all.get_index(cx.scope, i), all.get_index(cx.scope, i + 1)) {
                    keys.push((id(cx, n), key_bytes(cx, k)?));
                }
            }
        }
        let add = args.get(5).is_true();
        let done = work(cx, args, |d, db, done| d.put(db, s, record, keys, add, done))?;
        Ok(said(done, |()| Out::Undefined))
    }
    /// `delete(transaction, store, lower, upper, flags)`.
    host_delete "delete" |cx, args| {
        let s = id(cx, args.get(1));
        let (r, _) = range(cx, args, 2);
        let done = work(cx, args, |d, db, done| d.delete(db, s, &r, done))?;
        Ok(said(done, |()| Out::Undefined))
    }
    /// `count(transaction, store, index, lower, upper, flags)`.
    host_count "count" |cx, args| {
        let (s, i) = (id(cx, args.get(1)), id(cx, args.get(2)));
        let (r, _) = range(cx, args, 3);
        let n = work(cx, args, |d, db, _| Ok(store(d, db, s)?.count((i > 0).then_some(i), &r)))?;
        Ok(Out::Num(n.unwrap_or(0) as f64))
    }
    /// `next(transaction, store, index, lower, upper, flags, key, primaryKey, value)`: the next
    /// record after a key, as `[bytes, primary bytes, key, primary key, value]`, or `null`.
    host_next "next" |cx, args| {
        let (s, i) = (id(cx, args.get(1)), id(cx, args.get(2)));
        let (r, flags) = range(cx, args, 3);
        let at = match (bytes(cx, args.get(6)), bytes(cx, args.get(7))) {
            (Some(k), Some(p)) => Some((KeyBytes::from(k), KeyBytes::from(p))),
            _ => None,
        };
        let found = work(cx, args, |d, db, _| {
            let at = at.as_ref().map(|(k, p)| (k, p));
            Ok(store(d, db, s)?.next((i > 0).then_some(i), &r, direction(flags), at))
        })?;
        let Some(f) = found.ok().flatten() else {
            return Ok(Out::Null);
        };
        let value = if args.get(8).is_true() {
            crate::dom::session::deserialize(cx, &f.value).map(Out::Value)?
        } else {
            Out::Undefined
        };
        Ok(Out::List(vec![
            from_bytes(cx, &f.key),
            from_bytes(cx, &f.primary),
            key_out(cx, &f.key),
            key_out(cx, &f.primary),
            value,
        ]))
    }
    /// `all(transaction, store, index, lower, upper, flags, most, what)`: of the records in a
    /// range, the `value`s, the primary `key`s, whole `record`s (key, primary key, value, …),
    /// or for a new index `pair`s (primary bytes, value, …).
    host_all "all" |cx, args| {
        let (s, i) = (id(cx, args.get(1)), id(cx, args.get(2)));
        let (r, flags) = range(cx, args, 3);
        let most = match number(cx, args.get(6)) {
            0 => usize::MAX,
            n => n as usize,
        };
        let what = cv::string(cx, args.get(7))?;
        let found = work(cx, args, |d, db, _| {
            let s = store(d, db, s)?;
            let mut all: Vec<pageon_net::idb::Found> = Vec::new();
            while all.len() < most {
                let at = all.last().map(|f| (&f.key, &f.primary));
                match s.next((i > 0).then_some(i), &r, direction(flags), at) {
                    Some(f) => all.push(f),
                    None => break,
                }
            }
            Ok(all)
        })?;
        let mut out = Vec::new();
        for f in found.unwrap_or_default() {
            match &*what {
                "key" => {
                    out.push(key_out(cx, &f.primary));
                    continue;
                }
                "record" => out.extend([key_out(cx, &f.key), key_out(cx, &f.primary)]),
                "pair" => out.push(from_bytes(cx, &f.primary)),
                _ => {}
            }
            out.push(crate::dom::session::deserialize(cx, &f.value).map(Out::Value)?);
        }
        Ok(Out::List(out))
    }
}

fn store<'d>(
    d: &'d Databases,
    db: &Name,
    store: u32,
) -> Result<&'d pageon_net::idb::Store, Refused> {
    d.get(db)
        .and_then(|d| d.stores.get(&store))
        .ok_or(Refused::Gone)
}

fn strings(cx: &mut Cx<'_, '_, '_>, v: v8::Local<'_, v8::Value>) -> Vec<Vec<u8>> {
    let Ok(all) = v8::Local::<v8::Array>::try_from(v) else {
        return Vec::new();
    };
    let one = |i| {
        let v = all.get_index(cx.scope, i)?;
        bytes(cx, v)
    };
    (0..all.length()).filter_map(one).collect()
}

/// `host.idb()`: evaluates the script side and returns its globals.
pub(crate) fn load(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    cv::call(scope, &args, &mut rv, |cx, _| {
        let place = crate::frames::own_place(cx);
        let owner = Owner {
            window: place.as_ref().map(|(_, id)| *id),
            engine: cx.realm.shared.borrow().engine,
            realm: cx.realm.id,
        };
        let net = cx.st().net.clone();
        let key = storage_key(&cx.realm);
        let seat = Seat {
            net,
            key,
            owner,
            shared: Rc::downgrade(&cx.realm.shared),
            windows: place.map(|(w, _)| w),
            news: RefCell::new(None),
            fresh: Cell::new(false),
        };
        cx.st().idb = Some(Rc::new(seat));
        let scope = &mut *cx.scope;
        let host = v8::Object::new(scope);
        functions(scope, host);
        if let (Some(k), Some(f)) = (
            v8::String::new(scope, "at"),
            crate::engine::evaluate(scope, KEY_PATH),
        ) {
            host.set(scope, k.into(), f);
        }
        let made = crate::engine::evaluate(scope, SOURCE)
            .and_then(|f| v8::Local::<v8::Function>::try_from(f).ok())
            .and_then(|f| {
                let this = v8::undefined(scope).into();
                f.call(scope, this, &[host.into()])
            })
            .ok_or_else(|| Error::Type("IndexedDB failed to load".into()))?;
        Ok(Out::Value(v8::Global::new(scope, made)))
    });
}

fn tell(cx: &mut Cx<'_, '_, '_>, what: &str, numbers: &[u64]) -> R<()> {
    let Some(f) = cx.st().idb.as_ref().and_then(|s| s.news.borrow().clone()) else {
        return Ok(());
    };
    let mut args = vec![cx.str(what).into()];
    for n in numbers {
        args.push(v8::Number::new(cx.scope, *n as f64).into());
    }
    let this = v8::undefined(cx.scope).into();
    cx.invoke(&f, this, &args).map(|_| ())
}

/// Hands news to the script side: a task of its own.
pub(crate) fn deliver(cx: &mut Cx<'_, '_, '_>, news: News) -> R<()> {
    let n = match news {
        News::Task(id) => return tell(cx, "task", &[id]),
        News::Notice(n) => n,
    };
    let (what, mut numbers) = match n.what {
        What::Opened(connection, version) => ("opened", vec![connection, version]),
        What::Upgrade(c, tx, old, new) => ("upgrade", vec![c, tx, old, new]),
        What::Older => ("older", vec![]),
        What::Full => ("full", vec![]),
        What::Blocked(old, new) => ("blocked", vec![old, new]),
        What::Deleted(old) => ("deleted", vec![old]),
        What::Changing(old, new) => ("changing", vec![old, new]),
        What::Start => ("start", vec![]),
        What::Undone => ("undone", vec![]),
        What::Hurry => return Ok(()),
    };
    numbers.insert(0, n.id);
    tell(cx, what, &numbers)
}

/// Whether a notice is for a document of this engine.
pub(crate) fn mine(shared: &Shared, cast: &Cast) -> Option<Mail> {
    match cast {
        Cast::Database(n) if n.to.engine == shared.engine => Some(Mail::Idb {
            realm: n.to.realm,
            news: News::Notice(*n),
        }),
        _ => None,
    }
}

/// The script that ran and its microtasks are over: transactions it made take no more
/// requests until one of theirs is answered.
pub(crate) fn settle(cx: &mut Cx<'_, '_, '_>) {
    let fresh = cx.st().idb.as_ref().is_some_and(|s| s.fresh.replace(false));
    if fresh {
        let _ = tell(cx, "settle", &[]);
    }
}
