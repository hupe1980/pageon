//! Compiled JavaScript a session keeps, so the next page of a site does not compile its
//! bundles again. In memory only, and never shared between sessions.

use std::collections::HashMap;
use std::sync::Arc;

use sha2::Digest as _;

/// Most bytes of compiled code a session keeps.
pub const MAX_CODE: usize = 32 << 20;

/// Scripts shorter than this compile faster than they are looked up.
pub const MIN_TEXT: usize = 1024;

/// What compiled code belongs to: a script's whole text, how it is compiled, and for whom.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Key([u8; 32]);

impl Key {
    /// The key of `text` in `partition` (the top-level origin and the script's), or `None` for
    /// a text not worth keeping. V8 itself compares only a text's length, so the key covers
    /// all of it.
    pub fn new(partition: &str, module: bool, text: &str) -> Option<Self> {
        if text.len() < MIN_TEXT {
            return None;
        }
        let mut h = sha2::Sha256::new();
        h.update((partition.len() as u64).to_le_bytes());
        h.update(partition);
        h.update([u8::from(module)]);
        h.update(text);
        Some(Self(h.finalize().into()))
    }
}

/// A session's compiled code, the least recently used going first at [`MAX_CODE`].
#[derive(Debug, Clone, Default)]
pub struct CodeCache {
    entries: HashMap<Key, (Arc<[u8]>, u64)>,
    bytes: usize,
    /// Counts uses, for the order of eviction.
    clock: u64,
    /// Scripts that ran from the cache.
    hits: usize,
    /// The origin of the last page that closed.
    closed: Option<String>,
}

impl CodeCache {
    /// Whether nothing is kept: a session's first page need not hash its scripts.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Whether code is kept for `key`.
    pub fn contains(&self, key: &Key) -> bool {
        self.entries.contains_key(key)
    }

    /// The code kept for `key`.
    pub fn get(&mut self, key: &Key) -> Option<Arc<[u8]>> {
        let (code, used) = self.entries.get_mut(key)?;
        self.clock += 1;
        *used = self.clock;
        self.hits += 1;
        Some(code.clone())
    }

    /// Keeps `code`, dropping the least recently used beyond the limit.
    pub fn put(&mut self, key: Key, code: &[u8]) {
        if code.len() > MAX_CODE {
            return;
        }
        self.clock += 1;
        self.bytes += code.len();
        if let Some((old, _)) = self.entries.insert(key, (code.into(), self.clock)) {
            self.bytes -= old.len();
        }
        while self.bytes > MAX_CODE {
            let oldest = self.entries.iter().min_by_key(|(_, (_, used))| *used);
            let Some(oldest) = oldest.map(|(k, _)| *k) else {
                break;
            };
            if let Some((old, _)) = self.entries.remove(&oldest) {
                self.bytes -= old.len();
            }
        }
    }

    /// Scripts that ran from the cache so far.
    pub fn hits(&self) -> usize {
        self.hits
    }

    /// Notes that a page of `origin` closes; whether the one before it was of the same origin,
    /// so that another is likely to follow.
    pub fn closing(&mut self, origin: &str) -> bool {
        let again = self.closed.as_deref() == Some(origin);
        if !again {
            self.closed = Some(origin.to_string());
        }
        again
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(partition: &str, module: bool, c: char) -> Key {
        Key::new(partition, module, &c.to_string().repeat(MIN_TEXT)).unwrap()
    }

    #[test]
    fn a_key_covers_text_kind_and_partition() {
        let k = key("https://a.test", false, 'x');
        assert_eq!(k, key("https://a.test", false, 'x'));
        assert_ne!(k, key("https://a.test", false, 'y'), "same length");
        assert_ne!(k, key("https://a.test", true, 'x'));
        assert_ne!(k, key("https://b.test", false, 'x'));
        assert_eq!(Key::new("https://a.test", false, "short"), None);
    }

    #[test]
    fn the_least_recently_used_goes_at_the_limit() {
        let mut c = CodeCache::default();
        let third = vec![0; MAX_CODE / 3];
        let [a, b, d, e] = ['a', 'b', 'd', 'e'].map(|x| key("p", false, x));
        for k in [a, b, d] {
            c.put(k, &third);
        }
        assert!(c.get(&a).is_some());
        c.put(e, &third);
        assert!(c.contains(&a) && !c.contains(&b) && c.contains(&d) && c.contains(&e));
        assert!(c.bytes <= MAX_CODE);
        c.put(e, &third);
        assert_eq!(c.bytes, 3 * third.len(), "replaced, not added");
        c.put(b, &vec![0; MAX_CODE + 1]);
        assert!(!c.contains(&b) && c.contains(&a), "too large to keep");
    }
}
