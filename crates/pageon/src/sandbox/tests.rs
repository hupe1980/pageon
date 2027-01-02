use super::*;

/// The macOS cage runs without procage's link check (D124): that is sound only while it
/// grants no write and reads nothing beyond system libraries and its own binary. Fork is
/// granted only for lookahead.
#[test]
fn the_cage_writes_nothing_and_forks_only_for_lookahead() {
    let program = AbsPath::new("/opt/pageon/bin/pageon").unwrap();
    for fork in [false, true] {
        let p = policy(&program, fork).unwrap();
        assert_eq!(p.process.fork, fork);
        for rule in &p.fs {
            assert!(
                matches!(rule.access, Access::Read | Access::Exec),
                "{rule:?}"
            );
            let allowed = match &rule.target {
                FsTarget::Literal(path) => path == &program || cfg!(target_os = "linux"),
                FsTarget::Subpath(path) => {
                    ["/System/Library", "/usr/lib"].contains(&path.to_string().as_str())
                }
                _ => false,
            };
            assert!(allowed, "{rule:?}");
        }
    }
}

#[test]
fn exact_deadline_is_expired() {
    let budget = Duration::from_secs(2);
    let deadline = Deadline::new(budget, None);
    let tick = Duration::from_nanos(1);
    assert_eq!(deadline.after(budget - tick), Ok(tick));
    assert!(deadline.after(budget).is_err());
    assert!(deadline.after(budget + tick).is_err());
    assert!(
        Deadline::new(budget, Some(deadline.start))
            .remaining()
            .is_err()
    );
}

use std::cell::RefCell;

#[test]
fn slow_cleanup_keeps_the_original_failure() {
    let timeout = Err(std::io::ErrorKind::TimedOut.into());
    assert_eq!(
        end_reason("lost channel".into(), timeout),
        "lost channel. The content process did not end within 5 s"
    );
}

/// An environment that keeps every request it is asked for.
#[derive(Default)]
struct Seen(RefCell<Vec<pageon_env::Request>>);

impl Env for Seen {
    fn fetch(
        &self,
        req: &pageon_env::Request,
    ) -> Result<pageon_env::Response, pageon_env::NetError> {
        self.0.borrow_mut().push(req.clone());
        Err(pageon_env::NetError::ReplayMiss(String::new()))
    }
    fn now_ms(&self) -> Result<u64, pageon_env::NetError> {
        Ok(0)
    }
    fn random_u64(&self) -> Result<u64, pageon_env::NetError> {
        Ok(0)
    }
    fn preconnect(&self, req: &pageon_env::Request) {
        let mut hint = req.clone();
        hint.method = "PRECONNECT".into();
        self.0.borrow_mut().push(hint);
    }
}

/// A renderer's preconnect hints carry the command's grant, are capped per command, and
/// open nothing from a lookahead.
#[test]
fn preconnect_hints_are_the_brokers_to_shape() {
    let env = Seen::default();
    let mut tabs = std::collections::HashMap::new();
    tabs.insert(1, Grant::default());
    let mut serving = Serving::of(&act(1, "click e1", false), &tabs);
    for i in 0..100 {
        let mut req = pageon_env::Request::get(format!("https://o{i}.test/"));
        req.allow_private = true;
        req.headers.push(("cookie".into(), "stolen=1".into()));
        let call = EnvCall::Preconnect(Box::new(req));
        let _ = answer(&env, &mut serving, &mut BrokerJar::default(), false, call);
    }
    let call = EnvCall::Preconnect(Box::new(pageon_env::Request::get("https://late.test/")));
    let mut fresh = Serving::of(&act(1, "click e1", false), &tabs);
    let _ = answer(&env, &mut fresh, &mut BrokerJar::default(), true, call);
    let seen = env.0.borrow();
    assert_eq!(seen.len(), MAX_PRECONNECTS);
    assert!(
        seen.iter()
            .all(|r| !r.allow_private && r.headers.is_empty())
    );
}

fn act(tab: u32, a: &str, person: bool) -> Op {
    Op::Act {
        tab,
        action: a.parse().unwrap_or_else(|e| panic!("{e}")),
        person,
    }
}

fn private_req() -> EnvCall {
    let mut r = pageon_env::Request::get("http://127.0.0.1:9/admin");
    r.allow_private = true;
    r.loopback_only = true;
    r.labels = vec!["secret:pw".into(), "tool:x".into()];
    EnvCall::Fetch(Box::new(r))
}

#[test]
fn broker_checks_frame_identity_before_policy() {
    use pageon_env::{NetError, Request, StreamCall};
    let env = Seen::default();
    let mut jar = BrokerJar::default();
    let url = "wss://shop.test/updates";
    jar.streams.insert(1, url.into());
    for (id, method, target) in [
        (1, "GET", url),
        (1, "SEND", "wss://other.test/updates"),
        (2, "SEND", url),
    ] {
        let mut req = Request::get(target);
        req.method = method.into();
        let call = StreamCall::Send {
            id,
            req,
            text: true,
        };
        assert!(
            matches!(stream(&env, &Serving::default(), &mut jar, false, call),
            Err(NetError::Blocked(reason)) if reason == "invalid stream send")
        );
    }
}

#[test]
fn loopback_permissions_are_checked_again_by_the_broker() {
    let env = Seen::default();
    for (origin, want) in [
        ("http://127.0.0.1:9", true),
        ("http://127.0.0.1:10", false),
        ("https://127.0.0.1:9", false),
        ("http://localhost:9", false),
    ] {
        let tabs = std::collections::HashMap::from([(
            1,
            Grant {
                loopback: pageon_env::Loopback::Origin(origin.into()),
                ..Grant::default()
            },
        )]);
        let mut serving = Serving::of(&act(1, "click e1", false), &tabs);
        let _ = answer(
            &env,
            &mut serving,
            &mut BrokerJar::default(),
            false,
            private_req(),
        );
        let seen = env
            .0
            .borrow_mut()
            .pop()
            .unwrap_or_else(|| panic!("no request"));
        assert!(!seen.allow_private);
        assert_eq!(seen.loopback_only, want, "{origin}");
    }
}

/// P-04: the private network is the broker's decision, per tab.
#[test]
fn allow_private_comes_from_the_served_command() {
    let env = Seen::default();
    let mut tabs = std::collections::HashMap::new();
    tabs.insert(1, Grant::default());
    tabs.insert(
        2,
        Grant {
            private: true,
            loopback: Default::default(),
            ..Grant::default()
        },
    );
    let open = || LoadOptions {
        allow_private_network: true,
        ..LoadOptions::default()
    };
    for (op, want) in [
        (act(1, "click e1", false), false),
        (act(2, "click e1", false), true),
        (
            Op::Observe {
                tab: 9,
                full: false,
                detail: None,
                budget: None,
            },
            false,
        ),
        (
            Op::Open {
                url: "http://127.0.0.1/".into(),
                options: open(),
            },
            true,
        ),
        // What a page does while its client is quiet.
        (
            Op::CdpIdle {
                elapsed_ms: 100,
                options: open(),
            },
            true,
        ),
        (
            Op::BidiIdle {
                elapsed_ms: 100,
                options: LoadOptions::default(),
            },
            false,
        ),
    ] {
        let mut serving = Serving::of(&op, &tabs);
        let _ = answer(
            &env,
            &mut serving,
            &mut BrokerJar::default(),
            false,
            private_req(),
        );
        let seen = env
            .0
            .borrow_mut()
            .pop()
            .unwrap_or_else(|| panic!("no request"));
        assert_eq!(seen.allow_private, want, "{op:?}");
        assert!(!seen.loopback_only);
        assert_eq!(
            seen.labels,
            vec!["tool:x".to_string()],
            "secret labels dropped"
        );
    }
}

/// P-04: a secret only for the handle a served type action types, once.
#[test]
fn secrets_only_for_the_typed_handle_once() {
    let env = crate::Secrets::new(Seen::default())
        .with(
            "pw",
            crate::Secret::value("hunter2").origins(["https://a.test"]),
        )
        .with(
            "other",
            crate::Secret::value("x").origins(["https://a.test"]),
        );
    let tabs = std::collections::HashMap::new();
    let ask = |name: &str| EnvCall::Secret {
        name: name.into(),
        origin: "https://a.test".into(),
    };
    let got = |r: EnvReply| match r {
        EnvReply::Secret(r) => r.map_err(|e| e.to_string()),
        other => panic!("{other:?}"),
    };
    for op in [
        Op::Observe {
            tab: 1,
            full: false,
            detail: None,
            budget: None,
        },
        act(1, "click e1", false),
        act(1, "type e3 \"ada\"", false),
    ] {
        let mut serving = Serving::of(&op, &tabs);
        let e = got(answer(
            &env,
            &mut serving,
            &mut BrokerJar::default(),
            false,
            ask("pw"),
        ))
        .unwrap_err();
        assert!(e.contains("not asked for by the agent"), "{op:?}: {e}");
    }
    let mut serving = Serving::of(&act(1, "type e3 secret://pw", false), &tabs);
    assert!(
        got(answer(
            &env,
            &mut serving,
            &mut BrokerJar::default(),
            false,
            ask("other")
        ))
        .is_err(),
        "another name"
    );
    assert_eq!(
        got(answer(
            &env,
            &mut serving,
            &mut BrokerJar::default(),
            false,
            ask("pw")
        ))
        .as_deref(),
        Ok("hunter2")
    );
    assert!(
        got(answer(
            &env,
            &mut serving,
            &mut BrokerJar::default(),
            false,
            ask("pw")
        ))
        .is_err(),
        "once per action"
    );
    let cdp = Op::Cdp {
        message: r#"{"id":1,"method":"Pageon.act","params":{"action":"type e3 secret://pw"}}"#
            .into(),
        options: LoadOptions::default(),
    };
    let structured = Op::Cdp {
        message:
            r#"{"id":1,"method":"Pageon.act","params":{"action":{"Type":["e3","secret://pw"]}}}"#
                .into(),
        options: LoadOptions::default(),
    };
    assert_eq!(Serving::of(&structured, &tabs).secrets, ["pw"]);
    let mut serving = Serving::of(&cdp, &tabs);
    assert!(
        got(answer(
            &env,
            &mut serving,
            &mut BrokerJar::default(),
            false,
            ask("pw")
        ))
        .is_ok()
    );
}

/// P-04: one step per recordable command, described by the broker.
#[test]
fn steps_come_from_the_served_command() {
    let env = pageon_env::Recording::new(Seen::default());
    let tabs = std::collections::HashMap::new();
    let forged = || {
        EnvCall::Step(Box::new(pageon_env::Step {
            action: "click e666 (forged)".into(),
            hash: "0123456789abcdef".into(),
            tab: Some(9),
            closed: vec![9],
            ..pageon_env::Step::default()
        }))
    };
    for op in [
        Op::Observe {
            tab: 1,
            full: false,
            detail: None,
            budget: None,
        },
        act(1, "press Enter", true),
    ] {
        let mut serving = Serving::of(&op, &tabs);
        let _ = answer(
            &env,
            &mut serving,
            &mut BrokerJar::default(),
            false,
            forged(),
        );
    }
    let mut serving = Serving::of(&act(1, "click e5", false), &tabs);
    let _ = answer(
        &env,
        &mut serving,
        &mut BrokerJar::default(),
        false,
        forged(),
    );
    let _ = answer(
        &env,
        &mut serving,
        &mut BrokerJar::default(),
        false,
        forged(),
    );
    let steps = env.log().steps;
    assert_eq!(steps.len(), 1, "{steps:#?}");
    assert_eq!(steps[0].action, "click e5");
    assert_eq!(steps[0].input, serde_json::json!({"Click": "e5"}));
    assert_eq!(
        steps[0].hash, "0123456789abcdef",
        "what it observed is kept"
    );
    // SR-001 (221): the tab is the one that the broker asked.
    let mut serving = Serving::of(&act(1, "press Enter", false), &tabs);
    serving.tab = Some(0);
    let _ = answer(
        &env,
        &mut serving,
        &mut BrokerJar::default(),
        false,
        forged(),
    );
    let step = env.log().steps.pop().unwrap();
    assert_eq!((step.tab, step.closed), (Some(0), vec![]));
}

/// An environment answering every request with cookies, keeping the requests.
#[derive(Default)]
struct Sets(RefCell<Vec<pageon_env::Request>>);

impl Env for Sets {
    fn fetch(
        &self,
        req: &pageon_env::Request,
    ) -> Result<pageon_env::Response, pageon_env::NetError> {
        self.0.borrow_mut().push(req.clone());
        Ok(pageon_env::Response {
            status: 200,
            headers: vec![
                (
                    "set-cookie".into(),
                    "sid=s3cr3t; Path=/; HttpOnly; Secure".into(),
                ),
                ("set-cookie".into(), "theme=dark; Path=/".into()),
            ],
            body: Vec::new(),
            cache: Default::default(),
        })
    }
    fn now_ms(&self) -> Result<u64, pageon_env::NetError> {
        Ok(1_000)
    }
    fn random_u64(&self) -> Result<u64, pageon_env::NetError> {
        Ok(0)
    }
}

/// P-04: an HttpOnly cookie never reaches the content process, and goes along
/// with later requests that carry cookies.
#[test]
fn http_only_cookies_stay_in_the_broker() {
    let env = Sets::default();
    let mut jar = BrokerJar::default();
    let mut serving = Serving::default();
    let scope = pageon_env::CookieScope {
        top_site: "https://a.test".into(),
        same_site: true,
        top_level_safe_nav: true,
    };
    let req = |cookie: Option<&str>, scope: Option<pageon_env::CookieScope>| {
        let mut r = pageon_env::Request::get("https://a.test/account");
        if let Some(c) = cookie {
            r.headers.push(("cookie".into(), c.into()));
        }
        r.cookie_scope = scope;
        EnvCall::Fetch(Box::new(r))
    };
    let _ = answer(&env, &mut serving, &mut jar, false, EnvCall::Now);
    let reply = answer(
        &env,
        &mut serving,
        &mut jar,
        false,
        req(None, Some(scope.clone())),
    );
    let EnvReply::Fetch(Ok(resp)) = reply else {
        panic!("{reply:?}")
    };
    let text = format!("{:?}", resp.headers);
    assert!(
        !text.contains("s3cr3t") && text.contains("theme=dark"),
        "{text}"
    );
    // The next request with cookies carries the broker's sid after the page's own.
    let _ = answer(
        &env,
        &mut serving,
        &mut jar,
        false,
        req(Some("theme=dark"), Some(scope)),
    );
    let sent = env
        .0
        .borrow()
        .last()
        .cloned()
        .unwrap_or_else(|| panic!("no request"));
    let cookie = sent
        .headers
        .iter()
        .find(|(k, _)| k == "cookie")
        .map(|(_, v)| v.clone());
    assert_eq!(cookie.as_deref(), Some("theme=dark; sid=s3cr3t"));
    // A request without cookies (credentials omitted) gets none, and the content process does
    // not frame messages.
    let mut bare = pageon_env::Request::get("https://a.test/account");
    for (k, v) in [
        ("Transfer-Encoding", "chunked"),
        ("host", "b.test"),
        ("accept", "*/*"),
    ] {
        bare.headers.push((k.into(), v.into()));
    }
    let bare = EnvCall::Fetch(Box::new(bare));
    let _ = answer(&env, &mut serving, &mut jar, false, bare);
    let sent = env
        .0
        .borrow()
        .last()
        .cloned()
        .unwrap_or_else(|| panic!("no request"));
    assert_eq!(sent.headers, [("accept".to_string(), "*/*".to_string())]);
}

/// A readable cookie of one site does not let a script of another send its own in place of an
/// `HttpOnly` one.
#[test]
fn a_cookie_is_known_for_its_site_only() {
    let mut jar = BrokerJar::default();
    let scope = |site: &str| pageon_env::CookieScope {
        top_site: site.into(),
        same_site: true,
        top_level_safe_nav: true,
    };
    let mut set = |site: &str, cookie: &str| {
        let url = url::Url::parse(site).unwrap_or_else(|e| panic!("{e}"));
        let mut headers = vec![("set-cookie".to_string(), cookie.to_string())];
        jar.take(&mut headers, &url, Some(&scope(site)));
        headers.len()
    };
    assert_eq!(set("https://b.test", "sid=open; Path=/"), 1);
    assert_eq!(set("https://a.test", "sid=s3cr3t; Path=/; HttpOnly"), 0);
    for (site, expected) in [
        ("https://a.test", "sid=s3cr3t"),
        ("https://b.test", "sid=forged"),
    ] {
        let url = url::Url::parse(site).unwrap_or_else(|e| panic!("{e}"));
        let mut r = pageon_env::Request::get(site);
        r.headers.push(("cookie".into(), "sid=forged".into()));
        jar.attach(&mut r, &url, &scope(site));
        assert_eq!(r.headers, [("cookie".to_string(), expected.to_string())]);
    }
}

/// Neither jar shadows the other: the later cookie of a name, domain and path is the one
/// sent, a script's cookie does not stand beside the server's, and paths count.
#[test]
fn two_jars_answer_as_one() {
    let url = url::Url::parse("https://a.test/account/x").unwrap();
    let scope = pageon_env::CookieScope {
        top_site: "https://a.test".into(),
        same_site: true,
        top_level_safe_nav: true,
    };
    let set = |jar: &mut BrokerJar, line: &str, sc: Option<&pageon_env::CookieScope>| {
        let mut r = pageon_env::Response {
            status: 200,
            headers: vec![("set-cookie".into(), line.into())],
            body: Vec::new(),
            cache: pageon_env::CacheUse::Network,
        };
        jar.take(&mut r.headers, &url, sc);
        r.headers.pop().map(|(_, v)| v)
    };
    let sent = |jar: &BrokerJar, own: &str| {
        let mut r = pageon_env::Request::get(url.as_str());
        r.headers.push(("cookie".into(), own.into()));
        jar.attach(&mut r, &url, &scope);
        r.headers.pop().map(|(_, v)| v).unwrap_or_default()
    };
    let mut jar = BrokerJar::default();
    assert_eq!(set(&mut jar, "sid=S; Path=/; HttpOnly", Some(&scope)), None);
    // A script's `sid` is not sent beside it.
    assert_eq!(sent(&jar, "sid=fake; theme=dark"), "theme=dark; sid=S");
    // With a value the attribute counts too, here as in the page's jar.
    assert_eq!(
        set(&mut jar, "sid=S; Path=/; HttpOnly=true", Some(&scope)),
        None
    );
    // Another path's cookie, or one answered without credentials, replaces nothing.
    assert!(set(&mut jar, "sid=P; Path=/account", Some(&scope)).is_some());
    assert!(set(&mut jar, "sid=N; Path=/", None).is_some());
    assert_eq!(sent(&jar, "sid=P"), "sid=P; sid=S");
    // The same cookie without HttpOnly replaces the broker's.
    assert!(set(&mut jar, "sid=O; Path=/", Some(&scope)).is_some());
    assert_eq!(sent(&jar, "sid=O"), "sid=O");
    // And back: the content process is told to drop its own, without the value.
    let told = set(&mut jar, "sid=T0P; Path=/; Secure; HttpOnly", Some(&scope)).unwrap();
    assert_eq!(told, "sid=; Path=/; Secure; Max-Age=0");
    assert_eq!(sent(&jar, ""), "sid=T0P");
}

#[test]
fn an_http_only_cookie_set_over_bidi_is_not_told() {
    let set = |http_only: bool| {
        let m = serde_json::json!({"id": 1, "method": "storage.setCookie", "params": {"cookie":
            {"name": "sid", "value": {"type": "string", "value": "S3"}, "domain": "a.test",
             "httpOnly": http_only}}});
        keep_http_only(&m.to_string(), &m, 1_000)
    };
    let (told, kept) = set(true);
    assert!(!told.contains("S3"), "{told}");
    assert_eq!(kept.map(|c| c.value).as_deref(), Some("S3"));
    let (told, kept) = set(false);
    assert!(told.contains("S3") && kept.is_none(), "{told}");
}

/// A content process asks for the disk in every way it can send a request: the broker
/// refuses, unless the operator allowed files.
#[test]
fn no_request_reads_the_disk_unasked() {
    use pageon_env::{Request, StreamCall, StreamKind};
    let ask = |grant: Grant| {
        let env = Seen::default();
        let mut serving = Serving {
            grant,
            ..Serving::default()
        };
        for url in [
            "file:///etc/passwd",
            "FILE:///etc/passwd",
            " file:/etc/passwd",
            "fi\nle:///etc/passwd",
        ] {
            let get = || Request::get(url);
            for call in [
                EnvCall::Fetch(Box::new(get())),
                EnvCall::FetchAll(vec![get()]),
                EnvCall::Begin {
                    req: Box::new(get()),
                    now: 0,
                },
                EnvCall::Preconnect(Box::new(get())),
                EnvCall::Stream(Box::new(StreamCall::Open {
                    req: get(),
                    kind: StreamKind::EventSource,
                })),
            ] {
                let _ = answer(&env, &mut serving, &mut BrokerJar::default(), false, call);
            }
        }
        env.0.into_inner().len()
    };
    assert_eq!(ask(Grant::default()), 0);
    let allowed = LoadOptions {
        allow_files: true,
        ..LoadOptions::default()
    };
    assert!(ask(Grant::of(&allowed)) > 0);
}

/// [`Sets`] that sends nothing until asked for what arrived.
#[derive(Default)]
struct Later(
    Sets,
    RefCell<Vec<(u64, pageon_env::Request)>>,
    RefCell<Vec<u64>>,
);

impl Env for Later {
    fn fetch(
        &self,
        req: &pageon_env::Request,
    ) -> Result<pageon_env::Response, pageon_env::NetError> {
        self.0.fetch(req)
    }
    fn begin(&self, req: &pageon_env::Request, _: u64) -> Option<pageon_env::Begun> {
        let t = pageon_env::next_ticket();
        self.1.borrow_mut().push((t, req.clone()));
        Some(pageon_env::Begun::Ticket(t))
    }
    fn hurry(&self, tickets: &[u64]) {
        self.2.borrow_mut().extend(tickets);
    }
    fn arrivals(&self, _: u64, _: u64) -> pageon_env::Arrivals {
        let answers = self
            .1
            .borrow_mut()
            .drain(..)
            .map(|(t, r)| (t, self.0.fetch(&r)))
            .collect();
        pageon_env::Arrivals {
            answers,
            waited_ms: 0,
        }
    }
    fn now_ms(&self) -> Result<u64, pageon_env::NetError> {
        Ok(1_000)
    }
    fn random_u64(&self) -> Result<u64, pageon_env::NetError> {
        Ok(0)
    }
}

/// A read the content process begins is prepared as a `Fetch` (the command's word on the
/// private network, no `secret:` labels), its HttpOnly cookie stays in the broker, and
/// writes, lookaheads and unknown tickets get nothing.
#[test]
fn begun_reads_are_prepared_by_the_broker_and_keep_cookies_in_it() {
    let env = Later::default();
    let mut jar = BrokerJar::default();
    let mut serving = Serving::default();
    let scope = pageon_env::CookieScope {
        top_site: "https://a.test".into(),
        same_site: true,
        top_level_safe_nav: true,
    };
    let begin = |method: &str, url: &str, scope: Option<pageon_env::CookieScope>| {
        let mut r = pageon_env::Request::get(url);
        r.method = method.into();
        r.allow_private = true;
        r.labels.push("secret:pin".into());
        r.cookie_scope = scope;
        EnvCall::Begin {
            req: Box::new(r),
            now: 0,
        }
    };
    let _ = answer(&env, &mut serving, &mut jar, false, EnvCall::Now);
    let reply = answer(
        &env,
        &mut serving,
        &mut jar,
        false,
        begin("GET", "https://a.test/account", Some(scope.clone())),
    );
    assert!(
        matches!(reply, EnvReply::Begun(Some(pageon_env::Begun::Ticket(_)))),
        "{reply:?}"
    );
    // Only what this content process began can be hurried, and not by a lookahead.
    let own = env.1.borrow()[0].0;
    for (branch, asked, told) in [
        (false, vec![own + 1, u64::MAX], vec![]),
        (true, vec![own], vec![]),
        (false, vec![own + 1, own], vec![own]),
    ] {
        let call = EnvCall::Hurry(asked);
        let _ = answer(&env, &mut serving, &mut jar, branch, call);
        assert_eq!(env.2.take(), told);
    }
    let sent = env.1.borrow()[0].1.clone();
    assert!(
        !sent.allow_private,
        "the page cannot grant itself the private network"
    );
    assert!(!sent.labels.iter().any(|l| l.starts_with("secret:")));
    let reply = answer(
        &env,
        &mut serving,
        &mut jar,
        false,
        EnvCall::Arrivals { now: 0, wait_ms: 0 },
    );
    let EnvReply::Arrivals(a) = reply else {
        panic!("{reply:?}")
    };
    let text = format!("{:?}", a.answers);
    assert!(
        !text.contains("s3cr3t") && text.contains("theme=dark"),
        "{text}"
    );
    // The broker's sid goes along with the next request with cookies.
    let _ = answer(
        &env,
        &mut serving,
        &mut jar,
        false,
        EnvCall::Fetch(Box::new({
            let mut r = pageon_env::Request::get("https://a.test/next");
            r.headers.push(("cookie".into(), "theme=dark".into()));
            r.cookie_scope = Some(scope.clone());
            r
        })),
    );
    let last = env.0.0.borrow().last().cloned();
    let cookie = last.and_then(|r| {
        r.headers
            .iter()
            .find(|(k, _)| k == "cookie")
            .map(|(_, v)| v.clone())
    });
    assert_eq!(cookie.as_deref(), Some("theme=dark; sid=s3cr3t"));
    // A lookahead begins nothing, read or write: it decides each request on its own.
    for method in ["POST", "GET"] {
        let reply = answer(
            &env,
            &mut serving,
            &mut jar,
            true,
            begin(method, "https://a.test/x", None),
        );
        assert!(matches!(reply, EnvReply::Begun(None)), "{reply:?}");
    }
    // An answer for a ticket the broker did not hand out is dropped.
    env.1
        .borrow_mut()
        .push((u64::MAX, pageon_env::Request::get("https://a.test/other")));
    let reply = answer(
        &env,
        &mut serving,
        &mut jar,
        false,
        EnvCall::Arrivals { now: 0, wait_ms: 0 },
    );
    assert!(
        matches!(&reply, EnvReply::Arrivals(a) if a.answers.is_empty()),
        "{reply:?}"
    );
    // One that came is not open any more.
    let call = EnvCall::Hurry(vec![own]);
    let _ = answer(&env, &mut serving, &mut jar, false, call);
    assert!(env.2.borrow().is_empty());
}

/// A staged file only for the upload action naming it, once.
#[test]
fn files_only_for_the_upload_once() {
    let path = std::env::temp_dir().join(format!("pageon-sb-file-{}.txt", std::process::id()));
    std::fs::write(&path, b"cv").unwrap_or_else(|e| panic!("{e}"));
    let env = crate::Files::new(Seen::default()).with("cv", &path, ["https://a.test"]);
    let tabs = std::collections::HashMap::new();
    let ask = || EnvCall::File {
        name: "cv".into(),
        origin: "https://a.test".into(),
    };
    let ok = |r: EnvReply| matches!(r, EnvReply::File(Ok(_)));
    let mut jar = BrokerJar::default();
    for op in [act(1, "click e1", false), act(1, "type e3 cv", false)] {
        let mut serving = Serving::of(&op, &tabs);
        assert!(
            !ok(answer(&env, &mut serving, &mut jar, false, ask())),
            "{op:?}"
        );
    }
    let mut serving = Serving::of(&act(1, "upload e7 cv", false), &tabs);
    assert!(ok(answer(&env, &mut serving, &mut jar, false, ask())));
    assert!(
        !ok(answer(&env, &mut serving, &mut jar, false, ask())),
        "once per action"
    );
    let cdp = Op::Cdp {
        message: format!(
            r#"{{"id":1,"method":"DOM.setFileInputFiles","params":{{"files":[{:?}],"nodeId":3}}}}"#,
            path.to_string_lossy()
        ),
        options: LoadOptions::default(),
    };
    let mut serving = Serving::of(&cdp, &tabs);
    let by_path = EnvCall::File {
        name: path.to_string_lossy().into_owned(),
        origin: "https://a.test".into(),
    };
    assert!(
        ok(answer(&env, &mut serving, &mut jar, false, by_path)),
        "a staged path"
    );
    let _ = std::fs::remove_file(&path);
}
