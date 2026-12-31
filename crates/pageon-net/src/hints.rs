//! Where a document will connect soon, read before it is parsed: a preload scanner over the
//! HTML (`<link rel=stylesheet|preload|modulepreload|preconnect|dns-prefetch href>`,
//! `<script src>`) and the response's `Link` header (RFC 8288). The result is only a hint:
//! an odd document gives fewer or useless hints, never a different page.

use crate::ReferrerPolicy;
use url::Url;

use crate::csp::{Pass, Policies};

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
    /// What vouches for a script.
    pub pass: Pass,
}

/// Elements whose content is text, not markup (`noscript` too while scripts run).
const RAW: [&str; 9] = [
    "script", "style", "textarea", "title", "xmp", "iframe", "noembed", "noframes", "template",
];

/// The stylesheets (`<link rel=stylesheet>`, not alternate) and scripts (classic, not
/// `nomodule`, and module) a document's parser will fetch, in order: the requests it is
/// worth sending before parsing. Comments, `<template>` and the content of raw-text elements
/// are skipped, so a miss costs a request the page would not have sent only for odd markup.
/// Policies in `<meta>` join `policies`; scripts these refuse are left out.
pub fn preloads(html: &str, url: &Url, scripting: bool, policies: &Policies) -> Vec<Preload> {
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
            "meta"
                if get("http-equiv")
                    .is_some_and(|e| e.trim().eq_ignore_ascii_case("content-security-policy")) =>
            {
                let text = get("content").unwrap_or_default();
                policies.add_meta(&text.replace("&#39;", "'").replace("&#x27;", "'"), url);
            }
            "meta" if get("name").is_some_and(|n| n.trim().eq_ignore_ascii_case("referrer")) => {
                if let Some(p) = get("content").and_then(ReferrerPolicy::of_meta) {
                    policies.set_referrer(p);
                }
            }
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
                        pass: Pass {
                            referrer: ReferrerPolicy::of_element(Some(&rel), get("referrerpolicy")),
                            ..Pass::default()
                        },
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
                    let pass = Pass {
                        nonce: get("nonce").map(str::to_string),
                        integrity: get("integrity").map(str::to_string),
                        parsed: true,
                        trusted: false,
                        referrer: get("referrerpolicy").and_then(ReferrerPolicy::parse),
                    };
                    let dest = crate::Dest::Script;
                    if policies.request(dest, &u, &u, &pass).is_empty() {
                        out.push(Preload {
                            url: u,
                            dest,
                            module,
                            pass,
                        });
                    }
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

/// An attribute's value with its `&amp;` read, the character reference addresses have.
fn ampersands(value: &str) -> String {
    ["&amp;", "&#38;", "&#x26;"]
        .iter()
        .fold(value.to_string(), |v, r| v.replace(r, "&"))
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
                return Some((name, ampersands(value)));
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

/// One value of a `Link` header: the address as written and its parameters, names in lower case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    /// The address, not resolved.
    pub target: String,
    params: Vec<(String, String)>,
}

impl Link {
    /// The parameter `name` (the first one counts, RFC 8288).
    pub fn param(&self, name: &str) -> Option<&str> {
        let mut found = self.params.iter().filter(|(k, _)| k == name);
        found.next().map(|(_, v)| v.as_str())
    }

    /// Whether `rel` is one of the link's relations.
    pub fn has_rel(&self, rel: &str) -> bool {
        self.param("rel").is_some_and(|r| {
            r.split_ascii_whitespace()
                .any(|t| t.eq_ignore_ascii_case(rel))
        })
    }
}

/// The values of a `Link` header (RFC 8288): commas and semicolons inside of an address or a
/// quoted parameter separate nothing.
pub fn links(header: &str) -> Vec<Link> {
    let mut out = Vec::new();
    let mut rest = header;
    while let Some((target, after)) = rest
        .split_once('<')
        .and_then(|(_, after)| after.split_once('>'))
    {
        let mut params = Vec::new();
        rest = after.trim_start();
        while let Some(p) = rest.strip_prefix(';') {
            let end = p.find(['=', ';', ',']).unwrap_or(p.len());
            let name = p[..end].trim().to_ascii_lowercase();
            rest = &p[end..];
            let mut value = String::new();
            if let Some(v) = rest.strip_prefix('=') {
                let v = v.trim_start();
                if let Some(quoted) = v.strip_prefix('"') {
                    let mut chars = quoted.char_indices();
                    let mut end = quoted.len();
                    while let Some((i, c)) = chars.next() {
                        match c {
                            '"' => {
                                end = i + 1;
                                break;
                            }
                            '\\' => value.extend(chars.next().map(|(_, c)| c)),
                            c => value.push(c),
                        }
                    }
                    rest = quoted[end..].trim_start();
                } else {
                    let end = v.find([';', ',']).unwrap_or(v.len());
                    value.push_str(v[..end].trim());
                    rest = &v[end..];
                }
            }
            params.push((name, value));
        }
        out.push(Link {
            target: target.trim().to_string(),
            params,
        });
    }
    out
}

/// The targets of a `Link` header that are fetched or connected to soon.
fn link_targets<'a>(header: &'a str, base: &'a Url) -> impl Iterator<Item = Url> + 'a {
    let soon = |l: &Link| RELS.iter().any(|r| l.has_rel(r));
    links(header)
        .into_iter()
        .filter(soon)
        .filter_map(|l| base.join(&l.target).ok())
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
            <script src="c.js?a=1&amp;b=2&c"></script><script type=module src=m.js></script>
            <script nomodule src=legacy.js></script><script type=text/x-template src=t.js>
            </script><script>document.write('<script src=w.js><\/script>')</script>
            <template><link rel=stylesheet href=tpl.css></template>
            <noscript><link rel=stylesheet href=ns.css></noscript>
            <textarea><script src=ta.js></script></textarea>"#;
        let got = |scripting| -> Vec<String> {
            preloads(html, &base, scripting, &Policies::default())
                .into_iter()
                .map(|p| format!("{} {:?} {}", p.url, p.dest, p.module))
                .collect()
        };
        assert_eq!(
            got(true),
            [
                "https://a.test/b/s.css Style false",
                "https://a.test/b/c.js?a=1&b=2&c Script false",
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

    #[test]
    fn a_link_header_is_read_with_its_quotes() {
        let l = links(
            r#"</a,b;c>; rel="alternate next"; title="x, \"<y>\"; z"; type=text/markdown, </llms.txt>;REL=llms-txt, <bad"#,
        );
        assert_eq!(l.len(), 2, "{l:?}");
        assert_eq!(l[0].target, "/a,b;c");
        assert!(l[0].has_rel("NEXT") && l[0].has_rel("alternate"));
        assert_eq!(l[0].param("title"), Some(r#"x, "<y>"; z"#));
        assert_eq!(l[0].param("type"), Some("text/markdown"));
        assert!(l[1].has_rel("llms-txt"));
        assert!(links("nothing; rel=x").is_empty());
        assert!(links("<>;;;=,").len() == 1);
    }
}
