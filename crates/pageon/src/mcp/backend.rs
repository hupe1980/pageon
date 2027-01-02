//! The browser behind the tools: a caged content process, or tabs in this process.

use super::*;

/// The page side of the server: a sandbox or an in-process session, with one current tab.
pub(super) trait Backend {
    fn client(&mut self) -> &mut Client;
    fn keep(&mut self) -> &mut Keep;
    /// The download `handle` of the current tab, with its bytes.
    fn download(&mut self, handle: &str) -> Result<crate::Download, String>;
    /// What `browser_crawl` runs with (none when the server has no `Config`).
    fn crawls(&self) -> Option<&crawl::Ready> {
        None
    }
    fn usage(&self) -> crate::Usage {
        crate::Usage::Unavailable
    }
    /// Counts requests and payload bytes that a crawl used of the session.
    fn spend(&mut self, _used: (usize, usize)) {}
    /// The token budget of a view (`--budget`).
    fn budget(&self) -> Budget;
    fn stop_report(&self) -> Option<crate::SandboxStop> {
        None
    }
    /// What the session lost when its last page's process ended, told once.
    fn lost(&mut self) -> Option<String> {
        None
    }
    fn receipts(&mut self) -> Option<&mut crate::receipt::History> {
        None
    }
    fn allow_files(&self) -> bool;
    fn open(&mut self, url: &str) -> Result<Outcome, LoadError>;
    fn observe(&mut self, full: bool) -> Result<String, String>;
    /// How much views show from now on (every tab).
    fn set_detail(&mut self, detail: pageon_agent::Detail);
    fn act(&mut self, action: Action) -> Result<Outcome, ActionError>;
    /// A person's input during a takeover: not the agent's step.
    fn input(&mut self, action: Action) -> Result<Outcome, ActionError>;
    fn view(&mut self, kind: Dump) -> Result<String, String>;
    /// A read of the current tab with the agent's refs (the vendor toolsets).
    fn read(&mut self, read: crate::Read) -> Result<String, ActionError>;
    /// What the vendor toolsets may offer in this session.
    fn offer(&self) -> toolset::Offer;
    /// The state and its mark; no state when it still has the mark `seen`.
    fn state(&mut self, seen: Option<u64>) -> Result<(u64, Option<StorageState>), String>;
    fn has_tab(&self) -> bool;
    fn screenshot(&mut self, o: &crate::ScreenshotOptions) -> Result<crate::Image, PaintError>;
    fn crop(&mut self, r: &str, o: &crate::ScreenshotOptions) -> Result<crate::Image, PaintError>;
    /// The session's recording.
    fn recorder(&self) -> Option<&dyn pageon_env::Recorder>;
    /// Starts afresh, without a tab and with cookies and storage as at the start. What was
    /// there is set aside until [`Backend::settle`].
    fn set_aside(&mut self) -> Result<(), String>;
    /// Drops what was set aside or, with `back`, takes it back. Whether the session has its
    /// tab.
    fn settle(&mut self, back: bool) -> bool;
    /// What `actions` would do, on a fork of the content process.
    fn lookahead(&mut self, actions: Vec<Action>) -> Result<crate::Lookahead, String>;
    /// Opens `url` in a new tab, which becomes current.
    fn new_tab(&mut self, url: &str) -> Result<Outcome, LoadError>;
    /// The open tabs in opening order: handle, URL, title.
    fn list(&mut self) -> Vec<(u32, String, String)>;
    /// The current tab's URL.
    fn current_url(&mut self) -> Option<String> {
        let c = self.tabs().current_id();
        self.list()
            .into_iter()
            .find(|t| Some(t.0) == c)
            .map(|t| t.1)
    }
    /// The tabs' handles and state.
    fn tabs(&self) -> &dyn TabSet;
    /// Makes tab `h` current.
    fn select(&mut self, h: u32) -> bool;
    /// Closes tab `h`; the most recently used other tab becomes current.
    fn close(&mut self, h: u32) -> bool;
    /// A reset runs step `n` again; `None`: it is over.
    fn again(&mut self, n: Option<usize>);
    /// The number of the last recorded step.
    fn last_step(&self) -> Option<usize> {
        self.recorder()?.len().checked_sub(1)
    }
}

/// Where downloads are saved, and what was saved since the client was told.
#[derive(Default)]
pub(super) struct Keep {
    pub(super) dir: Option<crate::Downloads>,
    pub(super) told: Vec<String>,
}

impl Keep {
    fn take(&mut self, o: &mut Outcome) {
        if let Some(dir) = &self.dir {
            self.told.extend(dir.keep(o));
        }
    }
}

fn no_download(handle: &str) -> String {
    format!("the current tab has no {handle}")
}

/// Re-runs steps through the backend (a reset).
pub(super) struct Steps<'a>(pub(super) &'a mut dyn Backend);

impl crate::replay::Driver for Steps<'_> {
    fn begin(&mut self, n: usize, step: &pageon_env::Step) -> Result<(), String> {
        self.0.again(Some(n));
        let Some(t) = step.tab else {
            return Ok(());
        };
        let there = self.0.tabs().opened_by(t);
        match there.filter(|h| self.0.select(*h)) {
            Some(_) => Ok(()),
            None => Err(format!("its tab, which step {t} opened, is not open")),
        }
    }

    fn close(&mut self, tabs: &[usize]) {
        for t in tabs {
            if let Some(h) = self.0.tabs().opened_by(*t) {
                self.0.close(h);
            }
        }
    }

    fn open(&mut self, url: &str, _options: LoadOptions) -> Result<(), String> {
        // The page of an `open` took the place, and the handle, of the one before it.
        let h = self.0.tabs().upcoming();
        let opened = if self.0.select(h) {
            self.0.open(url)
        } else {
            self.0.new_tab(url)
        };
        opened.map(|_| ()).map_err(|e| e.to_string())
    }

    fn act(&mut self, action: Action) -> Result<Outcome, ActionError> {
        self.0.act(action)
    }

    fn observe(&mut self) -> Result<String, String> {
        self.0.observe(false)
    }

    fn view(&mut self, kind: Dump) -> Result<String, String> {
        // The agent view with the agent's refs (what `replay::Driver` promises for `Ax`).
        match kind {
            Dump::Ax => self.0.observe(true),
            k => self.0.view(k),
        }
    }

    fn divergence(&self) -> Option<pageon_env::Divergence> {
        self.0.recorder()?.divergence()
    }
}

/// Something to stop at, from another thread.
#[derive(Clone, Default)]
pub(super) struct Stop(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl Stop {
    pub(super) fn now(&self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    pub(super) fn stopped(&self) -> bool {
        self.flag().load(std::sync::atomic::Ordering::Relaxed)
    }

    pub(super) fn flag(&self) -> &std::sync::atomic::AtomicBool {
        &self.0
    }
}

/// The client that waits for the call at work.
#[derive(Clone, Default)]
pub(super) struct Client {
    /// It wants the call no more: nothing new begins.
    pub(super) stop: Stop,
    /// Its input ended. A call runs to its end, but nobody is waited for.
    pub(super) ended: Stop,
}

impl Client {
    pub(super) fn stopped(&self) -> bool {
        self.stop.stopped()
    }

    pub(super) fn gone(&self) -> bool {
        self.stopped() || self.ended.stopped()
    }
}

/// Watches a connection for as long as it lives, and stops `Client::stop` when the other side
/// closes it.
#[cfg(unix)]
pub(super) struct Watch(Stop);

#[cfg(unix)]
impl Watch {
    /// The connection `fd` and what its end stops. One that is closed already has stopped.
    pub(super) fn new(fd: std::os::fd::BorrowedFd<'_>) -> (Self, Client) {
        let (client, done) = (Client::default(), Stop::default());
        if closed(fd) {
            client.stop.now();
        } else if let Ok(fd) = fd.try_clone_to_owned() {
            let (stop, done) = (client.stop.clone(), done.clone());
            std::thread::spawn(move || {
                use std::os::fd::AsFd as _;
                while !done.stopped() {
                    if closed(fd.as_fd()) {
                        return stop.now();
                    }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            });
        }
        (Self(done), client)
    }
}

#[cfg(unix)]
impl Drop for Watch {
    fn drop(&mut self) {
        self.0.now();
    }
}

/// Whether the other side of a connection closed it, or its sending half: whoever waits for an
/// answer keeps both open.
#[cfg(unix)]
fn closed(fd: std::os::fd::BorrowedFd<'_>) -> bool {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    #[cfg(target_os = "linux")]
    let ended = PollFlags::HUP | PollFlags::RDHUP;
    // macOS tells of the closed half as HUP, and only when input is asked for.
    #[cfg(not(target_os = "linux"))]
    let ended = PollFlags::HUP;
    let mut fds = [PollFd::from_borrowed_fd(fd, PollFlags::IN | ended)];
    let now = Timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    let _ = poll(&mut fds, Some(&now));
    fds[0].revents().intersects(ended)
}

/// The live view drives the current tab through the backend (caged or in-process).
pub(super) struct Drive<'a>(pub(super) &'a mut dyn Backend);

impl crate::takeover::Driver for Drive<'_> {
    fn frame(&mut self) -> Result<Vec<u8>, String> {
        self.0
            .screenshot(&crate::ScreenshotOptions::default())
            .map(|i| i.bytes)
            .map_err(|e| e.to_string())
    }

    fn input(&mut self, action: Action) -> Result<Outcome, String> {
        self.0.input(action).map_err(|e| e.to_string())
    }

    fn reload(&mut self) -> Result<Outcome, String> {
        let url = self.0.current_url().ok_or_else(no_page)?;
        self.0.open(&url).map_err(|e| e.to_string())
    }

    fn gone(&mut self) -> bool {
        self.0.client().gone()
    }
}

pub(super) struct Caged<E: Env> {
    pub(super) client: Client,
    pub(super) keep: Keep,
    pub(super) crawls: Option<crawl::Ready>,
    pub(super) sandbox: Sandbox<E>,
    pub(super) tabs: Tabs<u32>,
    pub(super) options: LoadOptions,
    pub(super) budget: Budget,
    pub(super) state: Option<StorageState>,
    /// The state last read, for a file: a new process goes on with it.
    pub(super) last: Option<StorageState>,
    pub(super) lost: Option<String>,
    pub(super) offer: toolset::Offer,
    pub(super) detail: pageon_agent::Detail,
    pub(super) aside: Option<(crate::sandbox::Aside, Tabs<u32>)>,
}

impl<E: Env> Caged<E> {
    /// Before a page opens: a new process when the last one ended.
    fn recover(&mut self) -> Result<(), LoadError> {
        let failed = |e: crate::SandboxError| LoadError::Sandbox(e.to_string());
        let stop = self.sandbox.stop_report();
        if !self.sandbox.restart().map_err(failed)? {
            return Ok(());
        }
        let tabs = self.tabs.set_aside().in_order().len();
        let state = self.last.as_ref().or(self.state.as_ref());
        if let Some(s) = state {
            self.sandbox.set_storage_state(s).map_err(failed)?;
        }
        let why = match stop.map(|s| s.kind) {
            Some(crate::StopKind::Deadline) => "did not answer in time",
            Some(crate::StopKind::MemoryLimit) => "ran out of memory",
            _ => "ended",
        };
        let kept = match (&self.last, &self.state) {
            (Some(_), _) => "cookies and storage are as last saved",
            (None, Some(_)) => "cookies and storage are as at the start of the session",
            (None, None) => "a sign-in may be gone",
        };
        let recording = match self.sandbox.env().recorder() {
            Some(r) => format!(
                "; the recording ended after step {}",
                r.len().saturating_sub(1)
            ),
            None => String::new(),
        };
        self.lost = Some(format!(
            "note: the process of the last page {why}, so this is a new one: {tabs} tab(s) closed; {kept}{recording}"
        ));
        Ok(())
    }
}

impl<E: Env> Backend for Caged<E> {
    fn lost(&mut self) -> Option<String> {
        self.lost.take()
    }
    fn budget(&self) -> Budget {
        self.budget
    }
    fn client(&mut self) -> &mut Client {
        &mut self.client
    }
    fn keep(&mut self) -> &mut Keep {
        &mut self.keep
    }
    fn download(&mut self, handle: &str) -> Result<crate::Download, String> {
        let t = self.tabs.current().copied().ok_or_else(no_page)?;
        let found = self.sandbox.download_tab(t, handle);
        found
            .map_err(|e| e.to_string())?
            .ok_or_else(|| no_download(handle))
    }
    fn crawls(&self) -> Option<&crawl::Ready> {
        self.crawls.as_ref()
    }
    fn usage(&self) -> crate::Usage {
        self.sandbox.usage()
    }
    fn spend(&mut self, (requests, bytes): (usize, usize)) {
        self.sandbox.spend(requests, bytes);
    }
    fn stop_report(&self) -> Option<crate::SandboxStop> {
        self.sandbox.stop_report()
    }
    fn receipts(&mut self) -> Option<&mut crate::receipt::History> {
        Some(&mut self.sandbox.receipts)
    }
    fn allow_files(&self) -> bool {
        self.options.allow_files
    }

    fn open(&mut self, url: &str) -> Result<Outcome, LoadError> {
        self.recover()?;
        let (id, mut opened) = self.sandbox.open_tab(url, self.options.clone())?;
        self.keep.take(&mut opened);
        let handle = self.tabs.take_current().map(|(h, t)| {
            self.sandbox.close_tab(t);
            h
        });
        self.tabs.put(self.last_step(), handle, id);
        Ok(opened)
    }

    fn observe(&mut self, full: bool) -> Result<String, String> {
        let t = self.tabs.current().copied().ok_or_else(no_page)?;
        self.sandbox
            .observe_tab_at(t, full, self.detail, self.budget)
            .map_err(|e| e.to_string())
    }

    fn set_detail(&mut self, detail: pageon_agent::Detail) {
        self.detail = detail;
    }

    fn act(&mut self, action: Action) -> Result<Outcome, ActionError> {
        let t = self
            .tabs
            .current()
            .copied()
            .ok_or_else(|| ActionError::Unsupported(no_page()))?;
        let reads = self.tabs.reads(&action)?;
        let mut o = self.sandbox.act_tab(t, action)?;
        let opened = self.follow(&mut o, self.last_step());
        self.tabs.read(reads, opened, &o)?;
        Ok(o)
    }

    fn input(&mut self, action: Action) -> Result<Outcome, ActionError> {
        let t = self
            .tabs
            .current()
            .copied()
            .ok_or_else(|| ActionError::Unsupported(no_page()))?;
        let mut o = self.sandbox.act_tab_as_person(t, action)?;
        // No step: a reset cannot open it again.
        let _ = self.follow(&mut o, None);
        // A person looks at the window they opened.
        if let Some(h) = o.opened.as_ref().and_then(OpenedTab::handle) {
            self.select(h);
        }
        Ok(o)
    }

    fn view(&mut self, kind: Dump) -> Result<String, String> {
        let t = self.tabs.current().copied().ok_or_else(no_page)?;
        if let Dump::Markdown(options) = kind {
            return self
                .read(Read::Markdown {
                    budget: self.budget,
                    options,
                })
                .map_err(|e| e.to_string());
        }
        self.sandbox
            .view_tab(t, kind, self.budget)
            .map_err(|e| e.to_string())
    }

    fn read(&mut self, read: crate::Read) -> Result<String, ActionError> {
        let t = self
            .tabs
            .current()
            .copied()
            .ok_or_else(|| ActionError::Unsupported(no_page()))?;
        self.sandbox.read_tab(t, read)
    }

    fn offer(&self) -> toolset::Offer {
        self.offer
    }

    fn state(&mut self, seen: Option<u64>) -> Result<(u64, Option<StorageState>), String> {
        let state = self.sandbox.storage_state_since(seen);
        let state = state.map_err(|e| e.to_string())?;
        if state.1.is_some() {
            self.last.clone_from(&state.1);
        }
        Ok(state)
    }

    fn has_tab(&self) -> bool {
        self.tabs.current().is_some()
    }

    fn screenshot(&mut self, o: &crate::ScreenshotOptions) -> Result<crate::Image, PaintError> {
        let t = self.tabs.current().copied().ok_or_else(no_page_paint)?;
        self.sandbox.screenshot_tab(t, o)
    }

    fn crop(&mut self, r: &str, o: &crate::ScreenshotOptions) -> Result<crate::Image, PaintError> {
        let t = self.tabs.current().copied().ok_or_else(no_page_paint)?;
        self.sandbox.crop_tab(t, r, 8.0, o)
    }

    fn recorder(&self) -> Option<&dyn pageon_env::Recorder> {
        self.sandbox.env().recorder()
    }

    fn lookahead(&mut self, actions: Vec<Action>) -> Result<crate::Lookahead, String> {
        let t = self.tabs.current().copied().ok_or_else(no_page)?;
        self.sandbox
            .lookahead_tab(t, actions)
            .map_err(|e| e.to_string())
    }

    fn set_aside(&mut self) -> Result<(), String> {
        let pages = self.sandbox.set_aside().map_err(|e| e.to_string())?;
        self.aside = Some((pages, self.tabs.set_aside()));
        if let Some(s) = &self.state
            && let Err(e) = self.sandbox.set_storage_state(s)
        {
            self.settle(true);
            return Err(e.to_string());
        }
        Ok(())
    }

    fn settle(&mut self, back: bool) -> bool {
        if let Some((pages, tabs)) = self.aside.take() {
            self.sandbox.settle(pages, back);
            if back {
                self.tabs = tabs;
            }
        }
        self.has_tab()
    }

    fn new_tab(&mut self, url: &str) -> Result<Outcome, LoadError> {
        self.recover()?;
        let (id, mut opened) = self.sandbox.open_tab(url, self.options.clone())?;
        self.keep.take(&mut opened);
        self.tabs.put(self.last_step(), None, id);
        Ok(opened)
    }

    fn current_url(&mut self) -> Option<String> {
        let t = *self.tabs.current()?;
        self.sandbox.page_tab(t).ok().map(|(url, _)| url)
    }

    fn list(&mut self) -> Vec<(u32, String, String)> {
        let ids: Vec<(u32, u32)> = self
            .tabs
            .in_order()
            .into_iter()
            .map(|(h, t)| (h, *t))
            .collect();
        ids.into_iter()
            .map(|(h, t)| {
                let (url, title) = self.sandbox.page_tab(t).unwrap_or_default();
                (h, url, title)
            })
            .collect()
    }

    fn tabs(&self) -> &dyn TabSet {
        &self.tabs
    }

    fn again(&mut self, n: Option<usize>) {
        self.tabs.again = n;
    }

    fn select(&mut self, h: u32) -> bool {
        self.tabs.select(h)
    }

    fn close(&mut self, h: u32) -> bool {
        match self.tabs.remove(h) {
            Some(t) => {
                self.sandbox.close_tab(t);
                true
            }
            None => false,
        }
    }
}

impl<E: Env> Caged<E> {
    /// After an action: closes the tab whose page closed it, and opens the window it opened;
    /// `Err`: it did not load.
    pub(super) fn follow(&mut self, o: &mut Outcome, step: Option<usize>) -> Result<(), LoadError> {
        let mut opened = Ok(());
        if o.closed {
            if let Some(t) = self.tabs.take_closed() {
                self.sandbox.close_tab(t);
            }
        } else if self.tabs.count() < MAX_TABS
            && let Some(&t) = self.tabs.current()
        {
            match self.sandbox.popup_tab(t, self.tabs.upcoming()) {
                Some(Ok(PopupLoaded::Tab(id, opened))) => {
                    if opened.closed {
                        self.sandbox.close_tab(id);
                    }
                    let tab = (!opened.closed).then(|| self.tabs.put_behind(step, id));
                    o.popup_opened(tab, &opened);
                }
                Some(Ok(PopupLoaded::File(d))) => o.popup_file(d),
                Some(Err(e)) => opened = Err(e),
                None => {}
            }
        }
        self.keep.take(o);
        opened
    }
}

pub(super) struct Local<'s, E: Env> {
    pub(super) client: Client,
    pub(super) keep: Keep,
    pub(super) crawls: Option<crawl::Ready>,
    pub(super) session: &'s Session<E>,
    pub(super) tabs: Tabs<Tab<'s, E>>,
    pub(super) options: LoadOptions,
    pub(super) budget: Budget,
    pub(super) state: Option<StorageState>,
    pub(super) offer: toolset::Offer,
    pub(super) detail: pageon_agent::Detail,
}

impl<E: Env> Backend for Local<'_, E> {
    fn budget(&self) -> Budget {
        self.budget
    }
    fn client(&mut self) -> &mut Client {
        &mut self.client
    }
    fn keep(&mut self) -> &mut Keep {
        &mut self.keep
    }
    fn download(&mut self, handle: &str) -> Result<crate::Download, String> {
        let t = self.tabs.current().ok_or_else(no_page)?;
        let mut all = t.downloads().iter();
        let found = all.find(|d| d.handle == handle).cloned();
        found.ok_or_else(|| no_download(handle))
    }
    fn crawls(&self) -> Option<&crawl::Ready> {
        self.crawls.as_ref()
    }
    fn allow_files(&self) -> bool {
        self.options.allow_files
    }

    fn open(&mut self, url: &str) -> Result<Outcome, LoadError> {
        let mut tab = self.session.open(url, self.options.clone())?;
        let handle = self.tabs.take_current().map(|(h, t)| {
            t.let_go();
            h
        });
        tab.set_view(self.budget, Mode::Diff);
        let mut opened = tab.opened().clone();
        self.keep.take(&mut opened);
        self.tabs.put(self.last_step(), handle, tab);
        Ok(opened)
    }

    fn observe(&mut self, full: bool) -> Result<String, String> {
        let t = self.tabs.current_mut().ok_or_else(no_page)?;
        t.set_detail(self.detail);
        Ok(if full { t.observe_full() } else { t.observe() })
    }

    fn set_detail(&mut self, detail: pageon_agent::Detail) {
        self.detail = detail;
    }

    fn act(&mut self, action: Action) -> Result<Outcome, ActionError> {
        let reads = self.tabs.reads(&action)?;
        let t = self
            .tabs
            .current_mut()
            .ok_or_else(|| ActionError::Unsupported(no_page()))?;
        let mut o = t.act(action)?;
        let opened = self.follow(&mut o, self.last_step());
        self.tabs.read(reads, opened, &o)?;
        Ok(o)
    }

    fn input(&mut self, action: Action) -> Result<Outcome, ActionError> {
        let t = self
            .tabs
            .current_mut()
            .ok_or_else(|| ActionError::Unsupported(no_page()))?;
        let mut o = t.act_as_person(action)?;
        // No step: a reset cannot open it again.
        let _ = self.follow(&mut o, None);
        if let Some(h) = o.opened.as_ref().and_then(OpenedTab::handle) {
            self.select(h);
        }
        Ok(o)
    }

    fn view(&mut self, kind: Dump) -> Result<String, String> {
        let t = self.tabs.current().ok_or_else(no_page)?;
        if let Dump::Markdown(options) = kind {
            return self
                .read(Read::Markdown {
                    budget: self.budget,
                    options,
                })
                .map_err(|e| e.to_string());
        }
        Ok(t.view(kind, self.budget))
    }

    fn read(&mut self, read: crate::Read) -> Result<String, ActionError> {
        let t = self
            .tabs
            .current_mut()
            .ok_or_else(|| ActionError::Unsupported(no_page()))?;
        t.read(&read)
    }

    fn offer(&self) -> toolset::Offer {
        self.offer
    }

    fn state(&mut self, seen: Option<u64>) -> Result<(u64, Option<StorageState>), String> {
        Ok(self.session.storage_state_since(seen))
    }

    fn has_tab(&self) -> bool {
        self.tabs.current().is_some()
    }

    fn screenshot(&mut self, o: &crate::ScreenshotOptions) -> Result<crate::Image, PaintError> {
        let t = self.tabs.current_mut().ok_or_else(no_page_paint)?;
        t.screenshot(o)
    }

    fn crop(&mut self, r: &str, o: &crate::ScreenshotOptions) -> Result<crate::Image, PaintError> {
        let t = self.tabs.current_mut().ok_or_else(no_page_paint)?;
        t.crop(r, 8.0, o)
    }

    fn recorder(&self) -> Option<&dyn pageon_env::Recorder> {
        self.session.env().recorder()
    }

    fn lookahead(&mut self, _actions: Vec<Action>) -> Result<crate::Lookahead, String> {
        Err(UNFORKABLE.into())
    }

    // One process holds one session: what was there cannot be kept.
    fn settle(&mut self, back: bool) -> bool {
        if back {
            self.tabs.set_aside();
        }
        self.has_tab()
    }

    fn set_aside(&mut self) -> Result<(), String> {
        self.tabs.set_aside();
        self.session.clear();
        if let Some(s) = &self.state {
            self.session.set_storage_state(s);
        }
        Ok(())
    }
    fn new_tab(&mut self, url: &str) -> Result<Outcome, LoadError> {
        let mut tab = self.session.open(url, self.options.clone())?;
        tab.set_view(self.budget, Mode::Diff);
        let mut opened = tab.opened().clone();
        self.keep.take(&mut opened);
        self.tabs.put(self.last_step(), None, tab);
        Ok(opened)
    }

    fn list(&mut self) -> Vec<(u32, String, String)> {
        self.tabs
            .in_order()
            .into_iter()
            .map(|(h, t)| (h, t.url().to_string(), t.title()))
            .collect()
    }

    fn tabs(&self) -> &dyn TabSet {
        &self.tabs
    }

    fn again(&mut self, n: Option<usize>) {
        self.tabs.again = n;
    }

    fn select(&mut self, h: u32) -> bool {
        self.tabs.select(h)
    }

    fn close(&mut self, h: u32) -> bool {
        self.tabs.remove(h).map(crate::Tab::close).is_some()
    }
}

impl<E: Env> Local<'_, E> {
    /// After an action: closes the tab whose page closed it, and opens the window it opened;
    /// `Err`: it did not load.
    pub(super) fn follow(&mut self, o: &mut Outcome, step: Option<usize>) -> Result<(), LoadError> {
        let mut opened = Ok(());
        if o.closed {
            self.tabs.take_closed();
        } else if self.tabs.count() < MAX_TABS
            && let next = self.tabs.upcoming()
            && let Some(t) = self.tabs.current_mut()
        {
            match t.popup_as(Some(next)) {
                Some(Ok(crate::Popup::Tab(mut t))) => {
                    let opened = t.opened().clone();
                    t.set_view(self.budget, Mode::Diff);
                    let tab = (!opened.closed).then(|| self.tabs.put_behind(step, *t));
                    o.popup_opened(tab, &opened);
                }
                Some(Ok(crate::Popup::File(d))) => o.popup_file(d),
                Some(Err(e)) => opened = Err(e),
                None => {}
            }
        }
        self.keep.take(o);
        opened
    }
}

pub(super) fn no_page() -> String {
    "no page is open".into()
}

pub(super) fn no_page_paint() -> PaintError {
    PaintError::Ref(ActionError::Unsupported(no_page()))
}

/// The page facts expectations read, from the backend (the whole page, not the budgeted view;
/// the agent's observation baseline is untouched).
pub(super) struct BackendFacts<'a>(pub(super) &'a mut dyn Backend);

impl crate::verify::OpenPage for BackendFacts<'_> {
    fn url(&mut self) -> Option<String> {
        self.0.current_url()
    }

    fn read(&mut self, read: Read) -> Result<String, ActionError> {
        self.0.read(read)
    }

    fn act(&mut self, action: Action) -> Result<Outcome, ActionError> {
        if self.0.client().stopped() {
            return Err(ActionError::Unsupported("the call was cancelled".into()));
        }
        self.0.act(action)
    }
}
