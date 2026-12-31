//! What a crawl may visit (one origin, under a path prefix, minus excluded paths) and when two
//! URLs are the same page (the dedupe key).

use url::Url;

/// Query parameters that only track a visit; the key drops them.
const TRACKING: &[&str] = &[
    "gclid", "gclsrc", "dclid", "gbraid", "wbraid", "fbclid", "msclkid", "mc_eid", "_hsenc",
    "mkt_tok", "yclid", "igshid",
];

/// Where a URL stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fit {
    /// Under the prefix of the crawl's origin, not excluded.
    In,
    /// Another origin, or outside the prefix: counted, never requested.
    Outside,
    /// Matches an `--exclude` pattern.
    Excluded,
}

/// The crawl's scope.
#[derive(Debug, Clone)]
pub struct Scope {
    origin: String,
    prefix: String,
    exclude: Vec<String>,
}

impl Scope {
    /// The scope of a crawl starting at `start`: its origin, `prefix` (default: the start URL's
    /// directory) and `exclude` globs (`*` within a path segment, `**` across segments).
    pub fn new(start: &Url, prefix: Option<&str>, exclude: &[String]) -> Result<Self, String> {
        if !matches!(start.scheme(), "http" | "https") {
            return Err(format!("{start}: crawls read http(s) sites"));
        }
        let prefix = match prefix {
            Some(p) if !p.starts_with('/') => {
                return Err(format!(
                    "--prefix {p:?}: give a path that starts with '/', e.g. /docs/"
                ));
            }
            Some(p) => p.to_string(),
            None => {
                let path = start.path();
                path[..=path.rfind('/').unwrap_or(0)].to_string()
            }
        };
        for g in exclude {
            if !g.starts_with('/') {
                return Err(format!(
                    "--exclude {g:?}: give a path pattern that starts with '/', e.g. /docs/v1/**"
                ));
            }
        }
        Ok(Self {
            origin: origin(start),
            prefix,
            exclude: exclude.to_vec(),
        })
    }

    /// The crawl's origin (`https://host[:port]`).
    pub fn origin(&self) -> &str {
        &self.origin
    }

    /// The path prefix.
    pub fn prefix(&self) -> &str {
        &self.prefix
    }

    /// Whether the crawl may visit `url`.
    pub fn fit(&self, url: &Url) -> Fit {
        if origin(url) != self.origin {
            return Fit::Outside;
        }
        let path = url.path();
        let under = path.starts_with(&self.prefix)
            || (self.prefix.ends_with('/') && path == &self.prefix[..self.prefix.len() - 1]);
        if !under {
            return Fit::Outside;
        }
        if self
            .exclude
            .iter()
            .any(|g| glob(g.as_bytes(), path.as_bytes()))
        {
            return Fit::Excluded;
        }
        Fit::In
    }
}

/// `scheme://host[:port]`, the port only when it is not the scheme's default.
pub fn origin(url: &Url) -> String {
    let host = url.host_str().unwrap_or_default();
    match url.port() {
        Some(p) => format!("{}://{host}:{p}", url.scheme()),
        None => format!("{}://{host}", url.scheme()),
    }
}

/// When two URLs are the same page: the origin (host lowercased, default port dropped), the
/// path, and the query sorted without tracking parameters; the fragment is dropped. Trailing
/// slashes, `index.html` and `www.` are not merged (they can be different pages); redirects,
/// canonical links and identical content catch those.
pub fn key(url: &Url) -> String {
    let mut out = origin(url);
    out.push_str(url.path());
    if let Some(q) = url.query() {
        let mut pairs: Vec<&str> = q
            .split('&')
            .filter(|p| !p.is_empty() && !is_tracking(p.split('=').next().unwrap_or_default()))
            .collect();
        pairs.sort_unstable();
        if !pairs.is_empty() {
            out.push('?');
            out.push_str(&pairs.join("&"));
        }
    }
    out
}

/// Whether a query parameter only tracks a visit (`utm_*`, `gclid`, `fbclid`, …).
pub fn is_tracking(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.starts_with("utm_") || TRACKING.contains(&name.as_str())
}

/// `pattern` matches all of `path`: `**` any run of bytes, `*` any run without `/`.
fn glob(pattern: &[u8], path: &[u8]) -> bool {
    // `at[i]`: the pattern so far matches the first `i` bytes. No backtracking: pattern times
    // path, whatever the pattern.
    let mut at = vec![false; path.len() + 1];
    at[0] = true;
    let mut rest = pattern;
    while let Some((&c, more)) = rest.split_first() {
        rest = more;
        if c == b'*' {
            let all = rest.first() == Some(&b'*');
            if all {
                rest = &rest[1..];
            }
            for i in 0..path.len() {
                at[i + 1] |= at[i] && (all || path[i] != b'/');
            }
        } else {
            for i in (0..path.len()).rev() {
                at[i + 1] = at[i] && path[i] == c;
            }
            at[0] = false;
        }
    }
    at[path.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap_or_else(|e| panic!("{s}: {e}"))
    }

    #[test]
    fn keys_merge_only_what_is_the_same_page() {
        let k = |s: &str| key(&u(s));
        assert_eq!(k("https://A.test:443/x#top"), k("https://a.test/x"));
        assert_eq!(
            k("https://a.test/x?b=2&utm_source=n&a=1&gclid=z&FBCLID=q"),
            "https://a.test/x?a=1&b=2"
        );
        assert_eq!(k("https://a.test/x?utm_medium=m"), "https://a.test/x");
        assert_eq!(k("http://a.test:8080/x"), "http://a.test:8080/x");
        assert_ne!(k("https://a.test/x/"), k("https://a.test/x"));
        assert_ne!(k("https://www.a.test/x"), k("https://a.test/x"));
        assert_ne!(k("http://a.test/x"), k("https://a.test/x"));
        assert_ne!(k("https://a.test/x?a=1"), k("https://a.test/x?a=2"));
    }

    #[test]
    fn a_glob_with_many_stars_is_quick() {
        let g = |p: &str, s: &str| glob(p.as_bytes(), s.as_bytes());
        assert!(g("/a/*.pdf", "/a/x.pdf") && !g("/a/*.pdf", "/a/b/x.pdf"));
        assert!(g("/a/**", "/a/") && g("/**/x", "/a/b/x") && !g("/a/**", "/b"));
        assert!(g("/a***b", "/a/x/b") && g("", "") && !g("", "/"));
        assert!(!g(
            &"*a".repeat(30),
            &"a".repeat(2000).replace("aaaa", "aaab")
        ));
        assert!(!g(&format!("{}!", "**a".repeat(30)), &"a".repeat(2000)));
    }

    #[test]
    fn scope_is_one_origin_under_a_prefix_minus_excludes() {
        let s = Scope::new(
            &u("https://a.test/docs/intro"),
            None,
            &["/docs/v1/**".into(), "/docs/*.pdf".into()],
        )
        .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(s.prefix(), "/docs/");
        assert_eq!(s.fit(&u("https://a.test/docs/a/b")), Fit::In);
        assert_eq!(s.fit(&u("https://a.test/docs")), Fit::In);
        assert_eq!(s.fit(&u("https://a.test/blog")), Fit::Outside);
        assert_eq!(s.fit(&u("https://a.test/docsx")), Fit::Outside);
        assert_eq!(s.fit(&u("https://b.test/docs/a")), Fit::Outside);
        assert_eq!(s.fit(&u("http://a.test/docs/a")), Fit::Outside);
        assert_eq!(s.fit(&u("https://a.test:8443/docs/a")), Fit::Outside);
        assert_eq!(s.fit(&u("https://a.test/docs/v1/x/y")), Fit::Excluded);
        assert_eq!(s.fit(&u("https://a.test/docs/guide.pdf")), Fit::Excluded);
        assert_eq!(
            s.fit(&u("https://a.test/docs/sub/guide.pdf")),
            Fit::In,
            "* stays within a segment"
        );
        let root = Scope::new(&u("https://a.test"), None, &[]).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(root.prefix(), "/");
        assert_eq!(root.fit(&u("https://a.test/anything")), Fit::In);
        let p =
            Scope::new(&u("https://a.test/"), Some("/api/"), &[]).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(p.fit(&u("https://a.test/docs/")), Fit::Outside);
        assert!(Scope::new(&u("https://a.test/"), Some("api"), &[]).is_err());
        assert!(Scope::new(&u("https://a.test/"), None, &["*.pdf".into()]).is_err());
        assert!(Scope::new(&u("file:///etc/"), None, &[]).is_err());
    }

    #[test]
    fn globs() {
        assert!(glob(b"/a/**", b"/a/b/c"));
        assert!(glob(b"/a/**/z", b"/a/b/c/z"));
        assert!(glob(b"/a/*/z", b"/a/b/z"));
        assert!(!glob(b"/a/*/z", b"/a/b/c/z"));
        assert!(glob(b"/**", b"/"));
        assert!(!glob(b"/a", b"/ab"));
    }
}
