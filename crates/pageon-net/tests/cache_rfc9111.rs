//! The HTTP cache against RFC 9111: what is stored, when it is reused, validated, served stale
//! or dropped, and that it never crosses top-level sites. Each case drives `Net::fetch` against
//! a scripted network that records what was actually sent.

use std::cell::RefCell;

use pageon_env::{Env, NetError, Request, Response};
use pageon_net::{Client, Dest, FetchRequest, Net};
use url::Url;

/// 2026-01-01 00:00:00 UTC.
const T0: u64 = 1_767_225_600_000;
const SEC: u64 = 1000;

/// Answers with scripted responses in order and records every request it was sent.
#[derive(Default)]
struct Script {
    replies: RefCell<Vec<Response>>,
    sent: RefCell<Vec<Request>>,
}

impl Script {
    fn reply(&self, status: u16, headers: &[(&str, &str)], body: &str) {
        self.replies.borrow_mut().push(Response {
            status,
            headers: headers
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect(),
            body: body.as_bytes().to_vec(),
            cache: Default::default(),
        });
    }

    fn sent(&self) -> usize {
        self.sent.borrow().len()
    }

    fn last_header(&self, name: &str) -> Option<String> {
        let sent = self.sent.borrow();
        let req = sent.last()?;
        req.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.clone())
    }
}

impl Env for Script {
    fn fetch(&self, req: &Request) -> Result<Response, NetError> {
        self.sent.borrow_mut().push(req.clone());
        let mut replies = self.replies.borrow_mut();
        if replies.is_empty() {
            return Err(NetError::Network("no scripted reply".into()));
        }
        Ok(replies.remove(0))
    }
    fn now_ms(&self) -> Result<u64, NetError> {
        Ok(T0)
    }
    fn random_u64(&self) -> Result<u64, NetError> {
        Ok(4)
    }
}

const URL: &str = "https://a.test/app.js";

fn client(top: &str) -> Client {
    Client {
        frame_id: 0,
        generation: 1,
        url: Url::parse(&format!("{top}/")).unwrap(),
        top_site: top.into(),
        same_site_ancestors: true,
        top_origin: top.into(),
        tools: false,
        made_at: None,
        sandbox: None,
        policies: pageon_net::csp::Policies::default(),
        ancestors: Vec::new(),
        referrer: "".into(),
    }
}

fn script_req(top: &str) -> FetchRequest {
    FetchRequest::subresource(Url::parse(URL).unwrap(), Dest::Script, client(top))
}

/// Fetches `URL` as a script of `https://a.test` at `now`; returns the body.
fn get(net: &mut Net, env: &Script, now: u64) -> String {
    get_with(net, env, script_req("https://a.test"), now)
}

fn get_with(net: &mut Net, env: &Script, req: FetchRequest, now: u64) -> String {
    let f = net.fetch(env, req, now).unwrap_or_else(|e| panic!("{e}"));
    String::from_utf8(f.body).unwrap()
}

fn last_log(net: &mut Net) -> (bool, bool, Option<u16>) {
    let log = net.take_log();
    let e = log.last().unwrap();
    (e.from_cache, e.revalidated, e.status)
}

#[test]
fn fresh_responses_are_reused_without_a_request() {
    let (mut net, env) = (Net::default(), Script::default());
    env.reply(200, &[("cache-control", "max-age=60")], "v1");
    assert_eq!(get(&mut net, &env, T0), "v1");
    assert_eq!(get(&mut net, &env, T0 + 59 * SEC), "v1");
    assert_eq!(env.sent(), 1);
    assert_eq!(last_log(&mut net), (true, false, Some(200)));
}

#[test]
fn stale_responses_are_validated_and_a_304_refreshes_them() {
    let (mut net, env) = (Net::default(), Script::default());
    env.reply(
        200,
        &[("cache-control", "max-age=10"), ("etag", "\"a\"")],
        "v1",
    );
    env.reply(304, &[("cache-control", "max-age=100"), ("x-new", "1")], "");
    get(&mut net, &env, T0);
    assert_eq!(get(&mut net, &env, T0 + 11 * SEC), "v1");
    assert_eq!(env.last_header("if-none-match").as_deref(), Some("\"a\""));
    assert_eq!(last_log(&mut net), (false, true, Some(200)));
    // The 304's freshness applies now.
    assert_eq!(get(&mut net, &env, T0 + 100 * SEC), "v1");
    assert_eq!(env.sent(), 2);
}

#[test]
fn a_changed_resource_replaces_the_stored_one() {
    let (mut net, env) = (Net::default(), Script::default());
    env.reply(
        200,
        &[("cache-control", "max-age=10"), ("etag", "\"a\"")],
        "v1",
    );
    env.reply(
        200,
        &[("cache-control", "max-age=10"), ("etag", "\"b\"")],
        "v2",
    );
    get(&mut net, &env, T0);
    assert_eq!(get(&mut net, &env, T0 + 11 * SEC), "v2");
    assert_eq!(get(&mut net, &env, T0 + 12 * SEC), "v2");
    assert_eq!(env.sent(), 2);
}

#[test]
fn no_store_is_never_kept_and_no_cache_always_validates() {
    let (mut net, env) = (Net::default(), Script::default());
    env.reply(200, &[("cache-control", "no-store, max-age=60")], "a");
    env.reply(
        200,
        &[("cache-control", "no-cache"), ("etag", "\"n\"")],
        "b",
    );
    env.reply(304, &[], "");
    get(&mut net, &env, T0);
    assert_eq!(get(&mut net, &env, T0 + SEC), "b");
    assert_eq!(env.last_header("if-none-match"), None);
    assert_eq!(get(&mut net, &env, T0 + 2 * SEC), "b");
    assert_eq!(env.last_header("if-none-match").as_deref(), Some("\"n\""));
    assert_eq!(env.sent(), 3);
}

#[test]
fn expires_and_heuristic_freshness() {
    let (mut net, env) = (Net::default(), Script::default());
    // Expires one minute after Date.
    env.reply(
        200,
        &[
            ("date", "Thu, 01 Jan 2026 00:00:00 GMT"),
            ("expires", "Thu, 01 Jan 2026 00:01:00 GMT"),
        ],
        "e",
    );
    get(&mut net, &env, T0);
    get(&mut net, &env, T0 + 59 * SEC);
    assert_eq!(env.sent(), 1);
    // Last-Modified ten days before Date: fresh for a tenth of that, one day.
    let (mut net, env) = (Net::default(), Script::default());
    env.reply(
        200,
        &[
            ("date", "Thu, 01 Jan 2026 00:00:00 GMT"),
            ("last-modified", "Mon, 22 Dec 2025 00:00:00 GMT"),
        ],
        "h",
    );
    env.reply(304, &[], "");
    get(&mut net, &env, T0);
    get(&mut net, &env, T0 + 86_399 * SEC);
    assert_eq!(env.sent(), 1);
    get(&mut net, &env, T0 + 86_401 * SEC);
    assert_eq!(
        env.last_header("if-modified-since").as_deref(),
        Some("Mon, 22 Dec 2025 00:00:00 GMT")
    );
}

#[test]
fn an_age_header_counts_against_freshness() {
    let (mut net, env) = (Net::default(), Script::default());
    env.reply(200, &[("cache-control", "max-age=60"), ("age", "50")], "a");
    env.reply(200, &[("cache-control", "max-age=60")], "b");
    get(&mut net, &env, T0);
    assert_eq!(get(&mut net, &env, T0 + 11 * SEC), "b");
}

#[test]
fn stale_while_revalidate_serves_stale_once() {
    let (mut net, env) = (Net::default(), Script::default());
    env.reply(
        200,
        &[
            ("cache-control", "max-age=10, stale-while-revalidate=60"),
            ("etag", "\"s\""),
        ],
        "old",
    );
    env.reply(304, &[], "");
    get(&mut net, &env, T0);
    assert_eq!(get(&mut net, &env, T0 + 20 * SEC), "old");
    assert_eq!(env.sent(), 1, "served stale without a request");
    get(&mut net, &env, T0 + 21 * SEC);
    assert_eq!(env.sent(), 2, "the next use validates");
}

#[test]
fn vary_matches_the_request_headers() {
    let (mut net, env) = (Net::default(), Script::default());
    env.reply(
        200,
        &[("cache-control", "max-age=60"), ("vary", "X-Variant")],
        "a",
    );
    env.reply(
        200,
        &[("cache-control", "max-age=60"), ("vary", "X-Variant")],
        "b",
    );
    let with = |v: &str| {
        let mut r = script_req("https://a.test");
        r.headers.push(("x-variant".into(), v.into()));
        r
    };
    assert_eq!(get_with(&mut net, &env, with("1"), T0), "a");
    assert_eq!(get_with(&mut net, &env, with("2"), T0), "b");
    assert_eq!(get_with(&mut net, &env, with("1"), T0), "a");
    assert_eq!(get_with(&mut net, &env, with("2"), T0), "b");
    assert_eq!(env.sent(), 2);
    // Vary: * is never reused.
    let (mut net, env) = (Net::default(), Script::default());
    env.reply(200, &[("cache-control", "max-age=60"), ("vary", "*")], "x");
    env.reply(200, &[("cache-control", "max-age=60"), ("vary", "*")], "y");
    get(&mut net, &env, T0);
    assert_eq!(get(&mut net, &env, T0), "y");
}

#[test]
fn top_level_sites_never_share_entries() {
    let (mut net, env) = (Net::default(), Script::default());
    env.reply(200, &[("cache-control", "max-age=60")], "for a");
    env.reply(200, &[("cache-control", "max-age=60")], "for b");
    assert_eq!(get(&mut net, &env, T0), "for a");
    let other = script_req("https://b.test");
    assert_eq!(get_with(&mut net, &env, other, T0), "for b");
    assert_eq!(env.sent(), 2);
}

#[test]
fn a_successful_unsafe_method_invalidates_its_url() {
    let (mut net, env) = (Net::default(), Script::default());
    env.reply(200, &[("cache-control", "max-age=60")], "v1");
    env.reply(204, &[], "");
    env.reply(200, &[("cache-control", "max-age=60")], "v2");
    get(&mut net, &env, T0);
    let mut post = script_req("https://a.test");
    post.method = "POST".into();
    post.dest = Dest::Fetch;
    net.fetch(&env, post, T0).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(get(&mut net, &env, T0 + SEC), "v2");
}

#[test]
fn request_directives_and_own_validators_bypass_reuse() {
    let (mut net, env) = (Net::default(), Script::default());
    env.reply(
        200,
        &[("cache-control", "max-age=60"), ("etag", "\"r\"")],
        "a",
    );
    env.reply(304, &[], "");
    env.reply(200, &[("cache-control", "max-age=60")], "own");
    get(&mut net, &env, T0);
    let mut no_cache = script_req("https://a.test");
    no_cache
        .headers
        .push(("cache-control".into(), "no-cache".into()));
    assert_eq!(get_with(&mut net, &env, no_cache, T0), "a");
    assert_eq!(env.last_header("if-none-match").as_deref(), Some("\"r\""));
    // A page's own conditional request goes to the network as written.
    let mut own = script_req("https://a.test");
    own.headers.push(("if-none-match".into(), "\"x\"".into()));
    assert_eq!(get_with(&mut net, &env, own, T0), "own");
    assert_eq!(env.last_header("if-none-match").as_deref(), Some("\"x\""));
}

#[test]
fn errors_without_freshness_are_not_kept() {
    let (mut net, env) = (Net::default(), Script::default());
    env.reply(500, &[], "down");
    env.reply(200, &[], "up");
    get(&mut net, &env, T0);
    assert_eq!(get(&mut net, &env, T0), "up");
}

#[test]
fn frames_of_another_site_get_their_own_entries() {
    let (mut net, env) = (Net::default(), Script::default());
    env.reply(200, &[("cache-control", "max-age=60")], "for a");
    env.reply(200, &[("cache-control", "max-age=60")], "for the frame");
    assert_eq!(get(&mut net, &env, T0), "for a");
    // A frame of b.test inside a.test: same top-level site, another frame site.
    let mut frame = client("https://a.test");
    frame.url = Url::parse("https://b.test/embed").unwrap();
    let req = FetchRequest::subresource(Url::parse(URL).unwrap(), Dest::Script, frame);
    assert_eq!(get_with(&mut net, &env, req, T0), "for the frame");
    assert_eq!(env.sent(), 2);
    // A same-site frame shares the top document's entry.
    let mut same = client("https://a.test");
    same.url = Url::parse("https://www.a.test/other").unwrap();
    let req = FetchRequest::subresource(Url::parse(URL).unwrap(), Dest::Script, same);
    assert_eq!(get_with(&mut net, &env, req, T0), "for a");
    assert_eq!(env.sent(), 2);
}

#[test]
fn a_navigation_another_site_started_gets_its_own_entry() {
    let page = Url::parse("https://a.test/account").unwrap();
    let (mut net, env) = (Net::default(), Script::default());
    env.reply(200, &[("cache-control", "max-age=60")], "typed");
    env.reply(200, &[("cache-control", "max-age=60")], "from b");
    assert_eq!(
        get_with(&mut net, &env, FetchRequest::navigate(page.clone()), T0),
        "typed"
    );
    // b.test sends the top level to a.test: it cannot learn what a.test loaded by timing.
    let mut from_b = FetchRequest::navigate(page.clone());
    from_b.client = Some(client("https://b.test"));
    assert_eq!(get_with(&mut net, &env, from_b, T0), "from b");
    // A link on a.test itself reuses the typed navigation's entry.
    let mut from_a = FetchRequest::navigate(page);
    from_a.client = Some(client("https://a.test"));
    assert_eq!(get_with(&mut net, &env, from_a, T0), "typed");
    assert_eq!(env.sent(), 2);
    // The broker sees the same partition (its state-directory cache keys on it).
    let sent = env.sent.borrow();
    assert!(sent[1].source.cross_site_nav, "{:?}", sent[1].source);
    assert_eq!(sent[1].source.frame_site, "https://a.test");
}

#[test]
fn no_vary_search_reuses_a_response_for_an_equivalent_url() {
    let (mut net, env) = (Net::default(), Script::default());
    let at = |url: &str| {
        FetchRequest::subresource(
            Url::parse(url).unwrap(),
            Dest::Script,
            client("https://a.test"),
        )
    };
    env.reply(
        200,
        &[
            ("cache-control", "max-age=60"),
            ("no-vary-search", r#"key-order, params=("utm_source")"#),
        ],
        "v1",
    );
    env.reply(200, &[("cache-control", "max-age=60")], "other");
    let first = "https://a.test/app.js?v=1&utm_source=mail";
    assert_eq!(get_with(&mut net, &env, at(first), T0), "v1");
    // Another tracking value, another order: served from the cache.
    let same = "https://a.test/app.js?utm_source=feed&v=1";
    assert_eq!(get_with(&mut net, &env, at(same), T0 + SEC), "v1");
    assert_eq!(last_log(&mut net), (true, false, Some(200)));
    assert_eq!(env.sent(), 1);
    // A parameter it varies on goes to the network.
    let other = "https://a.test/app.js?v=2";
    assert_eq!(get_with(&mut net, &env, at(other), T0 + SEC), "other");
    assert_eq!(env.sent(), 2);
}
