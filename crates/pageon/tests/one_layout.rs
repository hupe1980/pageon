//! A page is laid out once: views read the layout its scripts measure with.
#![allow(clippy::unwrap_used)]

mod common;

use common::{find, html, site};
use pageon::{Budget, Dump, LoadOptions, Mode, Session, Viewport};
use pageon_env::Replay;

const PAGE: &str = "<style>
  .card { width: 200px; padding: 5px } .off { display: none } .wide { width: 300px }
  #box { height: 60px; overflow: auto } #pin { position: fixed; top: 10px; left: 400px }
  @container (min-width: 250px) { .in { height: 30px } }
</style>
<h1 id=t>Title</h1><div id=box><p>One</p><p>Two</p><p>Three</p><p>Four</p></div>
<div class=card id=a>A</div><div class=card id=b style='container-type: inline-size'><i class=in style='display: block'>B</i></div>
<div id=pin>Pinned</div><ul id=list><li>First</li></ul><iframe srcdoc='<p>Framed</p>' width=250></iframe>
<button id=go>Go</button><p id=gone>Gone</p>";

const CHANGES: [&str; 10] = [
    "",
    "document.getElementById('gone').remove()",
    "document.getElementById('a').classList.add('off')",
    "document.getElementById('b').classList.add('wide')",
    "document.getElementById('list').append(Object.assign(document.createElement('li'), { textContent: 'Second' }))",
    "document.getElementById('box').scrollTop = 25",
    "document.getElementById('pin').hidden = true",
    "document.querySelector('iframe').width = 400",
    "document.head.append(Object.assign(document.createElement('style'), { textContent: 'h1 { margin: 50px }' }))",
    "document.getElementById('t').firstChild.data = 'A much longer title '.repeat(20); scrollTo(0, 40)",
];

/// Every box, and what lies on top at a grid of points.
fn seen(doc: &pageon::Document) -> String {
    let l = doc.layout(Viewport::default());
    let mut out = doc.boxes(Viewport::default());
    for y in (0..700).step_by(13) {
        for x in (0..1000).step_by(37) {
            out += &format!("{:?} ", l.element_at(x as f32, y as f32));
        }
    }
    out
}

#[test]
fn a_view_equals_a_layout_from_nothing() {
    for measured in ["", "document.body.offsetHeight;"] {
        let mut all = String::new();
        for change in CHANGES {
            all += &format!("{measured}{change};");
            for script in [change, &all] {
                let body = format!("{PAGE}<script>{measured}{script}</script>");
                let log = site(vec![html("https://n.test/", &body)]);
                let doc =
                    pageon::load("https://n.test/", &Replay::new(log), Default::default()).unwrap();
                let mut own = doc.clone();
                own.dom_mut();
                assert_eq!(seen(&doc), seen(&own), "{script}");
            }
        }
    }
}

#[test]
fn the_view_after_an_action_updates_the_scripts_layout() {
    let body = format!(
        "{PAGE}<script>document.getElementById('go').onclick = () => {{ document.getElementById('t').textContent = 'Clicked' }}; document.body.offsetHeight</script>"
    );
    let session = Session::new(Replay::new(site(vec![html("https://n.test/", &body)])));
    let mut tab = session
        .open("https://n.test/", LoadOptions::default())
        .unwrap();
    tab.set_view(Budget::o200k(4000), Mode::Full);
    let obs = tab.observe();
    let click = format!("click {}", find(&obs, "button", "Go"));
    tab.act(click.parse().unwrap()).unwrap();
    assert!(tab.observe().contains("Clicked"));
    let mut own = tab.document().clone();
    own.dom_mut();
    assert_eq!(seen(tab.document()), seen(&own));
    let causes = tab.view(Dump::Layouts, Viewport::default(), Budget::o200k(4000));
    let row: Vec<&str> = causes
        .lines()
        .find(|l| l.starts_with("view "))
        .unwrap_or_else(|| panic!("no view in\n{causes}"))
        .split_whitespace()
        .collect();
    let (asks, layouts): (u32, u32) = (row[1].parse().unwrap(), row[5].parse().unwrap());
    assert!(asks > 3 && layouts <= 2, "{causes}");
}
