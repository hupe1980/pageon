//! A session outlives its pages: a step ends in time, a flood of requests fails alone, and a
//! page's process that ended is replaced.

mod common;

use std::time::Duration;

use common::*;
use pageon::replay::{Caged, InProcess, rerun};
use pageon::{LoadOptions, Recording, Replay, Sandbox, SandboxOptions, Session, StopKind};
use pageon_env::{Log, NetError};

fn sandbox<E: pageon::Env>(env: E) -> Sandbox<E> {
    let options = SandboxOptions {
        program: Some(env!("CARGO_BIN_EXE_pageon").into()),
        ..SandboxOptions::default()
    };
    Sandbox::new(env, options).unwrap()
}

fn act(s: &str) -> pageon::Action {
    s.parse().unwrap_or_else(|e| panic!("{s}: {e}"))
}

fn options() -> LoadOptions {
    LoadOptions {
        robots: false,
        ..LoadOptions::default()
    }
}

/// Works for ever, some milliseconds at a time, and counts.
const BUSY: &str = "<p id=n>0</p><button onclick=\"b.textContent = 'clicked'\">Go</button><p id=b>-</p>\
<script>let k = 0; setInterval(() => { let x = 0;\
for (let i = 0; i < 2e7; i++) x += i % 7; n.textContent = ++k; }, 1)</script>";

fn busy() -> Log {
    site(vec![html("https://busy.test/", BUSY)])
}

#[test]
#[allow(clippy::disallowed_methods)] // The time of a step is real time.
fn a_page_that_never_rests_answers_every_step() {
    let mut sb = sandbox(Replay::new(busy()));
    sb.set_work_budget(Duration::from_millis(700));
    let (tab, opened) = sb.open_tab("https://busy.test/", options()).unwrap();
    assert!(opened.busy, "{opened}");
    assert!(opened.to_string().contains("still busy"), "{opened}");
    assert!(sb.status_tab(tab).unwrap().0.contains("still busy"));
    let go = find(&sb.observe_tab(tab, true).unwrap(), "button", "Go");
    let start = std::time::Instant::now();
    let clicked = sb.act_tab(tab, act(&format!("click {go}"))).unwrap();
    assert!(start.elapsed() < Duration::from_secs(10));
    assert!(clicked.busy, "{clicked}");
    let count = |view: &str| -> u64 {
        let line = view.lines().find(|l| l.trim_start().starts_with("text \""));
        let line = line.unwrap_or_else(|| panic!("{view}"));
        line.split('"').nth(1).unwrap().parse().unwrap()
    };
    let before = sb.observe_tab(tab, true).unwrap();
    assert!(before.contains("clicked"), "{before}");
    sb.act_tab(tab, act("wait 1000")).unwrap();
    let after = sb.observe_tab(tab, true).unwrap();
    assert!(count(&after) > count(&before), "{before}\n{after}");
    assert!(sb.stop_report().is_none());
}

/// A replay ends the page's work after the same task as the recording did, however fast the
/// machine is and whatever time it has.
#[test]
fn a_replay_is_cut_where_the_recording_was() {
    let mut sb = sandbox(Recording::new(Replay::new(busy())));
    sb.set_work_budget(Duration::from_millis(400));
    let (tab, opened) = sb.open_tab("https://busy.test/", options()).unwrap();
    assert!(opened.busy);
    let go = find(&sb.observe_tab(tab, false).unwrap(), "button", "Go");
    sb.act_tab(tab, act(&format!("click {go}"))).unwrap();
    sb.act_tab(tab, act("wait 500")).unwrap();
    let log = sb.env().log();
    assert_eq!(log.steps.len(), 3);
    assert!(log.steps.iter().all(|s| !s.stops.is_empty()));
    let log: Log = serde_json::from_str(&serde_json::to_string(&log).unwrap()).unwrap();

    let resume = || Recording::resume(log.clone(), 2, Replay::new(log.clone()), true).unwrap();
    let mut caged = sandbox(resume());
    // Less time than the recording had, and more.
    caged.set_work_budget(Duration::from_millis(50));
    rerun(&mut Caged::new(&mut caged), &log.steps, 2, &mut |_, _| {})
        .unwrap_or_else(|d| panic!("{d}"));
    let session = Session::new(resume());
    rerun(&mut InProcess::new(&session), &log.steps, 2, &mut |_, _| {})
        .unwrap_or_else(|d| panic!("{d}"));
}

#[test]
fn a_flood_of_requests_fails_alone() {
    let page = "<button onclick=\"(async () => { let bad = 0; for (let i = 0; i < 101; i++)\
        for (const r of await Promise.allSettled(Array.from({length: 100}, () => fetch('/x'))))\
            bad += r.status == 'rejected'; o.textContent = 'refused ' + bad })()\">Flood</button>\
        <button onclick=\"fetch('/x').then(() => o.textContent = 'one more')\">One</button><p id=o>-</p>";
    let mut sb = sandbox(Endless(page));
    let (tab, _) = sb.open_tab("https://flood.test/", options()).unwrap();
    let view = sb.observe_tab(tab, false).unwrap();
    let (flood, one) = (find(&view, "button", "Flood"), find(&view, "button", "One"));
    let mut view = String::new();
    sb.act_tab(tab, act(&format!("click {flood}"))).unwrap();
    for _ in 0..20 {
        view = sb.observe_tab(tab, true).unwrap();
        if view.contains("refused") {
            break;
        }
        sb.act_tab(tab, act("wait 2000")).unwrap();
    }
    let refused = view
        .split("refused ")
        .nth(1)
        .unwrap_or_else(|| panic!("{view}"));
    let refused: usize = refused.split('"').next().unwrap().parse().unwrap();
    assert!((1..=100).contains(&refused), "{view}");
    assert!(sb.stop_report().is_none());
    sb.act_tab(tab, act(&format!("click {one}"))).unwrap();
    let view = sb.observe_tab(tab, true).unwrap();
    assert!(view.contains("one more"), "{view}");
    assert!(sb.requests_used() > 10_000);
}

/// A site that answers every request.
struct Endless(&'static str);

impl pageon::Env for Endless {
    fn fetch(&self, req: &pageon_env::Request) -> Result<pageon_env::Response, NetError> {
        let one = site(vec![html(&req.url, self.0)]);
        Replay::new(one).fetch(req)
    }
    fn now_ms(&self) -> Result<u64, NetError> {
        Ok(0)
    }
    fn random_u64(&self) -> Result<u64, NetError> {
        Ok(0)
    }
}

#[test]
fn a_new_process_takes_over() {
    let log = site(vec![
        html("https://a.test/", "<h1>Here</h1>"),
        html("https://a.test/", "<h1>Here</h1>"),
    ]);
    let mut sb = sandbox(Replay::new(log));
    assert!(!sb.restart().unwrap());
    let (first, _) = sb.open_tab("https://a.test/", options()).unwrap();
    let control = sb.control();
    control.signal_renderer(9).unwrap();
    assert!(sb.observe_tab(first, true).is_err());
    assert_eq!(sb.stop_report().unwrap().kind, StopKind::Renderer);
    assert!(sb.open_tab("https://a.test/", options()).is_err());
    assert!(sb.restart().unwrap());
    let (second, _) = sb.open_tab("https://a.test/", options()).unwrap();
    assert_ne!(first, second);
    assert!(sb.observe_tab(first, true).is_err(), "the old tab is gone");
    assert!(sb.observe_tab(second, true).unwrap().contains("Here"));
    // The host's handle reaches the new process, and its word is final.
    control.cancel().unwrap();
    assert!(sb.observe_tab(second, true).is_err());
    assert!(sb.restart().is_err());
}

#[test]
fn a_crawl_goes_on_after_a_page_broke_its_process() {
    use pageon::crawl::Pages;
    let mut sb = sandbox(Endless("<h1>Here</h1>"));
    sb.load("https://a.test/", options(), &Default::default())
        .unwrap();
    sb.control().signal_renderer(9).unwrap();
    // A page of the crawl fails with its process.
    assert!(sb.probe().is_err());
    let next = sb.load("https://a.test/2", options(), &Default::default());
    assert!(next.is_ok(), "{next:?}");
}

/// SR-005 (222): a crawl whose session is used up ends, says why and counts what is left.
#[test]
fn a_crawl_ends_when_its_session_is_used_up() {
    use pageon::crawl::{CrawlOptions, Ended, Summary};
    const PAGE: &str = "<h1>Docs</h1><a href=/a>A</a> <a href=/b>B</a> <a href=/c>C</a>";
    let crawl = |name: &str, limit: &dyn Fn(&mut Sandbox<Endless>)| -> Summary {
        let mut pages = sandbox(Endless(PAGE));
        limit(&mut pages);
        let out = std::env::temp_dir().join(format!("pageon-{name}-{}", std::process::id()));
        let options = CrawlOptions {
            start: "https://a.test/".into(),
            out: out.clone(),
            load: options(),
            robots: false,
            ..CrawlOptions::default()
        };
        let stop = std::sync::atomic::AtomicBool::new(false);
        let done = pageon::crawl::run(&mut pages, &options, None, &mut |_| {}, &stop);
        let _ = std::fs::remove_dir_all(out);
        done.unwrap()
    };
    // The start page, llms.txt, the sitemap and one more page.
    let s = crawl("used-requests", &|p| p.limit_requests(4));
    assert_eq!(s.ended, Ended::Requests, "{s:?}");
    assert_eq!((s.failed, s.skipped["unvisited"]), (0, 2), "{s:?}");
    let s = crawl("used-bytes", &|p| p.limit_payload_bytes(PAGE.len() + 10));
    assert_eq!(s.ended, Ended::Bytes, "{s:?}");
    assert_eq!((s.failed, s.skipped["unvisited"]), (0, 3), "{s:?}");
}

#[test]
fn a_restart_lifts_no_limit() {
    let mut sb = sandbox(Endless("<h1>Here</h1>"));
    sb.limit_requests(2);
    sb.open_tab("https://a.test/", options()).unwrap();
    sb.control().signal_renderer(9).unwrap();
    assert!(sb.probe().is_err());
    assert!(sb.restart().unwrap());
    assert_eq!(sb.requests_used(), 1);
    sb.open_tab("https://a.test/", options()).unwrap();
    assert!(sb.open_tab("https://a.test/", options()).is_err());
    assert_eq!(sb.stop_report().unwrap().kind, StopKind::RequestLimit);
    assert!(sb.restart().is_err());
}
