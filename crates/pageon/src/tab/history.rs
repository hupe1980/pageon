//! A tab's history: navigation, `back` and `forward`.

use super::*;
use crate::moves::{By, Went};
use std::rc::Rc;

/// The agent or a person goes to another address.
pub(super) const USER: Enter = Enter::Push { activated: true };

/// How a request changes the history.
pub(super) fn mode_of(nav: &NavRequest) -> Enter {
    if nav.reload {
        Enter::Keep
    } else if nav.replace {
        Enter::Replace
    } else {
        // Whoever opens another document may be left behind by going back.
        USER
    }
}

/// The history that the page of `doc` moves in, with `doc` where it came from in the end.
pub(super) fn steps_of(doc: &Document) -> Rc<RefCell<Steps>> {
    let steps = doc.page.as_ref().map(|p| p.steps.clone());
    let steps = steps.unwrap_or_default();
    steps.borrow_mut().landed(&[], &doc.final_url);
    steps
}

/// Documents a page's own moves through the history load per action.
const MAX_LOADS: usize = 3;

impl<'s, E: Env> Tab<'s, E> {
    /// Loads `nav` in place (the old page goes on success, stays on failure).
    pub(super) fn navigate(
        &mut self,
        initiator: Option<&pageon_net::Client>,
        nav: &NavRequest,
        mode: Enter,
        out: &mut Outcome,
    ) -> Result<(), ActionError> {
        self.navigate_with(initiator, nav, mode, out, None)
    }

    /// [`navigate`](Self::navigate), from a download's bytes when `preloaded` is set.
    pub(super) fn navigate_with(
        &mut self,
        initiator: Option<&pageon_net::Client>,
        nav: &NavRequest,
        mode: Enter,
        out: &mut Outcome,
        preloaded: Option<&Download>,
    ) -> Result<(), ActionError> {
        let steps = self.steps.borrow().clone();
        let shown = steps.root().place.clone();
        self.navigate_from((steps, shown), initiator, nav, mode, out, preloaded)
    }

    /// [`navigate_with`](Self::navigate_with), from a step of the history while the tab still
    /// shows the entry `shown`.
    fn navigate_from(
        &mut self,
        (steps, shown): (Steps, Rc<pageon_js::Place>),
        initiator: Option<&pageon_net::Client>,
        nav: &NavRequest,
        mode: Enter,
        out: &mut Outcome,
        preloaded: Option<&Download>,
    ) -> Result<(), ActionError> {
        let page = self.doc.page.clone();
        let env = self.session.env();
        if page.as_ref().is_some_and(|p| p.asks_to_stay(env)) {
            out.dialogs.push(pageon_js::Dialog {
                kind: "beforeunload".into(),
                message: String::new(),
                answer: None,
                accepted: true,
            });
        }
        // Until here, requests are the old page's.
        self.take_requests(out);
        // The page saves what it has before the next one starts.
        let left = std::cell::Cell::new(false);
        let commit = || {
            left.set(true);
            if let Some(p) = &page {
                p.is_left(0, env);
            }
        };
        // A new tab's initial `about:blank` is replaced by its first page (as Chrome).
        let initial = steps.all.len() == 1 && shown.url == "about:blank";
        let mode = if initial && matches!(mode, Enter::Push { .. }) {
            Enter::Replace
        } else {
            mode
        };
        let mut steps = steps;
        if matches!(mode, Enter::Push { .. }) {
            steps.scrolled(&[], self.doc.js.scroll.viewport);
        }
        let mut next = steps.next(&[], mode, self.doc_seq + 1, &nav.url, "");
        if let Some(state) = &nav.shared {
            next.share(&[], state);
        }
        let at = next.at(&[]);
        let arrival = (!initial).then(|| pageon_js::Arrival {
            from: shown.clone(),
            kind: match mode {
                _ if nav.reload => "reload",
                Enter::Push { .. } => "push",
                Enter::Replace => "replace",
                _ => "traverse",
            },
        });
        let start = Start {
            initiator: initiator.map(|c| (c, nav)),
            keep: true,
            parent: None,
            delegate_tools: false,
            steps: Some(&next),
            history: at.as_ref().map(|at| (at, arrival.as_ref())),
            preloaded,
            place: Some(&self.place),
            commit: Some(&commit),
            ..Default::default()
        };
        self.session.keep_code(&crate::frames::origin_of(&nav.url));
        let loaded = crate::load::open(
            &nav.url,
            self.session.env(),
            self.session.net(),
            self.options.clone(),
            start,
        );
        if loaded.is_err()
            && left.get()
            && let Some(p) = &page
        {
            p.stays();
        }
        let loaded = loaded.map_err(ActionError::Navigation)?;
        match loaded {
            Loaded::Page(mut doc) => {
                let url = doc.final_url.clone();
                out.dialogs.append(&mut doc.js.dialogs);
                out.popups.append(&mut doc.js.popups);
                out.errors.extend(doc.js.errors.iter().cloned());
                out.settled = Settle {
                    virtual_ms: doc.summary.virtual_ms,
                    pending_timers: doc.summary.pending_timers,
                };
                self.doc_seq += 1;
                self.steps = steps_of(&doc);
                self.session.seen(doc.loaded_at);
                self.session.shows(&doc, self.place.id);
                let mut doc = *doc;
                doc.set_images(self.images.clone());
                out.http_status = doc.http_status();
                out.refusal.clone_from(&doc.refusal);
                self.close_streams();
                self.doc = doc;
                if let Some(page) = self.doc.page.clone() {
                    self.keep_files(&page, out);
                }
                self.take_requests(out);
                out.navigated = Some(url);
                out.same_document = false;
                // History changes the new page made while loading.
                self.apply_history(out);
            }
            Loaded::Download(mut d) => {
                d.handle = format!("download:{}", self.downloads.len() + 1);
                if out.downloads.len() < pageon_js::MAX_PER_ACTION {
                    out.downloads.push(d.clone());
                    self.downloads.push(d);
                } else {
                    out.downloads_more += 1;
                }
            }
        }
        Ok(())
    }

    /// The step that the agent's `back` or `forward` goes to. Steps that a page made without a
    /// user activation are skipped, so that it cannot hold the agent (Chrome's
    /// history-manipulation intervention), and so are those of frames that are not there.
    pub(super) fn next_step(&self, back: bool) -> Option<usize> {
        let steps = self.steps.borrow();
        let mut ways: Vec<_> = Vec::new();
        if let Some(page) = &self.doc.page {
            ways.extend(page.ways());
        }
        let moves = |i: usize| {
            let all = steps.changes(i);
            all.iter()
                .any(|c| c.way.is_empty() || ways.contains(&c.way))
        };
        let on = |i: usize| {
            if back {
                i.checked_sub(1)
            } else {
                Some(i + 1).filter(|&j| j < steps.all.len())
            }
        };
        let mut next = on(steps.index);
        let mut last = None;
        while let Some(i) = next {
            if moves(i) {
                last = Some(i);
                if !steps.all[i].skippable {
                    break;
                }
            }
            next = on(i);
        }
        last
    }

    /// Applies what the documents did to the history, tells of it, and loads the step they ask
    /// for if it is of another document. In-place URL changes of the tab's document are reported
    /// as `navigated to "…" (same page)` unless the action loaded a document.
    pub(super) fn apply_history(&mut self, out: &mut Outcome) {
        // What a load brings, the round that made it takes up.
        let outer = !std::mem::replace(&mut self.moving, true);
        for _ in 0..=MAX_LOADS {
            let Some(page) = self.doc.page.clone() else {
                break;
            };
            page.apply_history(&mut self.doc);
            self.tell_changes(&page, out);
            if !outer {
                return;
            }
            let Some(i) = page.leaves_for.take() else {
                break;
            };
            let _ = self.load_step(i, out);
        }
        self.moving = false;
    }

    /// Reports the addresses that changed without a load.
    fn tell_changes(&self, page: &crate::frames::Page, out: &mut Outcome) {
        for c in page.changes.take() {
            if c.way.is_empty() {
                let loaded = out.navigated.is_some() && !out.same_document;
                out.navigated = Some(c.to);
                out.same_document = !loaded;
            } else if c.moved {
                out.frames.push(MovedFrame {
                    from: c.from,
                    to: c.to,
                    loaded: true,
                });
            }
        }
    }

    /// Loads the document of step `i`.
    fn load_step(&mut self, i: usize, out: &mut Outcome) -> Result<(), ActionError> {
        let mut steps = self.steps.borrow().clone();
        let shown = steps.root().place.clone();
        steps.go(i);
        let nav = NavRequest::get(steps.root().place.url.clone(), false);
        self.navigate_from((steps, shown), None, &nav, Enter::Keep, out, None)
    }

    /// Takes the tab to step `i` of its history, for the agent.
    pub(super) fn traverse_to(&mut self, i: usize, out: &mut Outcome) -> Result<(), ActionError> {
        let Some(page) = self.doc.page.clone() else {
            return Ok(());
        };
        let live = self.doc.live.as_ref();
        let errors_before = live.map_or(0, |l| l.engine.borrow().errors().len());
        match page.go(&mut self.doc, i, By::Agent) {
            Went::Nowhere | Went::Refused => Ok(()),
            Went::Elsewhere => self.load_step(i, out),
            Went::There => {
                self.tell_changes(&page, out);
                let top = self.live(0)?;
                self.after(0, &top, errors_before, out)
            }
        }
    }
}
