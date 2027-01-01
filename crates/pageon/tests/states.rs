//! Pseudo-classes follow what the agent and the page do, in styles and in scripts alike.

mod common;

use common::*;
use pageon::{Budget, LoadOptions, Mode, Replay, Session, Tab};
use pageon_env::Env;
use serde_json::{Value, json};

fn open<'s, E: Env>(session: &'s Session<E>, url: &str) -> (Tab<'s, E>, String) {
    let mut tab = session
        .open(url, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    tab.set_view(Budget::o200k(4000), Mode::Full);
    let obs = tab.observe();
    (tab, obs)
}

fn act<E: Env>(tab: &mut Tab<'_, E>, a: &str) -> pageon::Outcome {
    tab.act(a.parse().unwrap_or_else(|e| panic!("{e}")))
        .unwrap_or_else(|e| panic!("{a}: {e} ({})", e.guidance()))
}

/// Menus and hints that only a stylesheet opens.
#[test]
fn a_menu_opens_while_it_is_hovered() {
    let page = "<!doctype html><style>
          .menu ul { display: none } .menu:hover ul { display: block }
          .hint { display: none } form:focus-within .hint { display: block }
        </style>
        <div class=menu><button>Products</button><ul><li><a href=/pro>Pageon Pro</a></ul></div>
        <form><input aria-label=Code><p class=hint>Six digits</p></form><button>Elsewhere</button>";
    let session = Session::new(Replay::new(site(vec![html("https://m.test/", page)])));
    let (mut tab, obs) = open(&session, "https://m.test/");
    assert!(
        obs.contains("\"Pageon Pro\" on-hover") && !obs.contains("Six digits"),
        "{obs}"
    );
    let idle = act(
        &mut tab,
        &format!("hover {}", find(&obs, "button", "Elsewhere")),
    );
    assert!(idle.no_effect, "{idle}");
    let opened = act(
        &mut tab,
        &format!("hover {}", find(&obs, "button", "Products")),
    );
    assert!(!opened.no_effect, "{opened}");
    let obs = tab.observe();
    assert!(obs.contains("\"Pageon Pro\"\n"), "{obs}");
    act(
        &mut tab,
        &format!("click {}", find(&obs, "textbox", "Code")),
    );
    let obs = tab.observe();
    assert!(obs.contains("Six digits"), "{obs}");
    let closed = obs.contains("\"Pageon Pro\" on-hover");
    assert!(closed, "the menu stayed open:\n{obs}");
    act(
        &mut tab,
        &format!("click {}", find(&obs, "button", "Elsewhere")),
    );
    let obs = tab.observe();
    assert!(!obs.contains("Six digits"), "the hint stayed:\n{obs}");
}

/// What `script` returns, as JSON, after a load of `url`.
fn run(url: &str, body: &str, script: &str) -> Value {
    let page = format!(
        "<!doctype html>{body}<pre id=out></pre><script>
const $ = (i) => document.getElementById(i);
const all = (s) => [...document.querySelectorAll(s)].map((e) => e.id || e.localName).join(' ');
const run = () => {{ {script} }};
addEventListener('load', () => setTimeout(() => {{ $('out').textContent = JSON.stringify(run()) }}));
</script>"
    );
    let env = Replay::new(site(vec![html(url, &page)]));
    let doc = pageon::load(url, &env, LoadOptions::default()).unwrap_or_else(|e| panic!("{e}"));
    serde_json::from_str(&text_of(&doc, "out"))
        .unwrap_or_else(|e| panic!("{e}: {:?}", doc.errors()))
}

#[test]
fn selectors_read_the_live_state() {
    let v = run(
        "https://s.test/",
        "<input type=checkbox id=a><input type=checkbox id=b checked>
         <select><option id=o1>1<option id=o2>2</select><input id=ph placeholder=x><input id=p2 placeholder=y>
         <fieldset disabled id=f><legend><input id=leg></legend><input id=dis></fieldset>
         <my-x id=u></my-x><div contenteditable id=ce><b id=in></b></div>
         <input type=radio name=g id=g1><input type=radio name=h id=h1 checked>
         <progress id=pr></progress>",
        "const out = [all(':checked')];
         $('a').checked = true; $('b').checked = false; $('o2').selected = true; $('ph').value = 'typed';
         $('b').indeterminate = true;
         out.push(all(':checked'), all(':placeholder-shown'), all(':disabled'), all('div:read-write, b:read-write'),
           all(':not(:defined)'), all(':indeterminate'), all(':default'), $('b').indeterminate);
         customElements.define('my-x', class extends HTMLElement {});
         out.push(all(':not(:defined)'));
         return out",
    );
    assert_eq!(
        v,
        json!([
            "b o1 h1", "a o2 h1", "p2", "f dis", "ce in", "u", "b g1 pr", "b h1", true, ""
        ])
    );
}

#[test]
fn styles_and_scripts_give_one_answer() {
    let v = run(
        "https://s.test/#t",
        "<style>:target { color: rgb(1, 1, 1) } #i:focus { color: rgb(2, 2, 2) } #n:out-of-range { color: rgb(3, 3, 3) }
          p:lang(de) { color: rgb(4, 4, 4) } #c:indeterminate { color: rgb(5, 5, 5) } #r:in-range { color: rgb(6, 6, 6) }</style>
         <h2 id=t>t</h2><input id=i><input id=n type=number max=5 value=9><input id=r type=number max=5 value=3>
         <section lang=de-AT><p id=l>x</p></section><p id=m lang=en>y</p><input type=checkbox id=c>",
        "$('i').focus(); $('c').indeterminate = true;
         const css = (i) => getComputedStyle($(i)).color.replace(/\\D+/g, ' ').trim();
         const out = ['t', 'i', 'n', 'l', 'm', 'c', 'r'].map(css);
         out.push(all(':target'), all(':focus'), all(':focus-within'), all(':out-of-range'), all(':in-range'), all('p:lang(de)'));
         $('i').blur(); $('c').indeterminate = false; $('n').value = '4'; $('l').parentNode.lang = 'fr';
         return [out, ['i', 'n', 'l', 'c'].map(css), all(':focus')]",
    );
    assert_eq!(
        v,
        json!([
            [
                "1 1 1",
                "2 2 2",
                "3 3 3",
                "4 4 4",
                "0 0 0",
                "5 5 5",
                "6 6 6",
                "t",
                "i",
                "html body i",
                "n",
                "r",
                "l"
            ],
            ["0 0 0", "0 0 0", "0 0 0", "0 0 0"],
            ""
        ])
    );
}

/// Neither checked nor unchecked: the view says so, and a click decides it.
#[test]
fn an_indeterminate_box_shows_as_mixed() {
    let page = "<!doctype html><label><input type=checkbox id=c> All rows</label>
        <script>document.getElementById('c').indeterminate = true</script>";
    let session = Session::new(Replay::new(site(vec![html("https://b.test/", page)])));
    let (mut tab, obs) = open(&session, "https://b.test/");
    assert!(obs.contains("mixed"), "{obs}");
    act(
        &mut tab,
        &format!("click {}", find(&obs, "checkbox", "All rows")),
    );
    let obs = tab.observe();
    assert!(!obs.contains("mixed") && obs.contains("checked"), "{obs}");
}
