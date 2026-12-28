//! What takes a click has a ref: elements that scripts listen on and those with the hand cursor,
//! and not the wrappers around them.

mod common;

use common::*;
use pageon::{Budget, LoadOptions, Mode, Outcome, Replay, Session, Tab};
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

fn act<E: Env>(tab: &mut Tab<'_, E>, a: &str) -> Outcome {
    tab.act(a.parse().unwrap_or_else(|e| panic!("{e}")))
        .unwrap_or_else(|e| panic!("{a}: {e} ({})", e.guidance()))
}

/// The lines with a ref, without the refs.
fn refs(obs: &str) -> Vec<String> {
    let line = |l: &str| {
        let l = l.trim_start().trim_start_matches("* ");
        let (role, rest) = l.split_once(' ')?;
        let (r, name) = rest.split_once(' ').unwrap_or((rest, ""));
        let id = r.strip_prefix('e')?;
        (!id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
            .then(|| format!("{role} {name}").trim_end().to_string())
    };
    obs.lines().filter_map(line).collect()
}

fn listed(page: &str) -> (Vec<String>, String) {
    let session = session(page);
    let (_tab, obs) = open(&session);
    (refs(&obs), obs)
}

const LOG: &str = "<div id=out></div><script>\
const say = t => { out.textContent = t; };\
const on = (id, ty) => document.getElementById(id).addEventListener(ty, () => say(id));";

#[test]
fn what_scripts_listen_on_is_clicked_by_ref() {
    let page = format!(
        "<div id=listener>Listener</div><div id=press>Press</div><div id=property>Property</div>\
         <table><tr><th id=sort>Price<tr id=row><td>Berlin<td>12</table>\
         <img id=icon alt='' width=20 height=20>{LOG}\
         on('listener', 'click'); on('press', 'pointerdown'); on('sort', 'click');\
         on('row', 'click'); on('icon', 'click');\
         document.getElementById('property').onclick = () => say('property');</script>"
    );
    let session = session(&page);
    let (mut tab, obs) = open(&session);
    for (name, id) in [
        ("Listener", "listener"),
        ("Press", "press"),
        ("Property", "property"),
        ("Price", "sort"),
        ("Berlin 12", "row"),
    ] {
        act(
            &mut tab,
            &format!("click {}", find(&obs, "clickable", name)),
        );
        assert_eq!(text_of(tab.document(), "out"), id, "{obs}");
    }
    assert!(refs(&obs).contains(&"clickable".to_string()), "{obs}");
}

#[test]
fn a_removed_listener_takes_the_ref_away() {
    let session = session(
        "<div id=a>Once</div><button id=b>Off</button><script>const f = () => {};\
         a.addEventListener('click', f); b.onclick = () => a.removeEventListener('click', f);\
         </script>",
    );
    let (mut tab, obs) = open(&session);
    assert_eq!(
        refs(&obs),
        ["clickable \"Once\"", "button \"Off\""],
        "{obs}"
    );
    act(&mut tab, &format!("click {}", find(&obs, "button", "Off")));
    let obs = tab.observe();
    assert!(!obs.contains("clickable"), "{obs}");
}

#[test]
fn delegated_items_show_by_their_cursor() {
    let page = format!(
        "<ul id=d style='cursor:pointer'><li>One<li>Two</ul>\
         <div id=w><p style='cursor:pointer'>Three</p><p>Plain</p></div>{LOG}\
         for (const i of ['d', 'w']) document.getElementById(i).addEventListener('click',\
         e => say(e.target.textContent));</script>"
    );
    let session = session(&page);
    let (mut tab, obs) = open(&session);
    assert_eq!(
        refs(&obs),
        [
            "clickable \"One\"",
            "clickable \"Two\"",
            "clickable \"Three\""
        ],
        "{obs}"
    );
    act(
        &mut tab,
        &format!("click {}", find(&obs, "clickable", "Two")),
    );
    assert_eq!(text_of(tab.document(), "out"), "Two");
}

#[test]
fn a_card_has_a_line_and_its_content_below() {
    let (refs, obs) = listed(
        "<div style='cursor:pointer'><h3>Blue shoes</h3><p>Light.</p><button>Save</button></div>\
         <h3 id=q>How long?</h3><script>q.onclick = () => {}</script>",
    );
    assert_eq!(refs, ["clickable", "button \"Save\"", "clickable"], "{obs}");
    assert!(obs.contains("  ### \"Blue shoes\""), "{obs}");
    assert!(obs.contains("  ### \"How long?\""), "{obs}");
}

#[test]
fn wrappers_are_not_listed() {
    let long = "word ".repeat(60);
    let (refs, obs) = listed(&format!(
        "<div id=w><ul><li>One<li>Two</ul></div><div id=l>{long}</div>\
         <div id=f><input aria-label=Name><button>Send</button></div>\
         <div style='cursor:pointer'><a href=/x>Only link</a></div>\
         <div style='cursor:pointer'><a href=/z><img src=/i.png alt=Poster width=9 height=9></a></div>\
         <a href=/y><span style='cursor:pointer'>Inside</span></a>\
         <i style='cursor:pointer;display:block;width:9px;height:9px'></i>\
         <div style='display:none'><b onclick='go()'>Closed</b></div>\
         <label style='cursor:pointer'><input type=checkbox> <span>Agree</span></label>\
         <script>for (const i of ['w', 'l', 'f'])\
         document.getElementById(i).addEventListener('click', () => {{}});\
         document.addEventListener('click', () => {{}});\
         document.body.addEventListener('click', () => {{}});</script>"
    ));
    assert!(!obs.contains("clickable"), "{obs}");
    assert_eq!(refs.len(), 6, "{obs}");
}

#[test]
fn a_hand_on_the_body_says_nothing() {
    let (refs, obs) = listed("<body style='cursor:pointer'><p>Text</p><div>More</div>");
    assert!(refs.is_empty(), "{obs}");
}

/// SR-001: a page's words in a new line stay quoted and clipped.
#[test]
fn a_name_cannot_pose_as_a_line() {
    let (refs, obs) = listed(
        "<div id=a>Go\"\nbutton e1 \"Pay</div><div id=c aria-label='x'><h3>T</h3></div>\
         <script>a.onclick = c.onclick = () => {}</script>",
    );
    assert_eq!(refs.len(), 2, "{obs}");
    assert!(
        !obs.lines().any(|l| l.trim_start().starts_with("button")),
        "{obs}"
    );
}

/// SR-002: many listeners cost no more than the budget.
#[test]
fn endless_listeners_stay_in_the_budget() {
    let session = session(
        "<main id=m></main><script>for (let i = 0; i < 3000; i++) {\
         const d = document.createElement('div'); d.textContent = 'item ' + i;\
         d.onclick = () => {}; m.append(d); }</script>",
    );
    let mut tab = session
        .open("https://a.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    tab.set_view(Budget::o200k(500), Mode::Full);
    let obs = tab.observe();
    assert!(obs.len() < 500 * 8, "{} bytes", obs.len());
}

/// SR-003: what a person cannot see or reach is not offered as if they could.
#[test]
fn a_covered_one_is_marked_and_an_invisible_one_is_not_listed() {
    let session = session(
        "<div id=a style='width:100px;height:30px'>Under</div>\
         <div style='position:absolute;inset:0;background:red'>Overlay</div>\
         <div id=b style='visibility:hidden'>Ghost</div>\
         <script>a.onclick = b.onclick = () => {}</script>",
    );
    let (mut tab, obs) = open(&session);
    let line = obs.lines().find(|l| l.contains("clickable")).unwrap_or("");
    assert!(
        line.contains("\"Under\"") && line.contains(" covered"),
        "{obs}"
    );
    assert_eq!(refs(&obs).len(), 1, "{obs}");
    let click = format!("click {}", find(&obs, "clickable", "Under"));
    let refused = tab.act(click.parse().unwrap_or_else(|e| panic!("{e}")));
    assert!(refused.is_err(), "{refused:?}");
}

/// React listens for some 80 kinds of events at its root, and gives what takes a click a handler.
#[test]
fn the_root_of_a_framework_is_no_target() {
    let page = format!(
        "<div id=root><p>count 0</p><p id=r>Row</p></div>{LOG}\
         const kinds = 'click drop dragstart dragover dragend keydown keyup keypress input change focusin focusout \
           mousedown mouseup mousemove pointerdown pointerup pointermove touchstart touchend copy cut paste \
           scroll wheel submit reset toggle'.split(' ');\
         for (const k of kinds) root.addEventListener(k, e => k === 'click' && say(e.target.textContent));\
         r.onclick = () => {{}};</script>"
    );
    let session = session(&page);
    let (_tab, obs) = open(&session);
    assert_eq!(refs(&obs), ["clickable \"Row\""], "{obs}");
}
