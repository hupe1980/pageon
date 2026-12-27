# pageon-transport

An HTTP client for browser engines and agents in Rust: HTTP/1.1, HTTP/2, TLS and WebSockets, with
vetted dialing, connection pooling, proxies and socket counters. It speaks as one of two identities:

| Identity | TLS | HTTP/2 |
| --- | --- | --- |
| `Agent` (default) | rustls with the Mozilla roots (`webpki-roots`) | 1 MiB stream window, 4 MiB connection window, no push |
| `Chrome` (feature `chrome`) | BoringSSL (`boring`) with Chrome 159's ClientHello (JA4 `t13d1517h2_8daaf6152771_cb7bf5808d99`) | Chrome's settings, order, windows and HEADERS priority (Akamai `1:65536;2:0;4:6291456;6:262144\|15663105\|0\|m,a,s,p`) |

It knows nothing of Fetch, cookies or policy: `pageon-env` decides what may be sent and with
which headers. The transport decides how:

- **Addresses.** Every address is vetted when it is dialed, whatever its source. A `Public`
  grant refuses names that resolve (or rebind) to the private network, `Any` allows them, and
  `Loopback` dials only loopback addresses directly, without DNS or a proxy.
- **Reuse.** A connection, a TLS session and a DNS answer are reused only under an identical
  `Route` (grant and top-level site) and origin. At most 6 connections per origin, 64 in all,
  idle for at most 90 s.
- **Roots.** Both identities trust the bundled Mozilla roots, as Chrome ships its own store:
  verification is the same on every machine and loads no system framework. `SSL_CERT_FILE`
  names a PEM bundle to trust instead (a corporate CA).
- **Preconnect.** `Transport::preconnect` opens and pools a connection ahead of its first
  request, under the same vetting, proxy and route; a request started meanwhile waits for it
  for a second, then opens its own connection. A connection opened ahead gives up after 10 s.
- **Retries.** A request that may have reached the server is never resent. A `GET`, `HEAD` or
  `OPTIONS` without a body is resent once on a fresh connection when a pooled one turns out
  closed before any response byte.
- **Redirects.** Never followed: the engine sees and records every hop.
- **Headers.** Sent in the given order; names keep their case on HTTP/1.1. CR, LF and NUL in a
  header refuse the request before anything is sent.
- **Bodies.** Decoded (gzip, deflate, br, zstd) with a cap on the decoded size.
- **Counters.** `Transport::counters()` counts every byte read and written on its sockets,
  below TLS, for HTTP, event streams and WebSockets alike.
- **Proxies.** `http://`, `https://` (TLS to the proxy, the site's TLS inside the tunnel),
  `socks5://` and `socks5h://`, from `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY` and `NO_PROXY` or
  `Proxy::all`, for requests, event streams and WebSockets. With `socks5://` the transport
  resolves and vets the destination and tries its addresses in Happy Eyeballs order; with
  `socks5h://` the proxy resolves. Credentials in the URL become `Proxy-Authorization` or
  SOCKS5 user/password and never appear in errors.

```rust,no_run
use pageon_transport::{Config, Grant, Request, Route, Transport};

# async fn run() -> Result<(), pageon_transport::Error> {
let t = Transport::new(Config::default())?;
let route = Route { grant: Grant::Public, site: "https://example.com".into() };
let mut resp = t.send(Request { method: "GET".into(), url: "https://example.com/".into(), ..Default::default() }, &route).await?;
while let Some(chunk) = resp.body.chunk().await {
    let _ = chunk?;
}
# Ok(()) }
```

The Chrome profile's values are checked against a capture of real Chrome:
`cargo run -p pageon-transport --example chrome_capture -- CHROME_BINARY` writes the JA4,
ClientHello, HTTP/2 preface and header orders of a page load to `tests/fixtures/`, and
`tests/fingerprint.rs` holds the transport to them. Building the `chrome` feature needs cmake
and clang.

Part of [pageon](https://github.com/hupe1980/pageon), a headless browser engine for AI agents ([docs](https://hupe1980.github.io/pageon/docs/)).

MIT OR Apache-2.0.
