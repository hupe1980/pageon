//! Re-running recorded steps: replay validation, `--live` divergence checks and
//! reset-to-step all re-run a recording's steps through a [`Driver`] while the session's
//! [`Recording`](pageon_env::Recording) resumes: it serves (or checks) each step and keeps the
//! first [`Divergence`].

use pageon_env::{Divergence, Env, Kind, Step};

use crate::protocol::PopupLoaded;
use crate::{Action, ActionError, Budget, Dump, LoadOptions, Sandbox, Session, Tab};

/// What re-runs steps: a tab in-process, a caged tab, or an MCP backend.
pub trait Driver {
    /// Step `n` runs next: goes to the tab it ran in, and names the one it may open.
    fn begin(&mut self, n: usize, step: &Step) -> Result<(), String>;
    /// Closes the tabs that these steps opened.
    fn close(&mut self, tabs: &[usize]);
    /// Opens a page: in a new tab for a step, else in place of all there is.
    fn open(&mut self, url: &str, options: LoadOptions) -> Result<(), String>;
    /// Performs an action.
    fn act(&mut self, action: Action) -> Result<crate::Outcome, ActionError>;
    /// The agent's observation (it assigns refs).
    fn observe(&mut self) -> Result<String, String>;
    /// A view of the page now.
    fn view(&mut self, kind: Dump) -> Result<String, String>;
    /// The first divergence the session's recording found.
    fn divergence(&self) -> Option<Divergence>;
    /// The viewport as a JPEG: bytes, width, height (for traces).
    fn screenshot(&mut self) -> Result<(Vec<u8>, u32, u32), String> {
        Err("this driver does not paint".into())
    }
}

/// What a trace's screencast frames are painted with.
fn frame_options() -> crate::ScreenshotOptions {
    crate::ScreenshotOptions {
        format: crate::Format::Jpeg { quality: 60 },
        ..crate::ScreenshotOptions::default()
    }
}

/// A driver whose pages open under the operator's safety options rather than the ones a
/// recording carries: the private network, robots.txt and local files. `pageon replay --live`
/// wraps its driver in this, so a recording cannot widen what reaches the live web.
pub struct Operator<'a> {
    inner: &'a mut dyn Driver,
    options: LoadOptions,
}

impl<'a> Operator<'a> {
    /// Wraps `inner`; `options` are the operator's.
    pub fn new(inner: &'a mut dyn Driver, options: LoadOptions) -> Self {
        Self { inner, options }
    }
}

impl Driver for Operator<'_> {
    fn begin(&mut self, n: usize, step: &Step) -> Result<(), String> {
        self.inner.begin(n, step)
    }

    fn close(&mut self, tabs: &[usize]) {
        self.inner.close(tabs);
    }

    fn open(&mut self, url: &str, recorded: LoadOptions) -> Result<(), String> {
        let options = LoadOptions {
            allow_private_network: self.options.allow_private_network,
            loopback: self.options.loopback.clone(),
            robots: self.options.robots,
            allow_files: self.options.allow_files,
            ..recorded
        };
        self.inner.open(url, options)
    }

    fn act(&mut self, action: Action) -> Result<crate::Outcome, ActionError> {
        self.inner.act(action)
    }

    fn observe(&mut self) -> Result<String, String> {
        self.inner.observe()
    }

    fn view(&mut self, kind: Dump) -> Result<String, String> {
        self.inner.view(kind)
    }

    fn divergence(&self) -> Option<Divergence> {
        self.inner.divergence()
    }

    fn screenshot(&mut self) -> Result<(Vec<u8>, u32, u32), String> {
        self.inner.screenshot()
    }
}

/// What a step does, from its recorded input (or, for hand-written steps, its text).
enum Input {
    Open(String, LoadOptions),
    Act(Action),
}

/// The size a step gives the window, if it says one.
pub(crate) fn window(step: &Step) -> Option<crate::Viewport> {
    match input(step).ok()? {
        Input::Open(_, options) => Some(options.viewport),
        Input::Act(Action::Resize(v)) => Some(v),
        Input::Act(_) => None,
    }
}

fn input(step: &Step) -> Result<Input, &'static str> {
    if let Some(open) = step.input.get("open") {
        let url = open
            .get("url")
            .and_then(serde_json::Value::as_str)
            .filter(|url| !url.is_empty())
            .ok_or("invalid open URL")?;
        let options = open
            .get("options")
            .map(|o| serde_json::from_value(o.clone()))
            .transpose()
            .map_err(|_| "invalid open options")?
            .unwrap_or_default();
        return Ok(Input::Open(url.to_string(), options));
    }
    if !step.input.is_null() {
        return serde_json::from_value(step.input.clone())
            .map(Input::Act)
            .map_err(|_| "invalid action input");
    }
    match step.action.strip_prefix("open ") {
        Some(url) => Ok(Input::Open(url.to_string(), LoadOptions::default())),
        None => step
            .action
            .parse()
            .map(Input::Act)
            .map_err(|_| "invalid action"),
    }
}

/// Re-runs steps `0..=upto` through `driver` while its session's recording resumes;
/// `progress` hears of each step that matched. Returns the first divergence.
pub fn rerun(
    driver: &mut dyn Driver,
    steps: &[Step],
    upto: usize,
    progress: &mut dyn FnMut(usize, &Step),
) -> Result<(), Divergence> {
    for (i, step) in steps.iter().enumerate().take(upto + 1) {
        let failed = |detail: String| Divergence {
            step: i,
            action: step.action.clone(),
            kind: Kind::Action,
            detail,
            expected: None,
            actual: None,
        };
        let command = input(step).map_err(|detail| Divergence {
            step: i,
            action: "input".into(),
            kind: Kind::Action,
            detail: detail.into(),
            expected: None,
            actual: None,
        })?;
        driver.begin(i, step).map_err(failed)?;
        for _ in 0..step.observed {
            driver.observe().map_err(failed)?;
        }
        let mut blocked = Vec::new();
        let ran = match command {
            Input::Open(url, options) => driver
                .open(&url, options)
                .map_err(|e| format!("the page did not open: {e}")),
            Input::Act(a) => match driver.act(a) {
                Ok(o) => {
                    blocked = o
                        .requests
                        .iter()
                        .filter(|r| matches!(r.outcome, crate::RequestOutcome::Blocked(_)))
                        .map(ToString::to_string)
                        .collect();
                    Ok(())
                }
                Err(ActionError::Navigation(e)) => {
                    blocked.push(e.to_string());
                    Ok(())
                }
                Err(e) => Err(format!("the action failed: {e}")),
            },
        };
        // A missing request explains a failure better than the failure itself; a request
        // refused this time (a held write, a policy) explains a page that differs.
        if let Some(mut d) = driver.divergence() {
            if d.kind == Kind::Request {
                return Err(d);
            }
            for b in blocked {
                d.detail.push_str(&format!("\n    {b}"));
            }
            return Err(d);
        }
        ran.map_err(failed)?;
        driver.close(&step.closed);
        progress(i, step);
    }
    Ok(())
}

/// One line per step for people: `✓ 2 click e5`, or the divergence with its diff.
pub fn report(d: &Divergence) -> String {
    let mut out = format!("✗ {} {}: {}", d.step, d.action, d.detail);
    let diff = d.diff();
    if diff.is_empty() && d.kind == Kind::Page {
        out.push_str("\n    (the agent view is the same; the DOM, a frame or storage differs)");
    }
    for l in diff {
        out.push_str("\n    ");
        out.push_str(&l);
    }
    out
}

/// The tabs of a replay, each with the step that opened it. The last one is the current one.
struct Tabs<T> {
    list: Vec<(Option<usize>, T)>,
    /// The step that runs; none for a workflow, which has one tab.
    step: Option<usize>,
}

impl<T> Tabs<T> {
    fn new() -> Self {
        Self {
            list: Vec::new(),
            step: None,
        }
    }

    fn begin(&mut self, n: usize, step: &Step) -> Result<(), String> {
        self.step = Some(n);
        if let Some(t) = step.tab {
            let at = self.list.iter().position(|(born, _)| *born == Some(t));
            let at = at.ok_or_else(|| format!("its tab, which step {t} opened, is not open"))?;
            let tab = self.list.remove(at);
            self.list.push(tab);
        }
        Ok(())
    }

    /// Adds the tab the step opened; `behind` the current one, whose page opened it.
    fn add(&mut self, tab: T, behind: bool) {
        let at = self.list.len().saturating_sub(usize::from(behind));
        self.list.insert(at, (self.step, tab));
    }

    fn take(&mut self, born: usize) -> Option<T> {
        let at = self.list.iter().position(|(n, _)| *n == Some(born))?;
        Some(self.list.remove(at).1)
    }

    fn current(&mut self) -> Option<&mut T> {
        self.list.last_mut().map(|(_, t)| t)
    }
}

/// The tab each step ran in: the step that opened it.
pub fn tabs_of(steps: &[Step]) -> Vec<usize> {
    let mut at = 0;
    let of = steps.iter().enumerate().map(|(i, s)| {
        at = match input(s) {
            Ok(Input::Open(..)) => i,
            _ => s.tab.unwrap_or(at),
        };
        let ran = at;
        // The agent goes on in the file it reads.
        if matches!(input(s), Ok(Input::Act(a)) if a.reads_download()) {
            at = i;
        }
        ran
    });
    of.collect()
}

/// Runs steps in this process.
pub struct InProcess<'s, E: Env> {
    session: &'s Session<E>,
    tabs: Tabs<Tab<'s, E>>,
}

impl<'s, E: Env> InProcess<'s, E> {
    /// A driver over `session`.
    pub fn new(session: &'s Session<E>) -> Self {
        Self {
            session,
            tabs: Tabs::new(),
        }
    }

    /// The tab of the last step, once a step opened one.
    pub fn tab(&mut self) -> Option<&mut Tab<'s, E>> {
        self.tabs.current()
    }

    fn page(&mut self) -> Result<&mut Tab<'s, E>, String> {
        self.tab().ok_or_else(|| "no page is open".into())
    }
}

impl<E: Env> Driver for InProcess<'_, E> {
    fn begin(&mut self, n: usize, step: &Step) -> Result<(), String> {
        self.tabs.begin(n, step)
    }

    fn close(&mut self, tabs: &[usize]) {
        for t in tabs {
            if let Some(tab) = self.tabs.take(*t) {
                tab.close();
            }
        }
    }

    fn open(&mut self, url: &str, options: LoadOptions) -> Result<(), String> {
        if self.tabs.step.is_none() {
            self.tabs.list.clear();
        }
        let tab = self.session.open(url, options).map_err(|e| e.to_string())?;
        self.tabs.add(tab, false);
        Ok(())
    }

    fn act(&mut self, action: Action) -> Result<crate::Outcome, ActionError> {
        let reads = action.reads_download();
        let t = self.page().map_err(ActionError::Unsupported)?;
        let o = t.act(action)?;
        if let Some(Ok(crate::Popup::Tab(w))) = t.popup() {
            // The agent goes on in the file it reads.
            self.tabs.add(*w, !reads);
        }
        Ok(o)
    }

    fn observe(&mut self) -> Result<String, String> {
        Ok(self.page()?.observe())
    }

    fn divergence(&self) -> Option<Divergence> {
        self.session.env().recorder()?.divergence()
    }

    fn view(&mut self, kind: Dump) -> Result<String, String> {
        let t = self.page()?;
        Ok(match kind {
            Dump::Ax => t.observe_full(),
            k => t.view(k, Budget::o200k(100_000)),
        })
    }

    fn screenshot(&mut self) -> Result<(Vec<u8>, u32, u32), String> {
        let i = self.page()?.screenshot(&frame_options());
        let i = i.map_err(|e| e.to_string())?;
        Ok((i.bytes, i.width, i.height))
    }
}

/// Runs steps in a caged content process.
pub struct Caged<'a, E: Env> {
    sandbox: &'a mut Sandbox<E>,
    tabs: Tabs<u32>,
}

impl<'a, E: Env> Caged<'a, E> {
    /// A driver over `sandbox`.
    pub fn new(sandbox: &'a mut Sandbox<E>) -> Self {
        Self {
            sandbox,
            tabs: Tabs::new(),
        }
    }

    fn page(&mut self) -> Result<u32, String> {
        let tab = self.tabs.current().copied();
        tab.ok_or_else(|| "no page is open".into())
    }
}

impl<E: Env> Driver for Caged<'_, E> {
    fn begin(&mut self, n: usize, step: &Step) -> Result<(), String> {
        self.tabs.begin(n, step)
    }

    fn close(&mut self, tabs: &[usize]) {
        for t in tabs {
            if let Some(id) = self.tabs.take(*t) {
                self.sandbox.close_tab(id);
            }
        }
    }

    fn open(&mut self, url: &str, options: LoadOptions) -> Result<(), String> {
        if self.tabs.step.is_none() {
            for (_, id) in self.tabs.list.drain(..) {
                self.sandbox.close_tab(id);
            }
        }
        let opened = self.sandbox.open_tab(url, options);
        let (id, _) = opened.map_err(|e| e.to_string())?;
        self.tabs.add(id, false);
        Ok(())
    }

    fn act(&mut self, action: Action) -> Result<crate::Outcome, ActionError> {
        let t = self.page().map_err(ActionError::Unsupported)?;
        let reads = action.reads_download();
        let o = self.sandbox.act_tab(t, action)?;
        if let Some(Ok(PopupLoaded::Tab(id, _))) = self.sandbox.popup_tab(t, 2) {
            self.tabs.add(id, !reads);
        }
        Ok(o)
    }

    fn divergence(&self) -> Option<Divergence> {
        self.sandbox.env().recorder()?.divergence()
    }

    fn observe(&mut self) -> Result<String, String> {
        let t = self.page()?;
        let view = self.sandbox.observe_tab(t, false);
        view.map_err(|e| e.to_string())
    }

    fn view(&mut self, kind: Dump) -> Result<String, String> {
        let t = self.page()?;
        match kind {
            Dump::Ax => self.sandbox.observe_tab(t, true),
            k => self.sandbox.view_tab(t, k, Budget::o200k(100_000)),
        }
        .map_err(|e| e.to_string())
    }

    fn screenshot(&mut self) -> Result<(Vec<u8>, u32, u32), String> {
        let t = self.page()?;
        let i = self.sandbox.screenshot_tab(t, &frame_options());
        let i = i.map_err(|e| e.to_string())?;
        Ok((i.bytes, i.width, i.height))
    }
}
