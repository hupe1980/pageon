//! `pageon crawl`: the command around [`pageon::crawl`].

use std::io::IsTerminal as _;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use pageon::crawl::{CrawlError, CrawlOptions, Progress, Scripts, Summary};

/// Set by the first Ctrl-C: the crawl finishes the current page and ends `interrupted`.
static STOP: AtomicBool = AtomicBool::new(false);

/// What `pageon crawl` was asked.
pub struct Ask {
    pub target: String,
    pub out: Option<PathBuf>,
    pub replace: bool,
    pub limit: usize,
    pub depth: u32,
    pub time: Duration,
    pub prefix: Option<String>,
    pub exclude: Vec<String>,
    pub scripts: Scripts,
    pub map: bool,
    pub query: Option<String>,
    pub external: bool,
    pub warc: bool,
    pub extract: Option<serde_json::Value>,
    pub hidden: bool,
    pub json: bool,
    pub sandbox: bool,
    /// Respect robots.txt (off only for an explicit `--robots ignore`).
    pub robots: bool,
}

/// `10m`, `90s`, `2h`, `1h30m` or seconds.
pub fn parse_duration(s: &str) -> Result<Duration, String> {
    let bad = || format!("{s:?}: give a duration such as 90s, 10m or 2h");
    if let Ok(n) = s.parse::<u64>() {
        return Ok(Duration::from_secs(n));
    }
    let mut total = 0u64;
    let mut num = String::new();
    for c in s.chars() {
        if c.is_ascii_digit() {
            num.push(c);
            continue;
        }
        let n: u64 = num.parse().map_err(|_| bad())?;
        num.clear();
        total += n * match c {
            's' => 1,
            'm' => 60,
            'h' => 3600,
            _ => return Err(bad()),
        };
    }
    if !num.is_empty() {
        return Err(bad());
    }
    Ok(Duration::from_secs(total))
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

#[cfg(unix)]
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

#[cfg(not(unix))]
fn on_interrupt() {}

/// Runs the crawl; prints progress on stderr and the summary on stdout.
pub fn run(ask: Ask, config: &pageon::Config, load: pageon::LoadOptions) -> ExitCode {
    let out = ask.out.clone().unwrap_or_else(|| default_out(&ask.target));
    let options = CrawlOptions {
        start: ask.target.clone(),
        prefix: ask.prefix,
        exclude: ask.exclude,
        limit: ask.limit,
        depth: ask.depth,
        time: ask.time,
        scripts: ask.scripts,
        out: out.clone(),
        replace: ask.replace,
        map: ask.map,
        load,
        robots: ask.robots,
        query: ask.query,
        external: ask.external,
        warc: ask.warc,
        extract: ask.extract,
        hidden: ask.hidden,
    };
    on_interrupt();
    let tty = std::io::stderr().is_terminal() && !ask.json;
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
    let sandbox = ask.sandbox.then(pageon::SandboxOptions::default);
    let r = pageon::crawl::crawl(config, &options, sandbox, &mut progress, &STOP);
    if tty {
        eprint!("\r\x1b[2K");
    }
    match r {
        Ok(s) => {
            print_summary(&s, ask.map, ask.json);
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
    fn durations_and_default_out() {
        assert_eq!(parse_duration("90"), Ok(Duration::from_secs(90)));
        assert_eq!(parse_duration("10m"), Ok(Duration::from_secs(600)));
        assert_eq!(parse_duration("1h30m"), Ok(Duration::from_secs(5400)));
        assert!(parse_duration("10x").is_err());
        assert!(parse_duration("m").is_err());
        assert!(parse_duration("10m5").is_err());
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
