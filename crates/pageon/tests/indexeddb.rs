//! IndexedDB: the standard's behaviour, libraries built on it, and databases that the documents
//! of a site share for the session, across reloads, frames, workers and tabs (D163).

mod common;

use common::*;
use pageon::{Budget, Dump, LoadOptions, Replay, Sandbox, SandboxOptions, Session};

const DIR: &str = "fixtures/indexeddb";

fn js(url: &str, body: &str) -> pageon_env::Exchange {
    page(url, 200, &[("content-type", "text/javascript")], body)
}

fn libs_site() -> Vec<pageon_env::Exchange> {
    let page_html = include_str!("fixtures/indexeddb/libs.html");
    let mut v = Vec::new();
    for _ in 0..3 {
        v.push(html("https://app.test/?write", page_html));
        v.push(html("https://app.test/", page_html));
        v.push(js(
            "https://app.test/idb-keyval.umd.js",
            include_str!("fixtures/indexeddb/idb-keyval.umd.js"),
        ));
        v.push(js(
            "https://app.test/localforage.min.js",
            include_str!("fixtures/indexeddb/localforage.min.js"),
        ));
    }
    v
}

#[test]
fn the_indexeddb_checks_pass() {
    let _ = DIR;
    let env = Replay::new(site(vec![html(
        "https://checks.test/",
        include_str!("fixtures/indexeddb/checks.html"),
    )]));
    let doc = pageon::load("https://checks.test/", &env, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let out = text_of(&doc, "out");
    let results: Vec<(String, bool)> =
        serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}\n{:#?}", doc.errors()));
    let failed: Vec<&String> = results
        .iter()
        .filter(|(_, ok)| !ok)
        .map(|(n, _)| n)
        .collect();
    assert!(results.len() >= 20, "{} checks", results.len());
    assert!(failed.is_empty(), "failed: {failed:#?}");
}

#[test]
fn libraries_keep_data_across_reloads_and_tabs() {
    let env = Replay::new(site(libs_site()));
    let s = Session::new(&env);
    let tab = s
        .open("https://app.test/?write", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(text_of(tab.document(), "out"), "written asyncStorage");
    // A reload of the page, and the same origin in another tab.
    let mut tab = s
        .open("https://app.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(
        text_of(tab.document(), "out"),
        "read true true asyncStorage"
    );
    tab.act(
        "goto https://app.test/"
            .parse()
            .unwrap_or_else(|e| panic!("{e}")),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(
        text_of(tab.document(), "out"),
        "read true true asyncStorage"
    );
}

#[test]
fn a_signed_in_app_stays_signed_in() {
    for caged in [false, true] {
        let auth = include_str!("fixtures/indexeddb/auth.html");
        let env = Replay::new(site(vec![
            html("https://app.test/", auth),
            html("https://app.test/", auth),
            html("https://other.test/", auth),
        ]));
        let text = if caged {
            let mut sb = Sandbox::new(
                &env,
                SandboxOptions {
                    program: Some(env!("CARGO_BIN_EXE_pageon").into()),
                    ..SandboxOptions::default()
                },
            )
            .unwrap_or_else(|e| panic!("{e}"));
            {
                let mut tab = sb
                    .open("https://app.test/", LoadOptions::default())
                    .unwrap_or_else(|e| panic!("{e}"));
                let obs = tab.observe_full().unwrap_or_else(|e| panic!("{e}"));
                let b = find(&obs, "button", "Sign in");
                tab.act(
                    format!("click {b}")
                        .parse()
                        .unwrap_or_else(|e| panic!("{e}")),
                )
                .unwrap_or_else(|e| panic!("{e}"));
            }
            let mut view = |url: &str| {
                let mut t = sb
                    .open(url, LoadOptions::default())
                    .unwrap_or_else(|e| panic!("{e}"));
                t.view(Dump::Text, Budget::o200k(2000))
                    .unwrap_or_else(|e| panic!("{e}"))
            };
            let again = view("https://app.test/");
            let other = view("https://other.test/");
            format!("{again} | {other}")
        } else {
            let s = Session::new(&env);
            let mut tab = s
                .open("https://app.test/", LoadOptions::default())
                .unwrap_or_else(|e| panic!("{e}"));
            assert!(text_of(tab.document(), "who").contains("signed out"));
            let obs = tab.observe_full();
            let b = find(&obs, "button", "Sign in");
            tab.act(
                format!("click {b}")
                    .parse()
                    .unwrap_or_else(|e| panic!("{e}")),
            )
            .unwrap_or_else(|e| panic!("{e}"));
            let again = s
                .open("https://app.test/", LoadOptions::default())
                .unwrap_or_else(|e| panic!("{e}"));
            let other = s
                .open("https://other.test/", LoadOptions::default())
                .unwrap_or_else(|e| panic!("{e}"));
            format!(
                "{} | {}",
                text_of(again.document(), "who"),
                text_of(other.document(), "who")
            )
        };
        // Kept for the origin; another origin sees nothing of it.
        assert!(
            text.contains("signed in as agent@app.test"),
            "caged={caged}: {text}"
        );
        let (_, other) = text.split_once(" | ").unwrap_or_default();
        assert!(other.contains("signed out"), "caged={caged}: {text}");
    }
}

/// What a page can use of the databases: `base(name, version, upgrade)`, `ended(transaction)`,
/// `got(request)`, `log(…)`.
const TOOLS: &str = "<p id=out></p><script>
  const log = (...a) => out.textContent += (out.textContent ? '|' : '') + a.join(' ');
  const got = r => new Promise((yes, no) => { r.onsuccess = () => yes(r.result); r.onerror = () => no(r.error); });
  const ended = t => new Promise(r => { t.oncomplete = () => r('complete'); t.onabort = () => r('abort ' + t.error?.name); });
  const base = (n, v, up = db => db.createObjectStore('s')) => { const r = indexedDB.open(n, v);
    r.onupgradeneeded = () => up(r.result); r.onblocked = () => log('blocked'); return got(r); };
  const keys = async db => 'keys:' + await got(db.transaction('s').objectStore('s').getAllKeys());
  const forever = store => { const again = () => { store.get('k').onsuccess = again; }; again(); };
  const hold = async () => { const db = await base('d', 1); const t = db.transaction('s', 'readwrite');
    ended(t).then(how => log('held', how)); t.objectStore('s').put(1, 'half'); forever(t.objectStore('s')); };
</script>";

/// A page at `url` whose script and buttons are given.
fn app(url: &str, script: &str, buttons: &[(&str, &str)]) -> pageon_env::Exchange {
    let mut body = TOOLS.to_string();
    for (name, does) in buttons {
        body += &format!(
            "<button onclick=\"(async () => {{ {does} }})().catch(e => log(e.name))\">{name}</button>"
        );
    }
    body +=
        &format!("<script>(async () => {{ {script} }})().catch(e => log('failed', e))</script>");
    html(url, &body)
}

type Page<'s> = pageon::Tab<'s, Replay>;

fn open<'s>(s: &'s Session<Replay>, url: &str) -> Page<'s> {
    let mut tab = s
        .open(url, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    tab.observe();
    tab
}

fn click(tab: &mut Page<'_>, name: &str) {
    let r = find(&tab.observe_full(), "button", name);
    tab.act(pageon::Action::Click(r))
        .unwrap_or_else(|e| panic!("{e}"));
}

fn out(tab: &mut Page<'_>) -> String {
    tab.observe();
    let errors = tab.document().errors();
    assert!(errors.is_empty(), "{errors:#?}");
    text_of(tab.document(), "out")
}

/// SR-002: bytes, databases, transactions and requests of a site are bounded, and a page is told.
#[test]
fn quotas_hold() {
    let page = app(
        "https://big.test/",
        "const db = await base('d', 1);
         let t = db.transaction('s', 'readwrite');
         t.objectStore('s').put('small', 'a');
         const big = t.objectStore('s').put(new Uint8Array(60 << 20), 'k');
         big.onerror = () => log(big.error.name);
         log(await ended(t), await keys(db));
         t = db.transaction('s', 'readwrite');
         t.objectStore('s').put('small', 'a');
         log(await ended(t), await keys(db));
         let made = 1;
         try { for (; made < 1000; made++) (await base('n' + made, 1)).close(); } catch (e) { log(e.name, made); }
         let many = 0;
         try { for (; many < 1e5; many++) db.transaction('s'); } catch (e) { log(e.name, many < 1e4); }",
        &[],
    );
    let s = Session::new(Replay::new(site(vec![page])));
    assert_eq!(
        out(&mut open(&s, "https://big.test/")),
        "QuotaExceededError|abort QuotaExceededError keys:|complete keys:a|QuotaExceededError 256|QuotaExceededError true"
    );
}

#[test]
fn another_tab_upgrades_the_database() {
    let polite = "const db = await base('d', 1); db.onversionchange = e => { log(e.oldVersion, e.newVersion); db.close(); }";
    let rude =
        "const db = await base('d', 1); db.onversionchange = e => log('asked'); window.db = db;";
    let upgrade = [(
        "Upgrade",
        "const db = await base('d', 2, db => db.createObjectStore('t')); log(db.version, [...db.objectStoreNames])",
    )];
    for (first, told, then) in [(polite, "1 2", "2 s,t"), (rude, "asked", "blocked")] {
        let s = Session::new(Replay::new(site(vec![
            app("https://a.test/", first, &[("Close", "db.close()")]),
            app("https://a.test/b", "", &upgrade),
        ])));
        let (mut a, mut b) = (open(&s, "https://a.test/"), open(&s, "https://a.test/b"));
        click(&mut b, "Upgrade");
        assert_eq!((&*out(&mut a), &*out(&mut b)), (told, then));
        if then == "blocked" {
            click(&mut a, "Close");
            assert_eq!(out(&mut b), "blocked|2 s,t");
        }
    }
}

/// SR-003: what keeps a database for ever, in a tab that is not used, a document or a worker
/// that ended, stops nobody; SR-006: nothing of it is kept.
#[test]
fn nobody_keeps_a_database_for_ever() {
    let write = [(
        "Write",
        "const db = await base('d', 1); const t = db.transaction('s', 'readwrite');
         t.objectStore('s').put(1, 'mine'); log(await ended(t), await keys(db))",
    )];
    let worker = "const frame = document.createElement('iframe'); frame.src = '/hold'; document.body.append(frame);
        await new Promise(r => frame.onload = r); await new Promise(r => setTimeout(r, 50));
        frame.remove(); log('removed');
        const code = `const r = indexedDB.open('d', 1); r.onupgradeneeded = () => r.result.createObjectStore('s'); r.onsuccess = () => {
          const s = r.result.transaction('s', 'readwrite').objectStore('s'); s.put(1, 'worker');
          const again = () => { s.get('k').onsuccess = again; }; again(); postMessage(1); }`;
        const w = new Worker(URL.createObjectURL(new Blob([code])));
        await new Promise(r => w.onmessage = r); w.terminate(); log('stopped');";
    // Another tab, which is told that its transaction was undone.
    let s = Session::new(Replay::new(site(vec![
        app("https://a.test/", "await hold()", &[]),
        app("https://a.test/b", "", &write),
    ])));
    let (mut a, mut b) = (open(&s, "https://a.test/"), open(&s, "https://a.test/b"));
    click(&mut b, "Write");
    assert_eq!(out(&mut b), "complete keys:mine");
    assert!(out(&mut a).starts_with("held abort"), "{}", out(&mut a));
    // A frame that was removed and a worker that was stopped.
    let s = Session::new(Replay::new(site(vec![
        app("https://a.test/", worker, &write),
        app("https://a.test/hold", "await hold()", &[]),
    ])));
    let mut a = open(&s, "https://a.test/");
    click(&mut a, "Write");
    assert_eq!(out(&mut a), "removed|stopped|complete keys:mine");
    // A page that another took the place of.
    let s = Session::new(Replay::new(site(vec![
        app("https://a.test/", "await hold()", &[]),
        app("https://a.test/b", "", &write),
    ])));
    let mut a = open(&s, "https://a.test/");
    a.act(
        "goto https://a.test/b"
            .parse()
            .unwrap_or_else(|e| panic!("{e}")),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    click(&mut a, "Write");
    assert_eq!(out(&mut a), "complete keys:mine");
}

/// SR-001: a site's databases are its own under each top-level site; an opaque origin has none.
#[test]
fn databases_are_reached_only_by_their_site() {
    let widget = app(
        "https://w.test/",
        "log((await indexedDB.databases()).length); await base('d', 1); parent.postMessage(out.textContent, '*')",
        &[],
    );
    let host = |url: &str, frame: &str| {
        let body = format!(
            "<p id=out></p><script>onmessage = e => out.textContent += e.data</script>{frame}"
        );
        html(url, &body)
    };
    let caged = "<iframe sandbox=allow-scripts srcdoc=\"<script>try { indexedDB.open('d') } catch (e) { parent.postMessage(e.name, '*') }</script>\"></iframe>";
    let mut pages = vec![host("https://c.test/", caged)];
    for url in ["https://a.test/", "https://b.test/"] {
        pages.push(host(url, "<iframe src=https://w.test/></iframe>"));
        pages.push(widget.clone());
    }
    let s = Session::new(Replay::new(site(pages)));
    assert_eq!(out(&mut open(&s, "https://a.test/")), "0");
    assert_eq!(out(&mut open(&s, "https://b.test/")), "0");
    assert_eq!(out(&mut open(&s, "https://c.test/")), "SecurityError");
}

#[test]
fn pictures_and_rectangles_are_cloned() {
    let page = app(
        "https://a.test/",
        "const db = await base('d', 1); const s = db.transaction('s', 'readwrite').objectStore('s');
         const data = new ImageData(2, 1); data.data[3] = 7;
         s.put({ data, box: new DOMRect(1, 2, 3, 4) }, 1);
         const back = await got(s.get(1));
         log(back.data instanceof ImageData, back.data.width, [...back.data.data], back.box instanceof DOMRect, back.box.right);
         log([...structuredClone(data).data])",
        &[],
    );
    let s = Session::new(Replay::new(site(vec![page])));
    assert_eq!(
        out(&mut open(&s, "https://a.test/")),
        "true 2 0,0,0,7,0,0,0,0 true 4|0,0,0,7,0,0,0,0"
    );
}

/// Every kind of value, an index, and a transaction that is not over.
const FILL: &str = "const db = await base('d', 3, db => { db.createObjectStore('s').createIndex('n', 'n');
      db.createObjectStore('made', { autoIncrement: true, keyPath: 'id' }).createIndex('tags', ['a', 'b'], { unique: true }); });
    const loop = { n: 5 }; loop.self = loop;
    const t = db.transaction(['s', 'made'], 'readwrite'), s = t.objectStore('s');
    s.put({ n: 'x', deep: [1, null, String.fromCodePoint(233, 128512), { ok: true }] }, 'plain');
    s.put({ n: new Date(5), u: undefined, m: new Map([[1, new Set(['a'])]]), b: new Uint16Array([1, 65535]), i: 7n, z: -0, r: /a/gi, holes: [1, , 3] }, [new Date(1), 2]);
    s.put(loop, new Uint8Array([1, 2]));
    s.put(new Blob(['x']), -Infinity);
    t.objectStore('made').put({ a: 1, b: 2 }); t.objectStore('made').put({ a: 1, b: 3 });
    log(await ended(t));
    window.half = db.transaction('s', 'readwrite'); half.objectStore('s').put(1, 'half'); half.objectStore('s').get(1).onsuccess = () => forever(half.objectStore('s'));";

/// What of it a page finds.
const LOOK: &str = "const db = await got(indexedDB.open('d')); const t = db.transaction(['s', 'made'], 'readwrite'), s = t.objectStore('s');
    const x = await got(s.get('plain')), y = await got(s.get([new Date(1), 2])), z = await got(s.get(new Uint8Array([1, 2])));
    log(db.version, JSON.stringify({ ...x, deep: x.deep.with(2, x.deep[2].codePointAt(1)) }), y.n.getTime(), 'u' in y, [...y.m.get(1)], y.b.constructor.name, y.b[1], y.i, Object.is(y.z, -0), y.r, 1 in y.holes, z.self === z);
    log(await got(s.count()), await got(s.index('n').getAllKeys(IDBKeyRange.lowerBound(new Date(0)))) + '');
    const m = t.objectStore('made'); log(await got(m.add({ a: 9, b: 9 })), await got(m.index('tags').getKey([1, 3])));";
const SEEN: &str = r#"3 {"n":"x","deep":[1,null,128512,{"ok":true}]} 5 true a Uint16Array 65535 7 true /a/gi true true|3 "#;

/// The state of a session that ran `script`, caged or not.
fn state_after(script: &str, caged: bool) -> pageon::StorageState {
    let env = Replay::new(site(vec![app("https://a.test/", script, &[])]));
    if caged {
        let mut sb = sandbox(&env);
        let mut tab = sb
            .open("https://a.test/", LoadOptions::default())
            .unwrap_or_else(|e| panic!("{e}"));
        tab.observe_full().unwrap_or_else(|e| panic!("{e}"));
        drop(tab);
        sb.storage_state().unwrap_or_else(|e| panic!("{e}"))
    } else {
        let s = Session::new(&env);
        let tab = s
            .open("https://a.test/", LoadOptions::default())
            .unwrap_or_else(|e| panic!("{e}"));
        assert!(tab.document().errors().is_empty());
        let state = s.storage_state();
        drop(tab);
        state
    }
}

fn sandbox(env: &Replay) -> Sandbox<&Replay> {
    let options = SandboxOptions {
        program: Some(env!("CARGO_BIN_EXE_pageon").into()),
        ..SandboxOptions::default()
    };
    Sandbox::new(env, options).unwrap_or_else(|e| panic!("{e}"))
}

/// What a page finds in a session that starts with `state`.
fn look(state: &pageon::StorageState, script: &str) -> (String, Vec<String>) {
    let s = Session::new(Replay::new(site(vec![app("https://a.test/", script, &[])])));
    let told = s.set_storage_state(state);
    (out(&mut open(&s, "https://a.test/")), told)
}

/// SR-006: a saved state has what transactions kept, and says what it leaves out.
#[test]
fn a_saved_state_holds_the_databases() {
    for caged in [false, true] {
        let state = state_after(FILL, caged);
        assert_eq!(
            state.left_out,
            [
                "1 record(s) of \"s\" in database \"d\" of https://a.test: they hold a file, a picture or a key, which the format has no place for"
            ],
            "caged={caged}"
        );
        let json = serde_json::to_string(&state).unwrap_or_default();
        assert!(!json.contains("half"), "{json}");
        let state = pageon::StorageState::from_json(&json).unwrap_or_else(|e| panic!("{e}"));
        let (seen, told) = look(&state, LOOK);
        assert_eq!(told, Vec::<String>::new());
        assert!(seen.starts_with(SEEN), "{seen}");
        assert!(seen.ends_with("|3 2"), "{seen}");
        // It is the same state again.
        let again = Session::new(Replay::new(site(vec![])));
        again.set_storage_state(&state);
        assert_eq!(
            serde_json::to_string(&again.storage_state().origins).unwrap_or_default(),
            serde_json::to_string(&state.origins).unwrap_or_default()
        );
    }
}

/// The layout of Playwright 1.51 to 1.66, and values it encodes in either way.
#[test]
fn playwrights_databases_are_read() {
    let text = r#"{"cookies":[],"origins":[{"origin":"https://a.test","localStorage":[],"indexedDB":[
      {"name":"firebaseLocalStorageDb","version":1,"stores":[{"name":"s","autoIncrement":false,"keyPath":"id","indexes":[],"records":[
        {"value":{"id":"user","token":"t"}},
        {"valueEncoded":{"o":[{"k":"id","v":"old"},{"k":"at","v":{"d":"1970-01-01T00:00:00.005Z"}},{"k":"l","v":{"a":[1,{"ref":1}],"id":2}}],"id":1}},
        {"valueEncoded":["o","id","new","at",{"d":"1970-01-01T00:00:00.007Z"},"l",["a",1,{"ref":1}]]}]}]}]}]}"#;
    let state = pageon::StorageState::from_json(text).unwrap_or_else(|e| panic!("{e}"));
    let (seen, told) = look(
        &state,
        "const db = await got(indexedDB.open('firebaseLocalStorageDb')); const s = db.transaction('s').objectStore('s');
         for (const id of ['old', 'new']) { const v = await got(s.get(id)); log(v.at.getTime(), v.l[1] === v); }
         log((await got(s.get('user'))).token);",
    );
    assert_eq!((&*seen, told.len()), ("5 true|7 true|t", 0));
}

/// SR-004: a state file is data. What does not fit is told, and the rest is read.
#[test]
fn a_bad_state_is_told_and_stops_nothing() {
    let record =
        |value: &str| format!(r#"{{"key":1,"valueEncoded":{value}}},{{"key":"good","value":1}}"#);
    let database = |name: &str, version: u32, records: &str| {
        format!(
            r#"{{"name":"{name}","version":{version},"stores":[{{"name":"s","indexes":[],"autoIncrement":false,"records":[{records}]}}]}}"#
        )
    };
    let big = format!(r#"{{"key":1,"value":"{}"}}"#, "x".repeat(60 << 20));
    let all = [
        database("tag", 1, &record(r#"["constructor",1]"#)),
        database("ref", 1, &record(r#"{"h":1}"#)),
        database("bad", 1, &record(r#"{"ta":{"b":"%%","k":"ui8"}}"#)),
        database("kind", 1, &record(r#"{"ta":{"b":"AAAA","k":"toString"}}"#)),
        database("none", 0, ""),
        database("big", 1, &big),
        database("fine", 1, r#"{"key":"good","value":1}"#),
    ];
    let text = format!(
        r#"{{"origins":[{{"origin":"https://a.test","indexedDB":[{}]}}]}}"#,
        all.join(",")
    );
    let state = pageon::StorageState::from_json(&text).unwrap_or_else(|e| panic!("{e}"));
    let (seen, told) = look(
        &state,
        "log((await indexedDB.databases()).map(d => d.name)); for (const n of ['tag', 'fine']) log(await keys(await base(n, 1)));",
    );
    assert_eq!(seen, "bad,fine,kind,ref,tag|keys:good|keys:good");
    assert_eq!(told.len(), 6, "{told:#?}");
    assert!(
        told[5].contains("larger than a site may store"),
        "{told:#?}"
    );
    // Something else than a database is refused before a browser starts.
    let odd = r#"{"origins":[{"origin":"https://a.test","indexedDB":[{"name":1}]}]}"#;
    assert!(pageon::StorageState::from_json(odd).is_err());
}

/// How sign-in libraries keep a key that no script can read.
#[test]
fn keys_are_kept_without_showing_them() {
    let page = app(
        "https://a.test/",
        "const db = await base('d', 1); const text = new TextEncoder().encode('hello');
         for (const [algorithm, usages, use] of [
           [{ name: 'ECDSA', namedCurve: 'P-256' }, ['sign', 'verify'], { name: 'ECDSA', hash: 'SHA-256' }],
           [{ name: 'RSASSA-PKCS1-v1_5', modulusLength: 2048, publicExponent: new Uint8Array([1, 0, 1]), hash: 'SHA-256' }, ['sign', 'verify'], 'RSASSA-PKCS1-v1_5'],
           [{ name: 'Ed25519' }, ['sign', 'verify'], 'Ed25519'],
           [{ name: 'HMAC', hash: 'SHA-256' }, ['sign', 'verify'], 'HMAC']]) {
           const made = await crypto.subtle.generateKey(algorithm, false, usages);
           const s = db.transaction('s', 'readwrite').objectStore('s'); s.put(made, 1);
           const kept = await got(s.get(1));
           const signed = await crypto.subtle.sign(use, kept.privateKey ?? kept, text);
           const fine = await crypto.subtle.verify(use, made.publicKey ?? made, signed, text);
           const shown = await crypto.subtle.exportKey('jwk', kept.privateKey ?? kept).catch(e => e.name);
           log(algorithm.name, fine, (kept.privateKey ?? kept).usages, shown);
         }",
        &[],
    );
    let s = Session::new(Replay::new(site(vec![page])));
    assert_eq!(
        out(&mut open(&s, "https://a.test/")),
        "ECDSA true sign InvalidAccessError|RSASSA-PKCS1-v1_5 true sign InvalidAccessError|Ed25519 true sign InvalidAccessError|HMAC true sign,verify InvalidAccessError"
    );
}

#[test]
fn pages_without_indexeddb_do_not_load_it() {
    let page_html = "<p id=out></p><script>\
        const lazy = () => typeof Object.getOwnPropertyDescriptor(globalThis, 'indexedDB').get;\
        const before = lazy(); typeof indexedDB; out.textContent = [before, lazy()].join();</script>";
    let env = Replay::new(site(vec![html("https://lazy.test/", page_html)]));
    let doc = pageon::load("https://lazy.test/", &env, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(text_of(&doc, "out"), "function,undefined");
}

#[test]
#[ignore = "timing: run in release (cargo test --release -- --ignored)"]
fn the_first_use_is_cheap() {
    let with = "<p id=out></p><script>indexedDB.open('x'); out.textContent = 'ok'</script>";
    let without = "<p id=out></p><script>out.textContent = 'ok'</script>";
    let time = |body: &str| {
        (0..5)
            .map(|_| {
                let env = Replay::new(site(vec![html("https://t.test/", body)]));
                #[allow(clippy::disallowed_methods)]
                let t = std::time::Instant::now();
                let doc = pageon::load("https://t.test/", &env, LoadOptions::default())
                    .unwrap_or_else(|e| panic!("{e}"));
                assert_eq!(text_of(&doc, "out"), "ok");
                t.elapsed()
            })
            .min()
            .unwrap_or_default()
    };
    let (a, b) = (time(without), time(with));
    let extra = b.saturating_sub(a);
    eprintln!("without {a:?}; with {b:?}; first use {extra:?}");
    assert!(extra.as_millis() < 20, "{extra:?}");
}
