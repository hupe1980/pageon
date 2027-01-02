//! Polite site crawls (`pageon crawl`, MCP `browser_crawl`, Python `Browser.crawl`): one
//! origin under a path prefix, read into Markdown files, an index and a JSONL manifest.
//!
//! Polite by default: robots.txt for `pageon-crawler` (else `pageon`, else `*`) before every
//! request unless the operator turns it off, one page request at a time, a per-host delay of at least 0.5 s
//! (`Crawl-delay`, twice the latency), `Retry-After` and back-off, and a host given up after
//! five failures in a row, three payment requests or a bot challenge. Crawls identify as
//! `pageon-crawler` and sign only with a crawler identity. Pages load in the sandbox with the
//! session's policy, and every write a page script tries is held, never sent.

pub mod discover;
pub mod facts;
pub mod output;
pub mod pace;
pub mod rank;
pub mod scope;
pub mod warc;

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use pageon_env::Env;
use serde::{Deserialize, Serialize};
use url::Url;

pub use facts::{CacheUse, CrawlFacts, CrawlRead};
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

/// A saved page of a query crawl: URL, file, title and its Markdown's counts.
type Scored = (String, String, String, rank::Counts);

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
    /// Only list URLs, write nothing: the start page's links (loaded once) and its
    /// same-origin frames', then those `llms.txt` and sitemaps name.
    pub map: bool,
    /// Load options: private network and loopback come from the session; Markdown preference
    /// is always on.
    pub load: LoadOptions,
    /// Respect robots.txt (rules, `Crawl-delay`, its sitemaps). On by default; the operator may
    /// turn it off (`--robots ignore`), an agent cannot.
    pub robots: bool,
    /// Visit the URLs most relevant to this query first (BM25 over link texts, `llms.txt`
    /// descriptions and URL words) and order the index by relevance.
    pub query: Option<String>,
    /// Also save the pages on other sites that in-scope pages link to: one hop, each site's
    /// own robots.txt and pacing, their links never followed.
    pub external: bool,
    /// Archive every exchange as WARC/1.1 under `<out>/warc/`.
    pub warc: bool,
    /// Extract records from every saved page with this schema (see [`crate::data::Schema`])
    /// into `<out>/data.jsonl`.
    pub extract: Option<serde_json::Value>,
    /// The saved Markdown goes on with what a page hides (see
    /// [`crate::MarkdownOptions::hidden`]).
    pub hidden: bool,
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
            robots: true,
            query: None,
            external: false,
            warc: false,
            extract: None,
            hidden: false,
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
    /// The session's requests are used up.
    Requests,
    /// The session's bytes are used up.
    Bytes,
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
            Self::Requests => "session request limit",
            Self::Bytes => "session byte limit",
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
    /// Saved pages from other sites (`--external`).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub external: usize,
    /// The saved pages that match the query best, best first (at most 10).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub top: Vec<Top>,
    /// The archive (`--warc`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warc: Option<String>,
    /// Archiving stopped at its size limit.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub warc_full: bool,
    /// Records written to `data.jsonl` (`--extract`).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub records: usize,
    /// `data.jsonl` (`--extract`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<String>,
}

/// A saved page that matches the query.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Top {
    /// The page.
    pub url: String,
    /// Its file, relative to the crawl directory.
    pub file: String,
    /// Its title, on one line, at most 100 characters.
    pub title: String,
    /// BM25 of the query against the page's Markdown, among the saved pages.
    pub score: f64,
}

#[allow(clippy::trivially_copy_pass_by_ref)] // serde's skip_serializing_if signature
fn is_zero(n: &usize) -> bool {
    *n == 0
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
    /// Loads `url` and reads its crawl facts and what `read` asks for.
    fn load(
        &mut self,
        url: &str,
        options: LoadOptions,
        read: &CrawlRead,
    ) -> Result<CrawlFacts, LoadError>;

    /// Sends a request of the crawl itself: robots.txt, `llms.txt`, a sitemap.
    fn fetch(
        &mut self,
        req: &pageon_env::Request,
    ) -> Result<pageon_env::Response, pageon_env::NetError>;

    /// Whom the requests present.
    fn profile(&self) -> crate::Profile;

    /// Which limit of the session no page can load past any more.
    fn used_up(&self) -> Option<Ended> {
        None
    }
}

impl<E: Env> Pages for crate::Sandbox<E> {
    fn load(
        &mut self,
        url: &str,
        options: LoadOptions,
        read: &CrawlRead,
    ) -> Result<CrawlFacts, LoadError> {
        // A page that broke its process does not end the crawl.
        self.restart()
            .map_err(|e| LoadError::Sandbox(e.to_string()))?;
        let mut tab = self.open(url, options)?;
        tab.crawl_facts(read)
            .map_err(|e| LoadError::Sandbox(e.to_string()))
    }

    fn fetch(
        &mut self,
        req: &pageon_env::Request,
    ) -> Result<pageon_env::Response, pageon_env::NetError> {
        Self::fetch(self, req)
    }

    fn profile(&self) -> crate::Profile {
        self.env().profile()
    }

    fn used_up(&self) -> Option<Ended> {
        match self.stop_report()?.kind {
            crate::StopKind::RequestLimit => Some(Ended::Requests),
            crate::StopKind::PayloadLimit => Some(Ended::Bytes),
            _ => None,
        }
    }
}

impl<E: Env> Pages for crate::Session<E> {
    fn load(
        &mut self,
        url: &str,
        options: LoadOptions,
        read: &CrawlRead,
    ) -> Result<CrawlFacts, LoadError> {
        Ok(self.open(url, options)?.crawl_facts(read))
    }

    fn fetch(
        &mut self,
        req: &pageon_env::Request,
    ) -> Result<pageon_env::Response, pageon_env::NetError> {
        self.env().fetch(req)
    }

    fn profile(&self) -> crate::Profile {
        self.env().profile()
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
/// `crawler` (a Chrome profile is refused) and every write a page tries is held.
/// Pages load in a sandbox started with `sandbox`, or in this process with `None`.
pub fn crawl(
    config: &crate::Config,
    options: &CrawlOptions,
    sandbox: Option<crate::SandboxOptions>,
    progress: &mut dyn FnMut(&Progress<'_>),
    stop: &AtomicBool,
) -> Result<Summary, CrawlError> {
    crawl_within(
        config,
        options,
        sandbox,
        &mut Purse::default(),
        progress,
        stop,
    )
}

/// What a session has left for a crawl (`None`: no limit), and what the crawl used of it.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Purse {
    pub(crate) requests: Option<usize>,
    pub(crate) payload_bytes: Option<usize>,
    pub(crate) used: (usize, usize),
}

/// As [`crawl`], for a session: the crawl may use what the session has left.
pub(crate) fn crawl_within(
    config: &crate::Config,
    options: &CrawlOptions,
    sandbox: Option<crate::SandboxOptions>,
    purse: &mut Purse,
    progress: &mut dyn FnMut(&Progress<'_>),
    stop: &AtomicBool,
) -> Result<Summary, CrawlError> {
    if matches!(config.selected_profile(), crate::Profile::Chrome(_)) {
        return Err(CrawlError::Refused(
            "a crawl identifies as pageon's crawler: drop --profile chrome".into(),
        ));
    }
    if options.warc && options.map {
        return Err(CrawlError::Refused(
            "--warc archives what a crawl saves; --map saves no pages: drop one".into(),
        ));
    }
    let config = config
        .clone()
        .profile(crate::Profile::Crawler)
        .hold_writes(true);
    let archive = options.warc.then(|| {
        warc::Archive::new(
            &options.out.join("warc"),
            warc::MAX_ARCHIVE_BYTES,
            options.robots,
        )
    });
    let a = archive.as_deref();
    let r = config.run_crawl(archive.clone(), |env| match sandbox {
        Some(opts) => {
            // A crawl never looks ahead: its content process may not fork.
            let opts = crate::SandboxOptions {
                lookahead: false,
                ..opts
            };
            let mut sb = crate::Sandbox::new(env, opts)
                .map_err(|e| CrawlError::Start(format!("the sandbox did not start: {e}")))?;
            if let Some(max) = purse.requests {
                sb.limit_requests(max);
            }
            if let Some(max) = purse.payload_bytes {
                sb.limit_payload_bytes(max);
            }
            let done = run(&mut sb, options, a, progress, stop);
            purse.used = (sb.requests_used(), sb.payload_bytes_used());
            done
        }
        None => run(&mut crate::Session::new(env), options, a, progress, stop),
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
    /// The words that name it: link text, `llms.txt` description (the URL's are added).
    text: String,
    /// Its query counts (a query crawl).
    counts: rank::Counts,
}

impl Entry {
    fn new(url: String, depth: u32, found: &'static str, parent: Option<String>) -> Self {
        Self {
            url,
            depth,
            found,
            parent,
            text: String::new(),
            counts: rank::Counts::default(),
        }
    }

    fn external(&self) -> bool {
        self.found == "external"
    }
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

/// The crawl loop over `pages` (policy-wrapped, crawler profile).
pub fn run(
    pages: &mut dyn Pages,
    o: &CrawlOptions,
    archive: Option<&warc::Archive>,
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
    if matches!(pages.profile(), crate::Profile::Chrome(_)) {
        return refused("a crawl identifies as pageon's crawler, not as a browser".into());
    }
    let query = o
        .query
        .as_deref()
        .map(rank::Query::parse)
        .transpose()
        .map_err(CrawlError::Refused)?;
    if let Some(schema) = &o.extract {
        crate::data::Schema::parse(schema)
            .map_err(|e| CrawlError::Refused(format!("schema refused: {e}")))?;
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
    let obey = o.robots;
    let rules = |pages: &mut dyn Pages,
                 origin: &str|
     -> Result<(pageon_net::Robots, pageon_net::robots::CrawlHints), String> {
        if obey {
            discover::robots(pages, origin, tokens, &reach)
        } else {
            Ok((
                pageon_net::Robots::AllowAll,
                pageon_net::robots::CrawlHints::default(),
            ))
        }
    };
    let (robots, hints) = rules(pages, scope.origin())
        .map_err(|why| CrawlError::Policy(format!("{}: {why}", scope.origin())))?;
    if let Some(ended) = pages.used_up() {
        return Err(used_up(&start, ended));
    }
    if let Some(why) = discover::disallowed(&robots, &start) {
        return Err(CrawlError::Start(format!(
            "{start}: {why}\n  {ROBOTS_HINT}"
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
        query,
        stats: rank::Stats::default(),
    };
    c.push(Entry::new(start.to_string(), 0, "start", None));

    if o.map {
        // The start page's links and its same-origin frames', loaded like any crawled page
        // (robots, pacing, identity, scripts); then llms.txt and sitemaps.
        let from = Entry::new(start.to_string(), 0, "start", None);
        match c.load(&mut host, pages, &start, &clock, stop) {
            Ok(facts) => {
                for l in &facts.links {
                    if let Ok(u) = Url::parse(&l.url)
                        && c.scope.fit(&u) == Fit::In
                    {
                        c.link(&u, &l.text, "link", &from);
                    }
                }
            }
            Err((outcome, reason)) => {
                return Err(CrawlError::Start(start_failed(
                    start.as_str(),
                    &reason,
                    outcome,
                )));
            }
        }
        c.discover(pages);
        let mut found: Vec<(f64, usize, &Entry)> = c
            .frontier
            .iter()
            .enumerate()
            .map(|(i, e)| (c.score(e), i, e))
            .collect();
        // Best match first; the start URL and breadth-first order otherwise.
        found.sort_by(|a, b| {
            let start = |e: &Entry| e.depth == 0;
            start(b.2)
                .cmp(&start(a.2))
                .then(b.0.total_cmp(&a.0))
                .then(a.1.cmp(&b.1))
        });
        s.urls = found
            .into_iter()
            .take(o.limit)
            .map(|(_, _, e)| (e.found.to_string(), e.url.clone()))
            .collect();
        s.seconds = clock.ms() / 1000;
        s.ended = pages.used_up().unwrap_or_default();
        return Ok(s);
    }
    let Some(out) = out.as_mut() else {
        return refused("no output directory".into());
    };
    s.out = Some(o.out.display().to_string());
    s.manifest = Some(o.out.join("manifest.jsonl").display().to_string());
    s.index = Some(o.out.join("index.md").display().to_string());
    if o.extract.is_some() {
        s.data = Some(o.out.join("data.jsonl").display().to_string());
    }

    let mut discovered = false;
    let mut last: Option<String> = None;
    // Other sites (`--external`): robots rules (or why they are not reachable) and pacing.
    let mut sites: HashMap<String, Result<pageon_net::Robots, (Outcome, String)>> = HashMap::new();
    let mut hosts: HashMap<String, Host> = HashMap::new();
    let mut scored: Vec<Scored> = Vec::new();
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
        if let Some(ended) = pages.used_up() {
            s.ended = ended;
            break;
        }
        let Some(e) = c.next() else {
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
            score: c.query.as_ref().map(|_| rank::round(c.score(&e))),
            ..Record::default()
        };
        let external = e.external();
        let origin = scope::origin(&url);
        if external && !sites.contains_key(&origin) {
            // A site seen for the first time: its own robots.txt, its own pacing.
            let site = match rules(pages, &origin) {
                Err(why) => Err((Outcome::Blocked, format!("the session's policy: {why}"))),
                Ok((r, h)) => {
                    let local = url.host().is_some_and(|h| pageon_env::is_private_host(&h));
                    hosts.insert(origin.clone(), Host::new(local, h.crawl_delay));
                    Ok(r)
                }
            };
            sites.insert(origin.clone(), site);
        }
        let rules = if external {
            match sites.get(&origin) {
                Some(Ok(r)) => r,
                Some(Err((outcome, why))) => {
                    rec.outcome = Some(*outcome);
                    rec.reason = Some(why.clone());
                    skip(&mut s, outcome.as_str());
                    write(out, &rec)?;
                    continue;
                }
                None => &robots,
            }
        } else {
            &robots
        };
        if let Some(why) = discover::disallowed(rules, &url) {
            rec.outcome = Some(Outcome::Robots);
            rec.reason = Some(why);
            skip(&mut s, "robots");
            write(out, &rec)?;
            continue;
        }
        let page_start = e.depth == 0;
        let h = if external {
            match hosts.get_mut(&origin) {
                Some(h) => h,
                None => &mut host,
            }
        } else {
            &mut host
        };
        if external && let Some(why) = h.stopped() {
            rec.outcome = Some(Outcome::Blocked);
            rec.reason = Some(format!("host given up: {why}"));
            skip(&mut s, "blocked");
            write(out, &rec)?;
            continue;
        }
        let loaded = c.load(h, pages, &url, &clock, stop);
        if let Some(why) = h.stopped() {
            let line = format!("{origin}: {why}");
            if !s.stopped.contains(&line) {
                s.stopped.push(line);
            }
            if !external {
                c.stopped = true;
            }
        }
        if loaded.is_err()
            && !page_start
            && let Some(ended) = pages.used_up()
        {
            c.frontier.push_front(e);
            s.ended = ended;
            break;
        }
        let facts = match loaded {
            Err((outcome, reason)) => {
                if page_start {
                    if let Some(ended) = pages.used_up() {
                        return Err(used_up(&start, ended));
                    }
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
        let fits = if external {
            scope::origin(&final_url) == origin
        } else {
            c.scope.fit(&final_url) == Fit::In
        };
        if !fits {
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
            && !external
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
        // Links are followed whatever happens to the page's content below; an external page's
        // links never are (one hop).
        let mut found = 0;
        for l in facts.links.iter().filter(|_| !external) {
            if let Ok(u) = Url::parse(&l.url) {
                match c.scope.fit(&u) {
                    Fit::Outside if o.external && scope::origin(&u) != scope.origin() => {
                        c.link(&u, &l.text, "external", &e);
                    }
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
                        c.link(&u, &l.text, "link", &e);
                    }
                }
            }
        }
        if !external {
            rec.links = Some(found);
        }
        rec.title = Some(facts.title.clone()).filter(|t| !t.is_empty());
        rec.description.clone_from(&facts.description);
        let usage = [facts.usage.as_deref(), rules.usage(url.path())];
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
                    .save(
                        &e.url,
                        &facts.title,
                        facts.description.as_deref(),
                        &facts.markdown,
                        &h,
                        facts.tokens,
                    )
                    .map_err(CrawlError::Refused)?;
                // A list with `items`, else one record.
                if let Some(r) = facts.records.as_ref().map(|r| &r["records"]) {
                    let list = r.as_array().map_or(std::slice::from_ref(r), Vec::as_slice);
                    let n = out.records(&e.url, list).map_err(CrawlError::Refused)?;
                    rec.records = Some(n);
                    s.records += n;
                }
                rec.outcome = Some(Outcome::Saved);
                if let Some(q) = &c.query {
                    let counts = q.counts(&format!("{} {}", facts.title, facts.markdown));
                    scored.push((e.url.clone(), file.clone(), facts.title.clone(), counts));
                }
                if external {
                    s.external += 1;
                }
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
            c.discover(pages);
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
    // Relevance of the saved pages, among themselves: the index's order and the best matches.
    let mut order: Vec<(String, f64)> = Vec::new();
    if c.query.is_some() {
        let mut stats = rank::Stats::default();
        scored.iter().for_each(|(.., counts)| stats.add(counts));
        let mut ranked: Vec<(f64, &Scored)> =
            scored.iter().map(|p| (stats.score(&p.3), p)).collect();
        ranked.sort_by(|a, b| b.0.total_cmp(&a.0));
        order = ranked.iter().map(|(sc, p)| (p.1.clone(), *sc)).collect();
        s.top = ranked
            .iter()
            .filter(|(sc, _)| *sc > 0.0)
            .take(MAX_LIST)
            .map(|(sc, (url, file, title, _))| Top {
                url: url.clone(),
                file: file.clone(),
                title: output::one_line(title).chars().take(100).collect(),
                score: rank::round(*sc),
            })
            .collect();
    }
    if let Some(a) = archive {
        s.warc = a.path().map(|p| p.display().to_string());
        s.warc_full = a.full();
        if let Some(e) = a.error() {
            s.guidance.push(format!("the archive stopped: {e}"));
        }
    }
    s.guidance.splice(0..0, guidance(&s));
    s.seconds = clock.ms() / 1000;
    let json = serde_json::to_value(&s).unwrap_or_default();
    out.finish(&json, &order).map_err(CrawlError::Refused)?;
    Ok(s)
}

/// The way forward when robots.txt disallows pages.
const ROBOTS_HINT: &str = "the site can allow pageon-crawler in robots.txt; an operator may crawl anyway with `--robots ignore`";

/// Why the start page failed, with the ways forward a refusal has.
fn start_failed(url: &str, reason: &str, outcome: Outcome) -> String {
    let mut m = format!("{url}: {reason}");
    let hint = match outcome {
        Outcome::Robots => ROBOTS_HINT,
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

/// Ways forward when the site refused: never around the refusal, always with the site.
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
        g.push(format!(
            "robots.txt disallows some pages for pageon-crawler; {ROBOTS_HINT}"
        ));
    }
    if n("payment") > 0 {
        g.push("the site charges crawlers (see price in the manifest); pageon never pays".into());
    }
    if n("content_usage") > 0 {
        g.push("the site's Content-Usage says ai-use=n: those pages were not saved".into());
    }
    if s.warc_full {
        g.push(format!(
            "the archive reached {} GiB and stopped growing; crawl fewer pages (--limit) or with --scripts off for a complete archive",
            warc::MAX_ARCHIVE_BYTES >> 30
        ));
    }
    g
}

/// The session ended before the crawl had its first page.
fn used_up(start: &Url, ended: Ended) -> CrawlError {
    CrawlError::Start(format!(
        "{start}: the {} is reached; start a new session",
        ended.as_str()
    ))
}

/// The crawl's working state.
struct Crawl<'a> {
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
    /// The query of a query crawl, and the frontier's statistics for it.
    query: Option<rank::Query>,
    stats: rank::Stats,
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
            if let Some(q) = &self.query {
                entry.counts = q.counts(&format!("{} {}", entry.text, rank::url_text(&entry.url)));
                self.stats.add(&entry.counts);
            }
            entry.text = String::new();
            self.frontier.push_back(entry);
        }
    }

    /// The next URL to visit: the best match for the query (the earliest queued among equals),
    /// else the earliest queued (breadth first).
    fn next(&mut self) -> Option<Entry> {
        let i = match &self.query {
            None => 0,
            Some(_) => {
                let mut best = (0, f64::NEG_INFINITY);
                for (i, e) in self.frontier.iter().enumerate() {
                    let sc = self.stats.score(&e.counts);
                    if sc > best.1 {
                        best = (i, sc);
                    }
                }
                best.0
            }
        };
        let e = self.frontier.remove(i)?;
        if self.query.is_some() {
            self.stats.remove(&e.counts);
        }
        Some(e)
    }

    /// The score `e` is chosen with (it is in the frontier, or was just taken from it).
    fn score(&self, e: &Entry) -> f64 {
        if self.query.is_none() {
            return 0.0;
        }
        let mut stats = self.stats.clone();
        if !self.frontier.iter().any(|f| std::ptr::eq(f, e)) {
            stats.add(&e.counts);
        }
        stats.score(&e.counts)
    }

    /// Queues a link (`found`: `link` or `external`) with its text, found on `from`'s page.
    fn link(&mut self, u: &Url, text: &str, found: &'static str, from: &Entry) {
        if from.depth >= self.o.depth {
            if !self.seen.contains(&scope::key(u)) {
                self.deeper += 1;
                self.seen.insert(scope::key(u));
            }
            return;
        }
        let mut entry = Entry::new(u.to_string(), from.depth + 1, found, Some(from.url.clone()));
        entry.text = text.to_string();
        self.push(entry);
    }

    /// `llms.txt`, then sitemaps, queued after the start page.
    fn discover(&mut self, pages: &mut dyn Pages) {
        let llms = discover::llms(pages, self.scope, self.robots, self.reach);
        let maps = discover::sitemaps(pages, self.scope, self.robots, self.hints, self.reach);
        let maps = maps.into_iter().map(|u| (u, String::new())).collect();
        for (found, urls) in [("llms", llms), ("sitemap", maps)] {
            for (url, text) in urls {
                let mut entry = Entry::new(url, 1, found, None);
                entry.text = text;
                self.push(entry);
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
            robots: self.o.robots,
            prefer_markdown: true,
            service_workers: crate::ServiceWorkers::Off,
            ..self.o.load.clone()
        };
        let first = self.o.scripts == Scripts::On;
        let mut facts = self.attempt(host, pages, url, options(first), clock, stop)?;
        if self.o.scripts == Scripts::Auto
            && facts.scripted
            && crate::Budget::o200k(0).count(crate::markdown::visible(&facts.markdown)) < THIN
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
        let read = CrawlRead {
            extract: self.o.extract.clone(),
            hidden: self.o.hidden,
        };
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
            let r = pages.load(url.as_str(), options.clone(), &read);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_archive_is_named_in_the_guidance() {
        let s = Summary {
            warc_full: true,
            ..Summary::default()
        };
        assert!(
            guidance(&s)
                .iter()
                .any(|g| g.contains("archive reached 1 GiB")),
            "{:?}",
            guidance(&s)
        );
        assert!(guidance(&Summary::default()).is_empty());
    }
}
