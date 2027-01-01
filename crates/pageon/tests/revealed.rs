//! Controls that a page shows only under the pointer: the actions of a row, the arrows of a
//! carousel. What no pointer shows stays hidden. Whether `opacity`, `visibility` or `display`
//! hides them makes no difference.

mod common;

use common::{html, site};
use pageon::{Budget, LoadOptions, Replay, Session};

const LIST: &str = r##"<style>
.row { height: 30px } .row .act { opacity: 0 } .row:hover .act { opacity: 1; transition: opacity 0.3s }
.slides button { visibility: hidden } .slides:hover button { visibility: visible }
.title a { opacity: 0; pointer-events: none } .title:hover a { opacity: 1; pointer-events: auto }
.beside + .pin { opacity: 0 } .beside:hover + .pin { opacity: 1 }
.lure { opacity: 0 } .tiny { opacity: 0; width: 0; height: 0; padding: 0; border: 0; overflow: hidden } .tiny:hover { opacity: 1 }
</style>
<div class=row>Plan <span class=act>hidden words <input type=checkbox aria-label="Select Plan"><button onclick="out.textContent='deleted'">Delete Plan</button></span></div>
<div class=slides><p>One</p><button onclick="out.textContent='next'">Next</button></div>
<h2 class=title>Notes <a href="/edit">Edit notes</a><a href="#notes">Permalink</a></h2>
<p class=beside>Beside</p><button class=pin>Pin</button>
<input class=lure aria-label=Website name=website><button class=lure>Win</button><button class=tiny>Tiny</button>
<p id=out>-</p>"##;

fn page(body: &str) -> Replay {
    Replay::new(site(vec![
        html("https://a.test/", body),
        html("https://a.test/edit", "<h1>Editor</h1>"),
    ]))
}

macro_rules! tab {
    ($session:ident, $tab:ident, $env:expr) => {
        let $session = Session::new($env);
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

#[test]
fn what_the_pointer_shows_is_listed() {
    tab!(session, tab, page(LIST));
    let view = tab.observe_full();
    for line in [
        "\"Select Plan\" on-hover\n",
        "\"Delete Plan\" on-hover\n",
        "\"Next\" on-hover\n",
        "\"Edit notes\" on-hover\n",
    ] {
        assert!(view.contains(line), "{line} is not in\n{view}");
    }
    // The text beside them is hidden, and says so.
    assert!(view.contains("hidden-text \"hidden words\"\n"), "{view}");
    assert!(
        !view.contains("link e5") && !view.contains("\"Permalink\""),
        "{view}"
    );
    // Only the page's own rule for what is around it, or under it, counts.
    assert!(!view.contains("Pin"), "{view}");
}

/// The opener of a menu stands for its entries.
#[test]
fn a_menu_is_not_listed_whole() {
    let entries: String = (1..=13)
        .map(|i| format!("<li><a href=/{i}>Entry {i}</a>"))
        .collect();
    let body = format!(
        "<style>.menu ul {{ visibility: hidden }} .menu:hover ul {{ visibility: visible }}</style>
        <div class=menu><a href=/all>Goods</a><ul>{entries}</ul></div>"
    );
    tab!(session, tab, page(&body));
    let view = tab.observe_full();
    assert!(view.contains("\"Goods\" hover:{\"Entry 1\"|"), "{view}");
    assert!(!view.contains("link e2"), "{view}");
    let hovered = act!(tab, "hover \"Goods\"").unwrap_or_else(|e| panic!("{e}"));
    let view = tab.observe_full();
    assert!(view.contains("\"Entry 13\""), "{hovered}\n{view}");
}

#[test]
fn what_no_pointer_shows_stays_hidden() {
    tab!(session, tab, page(LIST));
    let view = tab.observe_full();
    assert!(
        view.contains("flagged hidden-field textbox name:\"website\"\n"),
        "{view}"
    );
    for name in ["Win", "Tiny"] {
        assert!(!view.contains(name), "{name}: {view}");
    }
    let refused = act!(tab, "type \"Website\" me");
    assert!(refused.is_err(), "{refused:?}");
}

#[test]
fn an_action_moves_the_pointer_first() {
    tab!(session, tab, page(LIST));
    for (step, after) in [
        ("click \"Delete Plan\"", "deleted"),
        ("click \"Next\"", "next"),
        ("click \"Select Plan\"", "\"Select Plan\" checked"),
        ("click \"Edit notes\"", "Editor"),
    ] {
        let out = act!(tab, step).unwrap_or_else(|e| panic!("{step}: {e}"));
        let view = tab.observe_full();
        assert!(view.contains(after), "{step}: {out}\n{view}");
    }
}

/// The rules of a frame and of a shadow tree are asked too.
#[test]
fn in_frames_and_shadow_trees_too() {
    for (off, on) in [
        ("opacity:0", "opacity:1"),
        ("display:none", "display:inline"),
    ] {
        let body = format!(
            r#"<iframe srcdoc="<style>p b{{{off}}}p:hover b{{{on}}}</style><p>In <b><button>Framed</button></b></p>" width=300 height=100></iframe>
        <div id=host></div><script>host.attachShadow({{mode: 'open'}}).innerHTML =
        '<style>div button {{ {off} }} div:hover button {{ {on} }}</style><div>S <button>Shadowed</button></div>'</script>"#
        );
        tab!(session, tab, page(&body));
        let view = tab.observe_full();
        for name in ["Framed", "Shadowed"] {
            assert!(
                view.contains(&format!("\"{name}\" on-hover")),
                "{off}: {view}"
            );
            act!(tab, format!("click \"{name}\"")).unwrap_or_else(|e| panic!("{name}: {e}"));
        }
    }
}

const TODO: &str = r##"<style>
li .act { display: none } li:hover .act { display: inline }
.slides button { display: none } .slides:hover button { display: block }
.sub { display: none } .nav:hover .sub { display: block }
.gone { display: none } .click .other { display: none } .click.open .other { display: block }

.wrap { display: contents }
</style>
<ul><li class=milk>Milk <span class=act><b hidden>secret</b><button onclick="out.textContent='no milk'">Delete milk</button></span>
<li>Bread <span class=act>on sale <button onclick="out.textContent='no bread'" aria-label="Delete bread">x</button><input type=checkbox aria-label="Select bread"></span></ul>
<div class=slides><div class=wrap><p>One</p><button onclick="out.textContent='next'">Next</button></div></div>
<div class=gone><button>Lure</button></div><div class=click>More<button class=other>Other</button></div>
<div style="height: 3000px"></div><ul><li>Eggs <button class=act onclick="out.textContent='no eggs'">Delete eggs</button></ul>
<p id=out>-</p>"##;

/// As with the row of a list that gets its button under the pointer.
#[test]
fn what_the_pointer_adds_is_listed() {
    tab!(session, tab, page(TODO));
    let view = tab.observe_full();
    for name in [
        "Delete milk",
        "Delete bread",
        "Select bread",
        "Next",
        "Delete eggs",
    ] {
        assert!(
            view.contains(&format!("\"{name}\" on-hover\n")),
            "{name} is not in\n{view}"
        );
    }
    for name in ["Lure", "Other", "secret", "on sale"] {
        assert!(!view.contains(name), "{name} is in\n{view}");
    }
    for name in ["Lure", "Other"] {
        let refused = act!(tab, format!("click \"{name}\""));
        assert!(refused.is_err(), "{name}: {refused:?}");
    }
}

#[test]
fn an_action_moves_the_pointer_to_what_it_adds() {
    for (step, after) in [
        ("click \"Delete milk\"", "no milk"),
        ("click \"Delete bread\"", "no bread"),
        ("click \"Select bread\"", "\"Select bread\" checked"),
        ("click \"Next\"", "next"),
        ("click \"Delete eggs\"", "no eggs"),
    ] {
        tab!(session, tab, page(TODO));
        let out = act!(tab, step).unwrap_or_else(|e| panic!("{step}: {e}"));
        let view = tab.observe_full();
        assert!(view.contains(after), "{step}: {out}\n{view}");
    }
}

/// A menu of many entries stays behind its opener, and comes when the pointer is there.
#[test]
fn a_menu_that_is_added_is_not_listed_whole() {
    let entries: String = (1..=13)
        .map(|i| format!("<li><a href=/{i}>Entry {i}</a>"))
        .collect();
    let body = format!(
        "<style>.menu ul {{ display: none }} .menu:hover ul {{ display: block }}</style>
        <div class=menu><a href=/all>Goods</a><ul>{entries}</ul></div>"
    );
    tab!(session, tab, page(&body));
    let view = tab.observe_full();
    let named = "link e1 \"Goods\" hover:{\"Entry 1\"|";
    assert!(view.contains(named) && !view.contains("on-hover"), "{view}");
    act!(tab, "hover \"Goods\"").unwrap_or_else(|e| panic!("{e}"));
    let view = tab.observe_full();
    assert!(view.contains("\"Entry 13\""), "{view}");
}

/// Some links alone are a menu too; `find` says how to reach one. Without an opener they are
/// listed.
#[test]
fn a_short_menu_is_named_by_its_opener() {
    let links = "<a href=/q>Quotes</a><a href=/s>Starting</a><a href=/h>Help</a>";
    let body = format!(
        "<style>.sub {{ display: none }} .top:hover .sub {{ display: block }}</style>
        <div class=top><a href=/about>About</a><div class=sub>{links}</div></div>
        <div class=top>Language<div class=sub>{}</div></div>",
        links.replace("</a>", " 2</a>")
    );
    tab!(session, tab, page(&body));
    let view = tab.observe_full();
    let about = "link e1 \"About\" hover:{\"Quotes\"|\"Starting\"|\"Help\"}\n";
    assert!(view.contains(about), "{view}");
    assert!(view.contains("\"Quotes 2\" on-hover"), "{view}");
    let doc = pageon::parse(&body, "https://a.test/");
    let mut episode = pageon_agent::Episode::new(Budget::o200k(4000), pageon_agent::Mode::Diff);
    let found = episode.find(&doc.capture(), "starting", 3);
    assert!(found.contains("hover:\"Starting\""), "{found}");
    act!(tab, "hover \"About\"").unwrap_or_else(|e| panic!("{e}"));
    let view = tab.observe_full();
    assert!(
        view.contains("\"Starting\"\n") && !view.contains("hover:{"),
        "{view}"
    );
}
