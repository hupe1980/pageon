//! A page is told that it is left: it saves what it has, and cannot keep the tab.

mod common;

use std::cell::Cell;
use std::rc::Rc;

use common::*;
use pageon::{LoadOptions, Policy, Session, Tab};
use pageon_env::{Env, Replay};

const TOP: &str = "https://a.test/";

fn open<'s, E: Env>(s: &'s Session<E>) -> Tab<'s, E> {
    s.open(TOP, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"))
}

fn act<E: Env>(tab: &mut Tab<'_, E>, action: &str) -> pageon::Outcome {
    tab.act(action.parse().unwrap_or_else(|e| panic!("{e}")))
        .unwrap_or_else(|e| panic!("{action}: {e}"))
}

fn click<E: Env>(tab: &mut Tab<'_, E>, role: &str, name: &str) -> pageon::Outcome {
    let r = find(&tab.observe_full(), role, name);
    act(tab, &format!("click {r}"))
}

/// Shows what was logged, and logs each event of leaving with the document's state.
const LOG: &str = "<p id=out></p><script>\
    document.getElementById('out').textContent = localStorage.log || '';\
    localStorage.log = '';\
    const log = e => { localStorage.log += e.type + ':' + document.visibilityState + \
    (e.persisted === undefined ? '' : ':' + e.persisted) + ' '; };\
    for (const t of ['beforeunload', 'pagehide', 'unload']) addEventListener(t, log);\
    document.addEventListener('visibilitychange', log);</script>";

const LINK: &str = "beforeunload:visible pagehide:visible:false visibilitychange:hidden ";

fn pages(top: &str) -> Vec<pageon_env::Exchange> {
    let two = || html("https://a.test/two", LOG);
    let mut all: Vec<_> = (0..4).map(|_| html(TOP, top)).collect();
    all.extend([two(), two(), two()]);
    all
}

/// The order and states of Chromium 160.
#[test]
fn a_page_hears_that_it_is_left_as_in_chrome() {
    let page = format!("{LOG}<a href=/two>Two</a>");
    let s = Session::new(Replay::new(site(pages(&page))));
    let mut tab = open(&s);
    let o = click(&mut tab, "link", "Two");
    assert!(o.dialogs.is_empty(), "{o}");
    assert_eq!(text_of(tab.document(), "out"), LINK.trim_end());
    act(&mut tab, "back");
    assert_eq!(text_of(tab.document(), "out"), LINK.trim_end(), "back");
    act(&mut tab, "goto https://a.test/two");
    assert_eq!(text_of(tab.document(), "out"), LINK.trim_end(), "goto");
    act(&mut tab, "back");
    tab.close();
    let mut tab = open(&s);
    let closed = LINK.trim_start_matches("beforeunload:visible ");
    assert_eq!(text_of(tab.document(), "out"), closed.trim_end(), "closed");
    // A navigation that fails leaves the page as it was.
    let failed = tab.act(
        "goto https://nowhere.test/"
            .parse()
            .unwrap_or_else(|e| panic!("{e}")),
    );
    assert!(failed.is_err());
    act(&mut tab, "goto https://a.test/two");
    let twice = format!("beforeunload:visible {LINK}");
    assert_eq!(text_of(tab.document(), "out"), twice.trim_end(), "failed");
}

#[test]
fn a_move_within_the_page_is_no_leaving() {
    let page = format!("{LOG}<a href=#x>Here</a>");
    let s = Session::new(Replay::new(site(pages(&page))));
    let mut tab = open(&s);
    let o = click(&mut tab, "link", "Here");
    assert!(o.same_document, "{o}");
    let second = open(&s);
    assert_eq!(text_of(second.document(), "out"), "");
}

#[test]
fn drafts_in_databases_are_kept() {
    let top = "<a href=/two>Two</a><p id=out></p><script>let db; const r = indexedDB.open('d', 1);\
        r.onupgradeneeded = () => r.result.createObjectStore('s');\
        r.onsuccess = () => { db = r.result; const g = db.transaction('s').objectStore('s').get('k');\
        g.onsuccess = () => document.getElementById('out').textContent = g.result || 'none'; };\
        document.addEventListener('visibilitychange', () => \
        db.transaction('s', 'readwrite').objectStore('s').put('draft', 'k'));</script>";
    let s = Session::new(Replay::new(site(pages(top))));
    let mut tab = open(&s);
    assert_eq!(text_of(tab.document(), "out"), "none");
    click(&mut tab, "link", "Two");
    act(&mut tab, "back");
    assert_eq!(text_of(tab.document(), "out"), "draft");
}

#[test]
fn frames_hear_it_too() {
    let top = format!(
        "{LOG}<iframe src=/f></iframe><a href=/two>Two</a>\
         <button onclick=\"document.querySelector('iframe').src = '/g'\">Turn</button>"
    );
    let mut all = pages(&top);
    let frame = "<script>addEventListener('pagehide', () => localStorage.frame = 'left')</script>";
    all.push(html("https://a.test/f", frame));
    all.push(html(
        "https://a.test/g",
        "<p id=g>?</p><script>document.getElementById('g').textContent = localStorage.frame;\
         addEventListener('pagehide', () => localStorage.log += 'frame ')</script>",
    ));
    let s = Session::new(Replay::new(site(all)));
    let mut tab = open(&s);
    click(&mut tab, "button", "Turn");
    let shown = tab.observe_full();
    assert!(shown.contains("left"), "{shown}");
    click(&mut tab, "link", "Two");
    assert_eq!(text_of(tab.document(), "out"), format!("{LINK}frame"));
}

/// A page warns of unsaved changes only once the agent has done something on it.
#[test]
fn the_agent_hears_of_unsaved_changes() {
    let warned = "warned of unsaved changes";
    for ask in [
        "addEventListener('beforeunload', e => e.preventDefault())",
        "addEventListener('beforeunload', e => { e.returnValue = 'Sure?' })",
        "onbeforeunload = () => 'Sure?'",
    ] {
        let page = format!("<input aria-label=Name><script>{ask}</script>");
        let s = Session::new(Replay::new(site(pages(&page))));
        let mut tab = open(&s);
        let o = act(&mut tab, "goto https://a.test/two");
        assert!(!o.to_string().contains(warned), "{ask}: {o}");
        act(&mut tab, "back");
        let name = find(&tab.observe_full(), "textbox", "Name");
        act(&mut tab, &format!("type {name} \"x\""));
        let o = act(&mut tab, "goto https://a.test/two");
        assert!(o.to_string().contains(warned), "{ask}: {o}");
        assert_eq!(tab.url(), "https://a.test/two");
    }
}

#[test]
fn a_page_cannot_keep_the_tab() {
    let top = "<a href=/two>Two</a><script>const stay = () => { location = '/trap'; open('/ad');\
        alert('Stay'); confirm('Stay?'); const a = document.createElement('a'); a.download = 'x';\
        a.href = 'data:,x'; a.click(); try { const x = new XMLHttpRequest();\
        x.open('GET', '/slow', false); x.send(); localStorage.sync = 'answered' } catch {} };\
        addEventListener('beforeunload', stay); addEventListener('pagehide', stay);\
        addEventListener('pagehide', () => { for (;;); });\
        document.addEventListener('visibilitychange', stay);</script>";
    let env = Capture::new(site(pages(top)));
    let s = Session::new(&env);
    let mut tab = open(&s);
    let o = click(&mut tab, "link", "Two");
    assert_eq!(tab.url(), "https://a.test/two");
    assert!(
        o.dialogs.is_empty() && o.popups.is_empty() && o.downloads.is_empty(),
        "{o}"
    );
    let asked = env.urls();
    assert!(
        !asked
            .iter()
            .any(|u| u.contains("trap") || u.contains("slow")),
        "{asked:?}"
    );
}

/// What a page sends as it is left never asks a person; without one it goes by the policy.
#[test]
fn nobody_is_asked_for_a_beacon() {
    let top = "<button onclick=\"fetch('/save', {method: 'POST', body: '1'})\">Save</button>\
        <a href=/two>Two</a><script>addEventListener('pagehide', () => \
        navigator.sendBeacon('/beacon', 'x'))</script>";
    let mut all = pages(top);
    all.push(ex("POST", "https://a.test/beacon", 200, &[], ""));
    all.push(ex("POST", "https://a.test/save", 200, &[], ""));
    let sent = |env: &Capture, what: &str| env.urls().iter().any(|u| u.contains(what));

    let env = Capture::new(site(all.clone()));
    let asked = Rc::new(Cell::new(0));
    let count = asked.clone();
    let policy = Policy::new(&env).hold_writes().approver(move |_| {
        count.set(count.get() + 1);
        true
    });
    let s = Session::new(&policy);
    let mut tab = open(&s);
    click(&mut tab, "button", "Save");
    assert_eq!((asked.get(), sent(&env, "/save")), (1, true));
    let o = click(&mut tab, "link", "Two");
    assert_eq!((asked.get(), sent(&env, "/beacon")), (1, false));
    let told = o.to_string();
    assert!(told.contains("held") && told.contains("/beacon"), "{o}");
    let view = tab.observe_full();
    assert!(!view.contains("held:"), "not of this page: {view}");

    let env = Capture::new(site(all));
    let s = Session::new(&env);
    let mut tab = open(&s);
    click(&mut tab, "link", "Two");
    assert!(sent(&env, "/beacon"), "{:?}", env.urls());
}
