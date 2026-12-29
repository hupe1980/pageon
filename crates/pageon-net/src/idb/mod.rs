//! The databases of IndexedDB: what a site keeps in them, for a session. One [`Databases`] for
//! each storage key, shared by every document, frame, worker and tab that has the key.
//!
//! Keys are bytes that sort as the standard compares keys, so ranges and cursors are ranges of
//! an ordered map. Values are structured clones, never read here. A change made for a
//! transaction goes with what takes it back, so an abort leaves nothing behind.

pub mod turns;

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Bound;
use std::rc::Rc;

/// Bytes an origin may keep: names, keys and values.
pub const MAX_BYTES: usize = 50 << 20;

/// Databases an origin may keep.
pub const MAX_DATABASES: usize = 256;

/// How deep the arrays of a key may nest.
const MAX_DEPTH: usize = 64;

/// A key as bytes: compares as the key does.
pub type KeyBytes = Rc<[u8]>;

/// A key of IndexedDB.
#[derive(Debug, Clone, PartialEq)]
pub enum Key {
    /// A number, never NaN.
    Number(f64),
    /// A `Date`, in ms.
    Date(f64),
    /// A string, in UTF-16 code units: that is how keys compare.
    Text(Vec<u16>),
    /// An `ArrayBuffer` or a view.
    Binary(Vec<u8>),
    /// An array of keys.
    Array(Vec<Key>),
}

const NUMBER: u8 = 0x10;
const DATE: u8 = 0x20;
const TEXT: u8 = 0x30;
const BINARY: u8 = 0x40;
const ARRAY: u8 = 0x50;

fn put_number(out: &mut Vec<u8>, n: f64) {
    // −0 equals 0; negative numbers sort before, the larger ones first.
    let bits = (n + 0.0).to_bits();
    let bits = if bits >> 63 == 1 {
        !bits
    } else {
        bits | 1 << 63
    };
    out.extend(bits.to_be_bytes());
}

/// A unit in 1 to 3 bytes that sort as the units do; 0 ends a run.
fn put_unit(out: &mut Vec<u8>, unit: u16) {
    let n = u32::from(unit) + 1;
    let [_, a, b, c] = n.to_be_bytes();
    if n < 0x80 {
        out.push(c);
    } else if n < 0x4000 {
        out.extend([0x80 | b, c]);
    } else {
        out.extend([0xC0 | a, b, c]);
    }
}

fn number(bytes: &mut &[u8]) -> Option<f64> {
    let (head, rest) = bytes.split_first_chunk::<8>()?;
    *bytes = rest;
    let bits = u64::from_be_bytes(*head);
    Some(f64::from_bits(if bits >> 63 == 1 {
        bits & !(1 << 63)
    } else {
        !bits
    }))
}

fn units(bytes: &mut &[u8]) -> Option<Vec<u16>> {
    let mut out = Vec::new();
    loop {
        let (n, rest) = match **bytes {
            [0, ref rest @ ..] => {
                *bytes = rest;
                return Some(out);
            }
            [a, ref rest @ ..] if a < 0x80 => (u32::from(a), rest),
            [a, b, ref rest @ ..] if a < 0xC0 => (u32::from_be_bytes([0, 0, a & 0x3F, b]), rest),
            [a, b, c, ref rest @ ..] => (u32::from_be_bytes([0, a & 0x3F, b, c]), rest),
            _ => return None,
        };
        out.push(u16::try_from(n.checked_sub(1)?).ok()?);
        *bytes = rest;
    }
}

impl Key {
    /// The key as bytes; `None` for NaN and for arrays that nest too deep.
    pub fn encode(&self) -> Option<KeyBytes> {
        let mut out = Vec::new();
        self.put(&mut out, 0)?;
        Some(out.into())
    }

    fn put(&self, out: &mut Vec<u8>, depth: usize) -> Option<()> {
        match self {
            Self::Number(n) | Self::Date(n) => {
                if n.is_nan() {
                    return None;
                }
                out.push(if matches!(self, Self::Date(_)) {
                    DATE
                } else {
                    NUMBER
                });
                put_number(out, *n);
            }
            Self::Text(t) => {
                out.push(TEXT);
                t.iter().for_each(|&u| put_unit(out, u));
                out.push(0);
            }
            Self::Binary(b) => {
                out.push(BINARY);
                b.iter().for_each(|&u| put_unit(out, u16::from(u)));
                out.push(0);
            }
            Self::Array(all) => {
                if depth >= MAX_DEPTH {
                    return None;
                }
                out.push(ARRAY);
                for k in all {
                    k.put(out, depth + 1)?;
                }
                out.push(0);
            }
        }
        Some(())
    }

    /// The key that `bytes` are.
    pub fn decode(mut bytes: &[u8]) -> Option<Self> {
        let k = Self::take(&mut bytes, 0)?;
        bytes.is_empty().then_some(k)
    }

    fn take(bytes: &mut &[u8], depth: usize) -> Option<Self> {
        let (&tag, rest) = bytes.split_first()?;
        *bytes = rest;
        Some(match tag {
            NUMBER => Self::Number(number(bytes)?),
            DATE => Self::Date(number(bytes)?),
            TEXT => Self::Text(units(bytes)?),
            BINARY => {
                let all = units(bytes)?;
                let all: Result<_, _> = all.into_iter().map(u8::try_from).collect();
                Self::Binary(all.ok()?)
            }
            ARRAY if depth < MAX_DEPTH => {
                let mut all = Vec::new();
                loop {
                    if let [0, rest @ ..] = *bytes {
                        *bytes = rest;
                        break Self::Array(all);
                    }
                    all.push(Self::take(bytes, depth + 1)?);
                }
            }
            _ => return None,
        })
    }
}

/// A name of a database, store or index: UTF-16 code units, as scripts compare them.
pub type Name = Vec<u16>;

/// Where the keys of a store or an index are in its values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyPath {
    /// One path; empty is the value itself.
    One(Name),
    /// The key is an array of what these paths have.
    Many(Vec<Name>),
}

/// The keys from one bound to another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Range {
    /// The lower bound.
    pub lower: Bound<KeyBytes>,
    /// The upper bound.
    pub upper: Bound<KeyBytes>,
}

impl Range {
    /// Every key.
    pub const ALL: Self = Self {
        lower: Bound::Unbounded,
        upper: Bound::Unbounded,
    };

    /// Whether no key can be in it ([`BTreeMap::range`] panics on such bounds).
    fn is_empty(&self) -> bool {
        use Bound::{Excluded, Included};
        match (&self.lower, &self.upper) {
            (Included(a), Included(b)) => a > b,
            (Included(a) | Excluded(a), Included(b) | Excluded(b)) => a >= b,
            _ => false,
        }
    }

    fn bounds(&self) -> (Bound<&KeyBytes>, Bound<&KeyBytes>) {
        (self.lower.as_ref(), self.upper.as_ref())
    }

    fn has(&self, key: &KeyBytes) -> bool {
        use std::ops::RangeBounds;
        self.bounds().contains(key)
    }

    /// What is left of it past `key`.
    fn beyond(&self, key: &KeyBytes, back: bool) -> Self {
        let key = Bound::Excluded(key.clone());
        if back {
            Self {
                lower: self.lower.clone(),
                upper: key,
            }
        } else {
            Self {
                lower: key,
                upper: self.upper.clone(),
            }
        }
    }
}

/// An index of a store.
#[derive(Debug, Clone)]
pub struct Index {
    /// Its name.
    pub name: Name,
    /// Where its keys are.
    pub path: KeyPath,
    /// Whether two records may not have one key.
    pub unique: bool,
    /// Whether an array has a key for each of its members.
    pub multi: bool,
    entries: BTreeSet<(KeyBytes, KeyBytes)>,
}

/// A record of a store.
#[derive(Debug, Clone)]
struct Record {
    value: KeyBytes,
    /// Its entries: index and key. Those of an index that is gone mean nothing (numbers are
    /// not used twice).
    keys: Vec<(u32, KeyBytes)>,
}

/// An object store.
#[derive(Debug, Clone)]
pub struct Store {
    /// Its name.
    pub name: Name,
    /// Where its keys are; `None`: they are given.
    pub path: Option<KeyPath>,
    /// Whether it makes keys.
    pub auto: bool,
    /// The next key it makes.
    pub next: u64,
    records: BTreeMap<KeyBytes, Record>,
    /// Its indexes, by number.
    pub indexes: BTreeMap<u32, Index>,
}

/// A database.
#[derive(Debug, Clone, Default)]
pub struct Database {
    /// Its version; 0 before its first upgrade.
    pub version: u64,
    /// Its stores, by number.
    pub stores: BTreeMap<u32, Store>,
    last: u32,
}

/// What takes one change back.
#[derive(Debug, Clone)]
enum Undo {
    /// What the record of a key was.
    Record(u32, KeyBytes, Option<Record>),
    Next(u32, u64),
    Version(u64),
    StoreMade(u32),
    StoreGone(u32, Box<Store>),
    StoreName(u32, Name),
    IndexMade(u32, u32),
    IndexGone(u32, u32, Box<Index>),
    IndexName(u32, u32, Name),
}

/// The changes of a transaction, to take back if it aborts.
#[derive(Debug, Clone, Default)]
pub struct Changes(Vec<Undo>);

impl Changes {
    /// Whether nothing changed.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Why a change was refused; nothing of it stays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// A key that must be the only one is there (`ConstraintError`).
    Constraint,
    /// The origin's bytes are used up (`QuotaExceededError`).
    Quota,
    /// The database, store or index is gone.
    Gone,
}

/// A record, where a cursor or a request finds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// The key in the index, or in the store.
    pub key: KeyBytes,
    /// The key in the store.
    pub primary: KeyBytes,
    /// The value.
    pub value: KeyBytes,
}

/// The order of a cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Direction {
    /// From the last key to the first.
    pub back: bool,
    /// Only the first record of each key of an index.
    pub unique: bool,
}

/// The databases of one storage key.
#[derive(Debug, Clone, Default)]
pub struct Databases {
    all: BTreeMap<Name, Database>,
    bytes: usize,
}

fn weight(entry: &(KeyBytes, KeyBytes)) -> usize {
    entry.0.len() + entry.1.len()
}

impl Store {
    /// Puts a record and its entries in; how many bytes came.
    fn link(&mut self, key: KeyBytes, record: Record) -> usize {
        let mut size = key.len() + record.value.len();
        for (n, k) in &record.keys {
            if let Some(i) = self.indexes.get_mut(n)
                && i.entries.insert((k.clone(), key.clone()))
            {
                size += k.len() + key.len();
            }
        }
        self.records.insert(key, record);
        size
    }

    /// Takes a record and its entries out; how many bytes went.
    fn unlink(&mut self, key: &KeyBytes) -> Option<(Record, usize)> {
        let record = self.records.remove(key)?;
        let mut size = key.len() + record.value.len();
        for (n, k) in &record.keys {
            if let Some(i) = self.indexes.get_mut(n)
                && i.entries.remove(&(k.clone(), key.clone()))
            {
                size += k.len() + key.len();
            }
        }
        Some((record, size))
    }

    /// How many records it has.
    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// Whether it has no record.
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// Its records, by key: for a saved state.
    pub fn records(&self) -> impl Iterator<Item = (&KeyBytes, &KeyBytes)> {
        self.records.iter().map(|(k, r)| (k, &r.value))
    }

    /// How many records of the store, or entries of an index, are in a range.
    pub fn count(&self, index: Option<u32>, range: &Range) -> usize {
        if range.is_empty() {
            return 0;
        }
        match index.map(|i| self.indexes.get(&i)) {
            None if *range == Range::ALL => self.records.len(),
            None => self.records.range::<KeyBytes, _>(range.bounds()).count(),
            Some(Some(i)) => i.within(range).count(),
            Some(None) => 0,
        }
    }

    /// The next record in a range: after `at` (the key and primary key of the last one).
    pub fn next(
        &self,
        index: Option<u32>,
        range: &Range,
        direction: Direction,
        at: Option<(&KeyBytes, &KeyBytes)>,
    ) -> Option<Found> {
        let Some(index) = index else {
            let range = match at {
                Some((_, key)) => range.beyond(key, direction.back),
                None => range.clone(),
            };
            if range.is_empty() {
                return None;
            }
            let mut all = self.records.range::<KeyBytes, _>(range.bounds());
            let (key, r) = if direction.back {
                all.next_back()
            } else {
                all.next()
            }?;
            return Some(Found {
                key: key.clone(),
                primary: key.clone(),
                value: r.value.clone(),
            });
        };
        let i = self.indexes.get(&index)?;
        let (key, primary) = i.next(range, direction, at)?;
        Some(Found {
            value: self.records.get(primary)?.value.clone(),
            key: key.clone(),
            primary: primary.clone(),
        })
    }
}

impl Index {
    /// An index without entries.
    pub fn new(name: Name, path: KeyPath, unique: bool, multi: bool) -> Self {
        Self {
            name,
            path,
            unique,
            multi,
            entries: BTreeSet::new(),
        }
    }

    /// The entries whose key is in a range.
    fn within(&self, range: &Range) -> impl DoubleEndedIterator<Item = &(KeyBytes, KeyBytes)> {
        // An entry is after (k, "") for each primary key; the end of a key is the start of
        // the bytes that follow it.
        let first = KeyBytes::default;
        let lower = match &range.lower {
            Bound::Included(k) => Bound::Included((k.clone(), first())),
            Bound::Excluded(k) => Bound::Included((after(k), first())),
            Bound::Unbounded => Bound::Unbounded,
        };
        let upper = match &range.upper {
            Bound::Included(k) => Bound::Excluded((after(k), first())),
            Bound::Excluded(k) => Bound::Excluded((k.clone(), first())),
            Bound::Unbounded => Bound::Unbounded,
        };
        self.entries.range((lower, upper))
    }

    fn next(
        &self,
        range: &Range,
        direction: Direction,
        at: Option<(&KeyBytes, &KeyBytes)>,
    ) -> Option<&(KeyBytes, KeyBytes)> {
        if range.is_empty() {
            return None;
        }
        let Direction { back, unique } = direction;
        let Some((key, primary)) = at else {
            let found = if back {
                self.within(range).next_back()
            } else {
                self.within(range).next()
            }?;
            return if back && unique {
                self.first(&found.0)
            } else {
                Some(found)
            };
        };
        if unique {
            let rest = range.beyond(key, back);
            return self.next(&rest, direction, None);
        }
        let here = (key.clone(), primary.clone());
        let found = if back {
            self.entries.range(..here).next_back()
        } else {
            self.entries
                .range((Bound::Excluded(here), Bound::Unbounded))
                .next()
        }?;
        range.has(&found.0).then_some(found)
    }

    /// The first entry of a key.
    fn first(&self, key: &KeyBytes) -> Option<&(KeyBytes, KeyBytes)> {
        let mut from = self.entries.range((key.clone(), KeyBytes::default())..);
        from.next().filter(|e| e.0 == *key)
    }
}

/// The least bytes after `key` and before every other key after it.
fn after(key: &KeyBytes) -> KeyBytes {
    let mut k = key.to_vec();
    k.push(0);
    k.into()
}

fn store_weight(s: &Store) -> usize {
    let records: usize = s.records.iter().map(|(k, r)| k.len() + r.value.len()).sum();
    records + s.indexes.values().map(index_weight).sum::<usize>() + 2 * s.name.len()
}

fn index_weight(i: &Index) -> usize {
    i.entries.iter().map(weight).sum::<usize>() + 2 * i.name.len()
}

impl Databases {
    /// Bytes in use.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// The databases, by name.
    pub fn iter(&self) -> impl Iterator<Item = (&Name, &Database)> {
        self.all.iter()
    }

    /// The database of a name.
    pub fn get(&self, db: &Name) -> Option<&Database> {
        self.all.get(db)
    }

    /// Makes the database if it is missing; `false`: there are too many.
    pub fn make(&mut self, db: &Name) -> bool {
        if !self.all.contains_key(db) {
            if self.all.len() >= MAX_DATABASES {
                return false;
            }
            self.all.insert(db.clone(), Database::default());
        }
        true
    }

    /// Deletes a database; its version, if it was there.
    pub fn remove(&mut self, db: &Name) -> Option<u64> {
        let gone = self.all.remove(db)?;
        self.bytes -= gone.stores.values().map(store_weight).sum::<usize>();
        Some(gone.version)
    }

    fn store(&mut self, db: &Name, store: u32) -> Result<&mut Store, Refused> {
        let db = self.all.get_mut(db).ok_or(Refused::Gone)?;
        db.stores.get_mut(&store).ok_or(Refused::Gone)
    }

    fn grow(&mut self, by: usize) -> Result<(), Refused> {
        if self.bytes + by > MAX_BYTES {
            return Err(Refused::Quota);
        }
        self.bytes += by;
        Ok(())
    }

    /// Sets the version.
    pub fn set_version(&mut self, db: &Name, version: u64, done: &mut Changes) {
        if let Some(d) = self.all.get_mut(db) {
            done.0
                .push(Undo::Version(std::mem::replace(&mut d.version, version)));
        }
    }

    /// Makes a store and gives its number.
    pub fn make_store(
        &mut self,
        db: &Name,
        name: Name,
        path: Option<KeyPath>,
        auto: bool,
        done: &mut Changes,
    ) -> Result<u32, Refused> {
        self.grow(2 * name.len())?;
        let d = self.all.get_mut(db).ok_or(Refused::Gone)?;
        d.last += 1;
        let store = Store {
            name,
            path,
            auto,
            next: 1,
            records: BTreeMap::new(),
            indexes: BTreeMap::new(),
        };
        d.stores.insert(d.last, store);
        done.0.push(Undo::StoreMade(d.last));
        Ok(d.last)
    }

    /// Deletes a store.
    pub fn remove_store(&mut self, db: &Name, store: u32, done: &mut Changes) {
        let gone = self.all.get_mut(db).and_then(|d| d.stores.remove(&store));
        if let Some(gone) = gone {
            self.bytes -= store_weight(&gone);
            done.0.push(Undo::StoreGone(store, Box::new(gone)));
        }
    }

    /// Renames a store.
    pub fn name_store(
        &mut self,
        db: &Name,
        store: u32,
        name: Name,
        done: &mut Changes,
    ) -> Result<(), Refused> {
        self.grow(2 * name.len())?;
        let old = std::mem::replace(&mut self.store(db, store)?.name, name);
        self.bytes -= 2 * old.len();
        done.0.push(Undo::StoreName(store, old));
        Ok(())
    }

    /// Makes an index, without entries ([`Databases::enter`] adds them), and gives its number.
    pub fn make_index(
        &mut self,
        db: &Name,
        store: u32,
        index: Index,
        done: &mut Changes,
    ) -> Result<u32, Refused> {
        self.grow(2 * index.name.len())?;
        let d = self.all.get_mut(db).ok_or(Refused::Gone)?;
        d.last += 1;
        let s = d.stores.get_mut(&store).ok_or(Refused::Gone)?;
        s.indexes.insert(d.last, index);
        done.0.push(Undo::IndexMade(store, d.last));
        Ok(d.last)
    }

    /// Deletes an index.
    pub fn remove_index(&mut self, db: &Name, store: u32, index: u32, done: &mut Changes) {
        let gone = self
            .store(db, store)
            .ok()
            .and_then(|s| s.indexes.remove(&index));
        if let Some(gone) = gone {
            self.bytes -= index_weight(&gone);
            done.0.push(Undo::IndexGone(store, index, Box::new(gone)));
        }
    }

    /// Renames an index.
    pub fn name_index(
        &mut self,
        db: &Name,
        (store, index): (u32, u32),
        name: Name,
        done: &mut Changes,
    ) -> Result<(), Refused> {
        self.grow(2 * name.len())?;
        let i = self.store(db, store)?.indexes.get_mut(&index);
        let old = std::mem::replace(&mut i.ok_or(Refused::Gone)?.name, name);
        self.bytes -= 2 * old.len();
        done.0.push(Undo::IndexName(store, index, old));
        Ok(())
    }

    /// Sets the next key a store makes.
    pub fn set_next(&mut self, db: &Name, store: u32, next: u64, done: &mut Changes) {
        if let Ok(s) = self.store(db, store) {
            done.0
                .push(Undo::Next(store, std::mem::replace(&mut s.next, next)));
        }
    }

    /// Stores a record with its key for each index. `add`: only if the key is free. A refusal
    /// changes nothing.
    pub fn put(
        &mut self,
        db: &Name,
        store: u32,
        (key, value): (KeyBytes, KeyBytes),
        keys: Vec<(u32, KeyBytes)>,
        add: bool,
        done: &mut Changes,
    ) -> Result<(), Refused> {
        let used = self.bytes;
        let s = self.store(db, store)?;
        if add && s.records.contains_key(&key) {
            return Err(Refused::Constraint);
        }
        for (n, k) in &keys {
            let i = s.indexes.get(n).ok_or(Refused::Gone)?;
            if i.unique {
                let mut same = i.entries.range((k.clone(), KeyBytes::default())..);
                let mut same = same.by_ref().take_while(|e| e.0 == *k);
                if same.any(|e| e.1 != key) {
                    return Err(Refused::Constraint);
                }
            }
        }
        let (old, freed) = s.unlink(&key).unzip();
        let grown = s.link(key.clone(), Record { value, keys });
        let bytes = used - freed.unwrap_or(0) + grown;
        if bytes > MAX_BYTES {
            s.unlink(&key);
            if let Some(old) = old {
                s.link(key, old);
            }
            return Err(Refused::Quota);
        }
        self.bytes = bytes;
        done.0.push(Undo::Record(store, key, old));
        Ok(())
    }

    /// Adds the keys of a record that is there to a new index.
    pub fn enter(
        &mut self,
        db: &Name,
        (store, index): (u32, u32),
        primary: &KeyBytes,
        keys: Vec<KeyBytes>,
    ) -> Result<(), Refused> {
        let mut grown = 0;
        let used = self.bytes;
        let s = self.store(db, store)?;
        let i = s.indexes.get_mut(&index).ok_or(Refused::Gone)?;
        let r = s.records.get_mut(primary).ok_or(Refused::Gone)?;
        let mut result = Ok(());
        for k in keys {
            let size = k.len() + primary.len();
            if i.unique && i.first(&k).is_some_and(|e| e.1 != *primary) {
                result = Err(Refused::Constraint);
            } else if used + grown + size > MAX_BYTES {
                result = Err(Refused::Quota);
            }
            if result.is_err() {
                break;
            }
            if i.entries.insert((k.clone(), primary.clone())) {
                grown += size;
                r.keys.push((index, k));
            }
        }
        self.bytes = used + grown;
        result
    }

    /// Deletes the records of a store in a range.
    pub fn delete(
        &mut self,
        db: &Name,
        store: u32,
        range: &Range,
        done: &mut Changes,
    ) -> Result<(), Refused> {
        let s = self.store(db, store)?;
        if range.is_empty() {
            return Ok(());
        }
        let keys: Vec<_> = s
            .records
            .range::<KeyBytes, _>(range.bounds())
            .map(|(k, _)| k.clone())
            .collect();
        let mut freed = 0;
        for key in keys {
            if let Some((old, size)) = s.unlink(&key) {
                freed += size;
                done.0.push(Undo::Record(store, key, Some(old)));
            }
        }
        self.bytes -= freed;
        Ok(())
    }

    /// Takes the changes of a transaction back, the last first.
    pub fn undo(&mut self, db: &Name, done: Changes) {
        let Some(d) = self.all.get_mut(db) else {
            return;
        };
        for u in done.0.into_iter().rev() {
            let (came, went) = d.take_back(u);
            self.bytes = self.bytes + came - went;
        }
    }
}

impl Database {
    /// Takes one change back; the bytes that came and went.
    fn take_back(&mut self, u: Undo) -> (usize, usize) {
        match u {
            Undo::Record(store, key, old) => {
                let Some(s) = self.stores.get_mut(&store) else {
                    return (0, 0);
                };
                let went = s.unlink(&key).map_or(0, |(_, size)| size);
                (old.map_or(0, |old| s.link(key, old)), went)
            }
            Undo::Next(store, next) => {
                if let Some(s) = self.stores.get_mut(&store) {
                    s.next = next;
                }
                (0, 0)
            }
            Undo::Version(v) => {
                self.version = v;
                (0, 0)
            }
            Undo::StoreMade(n) => (0, self.stores.remove(&n).map_or(0, |s| store_weight(&s))),
            Undo::StoreGone(n, s) => {
                let size = store_weight(&s);
                self.stores.insert(n, *s);
                (size, 0)
            }
            Undo::StoreName(n, name) => self.stores.get_mut(&n).map_or((0, 0), |s| {
                let old = std::mem::replace(&mut s.name, name);
                (2 * s.name.len(), 2 * old.len())
            }),
            Undo::IndexMade(store, n) => {
                let gone = self
                    .stores
                    .get_mut(&store)
                    .and_then(|s| s.indexes.remove(&n));
                (0, gone.map_or(0, |i| index_weight(&i)))
            }
            Undo::IndexGone(store, n, i) => {
                let size = index_weight(&i);
                self.stores.get_mut(&store).map_or((0, 0), |s| {
                    s.indexes.insert(n, *i);
                    (size, 0)
                })
            }
            Undo::IndexName(store, n, name) => {
                let i = self
                    .stores
                    .get_mut(&store)
                    .and_then(|s| s.indexes.get_mut(&n));
                i.map_or((0, 0), |i| {
                    let old = std::mem::replace(&mut i.name, name);
                    (2 * i.name.len(), 2 * old.len())
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> Key {
        Key::Text(s.encode_utf16().collect())
    }

    fn n(x: f64) -> KeyBytes {
        Key::Number(x).encode().unwrap()
    }

    fn name(s: &str) -> Name {
        s.encode_utf16().collect()
    }

    fn value(size: usize) -> KeyBytes {
        vec![7; size].into()
    }

    /// Every pair of a list in the standard's order compares so as bytes, and comes back.
    #[test]
    fn keys_sort_as_bytes() {
        let all = [
            Key::Number(f64::NEG_INFINITY),
            Key::Number(-1.5),
            Key::Number(-1.0),
            Key::Number(-f64::MIN_POSITIVE),
            Key::Number(0.0),
            Key::Number(1.0),
            Key::Number(256.0),
            Key::Number(f64::INFINITY),
            Key::Date(-1.0),
            Key::Date(5.0),
            text(""),
            text("\0"),
            text("a"),
            text("a\0"),
            text("aa"),
            text("b"),
            text("~"),
            text("\u{7f}"),
            text("ä"),
            text("\u{3fff}"),
            text("\u{4000}"),
            Key::Text(vec![0xD800]),
            Key::Text(vec![0xD83D, 0xDE00]),
            text("\u{ffff}"),
            Key::Binary(vec![]),
            Key::Binary(vec![0]),
            Key::Binary(vec![0, 255]),
            Key::Binary(vec![127]),
            Key::Binary(vec![255]),
            Key::Array(vec![]),
            Key::Array(vec![Key::Array(vec![])]),
        ];
        let array = Key::Array(vec![Key::Number(1.0), text("x")]);
        assert!(Key::Array(vec![Key::Number(1.0)]).encode() < array.encode());
        assert!(array.encode() < Key::Array(vec![Key::Number(2.0)]).encode());
        for (i, a) in all.iter().enumerate() {
            let bytes = a.encode().unwrap();
            assert_eq!(Key::decode(&bytes).as_ref(), Some(a));
            for b in &all[i + 1..] {
                assert!(bytes < b.encode().unwrap(), "{a:?} {b:?}");
            }
        }
        assert_eq!(Key::Number(-0.0).encode(), Key::Number(0.0).encode());
        assert_eq!(Key::Number(f64::NAN).encode(), None);
        for bad in [
            &[][..],
            &[0x10, 1],
            &[0x30, 5],
            &[0x50],
            &[0x99],
            &[0x40, 0x81, 0x01, 0],
        ] {
            assert_eq!(Key::decode(bad), None, "{bad:?}");
        }
        assert_eq!(Key::decode(&[ARRAY; 5000]), None);
    }

    fn shop() -> (Databases, Name, u32, u32) {
        let (mut all, db, mut c) = (Databases::default(), name("shop"), Changes::default());
        assert!(all.make(&db));
        let s = all
            .make_store(&db, name("items"), None, true, &mut c)
            .unwrap();
        let i = Index::new(name("price"), KeyPath::One(name("price")), false, false);
        let i = all.make_index(&db, s, i, &mut c).unwrap();
        for (k, price) in [(1.0, 5.0), (2.0, 5.0), (3.0, 9.0), (4.0, 7.0)] {
            all.put(&db, s, (n(k), value(10)), vec![(i, n(price))], true, &mut c)
                .unwrap();
        }
        (all, db, s, i)
    }

    fn walk(s: &Store, index: Option<u32>, range: &Range, d: Direction) -> Vec<(f64, f64)> {
        let mut out = Vec::new();
        let mut at: Option<Found> = None;
        while let Some(f) = s.next(index, range, d, at.as_ref().map(|f| (&f.key, &f.primary))) {
            let num = |k: &KeyBytes| match Key::decode(k) {
                Some(Key::Number(n)) => n,
                other => panic!("{other:?}"),
            };
            out.push((num(&f.key), num(&f.primary)));
            at = Some(f);
        }
        out
    }

    #[test]
    fn cursors_go_both_ways() {
        let (all, db, s, i) = shop();
        let s = &all.get(&db).unwrap().stores[&s];
        let to = |back, unique| Direction { back, unique };
        let go = |r: &Range, d| walk(s, Some(i), r, d);
        assert_eq!(
            go(&Range::ALL, to(false, false)),
            [(5., 1.), (5., 2.), (7., 4.), (9., 3.)]
        );
        assert_eq!(
            go(&Range::ALL, to(true, false)),
            [(9., 3.), (7., 4.), (5., 2.), (5., 1.)]
        );
        assert_eq!(
            go(&Range::ALL, to(false, true)),
            [(5., 1.), (7., 4.), (9., 3.)]
        );
        assert_eq!(
            go(&Range::ALL, to(true, true)),
            [(9., 3.), (7., 4.), (5., 1.)]
        );
        let r = Range {
            lower: Bound::Excluded(n(5.)),
            upper: Bound::Included(n(9.)),
        };
        assert_eq!(go(&r, to(false, false)), [(7., 4.), (9., 3.)]);
        assert_eq!(s.count(Some(i), &r), 2);
        assert_eq!(walk(s, None, &r, to(true, false)), []);
        let none = Range {
            lower: Bound::Excluded(n(5.)),
            upper: Bound::Excluded(n(5.)),
        };
        assert_eq!((s.count(None, &none), s.count(Some(i), &none)), (0, 0));
        assert_eq!(go(&none, to(true, true)), []);
    }

    /// SR-006: an abort takes back records, entries, numbers, names and the bytes.
    #[test]
    fn an_abort_leaves_nothing_behind() {
        let (mut all, db, s, i) = shop();
        let before = format!("{:?}", all.get(&db).unwrap().stores);
        let bytes = all.bytes();
        let mut c = Changes::default();
        all.put(
            &db,
            s,
            (n(1.0), value(500)),
            vec![(i, n(1.0))],
            false,
            &mut c,
        )
        .unwrap();
        all.set_next(&db, s, 9, &mut c);
        all.set_version(&db, 4, &mut c);
        all.name_store(&db, s, name("other name"), &mut c).unwrap();
        all.name_index(&db, (s, i), name("cost"), &mut c).unwrap();
        let two = Index::new(name("two"), KeyPath::One(name("x")), true, false);
        let two = all.make_index(&db, s, two, &mut c).unwrap();
        all.enter(&db, (s, two), &n(3.0), vec![n(1.0)]).unwrap();
        assert_eq!(
            all.enter(&db, (s, two), &n(4.0), vec![n(1.0)]),
            Err(Refused::Constraint)
        );
        all.remove_index(&db, s, i, &mut c);
        let range = Range {
            lower: Bound::Included(n(2.0)),
            upper: Bound::Unbounded,
        };
        all.delete(&db, s, &range, &mut c).unwrap();
        all.remove_store(&db, s, &mut c);
        assert_eq!(all.bytes(), 0);
        all.undo(&db, c);
        let after = format!("{:?}", all.get(&db).unwrap().stores);
        // A record keeps the number of an index that never came to be; it means nothing.
        let stale = format!("({two}, {:?})", n(1.0));
        assert_eq!(after.replace(&format!(", {stale}"), ""), before);
        assert_eq!((all.bytes(), all.get(&db).unwrap().version), (bytes, 0));
        assert_eq!(all.remove(&db), Some(0));
        assert_eq!(all.bytes(), 0);
    }

    /// SR-002: a record that does not fit changes nothing; nor does one that is not unique.
    #[test]
    fn a_refusal_changes_nothing() {
        let (mut all, db, s, i) = shop();
        let (before, bytes) = (format!("{all:?}"), all.bytes());
        let mut c = Changes::default();
        let big = (n(1.0), value(MAX_BYTES));
        assert_eq!(
            all.put(&db, s, big, vec![(i, n(2.0))], false, &mut c),
            Err(Refused::Quota)
        );
        let again = (n(1.0), value(1));
        assert_eq!(
            all.put(&db, s, again, vec![], true, &mut c),
            Err(Refused::Constraint)
        );
        assert!(c.is_empty());
        assert_eq!((format!("{all:?}"), all.bytes()), (before, bytes));
        for k in 0..MAX_DATABASES {
            all.make(&name(&k.to_string()));
        }
        assert!(!all.make(&name("one more")) && all.make(&db));
    }
}
