//! Requests a script waits for: synchronous `XMLHttpRequest` and `importScripts` (spec 190).

mod common;

use common::*;
use pageon::{Config, LoadOptions, Replay, Session};

const OUT: &str = "<!doctype html><pre id=out></pre><script>
  var say = s => out.append(s + ' '), tries = f => { try { return f(); } catch (e) { return e.name; } };
  var ask = (url, method = 'GET', body) => {
    const x = new XMLHttpRequest(); x.open(method, url, false); x.send(body); return x; };</script>";

fn js(url: &str, body: &str) -> pageon_env::Exchange {
    page(url, 200, &[("content-type", "text/javascript")], body)
}

/// What the script of the page says.
fn said(script: &str, rest: Vec<pageon_env::Exchange>) -> String {
    let mut all = vec![html(
        "https://w.test/",
        &format!("{OUT}<script>{script}</script>"),
    )];
    all.extend(rest);
    let env = Replay::new(site(all));
    let doc = pageon::load("https://w.test/", &env, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    text_of(&doc, "out").trim().to_owned()
}

#[test]
fn a_page_gets_the_answer_within_send() {
    let got = said(
        "const x = new XMLHttpRequest(), seen = [];
         for (const e of ['readystatechange', 'loadstart', 'progress', 'load', 'loadend', 'error'])
           x.addEventListener(e, () => seen.push(e + x.readyState));
         x.open('GET', '/c.json', false); setTimeout(() => say('later'));
         x.send(); say(x.status); say(x.responseText); say(x.getResponseHeader('x-a')); say(seen);
         say(ask('/none').status);
         const again = new XMLHttpRequest(); again.open('GET', '/c.json'); again.onload = () => say(again.response.length); again.send();",
        vec![
            json("https://w.test/c.json", &[("x-a", "b")], "{\"a\":1}"),
            json("https://w.test/c.json", &[], "{\"a\":1}"),
            page("https://w.test/none", 404, &[], ""),
        ],
    );
    assert_eq!(
        got,
        "200 {\"a\":1} b readystatechange1,readystatechange4,load4,loadend4 404 later 7"
    );
}

#[test]
fn what_fails_throws() {
    let got = said(
        "const x = new XMLHttpRequest(); x.open('GET', '/gone', false); x.onerror = () => say('event');
         say(tries(() => x.send())); say(x.readyState); say(x.status);
         say(tries(() => ask('https://other.test/closed')));
         const y = new XMLHttpRequest(); y.timeout = 5; say(tries(() => y.open('GET', '/a', false)));
         const z = new XMLHttpRequest(); z.open('GET', '/a', false);
         say(tries(() => { z.responseType = 'json'; })); say(tries(() => { z.timeout = 5; }));",
        // No CORS headers: the answer of another origin is not for this page.
        vec![html("https://other.test/closed", "secret")],
    );
    assert_eq!(
        got,
        "NetworkError 4 0 NetworkError InvalidAccessError InvalidAccessError InvalidAccessError"
    );
}

#[test]
fn a_click_names_the_request() {
    let page = format!(
        "{OUT}<button onclick=\"say(ask('/data').responseText)\">Go</button>
         <iframe srcdoc=\"<button onclick=&quot;parent.say(parent.ask('/data').status)&quot;>In</button>\"></iframe>"
    );
    let session = Session::new(Replay::new(site(vec![
        html("https://w.test/", &page),
        html("https://w.test/data", "fresh"),
        html("https://w.test/data", "fresh"),
    ])));
    let mut tab = session
        .open("https://w.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let view = tab.observe();
    let go = find(&view, "button", "Go");
    let out = tab.act(format!("click {go}").parse().unwrap()).unwrap();
    assert!(out.to_string().contains("1 request"), "{out}");
    let inside = find(&view, "button", "In");
    tab.act(format!("click {inside}").parse().unwrap()).unwrap();
    assert_eq!(text_of(tab.document(), "out").trim(), "fresh 200");
}

#[test]
fn a_worker_imports_and_asks_at_any_time() {
    let got = said(
        "const w = new Worker('/w.js'); w.onmessage = e => say(e.data); w.onerror = () => say('error');
         w.postMessage('go');",
        vec![
            js(
                "https://w.test/w.js",
                "setTimeout(() => { importScripts('/a.js?' + 1); postMessage(a); }, 20);
                 onmessage = () => {
                   const x = new XMLHttpRequest(); x.open('GET', '/c.json', false); x.responseType = 'json'; x.send();
                   postMessage(x.response.a);
                   try { importScripts('/gone.js'); } catch (e) { postMessage(e.name); }
                 };",
            ),
            js("https://w.test/a.js?1", "var a = 'imported';"),
            json("https://w.test/c.json", &[], "{\"a\":1}"),
        ],
    );
    assert_eq!(got, "1 NetworkError imported");
}

/// [SR-001]: the policy of the page and the decision on writes hold for it.
#[test]
fn refused_and_held_requests_do_not_leave() {
    let policy = "<meta http-equiv=Content-Security-Policy content=\"connect-src 'none'\">";
    let env = Replay::new(site(vec![
        html(
            "https://w.test/",
            &format!("{policy}{OUT}<script>say(tries(() => ask('/data').status))</script>"),
        ),
        html("https://w.test/data", "x"),
    ]));
    let doc = pageon::load("https://w.test/", &env, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(text_of(&doc, "out").trim(), "NetworkError");

    let page = format!(
        "{OUT}<button onclick=\"say(tries(() => ask('/buy', 'POST', '{{}}').status))\">Buy</button>"
    );
    let base = Capture::new(site(vec![
        html("https://w.test/", &page),
        ex("POST", "https://w.test/buy", 200, &[], "bought"),
    ]));
    Config::new()
        .run_on(&base, |env| {
            let s = Session::new(env);
            let mut tab = s
                .open("https://w.test/", LoadOptions::default())
                .unwrap_or_else(|e| panic!("{e}"));
            let buy = find(&tab.observe(), "button", "Buy");
            tab.act(format!("click {buy}").parse().unwrap()).unwrap();
            assert_eq!(text_of(tab.document(), "out").trim(), "NetworkError");
        })
        .unwrap();
    assert!(
        !base.urls().iter().any(|u| u.starts_with("POST")),
        "{:?}",
        base.urls()
    );
}

/// [SR-002]: a script that asks until it likes the answer leaves the session its requests.
#[test]
fn a_page_does_not_ask_without_end() {
    let mut all = vec![html(
        "https://w.test/",
        &format!(
            "{OUT}<script>setTimeout(() => say(ask('/ok').status)); let n = 0;
             while (n < 2000 && tries(() => ask('/gone')) === 'NetworkError') n++; say(n);</script>"
        ),
    )];
    all.push(html("https://w.test/ok", ""));
    let env = Replay::new(site(all));
    let doc = pageon::load("https://w.test/", &env, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(text_of(&doc, "out").trim(), "2000 200");
    assert_eq!(doc.summary().requests, 502);
    let told = |e: &pageon::PageError| e.message.contains("waited for 500 requests");
    assert_eq!(doc.errors().iter().filter(|e| told(e)).count(), 1);
}
