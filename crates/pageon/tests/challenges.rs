//! Challenge widgets (CAPTCHAs): reported from the vendor's script and frame origins, never
//! from page text; the agent's actions never reach a widget (D117). The vendor pages here are
//! pageon's own stand-ins served under the vendors' origins (no vendor code).

mod common;

use common::*;
use pageon::{Action, ActionError, LoadOptions, Policy, Recording, Replay, Session};

/// A stand-in for a vendor's loader: it puts the widget frame into the container, inside a
/// closed shadow root (as Turnstile does).
const LOADER: &str = r#"
  addEventListener('DOMContentLoaded', () => { for (const el of document.querySelectorAll('[data-sitekey]')) {
    const host = el.attachShadow({mode: 'closed'});
    const f = document.createElement('iframe');
    f.src = el.dataset.frame;
    f.style.width = '300px';
    f.style.height = '65px';
    host.append(f);
  } });
"#;

const WIDGET: &str = r#"<!doctype html><label><input type="checkbox" id="c"> Verify you are human</label>
<script>document.getElementById('c').addEventListener('change', () => parent.postMessage('ticked', '*'));</script>"#;

fn js(url: &str, body: &str) -> pageon_env::Exchange {
    page(url, 200, &[("content-type", "text/javascript")], body)
}

fn site_with(top: &str) -> Replay {
    Replay::new(site(vec![
        html("https://shop.test/", top),
        js(
            "https://challenges.cloudflare.com/turnstile/v0/api.js",
            LOADER,
        ),
        html(
            "https://challenges.cloudflare.com/cdn-cgi/challenge-platform/h/g/turnstile/f/normal",
            WIDGET,
        ),
        js("https://www.google.com/recaptcha/api.js", LOADER),
        html(
            "https://www.google.com/recaptcha/api2/anchor?k=x&size=invisible",
            "<!doctype html><p>badge</p>",
        ),
        js("https://shop.test/recaptcha/api.js", LOADER),
    ]))
}

const TURNSTILE: &str = r#"<!doctype html><title>Checkout</title>
<script src="https://challenges.cloudflare.com/turnstile/v0/api.js"></script>
<form><input type="hidden" name="cf-turnstile-response"><div class="cf-turnstile" data-sitekey="1x00000000000000000000AA"
  data-frame="https://challenges.cloudflare.com/cdn-cgi/challenge-platform/h/g/turnstile/f/normal"></div>
<button>Pay</button></form>
<p id="said">nothing yet</p>
<script>addEventListener('message', e => {
  document.getElementById('said').textContent = 'widget said ' + e.data;
  // As the vendors do: the solved widget's token goes into the form's response field.
  if (e.data === 'ticked') document.querySelector('[name=cf-turnstile-response]').value = 'tok-' + 'zq81';
});</script>"#;

#[test]
fn a_widget_is_reported_from_its_vendor_and_the_agent_cannot_operate_it() {
    let env = site_with(TURNSTILE);
    let session = Session::new(&env);
    let mut tab = session
        .open("https://shop.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let c = &tab.opened().challenge;
    assert_eq!(c.len(), 1, "{c:?}");
    assert_eq!(c[0].provider, "turnstile");
    assert!(c[0].person);
    assert_eq!(
        c[0].origin.as_deref(),
        Some("https://challenges.cloudflare.com")
    );
    assert!(
        tab.opened()
            .to_string()
            .contains("challenge: turnstile widget in https://challenges.cloudflare.com"),
        "{}",
        tab.opened()
    );
    let obs = tab.observe();
    assert!(
        obs.lines()
            .next()
            .is_some_and(|h| h.contains(" challenge:turnstile")),
        "{obs}"
    );
    // The widget is in the view (a person sees it), but the agent's click never reaches it.
    let r = find(&obs, "checkbox", "Verify you are human");
    let e = tab
        .act(
            format!("click {r}")
                .parse()
                .unwrap_or_else(|e| panic!("{e}")),
        )
        .expect_err("refused");
    assert!(
        matches!(&e, ActionError::ChallengeWidget(p) if p == "turnstile"),
        "{e}"
    );
    assert_eq!(e.kind(), "challenge_widget");
    assert!(e.to_string().contains("only a person answers"), "{e}");
    assert!(e.guidance().contains("takeover"), "{}", e.guidance());
    let e = tab.act(Action::Drag(r, "by 40,0".into()));
    assert!(matches!(e, Err(ActionError::ChallengeWidget(_))), "{e:?}");
    let obs = tab.observe_full();
    assert!(
        obs.contains("nothing yet"),
        "the widget saw no input: {obs}"
    );
    // Keys go nowhere near it either: focus stays on the page, outside the frame.
    assert!(
        tab.act("press Tab".parse().unwrap_or_else(|e| panic!("{e}")))
            .is_ok()
    );
}

#[test]
fn page_text_and_a_sites_own_copy_report_nothing() {
    // Words, classes and attributes alone, and a script under the site's own origin.
    let env = site_with(
        r#"<!doctype html><title>Help</title>
        <p>Having trouble with the CAPTCHA? reCAPTCHA, hCaptcha and Turnstile are explained below.</p>
        <div class="g-recaptcha cf-turnstile h-captcha" data-sitekey="x"></div>
        <script src="/recaptcha/api.js"></script>"#,
    );
    let session = Session::new(&env);
    let mut tab = session
        .open("https://shop.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(
        tab.opened().challenge.is_empty(),
        "{:?}",
        tab.opened().challenge
    );
    let obs = tab.observe();
    assert!(
        !obs.lines()
            .next()
            .unwrap_or_default()
            .contains("challenge:"),
        "{obs}"
    );
}

#[test]
fn an_invisible_widget_needs_no_person_yet() {
    let env = site_with(
        r#"<!doctype html><title>Sign up</title>
        <script src="https://www.google.com/recaptcha/api.js"></script>
        <div data-sitekey="x" data-frame="https://www.google.com/recaptcha/api2/anchor?k=x&size=invisible"></div>"#,
    );
    let session = Session::new(&env);
    let mut tab = session
        .open("https://shop.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let c = &tab.opened().challenge;
    assert_eq!(c.len(), 1, "{c:?}");
    assert_eq!(c[0].provider, "recaptcha");
    assert!(!c[0].person);
    let obs = tab.observe();
    assert!(
        obs.lines()
            .next()
            .is_some_and(|h| h.contains(" challenge:recaptcha(no-person-yet)")),
        "{obs}"
    );
}

#[test]
fn a_persons_answer_clears_the_widget_and_the_token_stays_hidden() {
    let env = Recording::new(site_with(TURNSTILE));
    let session = Session::new(&env);
    let mut tab = session
        .open("https://shop.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(!tab.opened().challenge[0].cleared);
    let obs = tab.observe();
    let r = find(&obs, "checkbox", "Verify you are human");
    // A person's input (takeover) reaches the widget.
    let out = tab
        .act_as_person(Action::Click(r))
        .unwrap_or_else(|e| panic!("{e}"));
    let c = &out.challenge;
    assert!(c.len() == 1 && c[0].cleared, "{c:?}");
    assert!(
        out.to_string().contains("turnstile widget (cleared)"),
        "{out}"
    );
    // The token is only ever reported as present: in outcomes, views, the page's HTML and the
    // steps recorded after it.
    let json = serde_json::to_string(&out).unwrap_or_default();
    let obs = tab.observe_full();
    let html = tab.view(pageon::Dump::Html, pageon::Budget::o200k(100_000));
    assert!(html.contains("[challenge token]"), "{html}");
    // Focus is in the widget now, so the agent's keys would be refused: record a wait.
    tab.act(Action::Wait(10)).unwrap_or_else(|e| panic!("{e}"));
    assert!(!env.log().steps.is_empty());
    let steps = serde_json::to_string(&env.log().steps).unwrap_or_default();
    for (what, text) in [
        ("outcome", out.to_string()),
        ("json", json),
        ("view", obs),
        ("html", html),
        ("recorded steps", steps),
    ] {
        assert!(
            !text.contains("tok-zq81"),
            "the token leaked into the {what}: {text}"
        );
    }
}

#[test]
fn a_vendor_the_policy_refuses_is_named_with_its_grant() {
    let replay = site_with(TURNSTILE);
    let env = Policy::new(&replay)
        .read_write(["https://shop.test"])
        .unwrap_or_else(|e| panic!("{e}"));
    let session = Session::new(&env);
    let tab = session
        .open("https://shop.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let c = &tab.opened().challenge;
    assert_eq!(c.len(), 1, "{c:?}");
    assert_eq!(
        c[0].grant.as_deref(),
        Some("--read-origin https://challenges.cloudflare.com"),
        "{c:?}"
    );
    assert!(
        tab.opened().to_string().contains(
            "the policy refused its vendor: grant it with --read-origin https://challenges.cloudflare.com"
        ),
        "{}",
        tab.opened()
    );
}

/// A site behind an interstitial: without its clearance cookie every page is a challenge;
/// a person's answer (`POST /clear`) sets the cookie. Counts the challenges it served.
struct Gate {
    challenged: std::cell::Cell<u32>,
}

impl pageon_env::Env for Gate {
    fn fetch(
        &self,
        req: &pageon_env::Request,
    ) -> Result<pageon_env::Response, pageon_env::NetError> {
        let cleared = req
            .headers
            .iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("cookie") && v.contains("cf_clearance=ok"));
        let (status, headers, body): (u16, Vec<(&str, &str)>, String) = if req
            .url
            .ends_with("/clear")
        {
            (
                303,
                vec![
                    ("location", "/1"),
                    (
                        "set-cookie",
                        "cf_clearance=ok; Path=/; Secure; HttpOnly; Max-Age=3600",
                    ),
                ],
                String::new(),
            )
        } else if req.url.ends_with("/robots.txt") {
            (404, vec![], String::new())
        } else if cleared {
            let n: u32 = req
                .url
                .rsplit('/')
                .next()
                .and_then(|n| n.parse().ok())
                .unwrap_or(0);
            (
                200,
                vec![("content-type", "text/html")],
                format!("<h1>Page {n}</h1><a href=/{}>next</a>", n + 1),
            )
        } else {
            self.challenged.set(self.challenged.get() + 1);
            (
                403,
                vec![("content-type", "text/html"), ("cf-mitigated", "challenge")],
                "<title>Just a moment...</title><form method=post action=/clear><button>I am human</button></form>".into(),
            )
        };
        Ok(pageon_env::Response {
            status,
            headers: headers
                .into_iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            body: body.into_bytes(),
            cache: pageon_env::CacheUse::default(),
        })
    }

    fn now_ms(&self) -> Result<u64, pageon_env::NetError> {
        Ok(1_800_000_000_000)
    }

    fn random_u64(&self) -> Result<u64, pageon_env::NetError> {
        Ok(4)
    }
}

#[test]
fn one_clearance_lasts_for_the_session_and_its_saved_state() {
    let env = Gate {
        challenged: std::cell::Cell::new(0),
    };
    let session = Session::new(&env);
    let mut tab = session
        .open("https://gate.test/0", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let refused = tab.opened().refusal.as_ref().map(|r| r.kind);
    assert_eq!(refused, Some(pageon::RefusalKind::Challenge));
    // The person answers the interstitial.
    let r = find(&tab.observe(), "button", "I am human");
    tab.act_as_person(Action::Click(r))
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(
        tab.observe_full().contains("Page 1"),
        "{}",
        tab.observe_full()
    );
    // Five navigations within the site: no challenge.
    for n in 2..=6 {
        let out = tab
            .act(Action::Goto(format!("https://gate.test/{n}")))
            .unwrap_or_else(|e| panic!("{e}"));
        assert!(out.refusal.is_none(), "{out}");
    }
    assert_eq!(env.challenged.get(), 1);
    // A new session from the saved state goes straight through.
    let state = session.storage_state();
    drop(tab);
    let again = Session::new(&env);
    again.set_storage_state(&state);
    let tab = again
        .open("https://gate.test/7", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(tab.opened().refusal.is_none(), "{}", tab.opened());
    assert_eq!(env.challenged.get(), 1);
}

/// The vendors' published test keys, live: each widget renders, is reported from its vendor,
/// and Turnstile's always-pass key clears by itself with its token redacted. Needs the
/// network; run by the Qualify workflow.
#[test]
#[ignore = "needs the network: the vendors' live widgets"]
fn vendor_test_keys_render_live() {
    let pages: [(&str, &str, &[&str], &str); 3] = [
        (
            "turnstile",
            r#"<script src="https://challenges.cloudflare.com/turnstile/v0/api.js" async defer></script>
            <form><div class="cf-turnstile" data-sitekey="1x00000000000000000000AA"></div></form>"#,
            &["--read-origin", "https://challenges.cloudflare.com"],
            "challenge:turnstile(cleared)",
        ),
        (
            "recaptcha",
            r#"<script src="https://www.google.com/recaptcha/api.js" async defer></script>
            <form><div class="g-recaptcha" data-sitekey="6LeIxAcTAAAAAJcZVRqyHh71UMIEGNQ_MXjiZKhI"></div></form>"#,
            &[
                "--read-origin",
                "https://www.google.com",
                "--read-origin",
                "https://www.gstatic.com",
            ],
            "challenge:recaptcha",
        ),
        (
            "hcaptcha",
            r#"<script src="https://js.hcaptcha.com/1/api.js" async defer></script>
            <form><div class="h-captcha" data-sitekey="10000000-ffff-ffff-ffff-000000000001"></div></form>"#,
            &[
                "--read-origin",
                "https://js.hcaptcha.com",
                "--read-origin",
                "https://newassets.hcaptcha.com",
            ],
            "challenge:hcaptcha",
        ),
    ];
    for (name, body, grants, header) in pages {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap_or_else(|e| panic!("{e}"));
        let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
        let page = format!("<!doctype html><title>{name}</title>{body}");
        std::thread::spawn(move || {
            for s in listener.incoming().flatten() {
                use std::io::{Read, Write};
                let mut s = s;
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap_or(0);
                let found = buf[..n].starts_with(b"GET / ");
                let (status, body) = if found {
                    ("200 OK", page.as_str())
                } else {
                    ("404 Not Found", "")
                };
                let _ = write!(
                    s,
                    "HTTP/1.1 {status}\r\ncontent-type: text/html\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        let url = format!("http://localhost:{port}/");
        let fetch = |dump: &str| {
            let out = std::process::Command::new(env!("CARGO_BIN_EXE_pageon"))
                .args(["fetch", &url, "--local", "--dump", dump])
                .args(grants)
                .output()
                .unwrap_or_else(|e| panic!("{e}"));
            format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            )
        };
        let text = fetch("ax");
        assert!(text.contains(header), "{name}: {text}");
        if name == "turnstile" {
            let text = fetch("html");
            assert!(text.contains("value=\"[challenge token]\""), "{text}");
            assert!(!text.contains("DUMMY.TOKEN"), "the token leaked: {text}");
        }
    }
}
