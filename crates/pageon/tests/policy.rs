//! The egress policy: origin sets, effect classes and the approver, in-process
//! and across the cage.

mod common;

use std::cell::RefCell;
use std::rc::Rc;

use common::*;
use pageon::{
    Budget, Dump, LoadOptions, Policy, RequestOutcome, Sandbox, SandboxOptions, Session, Viewport,
};

/// A page that fetches `url` with `method` and shows the outcome.
/// (`no-cors` for simple methods; CORS with a preflight for the others.)
fn page_for(method: &str, url: &str) -> String {
    let mode = if matches!(method, "GET" | "POST") {
        "no-cors"
    } else {
        "cors"
    };
    format!(
        "<div id=out></div><script>fetch('{url}', {{method: '{method}', mode: '{mode}'}})\
         .then(() => out.textContent = 'sent', () => out.textContent = 'refused');</script>"
    )
}

fn exchanges(method: &str, url: &str) -> Vec<pageon_env::Exchange> {
    let cors = [
        ("content-type", "text/plain"),
        ("access-control-allow-origin", "*"),
        ("access-control-allow-methods", "PUT, DELETE"),
    ];
    vec![
        html("https://shop.test/", &page_for(method, url)),
        ex("OPTIONS", url, 204, &cors, ""),
        ex(method, url, 200, &cors, "ok"),
    ]
}

/// The policy used by every case: shop read-write, cdn read-only; the approver allows only
/// PUT.
fn policy<E: pageon_env::Env>(env: E, asked: Rc<RefCell<Vec<String>>>) -> Policy<E> {
    Policy::new(env)
        .read_write(["https://shop.test", "https://*.shop.test"])
        .unwrap()
        .read_only(["https://cdn.test"])
        .unwrap()
        .approver(move |e| {
            asked.borrow_mut().push(e.to_string());
            e.method == "PUT"
        })
}

const CASES: &[(&str, &str, &str)] = &[
    ("GET", "https://shop.test/a", "sent"),
    ("POST", "https://shop.test/a", "refused"),
    ("PUT", "https://shop.test/a", "sent"),
    ("DELETE", "https://shop.test/a", "refused"),
    ("GET", "https://api.shop.test/a", "sent"),
    ("PUT", "https://api.shop.test/a", "sent"),
    ("GET", "https://cdn.test/lib.js", "sent"),
    ("POST", "https://cdn.test/beacon", "refused"),
    ("PUT", "https://cdn.test/x", "refused"),
    ("GET", "https://evil.test/?q=secret", "refused"),
    ("POST", "https://evil.test/", "refused"),
    ("GET", "http://shop.test/a", "refused"),
    ("GET", "https://shop.test:8443/a", "refused"),
];

#[test]
fn policy_matrix_in_process_and_caged() {
    assert!(CASES.len() >= 12, "at least 12 cases");
    for caged in [false, true] {
        for (method, url, want) in CASES {
            let asked = Rc::new(RefCell::new(Vec::new()));
            let env = policy(Capture::new(site(exchanges(method, url))), asked.clone());
            let (out, log) = if caged {
                let mut sb = Sandbox::new(
                    &env,
                    SandboxOptions {
                        program: Some(env!("CARGO_BIN_EXE_pageon").into()),
                        ..SandboxOptions::default()
                    },
                )
                .unwrap_or_else(|e| panic!("{e}"));
                let mut tab = sb
                    .open("https://shop.test/", LoadOptions::default())
                    .unwrap_or_else(|e| panic!("{e}"));
                let text = tab
                    .view(Dump::Text, Viewport::default(), Budget::o200k(200))
                    .unwrap_or_else(|e| panic!("{e}"));
                let log = tab
                    .view(Dump::Requests, Viewport::default(), Budget::o200k(2000))
                    .unwrap_or_else(|e| panic!("{e}"));
                (text, log)
            } else {
                let session = Session::new(&env);
                let tab = session
                    .open("https://shop.test/", LoadOptions::default())
                    .unwrap_or_else(|e| panic!("{e}"));
                (
                    tab.document().dump(Dump::Text),
                    tab.document().dump(Dump::Requests),
                )
            };
            assert_eq!(out.trim(), *want, "{method} {url} (caged: {caged})\n{log}");
            let reached = env.inner().urls().contains(&format!("{method} {url}"));
            assert_eq!(
                reached,
                *want == "sent",
                "{method} {url}: reached the network?"
            );
            if *want == "refused" {
                assert!(log.contains(" blocked "), "{log}");
                if url.starts_with("https://") {
                    assert!(log.contains("(policy: "), "{log}");
                }
            }
            // The approver is asked about writes to read-write origins only.
            let write_rw =
                *method != "GET" && url.contains("shop.test/") && url.starts_with("https://");
            assert_eq!(
                !asked.borrow().is_empty(),
                write_rw && !url.contains(":8443"),
                "{method} {url}: {:?}",
                asked.borrow()
            );
        }
    }
}

#[test]
fn a_blocked_top_level_load_says_why() {
    let env = Policy::new(Capture::new(site(vec![])))
        .read_write(["https://shop.test"])
        .unwrap();
    let session = Session::new(&env);
    let e = session
        .load("https://evil.test/", LoadOptions::default())
        .err()
        .unwrap_or_else(|| panic!("must be blocked"));
    assert_eq!(
        e.to_string(),
        "blocked https://evil.test/: policy: https://evil.test is outside the task's origins"
    );
    assert!(
        e.guidance().contains("Config::read_origin"),
        "{}",
        e.guidance()
    );
    let _ = RequestOutcome::Ok;
}

#[test]
fn malformed_scope_never_enters_a_job() {
    let base = Capture::new(site(vec![]));
    for invalid in [
        "https://operator:MARKER@shop.test",
        "https://shop.test/checkout",
        "MARKER",
    ] {
        for rules in [[invalid, "https://cdn.test"], ["https://cdn.test", invalid]] {
            let config = pageon::Config::new().origin(rules[0]).origin(rules[1]);
            for error in [
                config
                    .run_on(&base, |_| panic!("entered run_on"))
                    .unwrap_err(),
                config.run(|_| panic!("entered run")).unwrap_err(),
                config
                    .run_keeping(|_| panic!("entered run_keeping"))
                    .unwrap_err(),
                config.check().unwrap_err(),
            ] {
                let message = error.to_string();
                let index = usize::from(rules[1] == invalid);
                assert!(
                    message.contains(&format!("read_write[{index}]")),
                    "{message}"
                );
                assert!(!message.contains(invalid));
            }
        }
    }
}

#[test]
fn reject_ambiguous_origins_before_url_normalization() {
    for s in [
        "https://a.test/..",
        "https://a.test//",
        "https://a.test?",
        "https://a.test#",
        "https://a.test:",
        "https://a.test:65536",
        "https://a.test\\path",
        "https://a.test%2f",
        "https://a.\ntest",
        "https://@a.test",
        "https://a.*.test",
        "https://*.127.0.0.1",
        "https://*.test.",
        "file://host",
        " https://a.test",
        "https:///a.test",
    ] {
        assert!(pageon::check_origin(s).is_err(), "{s}");
    }
    for s in [
        "https://*.a.test/",
        "http://[::1]:8080",
        "HTTPS://example.org:443",
    ] {
        pageon::check_origin(s).unwrap();
    }
}

#[test]
fn explicit_empty_and_invalid_grants_never_fall_back_to_unrestricted() {
    use pageon_env::{Env, Request};
    let base = Capture::new(site(vec![]));
    let policy = Policy::new(&base).read_only(Vec::<String>::new()).unwrap();
    assert!(policy.fetch(&Request::get("https://a.test/")).is_err());
    assert!(base.seen.borrow().is_empty());
    for bad in [["https://a.test", "MARKER"], ["MARKER", "https://a.test"]] {
        assert!(Policy::new(&base).read_write(bad).is_err());
        assert!(Policy::new(&base).read_only(bad).is_err());
    }
    let rules = ["https://a.test"; 256];
    let full = Policy::new(&base).read_only(rules).unwrap();
    assert!(full.read_write(["https://b.test"]).is_err());
    assert!(
        Policy::new(&base)
            .read_only(["https://*.a.test"])
            .unwrap()
            .read_write(["https://b.a.test:443"])
            .is_err()
    );
    assert!(
        Policy::new(&base)
            .read_write(["https://a.test"])
            .unwrap()
            .read_only(["https://*.a.test"])
            .is_err()
    );
    assert!(
        Policy::new(&base)
            .read_write(["https://a.test:8443"])
            .unwrap()
            .read_only(["https://*.a.test"])
            .is_ok()
    );
    assert!(pageon::check_origin(&format!("https://{}", "a".repeat(2041))).is_err());
}

#[test]
fn redirect_rechecks_each_destination_without_an_extra_request() {
    let source = "https://shop.test/";
    let other = "https://outside.test/";
    let base = Capture::new(site(vec![
        redirect(source, other),
        html(other, "unreachable"),
    ]));
    pageon::Config::new()
        .read_origin(source)
        .run_on(&base, |env| {
            let session = Session::new(env);
            let result = session.open(source, LoadOptions::default());
            assert!(result.is_err());
        })
        .unwrap();
    // The first hop is the only allowed read.
    assert_eq!(base.urls(), ["GET https://shop.test/"]);
}

#[test]
fn origin_matching_preserves_label_and_port_boundaries() {
    let env = Policy::new(Capture::new(site(vec![])))
        .read_only(["https://*.example.test/", "http://[::1]:8080"])
        .unwrap();
    for url in [
        "https://example.test:443/",
        "https://a.example.test",
        "wss://a.example.test/socket",
        "http://[::1]:8080/",
    ] {
        assert!(env.decide("GET", url).is_none(), "{url}");
    }
    for url in [
        "https://notexample.test",
        "https://example.test.bad",
        "ws://example.test/",
        "http://[::1]/",
    ] {
        assert!(env.decide("GET", url).is_some(), "{url}");
    }
}

/// A page whose stylesheets come from a CDN inside the origin sets and from an outsider.
fn cdn_page() -> Vec<pageon_env::Exchange> {
    vec![
        html(
            "https://shop.test/",
            "<link rel=stylesheet href=https://cdn.test/a.css>\
             <link rel=stylesheet href=https://outsider.test/b.css><p>Shop</p>",
        ),
        page(
            "https://cdn.test/a.css",
            200,
            &[("content-type", "text/css")],
            "p{}",
        ),
    ]
}

fn preconnects(events: &[String]) -> Vec<&str> {
    events
        .iter()
        .filter(|e| e.starts_with("preconnect "))
        .map(String::as_str)
        .collect()
}

#[test]
fn preconnects_happen_early_and_only_where_reads_are_allowed() {
    for caged in [false, true] {
        let base = Capture::new(site(cdn_page()));
        let env = Policy::new(&base)
            .read_only(["https://shop.test", "https://cdn.test"])
            .unwrap_or_else(|e| panic!("{e}"));
        if caged {
            let mut sb = Sandbox::new(
                &env,
                SandboxOptions {
                    program: Some(env!("CARGO_BIN_EXE_pageon").into()),
                    ..SandboxOptions::default()
                },
            )
            .unwrap_or_else(|e| panic!("{e}"));
            sb.open("https://shop.test/", LoadOptions::default())
                .unwrap_or_else(|e| panic!("{e}"));
        } else {
            Session::new(&env)
                .open("https://shop.test/", LoadOptions::default())
                .unwrap_or_else(|e| panic!("{e}"));
        }
        let events = base.events.borrow();
        // The outsider is never dialled; the CDN's connection opens before its request.
        assert_eq!(
            preconnects(&events),
            ["preconnect https://cdn.test/a.css https://shop.test"],
            "caged {caged}"
        );
        let hint = events.iter().position(|e| e.starts_with("preconnect"));
        let get = events
            .iter()
            .position(|e| e == "GET https://cdn.test/a.css");
        assert!(hint < get && get.is_some(), "{events:?}");
    }
}

#[test]
fn a_guard_judges_first_contact_before_any_preconnect() {
    let base = Capture::new(site(cdn_page()));
    let env = Policy::new(&base).guard(|_| pageon::Verdict::Allow);
    Session::new(&env)
        .open("https://shop.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(preconnects(&base.events.borrow()).is_empty());
}

/// A `GET` that asks for another method in a header is a write: held for the approver, never
/// passed as the read its method names.
#[test]
fn a_method_override_is_a_write() {
    for caged in [false, true] {
        for (header, value, held) in [
            ("X-HTTP-Method-Override", "DELETE", true),
            ("x-method-override", "get, put", true),
            ("X-HTTP-Method", "GET", false),
            ("X-Requested-With", "DELETE", false),
        ] {
            let url = "https://shop.test/a";
            let page = format!(
                "<div id=out></div><script>fetch('{url}', {{headers: {{'{header}': '{value}'}}}})\
                 .then(() => out.textContent = 'sent', () => out.textContent = 'refused');</script>"
            );
            let asked = Rc::new(RefCell::new(Vec::new()));
            let log = site(vec![
                html("https://shop.test/", &page),
                ex("GET", url, 200, &[("content-type", "text/plain")], "ok"),
            ]);
            let env = policy(Capture::new(log), asked.clone());
            let out = if caged {
                let options = SandboxOptions {
                    program: Some(env!("CARGO_BIN_EXE_pageon").into()),
                    ..SandboxOptions::default()
                };
                let mut sb = Sandbox::new(&env, options).unwrap_or_else(|e| panic!("{e}"));
                sb.open("https://shop.test/", LoadOptions::default())
                    .unwrap_or_else(|e| panic!("{e}"))
                    .view(Dump::Text, Viewport::default(), Budget::o200k(200))
                    .unwrap_or_else(|e| panic!("{e}"))
            } else {
                Session::new(&env)
                    .open("https://shop.test/", LoadOptions::default())
                    .unwrap_or_else(|e| panic!("{e}"))
                    .document()
                    .dump(Dump::Text)
            };
            let want = if held { "refused" } else { "sent" };
            assert_eq!(out.trim(), want, "{header}: {value} (caged: {caged})");
            assert_eq!(asked.borrow().len(), usize::from(held), "{header}: {value}");
            let reached = env.inner().urls().contains(&format!("GET {url}"));
            assert_eq!(reached, !held, "{header}: {value}");
        }
    }
}
