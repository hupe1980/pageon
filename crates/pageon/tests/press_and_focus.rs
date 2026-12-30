//! A press and the focus go as in a browser: what a page does while the button is down
//! (cancel, make inert, cover, remove) decides what follows.

mod common;

use common::*;
use pageon::{LoadOptions, Session, Tab};
use pageon_env::{Env, Replay};

const TOP: &str = "https://a.test/";
/// Lists the events it hears, with their targets, in `#log`.
const LISTEN: &str = "<p id=log style='position:fixed;bottom:0;pointer-events:none'></p><script>const says = [], say = t => { says.push(t); document.getElementById('log').textContent = says.join(' ') };\
    for (const t of ['pointerdown', 'mousedown', 'pointerup', 'mouseup', 'click', 'focusin', 'focusout'])\
      document.addEventListener(t, e => say(t + ':' + (e.target.id || e.target.localName)), true);</script>";

fn with<T>(page: &str, f: impl FnOnce(&mut Tab<'_, Replay>) -> T) -> T {
    let page = format!("{LISTEN}{page}");
    let s = Session::new(Replay::new(site(vec![html(TOP, &page)])));
    let mut tab = s
        .open(TOP, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let r = f(&mut tab);
    assert!(
        tab.document().errors().is_empty(),
        "{:?}",
        tab.document().errors()
    );
    r
}

fn act<E: Env>(tab: &mut Tab<'_, E>, a: &str) {
    tab.act(a.parse().unwrap_or_else(|e| panic!("{a}: {e}")))
        .unwrap_or_else(|e| panic!("{a}: {e}"));
}

fn click<E: Env>(tab: &mut Tab<'_, E>, name: &str) {
    let r = find(&tab.observe_full(), "button", name);
    act(tab, &format!("click {r}"));
}

fn log<E: Env>(tab: &Tab<'_, E>) -> String {
    text_of(tab.document(), "log")
}

/// As Radix: the menu opens on `pointerdown`, which is cancelled, and takes the focus.
#[test]
fn a_cancelled_press_has_no_mouse_events_and_leaves_the_focus() {
    let page = "<button id=b>Menu</button><div id=m tabindex=-1 hidden>Items</div><script>\
        const b = document.getElementById('b'), m = document.getElementById('m');\
        b.onpointerdown = e => { m.hidden = false; m.focus(); e.preventDefault() };\
        m.onblur = () => m.hidden = true;</script>";
    with(page, |tab| {
        click(tab, "Menu");
        assert_eq!(log(tab), "pointerdown:b focusin:m pointerup:b click:b");
        assert!(tab.observe_full().contains("Items"));
        // The next press is an ordinary one.
        act(tab, "click 5,700");
        assert!(log(tab).contains("mousedown:"), "{}", log(tab));
    });
}

/// As React Aria: the list opens on `pointerdown` and the rest of the page is inert.
#[test]
fn an_inert_button_does_not_take_the_focus_from_the_list() {
    let page = "<div id=rest><button id=b>List</button></div><div id=m tabindex=-1 hidden>Items</div><script>\
        const m = document.getElementById('m');\
        document.getElementById('b').onpointerdown = () => { m.hidden = false; document.getElementById('rest').inert = true; m.focus() };\
        m.addEventListener('focusout', e => { if (e.relatedTarget) m.hidden = true });</script>";
    with(page, |tab| {
        click(tab, "List");
        let log = log(tab);
        assert!(!log.contains("focusin:b"), "{log}");
        assert!(log.contains("mousedown:b"), "{log}");
        assert!(
            log.ends_with("click:body"),
            "the release is not on it: {log}"
        );
        assert!(tab.observe_full().contains("Items"));
    });
}

#[test]
fn a_button_that_covers_another_during_the_press_gets_no_click() {
    let page = "<style>button{position:absolute;left:0;top:100px;width:200px;height:50px}</style>\
        <button id=a>Harmless</button><button id=b hidden>Buy</button><script>\
        document.getElementById('a').onpointerdown = () => { document.getElementById('b').hidden = false };</script>";
    with(page, |tab| {
        click(tab, "Harmless");
        assert_eq!(
            log(tab),
            "pointerdown:a mousedown:a focusin:a pointerup:b mouseup:b click:body"
        );
    });
}

#[test]
fn a_button_removed_during_the_press() {
    let page = "<div id=d><button id=a>Gone</button></div><script>\
        document.getElementById('a').onpointerdown = e => e.target.remove();</script>";
    with(page, |tab| {
        click(tab, "Gone");
        let log = log(tab);
        assert!(
            log.starts_with("pointerdown:a mousedown:d pointerup:"),
            "{log}"
        );
        assert!(!log.contains("click:a"), "{log}");
    });
}

#[test]
fn the_focus_stays_out_of_what_is_inert_or_hidden() {
    let page = "<div inert><input id=i></div><input id=n style='display:none'><input id=v style='visibility:hidden'>\
        <details><summary>S</summary><input id=c></details><input id=ok>\
        <dialog id=d><button id=in>In</button></dialog><p id=out></p><script>\
        const got = [], at = () => document.activeElement.id || document.activeElement.localName;\
        for (const id of ['i', 'n', 'v', 'c', 'ok']) { document.getElementById(id).focus(); got.push(at()) }\
        document.getElementById('d').showModal(); got.push(at()); document.getElementById('ok').focus(); got.push(at());\
        document.getElementById('d').close(); got.push(at());\
        document.getElementById('out').textContent = got.join(' ')</script>";
    with(page, |tab| {
        assert_eq!(
            text_of(tab.document(), "out"),
            "body body body body ok in in ok"
        );
    });
}

#[test]
fn the_focus_leaves_what_becomes_inert_or_hidden() {
    for change in ["e.inert = true", "e.hidden = true", "e.disabled = true"] {
        let page = format!(
            "<button id=b>Go</button><script>document.getElementById('b').onclick = ev => \
             setTimeout(() => {{ const e = ev.target; {change} }}, 50)</script>"
        );
        with(&page, |tab| {
            click(tab, "Go");
            act(tab, "wait 200");
            let log = log(tab);
            assert!(log.ends_with("click:b focusout:b"), "{change}: {log}");
        });
    }
}

#[test]
fn tab_goes_in_the_order_of_a_browser() {
    let page = "<div id=h></div><input id=b><input id=hid style='display:none'>\
        <input type=radio name=r id=r1><input type=radio name=r id=r2 checked><input type=radio name=r id=r3>\
        <div inert><input id=in></div><input id=first tabindex=1><input id=neg tabindex=-1><input id=last>\
        <script>const r = document.getElementById('h').attachShadow({mode: 'open'});\
        r.innerHTML = '<slot></slot><input id=s2><input id=s1 tabindex=3>';\
        document.getElementById('h').innerHTML = '<input id=slotted>';\
        const seen = []; const on = e => { const t = e.composedPath()[0]; seen.push(t.id); document.getElementById('out').textContent = seen.join(' ') };\
        document.addEventListener('focusin', on, true)</script><p id=out></p>";
    with(page, |tab| {
        for _ in 0..8 {
            act(tab, "press Tab");
        }
        assert_eq!(
            text_of(tab.document(), "out"),
            "first s1 slotted s2 b r2 last first"
        );
        act(tab, "press shift+Tab");
        assert!(text_of(tab.document(), "out").ends_with(" last"));
    });
}

#[test]
fn events_have_the_interfaces_of_a_browser() {
    let page = "<button id=b>Go</button><p id=out></p><script>\
        const out = document.getElementById('out'), b = document.getElementById('b'), got = [];\
        const show = e => { got.push([e.type, e.constructor.name, e.detail, e.button, e.view === window, e.pointerId, e.pointerType, e.width, e.pressure].join(','));\
          out.textContent = got.join(' ') };\
        for (const t of ['pointermove', 'pointerdown', 'mousedown', 'click']) b.addEventListener(t, show);\
        b.click();</script>";
    with(page, |tab| {
        click(tab, "Go");
        act(tab, "press Enter");
        act(tab, "press space");
        assert_eq!(
            text_of(tab.document(), "out"),
            "click,PointerEvent,0,0,true,-1,,1,0 \
             pointermove,PointerEvent,0,-1,true,1,mouse,1,0 \
             pointerdown,PointerEvent,0,0,true,1,mouse,1,0.5 \
             mousedown,MouseEvent,1,0,true,,,, \
             click,PointerEvent,1,0,true,1,mouse,1,0 \
             click,PointerEvent,0,0,true,-1,,1,0 \
             click,PointerEvent,0,0,true,-1,,1,0"
        );
    });
}

#[test]
fn a_cancelled_key_release_is_no_click() {
    let page = "<button id=b>Go</button><script>const b = document.getElementById('b');\
        b.addEventListener('keyup', e => e.preventDefault()); b.focus()</script>";
    with(page, |tab| {
        act(tab, "press space");
        assert_eq!(log(tab), "focusin:b");
    });
}

/// Stylo asks a changed `part` attribute for its tokens; without them the page ended.
#[test]
fn a_part_that_changes_keeps_the_page() {
    let page = "<style>x-a::part(on){color:rgb(1, 2, 3)}</style><x-a id=h></x-a><p id=out></p><button>Go</button><script>\
        const r = document.getElementById('h').attachShadow({mode: 'open'}); r.innerHTML = '<i part=\"a\">x</i>';\
        const i = r.firstChild, got = [getComputedStyle(i).color];\
        document.querySelector('button').onclick = () => { i.setAttribute('part', 'a on'); got.push(getComputedStyle(i).color);\
          i.part.remove('on'); got.push(getComputedStyle(i).color); document.getElementById('out').textContent = got.join('|') }</script>";
    with(page, |tab| {
        click(tab, "Go");
        assert_eq!(
            text_of(tab.document(), "out"),
            "rgb(0, 0, 0)|rgb(1, 2, 3)|rgb(0, 0, 0)"
        );
    });
}

#[test]
fn a_click_passes_through_what_is_inert() {
    let page = "<style>#o{position:fixed;inset:0}</style><button id=b>Under</button><div id=o inert>over</div><p id=out></p><script>\
        const r = document.getElementById('b').getBoundingClientRect(), at = () => document.elementFromPoint(r.x + 5, r.y + 5).id;\
        const got = [at()]; document.getElementById('o').inert = false; got.push(at());\
        document.getElementById('out').textContent = got.join(' ')</script>";
    with(page, |tab| {
        assert_eq!(text_of(tab.document(), "out"), "b o");
    });
}

#[test]
fn the_console_has_the_methods_of_chrome() {
    let page = "<p id=out></p><script>for (const m of ['clear', 'dirxml', 'countReset', 'timeLog', 'timeStamp', 'profile', 'profileEnd']) console[m]('x');\
        document.getElementById('out').textContent = 'ran'</script>";
    with(page, |tab| {
        assert_eq!(text_of(tab.document(), "out"), "ran");
    });
}

/// jQuery's `:visible` asks for the number of rects.
#[test]
fn an_element_without_a_box_has_no_rects() {
    let page = "<div id=none style='display:none'>x<b id=in>y</b></div><div id=contents style='display:contents'>x</div>\
        <div id=hidden style='visibility:hidden'>x</div><span id=empty></span><div popover id=pop>x</div>\
        <p style='width:60px;font:16px monospace'><a id=lines>one two three four</a></p><p id=out></p><script>\
        const got = []; for (const id of ['none', 'in', 'contents', 'hidden', 'empty', 'pop', 'lines']) {\
          const e = document.getElementById(id), rs = [...e.getClientRects()]; got.push(id + rs.length + e.checkVisibility()); }\
        const rs = [...document.getElementById('lines').getClientRects()], u = document.getElementById('lines').getBoundingClientRect();\
        got.push(rs[0].top === u.top, rs.at(-1).bottom === u.bottom, rs.every((r, i) => !i || r.top > rs[i - 1].top));\
        document.getElementById('out').textContent = got.join(' ')</script>";
    with(page, |tab| {
        assert_eq!(
            text_of(tab.document(), "out"),
            "none0false in0false contents0false hidden1true empty1true pop0false lines4true \
             true true true"
        );
    });
}

/// A menu item opens on `mouseenter`, though the pointer goes to the link inside it.
#[test]
fn the_pointer_enters_all_it_is_inside_of() {
    let page = "<style>div{width:200px}#out{height:200px}#in{height:40px}#far{height:40px}</style>\
        <div id=out><div id=mid><div id=in>Item</div></div><div id=sib>Next</div></div><div id=far>Far</div><p id=got></p><script>\
        const got = []; for (const t of ['mouseover', 'mouseout', 'mouseenter', 'mouseleave']) for (const id of ['out', 'mid', 'in', 'sib'])\
          document.getElementById(id).addEventListener(t, e => { if (e.target === e.currentTarget) {\
            got.push(t.slice(5) + ':' + id); document.getElementById('got').textContent = got.join(' ') } });\
        document.getElementById('sib').addEventListener('mousedown', e => e.target.remove());</script>";
    with(page, |tab| {
        let mut to = |id: &str, act_at: &str| {
            let at = tab
                .document()
                .layout()
                .client_rect({
                    let d = tab.document().dom();
                    d.find_by_id(d.root(), id).unwrap_or_else(|| panic!("{id}"))
                })
                .unwrap_or_else(|| panic!("{id}"));
            act(tab, &format!("{act_at} {},{}", at.x + 5.0, at.y + 5.0));
            text_of(tab.document(), "got")
        };
        assert_eq!(to("in", "hover"), "over:in enter:out enter:mid enter:in");
        let was = to("sib", "hover");
        assert!(
            was.ends_with(" out:in leave:in leave:mid over:sib enter:sib"),
            "{was}"
        );
        // What was removed is left without a word; the one around it is told.
        let was = to("sib", "click");
        assert!(was.ends_with(" enter:sib over:out"), "{was}");
        let was = to("far", "hover");
        assert!(was.ends_with(" over:out out:out leave:out"), "{was}");
    });
}

#[test]
fn enter_works_each_kind_of_control() {
    let page = "<form id=f><input type=button id=b value=B><input type=checkbox id=c><input id=t></form><p id=out></p><script>\
        const got = [], tell = t => { got.push(t); document.getElementById('out').textContent = got.join(' ') };\
        document.addEventListener('click', e => tell('click:' + e.target.id));\
        document.getElementById('f').addEventListener('submit', e => { e.preventDefault(); tell('submit') });</script>";
    with(page, |tab| {
        // A checkbox sends no form that has no submit button, a single text field does.
        for expected in ["click:b", "click:b", "click:b submit"] {
            act(tab, "press Tab");
            act(tab, "press Enter");
            assert_eq!(text_of(tab.document(), "out"), expected);
        }
    });
}
