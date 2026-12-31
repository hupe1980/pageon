//! Where a crawl learns about URLs besides links: robots.txt (rules, crawl delay, sitemaps),
//! `llms.txt` and sitemaps (plain or gzip, sitemap indexes). Every request goes through the
//! session's environment (policy, guard, identity) and robots.txt.

use std::collections::HashSet;
use std::io::Read as _;

use pageon_env::{Loopback, Request};
use pageon_net::Robots;
use pageon_net::robots::CrawlHints;
use url::Url;

use super::Pages;
use super::scope::{Fit, Scope};

/// The most a sitemap may hold once decompressed (sitemaps.org).
pub const MAX_SITEMAP_BYTES: u64 = 50 * 1024 * 1024;
/// The most URLs read from one sitemap (sitemaps.org).
pub const MAX_SITEMAP_URLS: usize = 50_000;
/// The most sitemap files a crawl reads.
pub const MAX_SITEMAP_FILES: usize = 10;
/// The most redirects a discovery fetch follows (RFC 9309's five).
const MAX_REDIRECTS: usize = 5;

/// How discovery requests reach the network: the session's private-network settings.
#[derive(Debug, Clone, Default)]
pub struct Reach {
    /// Private addresses may be fetched.
    pub allow_private: bool,
    /// Loopback addresses that may be fetched.
    pub loopback: Loopback,
}

/// A fetched resource.
#[derive(Debug, Clone)]
pub struct Got {
    /// The final status.
    pub status: u16,
    /// The body.
    pub body: Vec<u8>,
    /// `content-type`, lowercased.
    pub content_type: String,
}

/// GETs `url`, following up to five redirects within its origin.
pub fn get(pages: &mut dyn Pages, url: &Url, reach: &Reach, accept: &str) -> Result<Got, Fail> {
    let mut url = url.clone();
    for _ in 0..=MAX_REDIRECTS {
        let mut req = Request::get(url.as_str());
        req.allow_private = reach.allow_private;
        req.loopback_only = !req.allow_private && reach.loopback.allows(&url);
        req.headers.push(("accept".into(), accept.into()));
        let res = pages.fetch(&req).map_err(|e| match e {
            pageon_env::NetError::Blocked(m) => Fail::Blocked(m),
            e => Fail::Other(e.to_string()),
        })?;
        if (300..400).contains(&res.status)
            && let Some(next) = res.header("location").and_then(|l| url.join(l).ok())
        {
            if next.origin() != url.origin() {
                return Err(Fail::Other(format!(
                    "{url} redirects to another origin ({next})"
                )));
            }
            url = next;
            continue;
        }
        return Ok(Got {
            status: res.status,
            content_type: res
                .header("content-type")
                .unwrap_or_default()
                .to_ascii_lowercase(),
            body: res.body,
        });
    }
    Err(Fail::Other(format!(
        "{url}: more than {MAX_REDIRECTS} redirects"
    )))
}

/// robots.txt of the crawl's origin, for `tokens`: its rules and crawl hints. A server error,
/// 429 or no answer disallows the whole origin. `Err` when the session's policy refuses the
/// origin itself (its reason).
pub fn robots(
    pages: &mut dyn Pages,
    origin: &str,
    tokens: &[&str],
    reach: &Reach,
) -> Result<(Robots, CrawlHints), String> {
    let none = CrawlHints {
        crawl_delay: None,
        sitemaps: Vec::new(),
    };
    let Ok(url) = Url::parse(&format!("{origin}/robots.txt")) else {
        return Ok((Robots::DisallowAll("no robots.txt URL".into()), none));
    };
    match get(pages, &url, reach, "text/plain,*/*") {
        Err(Fail::Blocked(m)) => Err(m),
        Err(Fail::Other(e)) => Ok((
            Robots::DisallowAll(format!("robots.txt is unreachable ({e})")),
            none,
        )),
        Ok(g) => Ok(match Robots::from_status(g.status) {
            Some(r) => (r, none),
            None => {
                let body = &g.body[..g.body.len().min(pageon_net::robots::MAX_BYTES)];
                (
                    Robots::parse(body, tokens),
                    pageon_net::robots::crawl_hints(body, tokens),
                )
            }
        }),
    }
}

/// Why a discovery fetch failed.
#[derive(Debug, Clone)]
pub enum Fail {
    /// The session's policy refused the request.
    Blocked(String),
    /// Anything else.
    Other(String),
}

impl std::fmt::Display for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Blocked(m) | Self::Other(m) => f.write_str(m),
        }
    }
}

/// Why `url` may not be requested under `robots`, if it may not.
pub fn disallowed(robots: &Robots, url: &Url) -> Option<String> {
    let path = match url.query() {
        Some(q) => format!("{}?{q}", url.path()),
        None => url.path().to_string(),
    };
    robots.disallowed(&path)
}

/// The in-scope links of the origin's `llms.txt`, in its order.
pub fn llms(
    pages: &mut dyn Pages,
    scope: &Scope,
    robots: &Robots,
    reach: &Reach,
) -> Vec<(String, String)> {
    let Ok(url) = Url::parse(&format!("{}/llms.txt", scope.origin())) else {
        return Vec::new();
    };
    if disallowed(robots, &url).is_some() {
        return Vec::new();
    }
    match get(
        pages,
        &url,
        reach,
        "text/markdown,text/plain;q=0.9,*/*;q=0.1",
    ) {
        Ok(g) if g.status == 200 && !g.content_type.contains("html") => {
            markdown_links(&String::from_utf8_lossy(&g.body), &url)
                .into_iter()
                .filter(|(u, _)| Url::parse(u).is_ok_and(|u| scope.fit(&u) == Fit::In))
                .collect()
        }
        _ => Vec::new(),
    }
}

/// `[text](url)` targets of Markdown, resolved against `base`, http(s) only, with their text
/// and the rest of the line (an `llms.txt` description), at most 120 characters together.
fn markdown_links(text: &str, base: &Url) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for line in text.lines() {
        let mut rest = line;
        while let Some(i) = rest.find("](") {
            let label = rest[..i].rsplit_once('[').map_or("", |(_, l)| l);
            rest = &rest[i + 2..];
            let end = rest
                .find(|c: char| c == ')' || c.is_whitespace())
                .unwrap_or(rest.len());
            let target = rest[..end].trim_matches(|c| c == '<' || c == '>');
            rest = &rest[end..];
            let Ok(u) = base.join(target) else { continue };
            if !matches!(u.scheme(), "http" | "https") {
                continue;
            }
            let mut u = u.to_string();
            if let Some(h) = u.find('#') {
                u.truncate(h);
            }
            if seen.insert(u.clone()) {
                // The description: what follows the link on its line, up to the next link.
                let after = rest.trim_start_matches(')');
                let after = after.split('[').next().unwrap_or_default();
                let words = format!("{label} {}", after.trim_start_matches([':', ' ', '-']));
                let words: String = words
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .chars()
                    .take(crate::crawl::facts::MAX_LINK_TEXT)
                    .collect();
                out.push((u, words));
            }
        }
    }
    out
}

/// The in-scope page URLs of the origin's sitemaps: those robots.txt names (same origin), else
/// `/sitemap.xml`; indexes followed; at most [`MAX_SITEMAP_FILES`] files.
pub fn sitemaps(
    pages: &mut dyn Pages,
    scope: &Scope,
    robots: &Robots,
    hints: &CrawlHints,
    reach: &Reach,
) -> Vec<String> {
    let mut queue: Vec<Url> = hints
        .sitemaps
        .iter()
        .filter_map(|s| Url::parse(s).ok())
        .filter(|u| super::scope::origin(u) == scope.origin())
        .collect();
    if hints.sitemaps.is_empty()
        && let Ok(u) = Url::parse(&format!("{}/sitemap.xml", scope.origin()))
    {
        queue.push(u);
    }
    queue.reverse();
    let mut read = HashSet::new();
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    while let Some(url) = queue.pop() {
        if read.len() >= MAX_SITEMAP_FILES {
            break;
        }
        if !read.insert(url.to_string()) || disallowed(robots, &url).is_some() {
            continue;
        }
        let Ok(g) = get(
            pages,
            &url,
            reach,
            "application/xml,text/xml;q=0.9,*/*;q=0.1",
        ) else {
            continue;
        };
        if g.status != 200 {
            continue;
        }
        let Ok(xml) = decode(&g.body) else { continue };
        let (index, locs) = locs(&String::from_utf8_lossy(&xml));
        for loc in locs {
            let Ok(u) = Url::parse(&loc) else { continue };
            if super::scope::origin(&u) != scope.origin() {
                continue;
            }
            if index {
                queue.insert(0, u);
            } else if scope.fit(&u) == Fit::In && seen.insert(loc.clone()) {
                found.push(loc);
            }
        }
    }
    found
}

/// The body, gunzipped when it is gzip, at most [`MAX_SITEMAP_BYTES`].
fn decode(body: &[u8]) -> Result<Vec<u8>, String> {
    if !body.starts_with(&[0x1f, 0x8b]) {
        return Ok(body[..body.len().min(MAX_SITEMAP_BYTES as usize)].to_vec());
    }
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(body)
        .take(MAX_SITEMAP_BYTES)
        .read_to_end(&mut out)
        .map_err(|e| e.to_string())?;
    Ok(out)
}

/// Whether `xml` is a sitemap index, and its `<loc>` values (entities decoded, CDATA
/// unwrapped), at most [`MAX_SITEMAP_URLS`]. A text sitemap (sitemaps.org's "text file": one
/// absolute URL per line) gives its http(s) lines; an HTML body (a soft 404) gives nothing.
fn locs(xml: &str) -> (bool, Vec<String>) {
    let body = xml.trim_start_matches('\u{feff}').trim_start();
    if !body.starts_with('<') {
        let urls = body
            .lines()
            .map(str::trim)
            .filter(|l| l.starts_with("https://") || l.starts_with("http://"))
            .take(MAX_SITEMAP_URLS)
            .map(str::to_string)
            .collect();
        return (false, urls);
    }
    if !body.contains("<loc") {
        return (false, Vec::new());
    }
    let index = xml.contains("<sitemapindex");
    let mut out = Vec::new();
    let mut rest = xml;
    while out.len() < MAX_SITEMAP_URLS {
        let Some(i) = rest.find("<loc>").or_else(|| rest.find("<loc ")) else {
            break;
        };
        rest = &rest[i..];
        let Some(open_end) = rest.find('>') else {
            break;
        };
        rest = &rest[open_end + 1..];
        let Some(close) = rest.find("</loc>") else {
            break;
        };
        let raw = rest[..close].trim();
        let raw = raw
            .strip_prefix("<![CDATA[")
            .and_then(|r| r.strip_suffix("]]>"))
            .unwrap_or(raw);
        out.push(entities(raw.trim()));
        rest = &rest[close + 6..];
    }
    (index, out)
}

fn entities(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#38;", "&")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sitemap_locs_and_llms_links() {
        let (index, l) = locs(
            "<?xml version='1.0'?><urlset><url><loc> https://a.test/x?a=1&amp;b=2 </loc></url>\
             <url><loc><![CDATA[https://a.test/y]]></loc></url><url><loc>broken",
        );
        assert!(!index);
        assert_eq!(l, ["https://a.test/x?a=1&b=2", "https://a.test/y"]);
        assert!(locs("<sitemapindex><sitemap><loc>https://a.test/s2.xml</loc></sitemap>").0);
        // Text sitemaps: absolute http(s) lines only; HTML bodies give nothing.
        let (index, l) = locs(
            "\u{feff}https://a.test/x\n\n# note\n/rel\n//evil.test/y\nftp://a.test/f\n  http://a.test/y  \n",
        );
        assert!(!index);
        assert_eq!(l, ["https://a.test/x", "http://a.test/y"]);
        assert!(locs("<!doctype html><title>Not found</title>").1.is_empty());
        let many: String = (0..60_000).map(|i| format!("<loc>/{i}</loc>")).collect();
        assert_eq!(locs(&many).1.len(), MAX_SITEMAP_URLS);

        let base = Url::parse("https://a.test/llms.txt").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            markdown_links(
                "# Docs\n- [Intro](/docs/intro): start\n- [API](<api.md#x>)\n- [Mail](mailto:x)\n- [Again](/docs/intro)",
                &base
            ),
            [
                (
                    "https://a.test/docs/intro".to_string(),
                    "Intro start".to_string()
                ),
                ("https://a.test/api.md".to_string(), "API".to_string())
            ]
        );
    }

    #[test]
    fn gzip_is_bounded() {
        use std::io::Write as _;
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
        let zeros = vec![0u8; 1 << 20];
        for _ in 0..60 {
            e.write_all(&zeros).unwrap_or_default();
        }
        let bomb = e.finish().unwrap_or_default();
        assert!(bomb.len() < 200 * 1024);
        assert_eq!(decode(&bomb).map(|b| b.len() as u64), Ok(MAX_SITEMAP_BYTES));
        assert_eq!(decode(b"<urlset/>"), Ok(b"<urlset/>".to_vec()));
    }
}
