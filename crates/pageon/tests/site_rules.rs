//! What sites say with their headers (spec 222): who may frame them, how much of an address goes
//! to others, and what is a script.

mod common;

use common::*;
use pageon::{Action, LoadOptions, Session, Tab};
use pageon_env::Exchange;

const TOP: &str = "https://a.test/dir/page?token=1";

fn session(all: Vec<Exchange>) -> Session<Capture> {
    Session::new(Capture::new(site(all)))
}

fn open(s: &Session<Capture>) -> Tab<'_, Capture> {
    s.open(TOP, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"))
}

fn frame(url: &str, headers: &[(&str, &str)], body: &str) -> Exchange {
    let mut h = vec![("content-type", "text/html")];
    h.extend_from_slice(headers);
    page(url, 200, &h, body)
}

fn click(tab: &mut Tab<'_, Capture>, role: &str, name: &str) {
    let r = find(&tab.observe_full(), role, name);
    tab.act(Action::Click(r)).unwrap_or_else(|e| panic!("{e}"));
}

/// What `#out` says once a page framed `https://b.test/f` with these headers: the frame's text.
fn framed(headers: &[(&str, &str)]) -> String {
    let s = session(vec![
        html(TOP, "<p>Around</p><iframe src=https://b.test/f></iframe>"),
        frame("https://b.test/f", headers, "<button>Pay now</button>"),
    ]);
    open(&s).observe_full()
}

#[test]
fn a_site_that_forbids_framing_is_not_framed() {
    let xfo = "x-frame-options";
    let csp = "content-security-policy";
    for refused in [
        &[(xfo, "DENY")][..],
        &[(xfo, "sameorigin")],
        &[(xfo, "SAMEORIGIN, ALLOWALL")],
        &[(csp, "frame-ancestors 'none'")],
        &[(csp, "frame-ancestors 'self' https://c.test")],
        &[(csp, "frame-ancestors")],
        &[(csp, "frame-ancestors https://a.test/dir/")],
        &[(csp, "frame-ancestors *"), (csp, "frame-ancestors 'self'")],
        // Both: the policy decides alone.
        &[(csp, "frame-ancestors 'none'"), (xfo, "ALLOWALL")],
    ] {
        let v = framed(refused);
        assert!(v.contains("Around"), "{v}");
        assert!(!v.contains("Pay now"), "{refused:?}: {v}");
        assert!(
            v.contains("state:refused (its site forbids framing: open https://b.test/f)"),
            "{refused:?}: {v}"
        );
    }
    for allowed in [
        &[][..],
        &[(xfo, "ALLOWALL")],
        &[(xfo, "ALLOW-FROM https://a.test")],
        &[(csp, "frame-ancestors https://*.test")],
        &[(csp, "frame-ancestors a.test")],
        &[(csp, "frame-ancestors https://a.test/")],
        &[(csp, "default-src 'none'")],
        &[(csp, "frame-ancestors https:"), (xfo, "DENY")],
        &[(
            "content-security-policy-report-only",
            "frame-ancestors 'none'",
        )],
    ] {
        let v = framed(allowed);
        assert!(v.contains("Pay now"), "{allowed:?}: {v}");
    }
}

#[test]
fn every_page_around_a_frame_counts() {
    // a.test shows b.test, which shows another page of b.test.
    let inner = |headers: &[(&str, &str)]| {
        let s = session(vec![
            html(TOP, "<iframe src=https://b.test/f></iframe>"),
            html("https://b.test/f", "<iframe src=/inner></iframe>"),
            frame("https://b.test/inner", headers, "<button>Pay now</button>"),
        ]);
        open(&s).observe_full()
    };
    let csp = "content-security-policy";
    assert!(!inner(&[("x-frame-options", "SAMEORIGIN")]).contains("Pay now"));
    assert!(!inner(&[(csp, "frame-ancestors 'self'")]).contains("Pay now"));
    assert!(inner(&[(csp, "frame-ancestors 'self' https://a.test")]).contains("Pay now"));
    // A page without an origin of its own is nobody's.
    let s = session(vec![
        html(
            TOP,
            "<iframe sandbox=allow-scripts srcdoc='<iframe src=https://a.test/own></iframe>'></iframe>",
        ),
        frame(
            "https://a.test/own",
            &[("x-frame-options", "SAMEORIGIN")],
            "<button>Pay now</button>",
        ),
    ]);
    assert!(!open(&s).observe_full().contains("Pay now"));
}

#[test]
fn a_refused_frame_opens_as_a_page() {
    let s = session(vec![
        html(TOP, "<iframe src=https://b.test/f></iframe>"),
        frame(
            "https://b.test/f",
            &[("x-frame-options", "DENY")],
            "<button>Pay now</button>",
        ),
        frame(
            "https://b.test/f",
            &[("x-frame-options", "DENY")],
            "<button>Pay now</button>",
        ),
    ]);
    let mut tab = open(&s);
    assert!(!tab.observe_full().contains("Pay now"));
    tab.act(Action::Goto("https://b.test/f".into()))
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(tab.observe_full().contains("Pay now"));
}

/// The `Referer` of the request for `url`.
fn told(s: &Session<Capture>, url: &str) -> Option<String> {
    let urls = s.env().urls();
    assert!(
        urls.iter().any(|u| u.ends_with(&format!(" {url}"))),
        "{url} not in {urls:?}"
    );
    s.env().header("GET", url, "referer")
}

fn js(url: &str, body: &str) -> Exchange {
    page(
        url,
        200,
        &[
            ("content-type", "text/javascript"),
            ("access-control-allow-origin", "*"),
        ],
        body,
    )
}

const PARTS: &str = "<link rel=stylesheet href=https://b.test/s.css>
    <script src=https://b.test/s.js></script>
    <script type=module src=https://b.test/m.js></script>
    <script>fetch('https://b.test/fetch')</script>
    <iframe src=https://b.test/frame></iframe>
    <a href=https://b.test/next>Next</a>";

fn parts(headers: &[(&str, &str)], head: &str) -> Vec<Exchange> {
    vec![
        frame(TOP, headers, &format!("<head>{head}</head>{PARTS}")),
        page(
            "https://b.test/s.css",
            200,
            &[("content-type", "text/css")],
            "",
        ),
        js("https://b.test/s.js", ""),
        js("https://b.test/m.js", ""),
        js("https://b.test/fetch", ""),
        html(
            "https://b.test/frame",
            "<script>document.title = document.referrer</script>framed",
        ),
        html(
            "https://b.test/next",
            "<div id=out></div><script>out.textContent = '[' + document.referrer + ']'</script>",
        ),
    ]
}

const SENT: [&str; 6] = ["s.css", "s.js", "m.js", "fetch", "frame", "next"];

#[test]
fn every_request_follows_the_policy_of_its_page() {
    let whole = Some(TOP);
    let origin = Some("https://a.test/");
    for (headers, head, expected) in [
        (&[][..], "", origin),
        (&[("referrer-policy", "no-referrer")], "", None),
        (&[("referrer-policy", "unsafe-url, unknown")], "", whole),
        (&[], "<meta name=referrer content=no-referrer>", None),
        // The page's own word comes after the header's.
        (
            &[("referrer-policy", "unsafe-url")],
            "<meta name=Referrer content=same-origin>",
            None,
        ),
    ] {
        let s = session(parts(headers, head));
        let mut tab = open(&s);
        click(&mut tab, "link", "Next");
        for name in SENT {
            let url = format!("https://b.test/{name}");
            assert_eq!(
                told(&s, &url).as_deref(),
                expected,
                "{headers:?} {head}: {name}"
            );
        }
        let once = s.env().urls();
        assert_eq!(once.len(), 7, "nothing is asked for twice: {once:?}");
        assert_eq!(
            text_of(tab.document(), "out"),
            format!("[{}]", expected.unwrap_or_default())
        );
    }
}

#[test]
fn an_element_and_a_script_may_say_less_or_more() {
    let body = "<link rel=stylesheet referrerpolicy=no-referrer href=https://b.test/s.css>
        <script referrerpolicy=unsafe-url src=https://b.test/s.js></script>
        <iframe referrerpolicy=no-referrer src=https://b.test/frame></iframe>
        <a rel='nofollow noreferrer' href=https://b.test/next>Next</a>
        <div id=out></div>
        <script>
          const r = new Request('https://b.test/r', { referrerPolicy: 'no-referrer', referrer: '/clean' });
          let bad; try { new Request('/x', { referrerPolicy: 'some' }) } catch (e) { bad = e.name }
          out.textContent = [r.referrer, r.referrerPolicy, new Request('/x').referrer, bad].join(' ');
          fetch(r);
          fetch('https://b.test/none', { referrer: '' });
          fetch('https://b.test/clean', { referrer: '/clean', referrerPolicy: 'unsafe-url' });
          fetch('https://b.test/other', { referrer: 'https://c.test/x', referrerPolicy: 'unsafe-url' });
        </script>";
    let mut all = vec![
        html(TOP, body),
        page(
            "https://b.test/s.css",
            200,
            &[("content-type", "text/css")],
            "",
        ),
        html("https://b.test/frame", "framed"),
        html("https://b.test/next", "next"),
    ];
    all.extend(
        ["s.js", "r", "none", "clean", "other"].map(|n| js(&format!("https://b.test/{n}"), "")),
    );
    let s = session(all);
    let mut tab = open(&s);
    assert_eq!(
        text_of(tab.document(), "out"),
        "https://a.test/clean no-referrer about:client TypeError"
    );
    click(&mut tab, "link", "Next");
    for (name, expected) in [
        ("s.css", None),
        ("s.js", Some(TOP)),
        ("frame", None),
        ("next", None),
        ("r", None),
        ("none", None),
        ("clean", Some("https://a.test/clean")),
        ("other", Some(TOP)),
    ] {
        let url = format!("https://b.test/{name}");
        assert_eq!(told(&s, &url).as_deref(), expected, "{name}");
    }
}

#[test]
fn a_redirect_changes_the_policy_but_never_tells_more() {
    let hop = |from: &str, to: &str, policy: &str| {
        page(
            from,
            302,
            &[("location", to), ("referrer-policy", policy)],
            "",
        )
    };
    let s = session(vec![
        html(
            TOP,
            "<a href=/quiet>Quiet</a><script src=https://b.test/loud></script>",
        ),
        hop("https://a.test/quiet", "https://b.test/end", "no-referrer"),
        html("https://b.test/end", "end"),
        hop(
            "https://b.test/loud",
            "https://a.test/back.js",
            "unsafe-url",
        ),
        js("https://a.test/back.js", ""),
    ]);
    let mut tab = open(&s);
    // The first request went to another site: from then on, only the origin is known.
    assert_eq!(
        told(&s, "https://a.test/back.js").as_deref(),
        Some("https://a.test/")
    );
    click(&mut tab, "link", "Quiet");
    assert_eq!(told(&s, "https://a.test/quiet").as_deref(), Some(TOP));
    assert_eq!(told(&s, "https://b.test/end"), None);
}

#[test]
fn a_form_says_no_more_than_the_page() {
    let s = session(vec![
        frame(
            TOP,
            &[("referrer-policy", "no-referrer")],
            "<form action=https://b.test/search><input name=q value=x><button>Search</button></form>",
        ),
        html("https://b.test/search?q=x", "found"),
    ]);
    let mut tab = open(&s);
    click(&mut tab, "button", "Search");
    assert_eq!(told(&s, "https://b.test/search?q=x"), None);
}

#[test]
fn what_is_no_script_does_not_run() {
    let kind = |ty: &'static str, nosniff: bool| {
        let mut h = vec![("content-type", ty)];
        if nosniff {
            h.push(("x-content-type-options", "nosniff"));
        }
        h
    };
    let part = |name: &str, ty: &'static str, nosniff: bool, body: &str| {
        page(
            &format!("https://a.test/{name}"),
            200,
            &kind(ty, nosniff),
            body,
        )
    };
    let body = "<div id=out></div><script>
          const log = t => out.textContent += t + ';';
          addEventListener('error', e => e.target.src && log('error ' + new URL(e.target.src).pathname), true);
        </script>
        <script src=/upload.html></script><script src=/picture.png></script><script src=/plain></script>
        <script src=/good.js></script>
        <link rel=stylesheet href=/upload.css onload=\"log('SHEET')\" onerror=\"log('no sheet')\">
        <script>const s = document.createElement('script'); s.src = '/late.html'; document.body.append(s);</script>";
    let s = session(vec![
        html(TOP, body),
        part("upload.html", "text/html", true, "log('UPLOAD')"),
        part("picture.png", "image/png", false, "log('PICTURE')"),
        part("plain", "text/plain", false, "log('plain')"),
        part(
            "good.js",
            "text/javascript; charset=utf-8",
            true,
            "log('good')",
        ),
        part("upload.css", "text/plain", true, "div { display: none }"),
        part("late.html", "text/html", true, "log('LATE')"),
    ]);
    let tab = open(&s);
    let out = text_of(tab.document(), "out");
    for word in [
        "error /upload.html;",
        "error /picture.png;",
        "error /late.html;",
        "no sheet;",
        "plain;",
        "good;",
    ] {
        assert!(out.contains(word), "{word}: {out}");
    }
    for word in ["UPLOAD", "PICTURE", "LATE", "SHEET"] {
        assert!(!out.contains(word), "{word}: {out}");
    }
    let errors: String = tab
        .document()
        .errors()
        .iter()
        .map(|e| format!("{}\n", e.message))
        .collect();
    assert!(
        errors.contains("its type 'text/html' is no script and the site forbids guessing"),
        "{errors}"
    );
    assert!(
        errors.contains("its type 'image/png' is no script"),
        "{errors}"
    );
}

#[test]
fn only_an_action_counts_as_a_user() {
    let s = session(vec![
        html(TOP, "<a href=/clicked>Go</a>"),
        html(
            "https://a.test/clicked",
            "<script>location = '/scripted'</script>",
        ),
        html(
            "https://a.test/scripted",
            "<iframe src=/framed></iframe>done",
        ),
        html("https://a.test/framed", "framed"),
    ]);
    let mut tab = open(&s);
    click(&mut tab, "link", "Go");
    let user = |url: &str| s.env().header("GET", url, "sec-fetch-user");
    assert_eq!(user(TOP).as_deref(), Some("?1"));
    assert_eq!(user("https://a.test/clicked").as_deref(), Some("?1"));
    assert_eq!(user("https://a.test/scripted"), None);
    assert_eq!(user("https://a.test/framed"), None);
}
