//! Tabs: live pages an agent acts on. Each action resolves a ref from the tab's observation,
//! checks actionability, dispatches trusted input with the browser's default actions, settles
//! on virtual time, follows the navigation it started, and returns a typed outcome, or a
//! typed error that says what to do next.

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;
use std::str::FromStr;

use pageon_agent::{Episode, Mode, RefError};
use pageon_dom::NodeId;
use pageon_env::Env;
use pageon_js::windows::{Place, Sent};
use pageon_js::{Dialog, NavRequest};

use crate::load::{Loaded, Start};
use crate::steps::{Enter, Steps};
use crate::{
    Budget, Document, LiveDoc, LoadError, LoadOptions, PageError, RequestEntry, Session, Visibility,
};

mod action;
mod cell;
mod error;
mod files;
mod history;
mod outcome;
mod range;
mod resolve;
mod run;
mod tools;
mod views;

pub use action::*;
pub use error::*;
use history::*;
pub use outcome::*;
use tools::*;
use views::*;

/// What a popup turned out to be ([`Tab::popup`]).
pub enum Popup<'s, E: Env> {
    /// A page, in a tab of its own.
    Tab(Box<Tab<'s, E>>),
    /// A file: a download of the tab that opened it.
    File(Download),
}

/// A step begins: when it is run again, the page's work ends where it was cut before.
fn begin(env: &dyn Env) {
    pageon_env::turns::begin(env.recorder().and_then(|r| r.next_stops()));
}

/// A page reads back only what a page of its origin copied.
const CLIPBOARD_KEPT: &str =
    "the page may not read the clipboard: it did not copy what is on it; paste into the field";

impl<E: Env> fmt::Debug for Popup<'_, E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Tab(t) => write!(f, "Tab({:?})", t.url()),
            Self::File(d) => write!(f, "File({:?})", d.filename),
        }
    }
}

/// A window an action opened, not loaded yet.
#[derive(Debug)]
struct Pending {
    place: Place,
    shows: Shows,
    /// What the action did besides, if its line is still to be shown.
    outcome: Option<Outcome>,
}

/// What a new window shows.
#[derive(Debug)]
enum Shows {
    /// What the page asked for.
    Request(Box<pageon_net::Client>, NavRequest),
    /// A download the agent reads: its stored bytes, with no request.
    File(Download),
}

/// A live page in a [`Session`]: its documents keep running between actions.
pub struct Tab<'s, E: Env> {
    pub(crate) session: &'s Session<E>,
    /// The tab as a window other tabs may know.
    place: Place,
    /// The window the last action opened, until [`Tab::popup`] loads it.
    pending: Option<Pending>,
    /// What the last action's requests carry as their cause.
    cause: Option<pageon_env::Cause>,
    options: LoadOptions,
    pub(crate) doc: Document,
    /// The history of the tab, which it shares with the page it shows.
    steps: Rc<RefCell<Steps>>,
    /// How many documents the tab loaded.
    doc_seq: u64,
    /// The page's history calls are being applied.
    moving: bool,
    pub(crate) episode: Episode,
    downloads: Vec<Download>,
    opened: Outcome,
    /// Decoded images, once the tab has been painted.
    pub(crate) images: Option<Rc<pageon_layout::Images>>,
    /// Report steps to a recording; off for protocol tabs (CDP).
    pub(crate) record_steps: bool,
    /// The steps of the wait that goes on ([`Action::Await`]), and whether it has a line in the
    /// next observation.
    waited: Option<(Outcome, bool)>,
    /// The recorded step that opened this tab, which names it.
    born: Option<usize>,
    /// The last recorded step here: a window that opens now is its.
    last_step: Option<usize>,
    /// Observations since the last step (they assign refs; a re-run repeats them).
    observed: u32,
    /// When the last command here ended ([`Env::uptime_ms`]).
    used: Option<u64>,
    /// The page tools the agent last saw, to print them only when they change.
    tools_seen: Option<(u32, Vec<tools::ToolLine>)>,
    /// The frame where the pointer's button went down (protocol clients' presses).
    pressed_frame: Option<usize>,
    /// The main document's engine and how many console messages the tab has reported from it.
    console_seen: (usize, u64),
    /// A drag that starts is handed to the protocol client instead of running (CDP
    /// `Input.setInterceptDrags`).
    intercept_drags: bool,
    /// Challenge vendors the task's policy refused a request to, with the option that grants
    /// each (named in the challenge until the session grants it).
    refused_vendors: Vec<(&'static str, String)>,
    /// The tokens solved challenge widgets left on the page, as of the last action: redacted
    /// wherever page content is shown (the agent learns only that a widget was cleared).
    challenge_tokens: Vec<String>,
    /// The last capture without the secrets.
    masked: std::cell::RefCell<Option<Masked>>,
    /// The long text the agent reads in parts.
    long: std::cell::RefCell<Option<(views::LongKey, crate::parts::Whole)>>,
    /// Where a frame sent the tab, with the frame's client, until the action ends.
    sent: Option<(pageon_net::Client, NavRequest)>,
}

/// A capture with handles in place of the secrets.
struct Masked {
    from: Rc<pageon_agent::Capture>,
    /// How many secrets there were.
    secrets: usize,
    capture: Rc<pageon_agent::Capture>,
}

impl<E: Env> fmt::Debug for Tab<'_, E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Tab")
            .field("url", &self.doc.final_url)
            .field("history", &self.history())
            .finish_non_exhaustive()
    }
}

/// The path (frame positions) from the top document to frame `idx` (capture order).
fn frame_path(root: &Document, idx: usize) -> Option<Vec<usize>> {
    let mut nodes: Vec<(Option<usize>, usize, Option<&Document>)> = vec![(None, 0, Some(root))];
    let mut i = 0;
    while i < nodes.len() {
        if let Some(d) = nodes[i].2 {
            for (k, fr) in d.frames().iter().enumerate() {
                nodes.push((Some(i), k, fr.document()));
            }
        }
        i += 1;
    }
    let mut path = Vec::new();
    let mut cur = idx;
    loop {
        let (parent, pos, _) = *nodes.get(cur)?;
        match parent {
            Some(p) => {
                path.push(pos);
                cur = p;
            }
            None => break,
        }
    }
    path.reverse();
    Some(path)
}

fn doc_ref<'a>(root: &'a Document, path: &[usize]) -> Option<&'a Document> {
    let mut d = root;
    for &k in path {
        d = d.frames.get(k)?.document.as_deref()?;
    }
    Some(d)
}

/// A frame of a tab in capture order (0: the main document), for protocol clients.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FrameMeta {
    /// The parent frame's index.
    pub(crate) parent: Option<usize>,
    /// URL.
    pub(crate) url: String,
    /// The `<iframe>`'s `name`.
    pub(crate) name: String,
    /// The `<iframe>` element in the parent document.
    pub(crate) owner: Option<NodeId>,
    /// Whether it has a document.
    pub(crate) loaded: bool,
    /// Its window, and which load of the page put its document there.
    pub(crate) shows: (Window, u32),
}

/// A frame's window in the page's tree. A frame that could not load has none (number 0, as the
/// page's own): its element in the window around it tells it apart.
pub(crate) type Window = (u32, Option<NodeId>);

fn px(layout: &pageon_layout::Layout, id: NodeId, prop: &str) -> f64 {
    layout
        .style(id, prop)
        .and_then(|v| v.trim_end_matches("px").parse::<f64>().ok())
        .unwrap_or(0.0)
}

/// The origin of an `<iframe>`'s content box in its document's coordinates.
fn content_origin(doc: &Document, owner: NodeId) -> (f64, f64) {
    frame_origin_in(&doc.layout(), owner)
}

fn frame_origin_in(layout: &pageon_layout::Layout, owner: NodeId) -> (f64, f64) {
    let Some(b) = layout.client_rect(owner) else {
        return (0.0, 0.0);
    };
    (
        f64::from(b.x) + px(layout, owner, "border-left-width") + px(layout, owner, "padding-left"),
        f64::from(b.y) + px(layout, owner, "border-top-width") + px(layout, owner, "padding-top"),
    )
}

fn doc_at<'a>(root: &'a mut Document, path: &[usize]) -> Option<&'a mut Document> {
    let mut d = root;
    for &k in path {
        d = d.frames.get_mut(k)?.document.as_deref_mut()?;
    }
    Some(d)
}

/// Whether a page had nothing to do in the time it was given: that time stays owed, as short
/// looks would else never add up to what the page waits for.
pub(crate) fn passed_by(did: &Result<Outcome, ActionError>) -> bool {
    did.as_ref().is_ok_and(|o| o.action.is_empty())
}

/// The time a page is given before a look: what passed from `used` to `now`, if it is enough to
/// matter.
pub(crate) fn owed(used: Option<u64>, now: Option<u64>) -> Option<u64> {
    /// Less than this is the time a program takes, not one an agent or a person does.
    const LEAST_MS: u64 = 250;
    /// More is not made up for.
    const MOST_MS: u64 = 60_000;
    let ms = now?.saturating_sub(used?);
    (ms >= LEAST_MS).then(|| ms.min(MOST_MS))
}

/// Copies the live state of every document (DOM, modals, focus, errors) into its snapshot.
pub(crate) fn refresh(doc: &mut Document) {
    if let Some(live) = &doc.live {
        let dom = live.dom.borrow();
        if dom.changes() != doc.dom.changes() {
            doc.dom = dom.clone();
        }
        doc.js.selection = crate::capture::Selection::of(&dom);
        drop(dom);
        let engine = live.engine.borrow();
        if let Some(r) = engine.realm(live.realm) {
            let st = r.st.borrow();
            doc.js.modals.clone_from(&st.modals);
            doc.js.defined = st.custom.defined();
            doc.js.focused = doc.dom.focused();
        }
        doc.js.listening = engine.listening(live.realm);
        doc.js.scroll = crate::Scroll::of(&engine, live.realm);
        doc.js.errors = engine.errors_of(live.realm);
        doc.summary.errors = doc.js.errors.len();
    }
    for f in &mut doc.frames {
        if let Some(d) = f.document.as_deref_mut() {
            refresh(d);
        }
    }
}

impl<E: Env> Drop for Tab<'_, E> {
    fn drop(&mut self) {
        self.unname(false);
        self.close_streams();
        let origin = crate::frames::origin_of(&self.doc.final_url);
        let code = &mut self.session.net().borrow_mut().code;
        if code.closing(&origin)
            && let Some(page) = &self.doc.page
        {
            page.keep_code(code);
        }
    }
}

impl<'s, E: Env> Tab<'s, E> {
    /// Hands drags that start to the protocol client instead of running them (CDP
    /// `Input.setInterceptDrags`).
    pub(crate) fn set_intercept_drags(&mut self, on: bool) {
        self.intercept_drags = on;
    }

    /// Ends the page when the process is about to end: its connections close, its memory is
    /// left to the exit (freeing a large page takes a few percent of a one-shot open).
    pub fn leave(self) {
        self.is_left();
        self.close_streams();
        std::mem::forget(self);
    }

    /// Closes the tab: its page may save what it has.
    pub fn close(self) {
        self.is_left();
        self.let_go();
    }

    /// Drops the tab now: another page takes its place.
    pub(crate) fn let_go(mut self) {
        self.unname(true);
    }

    /// Tells the recording that this tab goes.
    fn unname(&mut self, now: bool) {
        if let Some(n) = self.born.take()
            && let Some(rec) = self.session.env().recorder()
        {
            rec.closed(n, now);
        }
    }

    fn is_left(&self) {
        if let Some(page) = &self.doc.page {
            page.is_left(0, self.session.env());
        }
    }

    /// Closes the realtime connections of the page's documents (it is going away).
    fn close_streams(&self) {
        let env = self.session.env();
        if let Some(page) = &self.doc.page {
            for e in page.engines.borrow().values() {
                if let Ok(mut e) = e.try_borrow_mut()
                    && e.has_streams()
                {
                    e.close_streams(env);
                }
            }
        } else if let Some(live) = &self.doc.live
            && let Ok(mut e) = live.engine.try_borrow_mut()
            && e.has_streams()
        {
            e.close_streams(env);
        }
    }

    pub(crate) fn open(
        session: &'s Session<E>,
        input: &str,
        mut options: LoadOptions,
        record_steps: bool,
    ) -> Result<Self, LoadError> {
        let hooks = session.env().hooks();
        crate::taking_part::scripts(hooks.as_ref(), &mut options);
        let place = Place {
            id: session.windows().borrow_mut().add(None, "", false),
            windows: session.windows().clone(),
        };
        begin(session.env());
        let mut tab = match Self::load(session, place, input, None, options, None)? {
            Popup::Tab(t) => *t,
            Popup::File(d) => return Err(LoadError::UnsupportedContentType(d.content_type)),
        };
        tab.record_steps = record_steps;
        tab.record_step(
            format!("open {input}"),
            serde_json::json!({"open": {"url": input, "options": &tab.options}}),
            None,
        );
        tab.opened.notes = crate::taking_part::notes(hooks.as_ref(), &mut tab);
        Ok(tab)
    }

    /// Loads a page into a new tab, for the page that asked (`initiator`) or for the agent.
    fn load(
        session: &'s Session<E>,
        place: Place,
        input: &str,
        initiator: Option<(&pageon_net::Client, &NavRequest)>,
        options: LoadOptions,
        preloaded: Option<&Download>,
    ) -> Result<Popup<'s, E>, LoadError> {
        let net = session.net();
        {
            let mut n = net.borrow_mut();
            n.allow_private = options.allow_private_network;
            n.loopback.clone_from(&options.loopback);
            n.robots = options.robots;
            n.prefer_markdown = options.prefer_markdown;
            n.take_log();
        }
        let steps = Steps::new(input.to_string());
        let at = steps.at(&[]);
        let start = Start {
            steps: Some(&steps),
            history: at.as_ref().map(|at| (at, None)),
            keep: true,
            initiator,
            preloaded,
            place: Some(&place),
            ..Start::default()
        };
        session.keep_code(&crate::frames::origin_of(input));
        let loaded = crate::load::open(input, session.env(), net, options.clone(), start);
        let requests = net.borrow_mut().take_log();
        let mut doc = match loaded? {
            Loaded::Page(d) => *d,
            Loaded::Download(d) => return Ok(Popup::File(d)),
        };
        session.seen(doc.loaded_at);
        session.shows(&doc, place.id);
        doc.summary.requests = requests.len();
        doc.summary.blocked = requests
            .iter()
            .filter(|e| matches!(e.outcome, crate::RequestOutcome::Blocked(_)))
            .count();
        let opened = Outcome {
            action: format!("open {input}"),
            navigated: Some(doc.final_url.clone()),
            dialogs: std::mem::take(&mut doc.js.dialogs),
            popups: std::mem::take(&mut doc.js.popups),
            downloads: Vec::new(),
            errors: doc.js.errors.clone(),
            requests: requests.clone(),
            settled: Settle {
                virtual_ms: doc.summary.virtual_ms,
                pending_timers: doc.summary.pending_timers,
            },
            http_status: doc.http_status(),
            refusal: doc.refusal.clone(),
            ..Outcome::default()
        };
        crate::policy::note_withheld(&mut doc.held, &requests);
        doc.requests = requests;
        let steps = history::steps_of(&doc);
        let mut tab = Self {
            session,
            place,
            pending: None,
            cause: None,
            options,
            steps,
            doc_seq: 1,
            moving: false,
            doc,
            episode: Episode::new(Budget::o200k(4000), Mode::Diff),
            downloads: Vec::new(),
            opened,
            images: None,
            tools_seen: None,
            record_steps: false,
            born: None,
            last_step: None,
            observed: 0,
            used: session.env().uptime_ms(),
            pressed_frame: None,
            waited: None,
            console_seen: (0, 0),
            intercept_drags: false,
            refused_vendors: Vec::new(),
            challenge_tokens: Vec::new(),
            masked: std::cell::RefCell::default(),
            long: std::cell::RefCell::default(),
            sent: None,
        };
        // History changes the page made while loading (a router's `replaceState`).
        let mut load_out = Outcome::default();
        tab.apply_history(&mut load_out);
        tab.converse();
        let mut opened = std::mem::take(&mut tab.opened);
        if let Some(page) = tab.doc.page.clone() {
            tab.keep_files(&page, &mut opened);
        }
        opened.challenge = tab.challenges(&opened.requests);
        opened.closed = tab.place.gone();
        opened.busy = !pageon_env::turns::stops().is_empty();
        tab.redact_outcome(&mut opened);
        tab.opened = opened;
        Ok(Popup::Tab(Box::new(tab)))
    }

    /// Loads the window the last action opened, in a tab of its own: the page's request, with
    /// the page as its initiator. The two pages can talk (`opener`, `postMessage`) unless the
    /// site asked otherwise. `None`: the action opened none, or a script closed it already.
    ///
    /// After `goto download:N` it is the file as a page, or the error why it cannot be read.
    pub fn popup(&mut self) -> Option<Result<Popup<'s, E>, LoadError>> {
        self.popup_as(None)
    }

    /// [`popup`](Self::popup), as the tab `t{handle}` of a session that keeps tabs by handle:
    /// the action's line names it.
    pub(crate) fn popup_as(
        &mut self,
        handle: Option<u32>,
    ) -> Option<Result<Popup<'s, E>, LoadError>> {
        let mut p = self.pending.take().filter(|p| !p.place.gone())?;
        let rec = self.session.env().recorder().filter(|_| self.record_steps);
        if rec.is_some_and(|r| !r.window_loads()) {
            return None;
        }
        // Where the page sent its new window meanwhile (`w.location = …`).
        let sent = p.place.windows.borrow_mut().take_sent(p.place.id);
        let (shows, file) = match (p.shows, sent) {
            (Shows::File(d), _) => (None, Some(d)),
            (
                Shows::Request(..),
                Some(Sent {
                    client,
                    request: Some(r),
                }),
            ) => (Some((client, r)), None),
            (Shows::Request(client, request), _) => (Some((*client, request)), None),
        };
        begin(self.session.env());
        let net = self.session.net().clone();
        net.borrow_mut().cause.clone_from(&self.cause);
        let options = self.options.clone();
        let url = match (&shows, &file) {
            (Some((_, r)), _) => r.url.clone(),
            (None, d) => d.as_ref().map(|d| d.url.clone()).unwrap_or_default(),
        };
        let by = shows.as_ref().map(|(client, request)| (client, request));
        let mut r = Self::load(self.session, p.place, &url, by, options, file.as_ref());
        // The agent wanted to read it, and has it as a file already.
        if let (Some(_), Ok(Popup::File(d))) = (&file, &r) {
            r = Err(LoadError::UnsupportedContentType(d.content_type.clone()));
        }
        net.borrow_mut().cause = None;
        if let Some(rec) = rec {
            rec.window_loaded(pageon_env::turns::stops());
        }
        match &mut r {
            Ok(Popup::Tab(t)) => {
                t.record_steps = self.record_steps;
                t.born = self.last_step.filter(|n| Some(*n) != self.born);
                let hooks = self.session.env().hooks();
                t.opened.notes = crate::taking_part::notes(hooks.as_ref(), &mut **t);
                if file.is_some() {
                    // Its handles go on meaning the same files.
                    t.downloads.clone_from(&self.downloads);
                }
                if let Some(o) = &mut p.outcome {
                    let handle = handle.filter(|_| !t.opened.closed);
                    o.popup_opened(handle, &t.opened);
                    self.episode.note_again(o.to_string());
                }
            }
            Ok(Popup::File(d)) => {
                d.handle = format!("download:{}", self.downloads.len() + 1);
                self.downloads.push(d.clone());
                if let Some(o) = &mut p.outcome {
                    o.popup_file(d.clone());
                    self.episode.note_again(o.to_string());
                }
            }
            Err(_) => {}
        }
        Some(r)
    }

    /// Runs the windows of the session that messages wait for until none does: a sign-in
    /// window's answer reaches the page that opened it, which sees that the window closed, and
    /// a sign-out in one tab reaches the others of the site.
    fn converse(&mut self) {
        let (id, windows) = (self.place.id, &self.place.windows);
        let linked = windows.borrow().linked(id);
        if linked.is_empty() && windows.borrow().with_mail().is_empty() {
            return;
        }
        if let Some(url) = self
            .doc
            .live
            .as_ref()
            .and_then(|l| l.engine.borrow().url(l.realm))
        {
            windows.borrow_mut().moved(id, &url);
        }
        // Long enough for a page that looks once a second whether its window closed.
        let window = (self.options.settle_ms as f64).min(1000.0);
        let open = !self.place.gone();
        self.look(&linked, window);
        self.answer(window);
        // Another tab still keeps a database that this one waits for: it had its time.
        if self.session.free_databases(windows, id) {
            self.answer(window);
        }
        // The window closed on an answer: its opener looks once more.
        if open && self.place.gone() {
            self.look(&linked, window);
        }
    }

    /// Runs the windows that messages wait for, for `window` ms of their time, until none does.
    fn answer(&self, window: f64) {
        let env = self.session.env();
        let windows = &self.place.windows;
        for _ in 0..crate::frames::MAX_PUMP {
            let mut any = false;
            let waiting = windows.borrow().with_mail();
            for w in waiting {
                if let Some(page) = self.session.page_in(w) {
                    any = true;
                    page.frames.borrow_mut().collect_letters();
                    page.pump(env, window);
                    windows.borrow_mut().stir(w, true);
                }
            }
            if !any {
                break;
            }
        }
    }

    /// Runs the scripts of other windows for `window` ms of their time.
    fn look(&self, others: &[u32], window: f64) {
        let env = self.session.env();
        for &w in others {
            let Some(page) = self.session.page_in(w) else {
                continue;
            };
            page.look(env, window);
            self.place.windows.borrow_mut().stir(w, true);
        }
    }

    /// Takes what other windows left for this tab: what its scripts asked for while another
    /// tab was used, and the address it was sent to.
    fn arrive(&mut self, out: &mut Outcome) -> Result<(), ActionError> {
        let id = self.place.id;
        if !self.place.windows.borrow().waits(id) {
            return Ok(());
        }
        let sent = {
            let mut w = self.place.windows.borrow_mut();
            w.stir(id, false);
            w.take_sent(id)
        };
        if let Some(live) = self.doc.live.clone() {
            self.finish(0, &live, out)?;
        }
        let Some(sent) = sent else { return Ok(()) };
        let nav = sent
            .request
            .unwrap_or_else(|| NavRequest::get(self.doc.final_url.clone(), true));
        let mode = mode_of(&nav);
        self.navigate(Some(&sent.client), &nav, mode, out)
    }

    /// [`arrive`](Self::arrive) before the tab is used again; the next observation tells it.
    fn catch_up(&mut self) {
        if !self.place.windows.borrow().waits(self.place.id) {
            return;
        }
        let mut out = Outcome {
            action: "meanwhile".into(),
            ..Outcome::default()
        };
        let told = self.place.windows.borrow_mut().take_told(self.place.id);
        if let Some(line) = told {
            self.episode.note(line);
        }
        let result = self.arrive(&mut out);
        self.redact_outcome(&mut out);
        match result {
            Err(e) => self.episode.note(format!("err meanwhile: {e}")),
            Ok(()) if !out.quiet() => self.episode.note(out.to_string()),
            Ok(()) => {}
        }
    }

    /// Gives the page the time that passed since the tab was last used: a page does not stand
    /// still while an agent thinks. The next observation tells what came of it.
    fn go_on(&mut self) {
        let now = self.session.env().uptime_ms();
        if let Some(ms) = owed(self.used, now) {
            let did = self.act_now(Action::Meanwhile(ms), false);
            if !passed_by(&did) {
                self.used = self.session.env().uptime_ms();
            }
        }
    }

    /// Whether anything happens on the page within `ms` by itself.
    pub(super) fn goes_on(&self, ms: u64) -> bool {
        self.engines().iter().any(|e| {
            let e = e.borrow();
            e.pending_timers() + e.pending_requests() > 0 || e.has_streams()
        }) || self.late_refresh(ms).is_some()
    }

    /// Where the document's `<meta http-equiv="refresh">` sends the tab within `ms` from now.
    pub(super) fn late_refresh(&self, ms: u64) -> Option<NavRequest> {
        if self.doc.refreshed || self.doc.loaded_at == 0 {
            return None;
        }
        let shown = self.now().saturating_sub(self.doc.loaded_at);
        crate::load::refresh(&self.doc, shown.saturating_add(ms))
    }

    /// The vendor whose challenge widget frame `action`'s target lies in (the frame or one
    /// around it), if any.
    fn widget_target(&mut self, action: &Action) -> Option<&'static str> {
        let frame = match action {
            Action::WithDialog(inner, _) => return self.widget_target(inner),
            Action::Click(r)
            | Action::Type(r, _)
            | Action::Upload(r, _)
            | Action::Select(r, _)
            | Action::Paste(Some(r), _)
            | Action::Hover(r)
            | Action::Drag(r, _)
            | Action::Hold(r, _)
            | Action::ClickWith { at: At::Ref(r), .. } => self.locate(r).ok()?.0,
            Action::ClickAt(x, y)
            | Action::HoverAt(x, y)
            | Action::PointerDown(x, y)
            | Action::PointerUp(x, y)
            | Action::ClickWith {
                at: At::Point(x, y),
                ..
            } => self.hit(*x, *y).0,
            Action::Press(_) | Action::Paste(None, _) | Action::TypeFocused(_) => {
                self.focused_frame()
            }
            _ => return None,
        };
        let mut doc = &self.doc;
        for i in frame_path(&self.doc, frame)? {
            let f = doc.frames().get(i)?;
            if let Some(p) = crate::challenge::provider(f.url()) {
                return Some(p);
            }
            doc = f.document()?;
        }
        None
    }

    /// Moves the request log into `out` and into the list of the page shown now.
    fn take_requests(&mut self, out: &mut Outcome) {
        let mut log = self.session.net().borrow_mut().take_log();
        crate::policy::note_withheld(&mut self.doc.held, &log);
        let list = &mut self.doc.requests;
        list.extend(log.iter().cloned());
        list.drain(..list.len().saturating_sub(MAX_REQUESTS));
        out.requests.append(&mut log);
    }

    /// The challenge widgets the page shows now; `requests` are the ones just made, which may
    /// show the policy refusing a vendor.
    fn challenges(&mut self, requests: &[RequestEntry]) -> Vec<crate::challenge::Challenge> {
        for r in requests {
            if let Some(v) = crate::challenge::refused_vendor(r)
                && !self.refused_vendors.contains(&v)
            {
                self.refused_vendors.push(v);
            }
        }
        self.challenge_tokens = crate::challenge::tokens(&self.doc);
        let mut found = crate::challenge::detect(&self.doc);
        for c in &mut found {
            c.grant = self
                .refused_vendors
                .iter()
                .find(|(p, _)| *p == c.provider)
                .map(|(_, g)| g.clone());
        }
        found
    }

    /// The state hash: FNV-1a 64 of the URL, the HTML of the document and its
    /// frames, the agent view (control values) and storage, with secrets redacted.
    pub fn state_hash(&self) -> String {
        self.state().0
    }

    /// The state hash, the agent view, and the hashes of the parts (`url`, `html`, `view`,
    /// `storage`).
    fn state(&self) -> (String, String, Vec<(String, String)>) {
        let view = self.view(crate::Dump::Ax, Budget::o200k(1_000_000));
        let url = format!("{}\n", self.doc.final_url);
        let mut html = String::new();
        for d in crate::capture::frame_documents(&self.doc)
            .into_iter()
            .flatten()
        {
            html.push_str(&d.dump(crate::Dump::Html));
            html.push('\n');
        }
        let view_part = format!("{view}\n");
        let storage = serde_json::to_string(&self.session.stored_text()).unwrap_or_default();
        let text = format!("{url}{html}{view_part}{storage}");
        let parts = [
            ("url", url),
            ("html", html),
            ("view", view_part),
            ("storage", storage),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), pageon_env::fnv64(&self.redact(v))))
        .collect();
        (pageon_env::fnv64(&self.redact(text)), view, parts)
    }

    /// Reports the step that just ended to the session's recording, if it keeps steps.
    fn record_step(
        &mut self,
        action: String,
        input: serde_json::Value,
        target: Option<pageon_env::Target>,
    ) {
        let observed = std::mem::take(&mut self.observed);
        if !self.record_steps {
            return;
        }
        let Some(rec) = self.session.env().recorder() else {
            return;
        };
        let (hash, view, parts) = self.state();
        let opens = input.get("open").is_some();
        // A tab that no step opened (a person did) has a name that no step can go to.
        let tab = (!opens).then(|| self.born.unwrap_or(rec.len()));
        self.last_step = rec.step(pageon_env::Step {
            action: self.redact(action),
            input,
            tab,
            closed: Vec::new(),
            at: pageon_env::Cursor::default(),
            observed,
            hash,
            parts,
            view,
            target,
            checks: Vec::new(),
            cost: None,
            window: false,
            stops: pageon_env::turns::stops(),
            window_stops: Vec::new(),
        });
        if opens {
            self.born = self.last_step;
        }
    }

    /// `v` with every string redacted (secrets inside JSON strings are matched unescaped).
    pub(crate) fn redact_value(&self, v: serde_json::Value) -> serde_json::Value {
        use serde_json::Value;
        match v {
            Value::String(s) => Value::String(self.redact(s)),
            Value::Array(a) => Value::Array(a.into_iter().map(|v| self.redact_value(v)).collect()),
            Value::Object(o) => Value::Object(
                o.into_iter()
                    .map(|(k, v)| (self.redact(k), self.redact_value(v)))
                    .collect(),
            ),
            other => other,
        }
    }

    /// The page state the views of this tab read: with handles in place of the secrets typed in
    /// this session.
    pub(crate) fn capture(&self) -> Rc<pageon_agent::Capture> {
        let c = self.doc.capture();
        let secrets = self.session.secrets();
        if secrets.is_empty() {
            return c;
        }
        let mut kept = self.masked.borrow_mut();
        if let Some(m) = &*kept
            && Rc::ptr_eq(&m.from, &c)
            && m.secrets == secrets.len()
        {
            return m.capture.clone();
        }
        let capture = Rc::new(crate::capture::without(&c, &secrets));
        *kept = Some(Masked {
            from: c,
            secrets: secrets.len(),
            capture: capture.clone(),
        });
        capture
    }

    /// Replaces every secret value typed in this session by its handle, and the value of
    /// every credential URL parameter (`?token=…`) by `[redacted]`.
    pub(crate) fn redact(&self, mut s: String) -> String {
        for (value, handle) in self.session.secrets().iter() {
            crate::secrets::hide(&mut s, value, handle);
        }
        for t in &self.challenge_tokens {
            if s.contains(t.as_str()) {
                s = s.replace(t.as_str(), "[challenge token]");
            }
        }
        match pageon_env::redact_params(&s) {
            std::borrow::Cow::Borrowed(_) => s,
            std::borrow::Cow::Owned(r) => r,
        }
    }

    /// The console messages the main document logged since the tab last reported (at most
    /// 200, each cut at 500 characters).
    fn collect_console(&mut self, out: &mut Outcome) {
        let Ok(live) = self.live(0) else { return };
        let id = Rc::as_ptr(&live.engine) as usize;
        let seen = if self.console_seen.0 == id {
            self.console_seen.1
        } else {
            // A new engine (another document): only what it logged since this action began
            // is new, which a fresh count cannot tell; report what it holds.
            0
        };
        let (lines, total) = live.engine.borrow().console_since(seen);
        self.console_seen = (id, total);
        let skip = lines.len().saturating_sub(200);
        out.console = lines
            .into_iter()
            .skip(skip)
            .map(|(level, text)| (level, cut_chars(&self.redact(text), 500)))
            .collect();
    }

    /// Gives every started engine of the tab the session clipboard.
    fn push_clipboard(&self) {
        let clip = self.session.clipboard();
        for frame in 0..self.frames_meta().len() {
            if let Some(live) = self.live_if_started(frame) {
                live.engine.borrow_mut().set_clipboard(clip.clone());
            }
        }
    }

    /// Takes what the action put on the clipboard: kept for the session (never a secret's
    /// value) and reported, cut.
    fn pull_clipboard(&self, out: &mut Outcome) {
        let mut changed = None;
        let mut kept = false;
        for frame in 0..self.frames_meta().len() {
            if let Some(live) = self.live_if_started(frame) {
                let mut engine = live.engine.borrow_mut();
                kept |= engine.clipboard_kept();
                if let Some(c) = engine.take_clipboard() {
                    changed = Some(c);
                }
            }
        }
        if kept {
            out.notes.push(CLIPBOARD_KEPT.into());
        }
        let Some(clip) = changed else { return };
        let secret = clip.as_ref().is_some_and(|c| {
            self.session.secrets().iter().any(|(v, _)| {
                !v.is_empty()
                    && (c.text.contains(v.as_str())
                        || c.html.as_deref().is_some_and(|h| h.contains(v.as_str())))
            })
        });
        if secret {
            return;
        }
        if let Some(c) = &clip {
            out.copied = Some(c.text.chars().take(2000).collect());
        }
        self.session.set_clipboard(clip);
    }

    fn redact_outcome(&self, o: &mut Outcome) {
        o.target = o.target.take().map(|t| self.redact(t));
        for d in &mut o.dialogs {
            d.message = self.redact(std::mem::take(&mut d.message));
            d.answer = d.answer.take().map(|a| self.redact(a));
        }
        for e in &mut o.errors {
            e.message = self.redact(std::mem::take(&mut e.message));
            e.source = self.redact(std::mem::take(&mut e.source));
        }
        for r in &mut o.requests {
            r.url = self.redact(std::mem::take(&mut r.url));
            r.final_url = r.final_url.take().map(|u| self.redact(u));
        }
        o.navigated = o.navigated.take().map(|u| self.redact(u));
        o.tool_result = o.tool_result.take().map(|r| self.redact(r));
        o.copied = o.copied.take().map(|c| self.redact(c));
        o.briefly = o.briefly.drain(..).map(|t| self.redact(t)).collect();
        o.popups = o.popups.drain(..).map(|u| self.redact(u)).collect();
        if let Some(t) = &mut o.opened {
            t.url = self.redact(std::mem::take(&mut t.url));
        }
        o.action = self.redact(std::mem::take(&mut o.action));
        for d in &mut o.downloads {
            d.url = self.redact(std::mem::take(&mut d.url));
        }
        for f in &mut o.frames {
            f.from = self.redact(std::mem::take(&mut f.from));
            f.to = self.redact(std::mem::take(&mut f.to));
        }
        for f in &mut o.invalid {
            f.message = self.redact(std::mem::take(&mut f.message));
            f.name = self.redact(std::mem::take(&mut f.name));
        }
    }

    /// The init scripts every later document of this tab runs before its own (protocol
    /// clients' `addScriptToEvaluateOnNewDocument` / `addPreloadScript`).
    pub(crate) fn init_scripts_mut(&mut self) -> &mut Vec<crate::load::InitScript> {
        &mut self.options.init_scripts
    }

    /// The client's functions on the global of every later document.
    pub(crate) fn bindings_mut(&mut self) -> &mut Vec<String> {
        &mut self.options.bindings
    }

    /// Whether later documents load without their content security policies.
    pub(crate) fn set_bypass_csp(&mut self, on: bool) {
        self.options.bypass_csp = on;
    }

    /// The page as it is now (every view: `ax`, `markdown`, `boxes`, …).
    pub fn document(&self) -> &Document {
        &self.doc
    }

    /// The current URL.
    pub fn url(&self) -> &str {
        &self.doc.final_url
    }

    /// The document's title (`<title>` text, whitespace collapsed), with secrets redacted.
    pub fn title(&self) -> String {
        let dom = &self.doc.dom;
        let title = dom
            .traverse(dom.root())
            .find_map(|e| match e {
                pageon_dom::Edge::Enter(n) if dom.get(n).is_some_and(|x| x.is_html("title")) => {
                    Some(n)
                }
                _ => None,
            })
            .map(|t| {
                let mut s = String::new();
                for c in dom.children(t) {
                    if let Some(pageon_dom::NodeData::Text(x)) = dom.get(c).map(|n| &n.data) {
                        s.push_str(x);
                    }
                }
                s.split_whitespace().collect::<Vec<_>>().join(" ")
            })
            .unwrap_or_default();
        self.redact(title)
    }

    /// The history of this tab, and the index of the current entry.
    pub fn history(&self) -> (Vec<String>, usize) {
        let steps = self.steps.borrow();
        let urls = steps.all.iter();
        let urls = urls.map(|s| self.redact(s.root.place.url.clone()));
        (urls.collect(), steps.index)
    }

    /// Every download so far.
    pub fn downloads(&self) -> &[Download] {
        &self.downloads
    }

    /// What opening the tab did (dialogs, popups, errors and requests while loading).
    pub fn opened(&self) -> &Outcome {
        &self.opened
    }

    /// Change the budget and mode while preserving ref identity and retirement.
    pub fn set_view(&mut self, budget: Budget, mode: Mode) {
        self.episode.set_budget(budget);
        self.episode.set_mode(mode);
    }

    /// How much observations show from now on (refs stay; a change sends a complete view).
    pub fn set_detail(&mut self, detail: pageon_agent::Detail) {
        self.episode.set_detail(detail);
    }

    /// The observation budget from now on (refs stay; a change sends a complete view).
    pub fn set_budget(&mut self, budget: Budget) {
        self.episode.set_budget(budget);
    }

    /// Performs an action: it settles, follows the navigation it started, and reports what
    /// happened, or why it could not be done.
    pub fn act(&mut self, action: Action) -> Result<Outcome, ActionError> {
        let window = self.options.settle_ms;
        self.act_within(action, window)
    }

    /// [`act`](Self::act), settling within `window_ms` of virtual time instead of the load
    /// options' window (protocol input: a keystroke is not an agent's step).
    pub(crate) fn act_within(
        &mut self,
        action: Action,
        window_ms: u64,
    ) -> Result<Outcome, ActionError> {
        let saved = self.options.settle_ms;
        self.options.settle_ms = window_ms;
        let r = self.act_inner(action, false);
        self.options.settle_ms = saved;
        r
    }

    /// Acts for a person (takeover input): the page gets the same trusted input, but it is not
    /// the agent's step. Nothing is recorded as a step, the next observation reports no outcome
    /// for it, and its requests carry no keystrokes as their cause.
    pub fn act_as_person(&mut self, action: Action) -> Result<Outcome, ActionError> {
        self.act_inner(action, true)
    }

    /// The frames in capture order (0: the main document; frames that failed to load too).
    pub(crate) fn frames_meta(&self) -> Vec<FrameMeta> {
        let mut out = vec![FrameMeta {
            parent: None,
            url: self.doc.final_url.clone(),
            name: String::new(),
            owner: None,
            loaded: true,
            shows: ((0, None), 0),
        }];
        let mut docs: Vec<Option<&Document>> = vec![Some(&self.doc)];
        let mut i = 0;
        while i < docs.len() {
            if let Some(d) = docs[i] {
                for fr in d.frames() {
                    let name = d
                        .dom
                        .get(fr.owner)
                        .and_then(|n| n.attr("name"))
                        .unwrap_or_default();
                    out.push(FrameMeta {
                        parent: Some(i),
                        url: fr.url().to_string(),
                        name: name.to_string(),
                        owner: Some(fr.owner),
                        loaded: fr.document().is_some(),
                        shows: match fr.context {
                            Some(window) => ((window, None), fr.load),
                            None => ((d.context, Some(fr.owner)), fr.load),
                        },
                    });
                    docs.push(fr.document());
                }
            }
            i += 1;
        }
        out
    }

    /// The frame (capture order) whose document has context `context` in the page's tree.
    pub(crate) fn frame_of_context(&self, context: u32) -> Option<usize> {
        (0..self.frames_meta().len())
            .find(|&i| self.frame_document(i).is_some_and(|d| d.context == context))
    }

    /// The document of frame `frame`.
    pub(crate) fn frame_document(&self, frame: usize) -> Option<&Document> {
        frame_path(&self.doc, frame).and_then(|p| doc_ref(&self.doc, &p))
    }

    /// The origin of frame `frame`'s content in top-level viewport coordinates.
    pub(crate) fn frame_offset(&self, frame: usize) -> (f64, f64) {
        let metas = self.frames_meta();
        let (mut x, mut y) = (0.0, 0.0);
        let mut cur = frame;
        while let Some(m) = metas.get(cur)
            && let (Some(parent), Some(owner)) = (m.parent, m.owner)
        {
            if let Some(d) = self.frame_document(parent) {
                let (ox, oy) = content_origin(d, owner);
                x += ox;
                y += oy;
            }
            cur = parent;
        }
        (x, y)
    }

    /// Where frame `frame`'s viewport coordinates are in the top-level document (what paint
    /// works in): [`frame_offset`](Self::frame_offset) plus the top-level scroll.
    pub(crate) fn frame_document_offset(&self, frame: usize) -> (f64, f64) {
        let (x, y) = self.frame_offset(frame);
        let (sx, sy) = self.doc.js.scroll.viewport;
        (x + sx, y + sy)
    }

    /// The frame whose focused element took focus last (0 when none holds it).
    fn focused_frame(&self) -> usize {
        (0..self.frames_meta().len())
            .filter_map(|i| {
                let live = self.frame_document(i)?.live.as_ref()?;
                let seq = live.engine.borrow().focus_seq(live.realm);
                (seq > 0).then_some((seq, i))
            })
            .max()
            .map_or(0, |(_, i)| i)
    }

    /// The frame that had the focus last, and the element that has it there.
    fn focus(&self) -> (usize, Option<pageon_dom::NodeId>) {
        let frame = self.focused_frame();
        let live = self.frame_document(frame).and_then(|d| d.live.as_ref());
        (frame, live.and_then(|l| l.engine.borrow().focused(l.realm)))
    }

    /// What is selected in the frame that had the focus last; in a field or an editor also
    /// where the caret is.
    fn selection(&self) -> Option<crate::capture::Selection> {
        use crate::capture::Selection;
        let live = self.frame_document(self.focused_frame())?.live.as_ref()?;
        let editable = live.engine.borrow_mut().focused_editable(live.realm);
        let dom = live.dom.borrow();
        if editable {
            return Selection::or_caret(&dom);
        }
        let (start, end) = dom.range(dom.selection()?.0)?;
        (start != end).then_some(Selection::Between(start, end))
    }

    /// The live state of frame `frame`, if its engine runs.
    pub(crate) fn live_if_started(&self, frame: usize) -> Option<Rc<LiveDoc>> {
        self.frame_document(frame)?.live.clone()
    }

    /// The page's running engines (one per origin).
    fn engines(&self) -> Vec<Rc<std::cell::RefCell<pageon_js::Engine>>> {
        let mut out: Vec<_> = self
            .doc
            .page
            .as_ref()
            .map(|p| p.engines.borrow().values().cloned().collect())
            .unwrap_or_default();
        if let Some(l) = &self.doc.live
            && !out.iter().any(|e| Rc::ptr_eq(e, &l.engine))
        {
            out.push(l.engine.clone());
        }
        out
    }

    /// The live state of frame `frame` (its engine started if needed).
    pub(crate) fn live_in(&mut self, frame: usize) -> Result<Rc<LiveDoc>, ActionError> {
        self.live(frame)
    }

    /// Runs `f` on frame `frame`'s engine (started if needed), then runs what is due now
    /// (microtasks, requests, timers due at this instant) and follows any navigation, as an
    /// action does but without letting time pass (a script call takes no virtual time; for
    /// protocol clients running page script).
    pub(crate) fn script_in<T>(
        &mut self,
        frame: usize,
        label: &str,
        f: impl FnOnce(&mut pageon_js::Engine, usize) -> T,
    ) -> Result<(T, Outcome), ActionError> {
        let net = self.session.net().clone();
        {
            let mut n = net.borrow_mut();
            n.allow_private = self.options.allow_private_network;
            n.loopback.clone_from(&self.options.loopback);
            n.robots = self.options.robots;
            n.prefer_markdown = self.options.prefer_markdown;
            n.take_log();
        }
        let mut out = Outcome {
            action: label.to_string(),
            ..Outcome::default()
        };
        let live = self.live(frame)?;
        let errors = self.frame_errors(frame);
        let value = {
            let mut engine = live.engine.borrow_mut();
            pageon_js::within(self.session.env(), || f(&mut engine, live.realm))
        };
        let result = self.after_within(frame, &live, errors, &mut out, 0.0);
        self.take_requests(&mut out);
        self.redact_outcome(&mut out);
        self.session.seen(self.doc.loaded_at.max(self.now()));
        result.map(|()| (value, out))
    }

    /// Sends frame `frame` to an address, as the document around it does with `src` (for
    /// protocol clients).
    pub(crate) fn goto_in(&mut self, frame: usize, url: String) -> Result<Outcome, ActionError> {
        let metas = self.frames_meta();
        let m = metas
            .get(frame)
            .ok_or(ActionError::UnknownRef(format!("F{frame}")))?;
        let around = m.parent.and_then(|p| self.frame_document(p));
        let client = around.and_then(|d| d.client.clone());
        let (to, None) = m.shows.0 else {
            return Err(ActionError::Unsupported(
                "a frame that could not load".into(),
            ));
        };
        let page = self.doc.page.clone();
        let (Some(client), Some(page)) = (client, page) else {
            return Err(ActionError::Unsupported("frames without scripts".into()));
        };
        let request = NavRequest {
            activated: true,
            ..NavRequest::get(url, false)
        };
        self.script_in(0, "navigate frame", move |_, _| {
            let mut tree = page.frames.borrow_mut();
            tree.going.push(pageon_js::frames::Going {
                to,
                client,
                request,
            });
            tree.wants = true;
        })
        .map(|((), out)| out)
    }

    fn now(&self) -> u64 {
        self.doc
            .live
            .as_ref()
            .map_or(0, |l| l.engine.borrow().now_ms())
    }

    /// What is at a viewport point, as the agent knows it: the line of the element with a ref
    /// that contains what is painted there (`button e12 "Pay now"`), marked when it lies in a
    /// frame of another origin; else the element's tag.
    pub(crate) fn describe_at(&mut self, x: f64, y: f64) -> String {
        let (frame, hit, ..) = self.hit(x, y);
        let Some(node) = hit else {
            return format!("nothing at {x},{y}");
        };
        let capture = self.capture();
        let elements = self.episode.elements(&capture);
        let owned: Vec<(usize, NodeId, String)> = elements
            .into_iter()
            .filter_map(|e| self.doc.node_for(&e.target).map(|(f, n)| (f, n, e.line)))
            .collect();
        let third = if frame != 0 && self.frame_origin(frame) != self.frame_origin(0) {
            format!(" · third-party frame {}", self.frame_origin(frame))
        } else {
            String::new()
        };
        let Some(doc) = self.frame_document(frame) else {
            return format!("an element at {x},{y}{third}");
        };
        let dom = &doc.dom;
        let mut cur = Some(node);
        while let Some(n) = cur {
            if let Some((_, _, line)) = owned.iter().find(|(f, m, _)| *f == frame && *m == n) {
                return self.redact(format!("{}{third}", line.trim()));
            }
            cur = dom.parent(n);
        }
        let tag = dom
            .get(node)
            .and_then(|n| n.local_name().map(str::to_string))
            .unwrap_or_else(|| "node".into());
        format!("<{tag}> without a ref{third}")
    }

    /// The origin of frame `frame`'s document (`https://shop.test`), `null` if unknown.
    fn frame_origin(&mut self, frame: usize) -> String {
        frame_path(&self.doc, frame)
            .and_then(|p| doc_at(&mut self.doc, &p).map(|d| crate::frames::origin_of(&d.final_url)))
            .unwrap_or_else(|| "null".into())
    }

    /// Page errors so far in the engine of frame `frame` (shared by its origin's documents).
    fn frame_errors(&mut self, frame: usize) -> usize {
        self.live_if_started(frame)
            .map_or(0, |l| l.engine.borrow().errors().len())
    }

    /// The live document of frame `frame`, starting its engine if it has none yet.
    fn live(&mut self, frame: usize) -> Result<Rc<LiveDoc>, ActionError> {
        let path = frame_path(&self.doc, frame).ok_or_else(|| {
            ActionError::Unsupported("acting in a frame that did not load".into())
        })?;
        let options = self.options.clone();
        let env = self.session.env();
        let net = self.session.net().clone();
        let page = self.doc.page.clone();
        let doc = doc_at(&mut self.doc, &path).ok_or_else(|| {
            ActionError::Unsupported("acting in a frame that did not load".into())
        })?;
        if let Some(l) = &doc.live {
            return Ok(l.clone());
        }
        let live = crate::scripts::start_live(doc, env, &net, options, page.as_deref())
            .map_err(|e| ActionError::Navigation(e.into()))?;
        let live = Rc::new(live);
        doc.live = Some(live.clone());
        Ok(live)
    }
}
