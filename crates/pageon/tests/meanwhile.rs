//! A page goes on while nobody looks (spec 239).

mod common;

use std::cell::Cell;
use std::rc::Rc;

use common::{html, refs, site};
use pageon::{Action, Env, LoadOptions, Recording, Replay, Sandbox, SandboxOptions, Session};
use pageon_env::{NetError, Request, Response};

/// A recorded site, and a clock that the test moves.
struct Later {
    site: Replay,
    up: Rc<Cell<u64>>,
}

impl Env for Later {
    fn fetch(&self, req: &Request) -> Result<Response, NetError> {
        self.site.fetch(req)
    }
    fn now_ms(&self) -> Result<u64, NetError> {
        self.site.now_ms()
    }
    fn random_u64(&self) -> Result<u64, NetError> {
        self.site.random_u64()
    }
    fn uptime_ms(&self) -> Option<u64> {
        Some(self.up.get())
    }
}

fn later(pages: Vec<pageon_env::Exchange>) -> (Later, Rc<Cell<u64>>) {
    let up = Rc::new(Cell::new(1000));
    let env = Later {
        site: Replay::new(site(pages)),
        up: up.clone(),
    };
    (env, up)
}

const JOB: &str = "<title>Job</title><p id=p>0%</p><button onclick=\"b.textContent='shown one'\">Old</button><p id=b></p>\
    <script>let n = 0; const t = setInterval(() => { p.textContent = (n += 10) + '%';\
    if (n === 100) { clearInterval(t); document.querySelector('button').outerHTML = '<button>New</button>' } }, 1000)</script>";

#[test]
fn a_page_goes_on_between_two_looks() {
    let (env, up) = later(vec![html("http://a.test/", JOB)]);
    let session = Session::new(env);
    let mut tab = session
        .open("http://a.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let first = tab.observe();
    assert!(!first.contains("100%"), "{first}");
    // A program that looks twice sees the same page.
    up.set(up.get() + 100);
    assert!(tab.observe().contains("no change"), "a short pause");
    up.set(up.get() + 3000);
    let then = tab.observe();
    assert!(then.contains("0%") && !then.contains("100%"), "{then}");
    up.set(up.get() + 20_000);
    let last = tab.observe();
    assert!(last.contains("100%") && last.contains("New"), "{last}");
}

#[test]
fn an_action_acts_on_the_page_that_was_shown() {
    let (env, up) = later(vec![html("http://a.test/", JOB)]);
    let session = Session::new(env);
    let mut tab = session
        .open("http://a.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let button = refs(&tab.observe(), "button").remove(0).0;
    up.set(up.get() + 30_000);
    tab.act(Action::Click(button))
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(tab.observe_full().contains("shown one"));
}

#[test]
fn the_time_of_a_look_is_replayed() {
    let (env, up) = later(vec![html("http://a.test/", JOB)]);
    let rec = Recording::new(env);
    {
        let session = Session::new(&rec);
        let mut tab = session
            .open("http://a.test/", LoadOptions::default())
            .unwrap_or_else(|e| panic!("{e}"));
        tab.observe();
        up.set(up.get() + 4000);
        tab.observe();
        tab.act(Action::Wait(10)).unwrap_or_else(|e| panic!("{e}"));
    }
    let log = rec.log();
    let steps: Vec<_> = log.steps.iter().map(|s| s.action.as_str()).collect();
    assert_eq!(steps, ["open http://a.test/", "meanwhile 4000", "wait 10"]);
    let steps = log.steps.clone();
    let session = Session::new(Replay::new(log));
    let mut driver = pageon::replay::InProcess::new(&session);
    pageon::replay::rerun(&mut driver, &steps, steps.len() - 1, &mut |_, _| {})
        .unwrap_or_else(|d| panic!("{d:?}"));
}

#[test]
fn a_page_with_nothing_to_do_has_no_step() {
    let (env, up) = later(vec![html("http://a.test/", "<title>A</title><p>Still")]);
    let rec = Recording::new(env);
    let session = Session::new(&rec);
    let mut tab = session
        .open("http://a.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    tab.observe();
    up.set(up.get() + 40_000);
    tab.observe();
    assert_eq!(rec.log().steps.len(), 1);
}

#[test]
fn a_late_refresh_is_followed() {
    let pages = || {
        vec![
            html(
                "http://a.test/",
                "<title>Wait</title><meta http-equiv=refresh content='20;url=/next'><p>Please wait",
            ),
            html("http://a.test/next", "<title>Next</title><p>Here you are"),
        ]
    };
    let (env, up) = later(pages());
    let session = Session::new(env);
    let mut tab = session
        .open("http://a.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    // Short looks add up.
    for _ in 0..30 {
        up.set(up.get() + 500);
        assert!(tab.observe().contains("no change") || tab.observe_full().contains("Please wait"));
    }
    up.set(up.get() + 6000);
    let obs = tab.observe();
    assert!(obs.contains("Here you are"), "{obs}");
    assert!(obs.contains("navigated to"), "the page says why: {obs}");

    // The same with a wait.
    let (env, _) = later(pages());
    let session = Session::new(env);
    let mut tab = session
        .open("http://a.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let out = tab
        .act(Action::Wait(20_000))
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(out.navigated.as_deref(), Some("http://a.test/next"));
}

#[test]
fn a_page_cannot_hold_a_look_up() {
    let busy = "<title>Busy</title><p id=p>0</p><script>let n = 0;\
        setInterval(() => { const end = performance.now(); for (let i = 0; i < 3e6; i++) Math.sqrt(i);\
        p.textContent = ++n }, 1)</script>";
    let (env, up) = later(vec![html("http://a.test/", busy)]);
    let session = Session::new(env);
    let options = LoadOptions {
        settle_ms: 1,
        ..LoadOptions::default()
    };
    let mut tab = session
        .open("http://a.test/", options)
        .unwrap_or_else(|e| panic!("{e}"));
    up.set(up.get() + 3_600_000);
    #[allow(clippy::disallowed_methods)]
    let start = std::time::Instant::now();
    tab.observe();
    assert!(start.elapsed().as_secs() < 10, "{:?}", start.elapsed());
}

#[test]
fn a_page_in_a_sandbox_goes_on() {
    let (env, up) = later(vec![html("http://a.test/", JOB)]);
    let mut sandbox = Sandbox::new(
        env,
        SandboxOptions {
            program: Some(env!("CARGO_BIN_EXE_pageon").into()),
            ..SandboxOptions::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let (tab, _) = sandbox
        .open_tab("http://a.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let first = sandbox
        .observe_tab(tab, false)
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(!first.contains("100%"), "{first}");
    up.set(up.get() + 20_000);
    let last = sandbox
        .observe_tab(tab, false)
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(last.contains("100%"), "{last}");
}
