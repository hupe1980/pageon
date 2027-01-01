//! Controls that a page shows only under the pointer: the actions of a row, the arrows of a
//! carousel. What no pointer shows stays hidden.

mod common;

use common::{html, site};
use pageon::{LoadOptions, Replay, Session};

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
    assert!(view.contains("\"Goods\""), "{view}");
    assert!(!view.contains("Entry"), "{view}");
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
    let body = r#"<iframe srcdoc="<style>p b{opacity:0}p:hover b{opacity:1}</style><p>In <b><button>Framed</button></b></p>" width=300 height=100></iframe>
        <div id=host></div><script>host.attachShadow({mode: 'open'}).innerHTML =
        '<style>div button { opacity: 0 } div:hover button { opacity: 1 }</style><div>S <button>Shadowed</button></div>'</script>"#;
    tab!(session, tab, page(body));
    let view = tab.observe_full();
    for name in ["Framed", "Shadowed"] {
        assert!(view.contains(&format!("\"{name}\" on-hover")), "{view}");
        act!(tab, format!("click \"{name}\"")).unwrap_or_else(|e| panic!("{name}: {e}"));
    }
}
