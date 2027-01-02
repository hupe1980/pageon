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
            navigator: pageon_env::Profile::agent().navigator(),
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

/// The value of `p` on `#id`, as a script reads it.
const STYLE: &str = "const at = (id, p, pseudo) => getComputedStyle(document.getElementById(id), pseudo)[p];
     const into = (id, html) => { const d = document.createElement('div'); d.innerHTML = html; document.getElementById(id).append(d); };";

#[test]
fn shorthands_come_from_styles_without_a_layout() {
    let (mut e, realm) = engine();
    let got = eval(
        &mut e,
        realm,
        &format!(
            "{STYLE} const a = document.getElementById('a');
             a.style.cssText = 'overflow:hidden auto;gap:8px 4px;border:2px solid red;place-items:flex-start;flex:1 2 0%';
             [at('a', 'overflow'), at('a', 'gap'), at('a', 'border'), at('a', 'placeItems'), at('a', 'flex'), at('a', 'nonsense') ?? null]"
        ),
    );
    assert_eq!(
        got,
        json!([
            "hidden auto",
            "8px 4px",
            "2px solid rgb(255, 0, 0)",
            "flex-start",
            "1 2 0%",
            null
        ])
    );
    assert_eq!(e.layouts(realm), 0, "no layout for shorthands");
}

#[test]
fn elements_in_a_hidden_subtree_have_the_style_they_would_have() {
    let (mut e, realm) = engine();
    let got = eval(
        &mut e,
        realm,
        &format!(
            "{STYLE} into('n', '<style>.k{{color:red;width:50%;margin:3px;overflow:hidden}} .k::before{{content:\"!\"}} b{{--x:7}}</style><p class=k id=k><b id=b>x</b></p>');
             const read = () => [at('k', 'display'), at('k', 'color'), at('k', 'overflow'), at('b', 'display'), at('b', 'color'),
                 getComputedStyle(document.getElementById('b')).getPropertyValue('--x'), at('k', 'content', '::before')];
             const first = read();
             document.getElementById('k').className = '';
             const second = read();
             document.getElementById('n').style.color = 'blue';
             [first, second, read(), document.getElementById('k').clientTop]"
        ),
    );
    let plain = |color: &str| json!(["block", color, "visible", "inline", color, "7", "none"]);
    assert_eq!(
        got,
        json!([
            [
                "block",
                "rgb(255, 0, 0)",
                "hidden",
                "inline",
                "rgb(255, 0, 0)",
                "7",
                "\"!\""
            ],
            plain("rgb(0, 0, 0)"),
            plain("rgb(0, 0, 255)"),
            0
        ])
    );
    assert_eq!(e.layouts(realm), 0, "no layout for hidden elements");
    // Sizes have no used value without a box: the computed one answers.
    let sizes = eval(
        &mut e,
        realm,
        "document.getElementById('k').className = 'k'; [at('k', 'width'), at('k', 'margin'), at('k', 'marginTop')]",
    );
    assert_eq!(sizes, json!(["50%", "3px", "3px"]));
}

#[test]
fn an_element_moved_in_and_out_of_a_hidden_subtree_has_the_style_of_its_place() {
    let (mut e, realm) = engine();
    let got = eval(
        &mut e,
        realm,
        &format!(
            "{STYLE} into('a', '<style>#a i{{color:red}} #n i{{color:lime}}</style><u id=u><i id=i>x</i></u>');
             const u = document.getElementById('u'), r = [at('i', 'color')];
             document.getElementById('n').append(u); r.push(at('i', 'color'));
             document.getElementById('a').append(u); r.push(at('i', 'color'));
             document.getElementById('n').append(u); document.getElementById('n').style.display = 'block'; r.push(at('i', 'color'));
             u.remove(); r.push(getComputedStyle(u).color); r"
        ),
    );
    assert_eq!(
        got,
        json!([
            "rgb(255, 0, 0)",
            "rgb(0, 255, 0)",
            "rgb(255, 0, 0)",
            "rgb(0, 255, 0)",
            ""
        ])
    );
}

#[test]
fn reading_a_style_leaves_scrolled_elements_where_they_are() {
    let (mut e, realm) = engine();
    let got = eval(
        &mut e,
        realm,
        "const a = document.getElementById('a');
         a.style.cssText = 'height:50px;overflow:auto';
         a.innerHTML = '<p style=\"height:500px\">long</p>';
         a.scrollTop = 120;
         const r = [a.scrollTop];
         a.style.color = 'red'; r.push(getComputedStyle(a).overflow, a.scrollTop);
         a.style.color = 'blue'; r.push(a.clientTop, a.scrollTop); r",
    );
    assert_eq!(got, json!([120, "auto", 120, 0, 120]));
}
