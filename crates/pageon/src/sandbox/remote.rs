//! A tab across the cage.

use super::*;

/// A tab in a [`Sandbox`]: the same operations as [`crate::Tab`], across the cage.
pub struct RemoteTab<'s, E: Env> {
    pub(super) sandbox: &'s mut Sandbox<E>,
    pub(super) id: u32,
    pub(super) opened: Outcome,
}

impl<E: Env> fmt::Debug for RemoteTab<'_, E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RemoteTab")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl<E: Env> RemoteTab<'_, E> {
    /// The tab's id in its sandbox.
    pub fn id(&self) -> u32 {
        self.id
    }

    /// What opening the tab did.
    pub fn opened(&self) -> &Outcome {
        &self.opened
    }

    /// The agent view (see [`crate::Tab::observe`]).
    pub fn observe(&mut self) -> Result<String, SandboxError> {
        self.sandbox.observe_tab(self.id, false)
    }

    /// The complete agent view, refs kept (see [`crate::Tab::observe_full`]).
    pub fn observe_full(&mut self) -> Result<String, SandboxError> {
        self.sandbox.observe_tab(self.id, true)
    }

    /// Performs an action (see [`crate::Tab::act`]).
    pub fn act(&mut self, action: Action) -> Result<Outcome, ActionError> {
        self.sandbox.act_tab(self.id, action)
    }

    /// What the page shows an agent, for the audit (see [`crate::Tab::audit`]).
    pub fn audit(&mut self) -> Result<crate::audit::PageFacts, SandboxError> {
        self.sandbox.audit_tab(self.id)
    }

    /// What a crawl reads from the page (see [`crate::Tab::crawl_facts`]).
    pub fn crawl_facts(
        &mut self,
        read: &crate::crawl::CrawlRead,
    ) -> Result<crate::crawl::CrawlFacts, SandboxError> {
        self.sandbox.crawl_facts_tab(self.id, read)
    }

    /// A read with the agent's refs (see [`crate::Tab::read`]).
    pub fn read(&mut self, read: crate::Read) -> Result<String, ActionError> {
        self.sandbox.read_tab(self.id, read)
    }

    /// A person's input (see [`crate::Tab::act_as_person`]).
    pub fn act_as_person(&mut self, action: Action) -> Result<Outcome, ActionError> {
        self.sandbox.act_tab_as_person(self.id, action)
    }

    /// Paints the tab (see [`crate::Tab::screenshot`]).
    pub fn screenshot(
        &mut self,
        options: &crate::ScreenshotOptions,
    ) -> Result<crate::Image, crate::PaintError> {
        self.sandbox.screenshot_tab(self.id, options)
    }

    /// Paints one element (see [`crate::Tab::crop`]).
    pub fn crop(
        &mut self,
        reference: &str,
        margin: f32,
        format: crate::Format,
        scale: f32,
    ) -> Result<crate::Image, crate::PaintError> {
        self.sandbox
            .crop_tab(self.id, reference, margin, format, scale)
    }

    /// A view at a viewport and budget (see [`crate::Tab::view`]).
    pub fn view(
        &mut self,
        kind: Dump,
        viewport: Viewport,
        budget: Budget,
    ) -> Result<String, SandboxError> {
        self.sandbox.view_tab(self.id, kind, viewport, budget)
    }

    /// What `actions` would do here, without doing it: see
    /// [`Sandbox::lookahead_tab`].
    pub fn lookahead(&mut self, actions: Vec<Action>) -> Result<Lookahead, SandboxError> {
        self.sandbox.lookahead_tab(self.id, actions)
    }

    /// The page's status line, HTTP status and the site's refusal.
    pub fn status(&mut self) -> Result<(String, u16, Option<crate::Refusal>), SandboxError> {
        self.sandbox.status_tab(self.id)
    }
}

impl<E: Env> RemoteTab<'_, E> {
    /// Ends the page when its sandbox is about to end (see [`Tab::leave`](crate::Tab::leave)).
    pub fn leave(self) {
        let mut tab = std::mem::ManuallyDrop::new(self);
        let id = tab.id;
        tab.sandbox.end_tab(id, true);
    }
}

impl<E: Env> Drop for RemoteTab<'_, E> {
    fn drop(&mut self) {
        self.sandbox.close_tab(self.id);
    }
}
