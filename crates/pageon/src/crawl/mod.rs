//! Polite site crawls (`pageon crawl`, MCP `browser_crawl`, Python `Browser.crawl`): one
//! origin under a path prefix, read into Markdown files, an index and a JSONL manifest.
//!
//! Politeness is fixed, not an option: robots.txt for `pageon-crawler` (else `pageon`, else
//! `*`) before every request, one page request at a time, a per-host delay of at least 0.5 s
//! (`Crawl-delay`, twice the latency), `Retry-After` and back-off, and a host given up after
//! five failures in a row, three payment requests or a bot challenge. Crawls identify as
//! `pageon-crawler` and sign only with a crawler identity. Pages load in the sandbox with the
//! session's policy, and every write a page script tries is held, never sent.

pub mod discover;
pub mod facts;
pub mod output;
pub mod pace;
pub mod scope;

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use pageon_env::Env;
use serde::{Deserialize, Serialize};
use url::Url;

pub use facts::{CacheUse, CrawlFacts};
use output::{Change, Outcome, Output, Record};
use pace::{Answer, Host};
use scope::{Fit, Scope};

use crate::{LoadError, LoadOptions};

/// The most pages a crawl may save.
pub const MAX_LIMIT: usize = 10_000;
/// The deepest a crawl may follow links.
pub const MAX_DEPTH: u32 = 20;
/// The longest a crawl may run.
pub const MAX_TIME: Duration = Duration::from_secs(24 * 3600);
/// The most URLs waiting to be visited.
pub const MAX_FRONTIER: usize = 50_000;
/// A page with fewer tokens than this, and scripts, is loaded again with scripts (`auto`).
const THIN: usize = 50;
/// Entries in each list of the summary.
const MAX_LIST: usize = 10;

/// Whether pages run their scripts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scripts {
    /// Without scripts; again with scripts when the page is nearly empty and has scripts.
    #[default]
    Auto,
    /// Always with scripts.
    On,
    /// Never.
    Off,
}

/// What to crawl and where to put it.
#[derive(Debug, Clone)]
pub struct CrawlOptions {
    /// The start URL (http or https).
    pub start: String,
    /// The path prefix (default: the start URL's directory).
    pub prefix: Option<String>,
    /// Paths not to visit: `*` within a segment, `**` across.
    pub exclude: Vec<String>,
    /// Pages to save, 1 to 10,000.
    pub limit: usize,
    /// Links to follow from the start page, 0 to 20.
    pub depth: u32,
    /// How long the crawl may run, at most 24 h.
    pub time: Duration,
    /// Scripts.
    pub scripts: Scripts,
    /// The output directory.
    pub out: PathBuf,
    /// Crawl into a directory that holds another origin's crawl.
    pub replace: bool,
    /// Only list the URLs robots.txt, `llms.txt` and sitemaps name; load nothing, write
    /// nothing.
    pub map: bool,
    /// Load options: private network and loopback come from the session; robots.txt and
    /// Markdown preference are always on.
    pub load: LoadOptions,
}

impl Default for CrawlOptions {
    fn default() -> Self {
        Self {
            start: String::new(),
            prefix: None,
            exclude: Vec::new(),
            limit: 100,
            depth: 3,
            time: Duration::from_secs(600),
            scripts: Scripts::Auto,
            out: PathBuf::new(),
            replace: false,
            map: false,
            load: LoadOptions::default(),
        }
    }
}

/// Why a crawl ended.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ended {
    /// Every URL in scope was visited.
    #[default]
    Done,
    /// The page limit was reached.
    PageLimit,
    /// Done, but links deeper than the depth limit were left.
    Depth,
    /// The time limit was reached.
    Time,
    /// Interrupted (Ctrl-C, a cancelled request).
    Interrupted,
    /// The site refused the crawl (robots.txt, a stopped host).
    Refused,
}

impl Ended {
    /// The end reason in words.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::PageLimit => "page limit",
            Self::Depth => "depth limit",
            Self::Time => "time limit",
            Self::Interrupted => "interrupted",
            Self::Refused => "refused",
        }
    }
}

/// What a crawl did, bounded for agents (lists hold at most 10 entries).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Summary {
    /// The start URL.
    pub start: String,
    /// The crawled origin.
    pub origin: String,
    /// The path prefix.
    pub prefix: String,
    /// Why it ended.
    pub ended: Ended,
    /// Pages saved (new, changed or the same as before).
    pub saved: usize,
    /// Saved pages new since the previous crawl of the directory.
    pub new: usize,
    /// Saved pages whose content changed.
    pub changed: usize,
    /// Saved pages unchanged.
    pub same: usize,
    /// Pages the previous crawl saved that are now 404 or 410.
    pub gone: usize,
    /// Pages whose content repeats an earlier page's.
    pub duplicates: usize,
    /// URLs not visited, by reason (`outside`, `excluded`, `robots`, `content_usage`,
    /// `payment`, `blocked`, `unsupported`, `depth`, `unvisited`).
    pub skipped: BTreeMap<String, usize>,
    /// Pages that failed after retries.
    pub failed: usize,
    /// Why hosts were given up.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stopped: Vec<String>,
    /// Seconds the crawl ran.
    pub seconds: u64,
    /// Document bytes downloaded (cache answers excluded).
    pub bytes: u64,
    /// The output directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub out: Option<String>,
    /// The manifest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest: Option<String>,
    /// The index.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<String>,
    /// URLs found (map mode): `found` and URL, at most the page limit.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub urls: Vec<(String, String)>,
    /// Ways forward when the site refused something.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub guidance: Vec<String>,
}

/// Progress after each URL.
#[derive(Debug, Clone, Copy)]
pub struct Progress<'a> {
    /// Pages saved.
    pub saved: usize,
    /// Saved pages unchanged since the previous crawl.
    pub same: usize,
    /// URLs waiting.
    pub queued: usize,
    /// URLs skipped.
    pub skipped: usize,
    /// Pages failed.
    pub failed: usize,
    /// The URL just decided.
    pub url: &'a str,
}

/// A crawl that could not start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CrawlError {
    /// Options or the output directory refused, with the fix.
    Refused(String),
    /// The start page could not be loaded, or robots.txt disallows it.
    Start(String),
    /// The session's policy refuses the site (its origin sets, a guard).
    Policy(String),
}

impl std::fmt::Display for CrawlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(m) | Self::Start(m) | Self::Policy(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for CrawlError {}

/// What loads pages: a sandbox, or a session in this process.
pub trait Pages {
    /// Loads `url` and reads its crawl facts.
    fn load(&mut self, url: &str, options: LoadOptions) -> Result<CrawlFacts, LoadError>;
}

impl<E: Env> Pages for crate::Sandbox<E> {
    fn load(&mut self, url: &str, options: LoadOptions) -> Result<CrawlFacts, LoadError> {
        let mut tab = self.open(url, options)?;
        tab.crawl_facts()
            .map_err(|e| LoadError::Sandbox(e.to_string()))
    }
}

impl<E: Env> Pages for crate::Session<E> {
    fn load(&mut self, url: &str, options: LoadOptions) -> Result<CrawlFacts, LoadError> {
        Ok(self.open(url, options)?.crawl_facts())
    }
}

/// SHA-256 of `bytes`, hex, first 16 bytes: content hashes and file-name suffixes.
pub(crate) fn hash(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    sha2::Sha256::digest(bytes)[..16]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Crawls with `config`'s policy, network and identity, as pageon's crawler: the profile is
/// `crawler` (a browser-compatible profile is refused) and every write a page tries is held.
/// Pages load in a sandbox started with `sandbox`, or in this process with `None`.
pub fn crawl(
    config: &crate::Config,
    options: &CrawlOptions,
    sandbox: Option<crate::SandboxOptions>,
    progress: &mut dyn FnMut(&Progress<'_>),
    stop: &AtomicBool,
) -> Result<Summary, CrawlError> {
    if matches!(
        config.selected_profile(),
        crate::Profile::BrowserCompatible(_)
    ) {
        return Err(CrawlError::Refused(
            "a crawl identifies as pageon's crawler: drop --profile chrome".into(),
        ));
    }
    let config = config
        .clone()
        .profile(crate::Profile::Crawler)
        .hold_writes(true);
    let r = config.run_crawl(sandbox.is_some(), |env| match sandbox {
        Some(opts) => {
            let mut sb = crate::Sandbox::new(env, opts)
                .map_err(|e| CrawlError::Start(format!("the sandbox did not start: {e}")))?;
            run(env, &mut sb, options, progress, stop)
        }
        None => run(env, &mut crate::Session::new(env), options, progress, stop),
    });
    match r {
        Ok(r) => r,
        Err(e) => Err(CrawlError::Refused(format!("{e}\n  {}", e.guidance()))),
    }
}

/// A URL waiting to be visited.
#[derive(Debug, Clone)]
struct Entry {
    url: String,
    depth: u32,
    found: &'static str,
    parent: Option<String>,
}

/// The wall clock pacing runs on (network pacing is real time, like deadlines).
struct Clock(std::time::Instant);

impl Clock {
    #[allow(clippy::disallowed_methods)] // pacing waits in real time
    fn start() -> Self {
        Self(std::time::Instant::now())
    }

    fn ms(&self) -> u64 {
        self.0.elapsed().as_millis() as u64
    }
}

/// The crawl loop over `env` (policy-wrapped, crawler profile) and `pages`.
pub fn run(
    env: &dyn Env,
    pages: &mut dyn Pages,
    o: &CrawlOptions,
    progress: &mut dyn FnMut(&Progress<'_>),
    stop: &AtomicBool,
) -> Result<Summary, CrawlError> {
    let clock = Clock::start();
    let refused = |m: String| Err(CrawlError::Refused(m));
    if !(1..=MAX_LIMIT).contains(&o.limit) {
        return refused(format!("--limit {}: give 1 to {MAX_LIMIT} pages", o.limit));
    }
    if o.depth > MAX_DEPTH {
        return refused(format!("--depth {}: give 0 to {MAX_DEPTH}", o.depth));
    }
    if o.time.is_zero() || o.time > MAX_TIME {
        return refused("--time: give more than 0 and at most 24h".into());
    }
    if matches!(env.profile(), crate::Profile::BrowserCompatible(_)) {
        return refused("a crawl identifies as pageon's crawler, not as a browser".into());
    }
    let start = Url::parse(&o.start)
        .map_err(|e| CrawlError::Refused(format!("{}: not a URL ({e})", o.start)))?;
    let scope = Scope::new(&start, o.prefix.as_deref(), &o.exclude).map_err(CrawlError::Refused)?;
    let mut out = if o.map {
        None
    } else {
        Some(
            Output::open(
                &o.out,
                scope.origin(),
                scope.prefix(),
                start.as_str(),
                o.replace,
            )
            .map_err(CrawlError::Refused)?,
        )
    };
    let reach = discover::Reach {
        allow_private: o.load.allow_private_network,
        loopback: o.load.loopback.clone(),
    };
    let mut s = Summary {
        start: start.to_string(),
        origin: scope.origin().to_string(),
        prefix: scope.prefix().to_string(),
        ..Summary::default()
    };
    // A replayed crawl reports the recording's profile; the rules are the crawler's anyway.
    let tokens = crate::Profile::Crawler.robots_tokens();
    let (robots, hints) = discover::robots(env, scope.origin(), tokens, &reach)
        .map_err(|why| CrawlError::Policy(format!("{}: {why}", scope.origin())))?;
    if let Some(why) = discover::disallowed(&robots, &start) {
        return Err(CrawlError::Start(format!(
            "{start}: {why}\n  robots.txt always applies to crawls; open single pages with `pageon fetch`"
        )));
    }
    let local = start
        .host()
        .is_some_and(|h| pageon_env::is_private_host(&h));
    let mut host = Host::new(local, hints.crawl_delay);
    if let Some(why) = host.stopped() {
        return Err(CrawlError::Start(format!("{}: {why}", scope.origin())));
    }

    let mut c = Crawl {
        env,
        scope: &scope,
        robots: &robots,
        hints: &hints,
        reach: &reach,
        o,
        seen: HashSet::new(),
        hashes: HashMap::new(),
        saved: HashSet::new(),
        frontier: VecDeque::new(),
        outside: HashSet::new(),
        deeper: 0,
        stopped: false,
    };
    c.push(Entry {
        url: start.to_string(),
        depth: 0,
        found: "start",
        parent: None,
    });

    if o.map {
        c.discover();
        s.urls = c
            .frontier
            .iter()
            .take(o.limit)
            .map(|e| (e.found.to_string(), e.url.clone()))
            .collect();
        s.seconds = clock.ms() / 1000;
        return Ok(s);
    }
    let Some(out) = out.as_mut() else {
        return refused("no output directory".into());
    };
    s.out = Some(o.out.display().to_string());
    s.manifest = Some(o.out.join("manifest.jsonl").display().to_string());
    s.index = Some(o.out.join("index.md").display().to_string());

    let mut discovered = false;
    let mut last: Option<String> = None;
    let skip = |s: &mut Summary, why: &str| *s.skipped.entry(why.into()).or_default() += 1;
    let write = |out: &mut Output, r: &Record| out.record(r).map_err(CrawlError::Refused);
    loop {
        if let Some(u) = last.take() {
            progress(&c.progress(&s, &u));
        }
        if stop.load(Ordering::Relaxed) {
            s.ended = Ended::Interrupted;
            break;
        }
        if clock.ms() >= o.time.as_millis() as u64 {
            s.ended = Ended::Time;
            break;
        }
        if s.saved >= o.limit {
            s.ended = Ended::PageLimit;
            break;
        }
        if c.stopped {
            s.ended = Ended::Refused;
            break;
        }
        let Some(e) = c.frontier.pop_front() else {
            s.ended = if c.deeper > 0 {
                Ended::Depth
            } else {
                Ended::Done
            };
            break;
        };
        last = Some(e.url.clone());
        let url = Url::parse(&e.url).map_err(|x| CrawlError::Refused(x.to_string()))?;
        let mut rec = Record {
            url: e.url.clone(),
            depth: e.depth,
            found: e.found.into(),
            parent: e.parent.clone(),
            ..Record::default()
        };
        if let Some(why) = discover::disallowed(&robots, &url) {
            rec.outcome = Some(Outcome::Robots);
            rec.reason = Some(why);
            skip(&mut s, "robots");
            write(out, &rec)?;
            continue;
        }
        let page_start = e.depth == 0;
        let loaded = c.load(&mut host, pages, &url, &clock, stop);
        if host.stopped().is_some() && !c.stopped {
            c.stopped = true;
            s.stopped.push(format!(
                "{}: {}",
                scope.origin(),
                host.stopped().unwrap_or_default()
            ));
        }
        let facts = match loaded {
            Err((outcome, reason)) => {
                if page_start {
                    return Err(CrawlError::Start(start_failed(&e.url, &reason, outcome)));
                }
                rec.outcome = Some(outcome);
                rec.reason = Some(reason);
                match outcome {
                    Outcome::Failed => s.failed += 1,
                    other => skip(&mut s, other.as_str()),
                }
                write(out, &rec)?;
                continue;
            }
            Ok(f) => f,
        };
        if facts.cache == CacheUse::Network {
            s.bytes += facts.bytes as u64;
        }
        rec.status = Some(facts.status);
        rec.cache = Some(cache_name(facts.cache).into());
        if facts.url != e.url {
            rec.final_url = Some(facts.url.clone());
        }
        if let Some(r) = &facts.refusal {
            rec.refusal = Some(r.kind.as_str().into());
            rec.price = r.price.clone();
        }
        let status = facts.status;
        if !(200..300).contains(&status) {
            let (outcome, reason) = match status {
                402 => (
                    Outcome::Payment,
                    "the site asks crawlers to pay".to_string(),
                ),
                404 | 410 if out.was_saved(&e.url) => {
                    rec.change = Some(Change::Gone);
                    s.gone += 1;
                    (
                        Outcome::Failed,
                        format!("HTTP {status}: gone since the last crawl"),
                    )
                }
                _ if facts.refusal.is_some() => (
                    Outcome::Blocked,
                    facts
                        .refusal
                        .as_ref()
                        .map(ToString::to_string)
                        .unwrap_or_default(),
                ),
                _ => (Outcome::Failed, format!("HTTP {status}")),
            };
            rec.outcome = Some(outcome);
            rec.reason = Some(reason);
            match outcome {
                Outcome::Failed if rec.change.is_none() => s.failed += 1,
                Outcome::Failed => {}
                other => skip(&mut s, other.as_str()),
            }
            write(out, &rec)?;
            if page_start {
                return Err(CrawlError::Start(start_failed(
                    &e.url,
                    rec.reason.as_deref().unwrap_or_default(),
                    outcome,
                )));
            }
            continue;
        }
        // Where the page ended up decides what it is.
        let final_url = Url::parse(&facts.url).unwrap_or_else(|_| url.clone());
        if c.scope.fit(&final_url) != Fit::In {
            rec.outcome = Some(Outcome::Outside);
            rec.reason = Some("redirected outside the crawl".into());
            skip(&mut s, "outside");
            write(out, &rec)?;
            continue;
        }
        let final_key = scope::key(&final_url);
        if final_key != scope::key(&url) && !c.seen.insert(final_key.clone()) {
            rec.outcome = Some(Outcome::Duplicate);
            rec.duplicate_of = Some(final_url.to_string());
            s.duplicates += 1;
            write(out, &rec)?;
            continue;
        }
        if let Some(canon) = facts.canonical.as_deref().and_then(|c| Url::parse(c).ok())
            && c.scope.fit(&canon) == Fit::In
            && scope::key(&canon) != final_key
        {
            rec.canonical = Some(canon.to_string());
            if c.saved.contains(&scope::key(&canon)) {
                rec.outcome = Some(Outcome::Duplicate);
                rec.duplicate_of = Some(canon.to_string());
                s.duplicates += 1;
                write(out, &rec)?;
                continue;
            }
            // The canonical URL is this page: not visited again.
            c.seen.insert(scope::key(&canon));
        }
        // Links are followed whatever happens to the page's content below.
        let mut found = 0;
        for l in &facts.links {
            if let Ok(u) = Url::parse(l) {
                match c.scope.fit(&u) {
                    Fit::Outside => {
                        c.outside.insert(scope::key(&u));
                    }
                    Fit::Excluded => {
                        if c.seen.insert(scope::key(&u)) {
                            skip(&mut s, "excluded");
                        }
                    }
                    Fit::In => {
                        found += 1;
                        c.link(&u, &e);
                    }
                }
            }
        }
        rec.links = Some(found);
        rec.title = Some(facts.title.clone()).filter(|t| !t.is_empty());
        let usage = [facts.usage.as_deref(), robots.usage(url.path())];
        if !page_start
            && pageon_net::aipref::disallows(
                usage.into_iter().flatten(),
                pageon_net::aipref::AI_USE,
            )
        {
            rec.outcome = Some(Outcome::ContentUsage);
            rec.reason = Some("the site's Content-Usage says ai-use=n".into());
            skip(&mut s, "content_usage");
            write(out, &rec)?;
        } else {
            let h = hash(facts.markdown.as_bytes());
            rec.hash = Some(h.clone());
            rec.tokens = Some(facts.tokens);
            if let Some(earlier) = c.hashes.get(&h) {
                rec.outcome = Some(Outcome::Duplicate);
                rec.duplicate_of = Some(earlier.clone());
                s.duplicates += 1;
            } else {
                c.hashes.insert(h.clone(), facts.url.clone());
                let change = out.change(&e.url, &h);
                let file = out
                    .save(&e.url, &facts.title, &facts.markdown, &h, facts.tokens)
                    .map_err(CrawlError::Refused)?;
                rec.outcome = Some(Outcome::Saved);
                rec.file = Some(file);
                c.saved.insert(final_key.clone());
                if let Some(canon) = rec.canonical.as_deref().and_then(|u| Url::parse(u).ok()) {
                    c.saved.insert(scope::key(&canon));
                }
                rec.change = Some(change);
                s.saved += 1;
                match change {
                    Change::New => s.new += 1,
                    Change::Same => s.same += 1,
                    Change::Changed => s.changed += 1,
                    Change::Gone => {}
                }
            }
            write(out, &rec)?;
        }
        if page_start && !discovered {
            discovered = true;
            c.discover();
        }
    }
    if let Some(u) = last.take() {
        progress(&c.progress(&s, &u));
    }
    if !c.outside.is_empty() {
        s.skipped.insert("outside".into(), c.outside.len());
    }
    if c.deeper > 0 {
        s.skipped.insert("depth".into(), c.deeper);
    }
    if !c.frontier.is_empty() {
        s.skipped.insert("unvisited".into(), c.frontier.len());
    }
    s.stopped.truncate(MAX_LIST);
    s.guidance = guidance(&s);
    s.seconds = clock.ms() / 1000;
    let json = serde_json::to_value(&s).unwrap_or_default();
    out.finish(&json).map_err(CrawlError::Refused)?;
    Ok(s)
}

/// Why the start page failed, with the ways forward a refusal has.
fn start_failed(url: &str, reason: &str, outcome: Outcome) -> String {
    let mut m = format!("{url}: {reason}");
    let hint = match outcome {
        Outcome::Robots => {
            "robots.txt always applies to crawls; open single pages with `pageon fetch`"
        }
        Outcome::Blocked => {
            "the site refuses crawlers: sign crawls (`pageon identity new --crawler`), ask the site to allow pageon-crawler, or read the pages you need with `pageon fetch`"
        }
        Outcome::Payment => "the site charges crawlers; pageon never pays",
        Outcome::Unsupported => "the start URL is not a page pageon reads",
        _ => "check the URL, or retry later",
    };
    m.push_str("\n  ");
    m.push_str(hint);
    m
}

fn cache_name(c: CacheUse) -> &'static str {
    match c {
        CacheUse::Network => "network",
        CacheUse::Fresh => "fresh",
        CacheUse::Revalidated => "revalidated",
    }
}

/// Ways forward when the site refused (FR-021): never around the refusal, always with the site.
fn guidance(s: &Summary) -> Vec<String> {
    let n = |k: &str| s.skipped.get(k).copied().unwrap_or(0);
    let mut g = Vec::new();
    if n("blocked") > 0 || !s.stopped.is_empty() {
        g.push(
            "sign crawls so the site can verify pageon's crawler: `pageon identity new --crawler --agent https://…`, then --identity FILE"
                .into(),
        );
        g.push(
            "ask the site to allow `User-agent: pageon-crawler` in robots.txt or its bot settings"
                .into(),
        );
        g.push(
            "for pages you choose yourself, use `pageon fetch` or a session; a person can take over a challenge (browser_takeover)"
                .into(),
        );
    }
    if n("robots") > 0 {
        g.push("robots.txt disallows some pages for pageon-crawler; crawls always respect it (the site can add an Allow rule for pageon-crawler)".into());
    }
    if n("payment") > 0 {
        g.push("the site charges crawlers (see price in the manifest); pageon never pays".into());
    }
    if n("content_usage") > 0 {
        g.push("the site's Content-Usage says ai-use=n: those pages were not saved".into());
    }
    g
}

/// The crawl's working state.
struct Crawl<'a> {
    env: &'a dyn Env,
    scope: &'a Scope,
    robots: &'a pageon_net::Robots,
    hints: &'a pageon_net::robots::CrawlHints,
    reach: &'a discover::Reach,
    o: &'a CrawlOptions,
    /// Keys of URLs queued or visited, and their aliases.
    seen: HashSet<String>,
    /// Content hash → the URL saved with it.
    hashes: HashMap<String, String>,
    /// Keys of saved pages.
    saved: HashSet<String>,
    frontier: VecDeque<Entry>,
    outside: HashSet<String>,
    deeper: usize,
    stopped: bool,
}

impl Crawl<'_> {
    fn progress<'u>(&self, s: &Summary, url: &'u str) -> Progress<'u> {
        Progress {
            saved: s.saved,
            same: s.same,
            queued: self.frontier.len(),
            skipped: s.skipped.values().sum::<usize>() + self.outside.len(),
            failed: s.failed,
            url,
        }
    }

    /// Queues `entry` unless its key was seen or the frontier is full.
    fn push(&mut self, entry: Entry) {
        let Ok(u) = Url::parse(&entry.url) else {
            return;
        };
        if self.frontier.len() < MAX_FRONTIER && self.seen.insert(scope::key(&u)) {
            let mut entry = entry;
            entry.url = strip_tracking(&u);
            self.frontier.push_back(entry);
        }
    }

    /// Queues a link found on `from`'s page.
    fn link(&mut self, u: &Url, from: &Entry) {
        if from.depth >= self.o.depth {
            if !self.seen.contains(&scope::key(u)) {
                self.deeper += 1;
                self.seen.insert(scope::key(u));
            }
            return;
        }
        self.push(Entry {
            url: u.to_string(),
            depth: from.depth + 1,
            found: "link",
            parent: Some(from.url.clone()),
        });
    }

    /// `llms.txt`, then sitemaps, queued after the start page.
    fn discover(&mut self) {
        let llms = discover::llms(self.env, self.scope, self.robots, self.reach);
        let maps = discover::sitemaps(self.env, self.scope, self.robots, self.hints, self.reach);
        for (found, urls) in [("llms", llms), ("sitemap", maps)] {
            for url in urls {
                self.push(Entry {
                    url,
                    depth: 1,
                    found,
                    parent: None,
                });
            }
        }
    }

    /// Loads one page with pacing, retries and `auto` scripts.
    fn load(
        &mut self,
        host: &mut Host,
        pages: &mut dyn Pages,
        url: &Url,
        clock: &Clock,
        stop: &AtomicBool,
    ) -> Result<CrawlFacts, (Outcome, String)> {
        let options = |scripts: bool| LoadOptions {
            scripts,
            robots: true,
            prefer_markdown: true,
            ..self.o.load.clone()
        };
        let first = self.o.scripts == Scripts::On;
        let mut facts = self.attempt(host, pages, url, options(first), clock, stop)?;
        if self.o.scripts == Scripts::Auto
            && facts.scripted
            && facts.tokens < THIN
            && (200..300).contains(&facts.status)
            && host.stopped().is_none()
        {
            facts = self.attempt(host, pages, url, options(true), clock, stop)?;
        }
        Ok(facts)
    }

    /// One load, retried: `429`/`503` once, other server errors and network failures twice.
    fn attempt(
        &mut self,
        host: &mut Host,
        pages: &mut dyn Pages,
        url: &Url,
        options: LoadOptions,
        clock: &Clock,
        stop: &AtomicBool,
    ) -> Result<CrawlFacts, (Outcome, String)> {
        let (mut busy, mut failed) = (0, 0);
        loop {
            if let Some(why) = host.stopped() {
                return Err((Outcome::Blocked, format!("host given up: {why}")));
            }
            wait(host.wait(clock.ms()), stop);
            if stop.load(Ordering::Relaxed) {
                return Err((Outcome::Unvisited, "interrupted".into()));
            }
            let began = clock.ms();
            let r = pages.load(url.as_str(), options.clone());
            let now = clock.ms();
            let latency = now - began;
            match r {
                Ok(f) => {
                    let challenge = f
                        .refusal
                        .as_ref()
                        .is_some_and(|r| r.kind == pageon_net::RefusalKind::Challenge);
                    let answer = match f.status {
                        _ if challenge => Answer::Challenge,
                        402 => Answer::Payment,
                        429 | 503 => Answer::Busy(f.refusal.as_ref().and_then(|r| r.retry_after)),
                        500..=599 => Answer::Failed,
                        _ => Answer::Ok,
                    };
                    host.record(now, latency, answer);
                    let retry = match answer {
                        Answer::Busy(_) => {
                            busy += 1;
                            busy <= 1
                        }
                        Answer::Failed => {
                            failed += 1;
                            failed <= 2
                        }
                        _ => false,
                    };
                    if !retry || host.stopped().is_some() {
                        return Ok(f);
                    }
                }
                Err(e) => {
                    let robots = matches!(&e, LoadError::Blocked { reason, .. } if reason.contains("robots.txt"));
                    if robots {
                        host.record(now, latency, Answer::Ok);
                        return Err((Outcome::Robots, e.to_string()));
                    }
                    match &e {
                        LoadError::Network(_) | LoadError::Timeout(_) | LoadError::Tls(_) => {
                            host.record(now, latency, Answer::Failed);
                            failed += 1;
                            if failed > 2 || host.stopped().is_some() {
                                return Err((Outcome::Failed, e.to_string()));
                            }
                        }
                        LoadError::UnsupportedContentType(_) | LoadError::TooLarge(_) => {
                            host.record(now, latency, Answer::Ok);
                            return Err((Outcome::Unsupported, e.to_string()));
                        }
                        LoadError::Blocked { .. } => {
                            host.record(now, latency, Answer::Ok);
                            return Err((Outcome::Blocked, e.to_string()));
                        }
                        _ => {
                            host.record(now, latency, Answer::Ok);
                            return Err((Outcome::Failed, e.to_string()));
                        }
                    }
                }
            }
        }
    }
}

/// `u` without tracking parameters (the request is made without them).
fn strip_tracking(u: &Url) -> String {
    let Some(q) = u.query() else {
        return u.to_string();
    };
    let kept: Vec<&str> = q
        .split('&')
        .filter(|p| !scope::is_tracking(p.split('=').next().unwrap_or_default()))
        .collect();
    let mut u = u.clone();
    u.set_fragment(None);
    let joined = kept.join("&");
    u.set_query(Some(joined.as_str()).filter(|q| !q.is_empty()));
    u.to_string()
}

/// Sleeps `ms`, waking early when `stop` is set.
fn wait(ms: u64, stop: &AtomicBool) {
    let mut left = ms;
    while left > 0 && !stop.load(Ordering::Relaxed) {
        let step = left.min(100);
        std::thread::sleep(Duration::from_millis(step));
        left -= step;
    }
}
