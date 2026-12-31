//! Filters: what an embedder or an ad block list refuses beyond the policy.

use std::io::Read as _;
use std::path::Path;

use adblock::lists::{FilterSet, ParseOptions, RuleTypes};
use url::Url;

/// A request about to leave, as a [`RequestFilter`] sees it: no headers, cookies or body.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct FilterRequest<'a> {
    /// `GET`, `POST`, …
    pub method: &'a str,
    /// The address. A vault secret in it is its handle, as guards see it.
    pub url: &'a Url,
    /// Origin of the document that asks (`https://shop.example`); empty for a page the
    /// operator or the agent opens.
    pub document: &'a str,
    /// What for, by the names of the `requests` view: `document`, `frame`, `script`, `style`,
    /// `image`, `fetch`, `xhr`, `worker`, `websocket`, `eventsource` or `robots`.
    /// The page's process says so: decide on the address where it matters.
    pub kind: &'a str,
}

/// Refuses requests that the policy allows. It cannot allow what the policy refuses.
///
/// A closure is a filter:
///
/// ```
/// let config = pageon::Config::new().filter(|r: &pageon::FilterRequest<'_>| {
///     (r.kind == "image").then(|| "no images".to_owned())
/// });
/// ```
pub trait RequestFilter {
    /// Why `request` is not to be sent, for the network log; `None` to let it pass.
    fn refuse(&self, request: &FilterRequest<'_>) -> Option<String>;
}

impl<F: Fn(&FilterRequest<'_>) -> Option<String>> RequestFilter for F {
    fn refuse(&self, request: &FilterRequest<'_>) -> Option<String> {
        self(request)
    }
}

/// Largest list that is read.
const MAX_LIST: u64 = 32 << 20;
/// Longest rule a reason names, in characters.
const MAX_RULE: usize = 200;

/// An ad block list in Adblock Plus syntax, such as EasyList. Pages the agent opens are never
/// refused, and rules that hide elements (`##.ad`) are not read.
pub struct BlockList {
    engine: adblock::Engine,
    rules: usize,
}

impl std::fmt::Debug for BlockList {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BlockList")
            .field("rules", &self.rules)
            .finish_non_exhaustive()
    }
}

impl BlockList {
    /// Reads lists as one, so that an exception in one holds for rules in another.
    pub fn load<P: AsRef<Path>>(paths: impl IntoIterator<Item = P>) -> Result<Self, String> {
        let mut texts = Vec::new();
        for path in paths {
            let path = path.as_ref();
            texts.push(read(path).map_err(|e| format!("{}: {e}", path.display()))?);
        }
        Self::parse(texts)
    }

    /// Reads the text of lists.
    pub fn parse<T: Into<String>>(lists: impl IntoIterator<Item = T>) -> Result<Self, String> {
        let options = ParseOptions {
            rule_types: RuleTypes::NetworkOnly,
            ..ParseOptions::default()
        };
        // With the text of each rule, which a refusal names.
        let mut set = FilterSet::new(true);
        for list in lists {
            set.add_filter_list(list.into(), options);
        }
        let engine = adblock::Engine::new_with_filter_set(set);
        let mut rules = 0;
        for list in engine.get_debug_info().source_info {
            if list.network_filter_count == 0 {
                return Err("no rule for requests in Adblock Plus syntax (||ads.example^)".into());
            }
            rules += list.network_filter_count as usize;
        }
        Ok(Self { engine, rules })
    }

    /// How many rules for requests were read.
    pub fn rules(&self) -> usize {
        self.rules
    }
}

/// A regular file of UTF-8 text within the limit.
fn read(path: &Path) -> Result<String, String> {
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return Err("not a file".into());
    }
    let mut text = String::new();
    file.take(MAX_LIST + 1)
        .read_to_string(&mut text)
        .map_err(|e| e.to_string())?;
    if text.len() as u64 > MAX_LIST {
        return Err("larger than 32 MiB".into());
    }
    // An error page saved under the list's name would read as rules.
    if text
        .trim_start_matches('\u{feff}')
        .trim_start()
        .starts_with('<')
    {
        return Err("a web page, not a list".into());
    }
    Ok(text)
}

impl RequestFilter for BlockList {
    fn refuse(&self, r: &FilterRequest<'_>) -> Option<String> {
        // The names lists use for what a request is for.
        let kind = match r.kind {
            "document" | "robots" => return None,
            "frame" => "subdocument",
            "style" => "stylesheet",
            "fetch" | "xhr" | "eventsource" => "xmlhttprequest",
            "worker" => "script",
            "beacon" => "ping",
            other => other,
        };
        let host = r.url.host_str()?;
        let document = Url::parse(r.document).ok();
        let from = document
            .as_ref()
            .and_then(Url::host_str)
            .unwrap_or_default();
        let site = |h| pageon_net::site::registrable(h).unwrap_or(h);
        let ask = adblock::request::Request::new_preparsed(
            r.url.as_str(),
            host,
            from,
            kind,
            site(host) != site(from),
            r.method,
        );
        let found = self.engine.check_network_request(&ask);
        if !found.should_block() {
            return None;
        }
        let rule = found.filter.and_then(|f| f.raw_line).unwrap_or_default();
        Some(rule.chars().take(MAX_RULE).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(list: &BlockList, url: &str, document: &str, kind: &str) -> Option<String> {
        list.refuse(&FilterRequest {
            method: "GET",
            url: &Url::parse(url).unwrap(),
            document,
            kind,
        })
    }

    #[test]
    fn rules_apply_by_host_kind_party_and_document() {
        let list = BlockList::parse([
            "[Adblock Plus 2.0]\n! a comment\n||ads.test^\n||cdn.test/ad-$script\n\
             ||count.test^$third-party\n/banner/*$image,domain=news.test\n##.ad\n||pop.test^$document",
            "@@||ads.test/needed.js$script\n||ws.test^$websocket\n||beta.test^$subdocument\n\
             ||api.test^$xmlhttprequest",
        ])
        .unwrap();
        assert_eq!(list.rules(), 9);
        let shop = "https://shop.test";
        for (url, document, kind, refused) in [
            ("https://ads.test/a.js", shop, "script", true),
            ("https://x.ads.test/a.gif", shop, "image", true),
            ("https://notads.test/a.gif", shop, "image", false),
            ("https://ads.test/needed.js", shop, "script", false),
            ("https://cdn.test/ad-1.js", shop, "script", true),
            ("https://cdn.test/ad-1.js", shop, "image", false),
            ("https://count.test/p", shop, "xhr", true),
            (
                "https://count.test/p",
                "https://www.count.test",
                "fetch",
                false,
            ),
            (
                "https://i.test/banner/1",
                "https://m.news.test",
                "image",
                true,
            ),
            ("https://i.test/banner/1", shop, "image", false),
            ("wss://ws.test/", shop, "websocket", true),
            ("https://ws.test/", shop, "xhr", false),
            ("https://beta.test/", shop, "frame", true),
            ("https://api.test/", shop, "fetch", true),
            ("https://api.test/", shop, "eventsource", true),
            ("https://api.test/", shop, "script", false),
            // A page the agent opens, or a link leads to.
            ("https://ads.test/", "", "document", false),
            ("https://pop.test/", shop, "document", false),
            ("https://ads.test/robots.txt", "", "robots", false),
            ("https://ads.test/w.js", shop, "worker", true),
        ] {
            assert_eq!(
                asked(&list, url, document, kind).is_some(),
                refused,
                "{url} {kind}"
            );
        }
        assert_eq!(
            asked(&list, "https://ads.test/a.js", shop, "script").as_deref(),
            Some("||ads.test^")
        );
    }

    #[test]
    fn what_is_no_list_is_an_error() {
        assert!(BlockList::parse([""]).is_err());
        assert!(BlockList::parse(["##.ad\n! only elements"]).is_err());
        let dir = std::env::temp_dir().join(format!("pageon-lists-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("list.txt");
        let load = |bytes: &[u8]| {
            std::fs::write(&file, bytes).unwrap();
            BlockList::load([&file]).map(|l| l.rules())
        };
        assert_eq!(load(b"||ads.test^"), Ok(1));
        assert!(load(b"\n<!doctype html><title>Not found</title>").is_err());
        assert!(load(&[0xff, 0xfe, 0]).is_err());
        let big = load(&vec![b'!'; (32 << 20) + 1]).unwrap_err();
        assert!(big.contains("larger than 32 MiB"), "{big}");
        assert!(BlockList::load([&dir]).is_err());
        assert!(BlockList::load([dir.join("none.txt")]).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
