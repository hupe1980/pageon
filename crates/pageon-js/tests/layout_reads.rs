//! Reads that need no layout run none: border insets come from styles, and changes outside
//! the document (a subtree a script builds before inserting it) keep the last layout.

use std::cell::RefCell;
use std::rc::Rc;

use pageon_js::{Engine, Limits, RealmConfig};
use serde_json::{Value, json};

const PAGE: &str = r#"<!doctype html><div id=a style="border:3px solid;border-left-width:5px;width:100px">x</div>
<span id=s style="border:2px solid">y</span><div id=n style="display:none;border:4px solid"></div>"#;

fn engine() -> (Engine, usize) {
    let mut e = Engine::new(0, 1, Limits::default());
    let dom = pageon_dom::parse_document(PAGE, pageon_dom::ParseOptions::default());
    let realm = e.add_realm(
        Rc::new(RefCell::new(dom)),
        RealmConfig {
            url: "https://a.test/".into(),
            origin: "https://a.test".into(),
            navigator: pageon_env::Profile::Agent.navigator(),
            viewport: pageon_layout::Viewport::default(),
            stylesheets: Vec::new(),
            client: pageon_net::Client::top(
                &url::Url::parse("https://a.test/").unwrap_or_else(|e| panic!("{e}")),
            ),
            net: Rc::default(),
            accept_dialogs: false,
            crypto_key: [7; 32],
        },
    );
    (e, realm)
}

fn eval(e: &mut Engine, ctx: usize, src: &str) -> Value {
    let h = e
        .evaluate(ctx, src)
        .unwrap_or_else(|t| panic!("{}: {src}", t.text));
    e.describe(ctx, h, true)
        .unwrap_or_else(|err| panic!("{err}"))
        .get("value")
        .cloned()
        .unwrap_or(Value::Null)
}

#[test]
fn border_insets_come_from_styles_without_a_layout() {
    let (mut e, realm) = engine();
    assert_eq!(e.layouts(realm), 0);
    let insets = eval(
        &mut e,
        realm,
        "const q = (id) => document.getElementById(id);
         [q('a').clientLeft, q('a').clientTop, q('s').clientLeft, q('n').clientTop]",
    );
    // An inline box and an element without a box have none.
    assert_eq!(insets, json!([5, 3, 0, 0]));
    assert_eq!(e.layouts(realm), 0, "no layout for border insets");
}

#[test]
fn a_subtree_built_outside_the_document_keeps_the_last_layout() {
    let (mut e, realm) = engine();
    assert_eq!(
        eval(&mut e, realm, "document.getElementById('a').offsetWidth"),
        json!(108)
    );
    let laid = e.layouts(realm);
    assert_eq!(laid, 1);
    let width = eval(
        &mut e,
        realm,
        "globalThis.d = document.createElement('div');
         d.className = 'x';
         d.setAttribute('style', 'width:40px');
         d.appendChild(document.createTextNode('hi'));
         document.getElementById('a').offsetWidth",
    );
    assert_eq!(width, json!(108));
    assert_eq!(
        e.layouts(realm),
        laid,
        "changes outside the document need no layout"
    );
    // Inserted, it is laid out.
    let inserted = eval(&mut e, realm, "document.body.appendChild(d); d.offsetWidth");
    assert_eq!(inserted, json!(40));
    assert_eq!(e.layouts(realm), laid + 1);
}

#[test]
fn computed_styles_that_do_not_depend_on_layout_need_none() {
    let (mut e, realm) = engine();
    let values = eval(
        &mut e,
        realm,
        "const s = getComputedStyle(document.getElementById('a'));
         [s.color, s.borderTopWidth, s.display]",
    );
    assert_eq!(values, json!(["rgb(0, 0, 0)", "3px", "block"]));
    assert_eq!(e.layouts(realm), 0, "no layout for values styles answer");
    // A used value does need one.
    let height = eval(
        &mut e,
        realm,
        "getComputedStyle(document.getElementById('a')).height",
    );
    assert_ne!(height, json!("auto"));
    assert_eq!(e.layouts(realm), 1);
}
