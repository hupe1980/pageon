//! What the sites of a session keep with the Cache API (`caches`), by storage key. It is shared
//! by the site's documents and its service worker, and ends with the session.

use std::rc::Rc;

use url::Url;

use crate::{Hidden, Kind};

/// Most bytes one site keeps.
pub const MAX_BYTES: usize = 64 << 20;
/// Most answers one site keeps.
pub const MAX_ENTRIES: usize = 20_000;
/// Most caches of one site.
pub const MAX_CACHES: usize = 1_000;

/// An answer as it was kept.
#[derive(Debug, Clone)]
pub struct Kept {
    /// Its type.
    pub kind: Kind,
    /// Its address; empty for one that a script made.
    pub url: String,
    /// Whether a redirect led to it.
    pub redirected: bool,
    /// Status.
    pub status: u16,
    /// Status text.
    pub status_text: String,
    /// Headers.
    pub headers: Vec<(String, String)>,
    /// Body.
    pub body: Option<Rc<Vec<u8>>>,
    /// What scripts do not see of an opaque one.
    pub hidden: Option<Rc<Hidden>>,
    /// When it was kept (ms since the Unix epoch).
    pub at: u64,
}

impl Kept {
    fn header(&self, name: &str) -> Option<&str> {
        let found = self.headers.iter().find(|(k, _)| k == name);
        found.map(|(_, v)| v.as_str())
    }

    /// The request headers the answer depends on (`Vary`).
    pub fn vary(&self) -> impl Iterator<Item = String> + '_ {
        let names = self.header("vary").unwrap_or_default().split(',');
        names
            .map(|n| n.trim().to_ascii_lowercase())
            .filter(|n| !n.is_empty())
    }

    fn bytes(&self) -> usize {
        let hidden = self.hidden.as_ref().map_or(0, |h| h.body.len());
        let headers: usize = self.headers.iter().map(|(k, v)| k.len() + v.len()).sum();
        self.body.as_ref().map_or(0, |b| b.len()) + hidden + headers
    }
}

/// A request and the answer kept for it.
#[derive(Debug, Clone)]
pub struct Entry {
    /// The request's address.
    pub url: Url,
    /// The request's headers.
    pub headers: Vec<(String, String)>,
    /// The answer.
    pub answer: Rc<Kept>,
}

impl Entry {
    fn bytes(&self) -> usize {
        self.answer.bytes() + self.url.as_str().len()
    }
}

/// What a request is compared with.
#[derive(Debug, Clone)]
pub struct Query {
    /// The address.
    pub url: Url,
    /// The headers, for answers that depend on them.
    pub headers: Vec<(String, String)>,
    /// `ignoreSearch`.
    pub ignore_search: bool,
    /// `ignoreVary`.
    pub ignore_vary: bool,
}

impl Query {
    fn takes(&self, e: &Entry) -> bool {
        let bare = |u: &Url| {
            let mut u = u.clone();
            u.set_fragment(None);
            if self.ignore_search {
                u.set_query(None);
            }
            u
        };
        let of = |list: &[(String, String)], n: &str| {
            list.iter().find(|(k, _)| k == n).map(|(_, v)| v.clone())
        };
        bare(&self.url) == bare(&e.url)
            && (self.ignore_vary
                || e.answer
                    .vary()
                    .all(|n| of(&self.headers, &n) == of(&e.headers, &n)))
    }
}

/// Why an answer was not kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Full;

#[derive(Debug, Clone)]
struct Cache {
    id: u64,
    name: String,
    entries: Vec<Entry>,
}

/// The caches of one site, in the order they were made.
#[derive(Debug, Clone, Default)]
pub struct Caches {
    list: Vec<Cache>,
    last: u64,
    bytes: usize,
}

impl Caches {
    /// The bytes in all caches.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// The names, in the order the caches were made.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.list.iter().map(|c| c.name.as_str())
    }

    /// The number of the cache `name`, made when it is not there.
    pub fn open(&mut self, name: &str) -> Result<u64, Full> {
        if let Some(c) = self.list.iter().find(|c| c.name == name) {
            return Ok(c.id);
        }
        if self.list.len() >= MAX_CACHES {
            return Err(Full);
        }
        self.last += 1;
        self.list.push(Cache {
            id: self.last,
            name: name.to_string(),
            entries: Vec::new(),
        });
        Ok(self.last)
    }

    /// Deletes the cache `name`; whether it was there.
    pub fn delete(&mut self, name: &str) -> bool {
        let Some(i) = self.list.iter().position(|c| c.name == name) else {
            return false;
        };
        let gone = self.list.remove(i);
        self.bytes -= gone.entries.iter().map(Entry::bytes).sum::<usize>();
        true
    }

    /// The entries of the cache `id` that `q` names (all without one).
    pub fn entries<'a>(&'a self, id: u64, q: Option<&'a Query>) -> impl Iterator<Item = &'a Entry> {
        let of = self.list.iter().filter(move |c| c.id == id);
        of.flat_map(|c| &c.entries)
            .filter(move |e| q.is_none_or(|q| q.takes(e)))
    }

    /// The first answer for `q` in any cache, or in the one called `name`.
    pub fn find(&self, name: Option<&str>, q: &Query) -> Option<Rc<Kept>> {
        let of = self
            .list
            .iter()
            .filter(|c| name.is_none_or(|n| n == c.name));
        let mut entries = of.flat_map(|c| &c.entries);
        entries.find(|e| q.takes(e)).map(|e| e.answer.clone())
    }

    /// Puts an entry into the cache `id`, in place of those its request names. In a cache that
    /// was deleted nothing is kept.
    pub fn put(&mut self, id: u64, e: Entry) -> Result<(), Full> {
        let count: usize = self.list.iter().map(|c| c.entries.len()).sum();
        let Some(c) = self.list.iter_mut().find(|c| c.id == id) else {
            return Ok(());
        };
        let q = Query {
            url: e.url.clone(),
            headers: e.headers.clone(),
            ignore_search: false,
            ignore_vary: false,
        };
        let old: usize = c
            .entries
            .iter()
            .filter(|x| q.takes(x))
            .map(Entry::bytes)
            .sum();
        if self.bytes - old + e.bytes() > MAX_BYTES || count >= MAX_ENTRIES {
            return Err(Full);
        }
        c.entries.retain(|x| !q.takes(x));
        self.bytes = self.bytes - old + e.bytes();
        c.entries.push(e);
        Ok(())
    }

    /// Takes out the entries of the cache `id` that `q` names; whether there were any.
    pub fn remove(&mut self, id: u64, q: &Query) -> bool {
        let Some(c) = self.list.iter_mut().find(|c| c.id == id) else {
            return false;
        };
        let gone: usize = c
            .entries
            .iter()
            .filter(|x| q.takes(x))
            .map(Entry::bytes)
            .sum();
        let before = c.entries.len();
        c.entries.retain(|x| !q.takes(x));
        self.bytes -= gone;
        c.entries.len() < before
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(url: &str, size: usize) -> Entry {
        Entry {
            url: Url::parse(url).unwrap_or_else(|e| panic!("{e}")),
            headers: Vec::new(),
            answer: Rc::new(Kept {
                kind: Kind::Basic,
                url: url.into(),
                redirected: false,
                status: 200,
                status_text: String::new(),
                headers: Vec::new(),
                body: Some(Rc::new(vec![0; size])),
                hidden: None,
                at: 0,
            }),
        }
    }

    fn query(url: &str) -> Query {
        let e = entry(url, 0);
        Query {
            url: e.url,
            headers: Vec::new(),
            ignore_search: false,
            ignore_vary: false,
        }
    }

    /// 257 [SR-002]: what one site keeps has a limit, and room comes back.
    #[test]
    fn a_site_keeps_a_bounded_number_of_bytes() {
        let mut c = Caches::default();
        let id = c.open("a").unwrap_or_default();
        let half = MAX_BYTES / 2;
        assert_eq!(c.put(id, entry("https://a.test/1", half)), Ok(()));
        assert_eq!(c.put(id, entry("https://a.test/2", half)), Err(Full));
        // In place of the one before.
        assert_eq!(c.put(id, entry("https://a.test/1", half)), Ok(()));
        assert!(c.remove(id, &query("https://a.test/1")));
        assert_eq!(c.bytes(), 0);
        assert_eq!(c.put(id, entry("https://a.test/2", half)), Ok(()));
        assert!(c.delete("a") && !c.delete("a"));
        assert_eq!((c.bytes(), c.names().count()), (0, 0));
        assert_eq!(c.put(id, entry("https://a.test/3", 1)), Ok(()));
        assert_eq!(c.bytes(), 0, "a deleted cache keeps nothing");
    }
}
