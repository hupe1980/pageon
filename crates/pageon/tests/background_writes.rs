//! A page's own background writes: before the agent first acts, in a session without
//! the user's identity, a page may send writes to its own site, as an untouched browser tab
//! does. Writes after the agent acts, to other sites, or carrying the user's identity stay held.

mod common;

use common::*;
use pageon::{Config, LoadOptions, Sandbox, SandboxOptions, Session};

const PAGE: &str = r#"<button onclick="send('/buy', 'buy')">Buy</button>
<p id=feed>…</p><p id=other>…</p><p id=buy>…</p>
<script>
function send(url, id) {
  fetch(url, {method: 'POST', mode: 'no-cors', body: '{}'})
    .then(r => r.text()).then(t => document.getElementById(id).textContent = 'sent ' + t,
                                () => document.getElementById(id).textContent = 'held');
}
send('/feed', 'feed');
send('https://other.test/collect', 'other');
</script>"#;

fn news() -> pageon_env::Log {
    site(vec![
        html("https://news.test/", PAGE),
        ex("POST", "https://news.test/feed", 200, &[], "items"),
        ex("POST", "https://news.test/buy", 200, &[], "bought"),
        ex("POST", "https://other.test/collect", 200, &[], ""),
    ])
}

fn posts(base: &Capture) -> Vec<String> {
    base.urls()
        .into_iter()
        .filter(|u| u.starts_with("POST"))
        .collect()
}

#[test]
fn a_page_sends_its_own_writes_until_the_agent_acts() {
    let base = Capture::new(news());
    Config::new()
        .run_on(&base, |env| {
            let s = Session::new(env);
            let mut tab = s
                .open("https://news.test/", LoadOptions::default())
                .unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(text_of(tab.document(), "feed"), "sent items");
            assert_eq!(text_of(tab.document(), "other"), "held", "another site");
            // Scrolling is not acting.
            tab.act("scroll down".parse().unwrap()).unwrap();
            let buy = find(&tab.observe(), "button", "Buy");
            tab.act(format!("click {buy}").parse().unwrap()).unwrap();
            assert_eq!(text_of(tab.document(), "buy"), "held", "after a click");
        })
        .unwrap();
    assert_eq!(posts(&base), vec!["POST https://news.test/feed"]);
}

#[test]
fn the_users_identity_keeps_every_write_held() {
    let state: pageon::StorageState = serde_json::from_str(
        r#"{"cookies":[{"name":"sid","value":"1","domain":"news.test","path":"/","expires":-1,
            "httpOnly":true,"secure":true,"sameSite":"Lax"}],"origins":[]}"#,
    )
    .unwrap();
    for (name, config, imported) in [
        (
            "a vault",
            Config::new().secret(
                "pw",
                pageon::Secret::value("x").origins(["https://news.test"]),
            ),
            false,
        ),
        ("imported state", Config::new(), true),
    ] {
        let base = Capture::new(news());
        config
            .run_on(&base, |env| {
                let s = Session::new(env);
                if imported {
                    s.set_storage_state(&state);
                }
                let tab = s
                    .open("https://news.test/", LoadOptions::default())
                    .unwrap_or_else(|e| panic!("{e}"));
                assert_eq!(text_of(tab.document(), "feed"), "held", "{name}");
            })
            .unwrap();
        assert!(posts(&base).is_empty(), "{name}: {:?}", posts(&base));
    }
}

#[test]
fn the_broker_keeps_the_record_across_the_cage() {
    let base = Capture::new(news());
    Config::new()
        .run_on(&base, |env| {
            let mut sb = Sandbox::new(
                env,
                SandboxOptions {
                    program: Some(env!("CARGO_BIN_EXE_pageon").into()),
                    ..SandboxOptions::default()
                },
            )
            .unwrap_or_else(|e| panic!("{e}"));
            let (t, _) = sb
                .open_tab("https://news.test/", LoadOptions::default())
                .unwrap_or_else(|e| panic!("{e}"));
            let view = sb.observe_tab(t, true).unwrap();
            assert!(view.contains("sent items"), "{view}");
            let buy = find(&view, "button", "Buy");
            sb.act_tab(t, format!("click {buy}").parse().unwrap())
                .unwrap();
            let view = sb.observe_tab(t, true).unwrap();
            assert!(!view.contains("bought"), "{view}");
        })
        .unwrap();
    assert_eq!(posts(&base), vec!["POST https://news.test/feed"]);
}

/// A form a page submits by itself to another site names that site as its top level: it is
/// still that page's write, and held.
#[test]
fn a_form_to_another_site_is_not_the_pages_own() {
    let form = |to: &str| {
        format!(
            "<form id=f method=post action='{to}'><input name=a value=1></form><script>f.submit()</script>"
        )
    };
    let base = Capture::new(site(vec![
        html("https://news.test/", &form("https://other.test/collect")),
        html("https://shop.test/", &form("https://shop.test/ping")),
        ex("POST", "https://other.test/collect", 200, &[], "got it"),
        ex("POST", "https://shop.test/ping", 200, &[], "pong"),
    ]));
    Config::new()
        .run_on(&base, |env| {
            let s = Session::new(env);
            let _ = s.open("https://news.test/", LoadOptions::default());
            let _ = s.open("https://shop.test/", LoadOptions::default());
        })
        .unwrap();
    assert_eq!(posts(&base), vec!["POST https://shop.test/ping"]);
}

/// A frame may be anyone's: its write to the page's site is not the page's own.
#[test]
fn a_foreign_frames_write_is_not_the_pages_own() {
    let write = |body: &str| {
        format!(
            "<script>fetch('https://news.test/ping', {{method: 'POST', mode: 'no-cors', body: '{body}'}})</script>"
        )
    };
    let page = format!(
        "{}<iframe src='https://ads.test/ad'></iframe>",
        write("own")
    );
    let base = Capture::new(site(vec![
        html("https://news.test/", &page),
        html("https://ads.test/ad", &write("ad")),
        ex("POST", "https://news.test/ping", 200, &[], "pong"),
    ]));
    Config::new()
        .run_on(&base, |env| {
            let _ = Session::new(env).open("https://news.test/", LoadOptions::default());
        })
        .unwrap();
    assert_eq!(posts(&base), vec!["POST https://news.test/ping"]);
}
