//! Preconnect hints: at most `MAX_PRECONNECTS` distinct origins per document, never the
//! document's own, never one a fetch would refuse, and in the connection partition of the
//! page's later requests.

use std::cell::RefCell;

use pageon_env::{Env, NetError, Request, Response};
use pageon_net::{Client, MAX_PRECONNECTS, Net};
use url::Url;

#[derive(Default)]
struct Spy(RefCell<Vec<Request>>);

impl Env for Spy {
    fn fetch(&self, req: &Request) -> Result<Response, NetError> {
        Err(NetError::Network(format!("unexpected fetch {}", req.url)))
    }
    fn now_ms(&self) -> Result<u64, NetError> {
        Ok(0)
    }
    fn random_u64(&self) -> Result<u64, NetError> {
        Ok(4)
    }
    fn preconnect(&self, req: &Request) {
        self.0.borrow_mut().push(req.clone());
    }
}

fn client(url: &str) -> Client {
    let url = Url::parse(url).unwrap_or_else(|e| panic!("{e}"));
    Client {
        frame_id: 0,
        generation: 1,
        top_site: pageon_net::site::site(&url),
        top_origin: url.origin().ascii_serialization(),
        url,
        same_site_ancestors: true,
        tools: false,
        made_at: None,
        sandbox: None,
        policies: pageon_net::csp::Policies::default(),
        ancestors: Vec::new(),
        referrer: "".into(),
    }
}

fn hinted(net: &Net, page: &str, urls: &[&str]) -> Vec<Request> {
    let spy = Spy::default();
    let urls = urls
        .iter()
        .map(|u| Url::parse(u).unwrap_or_else(|e| panic!("{e}")));
    net.preconnect(&spy, &client(page), urls);
    spy.0.into_inner()
}

#[test]
fn distinct_foreign_origins_are_hinted_up_to_the_cap() {
    let net = Net::default();
    let many: Vec<String> = (0..1000)
        .map(|i| format!("https://o{i}.test/x.js"))
        .collect();
    let mut urls = vec![
        "https://a.test/own.css",
        "https://cdn.test/1.js",
        "https://cdn.test/2.js",
    ];
    urls.extend(many.iter().map(String::as_str));
    let sent = hinted(&net, "https://a.test/page", &urls);
    assert_eq!(sent.len(), MAX_PRECONNECTS);
    assert_eq!(sent[0].url, "https://cdn.test/1.js");
    assert!(
        sent.iter()
            .all(|r| r.method == "GET" && r.headers.is_empty())
    );
    // The partition of the page's own subresource requests.
    assert!(sent.iter().all(|r| r.source.site == "https://a.test"));
}

#[test]
fn what_a_fetch_would_refuse_is_never_hinted() {
    let net = Net::default();
    let sent = hinted(
        &net,
        "https://a.test/",
        &[
            "http://insecure.test/mixed.js",
            "http://127.0.0.1:8080/",
            "http://10.0.0.5/",
            "file:///etc/passwd",
            "data:text/css,x",
        ],
    );
    assert!(sent.is_empty(), "{sent:?}");
}
