//! The pages of a session, by the number of their tab.

use super::*;

/// A tab of the content process, as the operator's code sees it.
struct Remote<'a, E: Env>(&'a mut Sandbox<E>, u32);

impl<E: Env> crate::taking_part::Shown for Remote<'_, E> {
    fn at(&mut self) -> Option<(String, String)> {
        self.0.page_tab(self.1).ok()
    }

    fn text(&mut self) -> String {
        let kind = Dump::Markdown(crate::MarkdownOptions::default());
        let most = Budget::o200k(crate::taking_part::TOKENS);
        let op = Op::View {
            tab: self.1,
            kind,
            budget: most,
        };
        // Part of an action: no time passes.
        self.0.call(op).unwrap_or_default()
    }

    fn line(&mut self, reference: &str) -> Option<String> {
        let line = crate::Read::Line(reference.to_owned());
        self.0.read_tab(self.1, line).ok()
    }
}

impl<E: Env> Sandbox<E> {
    /// Opens a page in a new tab in the content process.
    pub fn open(&mut self, url: &str, options: LoadOptions) -> Result<RemoteTab<'_, E>, LoadError> {
        let (id, opened) = self.open_tab(url, options)?;
        Ok(RemoteTab {
            sandbox: self,
            id,
            opened,
        })
    }

    /// Opens a page in a new tab; returns the tab's id and what opening did (the id-based API
    /// behind [`RemoteTab`], for servers that keep tabs by id).
    pub fn open_tab(
        &mut self,
        url: &str,
        mut options: LoadOptions,
    ) -> Result<(u32, Outcome), LoadError> {
        crate::taking_part::scripts(self.env.hooks().as_ref(), &mut options);
        let grant = Grant::of(&options);
        let mut r: Result<(u32, Outcome), LoadError> = self
            .call(Op::Open {
                url: url.to_string(),
                options,
            })
            .map_err(|e| LoadError::Sandbox(e.to_string()))?;
        self.last_step = self.serving.recorded.take();
        if let Ok((id, _)) = &r {
            self.tabs.insert(*id, grant);
            self.used.extend(self.env.uptime_ms().map(|t| (*id, t)));
            self.born.extend(self.last_step.map(|n| (*id, n)));
        }
        if let Ok((id, opened)) = &mut r {
            opened.notes = self.notes(*id);
        }
        r
    }

    /// Gives the page of tab `id` the time that passed since the tab was last used: a page does
    /// not stand still while an agent thinks. The next observation tells what came of it.
    fn go_on(&mut self, id: u32) {
        let now = self.env.uptime_ms();
        let Some(ms) = crate::tab::owed(self.used.get(&id).copied(), now) else {
            return;
        };
        let did: Result<Result<Outcome, ActionError>, SandboxError> = self.call(Op::Act {
            tab: id,
            action: Action::Meanwhile(ms),
            person: false,
        });
        self.serving.recorded = None;
        if !did.as_ref().is_ok_and(crate::tab::passed_by) {
            self.used.extend(self.env.uptime_ms().map(|t| (id, t)));
        }
    }

    /// What the operator's code says about the document that tab `id` shows.
    fn notes(&mut self, id: u32) -> Vec<String> {
        let hooks = self.env.hooks();
        crate::taking_part::notes(hooks.as_ref(), &mut Remote(self, id))
    }

    /// Loads the window the last action in tab `id` opened (see [`crate::Tab::popup`]).
    pub(crate) fn popup_tab(
        &mut self,
        id: u32,
        handle: u32,
    ) -> Option<Result<crate::protocol::PopupLoaded, LoadError>> {
        if self.env.recorder().is_some_and(|r| !r.window_loads()) {
            return None;
        }
        let grant = self.tabs.get(&id).cloned().unwrap_or_default();
        type Loaded = Option<Result<crate::protocol::PopupLoaded, LoadError>>;
        let called: Result<(Loaded, _), _> = self.call(Op::Popup { tab: id, handle });
        let (mut r, stops) = match called {
            Ok(r) => r,
            Err(e) => return Some(Err(LoadError::Sandbox(e.to_string()))),
        };
        if r.is_some()
            && let Some(rec) = self.env.recorder()
        {
            rec.window_loaded(stops);
        }
        if let Some(Ok(crate::protocol::PopupLoaded::Tab(new, opened))) = &mut r {
            self.tabs.insert(*new, grant);
            self.used.extend(self.env.uptime_ms().map(|t| (*new, t)));
            self.born.extend(self.last_step.map(|n| (*new, n)));
            opened.notes = self.notes(*new);
        }
        r
    }

    /// The agent view of tab `id` (`full`: complete, refs kept).
    pub fn observe_tab(&mut self, id: u32, full: bool) -> Result<String, SandboxError> {
        self.go_on(id);
        self.call(Op::Observe {
            tab: id,
            full,
            detail: None,
            budget: None,
        })
    }

    /// [`observe_tab`](Self::observe_tab) at a detail level and budget, which stay for later
    /// views.
    pub fn observe_tab_at(
        &mut self,
        id: u32,
        full: bool,
        detail: pageon_agent::Detail,
        budget: Budget,
    ) -> Result<String, SandboxError> {
        self.go_on(id);
        self.call(Op::Observe {
            tab: id,
            full,
            detail: Some(detail),
            budget: Some(budget),
        })
    }

    /// Performs an action in tab `id`.
    pub fn act_tab(&mut self, id: u32, action: Action) -> Result<Outcome, ActionError> {
        self.act_tab_as(id, action, false)
    }

    /// Performs a person's input in tab `id` (see [`crate::Tab::act_as_person`]).
    pub fn act_tab_as_person(&mut self, id: u32, action: Action) -> Result<Outcome, ActionError> {
        self.act_tab_as(id, action, true)
    }

    pub(super) fn act_tab_as(
        &mut self,
        id: u32,
        mut action: Action,
        person: bool,
    ) -> Result<Outcome, ActionError> {
        if !person {
            // Plugins, guards and the recording see which element is meant.
            if action.named() {
                for (r, roles) in action.refs_with_roles() {
                    let target = std::mem::take(r);
                    let roles = roles.iter().map(ToString::to_string).collect();
                    *r = self.read_tab(id, crate::Read::Named { target, roles })?;
                }
            }
            let hooks = self.env.hooks();
            crate::taking_part::ask(hooks.as_ref(), &mut Remote(self, id), &action)?;
        }
        // The broker's own record of the act; which page sends a request is the process's word.
        if action.activates() {
            self.env.note(pageon_env::Note::Acted);
        }
        let by_hand = person && action.activates();
        if by_hand {
            self.env.note(pageon_env::Note::Person(true));
        }
        let r: Result<Result<Outcome, ActionError>, SandboxError> = self.call(Op::Act {
            tab: id,
            action,
            person,
        });
        if by_hand {
            self.env.note(pageon_env::Note::Person(false));
        }
        self.last_step = self.serving.recorded.take();
        self.used.extend(self.env.uptime_ms().map(|t| (id, t)));
        let mut result = r.map_err(|e| ActionError::Engine(e.to_string()))?;
        if let Ok(done) = &mut result {
            let hooks = self.env.hooks();
            crate::taking_part::note(hooks.as_ref(), &mut Remote(self, id), done);
        }
        if matches!(result, Err(ActionError::InterruptedDrag))
            && let Some(recorder) = self.env.recorder()
        {
            recorder.interrupt();
        }
        result
    }

    /// A view of tab `id`.
    pub fn view_tab(
        &mut self,
        id: u32,
        kind: Dump,
        budget: Budget,
    ) -> Result<String, SandboxError> {
        self.go_on(id);
        self.call(Op::View {
            tab: id,
            kind,
            budget,
        })
    }

    /// The audit facts of tab `id` (see [`crate::Tab::audit`]).
    pub fn audit_tab(&mut self, id: u32) -> Result<crate::audit::PageFacts, SandboxError> {
        self.call(Op::Audit { tab: id })
    }

    /// The crawl facts of tab `id` (see [`crate::Tab::crawl_facts`]).
    pub fn crawl_facts_tab(
        &mut self,
        id: u32,
        read: &crate::crawl::CrawlRead,
    ) -> Result<crate::crawl::CrawlFacts, SandboxError> {
        self.call(Op::CrawlFacts {
            tab: id,
            read: read.clone(),
        })
    }

    /// A read of tab `id` with the agent's refs (see [`crate::Tab::read`]).
    pub fn read_tab(&mut self, id: u32, read: crate::Read) -> Result<String, ActionError> {
        // These are part of an action.
        if !matches!(read, crate::Read::Named { .. } | crate::Read::Line(_)) {
            self.go_on(id);
        }
        let r: Result<Result<String, ActionError>, SandboxError> =
            self.call(Op::Read { tab: id, read });
        r.map_err(|e| ActionError::Engine(e.to_string()))?
    }

    /// Paints tab `id` (see [`crate::Tab::screenshot`]).
    pub fn screenshot_tab(
        &mut self,
        id: u32,
        options: &crate::ScreenshotOptions,
    ) -> Result<crate::Image, crate::PaintError> {
        self.go_on(id);
        let r: Result<Result<crate::Image, crate::PaintError>, SandboxError> =
            self.call(Op::Screenshot {
                tab: id,
                options: *options,
            });
        r.map_err(|e| crate::PaintError::Engine(e.to_string()))?
    }

    /// Paints one element of tab `id` (see [`crate::Tab::crop`]).
    pub fn crop_tab(
        &mut self,
        id: u32,
        reference: &str,
        margin: f32,
        options: &crate::ScreenshotOptions,
    ) -> Result<crate::Image, crate::PaintError> {
        let r: Result<Result<crate::Image, crate::PaintError>, SandboxError> =
            self.call(Op::Crop {
                tab: id,
                reference: reference.to_string(),
                margin,
                options: *options,
            });
        r.map_err(|e| crate::PaintError::Engine(e.to_string()))?
    }

    /// Tab `id`'s status line and HTTP status.
    pub fn status_tab(
        &mut self,
        id: u32,
    ) -> Result<(String, u16, Option<crate::Refusal>), SandboxError> {
        self.call(Op::Status { tab: id })
    }

    /// The download `handle` (`download:1`) of tab `id`.
    pub fn download_tab(
        &mut self,
        id: u32,
        handle: &str,
    ) -> Result<Option<crate::Download>, SandboxError> {
        self.call(Op::Download {
            tab: id,
            handle: handle.to_string(),
        })
    }

    /// Tab `id`'s URL and title (secrets redacted).
    pub fn page_tab(&mut self, id: u32) -> Result<(String, String), SandboxError> {
        self.call(Op::Url { tab: id })
    }

    /// Closes tab `id`.
    pub fn close_tab(&mut self, id: u32) {
        self.unname(id, true);
        self.end_tab(id, false);
    }

    /// Tells the recording that tab `id` goes.
    pub(super) fn unname(&mut self, id: u32, now: bool) {
        if let Some(n) = self.born.remove(&id)
            && let Some(rec) = self.env.recorder()
        {
            rec.closed(n, now);
        }
    }

    pub(super) fn end_tab(&mut self, id: u32, exit: bool) {
        self.tabs.remove(&id);
        self.used.remove(&id);
        if self.broken.is_none() {
            let _: Result<serde_json::Value, _> = self.call(Op::Close { tab: id, exit });
        }
    }
}
