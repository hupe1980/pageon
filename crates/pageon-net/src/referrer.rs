//! How much of a page's address its requests carry (Referrer Policy).

use url::Url;

use crate::{Client, site};

/// Longest address sent whole; of a longer one, only the origin goes.
const MAX_WHOLE: usize = 4096;

/// A referrer policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReferrerPolicy {
    /// Nothing.
    NoReferrer,
    /// The whole address, but nothing from https to http.
    NoReferrerWhenDowngrade,
    /// The whole address within the origin, nothing elsewhere.
    SameOrigin,
    /// The origin.
    Origin,
    /// The origin, but nothing from https to http.
    StrictOrigin,
    /// The whole address within the origin, the origin elsewhere.
    OriginWhenCrossOrigin,
    /// The same, but nothing from https to http: what counts where nothing is said.
    #[default]
    StrictOriginWhenCrossOrigin,
    /// The whole address.
    UnsafeUrl,
}

impl ReferrerPolicy {
    /// A policy's name, in any case; `None` for anything else, the empty string too.
    pub fn parse(name: &str) -> Option<Self> {
        let all = [
            Self::NoReferrer,
            Self::NoReferrerWhenDowngrade,
            Self::SameOrigin,
            Self::Origin,
            Self::StrictOrigin,
            Self::OriginWhenCrossOrigin,
            Self::StrictOriginWhenCrossOrigin,
            Self::UnsafeUrl,
        ];
        let name = name.trim();
        all.into_iter()
            .find(|p| p.as_str().eq_ignore_ascii_case(name))
    }

    /// Its name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NoReferrer => "no-referrer",
            Self::NoReferrerWhenDowngrade => "no-referrer-when-downgrade",
            Self::SameOrigin => "same-origin",
            Self::Origin => "origin",
            Self::StrictOrigin => "strict-origin",
            Self::OriginWhenCrossOrigin => "origin-when-cross-origin",
            Self::StrictOriginWhenCrossOrigin => "strict-origin-when-cross-origin",
            Self::UnsafeUrl => "unsafe-url",
        }
    }

    /// The policy of a `<meta name="referrer">`, which has older names too.
    pub fn of_meta(content: &str) -> Option<Self> {
        match content.trim().to_ascii_lowercase().as_str() {
            "never" => Some(Self::NoReferrer),
            "default" => Some(Self::default()),
            "always" => Some(Self::UnsafeUrl),
            "origin-when-crossorigin" => Some(Self::OriginWhenCrossOrigin),
            name => Self::parse(name),
        }
    }

    /// What an element says for its own requests: `rel="noreferrer"`, else `referrerpolicy`.
    pub fn of_element(rel: Option<&str>, policy: Option<&str>) -> Option<Self> {
        let none = rel.is_some_and(|r| {
            r.split_ascii_whitespace()
                .any(|t| t.eq_ignore_ascii_case("noreferrer"))
        });
        if none {
            return Some(Self::NoReferrer);
        }
        policy.and_then(Self::parse)
    }

    /// The policy of a response's `Referrer-Policy` headers: the last one known here.
    pub fn of_headers(headers: &[(String, String)]) -> Option<Self> {
        headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case("referrer-policy"))
            .flat_map(|(_, v)| v.split(','))
            .filter_map(Self::parse)
            .next_back()
    }

    /// What of the address `from` a request to `to` carries.
    pub fn sends(self, from: &Url, to: &Url) -> Option<Url> {
        if !matches!(from.scheme(), "http" | "https") {
            return None;
        }
        let same = site::same_origin(from, to);
        let down = from.scheme() == "https" && !site::trustworthy(to);
        let whole = match self {
            Self::NoReferrer => return None,
            Self::NoReferrerWhenDowngrade | Self::StrictOrigin if down => return None,
            Self::SameOrigin if !same => return None,
            Self::StrictOriginWhenCrossOrigin if !same && down => return None,
            Self::NoReferrerWhenDowngrade | Self::UnsafeUrl | Self::SameOrigin => true,
            Self::Origin | Self::StrictOrigin => false,
            Self::OriginWhenCrossOrigin | Self::StrictOriginWhenCrossOrigin => same,
        };
        let mut out = from.clone();
        out.set_fragment(None);
        let _ = out.set_username("");
        let _ = out.set_password(None);
        if !whole || out.as_str().len() > MAX_WHOLE {
            out.set_path("/");
            out.set_query(None);
        }
        Some(out)
    }
}

/// The address a request of `client` starts from; `own` in its place, where a script gave one.
/// A document of an opaque origin gives none.
pub(crate) fn source(client: &Client, own: Option<&Url>) -> Option<Url> {
    (!client.opaque()).then(|| own.unwrap_or(&client.url).clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sent(policy: &str, from: &str, to: &str) -> Option<String> {
        let (from, to) = (Url::parse(from).unwrap(), Url::parse(to).unwrap());
        let policy = ReferrerPolicy::parse(policy).unwrap();
        policy.sends(&from, &to).map(|u| u.to_string())
    }

    #[test]
    fn each_policy_sends_what_it_allows() {
        let page = "https://u:p@a.test/p?token=1#f";
        let (whole, origin) = (Some("https://a.test/p?token=1"), Some("https://a.test/"));
        // Same origin, another one, http.
        for (policy, same, cross, down) in [
            ("no-referrer", None, None, None),
            ("no-referrer-when-downgrade", whole, whole, None),
            ("same-origin", whole, None, None),
            ("origin", origin, origin, origin),
            ("strict-origin", origin, origin, None),
            ("origin-when-cross-origin", whole, origin, origin),
            ("strict-origin-when-cross-origin", whole, origin, None),
            ("Unsafe-URL", whole, whole, whole),
        ] {
            let to = |u| sent(policy, page, u);
            assert_eq!(to("https://a.test/x").as_deref(), same, "{policy}");
            assert_eq!(to("https://b.test/x").as_deref(), cross, "{policy}");
            assert_eq!(to("http://b.test/x").as_deref(), down, "{policy}");
        }
        assert_eq!(
            sent("unsafe-url", "data:text/html,x", "https://b.test/"),
            None
        );
        let long = format!("https://a.test/{}", "x".repeat(MAX_WHOLE));
        assert_eq!(
            sent("unsafe-url", &long, "https://a.test/").as_deref(),
            origin
        );
    }

    #[test]
    fn where_a_policy_comes_from() {
        let headers = |v: &[&str]| -> Option<ReferrerPolicy> {
            let h: Vec<_> = v
                .iter()
                .map(|v| ("Referrer-Policy".to_string(), v.to_string()))
                .collect();
            ReferrerPolicy::of_headers(&h)
        };
        assert_eq!(headers(&[]), None);
        assert_eq!(
            headers(&["no-referrer, strict-origin, new-one"]),
            Some(ReferrerPolicy::StrictOrigin)
        );
        assert_eq!(
            headers(&["origin", "no-referrer"]),
            Some(ReferrerPolicy::NoReferrer)
        );
        let of = ReferrerPolicy::of_element;
        assert_eq!(
            of(Some("noopener NoReferrer"), Some("unsafe-url")),
            Some(ReferrerPolicy::NoReferrer)
        );
        assert_eq!(of(None, Some("origin")), Some(ReferrerPolicy::Origin));
        assert_eq!(of(Some("noopener"), Some("")), None);
        assert_eq!(
            ReferrerPolicy::of_meta(" never "),
            Some(ReferrerPolicy::NoReferrer)
        );
    }
}
