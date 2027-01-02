//! A page's own background writes: until the agent acts on it, in a session without
//! the user's identity, a page may send writes, as an untouched browser tab does. Writes after
//! the agent acts, as the user, or from a public page into the private network stay held, and
//! requests that only ask are none.

mod common;

use common::*;
use pageon::{Config, LoadOptions, Sandbox, SandboxOptions, Session};

const PAGE: &str = r#"<button onclick="send('/buy', 'buy'); send('https://other.test/order', 'order')">Buy</button>
<p id=feed>…</p><p id=other>…</p><p id=buy>…</p><p id=order>…</p>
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
        ex("POST", "https://other.test/order", 200, &[], ""),
    ])
}

/// What the page sends by itself.
const ON_LOAD: [&str; 2] = [
    "POST https://news.test/feed",
    "POST https://other.test/collect",
];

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
            assert_eq!(text_of(tab.document(), "other"), "sent", "another site");
            // Scrolling is not acting.
            tab.act("scroll down".parse().unwrap()).unwrap();
            let buy = find(&tab.observe(), "button", "Buy");
            tab.act(format!("click {buy}").parse().unwrap()).unwrap();
            assert_eq!(text_of(tab.document(), "buy"), "held", "after a click");
            assert_eq!(text_of(tab.document(), "order"), "held", "another site");
        })
        .unwrap();
    assert_eq!(posts(&base), ON_LOAD);
}

/// A public page must not change a router, an intranet or a development server.
#[test]
fn with_the_private_network_only_the_own_site_is_written_to() {
    let base = Capture::new(news());
    Config::new()
        .run_on(&base, |env| {
            let options = LoadOptions {
                allow_private_network: true,
                ..LoadOptions::default()
            };
            let _ = Session::new(env).open("https://news.test/", options);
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
    assert_eq!(posts(&base), ON_LOAD);
}

/// A page that passes on by a form it submits itself (a sign-on check, a region gate).
#[test]
fn a_page_may_pass_on_by_a_form_to_another_site() {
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
            let tab = s
                .open("https://news.test/", LoadOptions::default())
                .unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(tab.document().final_url(), "https://other.test/collect");
            let _ = s.open("https://shop.test/", LoadOptions::default());
        })
        .unwrap();
    assert_eq!(
        posts(&base),
        vec![
            "POST https://other.test/collect",
            "POST https://shop.test/ping"
        ]
    );
}

/// A frame may be anyone's: with the private network allowed, its write to the page's site is
/// not the page's own.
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
            let options = LoadOptions {
                allow_private_network: true,
                ..LoadOptions::default()
            };
            let _ = Session::new(env).open("https://news.test/", options);
        })
        .unwrap();
    assert_eq!(posts(&base), vec!["POST https://news.test/ping"]);
}

/// `QUERY` (RFC 10008) is a read with a body: it leaves after the agent acted, unless a header
/// asks the server to take it for something else.
#[test]
fn a_query_is_a_read_unless_it_asks_for_another_method() {
    let page = r#"<button onclick="ask()">Search</button><p id=a>…</p><p id=b>…</p><script>
function ask() {
  const q = (id, headers) => fetch('/search', {method: 'QUERY', headers, body: 'shoes'})
    .then(r => r.text()).then(t => document.getElementById(id).textContent = t,
                                () => document.getElementById(id).textContent = 'held');
  q('a', {}); q('b', {'X-HTTP-Method-Override': 'DELETE'});
}
</script>"#;
    let base = Capture::new(site(vec![
        html("https://news.test/", page),
        ex("QUERY", "https://news.test/search", 200, &[], "3 shoes"),
    ]));
    Config::new()
        .run_on(&base, |env| {
            let s = Session::new(env);
            let mut tab = s
                .open("https://news.test/", LoadOptions::default())
                .unwrap_or_else(|e| panic!("{e}"));
            let search = find(&tab.observe(), "button", "Search");
            tab.act(format!("click {search}").parse().unwrap()).unwrap();
            assert_eq!(text_of(tab.document(), "a"), "3 shoes");
            assert_eq!(text_of(tab.document(), "b"), "held");
        })
        .unwrap();
}

/// A page that writes to its own site on load, when a button is pressed, and from a frame.
fn writes_to(site: &str, more: &str) -> pageon_env::Exchange {
    html(
        &format!("https://{site}/"),
        &format!(
            "<button onclick=\"send('/buy')\">Buy</button>{more}<script>
            function send(url) {{ fetch(url, {{method: 'POST', body: '{{}}'}}).catch(() => 0) }}
            send('/feed')</script>"
        ),
    )
}

fn two_shops() -> pageon_env::Log {
    let posts = ["a.test", "b.test"].into_iter().flat_map(|site| {
        ["feed", "buy", "ad"]
            .map(|path| ex("POST", &format!("https://{site}/{path}"), 200, &[], ""))
    });
    let mut all = vec![
        writes_to("a.test", "<a href='https://b.test/'>Shop B</a>"),
        writes_to("b.test", "<iframe src='https://a.test/ad'></iframe>"),
        html(
            "https://a.test/ad",
            "<script>fetch('/ad', {method: 'POST', body: '{}'})</script>",
        ),
    ];
    // Each page is opened twice.
    all.extend_from_within(..);
    all.extend(posts);
    site(all)
}

/// The writes of a page the agent has not acted on are its own, whatever the agent did
/// elsewhere; a frame of a site it acted on stays held.
const UNTOUCHED: [&str; 2] = ["POST https://a.test/feed", "POST https://b.test/feed"];

#[test]
fn a_page_of_another_site_is_untouched() {
    let base = Capture::new(two_shops());
    Config::new()
        .run_on(&base, |env| {
            let s = Session::new(env);
            let mut tab = s
                .open("https://a.test/", LoadOptions::default())
                .unwrap_or_else(|e| panic!("{e}"));
            for (role, name) in [("button", "Buy"), ("link", "Shop B"), ("button", "Buy")] {
                let target = find(&tab.observe(), role, name);
                tab.act(format!("click {target}").parse().unwrap()).unwrap();
            }
            assert_eq!(tab.document().final_url(), "https://b.test/");
            // Both sites are the agent's by now, in every tab.
            for url in ["https://a.test/", "https://b.test/"] {
                s.open(url, LoadOptions::default())
                    .unwrap_or_else(|e| panic!("{e}"));
            }
        })
        .unwrap();
    assert_eq!(posts(&base), UNTOUCHED);
}

#[test]
fn the_broker_keeps_the_record_for_each_site() {
    let base = Capture::new(two_shops());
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
            for url in ["https://a.test/", "https://b.test/", "https://a.test/"] {
                let (t, _) = sb
                    .open_tab(url, LoadOptions::default())
                    .unwrap_or_else(|e| panic!("{e}"));
                let buy = find(&sb.observe_tab(t, true).unwrap(), "button", "Buy");
                sb.act_tab(t, format!("click {buy}").parse().unwrap())
                    .unwrap();
            }
        })
        .unwrap();
    assert_eq!(posts(&base), UNTOUCHED);
}

/// A person who clicks during a takeover may have signed in: from then on the session is theirs,
/// on every site.
#[test]
fn what_a_person_does_ends_the_anonymous_session() {
    let base = Capture::new(two_shops());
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
                .open_tab("https://a.test/", LoadOptions::default())
                .unwrap_or_else(|e| panic!("{e}"));
            let buy = find(&sb.observe_tab(t, true).unwrap(), "button", "Buy");
            sb.act_tab_as_person(t, format!("click {buy}").parse().unwrap())
                .unwrap();
            sb.open_tab("https://b.test/", LoadOptions::default())
                .unwrap_or_else(|e| panic!("{e}"));
        })
        .unwrap();
    let sent = posts(&base);
    assert!(
        sent.contains(&"POST https://a.test/feed".to_string()),
        "{sent:?}"
    );
    assert!(!sent.iter().any(|u| u.contains("b.test")), "{sent:?}");
}

/// What a person sends with a click in a takeover, to the site whose page they see, needs no
/// grant: a sign-in works. To another site it does, and a grant for reads stays one.
#[test]
fn a_persons_click_sends_to_the_site_they_see() {
    let page = "<form method=post action=/in><button>Sign in</button></form>\
        <form method=post action=https://b.test/in><button>Elsewhere</button></form>";
    let run = |config: Config, name: &str, person: bool, caged: bool| {
        let base = Capture::new(site(vec![
            html("https://a.test/", page),
            ex("POST", "https://a.test/in", 200, &[], "in"),
            ex("POST", "https://b.test/in", 200, &[], "in"),
        ]));
        config
            .run_on(&base, |env| {
                let click = |view: &str| format!("click {}", find(view, "button", name));
                if caged {
                    let options = SandboxOptions {
                        program: Some(env!("CARGO_BIN_EXE_pageon").into()),
                        ..SandboxOptions::default()
                    };
                    let mut sb = Sandbox::new(env, options).unwrap_or_else(|e| panic!("{e}"));
                    let mut t = sb
                        .open("https://a.test/", LoadOptions::default())
                        .unwrap_or_else(|e| panic!("{e}"));
                    let a = click(&t.observe().unwrap()).parse().unwrap();
                    let _ = if person { t.act_as_person(a) } else { t.act(a) };
                    return;
                }
                let s = Session::new(env);
                let mut t = s
                    .open("https://a.test/", LoadOptions::default())
                    .unwrap_or_else(|e| panic!("{e}"));
                let a = click(&t.observe()).parse().unwrap();
                let _ = if person { t.act_as_person(a) } else { t.act(a) };
            })
            .unwrap();
        posts(&base)
    };
    for caged in [true, false] {
        assert_eq!(
            run(Config::new(), "Sign in", true, caged),
            ["POST https://a.test/in"]
        );
        assert!(run(Config::new(), "Sign in", false, caged).is_empty());
        assert!(run(Config::new(), "Elsewhere", true, caged).is_empty());
        let reads = Config::new().read_origin("https://a.test");
        assert!(run(reads, "Sign in", true, caged).is_empty());
    }
}

/// A search that answers a click by a GraphQL query is a read, as the user and at an origin
/// granted for reads too; a mutation is not.
#[test]
fn a_graphql_query_is_a_read() {
    let page = r#"<button onclick="ask('query { find }'); ask('mutation { pay }')">Search</button><p id=a></p><script>
function ask(query) {
  fetch('/graphql', {method: 'POST', headers: {'Content-Type': 'application/json'}, body: JSON.stringify({query})})
    .then(r => r.text()).then(t => document.getElementById('a').textContent += t, () => 0);
}
</script>"#;
    for config in [
        Config::new().secret(
            "pw",
            pageon::Secret::value("x").origins(["https://news.test"]),
        ),
        Config::new().read_origin("https://news.test"),
    ] {
        let base = Capture::new(site(vec![
            html("https://news.test/", page),
            ex("POST", "https://news.test/graphql", 200, &[], "3 shoes"),
        ]));
        config
            .run_on(&base, |env| {
                let s = Session::new(env);
                let mut tab = s
                    .open("https://news.test/", LoadOptions::default())
                    .unwrap_or_else(|e| panic!("{e}"));
                let search = find(&tab.observe(), "button", "Search");
                tab.act(format!("click {search}").parse().unwrap()).unwrap();
                assert_eq!(text_of(tab.document(), "a"), "3 shoes");
            })
            .unwrap();
        assert_eq!(posts(&base), ["POST https://news.test/graphql"]);
    }
}
