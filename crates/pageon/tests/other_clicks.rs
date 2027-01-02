//! Elements that take a right or a double click: the view says so, and a plain click without
//! effect names the click that has one.

mod common;

use common::{html, site};
use pageon::{Action, LoadOptions, Replay, Session};

const PAGE: &str = r##"<style>.cover { position: absolute; top: 0; left: 0; width: 300px; height: 40px }</style>
<div style="position: relative; height: 40px"><button id=under>Under</button><div class=cover>Notice</div></div>
<ul><li id=kettle>Kettle</li><li id=lamp><b>Lamp</b></li><li id=rug ondblclick="say('renamed')">Rug</li><li>Vase</li></ul>
<button id=both onclick="say('opened')" ondblclick="event.stopPropagation()">Both</button>
<canvas id=hall width=200 height=100></canvas>
<canvas id=chart width=200 height=100 aria-label="Seats"></canvas>
<p oncontextmenu="return false">Kept words</p>
<img id=photo alt="Photo" width=40 height=40 src="data:image/gif;base64,R0lGODlhAQABAAAAACwAAAAAAQABAAA=">
<p id=out>-</p>
<script>
const say = (what) => out.textContent = what;
for (const e of [kettle, lamp, both, under])
  e.addEventListener('contextmenu', (v) => { v.preventDefault(); say('menu of ' + e.id) });
for (const e of [document, document.body, photo]) e.addEventListener('contextmenu', (v) => v.preventDefault());
hall.onclick = () => say('seat'); chart.onclick = () => say('chart');
rug.addEventListener('click', (e) => { if (e.ctrlKey) say('picked') });
</script>"##;

macro_rules! tab {
    ($session:ident, $tab:ident, $view:ident) => {
        let $session = Session::new(Replay::new(site(vec![html("https://a.test/", PAGE)])));
        let mut $tab = $session
            .open("https://a.test/", LoadOptions::default())
            .unwrap_or_else(|e| panic!("{e}"));
        let $view = $tab.observe_full();
    };
}

/// The ref in the line that has `words`.
fn r#ref(view: &str, words: &str) -> String {
    let line = view
        .lines()
        .find(|l| l.contains(words))
        .unwrap_or_else(|| panic!("no {words} in\n{view}"));
    line.split_whitespace()
        .find(|w| w.starts_with('e') && w[1..].parse::<u32>().is_ok())
        .unwrap_or_else(|| panic!("no ref in {line}"))
        .to_string()
}

fn how(target: &str, how: &str) -> Action {
    Action::click_how(target, how).unwrap_or_else(|e| panic!("{e}"))
}

#[test]
fn the_view_says_which_click_an_element_takes() {
    tab!(session, tab, view);
    for (name, mark) in [
        ("\"Kettle\"", " right-click"),
        ("\"Lamp\"", " right-click"),
        ("\"Both\"", " right-click"),
        ("\"Rug\"", " double-click"),
    ] {
        let line = view.lines().find(|l| l.contains(name)).unwrap_or_default();
        assert!(line.contains(mark), "{name}{mark}: {line:?} in\n{view}");
    }
    // A page that only keeps the browser's own menu shut offers nothing.
    for plain in ["Vase", "Kept words", "Photo"] {
        let line = view.lines().find(|l| l.contains(plain)).unwrap_or_default();
        assert!(!line.contains("-click"), "{line:?} in\n{view}");
    }
    assert_eq!(view.matches("right-click").count(), 4, "{view}");
    // A button acts on the first click: its listener only swallows a second one.
    assert_eq!(view.matches("double-click").count(), 1, "{view}");
}

#[test]
fn a_canvas_that_takes_clicks_says_canvas() {
    tab!(session, tab, view);
    let hall = view
        .lines()
        .filter(|l| l.contains("canvas") && !l.contains("Seats"));
    assert_eq!(hall.count(), 1, "{view}");
    let seats = view
        .lines()
        .find(|l| l.contains("\"Seats\""))
        .unwrap_or_default();
    assert!(seats.contains("canvas"), "{view}");
}

#[test]
fn each_click_does_what_it_says() {
    tab!(session, tab, view);
    for (name, kind, said) in [
        ("\"Kettle\"", "right", "menu of kettle"),
        ("\"Rug\"", "double", "renamed"),
        ("\"Rug\"", "ctrl", "picked"),
        ("\"Both\"", "right", "menu of both"),
        ("\"Both\"", "", "opened"),
    ] {
        let out = tab.act(how(&r#ref(&view, name), kind));
        assert!(out.is_ok(), "{name} {kind}: {out:?}");
        let now = tab.observe_full();
        assert!(now.contains(said), "{name} {kind}: no {said} in\n{now}");
    }
}

#[test]
fn a_plain_click_without_effect_names_the_click_to_take() {
    tab!(session, tab, view);
    for (name, says) in [
        ("\"Kettle\"", "it takes a right click"),
        ("\"Rug\"", "it takes a double click"),
    ] {
        let out = tab.act(how(&r#ref(&view, name), ""));
        let out = out.unwrap_or_else(|e| panic!("{e}"));
        assert!(out.no_effect, "{name}: {out:?}");
        assert_eq!(out.instead.as_deref(), Some(says), "{name}");
    }
    let out = tab.act(how(&r#ref(&view, "\"Kettle\""), "right"));
    assert_eq!(out.unwrap_or_else(|e| panic!("{e}")).instead, None);
}

#[test]
fn the_words_are_those_of_an_action_line() {
    for words in [
        "right",
        "double",
        "middle",
        "triple",
        "ctrl+shift",
        "right ctrl",
    ] {
        assert_eq!(
            how("e5", words),
            format!("click e5 {words}")
                .parse()
                .unwrap_or_else(|e| panic!("{e}"))
        );
    }
    assert_eq!(how("e5", " "), Action::click("e5"));
    let refused = Action::click_how("e5", "twice").expect_err("no kind of click");
    assert!(
        refused.contains("double") && refused.contains("twice"),
        "{refused}"
    );
}

#[test]
fn a_covered_element_is_refused_for_every_click() {
    tab!(session, tab, _view);
    for kind in ["right", "double", "ctrl"] {
        let out = tab.act(how("\"Under\"", kind));
        assert!(out.is_err(), "{kind}: {out:?}");
    }
    assert!(!tab.observe_full().contains("menu of under"));
}
