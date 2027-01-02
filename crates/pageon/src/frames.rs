//! Frames: `<iframe>` documents loaded with their page (`src` through the same `Env`, `srcdoc`
//! inline), breadth-first, within depth and count limits. A frame that cannot be loaded is kept
//! as failed, with the reason, never silently dropped.

use std::cell::RefCell;
use std::rc::Rc;

use pageon_dom::{Edge, NodeId};
use pageon_env::Env;
use pageon_net::{Client, Dest, FetchRequest, Net};
use url::Url;

use crate::steps::{Enter, Steps};
use crate::{Document, LoadOptions};

/// A page's frames: the tree its engines share (who embeds whom, origins, mailbox) and its
/// engines by origin, so documents of one origin become realms of one engine.
#[derive(Default)]
pub(crate) struct Page {
    pub(crate) frames: Rc<RefCell<pageon_js::frames::Frames>>,
    pub(crate) engines: RefCell<std::collections::BTreeMap<String, Rc<RefCell<pageon_js::Engine>>>>,
    /// Files at the addresses of frames, until the tab takes them.
    pub(crate) downloads: RefCell<Vec<crate::Download>>,
    /// How many more there were than are kept.
    pub(crate) downloads_more: std::cell::Cell<usize>,
    /// The history of the tab, which the page's frames move in.
    pub(crate) steps: Rc<RefCell<Steps>>,
    /// The step whose document the tab has to load.
    pub(crate) leaves_for: std::cell::Cell<Option<usize>>,
    /// Addresses that changed without a load, until the tab tells of them.
    pub(crate) changes: RefCell<Vec<crate::moves::Changed>>,
    /// What frames showed that load another entry of theirs, by the way to them.
    pub(crate) came_from: RefCell<std::collections::BTreeMap<Vec<u32>, Rc<pageon_js::Place>>>,
    /// How many frame documents were loaded so far.
    loads: std::cell::Cell<u32>,
}

impl std::fmt::Debug for Page {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Page")
            .field("frames", &self.frames.borrow().entries.len())
            .finish_non_exhaustive()
    }
}

/// Rounds of message delivery between tabs after one action.
pub(crate) const MAX_PUMP: usize = 16;
/// Turns the engines of a page take before their clocks no longer wait for messages.
const MAX_TURNS: usize = 1024;
/// How often an engine whose time is over gets more to answer a message.
const MAX_MORE: usize = 16;

/// Until when each engine settles, by its number, on its own clock.
pub(crate) type Ends = std::collections::BTreeMap<u64, f64>;

impl Page {
    /// A page whose top-level document is being loaded.
    pub(crate) fn new(place: Option<&pageon_js::windows::Place>, steps: Option<&Steps>) -> Self {
        let frames = pageon_js::frames::Frames::new("null");
        {
            let mut f = frames.borrow_mut();
            f.windows = place.map(|p| (p.windows.clone(), p.id));
            f.wants = true;
        }
        Self {
            frames,
            engines: RefCell::default(),
            downloads: RefCell::default(),
            downloads_more: std::cell::Cell::default(),
            steps: Rc::new(RefCell::new(steps.cloned().unwrap_or_default())),
            leaves_for: std::cell::Cell::default(),
            changes: RefCell::default(),
            came_from: RefCell::default(),
            loads: std::cell::Cell::default(),
        }
    }

    /// The engine of an origin, if one runs in the page.
    pub(crate) fn engine(&self, origin: &str) -> Option<Rc<RefCell<pageon_js::Engine>>> {
        self.engines.borrow().get(origin).cloned()
    }

    /// Keeps the compiled scripts of the page for the next one of its site.
    pub(crate) fn keep_code(&self, cache: &mut pageon_net::code::CodeCache) {
        for e in self.engines.borrow().values() {
            if let Ok(mut e) = e.try_borrow_mut() {
                e.keep_code(cache);
            }
        }
    }

    /// Settles `engines`, each until its end in `ends` (`window` ms from now for one without),
    /// and those that get messages from them. A clock stands still while a message or a frame is
    /// on its way. Whether a frame has to load first.
    pub(crate) fn settle(
        &self,
        env: &dyn Env,
        ends: &mut Ends,
        window: f64,
        engines: Vec<Rc<RefCell<pageon_js::Engine>>>,
    ) -> bool {
        self.hold(true);
        self.turns(env, ends, window, engines);
        self.hold(false);
        self.frames.borrow().wants
    }

    /// Settles `engine` for `window` ms; its clock heeds the requests of the others.
    fn run_one(&self, engine: &Rc<RefCell<pageon_js::Engine>>, env: &dyn Env, window: f64) {
        let others = (self.all().iter())
            .filter(|e| !Rc::ptr_eq(e, engine))
            .flat_map(|e| e.borrow().tickets())
            .collect();
        self.frames.borrow_mut().others = others;
        engine.borrow_mut().settle(window, env);
    }

    /// The page's engines.
    pub(crate) fn all(&self) -> Vec<Rc<RefCell<pageon_js::Engine>>> {
        self.engines.borrow().values().cloned().collect()
    }

    /// Whether event loops return for frames to load and messages to pass on.
    pub(crate) fn hold(&self, on: bool) {
        self.frames.borrow_mut().pauses = on;
    }

    /// Gives every engine at least `window` ms from now: frames came in, and the documents
    /// go on with them.
    fn more(&self, ends: &mut Ends, window: f64) {
        for e in self.all() {
            let e = e.borrow();
            let end = ends.entry(e.id()).or_insert(0.0);
            *end = end.max(e.now() + window);
        }
    }

    fn turns(
        &self,
        env: &dyn Env,
        ends: &mut Ends,
        window: f64,
        mut left: Vec<Rc<RefCell<pageon_js::Engine>>>,
    ) {
        let mut more = MAX_MORE;
        for _ in 0..MAX_TURNS {
            {
                let mut f = self.frames.borrow_mut();
                if f.pauses && f.wants {
                    return;
                }
                f.drop_undeliverable();
            }
            // Messages are taken in the order they were sent, before answers.
            let all = self.all();
            let mail = all
                .iter()
                .filter_map(|e| Some((e.borrow().first_mail()?, e)));
            let mail = mail.min_by_key(|(first, _)| *first).map(|(_, e)| e);
            if let Some(engine) = mail.or_else(|| all.iter().find(|e| e.borrow().has_answers())) {
                let (id, now) = {
                    let e = engine.borrow();
                    (e.id(), e.now())
                };
                let end = ends.entry(id).or_insert(now + window);
                // What it does about them takes time too, when its own is over.
                if *end <= now && more > 0 {
                    more -= 1;
                    *end = now + window;
                }
                self.run_one(engine, env, 0.0);
                // A wait for the network is not time the page had.
                *end += engine.borrow().now() - now;
                if !left.iter().any(|l| Rc::ptr_eq(l, engine)) {
                    left.push(engine.clone());
                }
                continue;
            }
            // The last to come first: a page waits for its frames more than they for it.
            let Some(engine) = left.last().cloned() else {
                return;
            };
            if !self.until(&engine, env, ends, window) {
                left.retain(|l| !Rc::ptr_eq(l, &engine));
            }
        }
        // They talk without end: the clocks no longer wait for it.
        self.hold(false);
        for engine in &left {
            self.until(engine, env, ends, window);
        }
    }

    /// Settles one engine until its end. Whether it stopped before that.
    fn until(
        &self,
        engine: &Rc<RefCell<pageon_js::Engine>>,
        env: &dyn Env,
        ends: &mut Ends,
        window: f64,
    ) -> bool {
        let (id, now) = {
            let e = engine.borrow();
            (e.id(), e.now())
        };
        let end = *ends.entry(id).or_insert(now + window);
        self.run_one(engine, env, (end - now).max(0.0));
        engine.borrow().held()
    }

    /// Settles every engine for `window` ms while another tab is used: frames the page wants
    /// load when its own tab goes on.
    pub(crate) fn look(&self, env: &dyn Env, window: f64) {
        self.turns(env, &mut Ends::new(), window, self.all());
    }

    /// The documents in the window `context` and in the frames below it: the window of each,
    /// the number of its engine and its realm there.
    fn below(&self, context: u32) -> Vec<(u32, u64, Option<usize>)> {
        let f = self.frames.borrow();
        (0..f.entries.len())
            .filter_map(|i| u32::try_from(i).ok())
            .filter(|&c| c == context || f.inside(c, context))
            .map(|c| (c, f.entries[c as usize].engine, f.entries[c as usize].realm))
            .collect()
    }

    fn engine_of(&self, number: u64) -> Option<Rc<RefCell<pageon_js::Engine>>> {
        let engines = self.engines.borrow();
        engines
            .values()
            .find(|e| e.borrow().id() == number)
            .cloned()
    }

    /// Runs `f` on each document in the window `context` and in the frames below it.
    fn each(&self, context: u32, mut f: impl FnMut(&mut pageon_js::Engine, usize)) {
        for (_, engine, realm) in self.below(context) {
            if let (Some(e), Some(realm)) = (self.engine_of(engine), realm)
                && let Ok(mut e) = e.try_borrow_mut()
            {
                f(&mut e, realm);
            }
        }
    }

    /// Tells the documents that the tab goes elsewhere. Whether one asks to stay.
    pub(crate) fn asks_to_stay(&self, env: &dyn Env) -> bool {
        let mut asks = false;
        self.each(0, |e, realm| asks |= e.asks_to_stay(realm, env));
        asks
    }

    /// Tells the documents in the window `context` that they are left.
    pub(crate) fn is_left(&self, context: u32, env: &dyn Env) {
        self.each(context, |e, realm| e.is_left(realm, env));
    }

    /// The tab stays with the page after all.
    pub(crate) fn stays(&self) {
        self.each(0, pageon_js::Engine::stays);
    }

    /// Ends the documents in the window `context` and in the frames below it.
    fn leave(&self, context: u32, env: &dyn Env) {
        self.is_left(context, env);
        for (c, engine, realm) in self.below(context) {
            let runs = self.engine_of(engine);
            if let (Some(e), Some(realm)) = (runs, realm) {
                e.borrow_mut().end_document(realm, env);
            }
            let mut f = self.frames.borrow_mut();
            f.leave(c);
            let e = &mut f.entries[c as usize];
            if c == context {
                e.before = realm.map(|r| (engine, r));
            } else {
                e.parent = None;
                e.owner = None;
                e.name.clear();
            }
        }
    }

    /// Ends the frames whose `<iframe>` is no longer in its document.
    fn prune(&self, doc: &mut Document, env: &dyn Env) {
        // The scripts take the `<iframe>` from the entry when it leaves the document
        // (`pageon_js::frames::removing`), also if it is back by now.
        let gone: Vec<u32> = {
            let tree = self.frames.borrow();
            let out = |c: u32| {
                tree.entries
                    .get(c as usize)
                    .is_some_and(|e| e.owner.is_none())
            };
            let shown = doc.frames.iter();
            let shown =
                shown.filter(|f| f.context.is_some_and(out) || !doc.dom.is_connected(f.owner));
            let mut gone: Vec<u32> = shown.filter_map(|f| f.context).collect();
            let made = (0..).zip(&tree.entries);
            let made = made.filter(|(_, e)| e.parent == Some(doc.context) && e.owner.is_none());
            gone.extend(made.map(|(c, _)| c));
            gone.sort_unstable();
            gone.dedup();
            gone
        };
        let dom = &doc.dom;
        doc.frames.retain(|f| match &f.context {
            Some(c) => !gone.contains(c),
            None => dom.is_connected(f.owner),
        });
        for context in gone {
            self.each(context, |e, realm| e.refuse_history(realm, None));
            self.leave(context, env);
            if let Some(e) = self.frames.borrow_mut().entries.get_mut(context as usize) {
                self.steps.borrow_mut().remove(&e.way);
                e.parent = None;
                e.owner = None;
                e.name.clear();
            }
        }
        for f in &mut doc.frames {
            if let Some(d) = f.document.as_deref_mut() {
                self.prune(d, env);
            }
        }
    }

    /// Shows the empty frames that scripts have put something into, as text editors and
    /// advertisements do: their documents run in the engine of the document around them.
    fn show_made(&self, doc: &mut Document) {
        if let Some(live) = doc.live.clone() {
            let number = live.engine.borrow().id();
            let made: Vec<(u32, NodeId, usize)> = {
                let tree = self.frames.borrow();
                (0..)
                    .zip(&tree.entries)
                    .filter(|(c, e)| {
                        e.parent == Some(doc.context)
                            && e.engine == number
                            && doc.frames.iter().all(|f| f.context != Some(*c))
                    })
                    .filter_map(|(c, e)| Some((c, e.owner?, e.realm?)))
                    .collect()
            };
            for (context, owner, realm) in made {
                doc.frames
                    .extend(made_frame(doc, &live, context, owner, realm));
            }
        }
        for f in &mut doc.frames {
            if let Some(d) = f.document.as_deref_mut() {
                self.show_made(d);
            }
        }
    }

    /// The window of the frame that `owner`, an `<iframe>` of the document `parent`, holds.
    fn context_of(&self, parent: u32, owner: NodeId) -> Option<u32> {
        let f = self.frames.borrow();
        let i = f
            .entries
            .iter()
            .position(|e| e.owner == Some(owner) && e.parent == Some(parent))?;
        u32::try_from(i).ok()
    }

    /// The window of the frame of an `<iframe>`, made if there is none. One that fails to load
    /// keeps it, as browsers show an error page there.
    fn window_for(
        &self,
        doc: &Document,
        owner: NodeId,
        parent: u32,
        origin: String,
        window: pageon_layout::Viewport,
    ) -> u32 {
        if let Some(c) = self.context_of(parent, owner) {
            self.frames.borrow_mut().entries[c as usize].window = Some(window);
            return c;
        }
        let name = doc.dom().get(owner).and_then(|n| n.attr("name"));
        self.frames.borrow_mut().add(pageon_js::frames::FrameEntry {
            parent: Some(parent),
            owner: Some(owner),
            shadow: doc.dom().tree_scope(owner).is_some(),
            name: name.unwrap_or_default().to_string(),
            origin,
            engine: 0,
            realm: None,
            before: None,
            window: Some(window),
            outside: None,
            way: Vec::new(),
            made: 0,
        })
    }

    /// The way to the window `context` from the tab's document.
    pub(crate) fn way(&self, context: u32) -> Vec<u32> {
        let f = self.frames.borrow();
        let e = f.entries.get(context as usize);
        e.map(|e| e.way.clone()).unwrap_or_default()
    }

    /// The ways to all frames that are there.
    pub(crate) fn ways(&self) -> Vec<Vec<u32>> {
        let f = self.frames.borrow();
        let there = f.entries.iter().filter(|e| e.parent.is_some());
        there.map(|e| e.way.clone()).collect()
    }

    /// The way to the frame of an `<iframe>`, also before it has a window.
    fn way_to(&self, owner: NodeId, parent: u32) -> Vec<u32> {
        let c = self.context_of(parent, owner);
        let f = self.frames.borrow();
        c.map_or_else(|| f.next_way(parent), |c| f.entries[c as usize].way.clone())
    }

    /// The number of the next document that loads in a frame, among all of the tab.
    fn next_doc(&self) -> u64 {
        let top = self.steps.borrow().root().place.doc;
        1 << 47 | (top & 0x7f_ffff) << 24 | u64::from(self.loads.get() + 1)
    }

    /// Where a frame sends the tab, if one does.
    fn tab_goes(&self) -> Option<By> {
        let mut f = self.frames.borrow_mut();
        let i = f.going.iter().position(|g| g.to == 0)?;
        let g = f.going.remove(i);
        Some((g.client, g.request))
    }

    /// Which frames are asked to go somewhere: where each is in the document, and who asked.
    fn asks(&self, root: &mut Document) -> Vec<(Vec<usize>, Ask)> {
        fn walk(
            doc: &mut Document,
            path: &mut Vec<usize>,
            tree: &mut pageon_js::frames::Frames,
            out: &mut Vec<(Vec<usize>, Ask)>,
        ) {
            let context = doc.context;
            for (i, f) in doc.frames.iter_mut().enumerate() {
                path.push(i);
                let sent = tree.going.iter().position(|g| Some(g.to) == f.context);
                let sent = sent.map(|i| tree.going.remove(i));
                let source = (context, f.owner);
                let named = tree.sources.iter().position(|s| *s == source);
                let named = named.map(|i| tree.sources.remove(i)).is_some();
                let itself = f.document.as_deref_mut().and_then(|d| {
                    let live = d.live.as_ref();
                    let asked = live
                        .and_then(|l| l.engine.borrow_mut().take_navigation(l.realm))
                        .or(d.js.navigation.take())?;
                    Some((d.client.clone()?, asked))
                });
                let by = sent.map(|g| (g.client, g.request)).or(itself);
                if let Some(by) = by {
                    out.push((path.clone(), Some(by)));
                } else if named {
                    out.push((path.clone(), None));
                } else if let Some(d) = f.document.as_deref_mut() {
                    walk(d, path, tree, out);
                }
                path.pop();
            }
        }
        let mut out = Vec::new();
        let mut tree = self.frames.borrow_mut();
        walk(root, &mut Vec::new(), &mut tree, &mut out);
        // Sources of new frames, and requests for windows that are gone. One for a frame that
        // the document has and that is still to be loaded waits for it.
        tree.sources.clear();
        let waiting = |c: u32| (tree.entries.get(c as usize)).is_some_and(|e| e.owner.is_some());
        let kept: Vec<bool> = tree.going.iter().map(|g| waiting(g.to)).collect();
        let mut kept = kept.into_iter();
        tree.going.retain(|_| kept.next().unwrap_or(false));
        out
    }

    /// Takes the files that links with `download` save. What fails is told as a page error.
    fn save(&self, root: &Document, loading: Loading<'_>) {
        let (saves, more) = {
            let mut f = self.frames.borrow_mut();
            (
                std::mem::take(&mut f.saves),
                std::mem::take(&mut f.saves_more),
            )
        };
        self.downloads_more.set(self.downloads_more.get() + more);
        let Some(env) = loading.env else { return };
        for s in saves {
            if self.downloads.borrow().len() >= pageon_js::MAX_PER_ACTION {
                self.downloads_more.set(self.downloads_more.get() + 1);
                continue;
            }
            let held: usize = self.downloads.borrow().iter().map(|d| d.bytes.len()).sum();
            match crate::load::save(&s, env, loading.net, loading.options) {
                Ok(d) if held + d.bytes.len() > MAX_SAVED => {
                    let what = format!(
                        "a link's file was not saved: one action saves at most {} MiB",
                        MAX_SAVED >> 20
                    );
                    tell(root, what, d.url.chars().take(200).collect());
                }
                Ok(d) => self.downloads.borrow_mut().push(d),
                Err(e) => {
                    let url: String = s.url.as_str().chars().take(200).collect();
                    tell(root, format!("a link's file was not saved: {e}"), url);
                }
            }
        }
    }

    /// Tells the page that its frames are sent on too often.
    fn too_many(root: &Document) {
        let what = format!("a page loads at most {MAX_LOADS} addresses into its frames at a time");
        tell(root, what, root.final_url.clone());
    }

    /// Delivers the messages that wait between engines, and their answers; each engine that
    /// gets one settles within `window` ms.
    pub(crate) fn pump(&self, env: &dyn Env, window: f64) {
        self.turns(env, &mut Ends::new(), window, Vec::new());
    }
}

/// Tells the page that something did not load.
fn tell(root: &Document, what: String, url: String) {
    if let Some(live) = &root.live {
        let kind = pageon_js::PageErrorKind::Load;
        live.engine
            .borrow_mut()
            .report_in(live.realm, kind, what, url);
    }
}

/// Rounds of settling while a page's tools are not ready, at most (each runs one timer or more).
const MAX_TOOL_ROUNDS: usize = 10_000;

/// After a load or an action settled: keeps settling the engines whose documents say their
/// tools are not ready yet (WebMCP's `waitForToolsUntil`), timer by timer, until they are
/// ready or [`pageon_js::READY_TIMEOUT_MS`] of virtual time have passed in that engine, so an
/// observation lists tools a page registers after it loads. Messages between engines are
/// delivered after each round. Returns the virtual ms waited in the first engine (the action's
/// own); a page that never waits returns 0 at the first check.
pub(crate) fn settle_tools(
    engines: &[Rc<RefCell<pageon_js::Engine>>],
    page: Option<&Page>,
    env: &dyn Env,
) -> u64 {
    if !engines.iter().any(|e| e.borrow().tools_pending()) {
        return 0;
    }
    let starts: Vec<u64> = engines.iter().map(|e| e.borrow().now_ms()).collect();
    let mut done = vec![false; engines.len()];
    for _ in 0..MAX_TOOL_ROUNDS {
        let mut any = false;
        for (i, e) in engines.iter().enumerate() {
            let mut e = e.borrow_mut();
            if done[i] || !e.tools_pending() {
                continue;
            }
            let now = e.now_ms();
            let end = starts[i] + pageon_js::READY_TIMEOUT_MS;
            if now >= end {
                done[i] = true;
                continue;
            }
            // Up to the next timer (the call's own deadline is one), never past the bound.
            let step = e.next_due_ms().unwrap_or(end - now).min(end - now);
            let s = e.settle(step as f64, env);
            if s.tasks == 0 && e.now_ms() == now {
                done[i] = true;
                continue;
            }
            any = true;
        }
        if !any {
            break;
        }
        if let Some(page) = page {
            page.pump(env, 0.0);
        }
    }
    engines
        .first()
        .map_or(0, |e| e.borrow().now_ms().saturating_sub(starts[0]))
}

/// Deepest frame nesting loaded (the top-level document is depth 0).
pub const MAX_DEPTH: usize = 3;
/// Most frames loaded per top-level page.
pub const MAX_FRAMES: usize = 16;

/// Why a frame whose address is a download has no document.
const DOWNLOAD: &str = "a download";

/// Whether a frame's document is available.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameState {
    /// Loaded.
    Loaded,
    /// Not loaded, and why.
    Failed(String),
}

/// An `<iframe>` and its document.
#[derive(Debug, Clone)]
pub struct Frame {
    pub(crate) owner: NodeId,
    pub(crate) url: String,
    pub(crate) origin: String,
    pub(crate) state: FrameState,
    pub(crate) document: Option<Box<Document>>,
    /// Its window in the page's tree: none for one that was not loaded (past a limit) and on a
    /// page without scripts.
    pub(crate) context: Option<u32>,
    /// Which load of the page put the document there.
    pub(crate) load: u32,
    /// Its `<iframe>` got `load`.
    told: bool,
    /// Its document was looked at for a refresh.
    looked: bool,
}

impl Frame {
    fn failed(owner: NodeId, url: String, parent_origin: &str, why: &str) -> Self {
        Self {
            owner,
            origin: if url.starts_with("about:") {
                parent_origin.to_string()
            } else {
                origin_of(&url)
            },
            url,
            state: FrameState::Failed(why.to_string()),
            document: None,
            context: None,
            load: 0,
            told: false,
            looked: false,
        }
    }

    /// The `<iframe>` element in the parent document.
    pub fn owner(&self) -> NodeId {
        self.owner
    }

    /// The frame's URL (`about:srcdoc` for `srcdoc`, `about:blank` without a source).
    pub fn url(&self) -> &str {
        &self.url
    }

    /// The frame's origin (`scheme://host[:port]`); `srcdoc` and `about:blank` frames have
    /// their parent's origin.
    pub fn origin(&self) -> &str {
        &self.origin
    }

    /// Whether it loaded.
    pub fn state(&self) -> &FrameState {
        &self.state
    }

    /// Whether its `<iframe>` gets `load`: also when it failed (browsers show an error page
    /// then), not for a download.
    fn fires_load(&self) -> bool {
        !matches!(&self.state, FrameState::Failed(why) if why == DOWNLOAD)
    }

    /// The frame's document, if it loaded.
    pub fn document(&self) -> Option<&Document> {
        self.document.as_deref()
    }
}

/// The origin of a URL, as the views print it.
pub(crate) fn origin_of(url: &str) -> String {
    Url::parse(url)
        .map(|u| u.origin().ascii_serialization())
        .unwrap_or_else(|_| "null".into())
}

/// The `<iframe>` elements of a document in shadow-including tree order: those in open and
/// closed shadow trees load too, as in browsers (not inside `<template>`).
fn iframes(dom: &pageon_dom::Dom) -> Vec<NodeId> {
    fn walk(dom: &pageon_dom::Dom, from: NodeId, out: &mut Vec<NodeId>) {
        for e in dom.traverse(from) {
            if let Edge::Enter(id) = e {
                if dom.get(id).is_some_and(|n| n.is_html("iframe")) {
                    out.push(id);
                }
                if let Some(root) = dom.shadow_root(id) {
                    walk(dom, root, out);
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(dom, dom.root(), &mut out);
    out
}

/// What a document gives the frames in it.
#[derive(Clone)]
struct Around {
    /// Its origin and base address, which `srcdoc` and `about:blank` frames have too.
    origin: String,
    base: Option<Url>,
    /// Who asks for its frames.
    client: Option<Client>,
    /// Its address and those of the documents around it (to refuse a page inside itself).
    chain: Vec<String>,
    context: u32,
    /// How deep its frames are.
    depth: usize,
}

impl Around {
    fn top(root: &Document) -> Self {
        let base = Url::parse(root.final_url()).ok();
        Self {
            origin: origin_of(root.final_url()),
            client: root
                .client
                .clone()
                .or_else(|| base.as_ref().map(Client::top)),
            base,
            chain: vec![root.final_url().to_string()],
            context: root.context,
            depth: 1,
        }
    }

    /// The same for the document of `f`, a frame of `parent`.
    fn inside(&self, parent: &Document, f: &Frame, child: &Document) -> Self {
        let inherits = f.url.starts_with("about:");
        let base = if inherits {
            self.base.as_ref().map(|b| parent.dom().base_url(b))
        } else {
            Url::parse(&f.url).ok()
        };
        let client = child.client.clone().or_else(|| {
            let sandbox = parent.dom().get(f.owner).and_then(|n| n.attr("sandbox"));
            let own = self.client.as_ref()?;
            let c = if inherits {
                own.clone()
            } else {
                own.frame(base.as_ref()?)
            };
            Some(c.sandboxed(sandbox))
        });
        let mut chain = self.chain.clone();
        chain.push(child.final_url().to_string());
        Self {
            origin: f.origin.clone(),
            base,
            client,
            chain,
            context: child.context,
            depth: self.depth + 1,
        }
    }
}

/// What loading frames needs.
#[derive(Clone, Copy)]
struct Loading<'a> {
    env: Option<&'a dyn Env>,
    net: &'a Rc<RefCell<Net>>,
    options: &'a LoadOptions,
    page: Option<&'a Page>,
}

/// A document that sends a frame to another address, and where to.
type By = (Client, pageon_js::NavRequest);

/// Sends the requests for these `<iframe>`s' documents side by side, ahead of the loads that
/// take their answers one frame at a time: the frames of a document then cost the slowest
/// one's wait, not the sum. One frame gains nothing from going early.
fn send_ahead(doc: &Document, owners: &[NodeId], around: &Around, loading: Loading<'_>) {
    let (Some(env), Some(client)) = (loading.env, &around.client) else {
        return;
    };
    let base = around.base.as_ref().map(|b| doc.dom().base_url(b));
    let reqs: Vec<FetchRequest> = owners
        .iter()
        .filter_map(|&o| doc.dom().get(o))
        .filter(|n| n.attr("srcdoc").is_none())
        .filter_map(|n| {
            let u = base.as_ref()?.join(n.attr("src")?.trim()).ok()?;
            Some((u, pageon_js::policy::referrer_of(n)))
        })
        .filter(|(u, _)| matches!(u.scheme(), "http" | "https"))
        // A service worker may have an answer of its own.
        .filter(|(u, _)| crate::load::served_by(loading.net, &client.frame(u), u).is_none())
        .filter(|(u, _)| !around.chain.iter().any(|c| c == u.as_str()))
        .take(MAX_FRAMES)
        .map(|(u, referrer)| {
            let mut r = FetchRequest::subresource(u, Dest::Frame, client.clone());
            r.pass.referrer = referrer;
            r.max_redirects = loading.options.max_redirects;
            r
        })
        .collect();
    if reqs.len() < 2 {
        return;
    }
    if let Ok(now) = env.now_ms() {
        loading.net.borrow_mut().preload(env, reqs, now);
    }
}

/// Loads the frames of an HTML string: `srcdoc` ones; those with an address fail.
pub(crate) fn load_inline(root: &mut Document) {
    let (net, options) = (Rc::default(), LoadOptions::default());
    let loading = Loading {
        env: None,
        net: &net,
        options: &options,
        page: None,
    };
    let around = Around::top(root);
    load_new(root, &around, &mut 0, loading);
}

fn count(doc: &Document) -> usize {
    doc.frames
        .iter()
        .map(|f| 1 + f.document.as_deref().map_or(0, count))
        .sum()
}

/// Loads the frames of `doc` that are not loaded yet, then those in its frames. `all` counts
/// the frames of the page. Whether there were any.
fn load_new(doc: &mut Document, around: &Around, all: &mut usize, loading: Loading<'_>) -> bool {
    if around.depth > MAX_DEPTH + 1 {
        return false;
    }
    let owners: Vec<NodeId> = iframes(doc.dom())
        .into_iter()
        .filter(|&owner| {
            // An empty frame the engine made as a script asked is all there is to it, until
            // someone sends it to an address.
            let made = loading.page.is_some_and(|p| {
                let context = p.context_of(around.context, owner);
                let sent = |c| p.frames.borrow().going.iter().any(|g| g.to == c);
                context.is_some_and(|c| !sent(c))
            });
            !(made && pageon_js::frames::blank(doc.dom(), owner))
                && doc.frames.iter().all(|f| f.owner != owner)
        })
        .collect();
    send_ahead(doc, &owners, around, loading);
    let mut any = !owners.is_empty();
    for owner in owners {
        *all += 1;
        let frame = if *all > MAX_FRAMES {
            Some(Err("frame limit"))
        } else {
            load_one(doc, owner, around, None, true, loading).map(Ok)
        };
        let frame = frame.map(|f| {
            f.unwrap_or_else(|why| {
                Frame::failed(owner, address(doc, owner, around), &around.origin, why)
            })
        });
        doc.frames.extend(frame);
    }
    // Only now, so the frames of one document are asked for together.
    let inner: Vec<Option<Around>> = doc
        .frames
        .iter()
        .map(|f| Some(around.inside(doc, f, f.document()?)))
        .collect();
    for (f, inner) in doc.frames.iter_mut().zip(inner) {
        if let (Some(child), Some(inner)) = (f.document.as_deref_mut(), inner) {
            any |= load_new(child, &inner, all, loading);
        }
    }
    any
}

/// The address an `<iframe>` names, against the base address of its document.
fn address(doc: &Document, owner: NodeId, around: &Around) -> String {
    let n = doc.dom().get(owner);
    let attr = |k: &str| n.and_then(|n| n.attr(k)).map(str::trim);
    if attr("srcdoc").is_some() {
        return "about:srcdoc".into();
    }
    let Some(src) = attr("src").filter(|s| !s.is_empty()) else {
        return "about:blank".into();
    };
    let base = around.base.as_ref().map(|b| doc.dom().base_url(b));
    match base.and_then(|b| b.join(src).ok()) {
        // Its code is not run: such addresses are used to say "empty".
        Some(u) if u.scheme() == "javascript" => "about:blank".into(),
        Some(u) => u.to_string(),
        None => src.to_string(),
    }
}

/// The frame of an `<iframe>` whose empty document scripts have filled; `None` while there is
/// nothing in it.
fn made_frame(
    doc: &Document,
    around: &crate::LiveDoc,
    context: u32,
    owner: NodeId,
    realm: usize,
) -> Option<Frame> {
    let r = around.engine.borrow().realm(realm).cloned()?;
    let filled = {
        let dom = r.dom.borrow();
        let html = dom
            .children(dom.root())
            .find(|&c| dom.get(c).is_some_and(|n| n.is_html("html")));
        let body = html.and_then(|h| {
            dom.children(h)
                .find(|&c| dom.get(c).is_some_and(|n| n.is_html("body")))
        });
        body.is_some_and(|b| {
            dom.first_child(b).is_some()
                || dom
                    .get(b)
                    .is_some_and(|n| n.attr("contenteditable").is_some())
        })
    };
    if !filled || !pageon_js::frames::blank(doc.dom(), owner) {
        return None;
    }
    let url = "about:blank";
    let mut child = crate::parse_without_frames("", url);
    let (client, origin) = {
        let st = r.st.borrow();
        (st.client.clone(), st.origin.clone())
    };
    child.client = Some(client);
    child.context = context;
    child.loaded_at = doc.loaded_at;
    child.window.set(doc.layout().frame_window(owner));
    child.live = Some(Rc::new(crate::LiveDoc {
        engine: around.engine.clone(),
        realm,
        dom: r.dom.clone(),
        load_pending: std::cell::Cell::new(false),
    }));
    crate::tab::refresh(&mut child);
    Some(Frame {
        owner,
        url: url.into(),
        origin,
        state: FrameState::Loaded,
        document: Some(Box::new(child)),
        context: Some(context),
        load: 0,
        told: true,
        looked: true,
    })
}

/// Loads the document of one `<iframe>` of `doc`: where `by` sends it, or its `srcdoc` or
/// `src`. `None`: the address was a file, which the tab keeps; the frame stays as it is.
fn load_one(
    doc: &Document,
    owner: NodeId,
    around: &Around,
    by: Option<&By>,
    first: bool,
    loading: Loading<'_>,
) -> Option<Frame> {
    let Loading {
        env,
        net,
        options,
        page,
    } = loading;
    let mut url = by.map_or_else(|| address(doc, owner, around), |(_, r)| r.url.clone());
    let move_ = page.map(|p| Move::new(doc, owner, around, by, first, p, &mut url));
    if around.depth > MAX_DEPTH {
        let why = "frame nesting limit";
        return Some(Frame::failed(owner, url, &around.origin, why));
    }
    let attr = |k: &str| {
        doc.dom()
            .get(owner)
            .and_then(|n| n.attr(k))
            .map(str::to_string)
    };
    // `srcdoc` and `about:blank`: a document of who asked for it.
    let inherits = url.starts_with("about:");
    let asked = by.map(|(c, _)| c).or(around.client.as_ref());
    let asked = asked.filter(|_| inherits).map(|c| Client {
        made_at: match by {
            Some((c, _)) => Some(c.base().clone()),
            None => around.base.as_ref().map(|b| doc.dom().base_url(b)),
        },
        ..c.clone()
    });
    let sandbox = attr("sandbox");
    // A sandbox without `allow-same-origin` (its own or an ancestor's): opaque.
    let opaque = around
        .client
        .clone()
        .is_some_and(|c| c.sandboxed(sandbox.as_deref()).opaque());
    let origin = |url: &str| {
        if opaque {
            "null".into()
        } else if !inherits {
            origin_of(url)
        } else if let Some((c, _)) = by {
            c.origin().ascii_serialization()
        } else {
            around.origin.clone()
        }
    };
    let window = doc.layout().frame_window(owner);
    let context = page.map(|p| p.window_for(doc, owner, around.context, origin(&url), window));
    let commit = || {
        if let (Some(p), Some(c), Some(env)) = (page, context, env) {
            p.leave(c, env);
        }
    };
    let delegate_tools = attr("allow").is_some_and(|a| {
        a.split(';')
            .any(|d| d.split_whitespace().next() == Some("tools"))
    });
    let start = crate::load::Start {
        parent: around.client.as_ref(),
        initiator: by.map(|(c, r)| (c, r)),
        page: page.zip(context),
        sandbox: sandbox.as_deref(),
        referrer: doc
            .dom()
            .get(owner)
            .and_then(pageon_js::policy::referrer_of),
        delegate_tools,
        history: move_
            .as_ref()
            .and_then(|m| Some((m.at.as_ref()?, m.arrival.as_ref()))),
        commit: Some(&commit),
        ..Default::default()
    };
    let loaded = if inherits {
        let html = attr("srcdoc")
            .filter(|_| url == "about:srcdoc")
            .unwrap_or_default();
        commit();
        match (env, &asked, page) {
            (Some(env), Some(asked), Some(_)) if options.scripts => crate::load::inline(
                &html,
                &url,
                &origin(&url),
                asked,
                env,
                net,
                options.clone(),
                start,
            )
            .map_err(|e| e.to_string()),
            _ => Ok(crate::parse_without_frames(&html, &url)),
        }
    } else if around.chain.contains(&url) {
        Err("recursive frame".to_string())
    } else if !["http:", "https:", "file:", "data:", "blob:"]
        .iter()
        .any(|s| url.starts_with(s))
    {
        Err(format!("unsupported frame URL {url}"))
    } else if let (Some(env), Some(_)) = (env, &around.client) {
        match crate::load::fetch(&url, env, net, options.clone(), start) {
            Ok(crate::load::Loaded::Page(d)) => Ok(*d),
            Ok(crate::load::Loaded::Download(d)) => {
                if let Some(p) = page {
                    p.downloads.borrow_mut().push(d);
                }
                // A new frame keeps its empty document.
                if doc.frames.iter().any(|f| f.owner == owner) {
                    return None;
                }
                Err(DOWNLOAD.to_string())
            }
            Err(e) => Err(e.to_string()),
        }
    } else {
        Err("no environment to load frames".to_string())
    };
    let mut frame = match loaded {
        Ok(mut child) => {
            child.context = context.unwrap_or(0);
            child.window.set(window);
            let url = if inherits {
                url
            } else {
                child.final_url().to_string()
            };
            Frame {
                owner,
                context,
                load: 0,
                origin: origin(&url),
                url,
                state: FrameState::Loaded,
                document: Some(Box::new(child)),
                told: false,
                looked: false,
            }
        }
        Err(why) => {
            if why != DOWNLOAD {
                commit();
            }
            Frame::failed(owner, url, &around.origin, &why)
        }
    };
    frame.context = context;
    if let (Some(p), Some(m)) = (page, move_) {
        p.loads.set(p.loads.get() + 1);
        frame.load = p.loads.get();
        let mut steps = m.steps;
        steps.landed(&m.way, &frame.url);
        *p.steps.borrow_mut() = steps;
    }
    if let (Some(p), Some(c)) = (page, context)
        && let Some(e) = p.frames.borrow_mut().entries.get_mut(c as usize)
    {
        e.origin.clone_from(&frame.origin);
    }
    Some(frame)
}

/// What a load in a frame does to the history.
struct Move {
    way: Vec<u32>,
    /// The history once the document is there.
    steps: Steps,
    /// Where the new document is in it.
    at: Option<pageon_js::HistoryAt>,
    arrival: Option<pageon_js::Arrival>,
}

impl Move {
    /// Sets `url` to where the frame was, for one that comes back with its page.
    fn new(
        doc: &Document,
        owner: NodeId,
        around: &Around,
        by: Option<&By>,
        first: bool,
        page: &Page,
        url: &mut String,
    ) -> Self {
        let way = page.way_to(owner, around.context);
        let steps = page.steps.borrow();
        let named = address(doc, owner, around);
        let node = steps.node(&way);
        // Before its first load is over, a frame moves on without a step, as does an empty one.
        let early = || {
            let f = doc.frames.iter().find(|f| f.owner == owner);
            f.is_none_or(|f| !f.told)
        };
        let mode = match (node, by) {
            // A `blob:` address may stand for nothing by now.
            (Some(n), _) if first && *n.named == *named && !n.place.url.starts_with("blob:") => {
                url.clone_from(&n.place.url);
                Enter::Keep
            }
            (None, _) => Enter::First,
            _ if first => Enter::First,
            (_, Some((_, r))) if r.reload => Enter::Keep,
            (Some(n), _)
                if early()
                    || by.is_some_and(|(_, r)| r.replace)
                    || n.place.url == "about:blank"
                    || by.is_none() && n.place.url == *url =>
            {
                Enter::Replace
            }
            _ => Enter::Push {
                activated: by.map_or_else(
                    || {
                        let live = doc.live.as_ref();
                        live.is_some_and(|l| l.engine.borrow().activated(l.realm))
                    },
                    |(_, r)| r.activated,
                ),
            },
        };
        let from = page.came_from.borrow_mut().remove(&way);
        let traverses = from.is_some();
        let from = from.or_else(|| Some(node.filter(|_| !first)?.place.clone()));
        let arrival = from.map(|from| pageon_js::Arrival {
            from,
            kind: match mode {
                _ if traverses => "traverse",
                Enter::Push { .. } => "push",
                Enter::Keep => "reload",
                _ => "replace",
            },
        });
        let mut next = steps.next(&way, mode, page.next_doc(), url, &named);
        if let Some(state) = by.and_then(|(_, r)| r.shared.as_ref()) {
            next.share(&way, state);
        }
        Self {
            at: next.at(&way),
            steps: next,
            arrival,
            way,
        }
    }
}

/// Where a frame of the page is asked to go: where a document sent it, or the address its
/// `<iframe>` names now.
type Ask = Option<By>;

/// How many times longer a page settles when frames loaded.
const FRAME_WINDOWS: f64 = 3.0;
/// Most frame loads of one action besides those of new frames.
const MAX_LOADS: usize = 32;
/// Most bytes of files that links save in one action.
const MAX_SAVED: usize = 128 << 20;
/// Most rounds of loading and settling after one action.
const MAX_ROUNDS: usize = 256;

/// What running a page's frames did.
#[derive(Default)]
pub(crate) struct Went {
    /// A frame sends the tab to another address.
    pub(crate) tab: Option<By>,
    /// The frames that went to another address, by their windows.
    pub(crate) frames: Vec<(Option<u32>, crate::MovedFrame)>,
}

/// Runs a page until its frames are loaded and it settled: loads the frames asked for (new
/// `<iframe>`s, new sources, windows sent elsewhere) while the clock stands still, fires `load`
/// at them, then the window's `load` it held back, then lets up to `window` ms pass in each
/// engine (until its end in `ends`, if it has one there), from the start again after a load.
pub(crate) fn run(
    root: &mut Document,
    page: &Page,
    env: &dyn Env,
    net: &Rc<RefCell<Net>>,
    options: &LoadOptions,
    mut ends: Ends,
    window: f64,
) -> Went {
    let loading = Loading {
        env: Some(env),
        net,
        options,
        page: Some(page),
    };
    let mut went = Went::default();
    let mut left = MAX_LOADS + 1;
    // Frames start their work when the page has done its own, and then both talk.
    let with_frames = FRAME_WINDOWS * window.min(options.settle_ms as f64);
    for _ in 0..MAX_ROUNDS {
        if std::mem::take(&mut page.frames.borrow_mut().wants) {
            crate::tab::refresh(root);
            page.prune(root, env);
            page.show_made(root);
            page.save(root, loading);
            if let Some(by) = page.tab_goes() {
                went.tab = Some(by);
                break;
            }
            let moved = page.apply_history(root);
            if page.leaves_for.get().is_some() {
                break;
            }
            let mut any = false;
            for (path, ask) in page.asks(root) {
                // The one after the last is refused, and told once.
                if left <= 1 {
                    if left == 1 {
                        Page::too_many(root);
                    }
                    left = 0;
                    break;
                }
                left -= 1;
                any |= load_again(root, &path, ask, loading, &mut went);
            }
            let around = Around::top(root);
            any |= load_new(root, &around, &mut count(root), loading);
            if any {
                let mut tree = page.frames.borrow_mut();
                tree.wants |= !tree.going.is_empty();
                drop(tree);
                join(root, page, env, net, options);
                page.sync_history(root);
                fire_loads(root);
                page.more(&mut ends, with_frames);
                continue;
            }
            // What the page does for a move, such as loading the earlier view, is waited for.
            if moved {
                page.more(&mut ends, window);
                continue;
            }
        }
        if finish_loads(root) {
            page.more(&mut ends, with_frames);
            continue;
        }
        if page.settle(env, &mut ends, window, page.all()) {
            continue;
        }
        if !ask_refresh(root, page, options) {
            break;
        }
    }
    crate::tab::refresh(root);
    page.show_made(root);
    went
}

/// Puts the document of the frame at `path` in the place of the one it shows. Whether one was
/// loaded.
fn load_again(
    root: &mut Document,
    path: &[usize],
    by: Ask,
    loading: Loading<'_>,
    went: &mut Went,
) -> bool {
    let Some((&last, before)) = path.split_last() else {
        return false;
    };
    let mut around = Around::top(root);
    let mut doc = root;
    for &i in before {
        let Some(inner) = doc
            .frames
            .get(i)
            .and_then(|f| Some(around.inside(doc, f, f.document()?)))
        else {
            return false;
        };
        around = inner;
        let Some(d) = doc.frames[i].document.as_deref_mut() else {
            return false;
        };
        doc = d;
    }
    let Some(f) = doc.frames.get(last) else {
        return false;
    };
    if let (Some((_, r)), Some(live)) = (&by, f.document().and_then(|d| d.live.clone()))
        && r.method == "GET"
        && !r.reload
        && live.engine.borrow_mut().go_within(live.realm, &r.url)
    {
        return false;
    }
    let (owner, mut from) = (f.owner, f.url.clone());
    let Some(frame) = load_one(doc, owner, &around, by.as_ref(), false, loading) else {
        return false;
    };
    // One that went on more than once is told once.
    let again = |(c, _): &(Option<u32>, _)| c.is_some() && *c == frame.context;
    if let Some(i) = went.frames.iter().position(again) {
        from = went.frames.remove(i).1.from;
    }
    let moved = crate::MovedFrame {
        from,
        to: frame.url.clone(),
        loaded: frame.document.is_some(),
    };
    went.frames.push((frame.context, moved));
    doc.frames[last] = frame;
    true
}

/// Asks for the addresses `<meta http-equiv="refresh">` names in new frames, if due while a
/// page settles. Whether there are any.
fn ask_refresh(doc: &mut Document, page: &Page, options: &LoadOptions) -> bool {
    let mut any = false;
    for f in &mut doc.frames {
        let Some(d) = f.document.as_deref_mut() else {
            continue;
        };
        if !std::mem::replace(&mut f.looked, true)
            && let Some(request) = crate::load::refresh(d, options.settle_ms)
            && let (Some(client), Some(to)) = (d.client.clone(), f.context)
        {
            let mut tree = page.frames.borrow_mut();
            tree.going.push(pageon_js::frames::Going {
                to,
                client,
                request,
            });
            tree.wants = true;
            any = true;
        }
        any |= ask_refresh(d, page, options);
    }
    any
}

/// Lets scriptless documents of an origin that runs scripts join its engine, so its other
/// documents reach them.
fn join(
    doc: &mut Document,
    page: &Page,
    env: &dyn Env,
    net: &Rc<RefCell<Net>>,
    options: &LoadOptions,
) {
    if doc.live.is_none() {
        let origin = page
            .frames
            .borrow()
            .entries
            .get(doc.context as usize)
            .map(|e| e.origin.clone());
        if origin.is_some_and(|o| page.engine(&o).is_some())
            && let Ok(live) = crate::scripts::start_live(doc, env, net, options.clone(), Some(page))
        {
            doc.live = Some(Rc::new(live));
        }
    }
    for f in &mut doc.frames {
        if let Some(d) = f.document.as_deref_mut() {
            join(d, page, env, net, options);
        }
    }
}

/// Fires the window `load` each document held back for its frames, deepest first, with
/// `readyState` complete; `true` if any fired.
fn finish_loads(doc: &mut Document) -> bool {
    let mut fired = false;
    for f in &mut doc.frames {
        if let Some(d) = f.document.as_deref_mut() {
            fired |= finish_loads(d);
        }
    }
    if let Some(live) = &doc.live
        && live.load_pending.replace(false)
    {
        let mut e = live.engine.borrow_mut();
        e.set_ready_state(live.realm, "complete");
        e.fire(live.realm, pageon_js::Target::Window, "load", false);
        fired = true;
    }
    fired
}

/// Fires `load` at the `<iframe>`s of the frames loaded since the last call, after those
/// inside them, each after the `load` of its own window.
fn fire_loads(doc: &mut Document) {
    for f in &mut doc.frames {
        if let Some(d) = f.document.as_deref_mut() {
            fire_loads(d);
            if !f.told {
                finish_loads(d);
            }
        }
    }
    for f in &mut doc.frames {
        if !std::mem::replace(&mut f.told, true)
            && f.fires_load()
            && let Some(live) = &doc.live
        {
            live.engine.borrow_mut().fire(
                live.realm,
                pageon_js::Target::Node(f.owner),
                "load",
                false,
            );
        }
    }
}
