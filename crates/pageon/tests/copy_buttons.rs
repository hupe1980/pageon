//! Copy buttons that use `ClipboardItem`, and names that scripts of real pages use without
//! asking whether they are there.

mod common;

use common::*;
use pageon::{LoadOptions, Outcome, Session, Tab};
use pageon_env::Replay;

const TOP: &str = "https://a.test/";
const PASTE: &str = "<button onclick='read()'>Paste</button><p id=out></p><script>
    async function read() { try { const [i] = await navigator.clipboard.read(); const all = [];
      for (const t of i.types) all.push(t + '=' + await (await i.getType(t)).text());
      out.textContent = all.join(' '); } catch (e) { out.textContent = e.name; } }</script>";

fn act<E: pageon_env::Env>(tab: &mut Tab<'_, E>, a: &str) -> Outcome {
    let action = a.parse().unwrap_or_else(|e| panic!("{a}: {e}"));
    tab.act(action).unwrap_or_else(|e| panic!("{a}: {e}"))
}

fn open<'s, E: pageon_env::Env>(s: &'s Session<E>, url: &str) -> Tab<'s, E> {
    s.open(url, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"))
}

/// A button that runs `write([new ClipboardItem(item)])` and tells how it went.
fn copies(item: &str) -> String {
    format!(
        "<button onclick='copy()'>Copy</button><p id=said></p><script>async function copy() {{
         try {{ await navigator.clipboard.write([new ClipboardItem({item})]); said.textContent = 'done'; }}
         catch (e) {{ said.textContent = e.name + ': ' + e.message; }} }}</script>"
    )
}

#[test]
fn a_copy_button_says_what_it_copied() {
    for item in [
        "{'text/plain': 'k-77'}",
        "{'text/plain': new Blob(['k-77'], {type: 'text/plain'})}",
        "{'text/plain': Promise.resolve('k-77')}",
        "{'text/plain': new Promise(r => setTimeout(() => r(new Blob(['k-77'], {type: 'text/plain'})), 300))}",
        "{'text/html': '<b>k-77</b>'}",
    ] {
        let s = Session::new(Replay::new(site(vec![html(TOP, &copies(item))])));
        let mut tab = open(&s, TOP);
        let out = act(&mut tab, "click \"Copy\"");
        assert_eq!(out.copied.as_deref(), Some("k-77"), "{item}: {out}");
        assert_eq!(text_of(tab.document(), "said"), "done", "{item}");
    }
}

#[test]
fn text_and_html_come_back_and_reach_an_editor() {
    let item = "{'text/plain': 'bold', 'text/html': '<b>bold</b>'}";
    let editor = "<div contenteditable role=textbox aria-label=Note id=note></div><script>
        note.addEventListener('paste', e => document.title = e.clipboardData.getData('text/html'))</script>";
    let page = format!("{}{PASTE}{editor}", copies(item));
    let s = Session::new(Replay::new(site(vec![html(TOP, &page)])));
    let mut tab = open(&s, TOP);
    act(&mut tab, "click \"Copy\"");
    act(&mut tab, "click \"Paste\"");
    assert_eq!(
        text_of(tab.document(), "out"),
        "text/plain=bold text/html=<b>bold</b>"
    );
    act(&mut tab, "click \"Note\"");
    act(&mut tab, "press ctrl+v");
    let view = tab.observe_full();
    assert!(view.contains("<b>bold</b>"), "{view}");
}

#[test]
fn what_cannot_be_copied_is_refused_by_name() {
    for (item, said) in [
        (
            "{'image/png': new Blob(['x'], {type: 'image/png'})}",
            "NotAllowedError: Type image/png not supported on write.",
        ),
        (
            "{'text/plain': new Blob(['x'], {type: 'text/html'})}",
            "NotAllowedError: Type text/plain does not match the blob's type text/html",
        ),
        (
            "{'text/plain': Promise.reject(new Error('gone'))}",
            "Error: gone",
        ),
        (
            "{}",
            "TypeError: Failed to construct 'ClipboardItem': Empty dictionary argument",
        ),
    ] {
        let s = Session::new(Replay::new(site(vec![html(TOP, &copies(item))])));
        let mut tab = open(&s, TOP);
        let out = act(&mut tab, "click \"Copy\"");
        assert_eq!(out.copied, None, "{item}");
        assert_eq!(text_of(tab.document(), "said"), said, "{item}");
    }
}

/// Without a click, from another site, or from the agent: closed, as `readText` is.
#[test]
fn a_page_gets_only_its_own() {
    let other = "https://b.test/";
    let page = format!(
        "<input aria-label=Name>{PASTE}{}<script>read(); copy()</script>",
        copies("{'text/plain': 'mine'}")
    );
    let s = Session::new(Replay::new(site(vec![
        html(TOP, &page),
        html(other, &copies("{'text/plain': 'theirs'}")),
    ])));
    let mut b = open(&s, other);
    act(&mut b, "click \"Copy\"");
    let mut tab = open(&s, TOP);
    assert_eq!(text_of(tab.document(), "out"), "NotAllowedError");
    assert!(text_of(tab.document(), "said").starts_with("NotAllowedError"));
    let o = act(&mut tab, "click \"Paste\"");
    assert_eq!(text_of(tab.document(), "out"), "NotAllowedError");
    let note = |n: &String| n.contains("may not read the clipboard");
    assert!(o.notes.iter().any(note), "{:?}", o.notes);
    act(&mut tab, "paste \"Name\" agent");
    act(&mut tab, "click \"Paste\"");
    assert_eq!(text_of(tab.document(), "out"), "NotAllowedError");
}

#[test]
fn a_vault_value_is_not_copied_as_an_item() {
    for item in [
        "{'text/plain': tok.value}",
        "{'text/plain': 'x', 'text/html': '<i>' + tok.value + '</i>'}",
    ] {
        let page = format!("<input aria-label=Token id=tok>{}{PASTE}", copies(item));
        let replay = Replay::new(site(vec![html(TOP, &page)]));
        let env = pageon::Secrets::new(&replay).with(
            "api",
            pageon::Secret::value("shop-secret-value").origins(["https://a.test"]),
        );
        let s = Session::new(&env);
        let mut tab = open(&s, TOP);
        act(&mut tab, "type \"Token\" secret://api");
        let out = act(&mut tab, "click \"Copy\"");
        assert_eq!(out.copied, None, "{item}");
        act(&mut tab, "click \"Paste\"");
        assert_eq!(text_of(tab.document(), "out"), "NotAllowedError", "{item}");
    }
}

#[test]
fn names_that_scripts_use_without_asking_are_there() {
    let page = "<p id=out></p><script>
        const e = new MouseEvent('mousedown'), a = out.animate([], 10);
        const t = new TouchEvent('touchstart', {touches: [new Touch({identifier: 1, target: out, clientX: 7})]});
        const made = f => { try { f(); return 'made'; } catch (e) { return e.name; } };
        out.textContent = [e instanceof TouchEvent, t instanceof TouchEvent, t instanceof UIEvent, t.touches.length, t.touches[0].clientX,
          a instanceof CSSAnimation, a instanceof CSSTransition, MediaError.MEDIA_ERR_ABORTED, MediaError.MEDIA_ERR_SRC_NOT_SUPPORTED,
          made(() => new MediaError()), made(() => new CSSAnimation()), made(() => new TouchList()),
          'ontouchstart' in window, navigator.maxTouchPoints,
          ClipboardItem.supports('text/html'), ClipboardItem.supports('image/png')].join(' ');</script>";
    let s = Session::new(Replay::new(site(vec![html(TOP, page)])));
    assert_eq!(
        text_of(open(&s, TOP).document(), "out"),
        "false true true 1 7 false false 1 4 TypeError TypeError TypeError false 0 true false"
    );
    let http = "http://a.test/";
    let page = "<p id=out></p><script>out.textContent = typeof ClipboardItem + ' ' + typeof TouchEvent</script>";
    let s = Session::new(Replay::new(site(vec![html(http, page)])));
    assert_eq!(
        text_of(open(&s, http).document(), "out"),
        "undefined function"
    );
}
