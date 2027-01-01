//! What a page lacks because its scripts did not load, and why one that shows nothing is empty.
//! A page cannot say either itself.

use pageon_dom::Edge;
use pageon_js::{PageError, PageErrorKind};
use url::Url;

use crate::Document;

/// Most characters kept of a message. The header shows fewer, cut once secrets are hidden.
const MAX: usize = 2000;
/// Most characters of an address; the name of the file stands at its end.
const MAX_ADDRESS: usize = 60;

/// What the header marks of a view say, neither quoted nor cut.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Missing {
    /// The first script of the page's own site that did not load, `/app.js HTTP 404`, and how
    /// many more there are.
    pub(crate) script: Option<(String, usize)>,
    /// Why the page shows nothing, should it show nothing.
    pub(crate) empty: Option<String>,
}

impl Missing {
    pub(crate) fn of(doc: &Document) -> Self {
        let top = Url::parse(doc.final_url()).ok();
        let site = top.as_ref().map(pageon_net::site::site);
        // A page that works has no errors: this costs it nothing.
        let errors: Vec<&PageError> = crate::capture::frame_documents(doc)
            .into_iter()
            .flatten()
            .flat_map(Document::errors)
            .collect();
        let mut own: Vec<(&PageError, Url)> = Vec::new();
        for e in errors.iter().filter(|e| failed(e)) {
            if let Ok(u) = Url::parse(&e.source)
                && Some(pageon_net::site::site(&u)) == site
                && !own.iter().any(|(_, known)| *known == u)
            {
                own.push((e, u));
            }
        }
        if let Some((e, _)) = own.first() {
            return Self {
                script: Some((said(e, top.as_ref()), own.len() - 1)),
                empty: None,
            };
        }
        let off = doc.js.off
            && doc
                .dom()
                .traverse(doc.dom().root())
                .any(|e| matches!(e, Edge::Enter(id) if doc.dom().get(id).and_then(|n| n.local_name()) == Some("script")));
        let empty = if off {
            Some("scripts are off".to_owned())
        } else {
            // What did not load explains more than an error that may follow from it.
            let first = |kind| doc.errors().iter().find(|e| e.kind == kind);
            first(PageErrorKind::Load)
                .or_else(|| {
                    doc.errors()
                        .iter()
                        .find(|e| e.kind != PageErrorKind::Policy)
                })
                .map(|e| said(e, top.as_ref()))
        };
        Self {
            script: None,
            empty,
        }
    }
}

/// A script that is not there, and is not on its way either.
fn failed(e: &PageError) -> bool {
    e.kind == PageErrorKind::Load && !e.late()
}

/// `/app.js HTTP 404` for a script that did not load, the message of any other error.
fn said(e: &PageError, top: Option<&Url>) -> String {
    let cause = e.cause();
    let text: String = match Url::parse(&e.source) {
        Ok(u) if e.kind == PageErrorKind::Load && u.has_host() => {
            format!("{} {cause}", address(&u, top))
        }
        _ => cause.into_owned(),
    };
    text.chars().take(MAX).collect()
}

/// The path, after the host when that is not the page's. No query: it may hold a token.
fn address(u: &Url, top: Option<&Url>) -> String {
    let path = u.path();
    let path = if path.chars().count() > MAX_ADDRESS {
        // Cut between names only: half a secret would not be found.
        let name = path.rsplit('/').next().unwrap_or_default();
        if name.chars().count() > MAX_ADDRESS {
            "/…".to_owned()
        } else {
            format!("/…/{name}")
        }
    } else {
        path.to_owned()
    };
    match u.host_str() {
        Some(h) if top.is_none_or(|t| t.origin() != u.origin()) => format!("{h}{path}"),
        _ => path,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_keeps_the_name_of_the_file() {
        let url = |s: &str| Url::parse(s).unwrap_or_else(|e| panic!("{e}"));
        let top = url("https://a.test/x");
        let of = |s: &str| address(&url(s), Some(&top));
        assert_eq!(of("https://a.test/js/app.js?token=1"), "/js/app.js");
        assert_eq!(of("https://cdn.test/app.js"), "cdn.test/app.js");
        let deep = format!("https://a.test/{}/app.js", "d/".repeat(60));
        assert_eq!(of(&deep), "/…/app.js");
        assert_eq!(of(&format!("https://a.test/{}", "k".repeat(70))), "/…");
    }
}
