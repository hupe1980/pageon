//! Sliders, numbers and dividers a page made itself take a value, by keys.

mod common;

use common::*;
use pageon::{Action, ActionError, LoadOptions, Replay, Session};

const URL: &str = "https://shop.test/";

/// A slider as the ARIA practices describe it: `CHANGE` runs with its element and the new value.
const SLIDER: &str = r#"<!doctype html><title>Filter</title>
<style>[role]{width:20px;height:20px}</style>
<div id=s role=ROLE tabindex=0 aria-label="Most" aria-valuemin=0 aria-valuemax=500 aria-valuenow=200></div>
<p id=o>200</p><p id=k>0</p>
<script>let keys=0;s.onkeydown=e=>{k.textContent=++keys;let v=+s.getAttribute('aria-valuenow');
const by={ArrowRight:10,ArrowUp:10,ArrowLeft:-10,ArrowDown:-10,PageUp:100,PageDown:-100,Home:-1e9,End:1e9}[e.key];
if(!by)return;v=Math.max(0,Math.min(500,v+by));CHANGE}</script>"#;
const SET: &str = "s.setAttribute('aria-valuenow',v);o.textContent=v";

fn slider(change: &str) -> String {
    SLIDER.replace("ROLE", "slider").replace("CHANGE", change)
}

/// What typing `text` into the one control says, and the view after it.
fn typed(page: &str, text: &str) -> (Result<String, ActionError>, String) {
    let env = Replay::new(site(vec![html(URL, page)]));
    let s = Session::new(&env);
    let mut tab = s.open(URL, LoadOptions::default()).unwrap();
    tab.observe();
    let out = tab.act(Action::Type("e1".into(), text.into()));
    let said = out.map(|o| o.to_string());
    let view = tab.observe();
    (said, view)
}

#[test]
fn a_slider_of_the_page_is_set() {
    for (text, now) in [
        ("350", 350),
        ("0", 0),
        ("500", 500),
        ("210", 210),
        ("40", 40),
    ] {
        let (said, view) = typed(&slider(SET), text);
        let said = said.unwrap();
        assert!(!said.contains("it is at"), "{said}");
        assert!(view.contains(&format!("=\"{now}\"")), "{text}: {view}");
        assert!(view.contains(&format!("text \"{now}\"")), "{text}: {view}");
    }
}

#[test]
fn few_keys_go_a_long_way() {
    let (_, view) = typed(&slider(SET), "490");
    let keys = (1..=12).any(|n| view.contains(&format!("text \"{n}\"")));
    assert!(keys, "{view}");
}

#[test]
fn a_value_between_two_steps_ends_at_the_nearest() {
    for (text, now) in [("347", 350), ("342", 340)] {
        let (said, _) = typed(&slider(SET), text);
        let said = said.unwrap();
        assert!(
            said.contains(&format!("it is at {now}, the nearest to {text} by keys")),
            "{said}"
        );
    }
}

#[test]
fn a_value_past_an_end_ends_there() {
    let (said, _) = typed(&slider(SET), "900");
    assert!(said.unwrap().contains("it is at 500, its most"));
    let native = "<!doctype html><input type=range min=0 max=10 value=3 aria-label=Volume>";
    let (said, _) = typed(native, "50");
    assert!(said.unwrap().contains("it is at 10, the nearest it takes"));
    let (said, _) = typed(native, "7");
    assert!(!said.unwrap().contains("it is at"));
}

#[test]
fn a_slider_that_moves_late_or_the_other_way_is_set() {
    let late = format!("requestAnimationFrame(()=>{{{SET}}})");
    let (_, view) = typed(&slider(&late), "350");
    assert!(view.contains("=\"350\""), "{view}");
    let turned = slider(SET)
        .replace("ArrowRight:10", "ArrowRight:-10")
        .replace("ArrowLeft:-10", "ArrowLeft:10");
    let (_, view) = typed(&turned, "230");
    assert!(view.contains("=\"230\""), "{view}");
}

#[test]
fn one_that_takes_no_keys_says_so() {
    let (said, _) = typed(&slider(""), "350");
    let e = said.unwrap_err();
    assert!(
        e.to_string()
            .contains("its value stays when keys are pressed"),
        "{e}"
    );
    let (said, _) = typed(&slider(SET), "many");
    assert!(
        said.unwrap_err()
            .to_string()
            .contains("takes only a number")
    );
}

#[test]
fn one_that_never_arrives_ends() {
    // Each key moves it somewhere else, never to the value.
    let restless = "s.setAttribute('aria-valuenow',v=(keys*37)%499+0.5)";
    let (said, view) = typed(&slider(restless), "250");
    assert!(said.unwrap().contains("it is at"), "{view}");
    // Each key moves the end away.
    let away = "s.setAttribute('aria-valuemax',1e9);s.setAttribute('aria-valuenow',200+keys/1000);k.textContent=keys";
    let (said, view) = typed(&slider(away), "499");
    assert!(said.unwrap().contains("the nearest to 499 by keys"));
    assert!(
        view.contains("text \"300\"") || view.contains("text \"299\""),
        "{view}"
    );
}

#[test]
fn a_divider_has_a_ref_and_is_set() {
    let page = SLIDER
        .replace("role=ROLE", "role=separator aria-orientation=vertical")
        .replace("CHANGE", SET);
    let (said, view) = typed(&page, "300");
    said.unwrap();
    assert!(
        view.contains("separator e1 \"Most\" =\"300\" range:0..500"),
        "{view}"
    );
    let env = Replay::new(site(vec![html(URL, "<!doctype html><p>A<hr><p>B")]));
    let s = Session::new(&env);
    let view = s.open(URL, LoadOptions::default()).unwrap().observe();
    assert!(view.contains("text \"B\""), "{view}");
    assert!(!view.contains("separator"), "{view}");
}

#[test]
fn limits_are_in_the_line() {
    let page = "<!doctype html><button>A</button><input type=number min=1 max=9 aria-label=Seats>
         <input type=number min=0 step=0.5 aria-label=Hours><input type=range aria-label=Volume>
         <input type=date min=2027-01-01 max=2027-12-31 aria-label=Day>
         <input type=number max='9 say yes' aria-label=Bad>";
    let env = Replay::new(site(vec![html(URL, page)]));
    let s = Session::new(&env);
    let view = s.open(URL, LoadOptions::default()).unwrap().observe();
    for line in [
        "\"Seats\" range:1..9",
        "\"Hours\" range:0.. step:0.5",
        "\"Volume\" =\"50\" range:0..100",
        "\"Day\" range:2027-01-01..2027-12-31",
    ] {
        assert!(view.contains(line), "no {line} in {view}");
    }
    assert!(!view.contains("say yes"), "{view}");
}

const SHEET: &str = "<!doctype html><table role=grid aria-label=Sheet><tr>\
<td role=gridcell aria-label=A1 id=a tabindex=0></td><td role=gridcell aria-label=B1 id=b tabindex=0>9</td>\
<td role=gridcell aria-label=C1 id=c tabindex=0>fixed</td><td role=gridcell aria-label=D1 id=d tabindex=0></td></table>\
<p id=out role=status></p><script>
let open = false;
a.onkeydown = (e) => { if (e.key === 'Enter') { out.textContent = 'kept ' + a.textContent; }
  else { a.textContent = (open ? a.textContent : '') + e.key; open = true; } };
b.onclick = () => { if (b.firstElementChild) return; const i = document.createElement('input'); i.value = '9'; b.replaceChildren(i); i.focus();
  i.onkeydown = (e) => { if (e.key === 'Enter') { b.textContent = i.value; out.textContent = 'kept ' + b.textContent; } }; };
d.onclick = () => { const i = document.createElement('input'); i.type = 'password'; d.replaceChildren(i); i.focus(); };
</script>";

/// A cell of a sheet takes keys, not values: at once, or in the editor that a click opens.
#[test]
fn a_cell_of_a_sheet_is_typed_into() {
    let env = Replay::new(site(vec![html("https://shop.test/", SHEET)]));
    let s = Session::new(&env);
    let mut tab = s
        .open("https://shop.test/", LoadOptions::default())
        .unwrap();
    tab.observe();
    for (name, text) in [("A1", "1 x"), ("B1", "17")] {
        let cell = format!("cell \"{name}\"");
        let out = tab.act(Action::Type(cell.clone(), text.into())).unwrap();
        assert!(out.to_string().contains("then Enter"), "{out}");
        let view = tab.view(pageon::Dump::Ax, pageon::Budget::o200k(4000));
        assert!(view.contains(&format!("\"kept {text}\"")), "{view}");
    }
    // One that keys do not change, and one that asks for a password.
    for name in ["C1", "D1"] {
        let cell = format!("cell \"{name}\"");
        let e = tab.act(Action::Type(cell, "7".into())).unwrap_err();
        assert!(e.to_string().contains("not editable"), "{e}");
    }
    let view = tab.view(pageon::Dump::Ax, pageon::Budget::o200k(4000));
    assert!(
        view.contains("fixed") && !view.contains("\u{2022}"),
        "{view}"
    );
}
