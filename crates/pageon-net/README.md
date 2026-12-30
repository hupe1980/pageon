# pageon-net

The networking rules of a browser in Rust: Fetch, CORS, Content Security Policy, cookies, storage, IndexedDB and an egress policy, for
documents, subresources, `fetch`, `XMLHttpRequest` and the handshakes of WebSocket and EventSource.
[pageon-env](https://crates.io/crates/pageon-env) supplies live, recorded or replayed I/O.

| Area | What it does |
| --- | --- |
| Egress | Private and link-local destinations are **refused by default**, in every IPv4/IPv6 encoding and for `localhost`/`*.localhost`. The check runs on the URL (so it also holds in replay), on every redirect hop, and in `Live` on what DNS answers. One option allows them. Mixed content (`http:` from an `https:` page) is blocked |
| Fetch | Redirects (`follow`, `error`, `manual`), CORS with preflight, response tainting (`basic`, `cors`, `opaque`, `opaqueredirect`), forbidden request headers, HTTPS-Upgrades for navigations (`https:` first, `http:` as fallback) |
| Preload | `Net::preload` sends requests a document will make (its stylesheets and scripts from a scan before parsing, a module level, queued `fetch()`es) side by side through `Env::begin` (or `Env::fetch_all` where an environment cannot begin); each is built by the same Fetch path, and its answer serves the one later request equal to it but for cookies |
| Headers | `Accept` per destination, `Origin`, `Referer` (strict-origin-when-cross-origin), `Sec-Fetch-Site`/`-Mode`/`-Dest`/`-User` |
| Cookies | `SameSite=Lax` by default, `None` needs `Secure`, `__Secure-`/`__Host-` prefixes, Public Suffix List rejection, partitioned cookies (CHIPS) keyed by the top-level site, limits. Cookies import and export in Playwright's shape (`storageState`) |
| Storage | `localStorage`/`sessionStorage` areas, 5 MiB each, and IndexedDB, 50 MiB, per origin and, for a frame below another site, per top-level site |
| Content Security Policy | The policy of a page, from the header and `<meta>`, checked before requests and code |
| Cache | A private RFC 9111 HTTP cache below Fetch ([`pageon_env::cache`](https://crates.io/crates/pageon-env)), partitioned like Chrome by top-level site, frame site and cross-site navigation. Fresh hits are marked `(cache)` in the log, `304` validations `(revalidated)`. Honors `Vary`, `stale-while-revalidate` and `No-Vary-Search` |
| Log | Each request with its destination, status, outcome and rejected cookies, so callers see what a page fetched and what was refused, and why |

The caller supplies virtual time. To check changes, run `cargo test -p pageon-net`
for the cookie, CORS, redirect and private-network cases. Run `cargo test -p pageon-env`
for DNS and proxy behavior.

Part of [pageon](https://github.com/hupe1980/pageon), a headless browser engine for AI agents ([docs](https://hupe1980.github.io/pageon/docs/)).

MIT OR Apache-2.0.
