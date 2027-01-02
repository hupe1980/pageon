//! The databases of a session in a saved state, and back: V8's clones on one side, what
//! Playwright writes on the other (`state.js`). It runs in the content process, in a context
//! without a page; a page's scripts never see it, and it runs none of theirs.

use pageon_net::idb::{Changes, Databases, Index, Key, KeyBytes, KeyPath, Name, Refused, Store};
use pageon_net::{
    DatabaseState, IndexState, Net, OriginState, Raw, RecordState, StorageState, StoreState,
};

use crate::dom::session::{deserialize_in, serialize_in};
use crate::indexeddb::{KEY_PATH, from_key, to_key};

/// The script side.
const SOURCE: &str = include_str!("state.js");

/// Most kinds of things a state says it left out.
const MAX_LEFT_OUT: usize = 20;

/// Adds the databases of `net` to `state`, without the changes of unfinished transactions.
pub fn add_databases(net: &mut Net, state: &mut StorageState) {
    let keys = net.idb_keys().into_iter().filter(|(k, _)| !k.contains('^'));
    let all: Vec<(String, Databases)> = keys
        .map(|(k, _)| (k.clone(), net.idb(&k).committed()))
        .filter(|(_, d)| d.iter().any(|(_, d)| d.version > 0))
        .collect();
    if all.is_empty() {
        return;
    }
    with(|scope, tools| {
        for (origin, data) in all {
            let databases = data.iter().filter(|(_, d)| d.version > 0);
            let databases = databases.map(|(name, d)| DatabaseState {
                name: text(name),
                version: d.version,
                stores: d
                    .stores
                    .values()
                    .map(|s| {
                        store_out(scope, tools, s, (&origin, &text(name)), &mut state.left_out)
                    })
                    .collect(),
            });
            let databases = databases.collect();
            match state.origins.iter_mut().find(|o| o.origin == origin) {
                Some(o) => o.indexed_db = databases,
                None => state.origins.push(OriginState {
                    origin,
                    indexed_db: databases,
                    ..OriginState::default()
                }),
            }
        }
    });
    state.origins.sort_by(|a, b| a.origin.cmp(&b.origin));
    state.left_out.truncate(MAX_LEFT_OUT);
}

/// Puts the databases of `state` into `net`, in the place of equally named ones; says what it
/// could not read.
pub fn set_databases(net: &mut Net, state: &StorageState) -> Vec<String> {
    let mut left_out = Vec::new();
    if state.origins.iter().all(|o| o.indexed_db.is_empty()) {
        return left_out;
    }
    with(|scope, tools| {
        for o in &state.origins {
            for d in &o.indexed_db {
                let made = net
                    .idb(&o.origin)
                    .restore(|data| database_in(scope, tools, data, d));
                let why = match made {
                    Ok(0) => continue,
                    Ok(n) => format!("{n} record(s) are not in Playwright's format"),
                    Err(Refused::Quota) => "it is larger than a site may store".into(),
                    Err(_) => "it does not fit its own description".into(),
                };
                left_out.push(format!(
                    "database {:?} of {}: {why}",
                    clip(&d.name),
                    clip(&o.origin)
                ));
            }
        }
    });
    left_out.truncate(MAX_LEFT_OUT);
    left_out
}

/// `state.js` and `keypath.js`, evaluated.
struct Tools<'s> {
    pack: v8::Local<'s, v8::Function>,
    unpack: v8::Local<'s, v8::Function>,
    at: v8::Local<'s, v8::Function>,
    none: v8::Local<'s, v8::Value>,
}

fn with(f: impl for<'s, 'i> FnOnce(&mut v8::PinScope<'s, 'i>, &Tools<'s>)) {
    let mut engine = crate::Engine::new(0, 1, crate::Limits::default());
    engine.plain(|scope| {
        if let Some(t) = tools(scope) {
            f(scope, &t);
        }
    });
}

fn tools<'s>(scope: &mut v8::PinScope<'s, '_>) -> Option<Tools<'s>> {
    let both: v8::Local<v8::Object> = crate::engine::evaluate(scope, SOURCE)?.try_into().ok()?;
    let get = |name: &str| -> Option<v8::Local<'s, v8::Function>> {
        let key = v8::String::new(scope, name)?;
        both.get(scope, key.into())?.try_into().ok()
    };
    let (pack, unpack) = (get("pack")?, get("unpack")?);
    let none: v8::Local<v8::Value> = v8::Symbol::new(scope, None).into();
    let reads: v8::Local<v8::Function> =
        crate::engine::evaluate(scope, KEY_PATH)?.try_into().ok()?;
    let at = call(scope, reads, &[none])?.try_into().ok()?;
    Some(Tools {
        pack,
        unpack,
        at,
        none,
    })
}

/// Calls a tool; `None` when it throws.
fn call<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    f: v8::Local<'s, v8::Function>,
    args: &[v8::Local<'s, v8::Value>],
) -> Option<v8::Local<'s, v8::Value>> {
    let this = v8::undefined(scope).into();
    let result = {
        v8::tc_scope!(let tc, scope);
        let v = f.call(tc, this, args)?;
        v8::Global::new(tc, v)
    };
    Some(v8::Local::new(scope, &result))
}

/// Text of a page, short enough for a message.
fn clip(s: &str) -> String {
    s.chars().take(60).collect()
}

fn text(name: &[u16]) -> String {
    String::from_utf16_lossy(name)
}

fn units(s: &str) -> Name {
    s.encode_utf16().collect()
}

/// Splits a key path into the two members it has in the format.
fn path_out(path: Option<&KeyPath>) -> (Option<String>, Option<Vec<String>>) {
    match path {
        None => (None, None),
        Some(KeyPath::One(p)) => (Some(text(p)), None),
        Some(KeyPath::Many(all)) => (None, Some(all.iter().map(|p| text(p)).collect())),
    }
}

fn path_in(one: Option<&String>, many: Option<&Vec<String>>) -> Option<KeyPath> {
    match many {
        Some(all) => Some(KeyPath::Many(all.iter().map(|p| units(p)).collect())),
        None => one.map(|p| KeyPath::One(units(p))),
    }
}

/// A value as JSON, and whether that is encoded.
fn pack<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    tools: &Tools<'s>,
    v: v8::Local<'s, v8::Value>,
) -> Option<(Raw, bool)> {
    let packed = call(scope, tools.pack, &[v])?.to_rust_string_lossy(scope);
    let (kind, json) = packed.split_at_checked(1)?;
    Some((Raw::new(json.to_string())?, kind == "t"))
}

fn store_out<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    tools: &Tools<'s>,
    s: &Store,
    (origin, db): (&str, &str),
    left_out: &mut Vec<String>,
) -> StoreState {
    let mut records = Vec::with_capacity(s.len());
    let mut lost = 0;
    for (key, value) in s.records() {
        v8::scope!(let scope, scope);
        match record_out(scope, tools, s.path.is_none().then_some(key), value) {
            Some(r) => records.push(r),
            None => lost += 1,
        }
    }
    if lost > 0 {
        left_out.push(format!(
            "{lost} record(s) of {:?} in database {:?} of {}: they hold a file, a picture or a key, which the format has no place for",
            clip(&text(&s.name)),
            clip(db),
            clip(origin)
        ));
    }
    let (key_path, key_path_array) = path_out(s.path.as_ref());
    StoreState {
        name: text(&s.name),
        records,
        indexes: s.indexes.values().map(index_out).collect(),
        auto_increment: s.auto,
        key_path,
        key_path_array,
    }
}

fn index_out(i: &Index) -> IndexState {
    let (key_path, key_path_array) = path_out(Some(&i.path));
    IndexState {
        name: text(&i.name),
        key_path,
        key_path_array,
        multi_entry: i.multi,
        unique: i.unique,
    }
}

fn record_out<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    tools: &Tools<'s>,
    key: Option<&KeyBytes>,
    value: &[u8],
) -> Option<RecordState> {
    let mut r = RecordState::default();
    if let Some(k) = key {
        let k = from_key(scope, &Key::decode(k)?);
        match pack(scope, tools, k)? {
            (k, true) => r.key_encoded = Some(k),
            (k, false) => r.key = Some(k),
        }
    }
    let v = deserialize_in(scope, value, Vec::new()).ok()?;
    let v = v8::Local::new(scope, &v);
    match pack(scope, tools, v)? {
        (v, true) => r.value_encoded = Some(v),
        (v, false) => r.value = Some(v),
    }
    Some(r)
}

/// Puts a database in; how many of its records could not be read. One that cannot be made is
/// not kept in part.
fn database_in<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    tools: &Tools<'s>,
    data: &mut Databases,
    d: &DatabaseState,
) -> Result<usize, Refused> {
    let name = units(&d.name);
    data.remove(&name);
    let made = fill(scope, tools, data, &name, d);
    if made.is_err() {
        data.remove(&name);
    }
    made
}

fn fill<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    tools: &Tools<'s>,
    data: &mut Databases,
    db: &Name,
    d: &DatabaseState,
) -> Result<usize, Refused> {
    if d.version == 0 || !data.make(db) {
        return Err(Refused::Quota);
    }
    let done = &mut Changes::default();
    data.set_version(db, d.version, done);
    let mut lost = 0;
    for s in &d.stores {
        let path = path_in(s.key_path.as_ref(), s.key_path_array.as_ref());
        let store = data.make_store(db, units(&s.name), path.clone(), s.auto_increment, done)?;
        let mut indexes = Vec::new();
        for i in &s.indexes {
            let path = path_in(i.key_path.as_ref(), i.key_path_array.as_ref());
            let path = path.ok_or(Refused::Gone)?;
            let index = Index::new(units(&i.name), path.clone(), i.unique, i.multi_entry);
            indexes.push((
                data.make_index(db, store, index, done)?,
                path,
                i.multi_entry,
            ));
        }
        let mut next = 1;
        for r in &s.records {
            v8::scope!(let scope, scope);
            let Some((key, value, keys)) = record_in(scope, tools, r, path.as_ref(), &indexes)
            else {
                lost += 1;
                continue;
            };
            if let Some(Key::Number(n)) = Key::decode(&key)
                && n >= 1.0
            {
                next = next.max((n.min(MAX_MADE) as u64) + 1);
            }
            data.put(db, store, (key, value), keys, false, done)?;
        }
        data.set_next(db, store, next, done);
    }
    Ok(lost)
}

/// The last key that a store makes.
const MAX_MADE: f64 = 9_007_199_254_740_992.0;

type Indexed = (u32, KeyPath, bool);

/// A record as the store takes it: its key, its value and its keys in the indexes.
type Entry = (KeyBytes, KeyBytes, Vec<(u32, KeyBytes)>);

fn record_in<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    tools: &Tools<'s>,
    r: &RecordState,
    path: Option<&KeyPath>,
    indexes: &[Indexed],
) -> Option<Entry> {
    let value = unpack(scope, tools, r.value.as_ref(), r.value_encoded.as_ref())?;
    let key = match path {
        Some(p) => find(scope, tools, value, p)?,
        None => unpack(scope, tools, r.key.as_ref(), r.key_encoded.as_ref())?,
    };
    let key = encode(scope, key)?;
    let mut keys = Vec::new();
    for (index, path, multi) in indexes {
        let Some(found) = find(scope, tools, value, path) else {
            continue;
        };
        match v8::Local::<v8::Array>::try_from(found) {
            Ok(all) if *multi => {
                for i in 0..all.length() {
                    let one = all.get_index(scope, i)?;
                    keys.extend(encode(scope, one).map(|k| (*index, k)));
                }
            }
            _ => keys.extend(encode(scope, found).map(|k| (*index, k))),
        }
    }
    let bytes = serialize_in(scope, value, Vec::new()).ok()?;
    Some((key, bytes.into(), keys))
}

fn encode(scope: &mut v8::PinScope<'_, '_>, v: v8::Local<'_, v8::Value>) -> Option<KeyBytes> {
    to_key(scope, v, 0, &mut { crate::indexeddb::MAX_KEYS })
        .ok()??
        .encode()
}

/// The value at a key path.
fn find<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    tools: &Tools<'s>,
    value: v8::Local<'s, v8::Value>,
    path: &KeyPath,
) -> Option<v8::Local<'s, v8::Value>> {
    let one = |p: &Name| {
        let p = v8::String::new_from_two_byte(scope, p, v8::NewStringType::Normal);
        p.map(v8::Local::<v8::Value>::from)
    };
    let path = match path {
        KeyPath::One(p) => one(p)?,
        KeyPath::Many(all) => {
            let all: Option<Vec<_>> = all.iter().map(one).collect();
            v8::Array::new_with_elements(scope, &all?).into()
        }
    };
    call(scope, tools.at, &[value, path]).filter(|v| *v != tools.none)
}

/// The value of either member; that of neither is `undefined`, as JavaScript has it.
fn unpack<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    tools: &Tools<'s>,
    plain: Option<&Raw>,
    encoded: Option<&Raw>,
) -> Option<v8::Local<'s, v8::Value>> {
    let text = match (plain, encoded) {
        (Some(v), _) => format!("p{}", v.text()),
        (None, Some(v)) => format!("t{}", v.text()),
        (None, None) => return Some(v8::null(scope).into()),
    };
    let text = v8::String::new(scope, &text)?;
    call(scope, tools.unpack, &[text.into()])
}
