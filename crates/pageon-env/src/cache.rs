//! The HTTP cache: a private cache after RFC 9111, below Fetch.
//!
//! It stores raw responses (before CORS filtering) of `GET` requests by top-level site, frame
//! site, whether a cross-site page started the top-level navigation, and URL (Chrome's keys),
//! so one site never sees what another cached, nor an embedded or navigating site what the
//! page loaded. A stored response is reused while fresh
//! (`max-age`, `Expires`, or 10 % of its age since `Last-Modified`), validated with
//! `If-None-Match` / `If-Modified-Since` once stale (a `304` refreshes it), served stale once
//! within `stale-while-revalidate` (the next use validates), and matched on the request
//! headers its `Vary` names. Unsafe methods invalidate their URL.
//!
//! A session keeps one in memory on its load clock, so a replay sees the same hits. The live
//! environment keeps another on the real clock and saves it in the state directory
//! ([`crate::Live::with_state_dir`]); only the broker writes that file.

use std::collections::HashMap;

/// Largest response body kept.
const MAX_ENTRY: usize = 8 << 20;
/// Most bytes kept in all; the least recently stored go first.
const MAX_BYTES: usize = 64 << 20;
/// Longest heuristic freshness (ms).
const MAX_HEURISTIC: u64 = 7 * 24 * 3600 * 1000;
/// Statuses cacheable without explicit freshness (RFC 9110 §15.1).
const HEURISTIC_STATUSES: [u16; 11] = [200, 203, 204, 300, 301, 308, 404, 405, 410, 414, 501];
/// Headers a `304` never updates (RFC 9111 §3.2).
const KEEP: [&str; 4] = [
    "content-length",
    "content-encoding",
    "transfer-encoding",
    "content-range",
];

/// Where a response may be reused: the top-level site, the frame site, the cross-site
/// navigation bit and the URL.
#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct Key {
    /// Top-level site.
    pub site: String,
    /// Site of the requesting document (of the new document, for a navigation). Entries
    /// saved without one never match.
    #[serde(default)]
    pub frame: String,
    /// A top-level navigation that a page of another site started.
    #[serde(default)]
    pub cross_site_nav: bool,
    /// Request URL.
    pub url: String,
}

/// A stored response.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Entry {
    /// Status.
    pub status: u16,
    /// Response headers (never `Set-Cookie`).
    pub headers: Vec<(String, String)>,
    /// Body.
    #[serde(with = "crate::b64")]
    pub body: Vec<u8>,
    /// The request's values of the headers `Vary` names (`None`: absent).
    pub vary: Vec<(String, Option<String>)>,
    /// When it was received or last validated (load clock, ms).
    pub stored: u64,
    /// Its age when received (ms).
    pub initial_age: u64,
    /// How long it is fresh (ms).
    pub lifetime: u64,
    /// How long after that it may be served stale once (ms).
    pub swr: u64,
    /// Every use must validate (`no-cache`, `must-revalidate` once stale).
    pub validate: bool,
    /// Served stale once within `stale-while-revalidate`: the next use validates.
    pub stale_served: bool,
}

/// What the cache can do for a request.
#[derive(Debug)]
pub enum Lookup {
    /// Reuse this response; no request.
    Fresh(Entry),
    /// Send these conditional headers; a `304` refreshes the entry.
    Validate(Vec<(String, String)>),
    /// Nothing usable.
    Miss,
}

/// Cached responses, partitioned by top-level site.
#[derive(Debug, Clone, Default)]
pub struct Cache {
    entries: HashMap<Key, Vec<Entry>>,
    bytes: usize,
}

fn directives(headers: &[(String, String)]) -> Vec<(String, Option<String>)> {
    headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("cache-control"))
        .flat_map(|(_, v)| v.split(','))
        .filter_map(|d| {
            let d = d.trim();
            if d.is_empty() {
                return None;
            }
            Some(match d.split_once('=') {
                Some((k, v)) => (
                    k.trim().to_ascii_lowercase(),
                    Some(v.trim().trim_matches('"').to_string()),
                ),
                None => (d.to_ascii_lowercase(), None),
            })
        })
        .collect()
}

fn has(d: &[(String, Option<String>)], name: &str) -> bool {
    d.iter().any(|(k, _)| k == name)
}

fn seconds(d: &[(String, Option<String>)], name: &str) -> Option<u64> {
    d.iter()
        .find(|(k, _)| k == name)
        .and_then(|(_, v)| v.as_deref()?.parse::<u64>().ok())
        .map(|s| s.saturating_mul(1000))
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

/// The headers `Vary` names, lower-case; `None` for `Vary: *` (never reusable).
fn vary_names(headers: &[(String, String)]) -> Option<Vec<String>> {
    let mut names = Vec::new();
    for (_, v) in headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("vary"))
    {
        for n in v.split(',').map(str::trim).filter(|n| !n.is_empty()) {
            if n == "*" {
                return None;
            }
            names.push(n.to_ascii_lowercase());
        }
    }
    Some(names)
}

/// Freshness (lifetime, stale-while-revalidate, validate always) of a response received at
/// `now`, or `None` when it may not be stored.
fn freshness(status: u16, headers: &[(String, String)], now: u64) -> Option<(u64, u64, bool)> {
    let d = directives(headers);
    if has(&d, "no-store") {
        return None;
    }
    let date = |name: &str| header(headers, name).and_then(crate::http_date::parse);
    let explicit = seconds(&d, "max-age").or_else(|| {
        let expires = header(headers, "expires")?;
        // An invalid date means already expired.
        let at = crate::http_date::parse(expires).unwrap_or(0);
        Some(at.saturating_sub(date("date").unwrap_or(now)))
    });
    let lifetime = match explicit {
        Some(l) => l,
        None if HEURISTIC_STATUSES.contains(&status) => date("last-modified")
            .map(|lm| (date("date").unwrap_or(now).saturating_sub(lm) / 10).min(MAX_HEURISTIC))
            .unwrap_or(0),
        None => return None,
    };
    let no_cache = has(&d, "no-cache");
    let validator = header(headers, "etag").is_some() || header(headers, "last-modified").is_some();
    if (lifetime == 0 || no_cache) && !validator {
        return None;
    }
    let lifetime = if no_cache { 0 } else { lifetime };
    let swr = seconds(&d, "stale-while-revalidate").unwrap_or(0);
    Some((lifetime, swr, no_cache || has(&d, "must-revalidate")))
}

fn initial_age(headers: &[(String, String)], now: u64) -> u64 {
    let age = header(headers, "age")
        .and_then(|a| a.trim().parse::<u64>().ok())
        .map_or(0, |s| s.saturating_mul(1000));
    let apparent = header(headers, "date")
        .and_then(crate::http_date::parse)
        .map_or(0, |d| now.saturating_sub(d));
    age.max(apparent)
}

impl Entry {
    fn size(&self) -> usize {
        self.body.len()
            + self
                .headers
                .iter()
                .map(|(k, v)| k.len() + v.len())
                .sum::<usize>()
    }

    fn age(&self, now: u64) -> u64 {
        self.initial_age
            .saturating_add(now.saturating_sub(self.stored))
    }

    fn matches(&self, request: &[(String, String)]) -> bool {
        self.vary
            .iter()
            .all(|(name, value)| header(request, name).map(str::to_string) == *value)
    }

    fn conditional(&self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        if let Some(e) = header(&self.headers, "etag") {
            out.push(("if-none-match".into(), e.to_string()));
        }
        if let Some(lm) = header(&self.headers, "last-modified") {
            out.push(("if-modified-since".into(), lm.to_string()));
        }
        out
    }
}

impl Cache {
    /// What the cache offers a `GET` with these request headers at `now`. Requests that carry
    /// their own validators or `no-store` bypass it.
    pub fn lookup(&mut self, key: &Key, request: &[(String, String)], now: u64) -> Lookup {
        let req = directives(request);
        if has(&req, "no-store")
            || header(request, "if-none-match").is_some()
            || header(request, "if-modified-since").is_some()
            || header(request, "range").is_some()
        {
            return Lookup::Miss;
        }
        let force = has(&req, "no-cache")
            || seconds(&req, "max-age") == Some(0)
            || header(request, "pragma").is_some_and(|p| p.contains("no-cache"));
        let Some(e) = self
            .entries
            .get_mut(key)
            .and_then(|v| v.iter_mut().find(|e| e.matches(request)))
        else {
            return Lookup::Miss;
        };
        let age = e.age(now);
        if !force && !e.validate && age < e.lifetime {
            return Lookup::Fresh(e.clone());
        }
        if !force && !e.validate && !e.stale_served && age < e.lifetime.saturating_add(e.swr) {
            e.stale_served = true;
            return Lookup::Fresh(e.clone());
        }
        let conditional = e.conditional();
        if conditional.is_empty() {
            Lookup::Miss
        } else {
            Lookup::Validate(conditional)
        }
    }

    /// Stores a response to a `GET` sent with `request` headers, if it may be stored.
    pub fn store(
        &mut self,
        key: Key,
        request: &[(String, String)],
        status: u16,
        headers: &[(String, String)],
        body: &[u8],
        now: u64,
    ) {
        let Some(names) = vary_names(headers) else {
            self.remove(&key);
            return;
        };
        let Some((lifetime, swr, validate)) = freshness(status, headers, now) else {
            self.remove(&key);
            return;
        };
        if body.len() > MAX_ENTRY {
            return;
        }
        let entry = Entry {
            status,
            headers: headers
                .iter()
                .filter(|(k, _)| !k.eq_ignore_ascii_case("set-cookie"))
                .cloned()
                .collect(),
            body: body.to_vec(),
            vary: names
                .into_iter()
                .map(|n| {
                    let v = header(request, &n).map(str::to_string);
                    (n, v)
                })
                .collect(),
            stored: now,
            initial_age: initial_age(headers, now),
            lifetime,
            swr,
            validate,
            stale_served: false,
        };
        self.insert(key, entry);
    }

    /// Refreshes the entry a `304` answered, with the `304`'s headers, and returns it.
    pub fn refresh(
        &mut self,
        key: &Key,
        request: &[(String, String)],
        not_modified: &[(String, String)],
        now: u64,
    ) -> Option<Entry> {
        let list = self.entries.get_mut(key)?;
        let i = list.iter().position(|e| e.matches(request))?;
        let mut e = list.remove(i);
        self.bytes -= e.size();
        for (k, _) in not_modified {
            let k = k.to_ascii_lowercase();
            if KEEP.contains(&k.as_str()) || k == "set-cookie" {
                continue;
            }
            e.headers.retain(|(n, _)| !n.eq_ignore_ascii_case(&k));
        }
        for (k, v) in not_modified {
            let lower = k.to_ascii_lowercase();
            if !KEEP.contains(&lower.as_str()) && lower != "set-cookie" {
                e.headers.push((lower, v.clone()));
            }
        }
        if let Some((lifetime, swr, validate)) = freshness(e.status, &e.headers, now) {
            (e.lifetime, e.swr, e.validate) = (lifetime, swr, validate);
        }
        e.initial_age = initial_age(&e.headers, now);
        e.stored = now;
        e.stale_served = false;
        self.insert(key.clone(), e.clone());
        Some(e)
    }

    /// Drops every stored response for `url` (an unsafe method succeeded on it).
    pub fn invalidate(&mut self, url: &str) {
        let keys: Vec<Key> = self
            .entries
            .keys()
            .filter(|k| k.url == url)
            .cloned()
            .collect();
        for k in keys {
            self.remove(&k);
        }
    }

    fn remove(&mut self, key: &Key) {
        if let Some(list) = self.entries.remove(key) {
            self.bytes -= list.iter().map(Entry::size).sum::<usize>();
        }
    }

    fn insert(&mut self, key: Key, entry: Entry) {
        let list = self.entries.entry(key).or_default();
        if let Some(i) = list.iter().position(|e| e.vary == entry.vary) {
            self.bytes -= list[i].size();
            list.remove(i);
        }
        self.bytes += entry.size();
        list.push(entry);
        while self.bytes > MAX_BYTES {
            let Some(oldest) = self
                .entries
                .iter()
                .flat_map(|(k, v)| v.iter().map(move |e| (e.stored, k)))
                .min_by_key(|(at, _)| *at)
                .map(|(_, k)| k.clone())
            else {
                break;
            };
            self.remove(&oldest);
        }
    }

    /// Writes every stored response to `path` atomically: a header line with `tag` and the
    /// SHA-256 of the entries, then the entries as JSON. The file is readable by its owner only.
    pub fn save(&self, path: &std::path::Path, tag: &str) -> std::io::Result<()> {
        use std::io::Write as _;
        let entries: Vec<(&Key, &Entry)> = self
            .entries
            .iter()
            .flat_map(|(k, v)| v.iter().map(move |e| (k, e)))
            .collect();
        let json = serde_json::to_vec(&entries).map_err(std::io::Error::other)?;
        let dir = path.parent().unwrap_or(std::path::Path::new("."));
        // A temporary file in the same directory (mode 0600), renamed over the old one: a
        // killed save leaves the previous file whole.
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        writeln!(file, "{FORMAT} {tag} {}", sha256(&json))?;
        file.write_all(&json)?;
        file.as_file().sync_all()?;
        file.persist(path).map_err(|e| e.error)?;
        Ok(())
    }

    /// Reads what [`Cache::save`] wrote. A missing file gives an empty cache; an unreadable
    /// one, another format or `tag`, or a checksum that does not match gives an empty cache
    /// and the reason it was discarded.
    pub fn load(path: &std::path::Path, tag: &str) -> (Self, Option<&'static str>) {
        let mut cache = Self::default();
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (cache, None),
            Err(_) => return (cache, Some("it cannot be read")),
        };
        let Some(nl) = bytes.iter().position(|b| *b == b'\n') else {
            return (cache, Some("it is not a pageon HTTP cache"));
        };
        let (head, json) = (&bytes[..nl], &bytes[nl + 1..]);
        let head = String::from_utf8_lossy(head);
        let mut words = head.split(' ');
        if words.next() != Some(FORMAT) {
            return (cache, Some("it was written by another pageon version"));
        }
        if words.next() != Some(tag) {
            return (cache, Some("it belongs to another profile"));
        }
        if words.next() != Some(sha256(json).as_str()) {
            return (
                cache,
                Some("its checksum does not match (damaged or altered)"),
            );
        }
        let Ok(entries) = serde_json::from_slice::<Vec<(Key, Entry)>>(json) else {
            return (cache, Some("its entries cannot be read"));
        };
        for (key, entry) in entries {
            if entry.body.len() <= MAX_ENTRY {
                cache.insert(key, entry);
            }
        }
        (cache, None)
    }
}

/// The first word of a saved cache: its format.
const FORMAT: &str = "pageon-http-cache/1";

fn sha256(bytes: &[u8]) -> String {
    aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, bytes)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cache_stays_within_its_budget_dropping_the_oldest() {
        let mut c = Cache::default();
        let fresh = [("cache-control".to_string(), "max-age=60".to_string())];
        let body = vec![0u8; MAX_ENTRY];
        let key = |i: usize| Key {
            site: "https://a.test".into(),
            frame: "https://a.test".into(),
            cross_site_nav: false,
            url: format!("https://a.test/{i}"),
        };
        let n = MAX_BYTES / MAX_ENTRY + 2;
        for i in 0..n {
            c.store(key(i), &[], 200, &fresh, &body, i as u64);
        }
        assert!(c.bytes <= MAX_BYTES, "{} bytes kept", c.bytes);
        assert!(matches!(c.lookup(&key(0), &[], n as u64), Lookup::Miss));
        assert!(matches!(
            c.lookup(&key(n - 1), &[], n as u64),
            Lookup::Fresh(_)
        ));
        // One response over the entry limit is never kept.
        c.store(
            key(n),
            &[],
            200,
            &fresh,
            &vec![0u8; MAX_ENTRY + 1],
            n as u64,
        );
        assert!(matches!(c.lookup(&key(n), &[], n as u64), Lookup::Miss));
    }

    #[test]
    fn a_saved_cache_loads_only_as_written() {
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let path = dir.path().join("cache");
        assert_eq!(
            Cache::load(&path, "agent").1,
            None,
            "missing is not a warning"
        );
        let mut c = Cache::default();
        let key = Key {
            site: "https://a.test".into(),
            frame: "https://a.test".into(),
            cross_site_nav: false,
            url: "https://a.test/x".into(),
        };
        let fresh = [("cache-control".to_string(), "max-age=60".to_string())];
        c.store(key.clone(), &[], 200, &fresh, b"x", 0);
        c.save(&path, "agent").unwrap_or_else(|e| panic!("{e}"));
        let (back, why) = Cache::load(&path, "agent");
        assert_eq!(why, None);
        assert!(matches!(
            back.clone().lookup(&key, &[], 1),
            Lookup::Fresh(_)
        ));
        assert_eq!(
            Cache::load(&path, "chrome").1,
            Some("it belongs to another profile")
        );
        let saved = std::fs::read(&path).unwrap_or_default();
        let mut altered = saved.clone();
        if let Some(last) = altered.last_mut() {
            *last ^= 1;
        }
        std::fs::write(&path, &altered).unwrap_or_else(|e| panic!("{e}"));
        assert!(
            Cache::load(&path, "agent")
                .1
                .is_some_and(|w| w.contains("checksum"))
        );
        std::fs::write(&path, b"pageon-http-cache/0 agent x\n[]").unwrap_or_else(|e| panic!("{e}"));
        assert!(
            Cache::load(&path, "agent")
                .1
                .is_some_and(|w| w.contains("version"))
        );
    }
}
