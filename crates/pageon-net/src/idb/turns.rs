//! Whose turn it is at the databases of a site: connections, requests to open and delete, and
//! transactions, of every document that shares them. What a document must be told is a
//! [`Notice`]; the engine that has the document delivers it as a task.

use std::collections::VecDeque;

use super::{Changes, Databases, Name};

/// Most connections, requests and transactions a site may have at once, each.
const MAX_WAITING: usize = 4096;

/// A document or worker: its window (tabs of a session), its engine, its realm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Owner {
    /// The window.
    pub window: Option<u32>,
    /// The engine.
    pub engine: u64,
    /// The realm in it.
    pub realm: usize,
}

/// What a document is told about something it asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    /// Request `id` is open as connection `.0` with version `.1`.
    Opened(u64, u64),
    /// Request `id` may upgrade: connection, transaction, old and new version.
    Upgrade(u64, u64, u64, u64),
    /// Request `id` failed: the version is lower than the database's.
    Older,
    /// Request `id` failed: too many databases.
    Full,
    /// Request `id` waits for connections that did not close: old version, new one (0: none).
    Blocked(u64, u64),
    /// Request `id` deleted the database, which had this version (0: there was none).
    Deleted(u64),
    /// Connection `id` is in the way of another version: old, new (0: deleted).
    Changing(u64, u64),
    /// Transaction `id` may start.
    Start,
    /// Transaction `id` was undone: another tab needed its turn.
    Undone,
    /// Another tab waits for this one: it gets the time to end what it began.
    Hurry,
}

/// Something to tell a document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Notice {
    /// Whom.
    pub to: Owner,
    /// What it is about: a request, a connection or a transaction.
    pub id: u64,
    /// What.
    pub what: What,
}

#[derive(Debug, Clone)]
struct Connection {
    id: u64,
    owner: Owner,
    db: Name,
    /// `close()` ran; it is gone when its transactions are.
    closing: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    New,
    /// Connections were asked to close; so many have not heard it yet.
    Asked,
    /// It was told that it waits.
    Blocked,
    /// Its upgrade runs.
    Upgrading,
}

#[derive(Debug, Clone)]
struct Request {
    id: u64,
    owner: Owner,
    db: Name,
    /// The version to open (`None`: what there is), or to delete the database.
    open: Option<Option<u64>>,
    step: Step,
    /// Connections that are yet to hear of it.
    unheard: Vec<u64>,
}

#[derive(Debug, Clone)]
struct Transaction {
    id: u64,
    owner: Owner,
    connection: u64,
    db: Name,
    /// The stores it is for.
    stores: Vec<u32>,
    write: bool,
    /// The version before, if it is an upgrade.
    upgrade: Option<u64>,
    started: bool,
    changes: Changes,
}

/// The databases of a site and those who use them.
#[derive(Debug, Clone, Default)]
pub struct Site {
    data: Databases,
    connections: Vec<Connection>,
    requests: VecDeque<Request>,
    transactions: Vec<Transaction>,
    last: u64,
    notices: Vec<Notice>,
    /// How often its data changed.
    pub(crate) changed: u64,
}

impl Site {
    /// The databases.
    pub fn data(&self) -> &Databases {
        &self.data
    }

    /// The databases as they are without the changes of unfinished transactions.
    pub fn committed(&self) -> Databases {
        let mut data = self.data.clone();
        for t in self.transactions.iter().rev() {
            data.undo(&t.db, t.changes.clone());
        }
        data
    }

    /// Puts whole databases in, for a session that starts with them.
    pub fn restore<T>(&mut self, f: impl FnOnce(&mut Databases) -> T) -> T {
        self.changed += 1;
        f(&mut self.data)
    }

    /// What is to be told, once.
    pub fn take_notices(&mut self) -> Vec<Notice> {
        std::mem::take(&mut self.notices)
    }

    fn id(&mut self) -> u64 {
        self.last += 1;
        self.last
    }

    fn tell(&mut self, to: Owner, id: u64, what: What) {
        self.notices.push(Notice { to, id, what });
    }

    /// Asks to open a database, or with `open: None` to delete it. `None`: too many wait.
    pub fn request(&mut self, owner: Owner, db: Name, open: Option<Option<u64>>) -> Option<u64> {
        if self.requests.len() >= MAX_WAITING || self.connections.len() >= MAX_WAITING {
            return None;
        }
        let id = self.id();
        self.requests.push_back(Request {
            id,
            owner,
            db: db.clone(),
            open,
            step: Step::New,
            unheard: Vec::new(),
        });
        self.advance(&db);
        Some(id)
    }

    /// Goes on with the first request for a database.
    fn advance(&mut self, db: &Name) {
        while let Some(at) = self.requests.iter().position(|r| r.db == *db) {
            if !self.step(at) {
                break;
            }
            self.requests.remove(at);
        }
    }

    /// One step of a request; `true` when it is done.
    fn step(&mut self, at: usize) -> bool {
        let r = self.requests[at].clone();
        if r.step == Step::Upgrading {
            return false;
        }
        let there = self.data.get(&r.db).map(|d| d.version);
        let old = there.unwrap_or(0);
        let new = match r.open {
            Some(version) => {
                let new = version.unwrap_or(old.max(1));
                if new < old {
                    self.tell(r.owner, r.id, What::Older);
                    return true;
                }
                if new == old {
                    let connection = self.connect(r.owner, &r.db);
                    self.tell(r.owner, r.id, What::Opened(connection, old));
                    return true;
                }
                new
            }
            None if there.is_none() => {
                self.tell(r.owner, r.id, What::Deleted(0));
                return true;
            }
            None => 0,
        };
        let open = self.connections.iter().filter(|c| c.db == r.db);
        let open: Vec<(u64, Owner, bool)> = open.map(|c| (c.id, c.owner, c.closing)).collect();
        if !open.is_empty() {
            if r.step == Step::New {
                let ask = open.iter().filter(|c| !c.2);
                let ask: Vec<(u64, Owner)> = ask.map(|c| (c.0, c.1)).collect();
                self.requests[at].step = Step::Asked;
                self.requests[at].unheard = ask.iter().map(|c| c.0).collect();
                for (id, owner) in ask {
                    self.tell(owner, id, What::Changing(old, new));
                }
            }
            let r = &mut self.requests[at];
            if r.step == Step::Asked && r.unheard.is_empty() && open.iter().any(|c| !c.2) {
                r.step = Step::Blocked;
                let (owner, id) = (r.owner, r.id);
                self.tell(owner, id, What::Blocked(old, new));
            }
            return false;
        }
        if r.open.is_none() {
            self.data.remove(&r.db);
            self.changed += 1;
            self.tell(r.owner, r.id, What::Deleted(old));
            return true;
        }
        if !self.data.make(&r.db) {
            self.tell(r.owner, r.id, What::Full);
            return true;
        }
        let connection = self.connect(r.owner, &r.db);
        let mut changes = Changes::default();
        self.data.set_version(&r.db, new, &mut changes);
        let id = self.id();
        self.transactions.push(Transaction {
            id,
            owner: r.owner,
            connection,
            db: r.db,
            stores: Vec::new(),
            write: true,
            upgrade: Some(old),
            started: true,
            changes,
        });
        self.requests[at].step = Step::Upgrading;
        self.tell(r.owner, r.id, What::Upgrade(connection, id, old, new));
        false
    }

    fn connect(&mut self, owner: Owner, db: &Name) -> u64 {
        let id = self.id();
        self.connections.push(Connection {
            id,
            owner,
            db: db.clone(),
            closing: false,
        });
        id
    }

    /// A connection heard that it is in the way (its `versionchange` was fired).
    pub fn heard(&mut self, connection: u64) {
        let mut names = Vec::new();
        for r in &mut self.requests {
            if r.unheard.contains(&connection) {
                r.unheard.retain(|c| *c != connection);
                names.push(r.db.clone());
            }
        }
        for db in names {
            self.advance(&db);
        }
    }

    /// `close()`: the connection goes when its transactions are over.
    pub fn close(&mut self, connection: u64) {
        if let Some(c) = self.connections.iter_mut().find(|c| c.id == connection) {
            c.closing = true;
            self.drop_closed();
        }
        self.heard(connection);
    }

    fn drop_closed(&mut self) {
        let busy: Vec<u64> = self.transactions.iter().map(|t| t.connection).collect();
        let (gone, kept) = std::mem::take(&mut self.connections)
            .into_iter()
            .partition(|c| c.closing && !busy.contains(&c.id));
        self.connections = kept;
        let gone: Vec<Connection> = gone;
        for c in gone {
            self.advance(&c.db);
        }
    }

    /// Makes a transaction for some stores. `None`: too many wait, or no such connection.
    pub fn transaction(&mut self, connection: u64, stores: Vec<u32>, write: bool) -> Option<u64> {
        if self.transactions.len() >= MAX_WAITING {
            return None;
        }
        let c = self.connections.iter().find(|c| c.id == connection)?;
        let (owner, db) = (c.owner, c.db.clone());
        let id = self.id();
        self.transactions.push(Transaction {
            id,
            owner,
            connection,
            db,
            stores,
            write,
            upgrade: None,
            started: false,
            changes: Changes::default(),
        });
        self.start();
        Some(id)
    }

    /// Those whose turn it is start: no earlier one that is not over has a store of theirs,
    /// unless both only read.
    fn start(&mut self) {
        for i in 0..self.transactions.len() {
            let (before, rest) = self.transactions.split_at(i);
            let t = &rest[0];
            if t.started || before.iter().any(|b| b.stops(t)) {
                continue;
            }
            let (owner, id) = (t.owner, t.id);
            self.transactions[i].started = true;
            self.tell(owner, id, What::Start);
        }
    }

    /// The data, the database of a running transaction and its changes. `None`: it is over or
    /// it was not its turn yet.
    pub fn work(&mut self, id: u64) -> Option<(&mut Databases, &Name, &mut Changes)> {
        let t = self
            .transactions
            .iter_mut()
            .find(|t| t.id == id && t.started)?;
        Some((&mut self.data, &t.db, &mut t.changes))
    }

    /// Ends a transaction: its changes stay (`keep`) or are undone. `false`: it was over.
    pub fn end(&mut self, id: u64, keep: bool) -> bool {
        let Some(i) = self.transactions.iter().position(|t| t.id == id) else {
            return false;
        };
        let t = self.transactions.remove(i);
        if keep {
            self.changed += u64::from(!t.changes.is_empty());
        } else {
            self.data.undo(&t.db, t.changes);
        }
        if t.upgrade.is_some() {
            if self.data.get(&t.db).is_some_and(|d| d.version == 0) {
                self.data.remove(&t.db);
            }
            if !keep && let Some(c) = self.connections.iter_mut().find(|c| c.id == t.connection) {
                c.closing = true;
            }
            self.requests
                .retain(|r| r.step != Step::Upgrading || r.db != t.db);
        }
        self.drop_closed();
        self.advance(&t.db);
        self.start();
        true
    }

    /// Undoes and closes all that `mine` says is of a document that ended.
    pub fn leave(&mut self, mine: impl Fn(&Owner) -> bool) {
        let over = self.transactions.iter().filter(|t| mine(&t.owner));
        let mut names: Vec<Name> = Vec::new();
        for r in self.requests.iter().filter(|r| mine(&r.owner)) {
            names.push(r.db.clone());
        }
        let over: Vec<u64> = over.map(|t| t.id).collect();
        self.requests
            .retain(|r| !mine(&r.owner) || r.step == Step::Upgrading);
        for id in over.into_iter().rev() {
            self.end(id, false);
        }
        let closed: Vec<u64> = self
            .connections
            .iter()
            .filter(|c| mine(&c.owner))
            .map(|c| c.id)
            .collect();
        for c in closed {
            self.close(c);
        }
        for db in names {
            self.advance(&db);
        }
        self.notices.retain(|n| !mine(&n.to));
    }

    /// Whose transactions, of other windows, one of `owner`'s window waits for.
    pub fn in_the_way(&self, owner: &Owner) -> Vec<Owner> {
        let mut all = Vec::new();
        let own = self
            .transactions
            .iter()
            .filter(|t| t.owner.window == owner.window);
        for t in own.filter(|t| !t.started) {
            for b in &self.transactions {
                let other = b.id < t.id && b.owner.window != owner.window;
                if other && b.stops(t) && !all.contains(&b.owner) {
                    all.push(b.owner);
                }
            }
        }
        all
    }

    /// Undoes the transactions of other windows that ones of `window` wait for: those of a tab
    /// that is not used and did not end them when it had the time to. Whether there were any.
    pub fn free(&mut self, window: u32) -> bool {
        let own = Owner {
            window: Some(window),
            engine: 0,
            realm: 0,
        };
        let owners = self.in_the_way(&own);
        let all = self.transactions.iter();
        let over: Vec<(u64, Owner)> = all
            .filter(|t| owners.contains(&t.owner))
            .map(|t| (t.id, t.owner))
            .collect();
        for &(id, owner) in over.iter().rev() {
            self.end(id, false);
            self.tell(owner, id, What::Undone);
        }
        !over.is_empty()
    }

    /// The databases a script may list: names, and versions before any upgrade that runs.
    pub fn list(&self) -> Vec<(Name, u64)> {
        let before = |db: &Name| {
            let mut all = self.transactions.iter();
            all.find(|t| t.db == *db).and_then(|t| t.upgrade)
        };
        let all = self.data.iter();
        all.map(|(n, d)| (n.clone(), before(n).unwrap_or(d.version)))
            .filter(|(_, v)| *v > 0)
            .collect()
    }
}

impl Transaction {
    /// Whether `later` must wait for it.
    fn stops(&self, later: &Self) -> bool {
        self.db == later.db
            && (self.write || later.write)
            && (self.upgrade.is_some() || self.stores.iter().any(|s| later.stores.contains(s)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owner(engine: u64) -> Owner {
        Owner {
            window: u32::try_from(engine).ok(),
            engine,
            realm: 0,
        }
    }

    fn told(s: &mut Site) -> Vec<(u64, u64, What)> {
        let all = s.take_notices();
        all.iter().map(|n| (n.to.engine, n.id, n.what)).collect()
    }

    /// Opens version 1 of `db` with one store; the connection and the store.
    fn opened(s: &mut Site, by: u64, db: &Name) -> (u64, u32) {
        let r = s.request(owner(by), db.clone(), Some(Some(1))).unwrap();
        let [(_, id, What::Upgrade(c, t, 0, 1))] = told(s)[..] else {
            panic!()
        };
        assert_eq!(id, r);
        let (data, name, done) = s.work(t).unwrap();
        let store = data.make_store(name, vec![1], None, false, done).unwrap();
        assert!(s.end(t, true));
        (c, store)
    }

    /// Two that write wait for each other; two that read, or write elsewhere, do not.
    #[test]
    fn transactions_take_turns() {
        let (mut s, db) = (Site::default(), vec![7]);
        let (c, store) = opened(&mut s, 1, &db);
        let go =
            |s: &mut Site, stores: &[u32], write| s.transaction(c, stores.to_vec(), write).unwrap();
        let (a, b) = (go(&mut s, &[store], false), go(&mut s, &[store], false));
        let w = go(&mut s, &[store], true);
        let other = go(&mut s, &[99], true);
        let late = go(&mut s, &[store], false);
        let start = |ids: &[u64]| ids.iter().map(|&i| (1, i, What::Start)).collect::<Vec<_>>();
        assert_eq!(told(&mut s), start(&[a, b, other]));
        assert!(s.work(w).is_none());
        s.end(a, true);
        assert_eq!(told(&mut s), []);
        s.end(b, true);
        assert_eq!(told(&mut s), start(&[w]));
        s.end(w, false);
        assert_eq!(told(&mut s), start(&[late]));
        assert!(!s.end(w, true));
    }

    /// An upgrade asks the others to close, says that it waits, and goes on when they did.
    #[test]
    fn an_upgrade_waits_for_the_others() {
        let (mut s, db) = (Site::default(), vec![7]);
        let (c, _) = opened(&mut s, 1, &db);
        let r = s.request(owner(2), db.clone(), Some(Some(3))).unwrap();
        let after = s.request(owner(2), db.clone(), Some(None)).unwrap();
        assert_eq!(told(&mut s), [(1, c, What::Changing(1, 3))]);
        s.heard(c);
        assert_eq!(told(&mut s), [(2, r, What::Blocked(1, 3))]);
        s.close(c);
        let [(2, id, What::Upgrade(c2, t, 1, 3))] = told(&mut s)[..] else {
            panic!()
        };
        assert_eq!(id, r);
        assert_eq!(s.list(), [(db.clone(), 1)]);
        s.end(t, true);
        let [(2, id, What::Opened(c3, 3))] = told(&mut s)[..] else {
            panic!()
        };
        assert_eq!((id, s.list()), (after, vec![(db.clone(), 3)]));
        let gone = s.request(owner(1), db.clone(), None).unwrap();
        told(&mut s);
        s.close(c2);
        s.close(c3);
        assert_eq!(told(&mut s), [(1, gone, What::Deleted(3))]);
        let lower = s.request(owner(1), db.clone(), None).unwrap();
        assert_eq!(told(&mut s), [(1, lower, What::Deleted(0))]);
    }

    /// SR-003, SR-006: who ends in the middle leaves nothing behind and stops nobody.
    #[test]
    fn who_ends_stops_nobody() {
        let (mut s, db) = (Site::default(), vec![7]);
        let (c, store) = opened(&mut s, 1, &db);
        s.request(owner(2), db.clone(), Some(None));
        let [(2, _, What::Opened(c2, 1))] = told(&mut s)[..] else {
            panic!()
        };
        let a = s.transaction(c, vec![store], true).unwrap();
        let b = s.transaction(c2, vec![store], true).unwrap();
        told(&mut s);
        let (data, name, done) = s.work(a).unwrap();
        let (k, v) = (vec![1].into(), vec![2].into());
        data.put(name, store, (k, v), vec![], true, done).unwrap();
        assert!(s.committed().get(&db).unwrap().stores[&store].is_empty());
        assert_eq!(s.in_the_way(&owner(2)), [owner(1)]);
        let mut freed = s.clone();
        assert!(freed.free(2) && !freed.free(2));
        assert_eq!(
            told(&mut freed),
            [(2, b, What::Start), (1, a, What::Undone)]
        );
        s.leave(|o| o.engine == 1);
        assert_eq!(told(&mut s), [(2, b, What::Start)]);
        assert!(s.data().get(&db).unwrap().stores[&store].is_empty());
        // In the middle of the first upgrade: there is no database then.
        let new = vec![8];
        s.request(owner(1), new.clone(), Some(Some(5)));
        let next = s.request(owner(2), new.clone(), Some(None)).unwrap();
        told(&mut s);
        s.leave(|o| o.engine == 1);
        let [(2, id, What::Upgrade(_, _, 0, 1))] = told(&mut s)[..] else {
            panic!()
        };
        assert_eq!(id, next);
    }
}
