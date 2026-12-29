//! A tab's history: navigation, `back` and `forward`.

use super::*;
use pageon_js::Place;
use std::rc::Rc;

/// Where a history move goes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum History {
    Push,
    Replace,
    /// `back`/`forward`: the index was moved already.
    Keep,
}

/// Who moves the tab through its history.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum By {
    /// The agent: no page can stop it.
    Agent,
    /// The page.
    Page,
    /// The page, which heard `navigate` for it already.
    Asked,
}

/// How a request changes the history.
pub(super) fn mode_of(nav: &NavRequest) -> History {
    if nav.reload {
        History::Keep
    } else if nav.replace {
        History::Replace
    } else {
        History::Push
    }
}

/// One entry of a tab's history: a URL of one document, with the page's state.
#[derive(Debug, Clone)]
pub(super) struct Entry {
    /// The entry as its documents know it. Entries of one document traverse in place.
    pub(super) place: Rc<Place>,
    /// The viewport scroll when the entry was left.
    pub(super) scroll: (f64, f64),
    /// The page added an entry from here without a user activation: the agent's `back` and
    /// `forward` skip it (Chrome's history-manipulation intervention).
    pub(super) skippable: bool,
}

impl Entry {
    pub(super) fn new(place: Rc<Place>) -> Self {
        Self {
            place,
            scroll: (0.0, 0.0),
            skippable: false,
        }
    }
}

/// Rounds of history calls, each an answer to the one before, that an action waits for.
const MAX_ROUNDS: usize = 32;
/// Documents a page's own moves through the history load per action.
const MAX_LOADS: usize = 3;

/// The most history entries a tab keeps (Chrome's figure); the oldest go first.
pub(super) const MAX_ENTRIES: usize = 50;

impl<'s, E: Env> Tab<'s, E> {
    /// Loads `nav` in place (the old page goes on success, stays on failure).
    pub(super) fn navigate(
        &mut self,
        initiator: Option<&pageon_net::Client>,
        nav: &NavRequest,
        mode: History,
        out: &mut Outcome,
    ) -> Result<(), ActionError> {
        self.navigate_with(initiator, nav, mode, out, None)
    }

    /// [`navigate`](Self::navigate), from a download's bytes when `preloaded` is set.
    pub(super) fn navigate_with(
        &mut self,
        initiator: Option<&pageon_net::Client>,
        nav: &NavRequest,
        mode: History,
        out: &mut Outcome,
        preloaded: Option<&Download>,
    ) -> Result<(), ActionError> {
        let shown = self.history[self.index].place.clone();
        self.navigate_from(shown, initiator, nav, mode, out, preloaded)
    }

    /// [`navigate_with`](Self::navigate_with), where the tab shows the entry `shown`.
    fn navigate_from(
        &mut self,
        shown: Rc<Place>,
        initiator: Option<&pageon_net::Client>,
        nav: &NavRequest,
        mode: History,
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
        let initial = self.history.len() == 1 && self.history[0].place.url == "about:blank";
        let mode = if initial && mode == History::Push {
            History::Replace
        } else {
            mode
        };
        let at = self.places(nav, mode);
        let arrival = (!initial).then(|| pageon_js::Arrival {
            from: shown.clone(),
            kind: match mode {
                _ if nav.reload => "reload",
                History::Push => "push",
                History::Replace => "replace",
                History::Keep => "traverse",
            },
        });
        let start = Start {
            initiator: initiator.map(|c| (c, nav)),
            keep: true,
            parent: None,
            delegate_tools: false,
            history: Some((&at, arrival.as_ref())),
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
                let (mut places, i) = at;
                let mut place = places.swap_remove(i);
                Rc::make_mut(&mut place).url.clone_from(&url);
                match mode {
                    History::Push => {
                        self.history[self.index].scroll = self.doc.js.scroll.viewport;
                        self.history.truncate(self.index + 1);
                        self.history.push(Entry::new(place));
                        self.trim_history();
                    }
                    History::Replace => self.history[self.index] = Entry::new(place),
                    History::Keep => self.history[self.index].place = place,
                }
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

    /// The history as `nav` makes it, and the index of its entry, for the scripts of the next
    /// document.
    fn places(&self, nav: &NavRequest, mode: History) -> crate::load::At {
        let mut places: Vec<_> = self.history.iter().map(|e| e.place.clone()).collect();
        let doc = self.doc_seq + 1;
        let mut place = Place::new(nav.url.clone(), doc, 0);
        place.shared.clone_from(&nav.shared);
        let mut i = self.index;
        match mode {
            History::Push => {
                places.truncate(i + 1);
                places.push(Rc::new(place));
                i += 1;
            }
            History::Replace => {
                let before = &places[i];
                if crate::frames::origin_of(&before.url) == crate::frames::origin_of(&nav.url) {
                    place.key.clone_from(&before.key);
                }
                places[i] = Rc::new(place);
            }
            // The entry stays, with its state.
            History::Keep => {
                let kept = Rc::make_mut(&mut places[i]);
                kept.doc = doc;
                if nav.shared.is_some() {
                    kept.shared.clone_from(&nav.shared);
                }
            }
        }
        (places, i)
    }

    /// Keeps at most [`MAX_ENTRIES`] and points at the last one. Entries a page added without
    /// a user activation go first, oldest first, so a page flooding the history cannot bury
    /// the agent's way back; then the oldest entries.
    pub(super) fn trim_history(&mut self) {
        let last = self.history.len().saturating_sub(1);
        while self.history.len() > MAX_ENTRIES {
            let drop = (0..last.min(self.history.len() - 1))
                .find(|&i| self.history[i].skippable)
                .unwrap_or(0);
            self.history.remove(drop);
        }
        self.index = self.history.len() - 1;
    }

    /// Tells the current document where it is in the tab's history.
    pub(super) fn sync_history(&self) {
        if let Some(live) = &self.doc.live {
            let places = self.history.iter().map(|e| e.place.clone()).collect();
            let mut engine = live.engine.borrow_mut();
            engine.set_history(live.realm, places, self.index);
        }
    }

    /// Applies what the main document asked of the history (`pushState`, `replaceState`,
    /// fragment navigations, `back`/`forward`/`go`), in order; in-place URL changes are
    /// reported as `navigated to "…" (same page)` unless the action loaded a document.
    pub(super) fn apply_history(&mut self, out: &mut Outcome) {
        // What a move brings, the round that made it takes up.
        if !std::mem::replace(&mut self.moving, true) {
            self.apply_history_ops(out);
            self.moving = false;
        }
        self.sync_history();
    }

    pub(super) fn apply_history_ops(&mut self, out: &mut Outcome) {
        // A page answering `popstate` or a load with more history calls is bounded here.
        let mut loads = 0;
        for _ in 0..MAX_ROUNDS {
            let Some(live) = self.doc.live.clone() else {
                return;
            };
            let ops = live.engine.borrow_mut().take_history(live.realm);
            if ops.is_empty() {
                break;
            }
            // A change of the address does not wait; a move through the history does.
            let (moves, changes): (Vec<_>, Vec<_>) = ops
                .into_iter()
                .partition(|o| matches!(o, pageon_js::HistoryOp::Traverse { .. }));
            for op in changes.into_iter().chain(moves) {
                match op {
                    pageon_js::HistoryOp::Push {
                        place,
                        scroll,
                        activated,
                    } => {
                        let current = &mut self.history[self.index];
                        current.scroll = scroll;
                        if !activated {
                            current.skippable = true;
                        }
                        self.history.truncate(self.index + 1);
                        let url = place.url.clone();
                        self.history.push(Entry::new(place));
                        self.trim_history();
                        self.moved_in_place(url, out);
                    }
                    pageon_js::HistoryOp::Replace(place) => {
                        let url = place.url.clone();
                        let before = std::mem::replace(&mut self.history[self.index].place, place);
                        if before.url != url {
                            self.moved_in_place(url, out);
                        }
                    }
                    pageon_js::HistoryOp::Traverse { delta, to, asked } => {
                        let i = match to {
                            Some(id) => self.history.iter().position(|e| e.place.id == id),
                            None => i32::try_from(self.index)
                                .ok()
                                .and_then(|i| usize::try_from(i.checked_add(delta)?).ok()),
                        };
                        if let Some(i) = i
                            && i < self.history.len()
                            && (self.history[i].place.doc == self.doc_seq || loads < MAX_LOADS)
                        {
                            loads += usize::from(self.history[i].place.doc != self.doc_seq);
                            let by = if asked { By::Asked } else { By::Page };
                            let _ = self.traverse_to(i, by, out);
                        }
                    }
                }
            }
            self.sync_history();
        }
    }

    /// The document's URL changed in place.
    pub(super) fn moved_in_place(&mut self, url: String, out: &mut Outcome) {
        let loaded = out.navigated.is_some() && !out.same_document;
        self.doc.final_url.clone_from(&url);
        out.navigated = Some(url);
        out.same_document = !loaded;
    }

    /// Goes to history entry `i`: in place (`popstate`) when it belongs to the current
    /// document, by loading its document (with its state) otherwise.
    pub(super) fn traverse_to(
        &mut self,
        i: usize,
        by: By,
        out: &mut Outcome,
    ) -> Result<(), ActionError> {
        let same = self.history[i].place.doc == self.doc_seq;
        if by != By::Asked
            && let Some(live) = self.doc.live.clone()
        {
            let goes = live
                .engine
                .borrow_mut()
                .may_traverse(live.realm, i, by == By::Agent);
            if !goes {
                return Ok(());
            }
        }
        if same && let Some(live) = self.doc.live.clone() {
            let shown = crate::Scroll::of(&live.engine.borrow(), live.realm);
            self.history[self.index].scroll = shown.viewport;
            self.index = i;
            let e = self.history[i].clone();
            let places = self.history.iter().map(|e| e.place.clone()).collect();
            let errors_before = live.engine.borrow().errors().len();
            live.engine
                .borrow_mut()
                .restore_history(live.realm, places, i, e.scroll);
            self.moved_in_place(e.place.url.clone(), out);
            // What the page does for it, such as loading the earlier view, is waited for.
            return self.after(0, &live, errors_before, out);
        }
        let nav = NavRequest::get(self.history[i].place.url.clone(), false);
        let before = self.index;
        self.history[before].scroll = self.doc.js.scroll.viewport;
        self.index = i;
        let shown = self.history[before].place.clone();
        let r = self.navigate_from(shown, None, &nav, History::Keep, out, None);
        if r.is_err() {
            self.index = before;
        }
        r
    }
}
