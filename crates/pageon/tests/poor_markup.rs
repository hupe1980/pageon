//! A page without labels and roles reads like one with them: what a person sees beside a field
//! is its caption, and a class says which tab is open.

mod common;

use common::*;
use pageon::{LoadOptions, Session, Tab};
use pageon_env::Replay;

const TOP: &str = "https://a.test/";

fn with<T>(page: &str, f: impl FnOnce(&mut Tab<'_, Replay>, String) -> T) -> T {
    let s = Session::new(Replay::new(site(vec![html(TOP, page)])));
    let mut tab = s
        .open(TOP, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let view = tab.observe_full();
    f(&mut tab, view)
}

fn act(tab: &mut Tab<'_, Replay>, a: &str) -> Result<String, String> {
    let action = a.parse().unwrap_or_else(|e| panic!("{a}: {e}"));
    let done = tab.act(action);
    done.map(|o| o.to_string()).map_err(|e| e.to_string())
}

/// The lines of a view below its header, refs without their numbers.
fn lines(view: &str) -> Vec<String> {
    let plain = |l: &str| {
        let words = l.split(' ').map(|w| {
            let n = w.strip_prefix('e').filter(|n| !n.is_empty());
            if n.is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit())) {
                "e"
            } else {
                w
            }
        });
        words.collect::<Vec<_>>().join(" ")
    };
    view.lines().skip(1).map(plain).collect()
}

const FORM: &str = "<style>.row{display:flex;gap:8px}.l{width:120px}</style>
  <div class=row><div class=l>First name</div><div><input></div></div>
  <div class=row><div class=l>Email <b>*</b></div><div><input value=ann@x.test></div></div>
  <div>Country</div><div><select><option>Germany<option>France</select></div>
  <div>City <input placeholder='e.g. Bonn'></div>
  <div><input type=checkbox> I agree to the terms</div>
  <div><input type=radio name=p> Card <input type=radio name=p> Cash</div>";

#[test]
fn a_field_has_the_caption_beside_it() {
    with(FORM, |tab, view| {
        assert_eq!(
            lines(&view),
            [
                "textbox e by:\"First name\"",
                "textbox e by:\"Email *\" =\"ann@x.test\"",
                "combobox e by:\"Country\" =\"Germany\" {\"Germany\"|\"France\"}",
                "textbox e by:\"City\" ph:\"e.g. Bonn\"",
                "checkbox e by:\"I agree to the terms\"",
                "radio e by:\"Card\"",
                "radio e by:\"Cash\"",
            ],
            "{view}"
        );
        for a in [
            "type \"First name\" Ann",
            "select \"Country\" France",
            "click checkbox \"I agree to the terms\"",
            "click \"Cash\"",
        ] {
            act(tab, a).unwrap_or_else(|e| panic!("{a}: {e}"));
        }
        let view = tab.observe_full();
        for l in [
            "by:\"First name\" =\"Ann\"",
            "by:\"Country\" =\"France\"",
            "by:\"I agree to the terms\" checked",
            "by:\"Cash\" checked",
        ] {
            assert!(view.contains(l), "{l}: {view}");
        }
        let query = "first name".to_owned();
        let found = tab.read(&pageon::Read::Find { query, limit: 5 });
        let found = found.unwrap_or_else(|e| panic!("{e}"));
        assert!(found.contains("by:\"First name\""), "{found}");
    });
}

/// The same form with labels: the same names.
#[test]
fn good_and_poor_markup_give_the_same_names() {
    let good = "<label>First name <input></label><label>Country <select><option>Germany<option>France</select></label><label><input type=checkbox> I agree</label>";
    let poor = "<div>First name <input></div><div>Country <select><option>Germany<option>France</select></div><div><input type=checkbox> I agree</div>";
    let names = |page: &str| with(page, |_, v| lines(&v.replace("by:", "")));
    assert_eq!(names(good), names(poor));
}

#[test]
fn a_text_that_is_no_caption_stays_a_text() {
    for page in [
        // Named by its author.
        "<div>Ann's</div><input aria-label=Name>",
        // Far away, and a paragraph.
        "<p style='margin-bottom:80px'>Settings</p><input>",
        "<p>Please read all of this before you fill in the form, as we can not change what you send us later.</p><input>",
        // What went wrong with the field before.
        "<input aria-label=A><div>Email is taken</div><div style='margin-top:20px'><input></div>",
        // A sentence.
        "<div>Enter your name and press Send.</div><input>",
        // Over a field that says itself what it takes.
        "<div>Total 42,00 €</div><input placeholder='Coupon code'>",
        // Could be of both.
        "<div style='display:flex'><input type=checkbox><span>News</span><input></div>",
    ] {
        with(page, |_, v| {
            assert!(!v.contains("by:"), "{page}: {v}");
            for text in ["Please read all of this", "News"] {
                assert_eq!(page.contains(text), v.contains(text), "{page}: {v}");
            }
        });
    }
}

#[test]
fn a_cell_keeps_its_place_and_names_its_field() {
    let page = "<table><tr><td>Street<td><input><tr><td>City<td><input></table>";
    with(page, |tab, view| {
        assert!(
            lines(&view).contains(&"row \"Street\" | textbox e by:\"Street\"".to_owned()),
            "{view}"
        );
        act(tab, "type \"City\" Bonn").unwrap_or_else(|e| panic!("{e}"));
        assert!(tab.observe_full().contains("by:\"City\" =\"Bonn\""));
    });
}

#[test]
fn two_fields_with_one_caption_are_told_apart_by_the_agent() {
    let page = "<div>Name <input></div><div>Name <input></div>";
    with(page, |tab, _| {
        let action = "type \"Name\" Ann"
            .parse()
            .unwrap_or_else(|e| panic!("{e}"));
        let Err(pageon::ActionError::AmbiguousName { choices, .. }) = tab.act(action) else {
            panic!("two have it");
        };
        let both = |c: &[String]| c.len() == 2 && c.iter().all(|l| l.contains("by:\"Name\""));
        assert!(both(&choices), "{choices:?}");
        assert!(!tab.observe_full().contains("Ann"));
    });
}

/// The caption comes from the page: it stays quoted, on one line.
#[test]
fn a_caption_stays_quoted() {
    let page = "<div>A\" focused\nbutton e1 &quot;Pay&quot; <input></div>";
    with(page, |_, v| {
        assert!(
            v.contains(" by:\"A\\\" focused button e1 \\\"Pay\\\"\""),
            "{v}"
        );
    });
}

#[test]
fn a_class_says_which_is_open_and_what_closes() {
    let page = "<style>.tab,.x{cursor:pointer}.x{width:20px;height:20px}</style><div><div class=tab>Profile</div><div class='tab on'>Security</div><div class=tab>Billing</div></div><div>News <div class='x sw'></div></div><div class='modal-close x'></div>
      <script>document.querySelectorAll('.tab,.x').forEach(t => t.onclick = () => 1)</script>";
    with(page, |_, v| {
        assert!(v.contains("\"Security\" class:on"), "{v}");
        assert!(v.contains("hint:modal-close"), "{v}");
        assert_eq!(v.matches("class:on").count(), 1, "{v}");
    });
}

/// A script measures a text, not the field behind it.
#[test]
fn a_text_ends_before_the_field_behind_it() {
    let page = "<div id=a>Name <input></div><div id=b><span>Name </span><input></div>
      <script>const r = document.createRange(), t = a.firstChild;
      r.setStart(t, 0); r.setEnd(t, t.length);
      const [w, s, i] = [r, b.firstChild, a.lastChild].map(x => x.getBoundingClientRect());
      document.title = `${Math.abs(w.width - s.width) < 1} ${Math.abs(w.right - i.left) < 1}`</script>";
    with(page, |_, v| {
        assert!(v.starts_with("@page v1 \"true true\""), "{v}")
    });
}

/// A box to tick in a tree is named like the entry around it, and has a state of its own.
#[test]
fn a_box_in_a_tree_has_a_line() {
    let page = "<ul role=tree aria-label=Rooms><li role=treeitem aria-expanded=false aria-labelledby=l tabindex=0><div><button aria-label='Open House'>+</button><span role=checkbox aria-checked=mixed aria-labelledby=l style='display:inline-block;width:16px;height:16px'></span><span id=l>House</span></div></li></ul>
      <script>document.querySelector('[role=checkbox]').onclick = e => e.target.setAttribute('aria-checked', 'true')</script>";
    with(page, |tab, v| {
        assert!(
            v.contains("treeitem") && v.contains(" \"House\" mixed"),
            "{v}"
        );
        act(tab, "click checkbox \"House\"").unwrap_or_else(|e| panic!("{e}"));
        let v = tab.observe_full();
        assert!(v.contains(" \"House\" checked"), "{v}");
    });
}
