//! Redirects as Fetch follows them: what a page proves itself with stays with the origin it
//! named, and another origin's redirect must allow the page.

use std::cell::RefCell;

use pageon_env::{Env, NetError, Request, Response};
use pageon_net::{Client, Credentials, Dest, FetchRequest, Mode, Net};
use url::Url;

/// `/go` redirects to another origin, with or without the CORS header.
struct Site {
    allow: bool,
    seen: RefCell<Vec<Request>>,
}

impl Env for Site {
    fn fetch(&self, req: &Request) -> Result<Response, NetError> {
        self.seen.borrow_mut().push(req.clone());
        let mut headers = Vec::new();
        if req.url.contains("//b.test") && self.allow || req.url.contains("//c.test") {
            headers.push(("access-control-allow-origin".into(), "*".into()));
            headers.push((
                "access-control-allow-headers".into(),
                "*, authorization".into(),
            ));
        }
        let status = if req.method != "OPTIONS" && req.url.ends_with("/go") {
            let to = if req.url.contains("//a.test") {
                "b"
            } else {
                "c"
            };
            headers.push(("location".into(), format!("https://{to}.test/data")));
            302
        } else {
            200
        };
        Ok(Response {
            status,
            headers,
            body: Vec::new(),
            cache: pageon_env::CacheUse::Network,
        })
    }
    fn now_ms(&self) -> Result<u64, NetError> {
        Ok(0)
    }
    fn random_u64(&self) -> Result<u64, NetError> {
        Ok(4)
    }
}

fn get(from: &str, allow: bool, auth: bool) -> (Result<(), String>, Vec<Request>) {
    let site = Site {
        allow,
        seen: RefCell::default(),
    };
    let page = Url::parse("https://a.test/").unwrap_or_else(|e| panic!("{e}"));
    let url = Url::parse(from).unwrap_or_else(|e| panic!("{e}"));
    let mut req = FetchRequest::subresource(url, Dest::Fetch, Client::top(&page));
    req.mode = Mode::Cors;
    req.credentials = Credentials::SameOrigin;
    if auth {
        req.headers
            .push(("Authorization".into(), "Bearer s3cr3t".into()));
    }
    let ok = Net::default()
        .fetch(&site, req, 0)
        .map(|_| ())
        .map_err(|e| e.to_string());
    (ok, site.seen.into_inner())
}

#[test]
fn authorization_stays_with_the_origin_it_was_for() {
    let (ok, seen) = get("https://a.test/go", true, true);
    assert_eq!(ok, Ok(()));
    let sent: Vec<bool> = seen
        .iter()
        .map(|r| {
            r.headers
                .iter()
                .any(|(k, _)| k.eq_ignore_ascii_case("authorization"))
        })
        .collect();
    assert_eq!(sent, [true, false], "{seen:#?}");
}

#[test]
fn another_origins_redirect_must_allow_the_page() {
    let (ok, seen) = get("https://b.test/go", false, false);
    assert!(ok.is_err());
    assert_eq!(seen.len(), 1, "not followed: {seen:#?}");
    assert_eq!(get("https://b.test/go", true, false).0, Ok(()));
}
