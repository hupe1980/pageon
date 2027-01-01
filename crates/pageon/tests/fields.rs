//! Files and fields as a person finds them: a chosen file fills a required field, a file that
//! the page made opens, a copied text comes back, a slider of a custom element is set.

mod common;

use common::*;
use pageon::{LoadOptions, Outcome, Popup, Session, Tab};
use pageon_env::Replay;

const TOP: &str = "https://a.test/";

fn act<E: pageon_env::Env>(tab: &mut Tab<'_, E>, a: &str) -> Outcome {
    let action = a.parse().unwrap_or_else(|e| panic!("{a}: {e}"));
    tab.act(action).unwrap_or_else(|e| panic!("{a}: {e}"))
}

fn open<E: pageon_env::Env>(s: &Session<E>) -> Tab<'_, E> {
    s.open(TOP, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"))
}

#[test]
fn a_file_that_the_page_made_opens() {
    let page = "<button onclick='save()'>Save</button><script>function save() {
        const url = URL.createObjectURL(new Blob(['Seat 12-A'], {type: 'text/plain'}));
        const a = document.createElement('a'); a.href = url; a.download = 'ticket.txt'; a.click();
        URL.revokeObjectURL(url); }</script>";
    let s = Session::new(Replay::new(site(vec![html(TOP, page)])));
    let mut tab = open(&s);
    assert!(
        act(&mut tab, "click \"Save\"")
            .to_string()
            .contains("download:1 \"ticket.txt\"")
    );
    act(&mut tab, "goto download:1");
    match tab.popup() {
        Some(Ok(Popup::Tab(mut t))) => {
            let view = t.observe_full();
            assert!(view.contains("Seat 12-A"), "{view}");
        }
        other => panic!("no tab: {other:?}"),
    }
}

/// What the page made is read, and does not run.
#[test]
fn a_page_in_a_file_does_not_run() {
    let page = "<button onclick='save()'>Save</button><script>function save() {
        const a = document.createElement('a'); a.download = 'x.html';
        a.href = URL.createObjectURL(new Blob(['<p id=x>still</p><script>x.textContent = \"ran\"<\\/script>'], {type: 'text/html'}));
        a.click(); }</script>";
    let s = Session::new(Replay::new(site(vec![html(TOP, page)])));
    let mut tab = open(&s);
    act(&mut tab, "click \"Save\"");
    act(&mut tab, "goto download:1");
    match tab.popup() {
        Some(Ok(Popup::Tab(t))) => assert_eq!(text_of(t.document(), "x"), "still"),
        other => panic!("no tab: {other:?}"),
    }
}

const PASTE: &str = "<button onclick='read()'>Paste</button><p id=out></p><script>
    async function read() { try { out.textContent = 'got ' + await navigator.clipboard.readText(); }
    catch (e) { out.textContent = e.name; } }</script>";

#[test]
fn a_page_reads_back_what_it_copied() {
    let page =
        format!("<button onclick=\"navigator.clipboard.writeText('k-77')\">Copy</button>{PASTE}");
    let s = Session::new(Replay::new(site(vec![html(TOP, &page)])));
    let mut tab = open(&s);
    act(&mut tab, "click \"Copy\"");
    act(&mut tab, "click \"Paste\"");
    assert_eq!(text_of(tab.document(), "out"), "got k-77");
}

/// Long after the click, its own text stays closed too.
#[test]
fn a_page_reads_nothing_without_a_click() {
    let page = format!(
        "<button onclick=\"navigator.clipboard.writeText('k-77'); setTimeout(read, 20000)\">Copy</button>{PASTE}"
    );
    let s = Session::new(Replay::new(site(vec![html(TOP, &page)])));
    let mut tab = open(&s);
    act(&mut tab, "click \"Copy\"");
    act(&mut tab, "wait 30s");
    assert_eq!(text_of(tab.document(), "out"), "NotAllowedError");
}

/// Neither what another site copied nor what the agent pasted.
#[test]
fn a_page_reads_nothing_else() {
    let other = "https://b.test/";
    let copy = "<button onclick=\"navigator.clipboard.writeText('theirs')\">Copy</button>";
    let page = format!("<input aria-label=Name>{PASTE}<script>setTimeout(read, 10)</script>");
    let s = Session::new(Replay::new(site(vec![html(TOP, &page), html(other, copy)])));
    let mut b = s
        .open(other, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    act(&mut b, "click \"Copy\"");
    let mut tab = open(&s);
    assert_eq!(text_of(tab.document(), "out"), "NotAllowedError");
    let o = act(&mut tab, "click \"Paste\"");
    assert_eq!(text_of(tab.document(), "out"), "NotAllowedError");
    assert!(
        o.notes
            .iter()
            .any(|n| n.contains("may not read the clipboard")),
        "{:?}",
        o.notes
    );
    act(&mut tab, "paste \"Name\" mine");
    act(&mut tab, "click \"Paste\"");
    assert_eq!(text_of(tab.document(), "out"), "NotAllowedError");
}

#[test]
fn a_slider_of_a_custom_element_is_set() {
    let page = "<x-stars>Stars</x-stars><script>customElements.define('x-stars', class extends HTMLElement {
        #i = this.attachInternals(); #n = 0;
        connectedCallback() { this.tabIndex = 0;
          Object.assign(this.#i, { role: 'slider', ariaLabel: 'Stars', ariaValueMin: '0', ariaValueMax: '5' }); this.set(0);
          this.onkeydown = e => this.set(this.#n + ({ ArrowRight: 1, ArrowLeft: -1 }[e.key] || 0)); }
        set(n) { this.#n = Math.min(5, Math.max(0, n)); this.#i.ariaValueNow = String(this.#n); document.title = this.#n; } });</script>";
    let s = Session::new(Replay::new(site(vec![html(TOP, page)])));
    let mut tab = open(&s);
    act(&mut tab, "type \"Stars\" 4");
    assert_eq!(tab.title(), "4");
}
