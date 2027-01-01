//! Typing goes key by key, with time for the page between the keys: each goes where the focus
//! is then, and never into a password field.

mod common;

use common::*;
use pageon::{LoadOptions, Session, Tab};
use pageon_env::{Env, Replay};

const TOP: &str = "https://a.test/";

fn with<T>(page: &str, f: impl FnOnce(&mut Tab<'_, Replay>) -> T) -> T {
    let s = Session::new(Replay::new(site(vec![html(TOP, page)])));
    let mut tab = s
        .open(TOP, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    tab.observe();
    f(&mut tab)
}

fn act<E: Env>(tab: &mut Tab<'_, E>, a: &str) -> String {
    tab.act(a.parse().unwrap_or_else(|e| panic!("{a}: {e}")))
        .unwrap_or_else(|e| panic!("{a}: {e}"))
        .to_string()
}

/// Six boxes of one character. The page moves the focus on in `how`: at once, in a timer, in
/// its next frame, or when the key is let go.
fn boxes(how: &str, last: &str) -> String {
    format!(
        "<main><script>const on = i => document.querySelectorAll('input')[i + 1]?.focus();\
         const went = i => {{ log.textContent = [...document.querySelectorAll('input')].map(b => b.value || '-').join(''); {how} }};</script>{}{last}<p id=log></p></main>",
        (0..6)
            .map(|i| format!("<input aria-label='Digit {i}' maxlength=1 oninput='went({i})' onkeyup='window.up?.({i})'>"))
            .collect::<String>()
    )
}

#[test]
fn a_code_fills_its_boxes() {
    for how in [
        "on(i)",
        "setTimeout(() => on(i))",
        "requestAnimationFrame(() => on(i))",
        "window.up = on",
    ] {
        with(&boxes(how, ""), |tab| {
            let line = act(tab, "type \"Digit 0\" 482159");
            assert_eq!(text_of(tab.document(), "log"), "482159", "{how}: {line}");
            assert!(!line.contains("characters typed"), "{how}: {line}");
        });
        // The same at the caret of the focused field.
        with(&boxes(how, ""), |tab| {
            act(tab, "click \"Digit 0\"");
            act(tab, "type \"482159\"");
            assert_eq!(text_of(tab.document(), "log"), "482159", "{how}");
        });
    }
}

#[test]
fn typing_stops_at_a_password_field() {
    const PAGE: &str = "<main><input aria-label=User><input type=password aria-label=Password><p id=log></p><script>\
        const [user, pass] = document.querySelectorAll('input');\
        user.oninput = () => { if (user.value.length == 2) NEXT };\
        pass.oninput = () => log.textContent = 'got ' + pass.value;</script></main>";
    for next in ["pass.focus()", "setTimeout(() => pass.focus())"] {
        for step in ["type \"User\" secret", "type \"secret\""] {
            with(&PAGE.replace("NEXT", next), |tab| {
                act(tab, "click \"User\"");
                let line = act(tab, step);
                assert_eq!(text_of(tab.document(), "log"), "", "{line}");
                assert!(line.contains("2 of 6 characters typed"), "{line}");
                assert!(line.contains("password field"), "{line}");
            });
        }
    }
    // A key of the page opens one.
    let keys = "<main><p>Press a key</p><input type=password aria-label=Password><p id=log></p><script>\
        const pass = document.querySelector('input');\
        document.onkeydown = () => setTimeout(() => pass.focus());\
        pass.oninput = () => log.textContent = 'got ' + pass.value;</script></main>";
    with(keys, |tab| {
        let line = act(tab, "type \"abc\"");
        assert_eq!(text_of(tab.document(), "log"), "", "{line}");
        assert!(line.contains("1 of 3 characters typed"), "{line}");
    });
}

#[test]
fn a_field_that_loses_the_focus_says_how_much_it_has() {
    let page = "<main><input aria-label=Name oninput='if (value.length == 3) blur()'><p id=log></p>\
        <script>document.onkeydown = e => { if (e.target == document.body) log.textContent += e.key };</script></main>";
    with(page, |tab| {
        let line = act(tab, "type \"Name\" Margaret");
        assert!(
            line.contains("3 of 8 characters typed: then no field had the focus"),
            "{line}"
        );
        assert_eq!(text_of(tab.document(), "log"), "");
        let view = tab.observe_full();
        assert!(view.contains("Mar"), "{view}");
    });
}

/// Editors tell the keys that move and delete by `keyCode`: no sign may look like one.
#[test]
fn signs_have_the_codes_of_their_keys() {
    let page = "<main><input aria-label=Code><p id=log></p><script>\
        document.onkeydown = e => { log.textContent += `${e.code}:${e.keyCode} `;\
          if ([8, 9, 13, 27, 33, 34, 35, 36, 37, 38, 39, 40, 45, 46].includes(e.keyCode)) e.preventDefault(); };\
        </script></main>";
    with(page, |tab| {
        act(tab, "type \"Code\" f('a.b');é");
        let view = tab.observe_full();
        assert!(view.contains("f('a.b');é"), "{view}");
        assert_eq!(
            text_of(tab.document(), "log").trim(),
            "KeyF:70 Digit9:57 Quote:222 KeyA:65 Period:190 KeyB:66 Quote:222 Digit0:48 Semicolon:186 :0"
        );
    });
}

#[test]
fn an_editor_that_draws_in_frames_gets_every_key() {
    let page = "<main><textarea aria-label=Code></textarea><pre id=log></pre><script>\
        const box = document.querySelector('textarea'); let doc = '', due = false;\
        box.oninput = () => { if (due) { box.value = ''; return } due = true;\
          requestAnimationFrame(() => { doc += box.value; box.value = ''; due = false; log.textContent = doc }) };\
        </script></main>";
    with(page, |tab| {
        act(tab, "type \"Code\" console.log(1);");
        assert_eq!(text_of(tab.document(), "log"), "console.log(1);");
    });
}
