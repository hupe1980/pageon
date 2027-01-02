//! Service workers (spec 257): installed by a page, they answer its requests and its site's
//! later visits, under the page's own rules.

mod common;

use std::cell::{Cell, RefCell};

use common::{html, page, redirect, site};
use pageon::{Action, Budget, Dump, LoadOptions, Recording, Replay, Session};
use pageon_env::{Env, Exchange, NetError, Request, Response};

/// A site whose network can be turned off, and what was asked of it. An address answers with
/// each of its files in turn, and stays at the last one.
struct Web {
    files: RefCell<Vec<Exchange>>,
    clock: Replay,
    off: Cell<bool>,
    asked: RefCell<Vec<String>>,
}

impl Web {
    fn new(exchanges: Vec<Exchange>) -> Self {
        Self {
            files: RefCell::new(exchanges),
            clock: Replay::new(site(Vec::new())),
            off: Cell::new(false),
            asked: RefCell::default(),
        }
    }

    /// The paths asked for since the last look.
    fn asked(&self) -> String {
        std::mem::take(&mut *self.asked.borrow_mut()).join(" ")
    }
}

impl Env for Web {
    fn fetch(&self, req: &Request) -> Result<Response, NetError> {
        let path = req.url.trim_start_matches("https://a.test").to_string();
        self.asked.borrow_mut().push(path);
        if self.off.get() {
            return Err(NetError::Network("connection refused".into()));
        }
        let mut files = self.files.borrow_mut();
        let of = |e: &Exchange| e.url == req.url;
        let Some(at) = files.iter().position(of) else {
            return Ok(Response {
                status: 404,
                headers: Vec::new(),
                body: Vec::new(),
                cache: Default::default(),
            });
        };
        let more = files.iter().filter(|e| of(e)).count() > 1;
        let e = if more {
            files.remove(at)
        } else {
            files[at].clone()
        };
        Ok(Response {
            status: e.status,
            headers: e.headers,
            body: e.body.unwrap_or_default().into_bytes(),
            cache: Default::default(),
        })
    }
    fn now_ms(&self) -> Result<u64, NetError> {
        self.clock.now_ms()
    }
    fn random_u64(&self) -> Result<u64, NetError> {
        self.clock.random_u64()
    }
}

const SAY: &str = "<!doctype html><title>t</title><pre id=o></pre><script>
  const say = s => o.append(s + ' ');
  const tries = async f => { try { return await f(); } catch (e) { return e.name; } };
  const text = async (...a) => (await fetch(...a)).text();
  const controlled = () => new Promise(r => navigator.serviceWorker.controller ? r() : navigator.serviceWorker.addEventListener('controllerchange', r, {once: true}));
  </script>";

fn js(path: &str, body: &str) -> Exchange {
    let url = format!("https://a.test{path}");
    page(&url, 200, &[("content-type", "text/javascript")], body)
}

fn plain(path: &str, body: &str) -> Exchange {
    let url = format!("https://a.test{path}");
    page(&url, 200, &[("content-type", "text/plain")], body)
}

fn doc(path: &str, body: &str) -> Exchange {
    html(&format!("https://a.test{path}"), &format!("{SAY}{body}"))
}

fn open<'s, 'w>(session: &'s Session<&'w Web>, path: &str) -> pageon::Tab<'s, &'w Web> {
    session
        .open(&format!("https://a.test{path}"), LoadOptions::default())
        .unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn shown(tab: &pageon::Tab<'_, &Web>) -> String {
    let text = tab.view(Dump::Text, Budget::o200k(4000));
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What the page at `/` shows, with these others on its site.
fn told(body: &str, mut others: Vec<Exchange>) -> String {
    others.push(doc("/", body));
    let web = Web::new(others);
    let session = Session::new(&web);
    let tab = open(&session, "/");
    // Seen when a test fails.
    eprintln!("{}", tab.view(Dump::Errors, Budget::o200k(4000)));
    shown(&tab)
}

/// Takes over at once and answers `/made`.
const MAKES: &str =
    "oninstall = () => skipWaiting(); onactivate = e => e.waitUntil(clients.claim());
  onfetch = e => { const u = new URL(e.request.url);
    if (u.pathname === '/made') e.respondWith(new Response('by the worker ' + e.request.method));
    if (u.pathname === '/fail') e.respondWith(Promise.reject(new Error('no'))); };";

/// [SR-001]
#[test]
fn a_page_installs_a_worker_and_its_requests_go_through_it() {
    let got = told(
        "<script>(async () => {
         const sw = navigator.serviceWorker;
         say(sw.controller);
         const reg = await sw.register('/sw.js');
         say(reg.scope); say(reg instanceof ServiceWorkerRegistration); say(reg.installing.state);
         say((await sw.ready) === reg);
         await controlled();
         say(reg.active === sw.controller); say(sw.controller.state); say(sw.controller.scriptURL);
         say(await text('/made')); say(await text('/plain')); say(await tries(() => text('/fail')));
         })();</script>",
        vec![js("/sw.js", MAKES), plain("/plain", "from the site")],
    );
    assert_eq!(
        got,
        "null https://a.test/ true installing true true activating https://a.test/sw.js by the worker GET from the site TypeError"
    );
}

#[test]
fn a_site_shows_what_it_kept_without_a_network() {
    let worker = "const FILES = ['/', '/style.css', '/app.js', '/data'];
      oninstall = e => e.waitUntil(caches.open('v1').then(c => c.addAll(FILES)));
      onfetch = e => e.respondWith(caches.match(e.request).then(r => r || fetch(e.request)));";
    let web = Web::new(vec![
        doc(
            "/",
            "<link rel=stylesheet href=/style.css><p class=gone>hidden</p><script src=/app.js></script>
             <script>navigator.serviceWorker.register('/sw.js')</script>",
        ),
        js("/sw.js", worker),
        js("/app.js", "text('/data').then(say)"),
        plain("/data", "the data"),
        page(
            "https://a.test/style.css",
            200,
            &[("content-type", "text/css")],
            ".gone { display: none }",
        ),
    ]);
    let session = Session::new(&web);
    let mut tab = open(&session, "/");
    assert_eq!(shown(&tab), "the data");
    let first = tab.observe();
    assert!(!first.contains("offline-copy"), "{first}");
    drop(tab);
    web.asked();
    web.off.set(true);
    let mut tab = open(&session, "/");
    assert_eq!(shown(&tab), "the data");
    // Only the worker's own script was asked for, to see whether there is a new one.
    assert_eq!(web.asked(), "/sw.js");
    let view = tab.observe();
    assert!(
        view.contains("offline-copy:\"") && view.contains("old, reload asks the site"),
        "{view}"
    );
}

/// [SR-001]
#[test]
fn a_worker_is_registered_only_where_its_site_allows() {
    let b = page(
        "https://b.test/sw.js",
        200,
        &[("content-type", "text/javascript")],
        "",
    );
    let got = told(
        "<script>(async () => {
         const reg = (...a) => tries(async () => new URL((await navigator.serviceWorker.register(...a)).scope).pathname);
         say(await reg('/dir/sw.js')); say(await reg('/dir/sw.js', {scope: '/'}));
         say(await reg('/wide/sw.js', {scope: '/'})); say(await reg('https://b.test/sw.js'));
         say(await reg('/text.js')); say(await reg('/none.js')); say(await reg('/broken.js'));
         say(await reg('/moved.js')); say(await reg('data:text/javascript,'));
         say((await navigator.serviceWorker.getRegistrations()).length);
         say((await navigator.serviceWorker.getRegistration('/dir/x')).scope);
         say(await (await navigator.serviceWorker.getRegistration('/dir/x')).unregister());
         say(new URL((await navigator.serviceWorker.getRegistration('/dir/x')).scope).pathname);
         })();</script>",
        vec![
            js("/dir/sw.js", ""),
            page(
                "https://a.test/wide/sw.js",
                200,
                &[
                    ("content-type", "text/javascript"),
                    ("service-worker-allowed", "/"),
                ],
                "",
            ),
            b,
            plain("/text.js", ""),
            js("/broken.js", "throw new Error('broken')"),
            redirect("https://a.test/moved.js", "https://a.test/dir/sw.js"),
        ],
    );
    assert_eq!(
        got,
        "/dir/ SecurityError / SecurityError SecurityError TypeError TypeError SecurityError TypeError \
         2 https://a.test/dir/ true /"
    );
}

/// [SR-002]
#[test]
fn what_a_site_keeps_is_its_own() {
    let keeps =
        "<script>(async () => { await (await caches.open('v1')).put('/x', new Response('mine'));
        say(await caches.keys()); })()</script>";
    let reads = "<script>(async () => { say((await caches.keys()).length);
        say(await (await caches.match('/x'))?.text());
        say((await navigator.serviceWorker.getRegistrations()).length); })()</script>";
    let web = Web::new(vec![
        doc(
            "/",
            &format!("{keeps}<script>navigator.serviceWorker.register('/sw.js')</script>"),
        ),
        doc("/second", reads),
        js("/sw.js", ""),
        html("https://b.test/", &format!("{SAY}{reads}")),
        html(
            "https://b.test/around",
            "<iframe src=https://a.test/second></iframe>",
        ),
    ]);
    let session = Session::new(&web);
    assert_eq!(shown(&open(&session, "/")), "v1");
    assert_eq!(shown(&open(&session, "/second")), "1 mine 1");
    let at = |url: &str| {
        let tab = session.open(url, LoadOptions::default());
        tab.unwrap_or_else(|e| panic!("{e}")).observe()
    };
    let other = at("https://b.test/");
    assert!(other.contains("0 undefined 0"), "{other}");
    // Inside another site, a site's storage is another one.
    let framed = at("https://b.test/around");
    assert!(framed.contains("0 undefined 0"), "{framed}");
    // Another session starts with nothing.
    let other = Session::new(&web);
    assert_eq!(shown(&open(&other, "/second")), "0 undefined 0");
}

/// [SR-003]
#[test]
fn what_another_site_did_not_share_stays_unread() {
    let worker = format!(
        "{MAKES} addEventListener('fetch', e => {{ const u = new URL(e.request.url);
         if (u.pathname === '/look') e.respondWith((async () => {{
           const r = await fetch('https://b.test/secret', {{mode: 'no-cors'}});
           const c = await caches.open('v1'); await c.put('/kept', r.clone());
           const k = await c.match('/kept');
           return new Response([r.type, r.status, [...r.headers].length, await r.text(), k.type, k.status, await k.text()].join('/'));
         }})());
         if (u.pathname === '/swap') e.respondWith(caches.match('/kept')); }});"
    );
    let got = told(
        "<script>(async () => {
         await navigator.serviceWorker.register('/sw.js'); await controlled();
         say(await text('/look'));
         say(await tries(() => text('/swap')));
         const r = await fetch('/swap', {mode: 'no-cors'});
         say(r.type); say(r.status); say('[' + await r.text() + ']');
         say(await tries(() => text('https://b.test/secret')));
         })();</script>",
        vec![
            js("/sw.js", &worker),
            page(
                "https://b.test/secret",
                200,
                &[("content-type", "text/plain"), ("x-secret", "1")],
                "the secret",
            ),
        ],
    );
    assert_eq!(got, "opaque/0/0//opaque/0/ TypeError opaque 0 [] TypeError");
}

/// [SR-005]
#[test]
fn a_worker_that_does_not_answer_holds_no_page() {
    let worker = "oninstall = () => skipWaiting(); onactivate = e => e.waitUntil(clients.claim());
      onfetch = e => { const p = new URL(e.request.url).pathname;
        if (p === '/never') e.respondWith(new Promise(() => {}));
        if (p === '/late') e.respondWith(new Promise(r => setTimeout(r, 60000)));
        if (p === '/loop') for (;;);
        if (p === '/throws') throw new Error('no'); };";
    let others = vec![
        js("/sw.js", worker),
        plain("/never", "one"),
        plain("/late", "two"),
        plain("/loop", "three"),
        plain("/throws", "four"),
        doc(
            "/",
            "<script>(async () => { await navigator.serviceWorker.register('/sw.js'); await controlled();
             for (const p of ['/never', '/late', '/throws', '/loop']) say(await tries(() => text(p)));
             })();</script>",
        ),
        doc("/never", "<p>the page</p>"),
    ];
    let web = Web::new(others);
    let session = Session::new(&web);
    let tab = open(&session, "/");
    assert_eq!(shown(&tab), "one two four three");
    let errors = tab.view(Dump::Errors, Budget::o200k(4000));
    assert!(errors.contains("gave no answer in time"), "{errors}");
}

/// [SR-005]
#[test]
fn what_a_worker_loads_ahead_does_not_hold_the_view() {
    let files: Vec<String> = (0..40).map(|i| format!("'/f{i}'")).collect();
    let worker = format!(
        "oninstall = e => e.waitUntil(caches.open('v').then(c => c.addAll([{}])));",
        files.join(",")
    );
    let mut all: Vec<_> = (0..40).map(|i| plain(&format!("/f{i}"), "x")).collect();
    all.push(js("/sw.js", &worker));
    all.push(doc(
        "/",
        "<p>ready</p><script>navigator.serviceWorker.register('/sw.js').then(() => say('registered'))</script>",
    ));
    let web = Web::new(all.clone());
    let session = Session::new(&web);
    let mut tab = open(&session, "/");
    let view = tab.observe();
    assert!(!view.contains("pending"), "{view}");
    assert!(shown(&tab).contains("ready"));
    // A page that is not kept installs nothing, and no promise of it fails.
    let web = Web::new(all);
    let doc = Session::new(&web)
        .load("https://a.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(doc.dump(Dump::Text).trim(), "ready");
    assert_eq!(web.asked(), "/");
}

/// [SR-006]
#[test]
fn a_reload_asks_the_site_first() {
    let worker =
        "oninstall = e => { skipWaiting(); e.waitUntil(caches.open('v').then(c => c.add('/'))); };
      onactivate = e => e.waitUntil(clients.claim());
      onfetch = e => e.respondWith(caches.match(e.request).then(r => r || fetch(e.request)));";
    let first = |n: &str| {
        doc(
            "/",
            &format!("<p>{n}</p><script>navigator.serviceWorker.register('/sw.js')</script>"),
        )
    };
    let web = Web::new(vec![
        first("one"),
        first("one"),
        first("two"),
        doc("/other", "<p>other</p>"),
        js("/sw.js", worker),
    ]);
    let session = Session::new(&web);
    let mut tab = open(&session, "/");
    let go = |tab: &mut pageon::Tab<'_, &Web>, path: &str| {
        tab.act(Action::Goto(format!("https://a.test{path}")))
            .unwrap_or_else(|e| panic!("{e}"));
        shown(tab)
    };
    assert_eq!(go(&mut tab, "/other"), "other");
    assert_eq!(go(&mut tab, "/"), "one");
    assert!(tab.observe().contains("offline-copy"));
    assert_eq!(go(&mut tab, "/"), "two");
    assert!(!tab.observe().contains("offline-copy"));
    // Without a network, what was kept is better than nothing.
    web.off.set(true);
    assert_eq!(go(&mut tab, "/"), "one");
}

#[test]
fn a_frame_goes_through_the_worker_of_its_site() {
    let worker = format!(
        "{MAKES} addEventListener('fetch', e => {{ if (e.request.mode === 'navigate' && e.request.destination === 'iframe')
         e.respondWith(new Response('<p>made for ' + new URL(e.request.url).pathname + ' ' + e.request.headers.get('accept').includes('text/html'), {{headers: {{'content-type': 'text/html'}}}})); }});"
    );
    let got = told(
        "<script>(async () => {
         await navigator.serviceWorker.register('/sw.js'); await controlled();
         const f = document.createElement('iframe'); f.src = '/inside';
         await new Promise(r => { f.onload = r; document.body.append(f); });
         say(f.contentDocument.body.textContent);
         say(!!f.contentWindow.navigator.serviceWorker.controller);
         const g = document.createElement('iframe'); g.srcdoc = '<p>x';
         await new Promise(r => { g.onload = r; document.body.append(g); });
         say(await (await g.contentWindow.fetch('/made')).text());
         })();</script>",
        vec![js("/sw.js", &worker)],
    );
    assert!(
        got.starts_with("made for /inside true true by the worker GET"),
        "{got}"
    );
}

#[test]
fn a_page_and_its_worker_write_to_each_other() {
    let worker = format!(
        "{MAKES} onmessage = async e => {{
         if (e.ports[0]) e.ports[0].postMessage('port ' + e.data);
         else {{ e.source.postMessage({{got: e.data, type: e.source.type, all: (await clients.matchAll()).length}}); }} }};"
    );
    let got = told(
        "<script>(async () => {
         const sw = navigator.serviceWorker;
         await sw.register('/sw.js'); await controlled();
         sw.controller.postMessage('hello');
         const m = await new Promise(r => sw.onmessage = e => r(e));
         say(JSON.stringify(m.data)); say(m.source === sw.controller); say(m.origin);
         const c = new MessageChannel(); sw.controller.postMessage('two', [c.port2]);
         say((await new Promise(r => c.port1.onmessage = r)).data);
         })();</script>",
        vec![js("/sw.js", &worker)],
    );
    assert_eq!(
        got,
        r#"{"got":"hello","type":"window","all":1} true https://a.test port two"#
    );
}

#[test]
fn a_new_version_takes_over_when_it_may() {
    let version = |n: u32| {
        format!(
            "self.addEventListener('install', e => e.waitUntil(caches.open('v{n}')));
             self.addEventListener('activate', e => e.waitUntil((async () => {{
               for (const k of await caches.keys()) if (k !== 'v{n}') await caches.delete(k); await clients.claim(); }})()));
             self.addEventListener('message', e => skipWaiting());
             self.addEventListener('fetch', e => {{ if (e.request.url.endsWith('/made')) e.respondWith(new Response('v{n}')); }});"
        )
    };
    let got = told(
        "<script>(async () => {
         const sw = navigator.serviceWorker, reg = await sw.register('/sw.js');
         await controlled(); say(await text('/made'));
         const found = new Promise(r => reg.onupdatefound = r);
         await reg.update(); await found;
         const next = reg.installing; say(next !== sw.controller);
         await new Promise(r => next.onstatechange = () => next.state === 'installed' && r());
         say(reg.waiting === next); say(await text('/made'));
         const changed = new Promise(r => sw.addEventListener('controllerchange', r, {once: true}));
         reg.waiting.postMessage('go'); await changed;
         say(await text('/made')); say(sw.controller === next); say(reg.waiting);
         await new Promise(r => setTimeout(r, 50)); say(await caches.keys());
         })();</script>",
        vec![js("/sw.js", &version(1)), js("/sw.js", &version(2))],
    );
    assert_eq!(got, "v1 true true v1 v2 true null v2");
}

/// [SR-004]
#[test]
fn a_worker_reaches_what_its_page_reaches() {
    let worker = format!(
        "{MAKES} importScripts('/lib.js'); addEventListener('fetch', e => {{ const u = new URL(e.request.url);
         if (u.pathname === '/near') e.respondWith(fetch('http://127.0.0.1/admin').catch(x => new Response(x.name)));
         if (u.pathname === '/lib') e.respondWith(new Response(LIB)); }});"
    );
    let web = Web::new(vec![
        js("/sw.js", &worker),
        js("/lib.js", "const LIB = 'imported'"),
        doc(
            "/",
            "<script>(async () => { await navigator.serviceWorker.register('/sw.js'); await controlled();
             say(await text('/near')); say(await text('/lib')); })();</script>",
        ),
    ]);
    let session = Session::new(&web);
    let tab = open(&session, "/");
    assert_eq!(shown(&tab), "TypeError imported");
    assert!(!web.asked().contains("127.0.0.1"));
}

#[test]
fn push_and_notifications_are_refused() {
    let got = told(
        "<script>(async () => {
         const reg = await navigator.serviceWorker.register('/sw.js'); await navigator.serviceWorker.ready;
         say(await reg.pushManager.permissionState({userVisibleOnly: true}));
         say(await tries(() => reg.pushManager.subscribe({userVisibleOnly: true, applicationServerKey: new Uint8Array(65)})));
         say(await reg.pushManager.getSubscription());
         say(await tries(() => reg.showNotification('hi')));
         say(await tries(() => reg.sync.register('later')));
         })();</script>",
        vec![js("/sw.js", "")],
    );
    assert_eq!(got, "denied NotAllowedError null TypeError NotAllowedError");
}

#[test]
fn a_recording_shows_the_same_pages() {
    let worker = "oninstall = e => { skipWaiting(); e.waitUntil(caches.open('v').then(c => c.addAll(['/', '/data']))); };
      onactivate = e => e.waitUntil(clients.claim());
      onfetch = e => e.respondWith(caches.match(e.request).then(r => r || fetch(e.request)));";
    let web = Web::new(vec![
        doc(
            "/",
            "<script>navigator.serviceWorker.register('/sw.js'); text('/data').then(say)</script>",
        ),
        plain("/data", "kept"),
        js("/sw.js", worker),
    ]);
    let run = |session: &Session<&dyn Env>| {
        let open = || session.open("https://a.test/", LoadOptions::default());
        let first = open().unwrap_or_else(|e| panic!("{e}")).observe();
        let mut second = open().unwrap_or_else(|e| panic!("{e}"));
        format!("{first}\n{}", second.observe())
    };
    let recording = Recording::new(&web);
    let live = run(&Session::new(&recording as &dyn Env));
    assert!(live.contains("offline-copy"), "{live}");
    let replay = Replay::new(recording.log());
    assert_eq!(run(&Session::new(&replay as &dyn Env)), live);
}

/// [SR-004]: what a page may not send once the agent has acted, its worker may not either.
#[test]
fn a_worker_is_no_way_around_an_approval() {
    let worker = format!(
        "{MAKES} const post = p => fetch(p, {{method: 'POST', body: '{{}}'}}).then(r => 'sent', () => 'held');
         addEventListener('fetch', e => {{ const p = new URL(e.request.url).pathname;
           if (p === '/pass') e.respondWith(fetch(e.request));
           if (p === '/own') e.respondWith(post('/order').then(t => new Response(t))); }});
         onmessage = async e => e.source.postMessage(await post('/note'));"
    );
    let page = "<button onclick='go()'>Buy</button><script>
      navigator.serviceWorker.register('/sw.js');
      navigator.serviceWorker.onmessage = e => say('note ' + e.data);
      const go = async () => {
        say('pass ' + await fetch('/pass', {method: 'POST', body: '{}'}).then(() => 'sent', () => 'held'));
        say('own ' + await text('/own'));
        navigator.serviceWorker.controller.postMessage('go'); };
      </script>";
    let web = Web::new(vec![
        doc("/", page),
        js("/sw.js", &worker),
        plain("/pass", "x"),
        plain("/order", "x"),
        plain("/note", "x"),
    ]);
    pageon::Config::new()
        .run_on(&web, |env| {
            let s = Session::new(env);
            let mut tab = s
                .open("https://a.test/", LoadOptions::default())
                .unwrap_or_else(|e| panic!("{e}"));
            let buy = common::find(&tab.observe(), "button", "Buy");
            tab.act(format!("click {buy}").parse().unwrap()).unwrap();
            tab.act("wait 1".parse().unwrap()).unwrap();
            let text = tab.view(Dump::Text, Budget::o200k(4000));
            for held in ["pass held", "own held", "note held"] {
                assert!(text.contains(held), "{held}: {text}");
            }
        })
        .unwrap();
    let asked = web.asked();
    assert!(
        !["/pass", "/order", "/note"]
            .iter()
            .any(|p| asked.contains(p)),
        "{asked}"
    );
}

/// [SR-004]
#[test]
fn a_worker_has_the_policies_its_script_came_with() {
    let worker = format!(
        "{MAKES} let evals = 'evals'; try {{ eval('1') }} catch (e) {{ evals = e.name }}
         addEventListener('fetch', e => {{ const p = new URL(e.request.url).pathname;
           if (p === '/eval') e.respondWith(new Response(evals));
           if (p === '/own') e.respondWith(fetch('/data').then(r => r.text(), () => 'held').then(t => new Response(t)));
           if (p === '/pass') e.respondWith(fetch(e.request).catch(() => new Response('held'))); }});"
    );
    let strict = page(
        "https://a.test/sw.js",
        200,
        &[
            ("content-type", "text/javascript"),
            (
                "content-security-policy",
                "default-src 'self'; connect-src 'none'",
            ),
        ],
        &worker,
    );
    let got = told(
        "<script>(async () => {
         await navigator.serviceWorker.register('/sw.js'); await controlled();
         say(await text('/made')); say(await text('/eval')); say(await text('/own'));
         say(await text('/pass')); say(await text('/data'));
         })();</script>",
        vec![strict, plain("/data", "data"), plain("/pass", "data")],
    );
    assert_eq!(got, "by the worker GET EvalError held held data");
}

/// [SR-003]
#[test]
fn a_redirect_in_an_answer_goes_only_where_the_request_lets_it() {
    let worker = format!(
        "{MAKES} addEventListener('fetch', e => {{ const p = new URL(e.request.url).pathname;
           if (p === '/moved') e.respondWith(Response.redirect('/there'));
           if (p === '/led') e.respondWith(fetch('/leads'));
           if (p === '/foreign') e.respondWith(fetch('/away')); }});"
    );
    let open = [
        ("access-control-allow-origin", "*"),
        ("content-type", "text/html"),
    ];
    let web = Web::new(vec![
        doc(
            "/",
            "<script>(async () => {
             await navigator.serviceWorker.register('/sw.js'); await controlled();
             say((await fetch('/moved', {redirect: 'manual'})).type);
             say(await tries(() => text('/moved', {redirect: 'error'})));
             say(await text('/led')); say(await tries(() => text('/led', {redirect: 'error'})));
             })();</script>",
        ),
        js("/sw.js", &worker),
        doc("/there", "<p>arrived"),
        plain("/leads", "x"),
        redirect("https://a.test/leads", "https://a.test/data"),
        plain("/data", "led"),
        redirect("https://a.test/away", "https://b.test/"),
        page("https://b.test/", 200, &open, "<p>of b"),
        doc("/foreign", "<p>its own"),
    ]);
    web.files
        .borrow_mut()
        .retain(|e| !(e.url.ends_with("/leads") && e.status == 200));
    let session = Session::new(&web);
    let mut tab = open_first(&session);
    assert_eq!(shown(&tab), "opaqueredirect TypeError led TypeError");
    let mut go = |to: &str| {
        let went = tab.act(Action::Goto(format!("https://a.test{to}")));
        went.unwrap_or_else(|e| panic!("{to}: {e}"));
        (tab.url().to_string(), shown(&tab))
    };
    let there = ("https://a.test/there".to_string(), "arrived".to_string());
    assert_eq!(go("/moved"), there);
    // What another site lets scripts read is not shown as its page, without its headers.
    let own = ("https://a.test/foreign".to_string(), "its own".to_string());
    assert_eq!(go("/foreign"), own);
}

fn open_first<'s, 'w>(session: &'s Session<&'w Web>) -> pageon::Tab<'s, &'w Web> {
    open(session, "/")
}

/// [SR-001]
#[test]
fn registrations_at_one_scope_happen_one_after_another() {
    let got = told(
        "<script>(async () => {
         const sw = navigator.serviceWorker;
         const at = (r) => [r.installing, r.waiting, r.active].map(w => w ? w.scriptURL.slice(-4) + w.state : '-').join();
         const [a, b] = await Promise.all([
           sw.register('/a.js', {scope: '/x'}).then(r => (say(at(r)), r)),
           sw.register('/b.js', {scope: '/x'}).then(r => (say(at(r)), r))]);
         say(a === b);
         const last = b.installing;
         const state = (w, s) => w.state === s ? 0 : new Promise(r => w.addEventListener('statechange', () => w.state === s && r()));
         await state(last, 'activated');
         const gone = state(last, 'redundant');
         say(await b.unregister()); await gone; say(at(b));
         })();</script>",
        vec![
            js("/a.js", "oninstall = e => e.waitUntil(new Promise(r => setTimeout(r, 50)))"),
            js("/b.js", "0"),
        ],
    );
    assert_eq!(
        got,
        "a.jsinstalling,-,- b.jsinstalling,-,a.jsactivated true true -,-,-"
    );
}

#[test]
fn an_event_lasts_until_its_microtasks_ran() {
    let worker = "const tell = []; self.addEventListener('install', e => {
           Promise.resolve().then(() => { try { e.waitUntil(1); tell.push('in time') } catch (x) { tell.push(x.name) } });
           setTimeout(() => { try { e.waitUntil(1); tell.push('in time') } catch (x) { tell.push(x.name) } }, 50);
           e.waitUntil(skipWaiting().then(() => tell.push('skipped'))); });
         onactivate = e => e.waitUntil(clients.claim());
         onfetch = e => { if (e.request.url.endsWith('/tell')) Promise.resolve().then(() => e.respondWith(new Response(tell.join()))); };";
    let got = told(
        "<script>(async () => {
         await navigator.serviceWorker.register('/sw.js'); await controlled();
         await new Promise(r => setTimeout(r, 100)); say(await text('/tell'));
         })();</script>",
        vec![js("/sw.js", worker)],
    );
    assert_eq!(got, "in time,skipped,InvalidStateError");
}

/// A worker that sends a script of a frame on is not asked for it again.
#[test]
fn a_worker_that_passes_everything_on_serves_frames_and_workers() {
    let worker = "oninstall = () => skipWaiting(); onactivate = e => e.waitUntil(clients.claim());
         onfetch = e => e.respondWith(fetch(e.request));
         onmessage = e => e.data.port.postMessage(e.data.word);";
    let web = Web::new(vec![
        doc(
            "/",
            "<script>(async () => {
             const sw = navigator.serviceWorker; await sw.register('/sw.js'); await controlled();
             const f = document.createElement('iframe'); f.src = '/frame';
             onmessage = e => { say(e.data); next(); };
             let next; const heard = () => new Promise(r => next = r);
             let wait = heard(); document.body.append(f); await wait;
             wait = heard(); new Worker('/w.js').onmessage = e => { say(e.data); next(); }; await wait;
             const c = new MessageChannel(); wait = heard();
             c.port1.onmessage = e => { say(e.data); next(); };
             sw.controller.postMessage({port: c.port2, word: 'port in a message'}, [c.port2]); await wait;
             say(await (await fetch(new f.contentWindow.Request('/data'))).text());
             })();</script>",
        ),
        js("/sw.js", worker),
        doc("/frame", "<script src='/f.js'></script>"),
        js("/f.js", "parent.postMessage('frame', '*')"),
        js("/w.js", "postMessage('worker')"),
        plain("/data", "data"),
    ]);
    let session = Session::new(&web);
    let tab = open_first(&session);
    assert_eq!(shown(&tab), "frame worker port in a message data");
    let asked = web.asked();
    assert_eq!(asked.matches("/f.js").count(), 1, "{asked}");
    assert_eq!(asked.matches("/w.js").count(), 1, "{asked}");
}
