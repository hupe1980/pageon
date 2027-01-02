//! One page of a one-shot command, caged or in this process.

use std::process::ExitCode;
use std::time::Duration;

use pageon::takeover::Driver;
use pageon::verify::OpenPage;
use pageon::{
    Action, ActionError, Budget, Dump, Env, Image, Mode, Outcome, PaintError, Read, RemoteTab,
    ScreenshotOptions, Tab,
};

use crate::output::broken;

/// What a command does with an open page.
pub trait Page {
    fn url(&mut self) -> Option<String>;
    fn observe(&mut self) -> Result<String, ExitCode>;
    fn act(&mut self, action: Action) -> Result<Outcome, ActionError>;
    fn read(&mut self, read: Read) -> Result<String, ActionError>;
    fn view(&mut self, dump: Dump, budget: Budget) -> Result<String, ExitCode>;
    fn screenshot(&mut self, options: &ScreenshotOptions) -> Result<Image, PaintError>;
    fn crop(&mut self, r: &str, options: &ScreenshotOptions) -> Result<Image, PaintError>;
    /// The page for a person's live view.
    fn for_person(&mut self) -> &mut dyn Driver;
    /// The status line, the HTTP status and the site's refusal.
    fn status(&mut self) -> Result<(String, u16, Option<pageon::Refusal>), ExitCode>;
}

/// Pixels around an element shown alone.
const MARGIN: f32 = 8.0;

impl<E: Env> Page for RemoteTab<'_, E> {
    fn url(&mut self) -> Option<String> {
        self.observe_full()
            .ok()
            .and_then(|v| pageon::workflow::view_url(&v))
    }

    fn observe(&mut self) -> Result<String, ExitCode> {
        self.observe().map_err(broken)
    }

    fn act(&mut self, action: Action) -> Result<Outcome, ActionError> {
        self.act(action)
    }

    fn read(&mut self, read: Read) -> Result<String, ActionError> {
        self.read(read)
    }

    fn view(&mut self, dump: Dump, budget: Budget) -> Result<String, ExitCode> {
        self.view(dump, budget).map_err(broken)
    }

    fn screenshot(&mut self, options: &ScreenshotOptions) -> Result<Image, PaintError> {
        self.screenshot(options)
    }

    fn crop(&mut self, r: &str, options: &ScreenshotOptions) -> Result<Image, PaintError> {
        self.crop(r, MARGIN, options)
    }

    fn for_person(&mut self) -> &mut dyn Driver {
        self
    }

    fn status(&mut self) -> Result<(String, u16, Option<pageon::Refusal>), ExitCode> {
        self.status().map_err(broken)
    }
}

/// A tab in this process, whose requests end after `timeout` as in the cage.
pub struct InProcess<'a, 's, E: Env> {
    tab: &'a mut Tab<'s, E>,
    timeout: Duration,
}

impl<'a, 's, E: Env> InProcess<'a, 's, E> {
    pub fn new(tab: &'a mut Tab<'s, E>, timeout: Duration, budget: Budget) -> Self {
        tab.set_view(budget, Mode::Full);
        Self { tab, timeout }
    }
}

/// Runs `job`, whose requests end after `timeout`.
pub fn within<T>(timeout: Duration, job: impl FnOnce() -> T) -> T {
    #[allow(clippy::disallowed_methods)] // a wall-clock budget for the operator
    let end = std::time::Instant::now() + timeout;
    pageon_env::with_deadline(end, job)
}

impl<E: Env> Page for InProcess<'_, '_, E> {
    fn url(&mut self) -> Option<String> {
        Some(self.tab.url().to_string())
    }

    fn observe(&mut self) -> Result<String, ExitCode> {
        Ok(self.tab.observe())
    }

    fn act(&mut self, action: Action) -> Result<Outcome, ActionError> {
        within(self.timeout, || self.tab.act(action))
    }

    fn read(&mut self, read: Read) -> Result<String, ActionError> {
        self.tab.read(&read)
    }

    fn view(&mut self, dump: Dump, budget: Budget) -> Result<String, ExitCode> {
        Ok(self.tab.view(dump, budget))
    }

    fn screenshot(&mut self, options: &ScreenshotOptions) -> Result<Image, PaintError> {
        self.tab.screenshot(options)
    }

    fn crop(&mut self, r: &str, options: &ScreenshotOptions) -> Result<Image, PaintError> {
        self.tab.crop(r, MARGIN, options)
    }

    fn for_person(&mut self) -> &mut dyn Driver {
        self.tab
    }

    fn status(&mut self) -> Result<(String, u16, Option<pageon::Refusal>), ExitCode> {
        let refusal = self.tab.document().refusal().cloned();
        Ok((self.tab.status_line(), self.tab.status(), refusal))
    }
}

/// What expectations read of a page.
pub struct Checked<'a>(pub &'a mut dyn Page);

impl OpenPage for Checked<'_> {
    fn url(&mut self) -> Option<String> {
        self.0.url()
    }

    fn read(&mut self, read: Read) -> Result<String, ActionError> {
        self.0.read(read)
    }

    fn act(&mut self, action: Action) -> Result<Outcome, ActionError> {
        self.0.act(action)
    }
}
