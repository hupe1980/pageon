//! Where the code of the operator takes part in a tab: the same for a tab in this process and
//! for one in a caged process, whose own environment knows no hooks.

use std::rc::Rc;

use pageon_env::{Acting, Hooks};

use crate::{Action, ActionError, LoadOptions, Outcome};

/// Most of a page that the operator's code gets to read, in tokens.
pub(crate) const TOKENS: usize = 100_000;

type Asked<'a> = Option<&'a Rc<dyn Hooks>>;

/// A page as the operator's code sees it.
pub(crate) trait Shown {
    /// Its address and title.
    fn at(&mut self) -> Option<(String, String)>;
    /// Its text, as Markdown.
    fn text(&mut self) -> String;
    /// The agent's line of an element.
    fn line(&mut self, reference: &str) -> Option<String>;
}

/// Adds the scripts that run in pages.
pub(crate) fn scripts(hooks: Asked<'_>, options: &mut LoadOptions) {
    let all = hooks.iter().flat_map(|h| h.page_scripts());
    options.init_scripts.extend(all.filter_map(|s| {
        // Its addresses were checked when it was loaded.
        let urls = s.urls.iter().cloned();
        let urls = urls.map(crate::scripted::Pattern::try_from);
        Some(crate::load::InitScript {
            id: s.id.clone(),
            source: s.source.clone(),
            world: None,
            urls: urls.collect::<Result<_, _>>().ok()?,
        })
    }));
}

/// Asks about an action of the agent.
pub(crate) fn ask(
    hooks: Asked<'_>,
    page: &mut dyn Shown,
    action: &Action,
) -> Result<(), ActionError> {
    let Some(hooks) = hooks else {
        return Ok(());
    };
    let text = action.to_string();
    let kind = text.split_whitespace().next().unwrap_or_default();
    let mut show = || Acting {
        url: page.at().map(|(url, _)| url).unwrap_or_default(),
        text: text.clone(),
        target: action.target().and_then(|r| page.line(r)),
    };
    hooks.action(kind, &mut show).map_err(ActionError::Refused)
}

/// What is said about the document the page shows now.
pub(crate) fn notes(hooks: Asked<'_>, page: &mut dyn Shown) -> Vec<String> {
    let Some(hooks) = hooks else {
        return Vec::new();
    };
    let Some((url, title)) = page.at() else {
        return Vec::new();
    };
    hooks.page(&url, &mut || (title.clone(), page.text()))
}

/// Adds the notes when an action opened another document.
pub(crate) fn note(hooks: Asked<'_>, page: &mut dyn Shown, done: &mut Outcome) {
    if done.navigated.is_some() && !done.same_document {
        done.notes.extend(notes(hooks, page));
    }
}
