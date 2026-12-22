//! What a crawl reads from a loaded page, in one light call to the sandbox: the Markdown view,
//! the links to follow and the facts the manifest records.

use pageon_dom::{Dom, Edge, NodeId};
use pageon_env::Env;
use serde::{Deserialize, Serialize};
use url::Url;

use crate::{Budget, Dump, Tab, Viewport};

/// At most this many links are read from one page.
pub const MAX_LINKS: usize = 2_000;

pub use pageon_env::CacheUse;

/// A loaded page as a crawl sees it. Text fields are redacted like every other view.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CrawlFacts {
    /// The final URL.
    pub url: String,
    /// The HTTP status.
    pub status: u16,
    /// The document's title.
    pub title: String,
    /// `<link rel=canonical>`, absolute, http(s).
    pub canonical: Option<String>,
    /// Absolute http(s) `a`/`area` hrefs in document order, without duplicates, at most
    /// [`MAX_LINKS`]; none when the page asks robots not to follow its links.
    pub links: Vec<String>,
    /// The Markdown view.
    pub markdown: String,
    /// Tokens (o200k) of `markdown`.
    pub tokens: usize,
    /// The site's AI usage preferences (`Content-Usage`), at most 200 characters.
    pub usage: Option<String>,
    /// How the document request was answered.
    pub cache: CacheUse,
    /// The site's refusal (a block, a challenge, a rate limit, a price).
    pub refusal: Option<pageon_net::Refusal>,
    /// The page has scripts (whether or not they ran).
    pub scripted: bool,
    /// What a non-HTML document was read from (`markdown`, `pdf`, `text`, `server-markdown`).
    pub source: Option<String>,
    /// Bytes of the document's body.
    pub bytes: usize,
}

/// Reads the crawl facts of `tab`'s page.
pub(crate) fn read<E: Env>(tab: &Tab<'_, E>) -> CrawlFacts {
    let doc = &tab.doc;
    let dom = doc.dom();
    let page = Url::parse(doc.final_url()).ok();
    let base = page.as_ref().map(|p| base_url(dom, p));
    let view = tab.view(Dump::Markdown, Viewport::default(), Budget::o200k(1 << 24));
    // The view's header line (`@markdown v2 "title" url budget:…`) names the URL: the saved
    // file's frontmatter carries it, and identical pages must hash alike.
    let markdown = match view.split_once('\n') {
        Some((first, rest)) if first.starts_with("@markdown ") => rest.trim_start().to_string(),
        _ => view,
    };
    let cache = doc
        .requests()
        .iter()
        .find(|r| r.dest == pageon_net::Dest::Document)
        .map_or(CacheUse::Network, |r| {
            if r.from_cache {
                CacheUse::Fresh
            } else if r.revalidated {
                CacheUse::Revalidated
            } else {
                CacheUse::Network
            }
        });
    CrawlFacts {
        url: tab.redact(doc.final_url().to_string()),
        status: doc.status(),
        title: tab.title(),
        canonical: base
            .as_ref()
            .and_then(|b| canonical(dom, b))
            .map(|c| tab.redact(c)),
        links: match &base {
            Some(b) if !nofollow(dom) => links(dom, b).into_iter().map(|l| tab.redact(l)).collect(),
            _ => Vec::new(),
        },
        tokens: crate::Budget::o200k(0).count(&markdown),
        markdown,
        usage: doc.content_usage().map(|u| u.chars().take(200).collect()),
        cache,
        refusal: doc.refusal().cloned(),
        scripted: scripted(dom),
        source: doc.source().map(str::to_string),
        bytes: doc.summary().bytes,
    }
}

/// Elements of `dom` in document order.
fn elements(dom: &Dom) -> impl Iterator<Item = NodeId> + '_ {
    dom.traverse(dom.root()).filter_map(|e| match e {
        Edge::Enter(n) => Some(n),
        Edge::Leave(_) => None,
    })
}

/// The document base URL: the first `<base href>`, resolved against the page.
fn base_url(dom: &Dom, page: &Url) -> Url {
    elements(dom)
        .filter_map(|n| dom.get(n))
        .find(|e| e.is_html("base") && e.attr("href").is_some())
        .and_then(|e| page.join(e.attr("href")?.trim()).ok())
        .filter(|u| matches!(u.scheme(), "http" | "https"))
        .unwrap_or_else(|| page.clone())
}

fn http(base: &Url, href: &str) -> Option<String> {
    let u = base.join(href.trim()).ok()?;
    matches!(u.scheme(), "http" | "https").then(|| u.to_string())
}

fn rel_has(rel: Option<&str>, word: &str) -> bool {
    rel.is_some_and(|r| {
        r.split_ascii_whitespace()
            .any(|w| w.eq_ignore_ascii_case(word))
    })
}

fn canonical(dom: &Dom, base: &Url) -> Option<String> {
    elements(dom)
        .filter_map(|n| dom.get(n))
        .find(|e| e.is_html("link") && rel_has(e.attr("rel"), "canonical"))
        .and_then(|e| http(base, e.attr("href")?))
}

/// `<meta name=robots content=nofollow>` (or `none`), also addressed to `pageon-crawler`.
fn nofollow(dom: &Dom) -> bool {
    elements(dom).filter_map(|n| dom.get(n)).any(|e| {
        e.is_html("meta")
            && e.attr("name").is_some_and(|n| {
                n.eq_ignore_ascii_case("robots") || n.eq_ignore_ascii_case("pageon-crawler")
            })
            && e.attr("content").is_some_and(|c| {
                c.split(',')
                    .any(|w| matches!(w.trim().to_ascii_lowercase().as_str(), "nofollow" | "none"))
            })
    })
}

fn links(dom: &Dom, base: &Url) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for e in elements(dom).filter_map(|n| dom.get(n)) {
        if !(e.is_html("a") || e.is_html("area")) || rel_has(e.attr("rel"), "nofollow") {
            continue;
        }
        let Some(mut u) = e.attr("href").and_then(|h| http(base, h)) else {
            continue;
        };
        if let Some(i) = u.find('#') {
            u.truncate(i);
        }
        if seen.insert(u.clone()) {
            out.push(u);
            if out.len() == MAX_LINKS {
                break;
            }
        }
    }
    out
}

/// Whether the page has a script that would run (not data such as JSON-LD).
fn scripted(dom: &Dom) -> bool {
    elements(dom).filter_map(|n| dom.get(n)).any(|e| {
        e.is_html("script")
            && e.attr("type").is_none_or(|t| {
                let t = t.trim().to_ascii_lowercase();
                t.is_empty()
                    || t == "module"
                    || t.contains("javascript")
                    || t.contains("ecmascript")
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dom(html: &str) -> Dom {
        pageon_dom::parse_document(html, pageon_dom::ParseOptions::default())
    }

    #[test]
    fn links_canonical_scripts_and_nofollow() {
        let page = Url::parse("https://a.test/docs/x").unwrap_or_else(|e| panic!("{e}"));
        let d = dom(
            "<base href=/root/><link rel='Canonical alternate' href=c><a href=a#top>1</a>\
             <a href=a>2</a><area href='https://b.test/'><a href=mailto:x@y>m</a>\
             <a rel=nofollow href=n>n</a><a href=javascript:void(0)>j</a>\
             <script type=application/ld+json>{}</script>",
        );
        let b = base_url(&d, &page);
        assert_eq!(b.as_str(), "https://a.test/root/");
        assert_eq!(links(&d, &b), ["https://a.test/root/a", "https://b.test/"]);
        assert_eq!(canonical(&d, &b).as_deref(), Some("https://a.test/root/c"));
        assert!(!scripted(&d), "JSON-LD is data");
        assert!(scripted(&dom("<script>1</script>")));
        assert!(scripted(&dom("<script type=module src=m.js></script>")));
        assert!(nofollow(&dom(
            "<meta name=robots content='noindex, nofollow'>"
        )));
        assert!(nofollow(&dom("<meta name=pageon-crawler content=none>")));
        assert!(!nofollow(&dom("<meta name=robots content=noindex>")));
        let many: String = (0..3000).map(|i| format!("<a href=p{i}>x</a>")).collect();
        assert_eq!(links(&dom(&many), &page).len(), MAX_LINKS);
    }
}
