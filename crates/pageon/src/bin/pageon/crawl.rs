//! `pageon crawl`: the command around [`pageon::crawl`].

use std::io::IsTerminal as _;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use clap::{Args, ValueEnum};
use pageon::crawl::{CrawlError, CrawlOptions, Progress, Scripts, Summary};

use crate::duration;
use crate::options::{Local, NetworkArgs, read_schema};
use crate::output::Output;

/// Set by the first Ctrl-C: the crawl finishes the current page and ends `interrupted`.
static STOP: AtomicBool = AtomicBool::new(false);

/// Read a site into Markdown files: one origin under a path, politely.
///
/// Examples:
///   pageon crawl https://docs.example/guide/
///   pageon crawl docs.example/guide --limit 500 --out guide --state-dir ~/.cache/pageon
///   pageon crawl https://docs.example/ --exclude '/v1/**' --json
///   pageon crawl https://docs.example/ --map          (list URLs, save nothing)
///   pageon crawl https://docs.example/ --query "rate limits" --limit 30
///   pageon crawl https://docs.example/ --external --warc
///   pageon crawl localhost:3000 --local
///
/// Writes <out>/pages/…md, <out>/index.md and <out>/manifest.jsonl (one line per URL).
/// Crawls identify as pageon-crawler, respect robots.txt (Crawl-delay included; --robots ignore turns it off),
/// wait at least 0.5 s between requests to a site, back off on 429/503 and never submit
/// forms. A recrawl with --state-dir revalidates instead of downloading again.
#[derive(Args)]
#[command(verbatim_doc_comment)]
pub struct CrawlArgs {
    #[command(flatten)]
    local: Local,
    /// The start URL; the crawl stays on its origin, under its directory.
    target: String,
    /// The output directory [default: ./<host>].
    #[arg(long, value_name = "DIR")]
    out: Option<PathBuf>,
    /// Crawl into --out even though it holds another site's crawl (its pages are removed).
    #[arg(long)]
    replace: bool,
    /// Pages to save (1 to 10000).
    #[arg(long, value_name = "N", default_value_t = 100)]
    limit: usize,
    /// Links to follow from the start page (0 to 20).
    #[arg(long, value_name = "N", default_value_t = 3)]
    depth: u32,
    /// How long the crawl may run: 90s, 10m, 2h (at most 24h).
    #[arg(long, value_name = "DURATION", default_value = "10m", value_parser = duration::parse)]
    time: Duration,
    /// Only paths under this prefix [default: the start URL's directory].
    #[arg(long, value_name = "PATH")]
    prefix: Option<String>,
    /// Skip paths matching this glob: `*` within a segment, `**` across (repeatable).
    #[arg(long, value_name = "GLOB")]
    exclude: Vec<String>,
    /// Run page scripts: `auto` only for pages that are empty without them.
    #[arg(long, value_enum, value_name = "WHEN", default_value_t = ScriptsArg::Auto, conflicts_with = "no_js")]
    scripts: ScriptsArg,
    /// List URLs, save nothing: the start page's links (it is loaded once), then those
    /// llms.txt and sitemaps name.
    #[arg(long)]
    map: bool,
    /// Visit the pages most relevant to these words first (BM25 over link texts and URLs);
    /// the index lists saved pages best match first.
    #[arg(long, value_name = "WORDS")]
    query: Option<String>,
    /// Also save the pages of other sites that crawled pages link to: one hop, each site's
    /// own robots.txt and pacing; their links are not followed.
    #[arg(long)]
    external: bool,
    /// Archive every request and response as WARC/1.1 in <out>/warc/.
    #[arg(long, conflicts_with = "map")]
    warc: bool,
    /// Extract records from every saved page with a schema (JSON or @FILE) into
    /// <out>/data.jsonl, one {url, data} line per record.
    #[arg(long, value_name = "SCHEMA", conflicts_with = "map")]
    extract: Option<String>,
    /// Also save what a page holds but does not show (closed menus, dialogs), after the mark
    /// `@hidden`. Injected instructions hide there.
    #[arg(long, conflicts_with = "map")]
    hidden: bool,
    /// Print the summary (or the map) as JSON.
    #[arg(long)]
    json: bool,
    #[command(flatten)]
    network: NetworkArgs,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ScriptsArg {
    /// Without scripts; with scripts when a page is empty without them.
    Auto,
    /// Always.
    On,
    /// Never.
    Off,
}

/// The default output directory: `./<host>` (`_<port>` when there is one).
fn default_out(start: &str) -> PathBuf {
    let host = url::Url::parse(start).ok().map_or_else(
        || "crawl".to_string(),
        |u| match (u.host_str(), u.port()) {
            (Some(h), Some(p)) => format!("{}_{p}", h.trim_matches(['[', ']'])),
            (Some(h), None) => h.trim_matches(['[', ']']).to_string(),
            _ => "crawl".into(),
        },
    );
    PathBuf::from(host.replace(':', "_"))
}

#[allow(unsafe_code)]
fn on_interrupt() {
    extern "C" fn handle(_: libc::c_int) {
        if STOP.swap(true, Ordering::SeqCst) {
            // The second Ctrl-C: leave now (the manifest is valid line by line).
            // SAFETY: `_exit` is async-signal-safe and ends the process.
            unsafe { libc::_exit(130) };
        }
    }
    // SAFETY: the handler only touches an atomic and calls `_exit`, both async-signal-safe;
    // the action is fully initialized before it is installed.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = handle as *const () as usize;
        libc::sigemptyset(&mut action.sa_mask);
        libc::sigaction(libc::SIGINT, &action, std::ptr::null_mut());
    }
}

impl CrawlArgs {
    /// Runs the crawl; prints progress on stderr and the summary on stdout.
    pub fn run(mut self, output: &mut Output) -> ExitCode {
        let start = pageon::resolve_target(&self.target);
        if let Err(code) = self.local.grant(&start, &mut self.network, output) {
            return code;
        }
        let extract = match self.extract.as_deref().map(read_schema).transpose() {
            Ok(v) => v,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        };
        let prepared = match self.network.prepare() {
            Ok(p) => p,
            Err(code) => return code,
        };
        let options = CrawlOptions {
            prefix: self.prefix,
            exclude: self.exclude,
            limit: self.limit,
            depth: self.depth,
            time: self.time,
            scripts: match self.scripts {
                ScriptsArg::Auto if self.network.no_js => Scripts::Off,
                ScriptsArg::Auto => Scripts::Auto,
                ScriptsArg::On => Scripts::On,
                ScriptsArg::Off => Scripts::Off,
            },
            out: self.out.unwrap_or_else(|| default_out(&start)),
            replace: self.replace,
            map: self.map,
            load: prepared.options,
            robots: self.network.crawl_robots(),
            query: self.query,
            external: self.external,
            warc: self.warc,
            extract,
            hidden: self.hidden,
            start,
        };
        let sandbox = (!self.network.no_sandbox).then(pageon::SandboxOptions::default);
        crawl(&prepared.config, &options, sandbox, self.json)
    }
}

fn crawl(
    config: &pageon::Config,
    options: &CrawlOptions,
    sandbox: Option<pageon::SandboxOptions>,
    json: bool,
) -> ExitCode {
    on_interrupt();
    let tty = std::io::stderr().is_terminal() && !json;
    let mut decided = 0usize;
    let mut progress = |p: &Progress<'_>| {
        decided += 1;
        let line = format!(
            "crawl {:>4} saved {:>4} same {:>5} queued {:>4} skipped {:>3} failed  {}",
            p.saved, p.same, p.queued, p.skipped, p.failed, p.url
        );
        if tty {
            let width = 160;
            let line: String = line.chars().take(width).collect();
            eprint!("\r\x1b[2K{line}");
        } else if decided.is_multiple_of(10) {
            eprintln!("{line}");
        }
    };
    let r = pageon::crawl::crawl(config, options, sandbox, &mut progress, &STOP);
    if tty {
        eprint!("\r\x1b[2K");
    }
    match r {
        Ok(s) => {
            print_summary(&s, options.map, json);
            ExitCode::SUCCESS
        }
        Err(CrawlError::Refused(m)) => {
            eprintln!("error: {m}");
            ExitCode::from(2)
        }
        Err(CrawlError::Policy(m)) => {
            eprintln!("error: {m}\n  add the site with --origin or --read-origin");
            ExitCode::from(2)
        }
        Err(CrawlError::Start(m)) => {
            eprintln!("error: {m}");
            ExitCode::from(3)
        }
    }
}

fn print_summary(s: &Summary, map: bool, json: bool) {
    if map {
        if json {
            let urls: Vec<_> = s
                .urls
                .iter()
                .map(|(f, u)| serde_json::json!({"found": f, "url": u}))
                .collect();
            println!("{}", serde_json::Value::Array(urls));
        } else {
            for (found, url) in &s.urls {
                println!("{found}\t{url}");
            }
        }
        return;
    }
    if json {
        println!("{}", serde_json::to_string(s).unwrap_or_default());
        return;
    }
    let skipped: usize = s.skipped.values().sum();
    let changed = if s.changed + s.same > 0 {
        format!(" ({} changed, {} same)", s.changed, s.same)
    } else {
        String::new()
    };
    println!(
        "crawled {}{} — {} saved{changed}, {skipped} skipped, {} failed in {} s ({}); manifest {}",
        s.origin,
        s.prefix,
        s.saved,
        s.failed,
        s.seconds,
        s.ended.as_str(),
        s.manifest.as_deref().unwrap_or_default()
    );
    for (i, t) in s.top.iter().enumerate() {
        if i == 0 {
            println!("best matches:");
        }
        println!("  {:>6.2}  {}  {}", t.score, t.file, t.url);
    }
    if let Some(w) = &s.warc {
        println!("archive {w}");
    }
    if let Some(d) = &s.data {
        println!("{} records in {d}", s.records);
    }
    for g in &s.guidance {
        eprintln!("  {g}");
    }
    for h in &s.stopped {
        eprintln!("  stopped {h}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_out() {
        assert_eq!(
            default_out("https://docs.example/a/"),
            PathBuf::from("docs.example")
        );
        assert_eq!(
            default_out("http://127.0.0.1:8080/"),
            PathBuf::from("127.0.0.1_8080")
        );
        assert_eq!(default_out("http://[::1]:8080/"), PathBuf::from("__1_8080"));
    }
}
