//! The shapes of an inline SVG are elements: listed with a role and a name, clicked by ref,
//! refused when covered, painted by ref, and measured by scripts.

mod common;

use common::*;
use pageon::{Budget, LoadOptions, Mode, Replay, Session, Tab};
use pageon_env::Env;

fn session(page: &str) -> Session<Replay> {
    Session::new(Replay::new(site(vec![html("https://a.test/", page)])))
}

fn open<E: Env>(session: &Session<E>) -> (Tab<'_, E>, String) {
    let mut tab = session
        .open("https://a.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    tab.set_view(Budget::o200k(4000), Mode::Full);
    let obs = tab.observe();
    (tab, obs)
}

const CHART: &str = r##"<!doctype html><title>Chart</title><p id=out>-</p>
<svg width=300 height=120>
  <rect role=img aria-label="Q1: 40" tabindex=0 x=10 y=60 width=40 height=40 onclick="hit('Q1')"/>
  <rect x=60 y=30 width=40 height=70><title>Q2: 70</title></rect>
  <rect id=plain x=160 y=20 width=40 height=80 fill=gray />
  <a href="#more"><circle id=dot cx=230 cy=40 r=20 fill=red /><text x=222 y=45>Go</text></a>
  <circle cx=270 cy=80 r=18 fill=none stroke=navy stroke-width=5 role=button aria-label=Zoom onclick="hit('ring')"/>
  <path d="M210 70h30v30" role=button aria-label=Corner onclick="hit('corner')"/>
  <rect role=button aria-label=Buried x=160 y=104 width=30 height=14 onclick="hit('buried')"/>
  <rect id=lid x=155 y=102 width=50 height=18 fill=white />
  <defs><rect role=button aria-label="In defs" width=9 height=9 /></defs>
  <g display=none><rect role=button aria-label="Not shown" width=9 height=9 /></g>
</svg>
<script>const hit = n => { out.textContent = n + ' ' + event.target.localName; };
addEventListener('hashchange', () => { out.textContent = location.hash; });</script>"##;

fn click<E: Env>(tab: &mut Tab<'_, E>, obs: &str, role: &str, name: &str) -> Result<(), String> {
    let line = format!("click {}", find(obs, role, name));
    let action = line.parse().unwrap_or_else(|e| panic!("{e}"));
    tab.act(action).map(|_| ()).map_err(|e| e.to_string())
}

/// SR-002: the click lands on the shape the ref names, on its stroke when it has no fill.
#[test]
fn shapes_are_clicked_by_ref() {
    let session = session(CHART);
    let (mut tab, obs) = open(&session);
    for (role, name, said) in [
        ("button", "Zoom", "ring circle"),
        ("button", "Corner", "corner path"),
        ("link", "Go", "#more"),
        ("clickable", "Q1: 40", "Q1 rect"),
    ] {
        click(&mut tab, &obs, role, name).unwrap_or_else(|e| panic!("{name}: {e}\n{obs}"));
        assert_eq!(text_of(tab.document(), "out"), said, "{name}");
    }
}

/// SR-002: a shape under another one is marked in the view, and a click on it is refused.
#[test]
fn a_covered_shape_is_refused() {
    let session = session(CHART);
    let (mut tab, obs) = open(&session);
    let line = obs.lines().find(|l| l.contains("\"Buried\"")).unwrap();
    assert!(line.contains(" covered"), "{obs}");
    let refused = click(&mut tab, &obs, "button", "Buried").unwrap_err();
    assert!(refused.contains("covered"), "{refused}");
    assert_eq!(text_of(tab.document(), "out"), "-");
}

/// SR-003: what is not rendered is not listed; shapes without a name or a use are left out.
#[test]
fn only_what_is_named_or_used_is_listed() {
    let session = session(CHART);
    let (_tab, obs) = open(&session);
    find(&obs, "image", "Q2: 70");
    assert!(
        !obs.contains("In defs") && !obs.contains("Not shown"),
        "{obs}"
    );
    let images = obs
        .lines()
        .filter(|l| l.trim_start().starts_with("image"))
        .count();
    assert_eq!(images, 1, "{obs}");
}

/// SR-003: many named shapes stay within the budget, and the view says that some are left out.
#[test]
fn many_named_shapes_keep_the_budget() {
    let shapes: String = (0..10_000)
        .map(|i| {
            let (x, y) = (i % 100, i / 100);
            format!("<rect x={x} y={y} width=1 height=1 role=img aria-label='Seat {i}' />")
        })
        .collect();
    let session = session(&format!("<svg width=1000 height=1000>{shapes}</svg>"));
    let mut tab = session
        .open("https://a.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    tab.set_view(Budget::o200k(500), Mode::Full);
    let obs = tab.observe();
    assert!(obs.len() < 500 * 8, "{} bytes", obs.len());
    assert!(obs.contains("more") || obs.contains("omitted"), "{obs}");
}

#[test]
fn marks_name_shapes() {
    let session = session(CHART);
    let (mut tab, obs) = open(&session);
    let zoom = find(&obs, "button", "Zoom");
    let shot = tab
        .screenshot(&pageon::ScreenshotOptions {
            marks: true,
            ..Default::default()
        })
        .unwrap_or_else(|e| panic!("{e}"));
    let legend = shot.legend.unwrap_or_default();
    assert!(
        legend.contains(&format!("button {zoom} \"Zoom\"")),
        "{legend}"
    );
}

/// Every answer in the fixture is Chromium's.
#[test]
fn scripts_measure_as_in_chromium() {
    let session = session(include_str!("fixtures/svg-script.html"));
    let (tab, _) = open(&session);
    let got: serde_json::Value = serde_json::from_str(&text_of(tab.document(), "out")).unwrap();
    let want: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/svg-script.json")).unwrap();
    for (k, v) in want.as_object().unwrap() {
        assert_eq!(&got[k], v, "{k}");
    }
}

/// SR-001: asking for every box of a big chart parses it once; past the limits there is none,
/// and the page goes on.
#[test]
#[allow(clippy::disallowed_methods)] // the time shows that it is not parsed for each question
fn a_big_chart_is_measured_and_a_bigger_one_is_not() {
    let script = "<p id=out></p><script>
        const all = [...document.querySelectorAll('rect')];
        const sum = all.reduce((n, r) => n + r.getBBox().width + r.getBoundingClientRect().width, 0);
        out.textContent = sum;</script>";
    for (n, sum) in [(10_000, "20000"), (20_001, "0")] {
        let shapes = "<rect width=1 height=1 />".repeat(n);
        let session = session(&format!("<svg width=100 height=100>{shapes}</svg>{script}"));
        let began = std::time::Instant::now();
        let (tab, _) = open(&session);
        assert_eq!(text_of(tab.document(), "out"), sum, "{n} shapes");
        assert!(began.elapsed().as_secs() < 10, "{:?}", began.elapsed());
    }
}

#[test]
fn assigning_a_replaceable_attribute_replaces_it() {
    let session = session(
        "<p id=out></p><script>var length = 'mine'; screenY = 7;
         out.textContent = [window.length, screenY, 'screenY' in window];</script>",
    );
    let (tab, _) = open(&session);
    assert_eq!(text_of(tab.document(), "out"), "mine,7,true");
}
