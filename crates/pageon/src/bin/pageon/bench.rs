//! `pageon bench`: how fast pageon opens pages, measured offline. A URL is recorded once into a
//! cache; every run replays it, so runs are reproducible and the network is not measured.
//! Cold runs are separate `pageon fetch` processes (caged, as users run them); warm runs open
//! the page again in one in-process session.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use clap::{Args, Parser};
use serde::{Deserialize, Serialize};

use crate::options::{SessionArgs, ViewBudget, local_options, local_origin};
use crate::output::{Output, fail};

/// Times in milliseconds over the runs.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct Times {
    pub p50: f64,
    pub p95: f64,
}

impl Times {
    fn summary(values: &mut Vec<f64>, keep: bool) -> Self {
        Self::of(if keep {
            values.clone()
        } else {
            std::mem::take(values)
        })
    }

    fn of(mut ms: Vec<f64>) -> Self {
        if ms.is_empty() {
            return Self::default();
        }
        ms.sort_by(f64::total_cmp);
        let n = ms.len();
        Self {
            p50: f64::midpoint(ms[(n - 1) / 2], ms[n / 2]),
            p95: ms[n - 1 - n / 20], // nearest rank
        }
    }
}

/// Only the fetch phase pairs wall time, CPU and peak RSS by index.
#[derive(Debug, Clone, Default, Serialize)]
struct Samples {
    first_view_ms: Vec<f64>,
    cpu_ms: Vec<f64>,
    peak_rss_bytes: Vec<u64>,
    cold_open_ms: Vec<f64>,
    warm_ms: Vec<f64>,
}

/// One page's results.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct Row {
    /// What was asked for: a URL or a recording.
    pub page: String,
    pub url: String,
    pub recording: String,
    #[serde(default)]
    pub recording_sha256: String,
    /// A `pageon fetch` process, start to the agent view printed.
    pub first_view_ms: Times,
    /// New CLI, session and content process through first observation. Excludes close.
    #[serde(default)]
    pub cold_open_ms: Times,
    /// Opening the page again in a session.
    pub warm_ms: Times,
    /// CPU (user and system) of a cold run, its cage included.
    pub cpu_ms: Times,
    /// The largest resident size of a cold run's processes.
    pub memory_mb: f64,
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    samples: Option<Samples>,
    /// Full layouts while loading (scripts reading sizes force them).
    pub layouts: u32,
    /// The agent view's size (o200k).
    pub tokens: usize,
    /// Every warm run gave the same layouts and tokens.
    pub steady: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// A whole run.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Report {
    pub pageon: String,
    pub os: String,
    pub arch: String,
    pub runs: u32,
    pub pages: Vec<Row>,
}

/// Measure first view, cold and warm opens, CPU time, peak RSS, layouts and tokens.
///
/// Examples:
///   pageon bench https://news.ycombinator.com https://github.com
///   pageon bench ep.json --runs 10            (a recording made with --record)
///   pageon bench https://example.com --json --samples > before.json
///   pageon bench https://example.com --against before.json
///   pageon bench localhost:3000 --local
///
/// A URL is recorded once (cached under ~/.cache/pageon/bench) and every run replays it
/// offline. Each fresh `pageon fetch` supplies first view, CPU time and peak RSS.
/// Cold opens start fresh sessions. Warm opens reuse one session after a warm-up.
#[derive(Args)]
#[command(verbatim_doc_comment)]
pub struct BenchArgs {
    /// Allow the target's loopback origin, including its port (plus any --origin and
    /// --read-origin).
    #[arg(long, conflicts_with = "options")]
    local: bool,
    /// Pages: URLs, or recordings made with --record.
    #[arg(required = true)]
    pages: Vec<String>,
    /// Runs per page.
    #[arg(long, default_value_t = 5, value_parser = clap::value_parser!(u32).range(1..=1000))]
    runs: u32,
    /// Record the URLs again instead of using the cached recordings.
    #[arg(long)]
    refresh: bool,
    /// Print the results as JSON.
    #[arg(long)]
    json: bool,
    /// Include individual measurements in the JSON report.
    #[arg(long, requires = "json")]
    samples: bool,
    /// Compare matching offline replays with an earlier JSON report.
    #[arg(long, value_name = "FILE", conflicts_with = "json")]
    against: Option<PathBuf>,
    /// Session options for every run, after `--` (as for `pageon fetch`).
    #[arg(last = true, value_name = "OPTIONS")]
    options: Vec<String>,
}

/// The options of `pageon fetch` alone, for warm runs in this process.
#[derive(Parser)]
struct Options {
    #[command(flatten)]
    _view: ViewBudget,
    #[command(flatten)]
    session: SessionArgs,
}

impl BenchArgs {
    pub fn run(self, output: &mut Output) -> ExitCode {
        let mut local = Vec::new();
        if self.local {
            for page in &self.pages {
                let target = pageon::resolve_target(page);
                match local_origin(&target, output) {
                    Ok(origin) => local.push((target, local_options(&origin))),
                    Err(code) => return code,
                }
            }
        }
        bench(&self, &local)
    }
}

/// Measures the pages; `local`: those of this machine, with what grants them.
fn bench(ask: &BenchArgs, local: &[(String, [String; 2])]) -> ExitCode {
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => {
            eprintln!("error: cannot find the pageon executable: {e}");
            return ExitCode::from(3);
        }
    };
    let before = match ask.against.as_deref().map(read_report).transpose() {
        Ok(b) => b,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    let runs = ask.runs.max(1);
    // Progress on a terminal only, on one line cleared at the end.
    let progress = std::io::IsTerminal::is_terminal(&std::io::stderr());
    let mut rows = Vec::new();
    for (i, page) in ask.pages.iter().enumerate() {
        if progress {
            eprint!("\r\x1b[2K{}/{} {page}", i + 1, ask.pages.len());
        }
        let (target, options) = local
            .get(i)
            .map_or((page.as_str(), ask.options.as_slice()), |(target, opts)| {
                (target.as_str(), opts.as_slice())
            });
        let mut row = measure(&exe, target, runs, ask.refresh, options, ask.samples);
        row.page.clone_from(page);
        rows.push(row);
    }
    if progress {
        eprint!("\r\x1b[2K");
    }
    let report = Report {
        pageon: env!("CARGO_PKG_VERSION").into(),
        os: std::env::consts::OS.into(),
        arch: std::env::consts::ARCH.into(),
        runs,
        pages: rows,
    };
    if ask.json {
        match serde_json::to_string_pretty(&report) {
            Ok(t) => println!("{t}"),
            Err(e) => {
                eprintln!("error: cannot write the report: {e}");
                return ExitCode::from(3);
            }
        }
    } else {
        print!("{}", render(&report, before.as_ref()));
    }
    if report.pages.iter().any(|r| r.error.is_some()) {
        ExitCode::from(3)
    } else {
        ExitCode::SUCCESS
    }
}

fn read_report(path: &Path) -> Result<Report, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| {
        format!(
            "{} is not a `pageon bench --json` report: {e}",
            path.display()
        )
    })
}

fn fingerprint(path: &Path) -> Result<String, String> {
    use sha2::Digest as _;
    use std::fmt::Write as _;
    use std::io::Read as _;
    let error = |e| format!("cannot fingerprint recording: {e}");
    let mut file = std::fs::File::open(path).map_err(error)?;
    let mut hash = sha2::Sha256::new();
    let mut buffer = [0; 8192];
    loop {
        let n = file.read(&mut buffer).map_err(error)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    let mut hex = String::with_capacity(64);
    for byte in hash.finalize() {
        let _ = write!(hex, "{byte:02x}");
    }
    Ok(hex)
}

fn measure(
    exe: &Path,
    page: &str,
    runs: u32,
    refresh: bool,
    options: &[String],
    keep: bool,
) -> Row {
    let mut row = Row {
        page: page.into(),
        ..Row::default()
    };
    let fail = |mut row: Row, e: String| {
        row.error = Some(e);
        row
    };
    let (url, recording) = match recording(exe, page, refresh, options) {
        Ok(r) => r,
        Err(e) => return fail(row, e),
    };
    row.url.clone_from(&url);
    row.recording = recording.display().to_string();
    row.recording_sha256 = match fingerprint(&recording) {
        Ok(digest) => digest,
        Err(e) => return fail(row, e),
    };
    let mut samples = Samples::default();
    for _ in 0..runs {
        match cold(exe, &url, &recording, options) {
            Ok(r) => {
                samples.first_view_ms.push(r.wall_ms);
                samples.cpu_ms.push(r.cpu_ms);
                samples.peak_rss_bytes.push(r.peak_bytes);
            }
            Err(e) => return fail(row, e),
        }
    }
    row.first_view_ms = Times::summary(&mut samples.first_view_ms, keep);
    match cold_opens(exe, &url, &recording, options, runs) {
        Ok(times) => samples.cold_open_ms = times,
        Err(e) => return fail(row, e),
    }
    row.cold_open_ms = Times::summary(&mut samples.cold_open_ms, keep);
    row.cpu_ms = Times::summary(&mut samples.cpu_ms, keep);
    let peak = samples
        .peak_rss_bytes
        .iter()
        .copied()
        .max()
        .unwrap_or_default();
    row.memory_mb = peak as f64 / (1024.0 * 1024.0);
    match warm(&url, &recording, runs, options) {
        Ok((ms, layouts, tokens, steady)) => {
            samples.warm_ms = ms;
            row.warm_ms = Times::summary(&mut samples.warm_ms, keep);
            row.layouts = layouts;
            row.tokens = tokens;
            row.steady = steady;
        }
        Err(e) => return fail(row, e),
    }
    match fingerprint(&recording) {
        Ok(digest) if digest == row.recording_sha256 => {
            row.samples = keep.then_some(samples);
            row
        }
        Ok(_) => fail(row, "recording changed during measurement".into()),
        Err(e) => fail(row, e),
    }
}

/// The page's URL and recording: the recording given, or the URL's in the cache (recorded now
/// when missing or with `--refresh`).
fn recording(
    exe: &Path,
    page: &str,
    refresh: bool,
    options: &[String],
) -> Result<(String, PathBuf), String> {
    let path = Path::new(page);
    if !page.contains("://") && path.is_file() {
        let log = pageon_env::Log::load(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let url = log
            .steps
            .first()
            .and_then(|step| step.input["open"]["url"].as_str())
            .ok_or_else(|| format!("{} does not start by opening a page", path.display()))?;
        return Ok((url.into(), path.to_path_buf()));
    }
    let resolved = pageon::resolve_target(page);
    let page = resolved.as_str();
    let dir = cache_dir().join("bench");
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let name = format!("{}.rec.json", pageon_env::fnv64(page));
    let file = dir.join(name);
    if refresh || !file.is_file() {
        // Recorded to a temporary file first: a failed recording leaves no cache entry, and
        // two benches never see each other's half-written file.
        let tmp = file.with_extension(format!("{}.tmp", std::process::id()));
        // The page goes after `--`: it is never read as an option.
        let out = Command::new(exe)
            .args(["fetch", "--dump", "ax", "--record"])
            .arg(&tmp)
            .args(options)
            .args(["--", page])
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| format!("cannot run pageon: {e}"))?;
        if !out.status.success() {
            let _ = std::fs::remove_file(&tmp);
            let why = String::from_utf8_lossy(&out.stderr);
            let why = why.lines().rfind(|l| !l.trim().is_empty()).unwrap_or("");
            return Err(format!("recording failed: {why}"));
        }
        std::fs::rename(&tmp, &file)
            .map_err(|e| format!("cannot keep the recording {}: {e}", file.display()))?;
    }
    Ok((page.into(), file))
}

fn cache_dir() -> PathBuf {
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(std::env::temp_dir)
        .join("pageon")
}

struct Cold {
    wall_ms: f64,
    cpu_ms: f64,
    peak_bytes: u64,
}

// Never connect to the operator's session, even on a failed open.
#[allow(clippy::disallowed_methods)]
fn cold_opens(
    exe: &Path,
    url: &str,
    recording: &Path,
    options: &[String],
    runs: u32,
) -> Result<Vec<f64>, String> {
    use std::os::unix::fs::PermissionsExt;
    let mut times = Vec::new();
    for _ in 0..runs {
        let dir = tempfile::Builder::new()
            .prefix("pg-")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in("/tmp")
            .map_err(|e| e.to_string())?;
        let command = || {
            let mut cmd = Command::new(exe);
            cmd.env("PAGEON_SESSIONS", dir.path())
                .env_remove("PAGEON_SESSION")
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            cmd
        };
        let start = std::time::Instant::now();
        let opened = command()
            .args(["open", "--replay"])
            .arg(recording)
            .args(options)
            .args(["--", url])
            .status();
        let ms = start.elapsed().as_secs_f64() * 1000.0;
        let closed = command().arg("close").status();
        if !opened.map_err(|e| e.to_string())?.success()
            || !closed.map_err(|e| e.to_string())?.success()
        {
            return Err("cold session replay failed to open or close".into());
        }
        times.push(ms);
    }
    Ok(times)
}

/// One cold run: a `pageon fetch` process replaying the page (caged, as users run it).
// A benchmark measures wall time on purpose.
#[allow(clippy::disallowed_methods)]
fn cold(exe: &Path, url: &str, recording: &Path, options: &[String]) -> Result<Cold, String> {
    let start = std::time::Instant::now();
    let child = Command::new(exe)
        .args(["fetch", "--dump", "ax", "--replay"])
        .arg(recording)
        .args(options)
        .args(["--", url])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("cannot run pageon: {e}"))?;
    let (status, usage) = wait(child.id())?;
    let wall_ms = start.elapsed().as_secs_f64() * 1000.0;
    if status != 0 {
        return Err(format!(
            "the replay failed (exit {status}); run `pageon replay {}` to see why",
            recording.display()
        ));
    }
    Ok(Cold {
        wall_ms,
        cpu_ms: usage.cpu_ms,
        peak_bytes: usage.peak_bytes,
    })
}

struct Usage {
    cpu_ms: f64,
    peak_bytes: u64,
}

/// Waits for a child; its exit status and what it used (with the processes it waited for: its
/// cage). Peak memory is the largest of those processes' resident sizes.
#[allow(unsafe_code)]
fn wait(pid: u32) -> Result<(i32, Usage), String> {
    let pid = libc::pid_t::try_from(pid).map_err(|_| "bad process id".to_string())?;
    let mut status: libc::c_int = 0;
    // SAFETY: an all-zero `rusage` is a valid value of the plain C struct.
    let mut ru: libc::rusage = unsafe { std::mem::zeroed() };
    loop {
        // SAFETY: `pid` is our own child, not waited for elsewhere; `status` and `ru` are valid
        // writable locations for the call's duration.
        let r = unsafe { libc::wait4(pid, &raw mut status, 0, &raw mut ru) };
        if r == pid {
            break;
        }
        let e = std::io::Error::last_os_error();
        if e.kind() != std::io::ErrorKind::Interrupted {
            return Err(format!("cannot wait for pageon: {e}"));
        }
    }
    let ms = |t: libc::timeval| t.tv_sec as f64 * 1000.0 + t.tv_usec as f64 / 1000.0;
    // Linux reports the peak in KiB, macOS in bytes.
    let unit: u64 = if cfg!(target_os = "macos") { 1 } else { 1024 };
    let code = if libc::WIFEXITED(status) {
        libc::WEXITSTATUS(status)
    } else {
        -1
    };
    Ok((
        code,
        Usage {
            cpu_ms: ms(ru.ru_utime) + ms(ru.ru_stime),
            peak_bytes: u64::try_from(ru.ru_maxrss).unwrap_or(0) * unit,
        },
    ))
}

/// Warm runs: the page opened again in one in-process session, after a first open.
// A benchmark measures wall time on purpose.
#[allow(clippy::disallowed_methods)]
fn warm(
    url: &str,
    recording: &Path,
    runs: u32,
    options: &[String],
) -> Result<(Vec<f64>, u32, usize, bool), String> {
    let args = ["pageon", "--no-sandbox", "--replay"];
    let parsed = Options::try_parse_from(
        args.into_iter()
            .map(std::ffi::OsString::from)
            .chain([recording.into()])
            .chain(options.iter().map(std::ffi::OsString::from)),
    )
    .map_err(|e| e.to_string())?;
    let prepared = parsed
        .session
        .prepare(None)
        .map_err(|_| "bad options".to_string())?;
    let mut times = Vec::new();
    let mut seen: Option<(u32, usize)> = None;
    let mut steady = true;
    // A replay hands out its recorded clock and responses once: each open gets its own, in
    // this process (warm: the engine started, caches filled by the first open).
    for i in 0..=runs {
        let (ms, now) = prepared
            .run(false, |env| {
                let s = pageon::Session::new(env);
                let start = std::time::Instant::now();
                let mut tab = s
                    .open(url, prepared.options.clone().for_target(url))
                    .map_err(|e| fail(&e))?;
                let ms = start.elapsed().as_secs_f64() * 1000.0;
                let facts = tab.audit();
                Ok((ms, (facts.layouts, facts.view_tokens)))
            })
            .map_err(|_| format!("the page did not open from {}", recording.display()))?;
        steady &= seen.is_none_or(|s| s == now);
        seen = Some(now);
        if i > 0 {
            times.push(ms);
        }
    }
    let (layouts, tokens) = seen.unwrap_or_default();
    Ok((times, layouts, tokens, steady))
}

fn baseline<'a>(before: &'a Report, report: &Report, row: &Row) -> Result<&'a Row, &'static str> {
    if before.os != report.os || before.arch != report.arch {
        return Err("OS or architecture differs");
    }
    if before.runs != report.runs {
        return Err("run count differs");
    }
    let mut matching = before.pages.iter().filter(|b| b.page == row.page);
    let old = matching.next().ok_or("page absent from baseline")?;
    if matching.next().is_some() {
        return Err("duplicate baseline page");
    }
    if old.error.is_some() {
        return Err("baseline failed");
    }
    if !old.steady || !row.steady {
        return Err("layouts or token counts varied");
    }
    if old.recording_sha256.is_empty() {
        return Err("missing recording fingerprint, recreate baseline");
    }
    if old.url != row.url || old.recording_sha256 != row.recording_sha256 {
        return Err("recording changed");
    }
    Ok(old)
}

fn render(report: &Report, before: Option<&Report>) -> String {
    use std::fmt::Write as _;
    let unit = if report.runs == 1 { "run" } else { "runs" };
    let mut out = format!(
        "pageon {} · {} {} · {} {unit} · offline replays · times p50 · RSS max\n\n",
        report.pageon, report.os, report.arch, report.runs
    );
    let width = report
        .pages
        .iter()
        .map(|r| short(&r.page).chars().count())
        .max()
        .unwrap_or(4)
        .max(4);
    let _ = writeln!(
        out,
        "{:width$}  {:>10}  {:>10}  {:>9}  {:>9}  {:>11}  {:>7}  {:>7}",
        "page", "first view", "cold open", "warm", "CPU", "peak RSS", "layouts", "tokens"
    );
    for r in &report.pages {
        let page = short(&r.page);
        if let Some(e) = &r.error {
            let _ = writeln!(out, "{page:width$}  error: {e}");
            continue;
        }
        let _ = writeln!(
            out,
            "{page:width$}  {:>10}  {:>10}  {:>9}  {:>9}  {:>11}  {:>7}  {:>7}{}",
            time(r.first_view_ms.p50),
            time(r.cold_open_ms.p50),
            time(r.warm_ms.p50),
            time(r.cpu_ms.p50),
            format!("{:.2} MiB", r.memory_mb),
            r.layouts,
            r.tokens,
            if r.steady { "" } else { "  (varies)" },
        );
        if let Some(previous) = before {
            let b = match baseline(previous, report, r) {
                Ok(row) => row,
                Err(reason) => {
                    let _ = writeln!(out, "  comparison skipped: {reason}");
                    continue;
                }
            };
            let _ = writeln!(
                out,
                "{:width$}  {:>10}  {:>10}  {:>9}  {:>9}  {:>11}  {:>7}  {:>7}",
                "",
                change(b.first_view_ms.p50, r.first_view_ms.p50),
                if b.cold_open_ms.p50 > 0.0 {
                    change(b.cold_open_ms.p50, r.cold_open_ms.p50)
                } else {
                    "new".into()
                },
                change(b.warm_ms.p50, r.warm_ms.p50),
                change(b.cpu_ms.p50, r.cpu_ms.p50),
                change(b.memory_mb, r.memory_mb),
                change(f64::from(b.layouts), f64::from(r.layouts)),
                change(b.tokens as f64, r.tokens as f64),
            );
        }
    }
    out
}

/// A page as shown: the URL without its scheme.
fn short(page: &str) -> &str {
    page.split_once("://").map_or(page, |(_, rest)| rest)
}

fn time(ms: f64) -> String {
    if ms < 1.0 {
        format!("{:.0} µs", ms * 1000.0)
    } else if ms >= 1000.0 {
        format!("{:.2} s", ms / 1000.0)
    } else {
        format!("{ms:.2} ms")
    }
}

fn change(before: f64, now: f64) -> String {
    if before <= 0.0 {
        return String::new();
    }
    let pct = (now - before) / before * 100.0;
    if pct.abs() < 0.5 {
        "±0 %".into()
    } else {
        format!("{pct:+.0} %")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_cold_open_still_closes_and_removes_its_private_directory() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let exe = temp.path().join("client");
        // Simulate an open that has already started a private session when it fails.
        std::fs::write(
            &exe,
            r#"#!/bin/sh
case "$1" in
open)
    sleep 30 &
    echo $! > "$PAGEON_SESSIONS/pid"
    echo "$PAGEON_SESSIONS" > "$0.dir"
    exit 3 ;;
close)
    kill "$(cat "$PAGEON_SESSIONS/pid")" && echo closed > "$0.closed" ;;
esac
"#,
        )
        .unwrap_or_else(|e| panic!("{e}"));
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o700))
            .unwrap_or_else(|e| panic!("{e}"));
        assert!(cold_opens(&exe, "about:blank", Path::new("log"), &[], 1).is_err());
        let path =
            std::fs::read_to_string(exe.with_extension("dir")).unwrap_or_else(|e| panic!("{e}"));
        assert!(exe.with_extension("closed").exists());
        assert!(!Path::new(path.trim()).exists());
    }

    #[test]
    fn percentiles() {
        let mut values = vec![3.0, 1.0, 2.0];
        assert_eq!(Times::summary(&mut values, true).p50, 2.0);
        assert_eq!(values, [3.0, 1.0, 2.0]);
        let t = Times::of((1..=100).map(f64::from).collect());
        assert_eq!((t.p50, t.p95), (50.5, 95.0));
        assert_eq!(Times::of(vec![]).p50, 0.0);
        let short = Times::of((1..=11).map(f64::from).collect());
        assert_eq!((short.p50, short.p95), (6.0, 11.0));
    }

    #[test]
    fn incompatible_runs_do_not_show_deltas() {
        let report = || Report {
            pageon: "test".into(),
            os: "linux".into(),
            arch: "aarch64".into(),
            runs: 5,
            pages: vec![Row {
                page: "test".into(),
                steady: true,
                recording_sha256: "a".repeat(64),
                tokens: 10,
                ..Row::default()
            }],
        };
        let current = report();
        let skipped = |old: Report| {
            let text = render(&current, Some(&old));
            assert!(text.contains("skipped") && !text.contains('%'), "{text}");
        };
        assert!(render(&current, Some(&report())).contains('%'));
        let mut old = report();
        old.arch = "x86_64".into();
        skipped(old);
        let mut old = report();
        old.runs = 1;
        skipped(old);
        let mut old = report();
        old.pages[0].recording_sha256.clear();
        skipped(old);
        let mut old = report();
        old.pages[0].steady = false;
        skipped(old);
        let mut old = report();
        old.pages[0].error = Some("failed".into());
        skipped(old);
        let mut old = report();
        old.pages.push(old.pages[0].clone());
        skipped(old);
        skipped(Report {
            pages: vec![],
            ..report()
        });
        assert_eq!(time(0.125), "125 µs");
    }

    #[test]
    fn changes_read_as_percent() {
        assert_eq!(change(200.0, 100.0), "-50 %");
        assert_eq!(change(100.0, 100.2), "±0 %");
        assert_eq!(change(0.0, 5.0), "");
    }
}
