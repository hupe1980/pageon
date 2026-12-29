//! A tab's history: navigation, `back` and `forward`.

use super::*;

/// Where a history move goes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum History {
    Push,
    Replace,
    /// `back`/`forward`: the index was moved already.
    Keep,
}

/// One entry of a tab's history: a URL of one document, with the page's state.
#[derive(Debug, Clone)]
pub(super) struct Entry {
    pub(super) url: String,
    /// `history.state`, serialized.
    pub(super) state: Option<pageon_js::SavedState>,
    /// The document it belongs to: entries of one document traverse in place.
    pub(super) doc: u64,
    /// The viewport scroll when the entry was left.
    pub(super) scroll: (f64, f64),
    /// The page added an entry from here without a user activation: the agent's `back` and
    /// `forward` skip it (Chrome's history-manipulation intervention).
    pub(super) skippable: bool,
}

impl Entry {
    pub(super) fn new(url: String, doc: u64) -> Self {
        Self {
            url,
            state: None,
            doc,
            scroll: (0.0, 0.0),
            skippable: false,
        }
    }
}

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
        // A traversal restores the entry's state for the new document's scripts.
        let restored = (mode == History::Keep)
            .then(|| self.history[self.index].state.clone())
            .flatten();
        let start = Start {
            initiator: initiator.map(|c| (c, nav)),
            keep: true,
            parent: None,
            delegate_tools: false,
            history: restored.as_ref(),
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
                let seq = self.doc_seq;
                // A new tab's initial `about:blank` is replaced by its first page (as Chrome).
                let initial = self.history.len() == 1 && self.history[0].url == "about:blank";
                let mode = if initial && mode == History::Push {
                    History::Replace
                } else {
                    mode
                };
                match mode {
                    History::Push => {
                        self.history[self.index].scroll = self.doc.js.scroll.viewport;
                        self.history.truncate(self.index + 1);
                        self.history.push(Entry::new(url.clone(), seq));
                        self.trim_history();
                    }
                    History::Replace => self.history[self.index] = Entry::new(url.clone(), seq),
                    History::Keep => {
                        let e = &mut self.history[self.index];
                        e.url.clone_from(&url);
                        e.doc = seq;
                    }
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
            let (index, len) = (self.index, self.history.len());
            live.engine.borrow_mut().set_history(
                live.realm,
                u32::try_from(index).unwrap_or(u32::MAX),
                u32::try_from(len).unwrap_or(u32::MAX),
            );
        }
    }

    /// Applies what the main document asked of the history (`pushState`, `replaceState`,
    /// fragment navigations, `back`/`forward`/`go`), in order; in-place URL changes are
    /// reported as `navigated to "…" (same page)` unless the action loaded a document.
    pub(super) fn apply_history(&mut self, out: &mut Outcome) {
        self.history_depth += 1;
        self.apply_history_ops(out);
        self.history_depth -= 1;
        self.sync_history();
    }

    pub(super) fn apply_history_ops(&mut self, out: &mut Outcome) {
        // A page answering `popstate` or a load with more history calls is bounded here.
        for _ in 0..16 {
            let Some(live) = self.doc.live.clone() else {
                return;
            };
            let ops = live.engine.borrow_mut().take_history(live.realm);
            if ops.is_empty() {
                break;
            }
            for op in ops {
                match op {
                    pageon_js::HistoryOp::Push {
                        url,
                        state,
                        activated,
                    } => {
                        let current = &mut self.history[self.index];
                        current.scroll = self.doc.js.scroll.viewport;
                        if !activated {
                            current.skippable = true;
                        }
                        self.history.truncate(self.index + 1);
                        let mut e = Entry::new(self.redact(url.clone()), self.doc_seq);
                        e.state = state;
                        self.history.push(e);
                        self.trim_history();
                        self.moved_in_place(url, out);
                    }
                    pageon_js::HistoryOp::Replace { url, state } => {
                        let e = &mut self.history[self.index];
                        e.state = state;
                        if e.url != url {
                            e.url.clone_from(&url);
                            self.moved_in_place(url, out);
                        }
                    }
                    pageon_js::HistoryOp::Traverse(delta) => {
                        let target = i64::try_from(self.index).unwrap_or(0) + i64::from(delta);
                        if self.history_depth <= 3
                            && let Ok(i) = usize::try_from(target)
                            && i < self.history.len()
                        {
                            let _ = self.traverse_to(i, false, out);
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
        settle: bool,
        out: &mut Outcome,
    ) -> Result<(), ActionError> {
        let same = self.history[i].doc == self.doc_seq;
        if same && let Some(live) = self.doc.live.clone() {
            self.history[self.index].scroll = self.doc.js.scroll.viewport;
            self.index = i;
            let e = self.history[i].clone();
            let (_, manual) = live.engine.borrow().history_state(live.realm);
            let errors_before = live.engine.borrow().errors().len();
            live.engine.borrow_mut().restore_history(
                live.realm,
                (&e.url, e.state.clone()),
                (
                    u32::try_from(i).unwrap_or(u32::MAX),
                    u32::try_from(self.history.len()).unwrap_or(u32::MAX),
                ),
                (!manual).then_some(e.scroll),
            );
            self.moved_in_place(e.url, out);
            // The agent's move settles like an action; a page's own move runs within its task.
            return if settle {
                self.after(0, &live, errors_before, out)
            } else {
                Ok(())
            };
        }
        let nav = NavRequest::get(self.history[i].url.clone(), false);
        let before = self.index;
        self.history[before].scroll = self.doc.js.scroll.viewport;
        self.index = i;
        let r = self.navigate(None, &nav, History::Keep, out);
        if r.is_err() {
            self.index = before;
        }
        r
    }
}
