//! HTTPS-Upgrades, as Chrome: a navigation to `http:` tries `https:` first and falls back to
//! `http:` when that cannot connect or redirects back. Addresses, `localhost`, reserved names
//! and other ports load as they are.

use std::cell::RefCell;

use pageon_env::{Env, NetError, Request, Response};
use pageon_net::{FetchRequest, Net};
use url::Url;

/// Answers by URL and remembers what was asked.
#[derive(Default)]
struct Site(RefCell<Vec<String>>);

impl Env for Site {
    fn fetch(&self, req: &Request) -> Result<Response, NetError> {
        self.0.borrow_mut().push(req.url.clone());
        let ok = |status: u16, headers: Vec<(String, String)>| {
            Ok(Response {
                status,
                headers,
                body: b"page".to_vec(),
                cache: pageon_env::CacheUse::Network,
            })
        };
        match req.url.as_str() {
            "https://secure.com/" | "http://plain.com/" | "http://down.com/" => ok(200, vec![]),
            "https://down.com/" => ok(301, vec![("location".into(), "http://down.com/".into())]),
            u if u.starts_with("http://") => ok(200, vec![]),
            _ => Err(NetError::Network("connection refused".into())),
        }
    }
    fn now_ms(&self) -> Result<u64, NetError> {
        Ok(0)
    }
    fn random_u64(&self) -> Result<u64, NetError> {
        Ok(4)
    }
}

fn open(url: &str) -> (String, Vec<String>) {
    let site = Site::default();
    let mut net = Net::default();
    net.allow_private = true;
    let req = FetchRequest::navigate(Url::parse(url).unwrap_or_else(|e| panic!("{e}")));
    let f = net
        .fetch(&site, req, 0)
        .unwrap_or_else(|e| panic!("{url}: {e}"));
    (f.url.to_string(), site.0.into_inner())
}

#[test]
fn http_navigations_try_https_first() {
    assert_eq!(
        open("http://secure.com/"),
        (
            "https://secure.com/".into(),
            vec!["https://secure.com/".into()]
        )
    );
}

#[test]
fn a_failed_upgrade_falls_back_to_http() {
    let (url, asked) = open("http://plain.com/");
    assert_eq!(url, "http://plain.com/");
    assert_eq!(asked, ["https://plain.com/", "http://plain.com/"]);
    // The site sends https: back to http: it loads over http:, no redirect loop.
    let (url, asked) = open("http://down.com/");
    assert_eq!(url, "http://down.com/");
    assert_eq!(asked, ["https://down.com/", "http://down.com/"]);
}

#[test]
fn local_names_addresses_and_other_ports_are_not_upgraded() {
    for u in [
        "http://127.0.0.1/",
        "http://93.184.216.34/",
        "http://localhost/",
        "http://printer.local/",
        "http://app.test/",
        "http://intranet/",
        "http://secure.com:8080/",
    ] {
        assert_eq!(open(u), (u.to_string(), vec![u.to_string()]), "{u}");
    }
}

/// A form sent to `http:` goes there once: a write whose https try failed may have arrived.
#[test]
fn a_write_is_never_sent_twice() {
    let site = Site::default();
    let mut net = Net::default();
    net.allow_private = true;
    let url = Url::parse("http://plain.com/order").unwrap_or_else(|e| panic!("{e}"));
    let mut req = FetchRequest::navigate(url);
    req.method = "POST".into();
    let _ = net.fetch(&site, req, 0);
    assert_eq!(site.0.into_inner(), ["http://plain.com/order"]);
}
