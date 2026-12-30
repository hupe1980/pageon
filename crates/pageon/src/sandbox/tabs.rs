//! The pages of a session, by the number of their tab.

use super::*;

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
        options: LoadOptions,
    ) -> Result<(u32, Outcome), LoadError> {
        let grant = Grant::of(&options);
        let r: Result<(u32, Outcome), LoadError> = self
            .call(Op::Open {
                url: url.to_string(),
                options,
            })
            .map_err(|e| LoadError::Sandbox(e.to_string()))?;
        if let Ok((id, _)) = &r {
            self.tabs.insert(*id, grant);
        }
        r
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
        let (r, stops) = match called {
            Ok(r) => r,
            Err(e) => return Some(Err(LoadError::Sandbox(e.to_string()))),
        };
        if r.is_some()
            && let Some(rec) = self.env.recorder()
        {
            rec.window_loaded(stops);
        }
        if let Some(Ok(crate::protocol::PopupLoaded::Tab(new, _))) = &r {
            self.tabs.insert(*new, grant);
        }
        r
    }

    /// The agent view of tab `id` (`full`: complete, refs kept).
    pub fn observe_tab(&mut self, id: u32, full: bool) -> Result<String, SandboxError> {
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
        action: Action,
        person: bool,
    ) -> Result<Outcome, ActionError> {
        // The broker's own record of the act; which page sends a request is the process's word.
        if action.activates() {
            self.env.note(pageon_env::Note::Acted);
            // What a person does may sign the session in as them.
            if person {
                self.env.note(pageon_env::Note::Identity);
            }
        }
        let r: Result<Result<Outcome, ActionError>, SandboxError> = self.call(Op::Act {
            tab: id,
            action,
            person,
        });
        let result = r.map_err(|e| ActionError::Engine(e.to_string()))?;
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
        format: crate::Format,
        scale: f32,
    ) -> Result<crate::Image, crate::PaintError> {
        let r: Result<Result<crate::Image, crate::PaintError>, SandboxError> =
            self.call(Op::Crop {
                tab: id,
                reference: reference.to_string(),
                margin,
                format,
                scale,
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

    /// Tab `id`'s URL and title (secrets redacted).
    pub fn page_tab(&mut self, id: u32) -> Result<(String, String), SandboxError> {
        self.call(Op::Url { tab: id })
    }

    /// Closes tab `id`.
    pub fn close_tab(&mut self, id: u32) {
        self.end_tab(id, false);
    }

    pub(super) fn end_tab(&mut self, id: u32, exit: bool) {
        self.tabs.remove(&id);
        if self.broken.is_none() {
            let _: Result<serde_json::Value, _> = self.call(Op::Close { tab: id, exit });
        }
    }
}
