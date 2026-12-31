//! Frames of a page: the tree its engines share, `postMessage`, and the windows of other frames.
//!
//! Documents of one origin are realms of one engine and reach each other's windows, documents
//! and nodes. Documents of other origins live in other engines: their windows are *remote
//! windows*, HTML's cross-origin `WindowProxy`. These offer `postMessage`, `window`, `self`,
//! `frames`, `length`, `top`, `parent`, `opener`, `closed`, `close`, `focus`, `blur`,
//! `location` (a write sends the window there, if the document may) and indexed child
//! windows. Any other access throws
//! `SecurityError`. A remote window holds a context id, never an object of the other engine.
//!
//! Messages wait in the tree's mailbox. The engine running the target delivers them in its
//! event loop, checking the target's origin at that point.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use pageon_dom::NodeId;
use pageon_layout::Viewport;

use crate::cv::{self, Cx, Error, Obj, Part, R, Value};
use crate::generated::{Iface, MessageEventInit};
use crate::realm::{EventData, Realm, Slot, Target};
use crate::windows::{Letter, Sent, Windows};

/// Most messages waiting at once in a page; further posts are dropped with a page error.
pub const MAX_MAIL: usize = 1024;

/// A document in a page's frame tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameEntry {
    /// The embedding document's context (`None` for the top-level document).
    pub parent: Option<u32>,
    /// The `<iframe>` in the parent's document.
    pub owner: Option<NodeId>,
    /// Whether that `<iframe>` is in a shadow tree: the frame loads and runs, but is not one
    /// of the parent window's indexed frames (`frames.length`, `frames[i]`).
    pub shadow: bool,
    /// Its name (`window.name`; the `<iframe>`'s `name` when it was made): `parent[name]`
    /// finds it, also across origins.
    pub name: String,
    /// Serialized origin (`about:` documents have their parent's).
    pub origin: String,
    /// The engine running it (0: none: it runs no scripts).
    pub engine: u64,
    /// Its realm in that engine.
    pub realm: Option<usize>,
    /// The engine and realm of the empty document it had before: the loaded one, if it is of
    /// that engine, takes over its window object.
    pub before: Option<(u64, usize)>,
    /// Its window's size: the `<iframe>`'s content box when the parent was last measured.
    pub window: Option<Viewport>,
    /// The window of another tab this entry stands for: no document, engine or parent here.
    pub outside: Option<u32>,
    /// The way to it from the tab's document: for each document, which of the frames it made.
    /// The history knows it by that, also after the page is loaded again.
    pub way: Vec<u32>,
    /// How many frames its document made.
    pub made: u32,
}

/// A window a page opens in a new tab.
#[derive(Debug, Clone)]
pub struct Popup {
    /// Its place among the session's windows.
    pub window: u32,
    /// The document that opened it.
    pub client: pageon_net::Client,
    /// What it loads.
    pub request: crate::NavRequest,
}

/// A message on its way.
#[derive(Debug, Clone)]
pub struct Message {
    /// The sending engine, and the message's place in that engine's task queue.
    pub sent: (u64, crate::realm::Due),
    /// The sender's context.
    pub from: u32,
    /// The target's context.
    pub to: u32,
    /// The sender's origin (`event.origin`).
    pub origin: String,
    /// The origin the target must have (`None`: any).
    pub target_origin: Option<String>,
    /// The structured clone (`postMessage`; empty for tool messages).
    pub data: Vec<u8>,
    /// The `MessagePort`s transferred with it, as page-wide ids.
    pub ports: Vec<u64>,
    /// What the message carries.
    pub kind: Kind,
}

/// A `MessagePort` that was transferred between documents: where it lives now and its other
/// end. Ports are page-wide ids into [`Frames::ports`].
#[derive(Debug, Clone, Default)]
pub struct PortLink {
    /// The other end.
    pub peer: u64,
    /// Where it lives: the context of the document holding it (a worker's: its document's),
    /// the realm and its object there; `None` while a message carries it.
    pub home: Option<(u32, usize, u32)>,
    /// Messages that arrived while it travelled: structured clone and the ports they carry.
    pub pending: Vec<(Vec<u8>, Vec<u64>)>,
    /// Closed (or never entangled): messages to it are dropped.
    pub closed: bool,
}

/// Most `MessagePort`s a page transfers between documents.
pub const MAX_PORTS: usize = 1024;

/// What a [`Message`] carries: `postMessage` data, or WebMCP's calls between documents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// `postMessage`.
    Post,
    /// `MessagePort.postMessage` to a port that lives in the target document.
    Port {
        /// The receiving port.
        port: u64,
    },
    /// `Tool.execute()`: run registration `id` of the target with `input` (JSON object text).
    ToolCall {
        /// The execution.
        uuid: u64,
        /// The registration.
        id: u64,
        /// The input, as JSON object text.
        input: String,
    },
    /// An execution finished: the result's JSON text, or a `DOMException` name.
    ToolDone {
        /// The execution.
        uuid: u64,
        /// The result.
        result: Result<String, &'static str>,
    },
    /// The caller abandoned an execution.
    ToolCancel {
        /// The execution.
        uuid: u64,
    },
    /// A tool exposed to the target was registered or unregistered (`toolchange`).
    ToolChange,
    /// What another tab told the documents of a storage key: for all of them in the engine.
    Cast {
        /// The key.
        key: String,
        /// What is told.
        cast: Rc<crate::dom::broadcast::Cast>,
    },
}

/// A registered tool, as every document of the page can see it (WebMCP's `getTools`).
#[derive(Debug, Clone)]
pub struct ToolEntry {
    /// The owner's context.
    pub context: u32,
    /// The registration's id (unique in the owner's engine).
    pub id: u64,
    /// Name.
    pub name: String,
    /// The owner's serialized origin.
    pub origin: String,
    /// Origins it is exposed to besides its own (`exposedTo`).
    pub exposed: Vec<String>,
    /// Its natural-language properties, if it was registered with them.
    pub natural: Option<std::rc::Rc<crate::dom::webmcp::Natural>>,
}

/// A `Tool.execute()` between documents, from the call until its result or cancellation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Execution {
    /// Its id.
    pub uuid: u64,
    /// The calling document.
    pub caller: u32,
    /// The tool's document.
    pub target: u32,
}

/// A window of the page a document sends to another address.
#[derive(Debug, Clone)]
pub struct Going {
    /// The window's context.
    pub to: u32,
    /// The document that asked.
    pub client: pageon_net::Client,
    /// Where to.
    pub request: crate::NavRequest,
}

/// A page's frame tree: every document by context id (0 is the top-level document), and the
/// messages waiting for delivery.
#[derive(Debug, Default)]
pub struct Frames {
    /// The document in which an element took the focus last, by its context.
    pub focused: Option<u32>,
    /// Documents by context id.
    pub entries: Vec<FrameEntry>,
    /// Messages in posting order.
    pub mailbox: VecDeque<Message>,
    /// The mailbox overflowed (one page error per overflow).
    full: bool,
    /// `MessagePort`s transferred between documents.
    pub ports: Vec<PortLink>,
    /// Registered tools of every document (WebMCP's directory), in registration order.
    pub tools: Vec<ToolEntry>,
    /// `Tool.execute()` calls in flight.
    pub executions: Vec<Execution>,
    /// The last execution id given.
    pub execution_seq: u64,
    /// The session's windows and the one this page is in (pages in a tab).
    pub windows: Option<(Rc<RefCell<Windows>>, u32)>,
    /// The window the last user activation opened, until the tab takes it.
    pub popup: Option<Popup>,
    /// An `<iframe>` came in, or one of the two below did, since the page last loaded frames.
    pub wants: bool,
    /// Someone loads frames and passes messages on: event loops return for that before their
    /// clock moves on.
    pub pauses: bool,
    /// The tickets of the answers that the page's other engines wait for, while one runs: its
    /// clock does not jump ahead of them, and it returns when one is here.
    pub others: Vec<u64>,
    /// `<iframe>`s whose `src` or `srcdoc` was set: the context of their document, the element.
    pub sources: Vec<(u32, NodeId)>,
    /// Windows sent to another address by a document that is not in them.
    pub going: Vec<Going>,
    /// Files that links with `download` save, until the tab takes them.
    pub saves: Vec<Save>,
    /// How many more there were than are kept.
    pub saves_more: usize,
}

/// A file a link with `download` saves.
#[derive(Debug)]
pub struct Save {
    /// The document the link is in: the request is its own.
    pub client: pageon_net::Client,
    /// The link's address.
    pub url: url::Url,
    /// The name the link gives the file, or nothing.
    pub name: String,
    /// See [`NavRequest::object`](crate::NavRequest::object).
    pub object: Option<Rc<pageon_net::Object>>,
}

impl Frames {
    /// A tree holding the top-level document.
    pub fn new(origin: &str) -> Rc<RefCell<Self>> {
        Rc::new(RefCell::new(Self {
            focused: None,
            entries: vec![FrameEntry {
                parent: None,
                owner: None,
                shadow: false,
                name: String::new(),
                origin: origin.to_string(),
                engine: 0,
                realm: None,
                before: None,
                window: None,
                outside: None,
                way: Vec::new(),
                made: 0,
            }],
            mailbox: VecDeque::new(),
            full: false,
            ports: Vec::new(),
            tools: Vec::new(),
            executions: Vec::new(),
            execution_seq: 0,
            windows: None,
            popup: None,
            wants: false,
            pauses: false,
            others: Vec::new(),
            sources: Vec::new(),
            going: Vec::new(),
            saves: Vec::new(),
            saves_more: 0,
        }))
    }

    /// Adds a document; returns its context id.
    pub fn add(&mut self, mut entry: FrameEntry) -> u32 {
        if let Some(p) = entry.parent {
            entry.way = self.next_way(p);
            self.entries[p as usize].made += 1;
        }
        self.entries.push(entry);
        u32::try_from(self.entries.len() - 1).unwrap_or(u32::MAX)
    }

    /// The way to the next frame that the document `parent` makes.
    pub fn next_way(&self, parent: u32) -> Vec<u32> {
        let p = &self.entries[parent as usize];
        p.way.iter().copied().chain([p.made]).collect()
    }

    /// The context that stands for the window `id` of another tab.
    pub fn outside(&mut self, id: u32) -> u32 {
        if self.windows.as_ref().is_some_and(|(_, own)| *own == id) {
            return 0;
        }
        if let Some(i) = self.entries.iter().position(|e| e.outside == Some(id)) {
            return u32::try_from(i).unwrap_or(u32::MAX);
        }
        self.add(FrameEntry {
            parent: None,
            owner: None,
            shadow: false,
            name: String::new(),
            origin: "null".into(),
            engine: 0,
            realm: None,
            before: None,
            window: None,
            outside: Some(id),
            way: Vec::new(),
            made: 0,
        })
    }

    /// The session's windows and the window of another tab that `context` stands for.
    pub(crate) fn outside_of(&self, context: u32) -> Option<(Rc<RefCell<Windows>>, u32)> {
        let id = self.entries.get(context as usize)?.outside?;
        Some((self.windows.as_ref()?.0.clone(), id))
    }

    /// Puts the messages other windows sent to this one into the page's mailbox.
    pub fn collect_letters(&mut self) {
        let Some((windows, own)) = self.windows.clone() else {
            return;
        };
        let letters = windows.borrow_mut().take_mail(own);
        for l in letters {
            let from = self.outside(l.from);
            let _ = self.enqueue(Message {
                sent: (0, crate::realm::Due::default()),
                from,
                to: 0,
                origin: l.origin,
                target_origin: l.target_origin,
                data: l.data,
                ports: Vec::new(),
                kind: Kind::Post,
            });
        }
        let casts = windows.borrow_mut().take_casts(own);
        for c in casts {
            // The documents of an origin are in one engine: any of them leads there.
            let origin = c.key.split('^').next().unwrap_or_default();
            let mut here = self.entries.iter();
            let Some(to) = here.position(|e| e.realm.is_some() && e.origin == origin) else {
                continue;
            };
            let _ = self.enqueue(Message {
                sent: (0, crate::realm::Due::default()),
                from: 0,
                to: u32::try_from(to).unwrap_or(u32::MAX),
                origin: String::new(),
                target_origin: None,
                data: Vec::new(),
                ports: Vec::new(),
                kind: Kind::Cast {
                    key: c.key,
                    cast: c.cast,
                },
            });
        }
    }

    /// Records the engine and realm that run a document.
    pub fn run_by(&mut self, context: u32, engine: u64, realm: usize) {
        if let Some(e) = self.entries.get_mut(context as usize) {
            e.engine = engine;
            e.realm = Some(realm);
        }
    }

    /// The child windows of a context (`frames[i]`): the frames of `<iframe>`s in its
    /// document tree, in document order; frames in shadow trees are left out.
    pub fn children(&self, context: u32) -> Vec<u32> {
        self.all_children(context)
            .into_iter()
            .filter(|&c| !self.entries[c as usize].shadow)
            .collect()
    }

    /// Every child document of a context, shadow trees' frames included.
    pub fn all_children(&self, context: u32) -> Vec<u32> {
        (0..self.entries.len())
            .filter(|&i| self.entries[i].parent == Some(context))
            .filter_map(|i| u32::try_from(i).ok())
            .collect()
    }

    /// The top-level document's context, seen from `context`.
    pub fn top(&self, mut context: u32) -> u32 {
        while let Some(p) = self.entries.get(context as usize).and_then(|e| e.parent) {
            context = p;
        }
        context
    }

    /// Whether `context` is inside the document `outer`.
    pub fn inside(&self, mut context: u32, outer: u32) -> bool {
        while let Some(p) = self.entries.get(context as usize).and_then(|e| e.parent) {
            if p == outer {
                return true;
            }
            context = p;
        }
        false
    }

    /// Takes the document of `context` out, with what waits for it; its window stays.
    pub fn leave(&mut self, context: u32) {
        self.mailbox.retain(|m| m.to != context);
        self.tools.retain(|t| t.context != context);
        self.sources.retain(|(c, _)| *c != context);
        if let Some(e) = self.entries.get_mut(context as usize) {
            e.realm = None;
            e.made = 0;
        }
    }

    /// The engine that runs a context, if one does.
    pub fn engine_of(&self, context: u32) -> Option<u64> {
        self.entries
            .get(context as usize)
            .filter(|e| e.realm.is_some())
            .map(|e| e.engine)
    }

    /// Drops messages no engine will deliver (their target runs no scripts).
    pub fn drop_undeliverable(&mut self) {
        let entries = &self.entries;
        self.mailbox.retain(|m| {
            entries
                .get(m.to as usize)
                .is_some_and(|e| e.realm.is_some())
        });
    }

    /// Whether messages wait for documents that another engine than `engine` runs.
    pub(crate) fn mail_from(&self, engine: u64) -> bool {
        self.mailbox.iter().any(|m| {
            self.entries
                .get(m.to as usize)
                .is_some_and(|e| e.realm.is_some() && e.engine != engine)
        })
    }

    /// Takes the messages for documents of `engine`, in order.
    fn take_for(&mut self, engine: u64) -> Vec<Message> {
        let (mine, rest): (VecDeque<Message>, VecDeque<Message>) =
            std::mem::take(&mut self.mailbox)
                .into_iter()
                .partition(|m| self.engine_of(m.to) == Some(engine));
        self.mailbox = rest;
        self.full &= self.mailbox.len() >= MAX_MAIL;
        mine.into()
    }

    /// Queues a message unless [`MAX_MAIL`] wait; `Err(true)` the first time the mailbox is
    /// found full (report it once), `Err(false)` after.
    pub(crate) fn enqueue(&mut self, m: Message) -> Result<(), bool> {
        if self.mailbox.len() >= MAX_MAIL {
            return Err(!std::mem::replace(&mut self.full, true));
        }
        self.mailbox.push_back(m);
        Ok(())
    }
}

/// The tree and this document's context; a document alone gets a tree of its own.
pub(crate) fn frame_of(cx: &Cx<'_, '_, '_>) -> (Rc<RefCell<Frames>>, u32) {
    if let Some(f) = cx.st().frame.clone() {
        return f;
    }
    // A worker belongs to its document's tree (through nested workers too).
    let mut link = cx.realm.worker;
    while let Some(l) = link {
        let owner = cx
            .realm
            .shared
            .borrow()
            .realms
            .get(l.owner)
            .and_then(|r| r.upgrade());
        let Some(owner) = owner else { break };
        if let Some(f) = owner.st.borrow().frame.clone() {
            return f;
        }
        link = owner.worker;
    }
    let origin = cx.st().origin.clone();
    let frames = Frames::new(&origin);
    let engine = cx.realm.shared.borrow().engine;
    frames.borrow_mut().run_by(0, engine, cx.realm.id);
    cx.st().frame = Some((frames.clone(), 0));
    (frames, 0)
}

/// The realm of `context`, if this engine runs it and the call is in the main world (isolated
/// worlds reach other frames only as remote windows).
fn local_realm(cx: &Cx<'_, '_, '_>, frames: &Frames, context: u32) -> Option<Rc<Realm>> {
    if cx.world != 0 {
        return None;
    }
    let e = frames.entries.get(context as usize)?;
    let sh = cx.realm.shared.borrow();
    if e.engine != sh.engine {
        return None;
    }
    sh.realms.get(e.realm?)?.upgrade()
}

/// The address that a document takes on when scripts write it: an empty frame that of the
/// document around it, as its writer is in it.
pub(crate) fn writer_url(cx: &Cx<'_, '_, '_>) -> Option<String> {
    let mut url = cx.st().url.clone();
    let (frames, mut at) = cx.st().frame.clone()?;
    let frames = frames.borrow();
    while url == "about:blank" {
        at = frames.entries.get(at as usize)?.parent?;
        url.clone_from(&local_realm(cx, &frames, at)?.st.borrow().url);
    }
    Some(url)
}

/// The `<iframe>` that holds the document of `realm`, with the realm it is in, if this engine
/// runs both.
pub(crate) fn owner_of(realm: &Realm) -> Option<(usize, NodeId)> {
    let (frames, own) = realm.st.borrow().frame.clone()?;
    let frames = frames.borrow();
    let e = frames.entries.get(own as usize)?;
    let around = frames.entries.get(e.parent? as usize)?;
    (around.engine == e.engine).then_some((around.realm?, e.owner?))
}

/// The child frame of `context` named `name` (`frames[name]`; never for an empty name).
fn named_child(cx: &mut Cx<'_, '_, '_>, context: u32, name: &str) -> Option<u32> {
    if name.is_empty() {
        return None;
    }
    let (frames, _) = frame_of(cx);
    let f = frames.borrow();
    f.children(context)
        .into_iter()
        .find(|&c| f.entries[c as usize].name == name)
}

/// The context of the frame an `<iframe>` element of this document holds.
fn child_of_owner(cx: &mut Cx<'_, '_, '_>, owner: NodeId) -> Option<u32> {
    let (frames, own) = frame_of(cx);
    let f = frames.borrow();
    f.all_children(own)
        .into_iter()
        .find(|&c| f.entries[c as usize].owner == Some(owner))
}

/// Most frames a document's scripts give `about:blank` documents.
const MAX_BLANK: usize = 16;

/// Whether an `<iframe>` gets its `about:blank` window from this engine: connected, with no
/// `srcdoc` and no `src` other than `about:blank`.
pub fn blank(dom: &pageon_dom::Dom, owner: NodeId) -> bool {
    let Some(n) = dom.get(owner) else {
        return false;
    };
    n.is_html("iframe")
        && dom.is_connected(owner)
        && n.attr("srcdoc").is_none()
        && n.attr("src").is_none_or(|s| {
            let s = s.trim();
            s.is_empty() || s.eq_ignore_ascii_case("about:blank")
        })
}

/// The origin of the document an `<iframe>`'s `src` names, if it names one of the web.
fn coming(cx: &Cx<'_, '_, '_>, owner: NodeId) -> Option<String> {
    let dom = cx.dom();
    let n = dom.get(owner).filter(|n| n.attr("srcdoc").is_none())?;
    let base = crate::dom::document_base(cx)?;
    let url = base.join(n.attr("src")?.trim()).ok()?;
    matches!(url.scheme(), "http" | "https").then(|| url.origin().ascii_serialization())
}

/// The frame of an `<iframe>` in the document, made at once as browsers make it: an empty
/// `about:blank` document of the parent's origin, in this engine (same origin, same engine).
/// The document of its `src` or `srcdoc` takes its place later; the window stays the same.
pub(crate) fn blank_frame(cx: &mut Cx<'_, '_, '_>, owner: NodeId) -> Option<u32> {
    if cx.world != 0 || cx.realm.worker.is_some() || !cx.dom().is_connected(owner) {
        return None;
    }
    if let Some(c) = child_of_owner(cx, owner) {
        return Some(c);
    }
    let (frames, own) = frame_of(cx);
    if frames.borrow().all_children(own).len() >= MAX_BLANK {
        return None;
    }
    let shadow = cx.dom().tree_scope(owner).is_some();
    let name = cx
        .dom()
        .get(owner)
        .and_then(|n| n.attr("name"))
        .unwrap_or_default()
        .to_string();
    // A sandbox without `allow-same-origin` makes the frame's origin opaque, and the document
    // of another site's `src` comes soon: a window the parent cannot reach into, with no
    // document of this engine (scripts could not reach it to run anything there).
    let opaque = cx
        .dom()
        .get(owner)
        .and_then(|n| n.attr("sandbox"))
        .is_some_and(|v| {
            !v.split_ascii_whitespace()
                .any(|t| t.eq_ignore_ascii_case("allow-same-origin"))
        })
        || cx.st().origin == "null";
    let elsewhere = if opaque {
        Some("null".to_string())
    } else {
        coming(cx, owner).filter(|o| *o != cx.st().origin)
    };
    if let Some(origin) = elsewhere {
        let context = frames.borrow_mut().add(FrameEntry {
            parent: Some(own),
            owner: Some(owner),
            shadow,
            name,
            origin,
            engine: 0,
            realm: None,
            before: None,
            window: None,
            outside: None,
            way: Vec::new(),
            made: 0,
        });
        wanted(cx);
        return Some(context);
    }
    let viewport = cx.realm.screen();
    let made_at = crate::dom::document_base(cx);
    let cfg = {
        let mut st = cx.st();
        let mut crypto_key = [0u8; 32];
        st.crypto.fill(&mut crypto_key);
        crate::engine::RealmConfig {
            url: "about:blank".into(),
            origin: st.origin.clone(),
            navigator: st.navigator.clone(),
            viewport,
            stylesheets: Vec::new(),
            client: pageon_net::Client {
                made_at,
                ..st.client.heir()
            },
            net: st.net.clone(),
            accept_dialogs: st.accept_dialogs,
            crypto_key,
        }
    };
    let origin = cfg.origin.clone();
    let dom = pageon_dom::parse_document("", pageon_dom::ParseOptions { scripting: true });
    let id = cx.realm.shared.borrow().realms.len();
    let realm = crate::engine::new_realm(
        id,
        Rc::new(RefCell::new(dom)),
        cfg,
        cx.realm.templates.clone(),
        cx.realm.shared.clone(),
        None,
    );
    realm.st.borrow_mut().ready_state = "complete";
    let current = cx.scope.get_current_context();
    let mut token = Some(v8::Global::new(
        cx.scope,
        current.get_security_token(cx.scope),
    ));
    let (g, kept, key) =
        crate::engine::build_context(cx.scope, &cx.realm.templates, &mut token, &realm, 0, None);
    realm.worlds.borrow_mut().push(crate::realm::World {
        name: String::new(),
        context: kept,
        index: id,
    });
    let engine = {
        let mut sh = cx.realm.shared.borrow_mut();
        sh.realms.push(Rc::downgrade(&realm));
        sh.adopted.push((g, realm.clone(), key));
        sh.engine
    };
    let context = frames.borrow_mut().add(FrameEntry {
        parent: Some(own),
        owner: Some(owner),
        shadow,
        name: name.clone(),
        origin,
        engine,
        realm: Some(id),
        before: None,
        window: None,
        outside: None,
        way: Vec::new(),
        made: 0,
    });
    {
        let mut st = realm.st.borrow_mut();
        st.frame = Some((frames, context));
        st.window_name = name;
    }
    Some(context)
}

/// Tells the page that this document has a frame to load.
pub(crate) fn wanted(cx: &Cx<'_, '_, '_>) {
    frame_of(cx).0.borrow_mut().wants = true;
}

/// The history changed: documents in other windows of the tab hear of it.
pub(crate) fn history_changed(cx: &Cx<'_, '_, '_>) {
    let frames = cx.st().frame.clone();
    if let Some((frames, _)) = frames {
        let mut f = frames.borrow_mut();
        f.wants |= f.entries.len() > 1;
    }
}

/// `node` leaves the document: the page around the scripts ends the frames in it.
pub(crate) fn removing(cx: &Cx<'_, '_, '_>, node: NodeId) {
    let Some((frames, own)) = cx.st().frame.clone() else {
        return;
    };
    let mut frames = frames.borrow_mut();
    let f = &mut *frames;
    let dom = cx.dom();
    for e in &mut f.entries {
        if e.parent == Some(own) && e.owner.is_some_and(|o| dom.is_inclusive_ancestor(node, o)) {
            // One that is put back in the same task gets a new document.
            e.owner = None;
            f.wants = true;
        }
    }
}

/// Whether a document is shown ("fully active"), or the one a worker belongs to: not one that
/// was left, or whose `<iframe>` is no longer in its document.
pub(crate) fn active(realm: &Realm) -> bool {
    let of = |r: usize| {
        let r = realm.shared.borrow().realms.get(r).cloned();
        r.and_then(|r| r.upgrade())
    };
    if let Some(link) = realm.worker {
        return !realm.st.borrow().closed && of(link.owner).is_some_and(|r| active(&r));
    }
    let st = realm.st.borrow();
    let Some((frames, own)) = (!st.closed).then_some(st.frame.as_ref()).flatten() else {
        return !st.closed;
    };
    let f = frames.borrow();
    let mut at = *own;
    while at != 0 {
        let Some(e) = f.entries.get(at as usize) else {
            return false;
        };
        let (Some(parent), Some(owner)) = (e.parent, e.owner) else {
            return false;
        };
        let around = f
            .entries
            .get(parent as usize)
            .filter(|p| p.engine == realm.shared.borrow().engine);
        let around = around.and_then(|p| of(p.realm?));
        if around.is_some_and(|r| r.dom.try_borrow().is_ok_and(|d| !d.is_connected(owner))) {
            return false;
        }
        at = parent;
    }
    true
}

/// The `src` or `srcdoc` of an `<iframe>` was set: a frame that is there loads it.
pub(crate) fn source_set(cx: &mut Cx<'_, '_, '_>, owner: NodeId) {
    if cx.realm.worker.is_some() || !cx.dom().is_connected(owner) {
        return;
    }
    let (frames, own) = frame_of(cx);
    let mut f = frames.borrow_mut();
    if !f.sources.contains(&(own, owner)) {
        f.sources.push((own, owner));
    }
    f.wants = true;
}

/// What a `blob:` address of this document's origin stands for now.
fn object(cx: &Cx<'_, '_, '_>, url: &str) -> Option<Rc<pageon_net::Object>> {
    if !url.starts_with("blob:") {
        return None;
    }
    let st = cx.realm.st.borrow();
    let o = st.net.borrow().object(url)?;
    (o.origin == st.origin && !o.revoked.get()).then_some(o)
}

/// Saves the file at `url` for a link with `download`. Not for a file of another site, which
/// the link opens like any other: only the document's own sites, and what it made itself.
pub(crate) fn save(cx: &mut Cx<'_, '_, '_>, url: &url::Url, name: &str) -> bool {
    if cx.st().leaving {
        return true;
    }
    let made = matches!(url.scheme(), "blob" | "data");
    if !made && url.origin().ascii_serialization() != cx.st().origin {
        return false;
    }
    if crate::dom::sandbox_blocks(cx, |s| s.downloads, "allow-downloads", "a download") {
        return true;
    }
    let object = object(cx, url.as_str());
    let save = Save {
        client: cx.st().client.clone(),
        url: url.clone(),
        name: name.trim().chars().take(MAX_NAME).collect(),
        object,
    };
    let (frames, _) = frame_of(cx);
    let mut f = frames.borrow_mut();
    if f.saves.len() < crate::MAX_PER_ACTION {
        f.saves.push(save);
    } else {
        f.saves_more += 1;
    }
    f.wants = true;
    true
}

/// Most characters kept of the name a link gives a file.
const MAX_NAME: usize = 255;

/// Whether the document has a user activation now.
fn by_user(cx: &Cx<'_, '_, '_>) -> bool {
    let now = {
        let sh = cx.realm.shared.borrow();
        sh.now - sh.origin
    };
    cx.st().history.activated(now)
}

/// An element of this document takes the focus: the documents around see it in their frame.
pub(crate) fn focus_here(cx: &Cx<'_, '_, '_>) {
    if let Some((frames, own)) = &cx.st().frame {
        frames.borrow_mut().focused = Some(*own);
    }
}

/// The `<iframe>` of this document in which the focus is, at any depth.
pub(crate) fn focused_frame(cx: &Cx<'_, '_, '_>) -> Option<NodeId> {
    let st = cx.st();
    let (frames, own) = st.frame.as_ref()?;
    let frames = frames.borrow();
    let mut at = frames.entries.get(frames.focused? as usize)?;
    while at.parent? != *own {
        at = frames.entries.get(at.parent? as usize)?;
    }
    at.owner.filter(|&o| cx.dom().is_connected(o))
}

/// Whether this is the tab's document.
pub(crate) fn is_top(cx: &Cx<'_, '_, '_>) -> bool {
    cx.st().frame.as_ref().is_none_or(|(_, c)| *c == 0)
}

/// Sends this document to another address (the last request of a task wins).
pub(crate) fn leave(cx: &mut Cx<'_, '_, '_>, mut request: crate::NavRequest) {
    if cx.st().leaving {
        return;
    }
    request.object = object(cx, &request.url);
    request.activated = by_user(cx);
    cx.st().navigation = Some(request);
    let (frames, own) = frame_of(cx);
    if own != 0 {
        frames.borrow_mut().wants = true;
    }
}

/// Sends the window `to` of this page, or of another tab, to another address, if this document
/// may do that ([`may_send`]).
pub(crate) fn go(cx: &mut Cx<'_, '_, '_>, to: u32, mut request: crate::NavRequest) {
    // Script never runs in another document this way.
    if cx.st().leaving || request.url.starts_with("javascript:") {
        return;
    }
    let (frames, own) = frame_of(cx);
    if to == own {
        leave(cx, request);
        return;
    }
    request.object = object(cx, &request.url);
    request.activated = by_user(cx);
    let client = cx.st().client.clone();
    if let Some((windows, id)) = outside(cx, to) {
        let request = Some(request);
        windows.borrow_mut().send(id, Sent { client, request });
        return;
    }
    if let Err(why) = may_send(cx, &frames.borrow(), own, to) {
        let mut sh = cx.realm.shared.borrow_mut();
        sh.error(
            crate::PageErrorKind::Policy,
            format!("the document may not send another window of the page to an address: {why}"),
            request.url,
        );
        return;
    }
    let mut f = frames.borrow_mut();
    f.going.retain(|g| g.to != to);
    f.going.push(Going {
        to,
        client,
        request,
    });
    f.wants = true;
}

/// Whether the document `own` may send the window `to` to another address, as in Chrome: a
/// frame inside it; the tab from its own origin or during a user activation; another window
/// when it, or one around it, is of its origin. A sandbox leaves the frames inside, and the tab
/// with a flag.
fn may_send(cx: &Cx<'_, '_, '_>, frames: &Frames, own: u32, to: u32) -> Result<(), &'static str> {
    if frames.inside(to, own) {
        return Ok(());
    }
    let by_user = by_user(cx);
    let st = cx.st();
    let tab = to == 0;
    if let Some(s) = st.client.sandbox
        && !(tab && (s.top || s.top_by_user && by_user))
    {
        return Err("it is in a sandbox that does not allow it");
    }
    let mut around = Some(to);
    while let Some(e) = around.and_then(|c| frames.entries.get(c as usize)) {
        if st.origin != "null" && e.origin == st.origin {
            return Ok(());
        }
        around = e.parent;
    }
    if tab && by_user {
        return Ok(());
    }
    Err("it is of another origin and nobody clicked")
}

/// The context a link, a form or `window.open` of this document names by `target`: a frame of
/// its own document by the `name` of the `<iframe>`, then any window of the page by its name.
pub(crate) fn named(cx: &mut Cx<'_, '_, '_>, name: &str) -> Option<u32> {
    let own = {
        let dom = cx.dom();
        dom.traverse(dom.root()).find_map(|e| match e {
            pageon_dom::Edge::Enter(id) => dom
                .get(id)
                .is_some_and(|n| n.is_html("iframe") && n.attr("name") == Some(name))
                .then_some(id),
            pageon_dom::Edge::Leave(_) => None,
        })
    };
    if let Some(owner) = own {
        return blank_frame(cx, owner);
    }
    let frames = frame_of(cx).0;
    let f = frames.borrow();
    let found = f
        .entries
        .iter()
        .position(|e| e.outside.is_none() && e.parent.is_some() && e.name == name)?;
    u32::try_from(found).ok()
}

/// Virtual time between two measurements of a page's `<iframe>`s while it runs, at least.
const MEASURE_EVERY_MS: f64 = 250.0;

impl Realm {
    /// Gives the document the window its `<iframe>` has now, laying out the parent if it
    /// changed (as browsers do when a script asks for the window's size). In another engine,
    /// the parent's last measurement stands.
    pub(crate) fn fit_window(&self) {
        let Some((frames, own)) = self.st.borrow().frame.clone() else {
            return;
        };
        if self.worker.is_some() {
            return;
        }
        let (window, parent) = {
            let f = frames.borrow();
            let Some(e) = f.entries.get(own as usize) else {
                return;
            };
            let Some((p, owner)) = e.parent.zip(e.owner) else {
                return;
            };
            let sh = self.shared.borrow();
            let parent = f
                .entries
                .get(p as usize)
                .filter(|p| p.engine == sh.engine)
                .and_then(|p| sh.realms.get(p.realm?)?.upgrade());
            (e.window, parent.map(|p| (p, owner)))
        };
        let window = match parent {
            Some((p, owner)) => Some(p.layout().frame_window(owner)),
            None => window,
        };
        if let Some(w) = window {
            if let Some(e) = frames.borrow_mut().entries.get_mut(own as usize) {
                e.window = Some(w);
            }
            self.set_window(w);
        }
    }

    /// The size of the screen: the window of the page the document is in.
    pub(crate) fn screen(&self) -> Viewport {
        let st = self.st.borrow();
        let top = st
            .frame
            .as_ref()
            .and_then(|(frames, _)| frames.borrow().entries.first()?.window);
        top.unwrap_or(st.screen)
    }

    /// The document's window has this size from now on.
    pub(crate) fn set_window(&self, window: Viewport) {
        let mut st = self.st.borrow_mut();
        let first = st.window_seen.is_none();
        if first {
            st.window_seen = Some(window);
        }
        if st.viewport != window {
            st.viewport = window;
            st.layout = None;
            // Observers and frames are measured again only when these say that something moved.
            st.frames_measured = None;
            st.scroll.generation += 1;
            st.scroll.moves += 1;
            if first && st.media_viewport.is_some() {
                st.media_viewport = Some(window);
            }
        }
    }

    /// Measures the windows of the document's frames, if it changed since the last time.
    /// `now`: whatever the time since then. Whether any window has another size.
    pub(crate) fn measure_frames(&self, now: bool) -> bool {
        let clock = self.shared.borrow().now;
        let Some((frames, own)) = self.st.borrow().frame.clone() else {
            return false;
        };
        let children = frames.borrow().all_children(own);
        if children.is_empty() {
            return false;
        }
        {
            let mut st = self.st.borrow_mut();
            let (changes, at) = st.frames_measured.unwrap_or((u64::MAX, f64::MIN));
            if changes == st.mutations || (!now && clock - at < MEASURE_EVERY_MS) {
                return false;
            }
            st.frames_measured = Some((st.mutations, clock));
        }
        let layout = {
            let _c = crate::realm::cause("iframe");
            self.layout()
        };
        let mut any = false;
        for c in children {
            let mut f = frames.borrow_mut();
            let Some(e) = f.entries.get_mut(c as usize) else {
                continue;
            };
            let Some(owner) = e.owner else { continue };
            let window = layout.frame_window(owner);
            if e.window.replace(window) == Some(window) {
                continue;
            }
            any = true;
            let mut sh = self.shared.borrow_mut();
            let Some(realm) = e.realm.filter(|_| e.engine == sh.engine) else {
                continue;
            };
            let Some(child) = sh.realms.get(realm).and_then(|r| r.upgrade()) else {
                continue;
            };
            sh.render_due.insert(realm);
            drop((f, sh));
            child.set_window(window);
        }
        any
    }
}

/// Fires `resize` at the window if its size changed since the last time.
pub(crate) fn deliver_resize(cx: &mut Cx<'_, '_, '_>) -> bool {
    {
        let mut st = cx.st();
        let now = st.viewport;
        match &mut st.window_seen {
            Some(seen) if *seen != now => *seen = now,
            _ => return false,
        }
    }
    let _ = crate::dom::event_target::fire(cx, Target::Window, "resize", false, false);
    true
}

/// Gives the `<iframe>`s scripts inserted their `about:blank` documents (if no script asked
/// for one yet) and fires `load` at them, after the task; `true` if any was handled.
pub(crate) fn deliver_blank_frames(cx: &mut Cx<'_, '_, '_>) -> bool {
    let me = cx.realm.id;
    let mine: Vec<NodeId> = {
        let mut sh = cx.realm.shared.borrow_mut();
        let (mine, rest): (Vec<_>, Vec<_>) = sh.blank_frames.drain(..).partition(|(r, _)| *r == me);
        sh.blank_frames = rest;
        mine.into_iter().map(|(_, n)| n).collect()
    };
    let mut any = false;
    for owner in mine {
        if blank(&cx.dom(), owner) && blank_frame(cx, owner).is_some() {
            any = true;
            let _ = crate::dom::event_target::fire(cx, Target::Node(owner), "load", false, false);
        }
    }
    any
}

/// The wrapper of `obj` in another realm of this engine (its main world).
fn in_realm<'s>(
    cx: &mut Cx<'_, 's, '_>,
    realm: Rc<Realm>,
    obj: Obj,
) -> Option<v8::Local<'s, v8::Object>> {
    let kept = enter(cx, realm, |other| {
        let o = other.wrap(obj);
        v8::Global::new(other.scope, o)
    })?;
    Some(v8::Local::new(cx.scope, &kept))
}

/// Runs `f` in another realm of this engine (its main world).
pub(crate) fn enter<T>(
    cx: &mut Cx<'_, '_, '_>,
    realm: Rc<Realm>,
    f: impl FnOnce(&mut Cx<'_, '_, '_>) -> T,
) -> Option<T> {
    let ctx = realm.worlds.borrow().first().map(|w| w.context.clone())?;
    let context = v8::Local::new(cx.scope, &ctx);
    let scope = &mut v8::ContextScope::new(cx.scope, context);
    Some(f(&mut Cx {
        scope,
        realm,
        world: 0,
    }))
}

/// An object of another realm of this engine, as that realm wraps it.
pub(crate) fn wrap_foreign<'s>(
    cx: &mut Cx<'_, 's, '_>,
    realm: u32,
    obj: Obj,
) -> v8::Local<'s, v8::Object> {
    foreign(cx, realm)
        .ok()
        .and_then(|r| in_realm(cx, r, obj))
        .unwrap_or_else(|| v8::Object::new(cx.scope))
}

/// Another realm of this engine.
pub(crate) fn foreign(cx: &Cx<'_, '_, '_>, realm: u32) -> crate::cv::R<Rc<Realm>> {
    let realms = &cx.realm.shared.borrow().realms;
    realms
        .get(realm as usize)
        .and_then(std::rc::Weak::upgrade)
        .ok_or_else(|| crate::cv::Error::dom("NotSupportedError", crate::cv::FOREIGN))
}

/// The window `o` of another document, as an argument.
pub(crate) fn window_arg(cx: &mut Cx<'_, '_, '_>, o: v8::Local<'_, v8::Object>) -> Option<Obj> {
    let (frames, _) = frame_of(cx);
    let context = match crate::realm::of_global(cx.scope, o) {
        Some(realm) => {
            let engine = cx.realm.shared.borrow().engine;
            let at = (frames.borrow().entries.iter())
                .position(|e| e.engine == engine && e.realm == Some(realm))?;
            u32::try_from(at).ok()?
        }
        None => holder_context(cx.scope, o)?,
    };
    let known = wrap(cx, context, Part::Window);
    known
        .strict_equals(o.into())
        .then_some(Obj::Frame(context, Part::Window))
}

/// What `Obj::Frame` stands for, as this realm and world see it.
pub(crate) fn wrap<'s>(
    cx: &mut Cx<'_, 's, '_>,
    context: u32,
    part: Part,
) -> v8::Local<'s, v8::Object> {
    let (frames, own) = frame_of(cx);
    let found = match part {
        Part::Window => Some(window(cx, &frames, own, context)),
        Part::Document => {
            let realm = local_realm(cx, &frames.borrow(), context);
            realm.and_then(|r| {
                let root = r.dom.borrow().root();
                in_realm(cx, r, Obj::Node(root))
            })
        }
        Part::Owner => {
            let (parent, owner) = {
                let f = frames.borrow();
                let e = f.entries.get(context as usize);
                (e.and_then(|e| e.parent), e.and_then(|e| e.owner))
            };
            let realm = parent.and_then(|p| local_realm(cx, &frames.borrow(), p));
            realm
                .zip(owner)
                .and_then(|(r, n)| in_realm(cx, r, Obj::Node(n)))
        }
    };
    found.unwrap_or_else(|| v8::Object::new(cx.scope))
}

/// A window: this one, another realm's of this engine, or a remote window.
fn window<'s>(
    cx: &mut Cx<'_, 's, '_>,
    frames: &Rc<RefCell<Frames>>,
    own: u32,
    context: u32,
) -> v8::Local<'s, v8::Object> {
    if context == own {
        return cx.scope.get_current_context().global(cx.scope);
    }
    let local = local_realm(cx, &frames.borrow(), context);
    if let Some(r) = local
        && let Some(ctx) = r.worlds.borrow().first().map(|w| w.context.clone())
    {
        let context = v8::Local::new(cx.scope, &ctx);
        return context.global(cx.scope);
    }
    remote(cx, context)
}

/// The cached object of a remote window (`member` `""`) or one of its members.
fn cached<'s>(
    cx: &mut Cx<'_, 's, '_>,
    context: u32,
    member: &'static str,
    make: impl FnOnce(&mut Cx<'_, 's, '_>) -> v8::Local<'s, v8::Object>,
) -> v8::Local<'s, v8::Object> {
    let key = (cx.world, context, member);
    let hit = cx.st().remote.get(&key).cloned();
    if let Some(g) = hit {
        return v8::Local::new(cx.scope, &g);
    }
    let o = make(cx);
    let g = v8::Global::new(cx.scope, o);
    cx.st().remote.insert(key, g);
    o
}

/// A remote window: a null-prototype object whose properties are intercepted.
fn remote<'s>(cx: &mut Cx<'_, 's, '_>, context: u32) -> v8::Local<'s, v8::Object> {
    cached(cx, context, "", |cx| {
        let t = v8::ObjectTemplate::new(cx.scope);
        t.set_internal_field_count(1);
        t.set_named_property_handler(
            v8::NamedPropertyHandlerConfiguration::new()
                .getter(remote_get)
                .setter(remote_set)
                .deleter(remote_delete)
                .definer(remote_define),
        );
        t.set_indexed_property_handler(
            v8::IndexedPropertyHandlerConfiguration::new()
                .getter(remote_index)
                .setter(remote_index_set)
                .deleter(remote_index_delete)
                .definer(remote_index_define),
        );
        holder_object(cx, &t, context)
    })
}

fn holder_object<'s>(
    cx: &mut Cx<'_, 's, '_>,
    t: &v8::Local<'_, v8::ObjectTemplate>,
    context: u32,
) -> v8::Local<'s, v8::Object> {
    let o = t
        .new_instance(cx.scope)
        .unwrap_or_else(|| v8::Object::new(cx.scope));
    let id = v8::Integer::new_from_unsigned(cx.scope, context);
    o.set_internal_field(0, id.into());
    let null = v8::null(cx.scope);
    o.set_prototype(cx.scope, null.into());
    o
}

/// The context a remote window (or its `location`) stands for, if `o` is one of this realm's.
pub(crate) fn remote_context(cx: &mut Cx<'_, '_, '_>, o: v8::Local<'_, v8::Object>) -> Option<u32> {
    let entries: Vec<(u32, v8::Global<v8::Object>)> = cx
        .st()
        .remote
        .iter()
        .filter(|((w, _, m), _)| *w == cx.world && m.is_empty())
        .map(|((_, c, _), g)| (*c, g.clone()))
        .collect();
    entries
        .into_iter()
        .find(|(_, g)| v8::Local::new(cx.scope, g).strict_equals(o.into()))
        .map(|(c, _)| c)
}

/// The context id in a remote object's internal field.
fn holder_context(
    scope: &mut v8::PinScope<'_, '_>,
    holder: v8::Local<'_, v8::Object>,
) -> Option<u32> {
    if holder.internal_field_count() < 1 {
        return None;
    }
    let d = holder.get_internal_field(scope, 0)?;
    let v = v8::Local::<v8::Value>::try_from(d).ok()?;
    v.uint32_value(scope)
}

/// Runs `f` in the accessing realm.
fn with_realm<T>(
    scope: &mut v8::PinScope<'_, '_>,
    f: impl FnOnce(&mut Cx<'_, '_, '_>) -> T,
) -> Option<T> {
    let (realm, world) = crate::realm::current(scope)?;
    let mut cx = Cx {
        scope,
        realm,
        world,
    };
    Some(f(&mut cx))
}

fn security_error(cx: &mut Cx<'_, '_, '_>) {
    let origin = cx.st().origin.clone();
    cv::throw(
        cx,
        Error::dom(
            "SecurityError",
            format!(
                "Blocked a frame with origin \"{origin}\" from accessing a cross-origin frame."
            ),
        ),
    );
}

fn key_name(scope: &mut v8::PinScope<'_, '_>, key: v8::Local<'_, v8::Name>) -> Option<String> {
    (!key.is_symbol()).then(|| key.to_rust_string_lossy(scope))
}

fn remote_get<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    key: v8::Local<'s, v8::Name>,
    args: v8::PropertyCallbackArguments<'s>,
    mut rv: v8::ReturnValue<v8::Value>,
) -> v8::Intercepted {
    // Symbols (`@@toStringTag`, `@@hasInstance`, …) read as undefined: the prototype is null.
    let Some(name) = key_name(scope, key) else {
        return v8::Intercepted::kNo;
    };
    // `then` reads as undefined, so a remote window can resolve a promise.
    if name == "then" {
        return v8::Intercepted::kNo;
    }
    let holder = args.holder();
    let Some(context) = holder_context(scope, holder) else {
        return v8::Intercepted::kNo;
    };
    with_realm(scope, |cx| {
        let v: v8::Local<'_, v8::Value> = match name.as_str() {
            "window" | "self" | "frames" => holder.into(),
            "length" => {
                let (frames, _) = frame_of(cx);
                let n = frames.borrow().children(context).len();
                v8::Integer::new_from_unsigned(cx.scope, u32::try_from(n).unwrap_or(0)).into()
            }
            "top" | "parent" => {
                let (frames, _) = frame_of(cx);
                let target = {
                    let f = frames.borrow();
                    if name == "top" {
                        f.top(context)
                    } else {
                        f.entries
                            .get(context as usize)
                            .and_then(|e| e.parent)
                            .unwrap_or(context)
                    }
                };
                wrap(cx, target, Part::Window).into()
            }
            "opener" => match outside(cx, context) {
                Some((w, id)) if w.borrow().opener(id) == own_window(cx) => {
                    wrap(cx, 0, Part::Window).into()
                }
                _ => v8::null(cx.scope).into(),
            },
            "closed" => {
                let closed = outside(cx, context).is_some_and(|(w, id)| w.borrow().closed(id));
                v8::Boolean::new(cx.scope, closed).into()
            }
            "postMessage" => member_fn(cx, context, "postMessage", remote_post).into(),
            "close" => member_fn(cx, context, "close", remote_close).into(),
            "focus" => member_fn(cx, context, "focus", remote_noop).into(),
            "blur" => member_fn(cx, context, "blur", remote_noop).into(),
            "location" => remote_location(cx, context).into(),
            // A child frame by name (its window, whatever its origin).
            _ => match named_child(cx, context, &name) {
                Some(child) => wrap(cx, child, Part::Window).into(),
                None => {
                    security_error(cx);
                    return;
                }
            },
        };
        rv.set(v8::Local::new(&*cx.scope, v));
    });
    v8::Intercepted::kYes
}

fn remote_set<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    key: v8::Local<'s, v8::Name>,
    value: v8::Local<'s, v8::Value>,
    args: v8::PropertyCallbackArguments<'s>,
    _rv: v8::ReturnValue<v8::Boolean>,
) -> v8::Intercepted {
    let name = key_name(scope, key);
    let context = holder_context(scope, args.holder());
    with_realm(scope, |cx| {
        if name.as_deref() == Some("location") {
            send(cx, context, value, false);
        } else {
            security_error(cx);
        }
    });
    v8::Intercepted::kYes
}

fn remote_delete<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    _key: v8::Local<'s, v8::Name>,
    _args: v8::PropertyCallbackArguments<'s>,
    _rv: v8::ReturnValue<v8::Boolean>,
) -> v8::Intercepted {
    with_realm(scope, security_error);
    v8::Intercepted::kYes
}

fn remote_define<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    _key: v8::Local<'s, v8::Name>,
    _desc: &v8::PropertyDescriptor,
    _args: v8::PropertyCallbackArguments<'s>,
    _rv: v8::ReturnValue<v8::Boolean>,
) -> v8::Intercepted {
    with_realm(scope, security_error);
    v8::Intercepted::kYes
}

fn remote_index<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    index: u32,
    args: v8::PropertyCallbackArguments<'s>,
    mut rv: v8::ReturnValue<v8::Value>,
) -> v8::Intercepted {
    let Some(context) = holder_context(scope, args.holder()) else {
        return v8::Intercepted::kNo;
    };
    let found = with_realm(scope, |cx| {
        let (frames, _) = frame_of(cx);
        let child = frames
            .borrow()
            .children(context)
            .get(index as usize)
            .copied()?;
        let w = wrap(cx, child, Part::Window);
        rv.set(v8::Local::new(&*cx.scope, w).into());
        Some(())
    })
    .flatten();
    if found.is_some() {
        v8::Intercepted::kYes
    } else {
        v8::Intercepted::kNo
    }
}

fn remote_index_set<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    _index: u32,
    _value: v8::Local<'s, v8::Value>,
    _args: v8::PropertyCallbackArguments<'s>,
    _rv: v8::ReturnValue<v8::Boolean>,
) -> v8::Intercepted {
    with_realm(scope, security_error);
    v8::Intercepted::kYes
}

fn remote_index_delete<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    _index: u32,
    _args: v8::PropertyCallbackArguments<'s>,
    _rv: v8::ReturnValue<v8::Boolean>,
) -> v8::Intercepted {
    with_realm(scope, security_error);
    v8::Intercepted::kYes
}

fn remote_index_define<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    _index: u32,
    _desc: &v8::PropertyDescriptor,
    _args: v8::PropertyCallbackArguments<'s>,
    _rv: v8::ReturnValue<v8::Boolean>,
) -> v8::Intercepted {
    with_realm(scope, security_error);
    v8::Intercepted::kYes
}

/// A remote window's `location`: `href` and `replace` exist; writing either sends the window
/// there ([`go`]); reading is a cross-origin access.
fn remote_location<'s>(cx: &mut Cx<'_, 's, '_>, context: u32) -> v8::Local<'s, v8::Object> {
    cached(cx, context, "location", |cx| {
        let t = v8::ObjectTemplate::new(cx.scope);
        t.set_internal_field_count(1);
        t.set_named_property_handler(
            v8::NamedPropertyHandlerConfiguration::new()
                .getter(location_get)
                .setter(location_set)
                .deleter(remote_delete)
                .definer(remote_define),
        );
        holder_object(cx, &t, context)
    })
}

fn location_get<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    key: v8::Local<'s, v8::Name>,
    args: v8::PropertyCallbackArguments<'s>,
    mut rv: v8::ReturnValue<v8::Value>,
) -> v8::Intercepted {
    let Some(name) = key_name(scope, key) else {
        return v8::Intercepted::kNo;
    };
    if name == "then" {
        return v8::Intercepted::kNo;
    }
    let Some(context) = holder_context(scope, args.holder()) else {
        return v8::Intercepted::kNo;
    };
    with_realm(scope, |cx| {
        if name == "replace" {
            let f = member_fn(cx, context, "location.replace", location_replace);
            rv.set(v8::Local::new(&*cx.scope, f).into());
        } else if let Some(url) = same_origin_url(cx, context) {
            // A window of another tab with this origin: its address reads as usual, so a page
            // can wait for the window it opened to come back.
            match name.as_str() {
                "reload" => {
                    let f = member_fn(cx, context, "location.reload", location_reload);
                    rv.set(v8::Local::new(&*cx.scope, f).into());
                }
                "href" | "origin" | "protocol" | "host" | "hostname" | "port" | "pathname"
                | "search" | "hash" => {
                    let part =
                        crate::dom::html::url_part(url::Url::parse(&url).ok().as_ref(), &name);
                    if let Some(s) = v8::String::new(cx.scope, &part) {
                        rv.set(v8::Local::new(&*cx.scope, s).into());
                    }
                }
                _ => security_error(cx),
            }
        } else {
            security_error(cx);
        }
    });
    v8::Intercepted::kYes
}

fn location_set<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    key: v8::Local<'s, v8::Name>,
    value: v8::Local<'s, v8::Value>,
    args: v8::PropertyCallbackArguments<'s>,
    _rv: v8::ReturnValue<v8::Boolean>,
) -> v8::Intercepted {
    let name = key_name(scope, key);
    let context = holder_context(scope, args.holder());
    with_realm(scope, |cx| {
        if name.as_deref() == Some("href") {
            send(cx, context, value, false);
        } else {
            security_error(cx);
        }
    });
    v8::Intercepted::kYes
}

fn location_replace(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments<'_>,
    _rv: v8::ReturnValue<v8::Value>,
) {
    let context = args.data().uint32_value(scope);
    let value = args.get(0);
    with_realm(scope, |cx| send(cx, context, value, true));
}

fn location_reload(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments<'_>,
    _rv: v8::ReturnValue<v8::Value>,
) {
    let context = args.data().uint32_value(scope);
    with_realm(scope, |cx| {
        if let Some((windows, id)) = context.and_then(|c| outside(cx, c))
            && same_origin_url(cx, context.unwrap_or_default()).is_some()
        {
            let client = cx.st().client.clone();
            let request = None;
            windows.borrow_mut().send(id, Sent { client, request });
        }
    });
}

/// `close()` on the window of another tab.
fn remote_close(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments<'_>,
    _rv: v8::ReturnValue<v8::Value>,
) {
    let context = args.data().uint32_value(scope);
    with_realm(scope, |cx| {
        if let Some((windows, id)) = context.and_then(|c| outside(cx, c)) {
            windows.borrow_mut().close_by_script(id);
        }
    });
}

/// The window of another tab that `context` stands for.
fn outside(cx: &mut Cx<'_, '_, '_>, context: u32) -> Option<(Rc<RefCell<Windows>>, u32)> {
    let frames = frame_of(cx).0;
    let f = frames.borrow();
    f.outside_of(context)
}

/// The session's windows and the number of this page's (none for a page outside a tab).
pub(crate) fn own_place(cx: &Cx<'_, '_, '_>) -> Option<(Rc<RefCell<Windows>>, u32)> {
    frame_of(cx).0.borrow().windows.clone()
}

/// The session's number of this page's window.
fn own_window(cx: &Cx<'_, '_, '_>) -> Option<u32> {
    Some(own_place(cx)?.1)
}

/// The address of another tab's page, if its origin is this document's.
fn same_origin_url(cx: &mut Cx<'_, '_, '_>, context: u32) -> Option<String> {
    let (windows, id) = outside(cx, context)?;
    let own = cx.st().origin.clone();
    let w = windows.borrow();
    let (origin, url) = w.page(id)?;
    (own != "null" && origin == own).then(|| url.to_string())
}

/// A write to a remote window's `location`: the window is sent there as this document's
/// navigation.
fn send(
    cx: &mut Cx<'_, '_, '_>,
    context: Option<u32>,
    value: v8::Local<'_, v8::Value>,
    replace: bool,
) {
    let (Some(context), Ok(url)) = (context, cv::string(cx, value)) else {
        return;
    };
    let Some(url) = crate::dom::resolve_url(cx, &url) else {
        cv::throw(
            cx,
            Error::dom("SyntaxError", format!("'{url}' is not a valid URL.")),
        );
        return;
    };
    go(cx, context, crate::NavRequest::get(url, replace));
}

/// Opens a window in a new tab, for the first request within a user activation; returns its
/// context. Every request is reported.
pub(crate) fn open_window(
    cx: &mut Cx<'_, '_, '_>,
    mut request: crate::NavRequest,
    name: &str,
    opener: bool,
) -> Option<u32> {
    if cx.st().leaving {
        return None;
    }
    request.object = object(cx, &request.url);
    request.activated = by_user(cx);
    let frames = frame_of(cx).0;
    let now = {
        let sh = cx.realm.shared.borrow();
        sh.now - sh.origin
    };
    let client = cx.st().client.clone();
    let mut st = cx.st();
    let mut f = frames.borrow_mut();
    let windows = f.windows.clone();
    // A sandboxed document would hand its limits to the window: that one is reported only.
    let opens = f.popup.is_none()
        && st.client.sandbox.is_none()
        && !st.history.opened_window
        && st.history.activated(now);
    let Some((windows, own)) = windows.filter(|_| opens) else {
        if request.url != "about:blank" {
            st.push_popup(request.url.clone());
        }
        return None;
    };
    // The window that opens is the first one reported.
    st.popups.insert(0, request.url.clone());
    st.history.opened_window = true;
    let window = windows.borrow_mut().add(opener.then_some(own), name, true);
    if opener {
        windows.borrow_mut().copy_session(own, window);
    }
    f.popup = Some(Popup {
        window,
        client,
        request,
    });
    Some(f.outside(window))
}

/// A member function of a remote window, made once per (world, window, member).
fn member_fn<'s>(
    cx: &mut Cx<'_, 's, '_>,
    context: u32,
    member: &'static str,
    callback: impl v8::MapFnTo<v8::FunctionCallback>,
) -> v8::Local<'s, v8::Object> {
    cached(cx, context, member, |cx| {
        let data = v8::Integer::new_from_unsigned(cx.scope, context);
        v8::Function::builder(callback)
            .data(data.into())
            .build(cx.scope)
            .map_or_else(|| v8::Object::new(cx.scope), Into::into)
    })
}

fn remote_noop(
    _scope: &mut v8::PinScope<'_, '_>,
    _args: v8::FunctionCallbackArguments<'_>,
    _rv: v8::ReturnValue<v8::Value>,
) {
}

/// `postMessage(message, targetOrigin | {targetOrigin}, transfer)` on a remote window.
fn remote_post(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments<'_>,
    _rv: v8::ReturnValue<v8::Value>,
) {
    let Some(to) = args.data().uint32_value(scope) else {
        return;
    };
    with_realm(scope, |cx| {
        let r = (|| {
            let (message, target, transfer) = post_args(cx, &args)?;
            post(cx, to, &message, &target, transfer)
        })();
        if let Err(e) = r {
            cv::throw(cx, e);
        }
    });
}

/// `postMessage(message, targetOrigin, transfer)` or `postMessage(message, options)`: the
/// message, target origin (`/` when left out) and transfer list. An object second argument
/// (an array too) is the options dictionary, as WebIDL overload resolution picks it.
fn post_args(
    cx: &mut Cx<'_, '_, '_>,
    args: &v8::FunctionCallbackArguments<'_>,
) -> R<(Value, String, Vec<Value>)> {
    if args.length() < 1 {
        return Err(Error::args("Window.postMessage", 0));
    }
    let message = cx.keep(args.get(0));
    let second = args.get(1);
    let (target, transfer) = if second.is_object() && !second.is_string() {
        let o = cv::object(cx, second, "WindowPostMessageOptions")?;
        let target = cv::get(cx, o, "targetOrigin")?;
        let target = if target.is_undefined() {
            "/".to_string()
        } else {
            cv::string(cx, target)?
        };
        let transfer = cv::get(cx, o, "transfer")?;
        (target, transfer)
    } else if second.is_null_or_undefined() {
        ("/".to_string(), args.get(2))
    } else {
        (cv::string(cx, second)?, args.get(2))
    };
    let transfer = if transfer.is_null_or_undefined() {
        Vec::new()
    } else {
        cv::seq(cx, transfer, |cx, v| Ok(cv::value(cx, v)))?
    };
    Ok((message, target, transfer))
}

/// `postMessage` on this realm's own window (either overload): a message to this document.
pub(crate) fn window_post_any(
    scope: &mut v8::PinScope,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    cv::call(scope, &args, &mut rv, |cx, args| {
        let (message, target, transfer) = post_args(cx, args)?;
        let own = frame_of(cx).1;
        post(cx, own, &message, &target, transfer)?;
        cx.ret(())
    });
}

/// Queues a message from this document to context `to`; `MessagePort`s in `transfer` move
/// with it.
pub(crate) fn post(
    cx: &mut Cx<'_, '_, '_>,
    to: u32,
    message: &Value,
    target_origin: &str,
    transfer: Vec<Value>,
) -> R<()> {
    let (frames, own) = frame_of(cx);
    // The sender is the realm whose script calls (another realm of this engine when a script
    // posts through a frame's window), as browsers take the incumbent realm.
    let caller = crate::realm::entered(cx.scope)
        .filter(|r| !Rc::ptr_eq(r, &cx.realm) && Rc::ptr_eq(&r.shared, &cx.realm.shared));
    let (own, origin) = match caller.and_then(|r| {
        let st = r.st.borrow();
        st.frame
            .as_ref()
            .filter(|(f, _)| Rc::ptr_eq(f, &frames))
            .map(|(_, c)| (*c, st.origin.clone()))
    }) {
        Some(sender) => sender,
        None => (own, cx.st().origin.clone()),
    };
    let target = match target_origin {
        "*" => None,
        "/" => Some(origin.clone()),
        s => match url::Url::parse(s) {
            Ok(u) => Some(u.origin().ascii_serialization()),
            Err(_) => {
                return Err(Error::dom(
                    "SyntaxError",
                    format!("Invalid target origin '{s}' in a call to 'postMessage'."),
                ));
            }
        },
    };
    let other = outside(cx, to);
    if other.is_some() && !transfer.is_empty() {
        return Err(Error::dom(
            "DataCloneError",
            "nothing can be transferred to a window in another tab",
        ));
    }
    let (ports, rest) = crate::dom::basics::take_ports(cx, transfer, None)?;
    let data = crate::dom::session::serialize_transfer(cx, message, &rest)?;
    if data.len() > crate::dom::session::MAX_STATE {
        return Err(Error::dom(
            "DataCloneError",
            "the message is larger than 16 MiB",
        ));
    }
    if let Some((windows, id)) = other {
        let sent = own_window(cx).is_none_or(|from| {
            windows.borrow_mut().post(Letter {
                from,
                to: id,
                origin,
                target_origin: target,
                data,
            })
        });
        if !sent {
            mail_full(cx, "postMessage");
        }
        return Ok(());
    }
    let queued = frames.borrow_mut().enqueue(Message {
        sent: sent(cx),
        from: own,
        to,
        origin,
        target_origin: target,
        data,
        ports,
        kind: Kind::Post,
    });
    if queued == Err(true) {
        mail_full(cx, "postMessage");
    }
    Ok(())
}

/// The stamp of a message sent now.
pub(crate) fn sent(cx: &Cx<'_, '_, '_>) -> (u64, crate::realm::Due) {
    let mut sh = cx.realm.shared.borrow_mut();
    (sh.engine, sh.stamp(0.0))
}

/// Reports a full mailbox.
pub(crate) fn mail_full(cx: &Cx<'_, '_, '_>, what: &str) {
    mail_full_at(cx, what, MAX_MAIL);
}

/// Reports a mailbox where `most` messages wait: once, however many a page still sends.
pub(crate) fn mail_full_at(cx: &Cx<'_, '_, '_>, what: &str, most: usize) {
    let text = format!("{what}: {most} messages are already waiting; further messages are dropped");
    let mut sh = cx.realm.shared.borrow_mut();
    if sh.errors.iter().all(|e| e.message != text) {
        sh.error(crate::PageErrorKind::Exception, text, what);
    }
}

impl crate::Engine {
    /// Puts the messages waiting for this engine's documents in its task queue: its own where
    /// they were sent, another engine's behind what is due now (each has its own clock).
    pub(crate) fn collect_mail(&mut self) {
        let Some(frames) = self.frame_tree() else {
            return;
        };
        if frames.borrow().mailbox.is_empty() {
            return;
        }
        let id = self.id();
        let mine = frames.borrow_mut().take_for(id);
        let mut sh = self.shared.borrow_mut();
        for m in mine {
            let (from, due) = m.sent;
            let due = if from == id { due } else { sh.stamp(0.0) };
            sh.mail.insert(due, crate::realm::Mail::Frame(m));
        }
    }

    /// Delivers a message to one of the engine's documents as a `message` event; dropped when
    /// the target's origin does not match.
    pub(crate) fn frame_mail(&mut self, m: &Message) {
        let Some(frames) = self.frame_tree() else {
            return;
        };
        if let Kind::Cast { key, cast } = &m.kind {
            crate::dom::broadcast::here(&self.shared, key, cast, None);
            return;
        }
        let target = {
            let f = frames.borrow();
            match m.kind {
                // A port's realm (a worker's too); one that moved on is sent after it.
                Kind::Port { port } => f
                    .ports
                    .get(port as usize)
                    .and_then(|l| l.home)
                    .filter(|h| h.0 == m.to)
                    .map(|h| h.1)
                    .or_else(|| f.entries.get(m.to as usize).and_then(|e| e.realm)),
                _ => f.entries.get(m.to as usize).and_then(|e| {
                    let matches = m.target_origin.as_ref().is_none_or(|t| *t == e.origin);
                    e.realm.filter(|_| matches)
                }),
            }
        };
        let Some(realm) = target else { return };
        let (_, fired) = self.guarded(|e| {
            e.with_cx(realm, |cx| deliver(cx, m));
        });
        self.terminated(fired, "message");
    }
}

/// Delivers one message to this document: a `message` event, or WebMCP's tool mail.
fn deliver(cx: &mut Cx<'_, '_, '_>, m: &Message) {
    if let Kind::Port { port } = m.kind {
        crate::dom::basics::port_arrived(cx, port, m.data.clone(), m.ports.clone());
        return;
    }
    if m.kind != Kind::Post {
        crate::dom::webmcp::deliver(cx, m);
        return;
    }
    let Ok(data) = crate::dom::session::deserialize(cx, &m.data) else {
        return;
    };
    let ports = crate::dom::basics::adopt_ports(cx, &m.ports);
    let own = frame_of(cx).1;
    let source = if m.from == own {
        Obj::Window
    } else {
        Obj::Frame(m.from, Part::Window)
    };
    let time = {
        let sh = cx.realm.shared.borrow();
        sh.now - sh.origin
    };
    let ev = EventData {
        ty: "message".into(),
        initialized: true,
        trusted: true,
        time,
        detail: Some(data),
        message: Some(Box::new((m.origin.clone(), String::new(), Some(source)))),
        ports,
        ..EventData::default()
    };
    let e = cx.alloc(Iface::MessageEvent, Slot::Event(Box::new(ev)));
    let _ = crate::dom::event_target::dispatch(cx, Target::Window, e);
}

/// The window's members that cross frames.
pub(crate) mod window {
    use super::*;

    pub fn top(cx: &mut Cx<'_, '_, '_>) -> Obj {
        let (frames, own) = frame_of(cx);
        let top = frames.borrow().top(own);
        if top == own {
            Obj::Window
        } else {
            Obj::Frame(top, Part::Window)
        }
    }

    /// `window.opener`: the window whose script opened this tab.
    pub fn opener(cx: &mut Cx<'_, '_, '_>) -> Option<Obj> {
        let (frames, own) = frame_of(cx);
        let mut f = frames.borrow_mut();
        let (windows, id) = f.windows.clone().filter(|_| own == 0)?;
        let opener = windows.borrow().opener(id)?;
        Some(Obj::Frame(f.outside(opener), Part::Window))
    }

    /// `window.closed`.
    pub fn closed(cx: &mut Cx<'_, '_, '_>) -> bool {
        let (frames, own) = frame_of(cx);
        let f = frames.borrow();
        own == 0
            && f.windows
                .as_ref()
                .is_some_and(|(w, id)| w.borrow().gone(*id))
    }

    /// `window.close()`: closes the tab, if a script opened it.
    pub fn close(cx: &mut Cx<'_, '_, '_>) {
        let (frames, own) = frame_of(cx);
        let f = frames.borrow();
        if let Some((w, id)) = f.windows.as_ref().filter(|_| own == 0) {
            w.borrow_mut().close_by_script(*id);
        }
    }

    /// The open window named `name` that this page opened.
    pub fn opened(cx: &mut Cx<'_, '_, '_>, name: &str) -> Option<u32> {
        let frames = frame_of(cx).0;
        let mut f = frames.borrow_mut();
        let (windows, own) = f.windows.clone()?;
        let id = windows.borrow().named(own, name)?;
        Some(f.outside(id))
    }

    /// Sends the window of another tab to `url`.
    pub fn go(cx: &mut Cx<'_, '_, '_>, context: u32, mut request: crate::NavRequest) {
        if !cx.st().leaving
            && let Some((windows, id)) = outside(cx, context)
        {
            let client = cx.st().client.clone();
            request.object = super::object(cx, &request.url);
            request.activated = super::by_user(cx);
            let request = Some(request);
            windows.borrow_mut().send(id, Sent { client, request });
        }
    }

    pub fn parent(cx: &mut Cx<'_, '_, '_>) -> Obj {
        let (frames, own) = frame_of(cx);
        let parent = frames
            .borrow()
            .entries
            .get(own as usize)
            .and_then(|e| e.parent);
        match parent {
            Some(p) => Obj::Frame(p, Part::Window),
            None => Obj::Window,
        }
    }

    /// The loaded child frames, if the document is in a tree.
    pub fn children(cx: &mut Cx<'_, '_, '_>) -> Option<Vec<u32>> {
        let (frames, own) = cx.st().frame.clone()?;
        // The frame of an `<iframe>` is there as soon as the element is.
        let owners: Vec<NodeId> = {
            let dom = cx.dom();
            let nodes = dom.traverse(dom.root()).filter_map(|e| match e {
                pageon_dom::Edge::Enter(id) => Some(id),
                pageon_dom::Edge::Leave(_) => None,
            });
            nodes
                .filter(|&id| dom.get(id).is_some_and(|n| n.is_html("iframe")))
                .collect()
        };
        for &owner in &owners {
            blank_frame(cx, owner);
        }
        let f = frames.borrow();
        let mut found = f.children(own);
        found.sort_by_key(|&c| {
            let owner = f.entries[c as usize].owner;
            owners.iter().position(|&o| Some(o) == owner)
        });
        Some(found)
    }

    pub fn frame_element(cx: &mut Cx<'_, '_, '_>) -> Option<Obj> {
        let (frames, own) = frame_of(cx);
        let parent = frames.borrow().entries.get(own as usize)?.parent?;
        local_realm(cx, &frames.borrow(), parent)?;
        Some(Obj::Frame(own, Part::Owner))
    }

    /// `window[name]` for a child frame named `name`: sets `rv` to its window.
    pub(crate) fn named(
        cx: &mut Cx<'_, '_, '_>,
        name: &str,
        rv: &mut v8::ReturnValue<v8::Value>,
    ) -> bool {
        let own = frame_of(cx).1;
        let Some(child) = named_child(cx, own, name) else {
            return false;
        };
        let w = wrap(cx, child, Part::Window);
        rv.set(v8::Local::new(&*cx.scope, w).into());
        true
    }

    /// `window[i]`.
    pub fn indexed<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        index: u32,
        args: v8::PropertyCallbackArguments<'s>,
        mut rv: v8::ReturnValue<v8::Value>,
    ) -> v8::Intercepted {
        let found = crate::dom::hooks::in_context_of(scope, args.holder(), |cx| {
            let child = children(cx)?.get(index as usize).copied()?;
            let w = wrap(cx, child, Part::Window);
            rv.set(v8::Local::new(&*cx.scope, w).into());
            Some(())
        });
        if found.is_some() {
            v8::Intercepted::kYes
        } else {
            v8::Intercepted::kNo
        }
    }
}

/// `HTMLIFrameElement`: the frame's window and, within an engine, its document.
#[allow(missing_docs)]
pub mod htmli_frame_element {
    use super::*;

    pub fn get_content_window(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        let node = this.node()?;
        Ok(child_of_owner(cx, node)
            .or_else(|| blank_frame(cx, node))
            .map(|c| Obj::Frame(c, Part::Window)))
    }

    pub fn get_content_document(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        let node = this.node()?;
        let Some(child) = child_of_owner(cx, node).or_else(|| blank_frame(cx, node)) else {
            return Ok(None);
        };
        let (frames, _) = frame_of(cx);
        let reachable = local_realm(cx, &frames.borrow(), child).is_some();
        Ok(reachable.then_some(Obj::Frame(child, Part::Document)))
    }
}

/// `MessageEvent`: what `postMessage` delivers.
#[allow(missing_docs)]
pub mod message_event {
    use super::*;

    pub fn constructor(cx: &mut Cx<'_, '_, '_>, ty: String, init: MessageEventInit) -> R<Obj> {
        let source = match &init.source {
            Some(v) => {
                let v = cx.local(v);
                let global = cx.scope.get_current_context().global(cx.scope);
                if v.strict_equals(global.into()) {
                    Some(Obj::Window)
                } else if let Ok(o) = v8::Local::<v8::Object>::try_from(v)
                    && let Some(c) = remote_context(cx, o)
                {
                    Some(Obj::Frame(c, Part::Window))
                } else if v.is_null_or_undefined() {
                    None
                } else {
                    return Err(Error::Type(
                        "Failed to construct 'MessageEvent': The provided value is not a window."
                            .into(),
                    ));
                }
            }
            None => None,
        };
        let time = {
            let sh = cx.realm.shared.borrow();
            sh.now - sh.origin
        };
        let data = EventData {
            ty,
            bubbles: init.bubbles,
            cancelable: init.cancelable,
            composed: init.composed,
            initialized: true,
            time,
            detail: init.data,
            message: Some(Box::new((init.origin, init.last_event_id, source))),
            ports: init.ports.iter().filter_map(|p| p.slab().ok()).collect(),
            ..EventData::default()
        };
        Ok(cx.alloc(Iface::MessageEvent, Slot::Event(Box::new(data))))
    }

    fn fields<T>(cx: &mut Cx<'_, '_, '_>, this: Obj, f: impl FnOnce(&EventData) -> T) -> R<T> {
        match cx.realm.st.borrow().slot(this.slab()?) {
            Some(Slot::Event(e)) => Ok(f(e)),
            _ => Err(Error::Type("Illegal invocation".into())),
        }
    }

    pub fn get_ports(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Vec<Obj>> {
        Ok(fields(cx, this, |e| e.ports.clone())?
            .into_iter()
            .map(Obj::Slab)
            .collect())
    }

    pub fn get_data(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Value> {
        match fields(cx, this, |e| e.detail.clone())? {
            Some(v) => Ok(v),
            None => {
                let n = v8::null(cx.scope);
                Ok(cx.keep(n.into()))
            }
        }
    }

    pub fn get_origin(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        fields(cx, this, |e| {
            e.message.as_ref().map(|m| m.0.clone()).unwrap_or_default()
        })
    }

    pub fn get_last_event_id(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        fields(cx, this, |e| {
            e.message.as_ref().map(|m| m.1.clone()).unwrap_or_default()
        })
    }

    pub fn get_source(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Value>> {
        let source = fields(cx, this, |e| e.message.as_ref().and_then(|m| m.2))?;
        Ok(source.map(|o| {
            let w: v8::Local<v8::Value> = cx.wrap(o).into();
            cx.keep(w)
        }))
    }
}
