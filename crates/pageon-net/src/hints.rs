//! Where a document will connect soon, read before it is parsed: a preload scanner over the
//! HTML (`<link rel=stylesheet|preload|modulepreload|preconnect|dns-prefetch href>`,
//! `<script src>`) and the response's `Link` header (RFC 8288). The result is only a hint:
//! an odd document gives fewer or useless hints, never a different page.

use url::Url;

/// `rel` tokens whose target is fetched or connected to soon.
const RELS: [&str; 5] = [
    "stylesheet",
    "preload",
    "modulepreload",
    "preconnect",
    "dns-prefetch",
];

/// Bytes of HTML scanned: hints matter for what the parser reaches first.
const SCAN: usize = 256 << 10;

/// The URLs a document's response header and markup point at, in order.
pub fn hints(html: &str, link_header: Option<&str>, base: &Url) -> Vec<Url> {
    let mut out = Vec::new();
    if let Some(h) = link_header {
        out.extend(link_targets(h, base));
    }
    let end = html.floor_char_boundary(SCAN.min(html.len()));
    let html = &html[..end];
    let lower = html.to_ascii_lowercase();
    let mut at = 0;
    while let Some(i) = lower[at..].find('<') {
        let start = at + i + 1;
        let Some(close) = lower[start..].find('>') else {
            break;
        };
        let tag = &html[start..start + close];
        at = start + close + 1;
        let name_end = tag
            .find(|c: char| c.is_ascii_whitespace() || c == '/')
            .unwrap_or(tag.len());
        let name = tag[..name_end].to_ascii_lowercase();
        let attrs = || attributes(&tag[name_end..]);
        let target = match name.as_str() {
            "script" => attrs().find(|(k, _)| k == "src").map(|(_, v)| v),
            "link" => {
                let a: Vec<(String, String)> = attrs().collect();
                let rel = a.iter().find(|(k, _)| k == "rel").map(|(_, v)| v.as_str());
                rel.filter(|r| {
                    r.split_ascii_whitespace()
                        .any(|t| RELS.contains(&t.to_ascii_lowercase().as_str()))
                })
                .and_then(|_| a.iter().find(|(k, _)| k == "href").map(|(_, v)| v.clone()))
            }
            _ => None,
        };
        if let Some(u) = target.and_then(|t| base.join(t.trim()).ok()) {
            out.push(u);
        }
    }
    out
}

/// A subresource the parser will fetch: a stylesheet or an external script.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preload {
    /// Its URL, resolved against the document's `<base href>`.
    pub url: Url,
    /// [`crate::Dest::Style`] or [`crate::Dest::Script`].
    pub dest: crate::Dest,
    /// A module script (`type=module`): fetched in CORS mode.
    pub module: bool,
}

/// Elements whose content is text, not markup (`noscript` too while scripts run).
const RAW: [&str; 9] = [
    "script", "style", "textarea", "title", "xmp", "iframe", "noembed", "noframes", "template",
];

/// The stylesheets (`<link rel=stylesheet>`, not alternate) and scripts (classic, not
/// `nomodule`, and module) a document's parser will fetch, in order: the requests it is
/// worth sending before parsing. Comments, `<template>` and the content of raw-text elements
/// are skipped, so a miss costs a request the page would not have sent only for odd markup.
pub fn preloads(html: &str, url: &Url, scripting: bool) -> Vec<Preload> {
    let lower = html.to_ascii_lowercase();
    let mut base = url.clone();
    let mut based = false;
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(i) = lower[at..].find('<') {
        let start = at + i + 1;
        if lower[start..].starts_with("!--") {
            at = lower[start..]
                .find("-->")
                .map_or(lower.len(), |e| start + e + 3);
            continue;
        }
        let Some(close) = lower[start..].find('>') else {
            break;
        };
        let tag = &html[start..start + close];
        at = start + close + 1;
        let name_end = tag
            .find(|c: char| c.is_ascii_whitespace() || c == '/')
            .unwrap_or(tag.len());
        let name = tag[..name_end].to_ascii_lowercase();
        let a: Vec<(String, String)> = attributes(&tag[name_end..]).collect();
        let get = |k: &str| a.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        match name.as_str() {
            "base" if !based => {
                if let Some(u) = get("href").and_then(|h| url.join(h.trim()).ok()) {
                    base = u;
                    based = true;
                }
            }
            "link" => {
                let rel = get("rel").unwrap_or_default().to_ascii_lowercase();
                if rel.split_ascii_whitespace().any(|t| t == "stylesheet")
                    && !rel.contains("alternate")
                    && let Some(u) = get("href").and_then(|h| base.join(h.trim()).ok())
                {
                    out.push(Preload {
                        url: u,
                        dest: crate::Dest::Style,
                        module: false,
                    });
                }
            }
            "script" if scripting => {
                let ty = get("type").map(|t| t.trim().to_ascii_lowercase());
                let module = ty.as_deref() == Some("module");
                let classic = match ty.as_deref() {
                    None | Some("") => true,
                    Some(t) => {
                        let essence = t.split(';').next().unwrap_or_default().trim();
                        essence.ends_with("javascript") || essence.ends_with("ecmascript")
                    }
                };
                if (module || (classic && get("nomodule").is_none()))
                    && let Some(u) = get("src").and_then(|s| base.join(s.trim()).ok())
                {
                    out.push(Preload {
                        url: u,
                        dest: crate::Dest::Script,
                        module,
                    });
                }
            }
            _ => {}
        }
        if (RAW.contains(&name.as_str()) || (scripting && name == "noscript"))
            && !tag.ends_with('/')
        {
            let end = format!("</{name}");
            at = lower[at..].find(&end).map_or(lower.len(), |e| at + e);
        }
    }
    out
}

/// Attributes of a start tag's text after its name: `name=value`, quoted or not.
fn attributes(s: &str) -> impl Iterator<Item = (String, String)> + '_ {
    let mut rest = s;
    std::iter::from_fn(move || {
        loop {
            rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '/');
            if rest.is_empty() {
                return None;
            }
            let name_end = rest
                .find(|c: char| c.is_ascii_whitespace() || c == '=' || c == '/')
                .unwrap_or(rest.len());
            let name = rest[..name_end].to_ascii_lowercase();
            rest = rest[name_end..].trim_start();
            if let Some(after) = rest.strip_prefix('=') {
                let after = after.trim_start();
                let (value, next) = match after.chars().next() {
                    Some(q @ ('"' | '\'')) => {
                        let body = &after[1..];
                        let end = body.find(q).unwrap_or(body.len());
                        (&body[..end], body.get(end + 1..).unwrap_or(""))
                    }
                    _ => {
                        let end = after
                            .find(|c: char| c.is_ascii_whitespace())
                            .unwrap_or(after.len());
                        (&after[..end], &after[end..])
                    }
                };
                rest = next;
                return Some((name, value.to_string()));
            }
            if name.is_empty() {
                // A stray character: skip it.
                rest = rest.get(1..).unwrap_or("");
            } else {
                return Some((name, String::new()));
            }
        }
    })
}

/// Targets of `Link` header values with a `rel` from [`RELS`].
fn link_targets<'a>(header: &'a str, base: &'a Url) -> impl Iterator<Item = Url> + 'a {
    header.split(',').filter_map(move |link| {
        let (target, params) = link.trim().split_once('>')?;
        let target = target.trim().strip_prefix('<')?;
        let rel = params.split(';').find_map(|p| {
            let (k, v) = p.split_once('=')?;
            k.trim()
                .eq_ignore_ascii_case("rel")
                .then(|| v.trim().trim_matches('"').to_ascii_lowercase())
        })?;
        rel.split_ascii_whitespace()
            .any(|t| RELS.contains(&t))
            .then(|| base.join(target).ok())
            .flatten()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn urls(html: &str, link: Option<&str>) -> Vec<String> {
        let base = Url::parse("https://a.test/p/").unwrap_or_else(|e| panic!("{e}"));
        hints(html, link, &base)
            .into_iter()
            .map(String::from)
            .collect()
    }

    #[test]
    fn markup_and_header_hints_resolve_in_order() {
        let html = r#"<!doctype html><html><head>
            <LINK REL="Stylesheet" HREF=/s.css>
            <link rel=icon href=/i.png>
            <link href='https://cdn.test/x.js' rel="modulepreload">
            <link rel="preconnect dns-prefetch" href="//fonts.test">
            <script async src="https://js.test/a.js"></script>
            <script>if (a < b) {}</script>
            <img src=https://img.test/1.png>"#;
        assert_eq!(
            urls(
                html,
                Some(r#"<https://early.test/>; rel="preconnect", </ignored>; rel=next"#)
            ),
            [
                "https://early.test/",
                "https://a.test/s.css",
                "https://cdn.test/x.js",
                "https://fonts.test/",
                "https://js.test/a.js",
            ]
        );
    }

    #[test]
    fn preloads_are_what_the_parser_fetches() {
        let base = Url::parse("https://a.test/p/").unwrap_or_else(|e| panic!("{e}"));
        let html = r#"<head><base href="/b/">
            <link rel=stylesheet href=s.css><link rel="alternate stylesheet" href=alt.css>
            <!-- <script src=commented.js></script> -->
            <script src=c.js></script><script type=module src=m.js></script>
            <script nomodule src=legacy.js></script><script type=text/x-template src=t.js>
            </script><script>document.write('<script src=w.js><\/script>')</script>
            <template><link rel=stylesheet href=tpl.css></template>
            <noscript><link rel=stylesheet href=ns.css></noscript>
            <textarea><script src=ta.js></script></textarea>"#;
        let got = |scripting| -> Vec<String> {
            preloads(html, &base, scripting)
                .into_iter()
                .map(|p| format!("{} {:?} {}", p.url, p.dest, p.module))
                .collect()
        };
        assert_eq!(
            got(true),
            [
                "https://a.test/b/s.css Style false",
                "https://a.test/b/c.js Script false",
                "https://a.test/b/m.js Script true",
            ]
        );
        // Without scripts nothing is run, and `<noscript>` holds markup.
        assert_eq!(
            got(false),
            [
                "https://a.test/b/s.css Style false",
                "https://a.test/b/ns.css Style false",
            ]
        );
    }

    #[test]
    fn odd_markup_gives_no_hint_rather_than_a_wrong_one() {
        assert!(urls("<script src=\"", None).is_empty());
        assert!(urls("<link rel=stylesheet>", None).is_empty());
        assert!(urls("<<<>>> <script/src=x", None).is_empty());
        assert!(urls("<p title='<script src=/a.js>'>", None).len() <= 1);
    }
}
