//! A page is captured once per state: actions and views between changes share the capture.
//! (Debug builds compare every kept capture with a new one.)
#![allow(clippy::unwrap_used)]

mod common;

use std::rc::Rc;

use common::{find, html, site};
use pageon::{LoadOptions, Session, Viewport};
use pageon_env::Replay;

/// A change a click makes, and what the page then shows.
const CHANGES: [(&str, &str); 13] = [
    ("t.firstChild.data = 'New text'", "New text"),
    ("t.setAttribute('aria-label', 'Labelled')", "Labelled"),
    ("off.hidden = false", "Was hidden"),
    (
        "document.styleSheets[0].insertRule('#css { display: block !important }', 1)",
        "Was unstyled",
    ),
    ("field.value = 'typed'", "typed"),
    ("field.focus()", "focused"),
    ("box.checked = true", "checked"),
    ("dlg.showModal()", "In the dialog"),
    (
        "frame.contentDocument.body.textContent = 'In the frame'",
        "In the frame",
    ),
    ("frame.remove()", ""),
    (
        "root.firstChild.textContent = 'In the shadow'",
        "In the shadow",
    ),
    ("inner.ariaLabel = 'By internals'", "By internals"),
    ("scrollTo(0, 500)", ""),
];

#[test]
fn a_kept_capture_never_hides_a_change() {
    for (change, shows) in CHANGES {
        let body = format!(
            "<style>#css {{ display: none }}</style><h1 id=t>Title</h1><button id=go>Go</button>\
             <button id=no>Nothing</button><p id=off hidden>Was hidden</p><p id=css>Was unstyled</p>\
             <input id=field aria-label=Field><input id=box type=checkbox aria-label=Box>\
             <dialog id=dlg><p>In the dialog</p></dialog><iframe id=frame srcdoc='<p>Framed</p>'></iframe>\
             <div id=host></div><x-inner role=button>x</x-inner><div style='height: 3000px'></div><script>
             const root = host.attachShadow({{ mode: 'closed' }}); root.innerHTML = '<p>Shadow</p>'; let inner;
             customElements.define('x-inner', class extends HTMLElement {{
               constructor() {{ super(); inner = this.attachInternals(); }} }});
             document.getElementById('go').onclick = () => {{ {change} }};</script>"
        );
        let session = Session::new(Replay::new(site(vec![html("https://n.test/", &body)])));
        let mut tab = session
            .open("https://n.test/", LoadOptions::default())
            .unwrap();
        let view = Viewport::default();
        let text = tab.observe();
        let (go, no) = (
            find(&text, "button", "Go"),
            find(&text, "button", "Nothing"),
        );
        assert!(
            shows.is_empty() || !text.contains(shows),
            "{change}\n{text}"
        );
        // The first click moves the focus; the second changes nothing.
        tab.act(format!("click {no}").parse().unwrap()).unwrap();
        let before = tab.document().capture(view);
        tab.act(format!("click {no}").parse().unwrap()).unwrap();
        assert!(
            Rc::ptr_eq(&before, &tab.document().capture(view)),
            "{change}"
        );
        tab.act(format!("click {go}").parse().unwrap()).unwrap();
        let after = tab.document().capture(view);
        assert!(!Rc::ptr_eq(&before, &after));
        let full = tab.observe();
        assert!(full.contains(shows), "{change}\n{full}");
        let json = |c: &pageon::Capture| serde_json::to_string(c).unwrap();
        assert_ne!(json(&before), json(&after), "{change}");
    }
}

#[test]
fn another_viewport_is_another_capture() {
    let doc = pageon::parse("<p>Some words that wrap</p>", "https://n.test/");
    let wide = doc.capture(Viewport::default());
    let narrow = doc.capture(Viewport {
        width: 60,
        height: 100,
    });
    assert!((wide.viewport.width, narrow.viewport.width) == (1280.0, 60.0));
    assert!(narrow.viewport.content_height > 20.0);
}
