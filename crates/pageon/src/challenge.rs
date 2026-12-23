//! Challenge widgets (CAPTCHAs): which vendor's widget a page shows, read from where its
//! scripts and frames come from, never from the page's words (D117). pageon reports a widget
//! and hands it to a person (takeover); it never operates one for the agent.

use pageon_dom::{Edge, NodeId};
use pageon_layout::Layout;
use serde::{Deserialize, Serialize};
use url::Url;

use crate::Document;

/// A vendor's widget on the page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Challenge {
    /// `turnstile`, `recaptcha`, `hcaptcha`, `aws-waf`, `arkose` or `friendly-captcha`.
    pub provider: String,
    /// A widget frame is shown: a person may have to act. `false`: only the vendor's script
    /// (or an invisible widget) is there, which may still ask later.
    pub person: bool,
    /// The origin of the widget's frame, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    /// The widget's response field holds a token: it was solved. The token itself is never
    /// read out.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cleared: bool,
    /// The task's policy refused a request to the vendor: the option that grants it
    /// (`--read-origin https://…`, or `--origin https://…` for a write).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant: Option<String>,
}

impl std::fmt::Display for Challenge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.provider)?;
        f.write_str(if self.cleared {
            " widget (cleared)"
        } else if self.person {
            " widget"
        } else {
            " widget (no person needed yet)"
        })?;
        if let Some(o) = &self.origin {
            write!(f, " in {o}")?;
        }
        if let Some(g) = &self.grant {
            write!(f, "; the policy refused its vendor: grant it with {g}")?;
        }
        Ok(())
    }
}

/// Vendors by the host they serve their widget from (or a subdomain of it) and a path prefix.
/// Only documented, vendor-owned origins: a site's own copy of a script reports nothing.
const PROVIDERS: &[(&str, &str, &str)] = &[
    ("turnstile", "challenges.cloudflare.com", "/turnstile/"),
    (
        "turnstile",
        "challenges.cloudflare.com",
        "/cdn-cgi/challenge-platform/",
    ),
    ("recaptcha", "www.google.com", "/recaptcha/"),
    ("recaptcha", "www.recaptcha.net", "/recaptcha/"),
    ("hcaptcha", "hcaptcha.com", "/"),
    ("aws-waf", "awswaf.com", "/"),
    ("arkose", "arkoselabs.com", "/"),
    ("friendly-captcha", "frcapi.com", "/"),
    ("friendly-captcha", "friendlycaptcha.com", "/"),
];

/// The fields vendors fill with their token once a widget is solved, by vendor. hCaptcha
/// fills `g-recaptcha-response` too; it only counts for a reCAPTCHA widget on the page.
const FIELDS: &[(&str, &str)] = &[
    ("cf-turnstile-response", "turnstile"),
    ("g-recaptcha-response", "recaptcha"),
    ("h-captcha-response", "hcaptcha"),
    ("frc-captcha-response", "friendly-captcha"),
    ("frc-captcha-solution", "friendly-captcha"),
];

/// The vendor serving `url`, if any.
pub(crate) fn provider(url: &str) -> Option<&'static str> {
    let u = Url::parse(url).ok()?;
    if u.scheme() != "https" {
        return None;
    }
    let host = u.host_str()?;
    PROVIDERS.iter().find_map(|&(name, h, path)| {
        let host_ok = host == h || host.strip_suffix(h).is_some_and(|p| p.ends_with('.'));
        (host_ok && u.path().starts_with(path)).then_some(name)
    })
}

/// The widgets in `doc` and its frames, one per vendor, in the order found. `layout` is the
/// document's layout: a widget frame needs a person only when it is rendered on the page.
pub fn detect(doc: &Document, layout: Option<&Layout>) -> Vec<Challenge> {
    let mut found = widgets(doc, layout);
    let mut solved = Vec::new();
    responses(doc, 0, &mut solved);
    for c in &mut found {
        c.cleared = solved.iter().any(|(p, _)| *p == c.provider);
    }
    found
}

/// The tokens solved widgets left in `doc`'s response fields: values to redact, never to show.
pub(crate) fn tokens(doc: &Document) -> Vec<String> {
    let mut found = Vec::new();
    responses(doc, 0, &mut found);
    found.into_iter().map(|(_, v)| v).collect()
}

fn widgets(doc: &Document, layout: Option<&Layout>) -> Vec<Challenge> {
    let mut found: Vec<Challenge> = Vec::new();
    let mut add = |c: Challenge| match found.iter_mut().find(|f| f.provider == c.provider) {
        Some(f) => {
            if c.person && !f.person {
                *f = c;
            } else if f.origin.is_none() {
                f.origin = c.origin;
            }
        }
        None => found.push(c),
    };
    walk(doc, layout, 0, &mut add);
    found
}

fn walk(doc: &Document, layout: Option<&Layout>, depth: usize, add: &mut impl FnMut(Challenge)) {
    let base = Url::parse(doc.final_url()).ok();
    let dom = doc.dom();
    for e in dom.traverse(dom.root()) {
        let Edge::Enter(id) = e else { continue };
        let Some(n) = dom.get(id) else { continue };
        if !n.is_html("script") {
            continue;
        }
        let Some(src) = n.attr("src") else { continue };
        let url = match &base {
            Some(b) => b.join(src.trim()).map(|u| u.to_string()).ok(),
            None => Some(src.to_string()),
        };
        if let Some(p) = url.as_deref().and_then(provider) {
            add(Challenge {
                provider: p.into(),
                person: false,
                origin: None,
                cleared: false,
                grant: None,
            });
        }
    }
    for f in doc.frames() {
        if let Some(p) = provider(f.url()) {
            let person = !invisible(f.url()) && shown(layout, f.owner());
            add(Challenge {
                provider: p.into(),
                person,
                origin: Some(f.origin().to_string()),
                cleared: false,
                grant: None,
            });
        }
        // Frames inside frames (a sign-in form embedded by its site): no layout of theirs here.
        if depth < 3
            && let Some(child) = f.document()
        {
            walk(child, None, depth + 1, add);
        }
    }
}

/// The filled response fields in `doc` (shadow trees and frames included): vendor and value.
fn responses(doc: &Document, depth: usize, out: &mut Vec<(&'static str, String)>) {
    let dom = doc.dom();
    let mut stack = vec![dom.root()];
    while let Some(root) = stack.pop() {
        for e in dom.traverse(root) {
            let Edge::Enter(id) = e else { continue };
            if let Some(s) = dom.shadow_root(id) {
                stack.push(s);
            }
            let Some(n) = dom.get(id) else { continue };
            if !(n.is_html("input") || n.is_html("textarea")) {
                continue;
            }
            let Some(&(_, p)) = n
                .attr("name")
                .and_then(|name| FIELDS.iter().find(|(f, _)| *f == name))
            else {
                continue;
            };
            let v = pageon_dom::forms::value(dom, id);
            if !v.trim().is_empty() {
                out.push((p, v));
            }
        }
    }
    if depth < 3 {
        for f in doc.frames() {
            if let Some(child) = f.document() {
                responses(child, depth + 1, out);
            }
        }
    }
}

/// What grants a request the task's policy refused, when it went to a challenge vendor.
pub(crate) fn refused_vendor(r: &pageon_net::RequestEntry) -> Option<(&'static str, String)> {
    let pageon_net::Outcome::Blocked(_) = &r.outcome else {
        return None;
    };
    let p = provider(&r.url)?;
    let origin = Url::parse(&r.url).ok()?.origin().ascii_serialization();
    let flag = if crate::policy::is_write(&r.method) {
        "--origin"
    } else {
        "--read-origin"
    };
    Some((p, format!("{flag} {origin}")))
}

/// A widget the vendor renders without anything to click (reCAPTCHA v3's badge, invisible
/// widgets).
fn invisible(url: &str) -> bool {
    Url::parse(url).is_ok_and(|u| {
        u.query_pairs()
            .chain(
                u.fragment()
                    .map(|f| url::form_urlencoded::parse(f.as_bytes()))
                    .into_iter()
                    .flatten(),
            )
            .any(|(k, v)| k == "size" && v == "invisible")
    })
}

/// The `<iframe>` is rendered on the page: a box of at least 10 × 10 px that is not moved
/// off the page and not hidden. Without a layout, a frame counts as shown.
fn shown(layout: Option<&Layout>, owner: NodeId) -> bool {
    let Some(l) = layout else { return true };
    let Some(r) = l.box_of(owner) else {
        return false;
    };
    r.width >= 10.0
        && r.height >= 10.0
        && r.x + r.width > 0.0
        && r.y + r.height > 0.0
        && l.style(owner, "visibility").as_deref() != Some("hidden")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn providers_come_from_vendor_origins_only() {
        let yes = [
            (
                "https://challenges.cloudflare.com/turnstile/v0/api.js",
                "turnstile",
            ),
            ("https://www.google.com/recaptcha/api.js", "recaptcha"),
            (
                "https://www.recaptcha.net/recaptcha/api2/anchor",
                "recaptcha",
            ),
            ("https://js.hcaptcha.com/1/api.js", "hcaptcha"),
            ("https://newassets.hcaptcha.com/captcha/v1/x", "hcaptcha"),
            ("https://abc.token.awswaf.com/x/jsapi.js", "aws-waf"),
            ("https://client-api.arkoselabs.com/v2/api.js", "arkose"),
        ];
        for (u, p) in yes {
            assert_eq!(provider(u), Some(p), "{u}");
        }
        for u in [
            "https://shop.example/recaptcha/api.js",
            "https://www.google.com/search?q=recaptcha",
            "https://nothcaptcha.com/1/api.js",
            "http://www.google.com/recaptcha/api.js",
            "https://challenges.cloudflare.com/other",
        ] {
            assert_eq!(provider(u), None, "{u}");
        }
    }

    #[test]
    fn invisible_widgets_say_so_in_their_url() {
        assert!(invisible(
            "https://www.google.com/recaptcha/api2/anchor?k=x&size=invisible"
        ));
        assert!(!invisible(
            "https://www.google.com/recaptcha/api2/anchor?k=x&size=normal"
        ));
    }
}
