//! Calls that agents make without reading the manual: what they mean is done, or the answer
//! names the call that does it.

mod common;

use common::{html, site};
use pageon::{LoadOptions, Replay, Session};

const FORM: &str = r##"<form><fieldset><legend>Delivery</legend>
<label><input type=radio name=way value=std checked> Standard</label>
<label><input type=radio name=way value=exp> Express</label></fieldset>
<fieldset><legend>Return</legend>
<label><input type=radio name=back value=std checked> Standard</label>
<label><input type=radio name=back value=exp> Express</label>
<label><input type=radio name=back value=none> None</label></fieldset>
<fieldset><legend>Gift</legend><label><input type=radio name=gift value=a> Card</label>
<label><input type=radio name=gift value=b> Card</label></fieldset>
<label><input type=range min=0 max=100 step=10 value=20> Volume</label>
<label><input type=checkbox> Terms</label></form>
<div role=radiogroup aria-label=Size><div role=radio tabindex=0 aria-checked=true onclick="pick(this)">Small</div>
<div role=radio tabindex=-1 aria-checked=false onclick="pick(this)">Large</div></div>
<div role=radiogroup aria-label=Colour><div role=radio tabindex=0 aria-checked=false onclick="pick(this)">Green</div></div>
<button onclick="out.textContent=confirm('Empty it?')">Empty</button>
<button onclick="out.textContent=prompt('Name?')">Rename</button><p id=out>-</p>
<script>function pick(e){for(const r of e.parentNode.children)r.setAttribute('aria-checked',r===e)}</script>"##;

fn page() -> Replay {
    Replay::new(site(vec![html("https://a.test/", FORM)]))
}

macro_rules! tab {
    ($session:ident, $tab:ident) => {
        let $session = Session::new(page());
        let mut $tab = $session
            .open("https://a.test/", LoadOptions::default())
            .unwrap_or_else(|e| panic!("{e}"));
        $tab.observe();
    };
}

macro_rules! act {
    ($tab:ident, $step:expr) => {
        $tab.act($step.parse().unwrap_or_else(|e| panic!("{e}")))
    };
}

/// The ref of the `n`th line of `view` that holds `text`.
fn nth(view: &str, text: &str, n: usize) -> String {
    let line = view.lines().filter(|l| l.contains(text)).nth(n);
    let line = line.unwrap_or_else(|| panic!("{text} {n} is not in\n{view}"));
    let mut words = line.split_whitespace();
    let found = words.find(|w| w.starts_with('e') && w[1..].parse::<u32>().is_ok());
    found.unwrap_or_else(|| panic!("no ref in {line}")).into()
}

fn checked(view: &str) -> Vec<String> {
    let all = view
        .lines()
        .filter(|l| l.contains("radio ") && l.contains(" checked"));
    all.map(|l| nth(l, "", 0)).collect()
}

#[test]
fn a_radio_button_is_chosen_by_its_name_in_its_own_group() {
    tab!(session, tab);
    let view = tab.observe_full();
    let (first, second) = (nth(&view, "\"Standard\"", 0), nth(&view, "\"Standard\"", 1));
    let (own, other) = (nth(&view, "\"Express\"", 1), nth(&view, "\"Express\"", 0));
    act!(tab, format!("select {second} express")).unwrap_or_else(|e| panic!("{e}"));
    let now = checked(&tab.observe_full());
    assert!(now.contains(&own) && now.contains(&first), "{now:?}");
    assert!(!now.contains(&other) && !now.contains(&second), "{now:?}");
    // Of the button itself, and of a group that the page made.
    let (small, large) = (nth(&view, "\"Small\"", 0), nth(&view, "\"Large\"", 0));
    act!(tab, format!("select {other} Express")).unwrap_or_else(|e| panic!("{e}"));
    act!(tab, format!("select {small} Large")).unwrap_or_else(|e| panic!("{e}"));
    let now = checked(&tab.observe_full());
    assert!(now.contains(&other) && now.contains(&large), "{now:?}");
    assert!(!now.contains(&small), "{now:?}");
}

#[test]
fn a_name_that_does_not_fit_one_button_of_the_group_clicks_nothing() {
    tab!(session, tab);
    let view = tab.observe_full();
    let before = checked(&view);
    // Only another group has it.
    let way = nth(&view, "\"Standard\"", 0);
    let e = act!(tab, format!("select {way} None")).expect_err("not in this group");
    assert_eq!(e.kind(), "no_such_option", "{e}");
    assert!(
        e.guidance().contains("\"Standard\", \"Express\""),
        "{}",
        e.guidance()
    );
    assert!(!e.guidance().contains("None"), "{}", e.guidance());
    let small = nth(&view, "\"Small\"", 0);
    let e = act!(tab, format!("select {small} Green")).expect_err("not in this group");
    assert_eq!(e.kind(), "no_such_option", "{e}");
    // Two have it.
    let (a, b) = (nth(&view, "\"Card\"", 0), nth(&view, "\"Card\"", 1));
    let e = act!(tab, format!("select {a} Card")).expect_err("two cards");
    let told = format!("{e}\n{}", e.guidance());
    assert!(told.contains(&a) && told.contains(&b), "{told}");
    assert_eq!(checked(&tab.observe_full()), before);
}

#[test]
fn the_error_of_select_names_the_action_that_works() {
    tab!(session, tab);
    let view = tab.observe_full();
    let e = act!(tab, format!("select {} 70", nth(&view, "slider ", 0))).expect_err("a slider");
    assert!(e.guidance().contains("Use type"), "{}", e.guidance());
    let e = act!(tab, format!("select {} on", nth(&view, "checkbox ", 0))).expect_err("a box");
    assert!(e.guidance().contains("Use click"), "{}", e.guidance());
}

#[test]
fn a_dismissed_dialog_says_how_to_agree() {
    tab!(session, tab);
    let view = tab.observe_full();
    let empty = nth(&view, "\"Empty\"", 0);
    let o = act!(tab, format!("click {empty}")).unwrap_or_else(|e| panic!("{e}"));
    let hint = "dismissed (to agree, repeat the action with dialog \"accept\")";
    assert!(o.to_string().contains(hint), "{o}");
    let click = || Box::new(pageon::Action::Click(empty.clone()));
    for (answer, says) in [("dismiss", "→ dismissed"), ("accept", "→ accepted")] {
        let o = tab
            .act(pageon::Action::WithDialog(click(), answer.into()))
            .unwrap_or_else(|e| panic!("{e}"))
            .to_string();
        assert!(o.contains(says) && !o.contains("to agree"), "{o}");
    }
}
