//! The Navigation API: pages that route with `navigate`, and an agent they cannot hold.

mod common;

use common::*;
use pageon::{LoadOptions, Session, Tab};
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

fn out<E: Env>(tab: &Tab<'_, E>) -> String {
    text_of(tab.document(), "out")
}

/// A router: one listener for links, forms and moves through the history.
const ROUTER: &str = "<p id=view>home</p><p id=out></p>\
    <a href=/one>One</a><a href=/two>Two</a><a href=https://b.test/>Away</a>\
    <form action=/found method=post><input name=q value=cats><button>Find</button></form><script>\
    const log = t => { document.getElementById('out').textContent += t + ' '; };\
    navigation.addEventListener('navigate', e => {\
      log([e.navigationType, e.canIntercept, e.cancelable, e.userInitiated, e.sourceElement?.localName].join());\
      const url = new URL(e.destination.url);\
      if (!e.canIntercept) return;\
      e.intercept({ async handler() {\
        const text = e.formData ? 'found ' + e.formData.get('q')\
          : url.pathname === '/' ? 'home' : await (await fetch('/api' + url.pathname)).text();\
        document.getElementById('view').textContent = text;\
      } });\
    });\
    navigation.onnavigatesuccess = () => log('done');\
    </script>";

#[test]
fn a_page_routes_links_forms_and_the_history() {
    let env = Capture::new(site(vec![
        html(TOP, ROUTER),
        ex("GET", "https://a.test/api/one", 200, &[], "first"),
        ex("GET", "https://a.test/api/two", 200, &[], "second"),
        ex("GET", "https://a.test/api/two", 200, &[], "second"),
        ex("GET", "https://a.test/api/found", 200, &[], "again"),
        html("https://b.test/", "<h1>B</h1>"),
    ]));
    let s = Session::new(&env);
    let mut tab = open(&s);
    let view = |tab: &Tab<'_, _>| text_of(tab.document(), "view");
    let o = click(&mut tab, "link", "One");
    assert!(o.same_document, "{o}");
    assert_eq!((tab.url(), &*view(&tab)), ("https://a.test/one", "first"));
    assert_eq!(out(&tab), "push,true,true,true,a done");
    click(&mut tab, "link", "Two");
    assert_eq!((tab.url(), &*view(&tab)), ("https://a.test/two", "second"));
    let o = click(&mut tab, "button", "Find");
    assert!(o.same_document, "{o}");
    assert_eq!(
        (tab.url(), &*view(&tab)),
        ("https://a.test/found", "found cats")
    );
    let o = act(&mut tab, "back");
    assert!(o.same_document, "{o}");
    assert_eq!((tab.url(), &*view(&tab)), ("https://a.test/two", "second"));
    // The agent asked: the page may take the move over, but not cancel it.
    assert!(
        out(&tab).ends_with("traverse,true,false,true, done"),
        "{}",
        out(&tab)
    );
    act(&mut tab, "forward");
    assert_eq!(tab.url(), "https://a.test/found");
    // The routes were never loaded as documents, nor the form sent.
    let asked = env.urls();
    assert!(
        !asked
            .iter()
            .any(|u| u.ends_with("test/one") || u.ends_with("test/found")),
        "{asked:?}"
    );
    let o = click(&mut tab, "link", "Away");
    assert!(!o.same_document, "{o}");
    assert_eq!(tab.url(), "https://b.test/");
}

/// A page can cancel its links, but neither hold nor redirect the agent.
#[test]
fn a_page_cannot_hold_the_agent() {
    let hold = "<a href=/two>Two</a><a href=#x>Here</a><p id=out></p><script>\
        navigation.addEventListener('navigate', e => {\
          document.getElementById('out').textContent += e.navigationType + ' ';\
          e.preventDefault();\
          if (e.navigationType === 'traverse') { location.href = '/trap'; navigation.navigate('/trap'); } });\
        </script>";
    let grab = "<script>navigation.addEventListener('navigate', e => {\
        if (e.canIntercept) e.intercept({ handler: () => new Promise(() => {}) }); });</script>";
    let env = Capture::new(site(vec![
        html(TOP, hold),
        html(TOP, hold),
        html("https://a.test/two", grab),
        html("https://a.test/two", grab),
        html("https://a.test/three", "<h1>Three</h1>"),
    ]));
    let s = Session::new(&env);
    let mut tab = open(&s);
    let o = click(&mut tab, "link", "Two");
    assert!(o.navigated.is_none(), "{o}");
    let o = click(&mut tab, "link", "Here");
    assert!(o.navigated.is_none(), "{o}");
    assert_eq!((tab.url(), &*out(&tab)), (TOP, "push push"));
    act(&mut tab, "goto https://a.test/two");
    assert_eq!(tab.url(), "https://a.test/two");
    act(&mut tab, "back");
    assert_eq!(tab.url(), TOP);
    act(&mut tab, "forward");
    assert_eq!(tab.url(), "https://a.test/two");
    act(&mut tab, "goto https://a.test/three");
    assert_eq!(tab.url(), "https://a.test/three");
    tab.close();
    let asked = env.urls();
    assert!(!asked.iter().any(|u| u.contains("trap")), "{asked:?}");
}

/// In place too: a cancelled `back` goes back.
#[test]
fn a_page_cannot_cancel_the_agents_moves_in_place() {
    let top = "<button onclick=\"history.pushState(1, '', '/deep')\">Deep</button>\
        <button onclick=\"history.back()\">Own</button><script>\
        navigation.addEventListener('navigate', e => {\
          if (e.navigationType === 'traverse') { e.preventDefault(); location.href = '/trap'; } });</script>";
    let env = Capture::new(site(vec![html(TOP, top)]));
    let s = Session::new(&env);
    let mut tab = open(&s);
    click(&mut tab, "button", "Deep");
    assert_eq!(tab.url(), "https://a.test/deep");
    act(&mut tab, "back");
    assert_eq!(tab.url(), TOP);
    let asked = env.urls();
    assert!(!asked.iter().any(|u| u.contains("trap")), "{asked:?}");
}

/// What a page reads of the tab's history is of its own origin, next to it.
#[test]
fn a_page_reads_only_its_own_entries() {
    let tell = "<p id=out></p><script>document.getElementById('out').textContent =\
        navigation.entries().map(e => e.url + ':' + e.sameDocument).join(' ') + ' at ' + navigation.currentEntry.index +\
        ' from ' + (navigation.activation.from?.url ?? 'nowhere') + ' by ' + navigation.activation.navigationType;</script>";
    let s = Session::new(Replay::new(site(vec![
        html(TOP, "<h1>A</h1>"),
        html("https://b.test/secret?token=1", tell),
        html("https://b.test/2", tell),
        html("https://a.test/2", tell),
        html("https://b.test/2", tell),
    ])));
    let mut tab = open(&s);
    act(&mut tab, "goto https://b.test/secret?token=1");
    assert_eq!(
        out(&tab),
        "https://b.test/secret?token=1:true at 0 from nowhere by push"
    );
    act(&mut tab, "goto https://b.test/2");
    assert_eq!(
        out(&tab),
        "https://b.test/secret?token=1:false https://b.test/2:true at 1 \
         from https://b.test/secret?token=1 by push"
    );
    act(&mut tab, "goto https://a.test/2");
    assert_eq!(out(&tab), "https://a.test/2:true at 0 from nowhere by push");
    act(&mut tab, "back");
    assert_eq!(
        out(&tab),
        "https://b.test/secret?token=1:false https://b.test/2:true at 1 from nowhere by traverse"
    );
}

/// Calls of the page, with their promises, states and names.
#[test]
fn a_page_drives_its_history() {
    let top = "<p id=out></p><button onclick=run()>Run</button><script>\
        const log = t => { document.getElementById('out').textContent += t + ' '; };\
        addEventListener('popstate', () => log('pop'));\
        async function run() {\
          const first = navigation.currentEntry;\
          await navigation.navigate('#a', { state: { n: 1 }, info: 'i' }).finished;\
          const second = navigation.currentEntry;\
          log(navigation.entries().length + ':' + second.getState().n);\
          await navigation.back().finished;\
          log(navigation.currentEntry === first);\
          await navigation.traverseTo(second.key).committed;\
          log(navigation.currentEntry === second);\
          navigation.updateCurrentEntry({ state: { n: 2 } });\
          second.ondispose = () => log('disposed');\
          navigation.navigate('#b', { history: 'replace' });\
          log(navigation.currentEntry.key === second.key && navigation.currentEntry.id !== second.id);\
          await navigation.navigate('https://[').finished.catch(e => log(e.name));\
          await navigation.forward().committed.catch(e => log(e.name));\
        }</script>";
    let run = || {
        let s = Session::new(Replay::new(site(vec![html(TOP, top)])));
        let mut tab = open(&s);
        click(&mut tab, "button", "Run");
        assert_eq!(tab.url(), "https://a.test/#b");
        out(&tab)
    };
    let said = run();
    assert_eq!(
        said,
        "pop 2:1 true pop true disposed pop true SyntaxError InvalidStateError pop"
    );
    assert_eq!(said, run(), "a replay gives the same");
}

/// A reload keeps the entry and its state, and says that it is one.
#[test]
fn a_reload_keeps_the_entry() {
    let top = "<p id=out></p><button onclick=\"history.replaceState('kept', ''); \
        navigation.updateCurrentEntry({ state: navigation.currentEntry.key }); location.reload()\">Again</button>\
        <script>const e = navigation.currentEntry;\
        document.getElementById('out').textContent = [history.state, e.getState() === e.key,\
        performance.getEntriesByType('navigation')[0].type, history.length].join();</script>";
    let s = Session::new(Replay::new(site(vec![html(TOP, top), html(TOP, top)])));
    let mut tab = open(&s);
    assert_eq!(out(&tab), ",false,navigate,1");
    click(&mut tab, "button", "Again");
    assert_eq!(out(&tab), "kept,true,reload,1");
}

/// The place in the page an entry is left at is the one it had before the jump.
#[test]
fn back_from_a_fragment_returns_to_the_place() {
    let top = "<p id=out></p><script>addEventListener('scroll', () => \
        document.getElementById('out').textContent += (scrollY > 0 ? 'down' : 'up') + ' ')</script>\
        <a href=#far>Far</a><div style='height: 3000px'></div><p id=far>Far away</p>\
        <div style='height: 3000px'></div>";
    let s = Session::new(Replay::new(site(vec![html(TOP, top)])));
    let mut tab = open(&s);
    click(&mut tab, "link", "Far");
    assert_eq!(out(&tab), "down");
    act(&mut tab, "back");
    assert_eq!(out(&tab), "down up");
}

/// A page's own way back is waited for: the earlier view loads as after the agent's.
#[test]
fn a_page_that_goes_back_itself_is_waited_for() {
    let top = "<p id=out>home</p><button onclick=\"history.pushState(1, '', '/deep')\">Deep</button>\
        <button onclick=\"history.back()\">Own</button><script>addEventListener('popstate', async () => {\
        document.getElementById('out').textContent = await (await fetch('/api')).text(); });</script>";
    let s = Session::new(Replay::new(site(vec![
        html(TOP, top),
        ex("GET", "https://a.test/api", 200, &[], "loaded"),
    ])));
    let mut tab = open(&s);
    click(&mut tab, "button", "Deep");
    click(&mut tab, "button", "Own");
    assert_eq!((tab.url(), &*out(&tab)), (TOP, "loaded"));
}

/// A page that puts a typed secret in its address does not show it to the agent.
#[test]
fn the_history_hides_typed_secrets() {
    let top = "<input aria-label=Code><button onclick=\"const v = document.querySelector('input').value;\
        history.pushState(1, '', '/a?c=' + v); history.pushState(1, '', '/b'); \
        history.replaceState(1, '', '/c?c=' + v)\">Go</button>";
    let env = pageon::Secrets::new(Replay::new(site(vec![html(TOP, top)]))).with(
        "code",
        pageon::Secret::value("typed-secret-value").origins(["https://a.test"]),
    );
    let s = Session::new(env);
    let mut tab = open(&s);
    let field = find(&tab.observe_full(), "textbox", "Code");
    act(&mut tab, &format!("type {field} \"secret://code\""));
    click(&mut tab, "button", "Go");
    let (urls, at) = tab.history();
    assert_eq!((urls.len(), at), (3, 2));
    assert!(
        urls[1].contains("/a?c=secret://code") && urls[2].contains("/c?c=secret://code"),
        "{urls:?}"
    );
}

/// Pages without scripts have a history as others do.
#[test]
fn back_from_a_form_returns_to_it() {
    let form =
        "<form action=/session method=post><input name=q value=1><button>Send</button></form>";
    let s = Session::new(Replay::new(site(vec![
        html(TOP, "<a href=/login>Sign in</a>"),
        html("https://a.test/login", form),
        ex("POST", "https://a.test/session", 200, &[], "<h1>Hello</h1>"),
        html("https://a.test/login", form),
    ])));
    let mut tab = open(&s);
    click(&mut tab, "link", "Sign in");
    click(&mut tab, "button", "Send");
    assert_eq!(tab.url(), "https://a.test/session");
    act(&mut tab, "back");
    assert_eq!(tab.url(), "https://a.test/login");
}
