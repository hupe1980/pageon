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
    fn odd_markup_gives_no_hint_rather_than_a_wrong_one() {
        assert!(urls("<script src=\"", None).is_empty());
        assert!(urls("<link rel=stylesheet>", None).is_empty());
        assert!(urls("<<<>>> <script/src=x", None).is_empty());
        assert!(urls("<p title='<script src=/a.js>'>", None).len() <= 1);
    }
}
