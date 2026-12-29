//! What the documents of a site share (D162): storage and its events, channels, locks and
//! cookies between frames, workers and tabs; under another top-level site, each has its own.

mod common;

use common::*;
use pageon::{Action, LoadOptions, Popup, Replay, Session, Tab};

type Page<'s> = Tab<'s, Replay>;

fn session(pages: Vec<pageon_env::Exchange>) -> Session<Replay> {
    Session::new(Replay::new(site(pages)))
}

fn open<'s>(s: &'s Session<Replay>, url: &str) -> Page<'s> {
    let mut tab = s
        .open(url, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    tab.observe();
    tab
}

fn click(tab: &mut Page<'_>, name: &str) {
    let r = find(&tab.observe_full(), "button", name);
    tab.act(Action::Click(r)).unwrap_or_else(|e| panic!("{e}"));
}

fn popup<'s>(tab: &mut Page<'s>) -> Page<'s> {
    match tab.popup() {
        Some(Ok(Popup::Tab(t))) => *t,
        other => panic!("no tab: {other:?}"),
    }
}

fn out(tab: &mut Page<'_>) -> String {
    tab.observe();
    let errors = tab.document().errors();
    assert!(errors.is_empty(), "{errors:#?}");
    text_of(tab.document(), "out")
}

/// What `script` writes with `log(…)`, joined by `|`, in a page at `url`.
fn run(url: &str, script: &str, more: Vec<pageon_env::Exchange>) -> String {
    let page = format!(
        "<body><p id=out></p><script>const log = (...a) => out.textContent += (out.textContent ? '|' : '') + a.join(' ');
         const fails = async f => {{ try {{ await f(); return 'fine' }} catch (e) {{ return e.name }} }};
         const gone = () => new Promise(r => setTimeout(r, 20));
         (async () => {{ {script} }})().catch(e => log('failed', e, e.stack));</script>"
    );
    let mut pages = vec![html(url, &page)];
    pages.extend(more);
    out(&mut open(&session(pages), url))
}

#[test]
fn a_sign_out_in_one_tab_reaches_the_others() {
    let page = "<p id=out></p><button onclick=\"localStorage.user = 'ada'; sessionStorage.step = '1'; c.postMessage({ hello: [1] })\">In</button>
      <button onclick=\"localStorage.removeItem('user'); localStorage.removeItem('user')\">Out</button>
      <button onclick=\"localStorage.clear()\">Clear</button>
      <button onclick=\"out.textContent += ' step:' + sessionStorage.step\">Step</button>
      <script>const c = new BroadcastChannel('app');
      c.onmessage = e => out.textContent += ` ${e.origin}:${JSON.stringify(e.data)}`;
      onstorage = e => out.textContent += ` ${e.key}:${e.oldValue}>${e.newValue}@${new URL(e.url).pathname}:${e.storageArea === localStorage}`;
      </script>";
    let s = session(vec![
        html("https://a.test/", page),
        html("https://a.test/b", page),
    ]);
    let (mut a, mut b) = (open(&s, "https://a.test/"), open(&s, "https://a.test/b"));
    click(&mut a, "In");
    click(&mut a, "Out");
    click(&mut a, "Clear");
    click(&mut b, "Step");
    assert_eq!(
        out(&mut b),
        "user:null>ada@/:true https://a.test:{\"hello\":[1]} user:ada>null@/:true step:undefined"
    );
    click(&mut a, "Step");
    assert_eq!(out(&mut a), "step:1");
}

#[test]
fn an_opened_window_starts_with_a_copy_of_the_session() {
    let page = "<button onclick=\"sessionStorage.a = 1; window.open('/w'); sessionStorage.a = 2\">Copy</button>
      <button onclick=\"sessionStorage.a = 1; window.open('/w', '', 'noopener')\">Alone</button>";
    let w = "<p id=out></p><script>out.textContent = sessionStorage.a</script>";
    for (name, sees) in [("Copy", "1"), ("Alone", "")] {
        let s = session(vec![
            html("https://a.test/", page),
            html("https://a.test/w", w),
        ]);
        let mut tab = open(&s, "https://a.test/");
        click(&mut tab, name);
        assert_eq!(out(&mut popup(&mut tab)), sees, "{name}");
    }
}

/// SR-001: a widget has its own storage, channels and locks under each top-level site.
#[test]
fn a_widget_cannot_tell_that_two_sites_have_the_same_visitor() {
    let widget = "<p id=out></p><script>const seen = [];
      const c = new BroadcastChannel('id');
      c.onmessage = e => seen.push(e.data);
      onstorage = e => seen.push(e.key);
      const user = localStorage.user;
      localStorage.user = 'x'; sessionStorage.user = 'x';
      c.postMessage('hello');
      navigator.locks.request('id', { ifAvailable: true }, async l => {
        const held = (await navigator.locks.query()).held.length;
        out.textContent = `${user} ${!!l} ${held} ${(await indexedDB.databases()).length}`;
        const r = indexedDB.open('db'); r.onsuccess = () => {};
        parent.postMessage(out.textContent, '*');
        return new Promise(() => {});
      });
      if (parent !== self) onmessage = () => parent.postMessage('heard ' + seen, '*');</script>";
    let host = "<p id=out></p><iframe src=https://w.test/></iframe><button onclick=\"frames[0].postMessage(1, '*')\">Ask</button>
      <script>onmessage = e => out.textContent += e.data + '. '</script>";
    let s = session(vec![
        html("https://a.test/", host),
        html("https://w.test/", widget),
        html("https://b.test/", host),
        html("https://w.test/", widget),
        html("https://w.test/", widget),
    ]);
    let mut a = open(&s, "https://a.test/");
    let mut b = open(&s, "https://b.test/");
    let mut own = open(&s, "https://w.test/");
    for tab in [&mut a, &mut b] {
        click(tab, "Ask");
        assert_eq!(out(tab), "undefined true 1 0. heard .");
    }
    assert_eq!(out(&mut own), "undefined true 1 0");
}

#[test]
fn a_frame_of_the_same_site_shares_with_the_page() {
    let page = "<p id=out></p><iframe src=/f></iframe><script>
      const c = new BroadcastChannel('id');
      c.onmessage = e => out.textContent += 'page:' + e.data + ' ';
      onstorage = () => out.textContent += 'own ';</script>";
    let frame = "<script>onstorage = e => c.postMessage('saw ' + e.newValue);
      const c = new BroadcastChannel('id'); c.onmessage = () => c.postMessage('not mine');
      c.postMessage('up'); parent.localStorage.k = 'v';</script>";
    let s = session(vec![
        html("https://a.test/", page),
        html("https://a.test/f", frame),
    ]);
    assert_eq!(out(&mut open(&s, "https://a.test/")), "page:up page:saw v");
}

/// SR-002: two tabs that answer each other without end do not hold up the agent.
#[test]
#[allow(clippy::disallowed_methods)] // a bound on real time
fn tabs_that_answer_each_other_for_ever_come_to_an_end() {
    let page = "<p id=n>0</p><button onclick=\"for (let i = 0; i < 50; i++) c.postMessage(i); localStorage.n = 0\">Start</button><script>
      const c = new BroadcastChannel('x'); let k = 0;
      c.onmessage = () => { n.textContent = ++k; c.postMessage(k); };
      onstorage = () => { localStorage.n = Math.random(); };</script>";
    let s = session(vec![
        html("https://a.test/", page),
        html("https://a.test/", page),
    ]);
    let (mut a, mut b) = (open(&s, "https://a.test/"), open(&s, "https://a.test/"));
    let start = std::time::Instant::now();
    click(&mut a, "Start");
    b.observe();
    assert!(start.elapsed().as_secs() < 10, "{:?}", start.elapsed());
    assert_ne!(text_of(b.document(), "n"), "0");
}

/// SR-002: what waits for a page has a bound, and so have its channels and locks.
#[test]
fn a_page_cannot_fill_the_memory_with_messages() {
    let got = run(
        "https://a.test/",
        "const all = []; let made = 'fine';
         try { for (let i = 0; i < 5000; i++) all.push(new BroadcastChannel('x')) } catch (e) { made = e.name }
         log(all.length, made);
         const held = []; let last;
         for (let i = 0; i < 1030; i++) (last = navigator.locks.request('l' + i, () => new Promise(() => {}))).catch(() => {});
         log(await fails(() => last));",
        Vec::new(),
    );
    assert_eq!(got, "1024 QuotaExceededError|QuotaExceededError");
}

/// SR-002: a page that posts without end keeps a bounded number of messages, and says so once.
#[test]
fn a_full_mailbox_is_told() {
    let page = "<p id=out>0</p><script>let n = 0;
        new BroadcastChannel('x').onmessage = () => out.textContent = ++n;
        const c = new BroadcastChannel('x');
        for (let i = 0; i < 5000; i++) c.postMessage(i);</script>";
    let s = session(vec![html("https://a.test/", page)]);
    let mut tab = open(&s, "https://a.test/");
    tab.observe();
    let doc = tab.document();
    let errors: Vec<String> = doc.errors().iter().map(|e| e.message.clone()).collect();
    assert_eq!(errors.len(), 1, "{errors:#?}");
    assert!(
        errors[0].contains("4096 messages are already waiting"),
        "{errors:#?}"
    );
    assert_eq!(text_of(doc, "out"), "4096");
}

/// SR-003: a sandboxed frame has no storage, and its channels reach only its own workers.
#[test]
fn a_sandboxed_frame_is_alone() {
    let frame = "<script>(async () => {
        const fails = async f => { try { await f(); return 'fine' } catch (e) { return e.name } };
        const got = [
          await fails(() => localStorage), await fails(() => sessionStorage),
          await fails(() => navigator.locks.request('x', () => {})), await fails(() => navigator.locks.query()),
          await fails(() => cookieStore.getAll()), await fails(() => cookieStore.set('a', 'b')),
          await fails(() => navigator.storage.estimate())];
        const c = new BroadcastChannel('x');
        c.onmessage = e => { got.push(e.data + '@' + e.origin); parent.postMessage(got.join(), '*'); };
        new Worker(URL.createObjectURL(new Blob([\"new BroadcastChannel('x').postMessage('worker')\"])));
      })()</script>";
    let page = "<p id=out></p><script>const c = new BroadcastChannel('x');
        c.onmessage = e => out.textContent += 'heard ' + e.data;
        onmessage = e => { out.textContent += e.data; c.postMessage('page'); };</script>
        <iframe sandbox=allow-scripts src=/f></iframe><iframe sandbox=allow-scripts src=/f></iframe>";
    let s = session(vec![
        html("https://a.test/", page),
        html("https://a.test/f", frame),
        html("https://a.test/f", frame),
    ]);
    let each = "SecurityError,SecurityError,SecurityError,SecurityError,SecurityError,SecurityError,TypeError,worker@null";
    assert_eq!(
        out(&mut open(&s, "https://a.test/")),
        format!("{each}{each}")
    );
}

/// SR-004: scripts see what `document.cookie` shows them, and set one cookie at a time.
#[test]
fn the_cookie_store_shows_and_sets_what_a_script_may() {
    let api = page(
        "https://a.test/api",
        200,
        &[
            ("set-cookie", "seen=1; Path=/"),
            ("set-cookie", "hid=2; Path=/; HttpOnly"),
        ],
        "",
    );
    let got = run(
        "https://a.test/",
        "const seen = [];
         cookieStore.onchange = e => seen.push(e.changed.map(c => c.name + '=' + c.value) + '-' + e.deleted.map(c => c.name));
         await fetch('/api'); await gone();
         log(JSON.stringify(await cookieStore.getAll()));
         log(await fails(() => cookieStore.set('a', 'b; Domain=evil.test')), await fails(() => cookieStore.set('a\\nb', 'c')),
           await fails(() => cookieStore.set({ name: 'a', value: 'b', path: '/; HttpOnly' })), await fails(() => cookieStore.set('__Http-a', 'b')));
         await cookieStore.set('theme', 'dark'); document.cookie = 'theme=light; path=/'; await gone();
         log((await cookieStore.get('theme')).value, document.cookie);
         await cookieStore.delete('seen'); await gone();
         log(await cookieStore.get('seen'), seen.join(' '));",
        vec![api],
    );
    assert_eq!(
        got,
        "[{\"name\":\"seen\",\"value\":\"1\"}]|TypeError TypeError TypeError TypeError|light seen=1; theme=light| seen=1- theme=dark- theme=light- -seen"
    );
}

#[test]
fn a_lock_is_free_when_its_holder_is_gone() {
    let worker = "navigator.locks.request('w', () => { postMessage('held'); return new Promise(() => {}); })";
    let js = page(
        "https://a.test/w.js",
        200,
        &[("content-type", "text/javascript")],
        worker,
    );
    let got = run(
        "https://a.test/",
        "const w = new Worker('/w.js'); await new Promise(r => w.onmessage = r);
         log(await navigator.locks.request('w', { ifAvailable: true }, l => l === null));
         const next = navigator.locks.request('w', l => l.name + ' ' + l.mode); w.terminate(); log(await next);
         const f = document.createElement('iframe'); document.body.append(f);
         const { locks } = f.contentWindow.navigator;
         locks.request('f', () => new Promise(() => {})); await gone();
         f.remove(); log(await navigator.locks.request('f', () => 'free'));
         log(await fails(() => locks.request('f', () => {})), await fails(() => locks.query()));
         const both = await Promise.all(['a', 'b'].map(n => navigator.locks.request('s', { mode: 'shared' }, async () => (await gone(), n))));
         log(both, JSON.stringify(await navigator.locks.query()));
         const first = navigator.locks.request('x', () => new Promise(() => {}));
         log(await navigator.locks.request('x', { steal: true }, () => 'taken'), await fails(() => first));
         log(await fails(() => navigator.locks.request('x', { signal: AbortSignal.abort() }, () => {})));",
        vec![js],
    );
    assert_eq!(
        got,
        "true|w exclusive|free|InvalidStateError InvalidStateError|a,b {\"held\":[],\"pending\":[]}|taken AbortError|AbortError"
    );
}

#[test]
fn items_are_properties_and_never_hide_the_methods() {
    let got = run(
        "https://a.test/",
        "const s = localStorage; s[0] = 'zero'; s.setItem(42, 'x'); s.name = 'n'; s.getItem = 'mine';
         log(s[0], s['42'], 0 in s, 7 in s, Object.keys(s).sort(), s.length);
         log(typeof s.getItem, s.getItem('getItem'), delete s[0], s[0]);
         try { s.big = 'x'.repeat(6 << 20) } catch (e) { log(e instanceof QuotaExceededError, e instanceof DOMException, e.name, e.code, e.quota) }
         const c = structuredClone(new QuotaExceededError('m', { quota: 1, requested: 2 })); log(c.message, c.quota, c.requested);
         await caches.open('c').then(c => c.put('/x', new Response('12345')));
         log(Object.keys((await navigator.storage.estimate()).usageDetails), await navigator.storage.persisted());
         await caches.delete('c'); log((await navigator.storage.estimate()).usage);",
        Vec::new(),
    );
    assert_eq!(
        got,
        "zero x true false 0,42,name 4|function mine true |true true QuotaExceededError 22 |m 1 2|caches false|0"
    );
}

#[test]
fn an_insecure_page_has_storage_and_channels_only() {
    let got = run(
        "http://a.test/",
        "log('BroadcastChannel' in window, 'localStorage' in window, ['cookieStore', 'CookieStore', 'LockManager', 'StorageManager'].some(n => n in window), 'locks' in navigator, 'storage' in navigator);",
        Vec::new(),
    );
    assert_eq!(got, "true true false false false");
}

#[test]
fn frames_without_an_address_have_the_base_of_their_page() {
    let got = run(
        "https://a.test/dir/page",
        "const f = document.createElement('iframe'); document.body.append(f);
         const d = f.contentDocument; d.body.innerHTML = '<a href=x>x</a>';
         log(d.baseURI, d.querySelector('a').href, d.domain, f.contentWindow === frames[0]);
         const g = document.createElement('iframe');
         g.srcdoc = `<a href=y>y</a><script>parent.postMessage([document.baseURI, document.querySelector('a').href, new Request('z').url, location.href].join(' '), '*')<\\/script>`;
         document.body.prepend(g); log(await new Promise(r => onmessage = e => r(e.data)));
         log(frames.length, frames[0] === g.contentWindow);
         d.body.append('old'); const was = f.contentWindow; document.body.append(f);
         log(f.contentWindow === was, f.contentDocument.body.textContent);
         log([Event, StorageEvent, Blob, URL, DOMException, EventTarget].map(c => c.length));",
        Vec::new(),
    );
    assert_eq!(
        got,
        "https://a.test/dir/page https://a.test/dir/x a.test true|https://a.test/dir/page https://a.test/dir/y https://a.test/dir/z about:srcdoc|2 true|false |1,1,0,1,0,0"
    );
}
