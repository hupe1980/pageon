//! The pages of a session, by the number of their tab.

use super::*;

/// Most tokens of a page that plugins get.
const PLUGIN_TOKENS: usize = 100_000;

/// A plugin's script as the loader takes it; its addresses were checked when it was loaded.
fn page_script(s: &pageon_env::PageScript) -> Option<crate::load::InitScript> {
    let urls = s.urls.iter().cloned().map(crate::plugin::Pattern::try_from);
    Some(crate::load::InitScript {
        id: s.id.clone(),
        source: s.source.clone(),
        world: None,
        urls: urls.collect::<Result<_, _>>().ok()?,
    })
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
        let hooks = self.env.hooks();
        if let Some(hooks) = &hooks {
            let scripts = hooks.page_scripts().iter().filter_map(page_script);
            options.init_scripts.extend(scripts);
        }
        let grant = Grant::of(&options);
        let mut r: Result<(u32, Outcome), LoadError> = self
            .call(Op::Open {
                url: url.to_string(),
                options,
            })
            .map_err(|e| LoadError::Sandbox(e.to_string()))?;
        if let Ok((id, _)) = &r {
            self.tabs.insert(*id, grant);
        }
        if let Ok((id, opened)) = &mut r {
            opened.notes = self.notes(*id);
        }
        r
    }

    /// What the plugins say about the document that tab `id` shows.
    fn notes(&mut self, id: u32) -> Vec<String> {
        let Some(hooks) = self.env.hooks() else {
            return Vec::new();
        };
        let Ok((url, title)) = self.page_tab(id) else {
            return Vec::new();
        };
        hooks.page(&url, &mut || {
            let kind = Dump::Markdown(crate::MarkdownOptions::default());
            let text = self.view_tab(id, kind, Budget::o200k(PLUGIN_TOKENS));
            (title.clone(), text.unwrap_or_default())
        })
    }

    /// Asks the plugins about an action of the agent.
    fn ask_plugins(&mut self, id: u32, action: &Action) -> Result<(), ActionError> {
        let Some(hooks) = self.env.hooks() else {
            return Ok(());
        };
        let text = action.to_string();
        let mut words = text.split_whitespace();
        let kind = words.next().unwrap_or_default().to_owned();
        let target = action.target().map(str::to_owned);
        hooks
            .action(&kind, &mut || pageon_env::Acting {
                url: self.page_tab(id).map(|(url, _)| url).unwrap_or_default(),
                text: text.clone(),
                target: target
                    .as_ref()
                    .and_then(|r| self.read_tab(id, crate::Read::Line(r.clone())).ok()),
            })
            .map_err(ActionError::Refused)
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
            opened.notes = self.notes(*new);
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
        mut action: Action,
        person: bool,
    ) -> Result<Outcome, ActionError> {
        if !person {
            // Plugins, guards and the recording see which element is meant.
            if action.named() {
                let roles: Vec<_> = action.roles().iter().map(ToString::to_string).collect();
                for r in action.refs_mut() {
                    let target = std::mem::take(r);
                    let roles = roles.clone();
                    *r = self.read_tab(id, crate::Read::Named { target, roles })?;
                }
            }
            self.ask_plugins(id, &action)?;
        }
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
        let mut result = r.map_err(|e| ActionError::Engine(e.to_string()))?;
        if let Ok(done) = &mut result
            && done.navigated.is_some()
            && !done.same_document
        {
            done.notes = self.notes(id);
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
        self.end_tab(id, false);
    }

    pub(super) fn end_tab(&mut self, id: u32, exit: bool) {
        self.tabs.remove(&id);
        if self.broken.is_none() {
            let _: Result<serde_json::Value, _> = self.call(Op::Close { tab: id, exit });
        }
    }
}
