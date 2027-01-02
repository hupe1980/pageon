//! A Rust browser engine for AI agents.
//!
//! Use [`Session`] for trusted pages and [`Sandbox`] to isolate untrusted pages.
//! Observe a tab to get element refs, then act on a ref and inspect the outcome.
//! [`Env`] supplies network responses, time and randomness for live use or replay.
//!
//! Run this example from the repository root.
//!
//! ```no_run
//! use pageon::{Live, LoadOptions, Session};
//!
//! let session = Session::new(Live::default());
//! let page = "./bench/fixtures/pages/checkout.html";
//! let mut tab = session.open(page, LoadOptions::default().for_target(page))?;
//! println!("{}", tab.observe());                     // the agent view, with refs
//! let out = tab.act("click e7".parse()?)?;        // a typed outcome
//! println!("{out}");
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! A one-shot load, without a tab:
//!
//! ```no_run
//! use pageon::{Dump, Live, LoadOptions};
//!
//! let doc = pageon::load("https://example.com", &Live::default(), LoadOptions::default())?;
//! println!("{} ({})", doc.final_url(), doc.status());
//! println!("{}", doc.dump(Dump::Text));
//! # Ok::<(), pageon::LoadError>(())
//! ```
//!
//! Parsing a string needs no environment:
//!
//! ```
//! let doc = pageon::parse("<p>Hello <b>world</b></p>", "https://example.com/");
//! assert_eq!(doc.dump(pageon::Dump::Text), "Hello world");
//! ```

mod approval;
pub mod audit;
pub mod bidi;
mod boxes;
mod capture;
pub mod cdp;
pub mod challenge;
mod config;
#[doc(hidden)]
pub mod content;
mod convert;
pub mod crawl;
pub mod data;
mod disclosure;
mod documents;
mod downloads;
mod error;
pub mod extension;
mod files;
mod filter;
mod frames;
mod guard;
mod hooks;
mod load;
mod loopback;
mod markdown;
pub mod mcp;
mod microdata;
mod missing;
mod moves;
pub mod otlp;
mod paint;
mod parts;
mod passkeys;
mod plugin;
mod policy;
mod protocol;
mod receipt;
pub mod replay;
mod sandbox;
mod scripted;
mod scripts;
mod search;
mod secrets;
mod sends;
mod session;
pub mod sign_in;
mod state_file;
mod steps;
mod tab;
pub mod takeover;
mod taking_part;
pub mod threat_model;
pub mod trace;
pub mod verify;
pub mod viewer;
pub mod workflow;

pub use approval::{
    ApprovalRequest, DecisionRequest, GuardRequest, approval_channel, guard_channel,
};
pub use config::{Config, ConfigError};
pub use convert::{CONVERT_TIMEOUT, Converter, Converters};
pub use downloads::{Downloads, file_name, save_to};
pub use error::{LoadError, Surface};
pub use files::Files;
pub use filter::{BlockList, FilterRequest, RequestFilter};
pub use frames::{Frame, FrameState, MAX_DEPTH, MAX_FRAMES};
pub use guard::{CommandGuard, GUARD_TIMEOUT};
pub use load::{DialogPolicy, LoadOptions, load, resolve_target};
pub use pageon_agent::Filter;
pub use pageon_agent::{Budget, Capture, Episode, Mode, Target, Tokenizer};
pub use pageon_dom::{Namespace, NodeId, QuirksMode};
pub use pageon_env::Loopback;
pub use pageon_env::Sends;
pub use pageon_env::media_type;
pub use pageon_env::{
    Env, Identity, Limits, Live, Platform, Profile, Purpose, Recording, Replay, Request, Response,
};
pub use pageon_js::Dialog;
pub use pageon_js::{DragKind, Dragged};
pub use pageon_js::{PageError, PageErrorKind};
pub use pageon_layout::{Layout, Pixmap, Rect, Viewport, Visibility};
pub use pageon_net::{
    Cookie, Dest, Outcome as RequestOutcome, RequestEntry, SameSite, ServiceWorkers, StorageState,
};
pub use pageon_net::{Refusal, RefusalKind};
pub use paint::{Area, Format, Image, PaintError, Provenance, ScreenshotOptions, image_tokens};
#[doc(hidden)]
pub use parts::worded;
pub use passkeys::{PasskeyError, Passkeys};
pub use policy::{Effect, EffectClass, Policy, Verdict, check_origin};
pub use sandbox::{
    Allowance, Lookahead, Pending, RemoteTab, RunMemoryLimit, Sandbox, SandboxControl,
    SandboxError, SandboxOptions, SandboxStartup, SandboxStop, SessionTotals, StopDispatch,
    StopKind, StopUsage, Usage,
};
pub use secrets::{Secret, Secrets};
pub use session::Session;
pub use state_file::StateFile;
pub use tab::{
    Action, ActionError, At, Direction, Download, MovedFrame, OpenedTab, Outcome, Popup, Reason,
    ScrollBy, Settle, Status, Tab,
};

use std::rc::Rc;

use pageon_dom::{Dom, NodeData};

/// A loaded or parsed document.
#[derive(Debug, Clone)]
pub struct Document {
    dom: Dom,
    final_url: String,
    status: u16,
    content_type: String,
    encoding: Encoding,
    summary: Summary,
    stylesheets: Vec<pageon_layout::Stylesheet>,
    frames: Vec<Frame>,
    nav: u32,
    js: JsState,
    requests: Vec<RequestEntry>,
    /// The site's refusal of the agent, read from the final top-level response.
    refusal: Option<pageon_net::Refusal>,
    /// When the load started (ms since the Unix epoch, from the environment).
    loaded_at: u64,
    /// Its `<meta http-equiv="refresh">` was followed.
    refreshed: bool,
    /// The document as a network client (`None` for parsed strings).
    pub(crate) client: Option<pageon_net::Client>,
    /// Its scripts, kept running in a tab.
    pub(crate) live: Option<Rc<LiveDoc>>,
    /// The tab's decoded images, once it has been painted: they take part in
    /// every layout from then on.
    pub(crate) images: Option<Rc<pageon_layout::Images>>,
    /// The page's frames and engines (the top-level document of a page that ran scripts).
    pub(crate) page: Option<Rc<frames::Page>>,
    /// The document's context in its page's frame tree (0: the top-level document).
    pub(crate) context: u32,
    /// What a non-HTML document was read from (`pdf`, `markdown`, `text`, `server-markdown`).
    pub(crate) source: Option<&'static str>,
    /// The site's AI usage preferences (`Content-Usage`, from the response or robots.txt).
    pub(crate) usage: Option<String>,
    /// How old the copy is that a service worker of the site gave for the document (ms).
    pub(crate) kept: Option<u64>,
    /// The response's `Link` header (empty: none).
    pub(crate) link: String,
    /// The sites whose requests by the page the policy refused.
    pub(crate) held: Vec<String>,
    /// The last layout and the hash of what it was made from: views and actions between
    /// changes share it, and a changed page reuses its parsed sheets.
    pub(crate) laid_out: std::cell::RefCell<Option<(u64, Rc<Layout>)>>,
    /// The size of its window: the tab's, or the content box of its `<iframe>`.
    pub(crate) window: std::cell::Cell<Viewport>,
    /// The last capture and what it was made from: actions and views between changes share it.
    pub(crate) captured: std::cell::RefCell<Option<(capture::Key, Rc<Capture>)>>,
}

/// A document whose scripts keep running (in a tab): its engine, realm and live DOM.
pub(crate) struct LiveDoc {
    /// The engine, shared by the documents of one origin in a page.
    pub(crate) engine: Rc<std::cell::RefCell<pageon_js::Engine>>,
    pub(crate) realm: usize,
    pub(crate) dom: Rc<std::cell::RefCell<Dom>>,
    /// The window's `load` waits for the document's frames (fired once they have loaded).
    pub(crate) load_pending: std::cell::Cell<bool>,
}

/// The canvases of a running page. Weak, as the page keeps layouts too.
struct LiveDrawings {
    engine: std::rc::Weak<std::cell::RefCell<pageon_js::Engine>>,
    realm: usize,
}

impl LiveDrawings {
    fn ask<T: Default>(&self, f: impl FnOnce(&pageon_js::Engine) -> T) -> T {
        let engine = self.engine.upgrade();
        engine
            .and_then(|e| e.try_borrow().ok().map(|e| f(&e)))
            .unwrap_or_default()
    }
}

impl pageon_layout::Drawings for LiveDrawings {
    fn canvases(&self) -> Vec<NodeId> {
        self.ask(|e| e.drawn_canvases(self.realm))
    }

    fn drawn(&self, canvas: NodeId, part: [f32; 4]) -> bool {
        self.ask(|e| e.is_drawn(self.realm, canvas, part))
    }

    fn written(&self, canvas: NodeId) -> Vec<(String, [f32; 4], bool)> {
        self.ask(|e| e.written(self.realm, canvas))
    }
}

impl std::fmt::Debug for LiveDoc {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveDoc")
            .field("realm", &self.realm)
            .finish_non_exhaustive()
    }
}

/// A document's scroll positions (CSS px).
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Scroll {
    pub(crate) viewport: (f64, f64),
    pub(crate) elements: Vec<(NodeId, f64, f64)>,
}

impl Scroll {
    pub(crate) fn of(engine: &pageon_js::Engine, realm: usize) -> Self {
        let (viewport, elements) = engine.scroll_state(realm);
        Self { viewport, elements }
    }
}

/// What a document's scripts left behind.
#[derive(Debug, Clone, Default)]
pub(crate) struct JsState {
    /// The page was loaded without scripts.
    pub(crate) off: bool,
    pub(crate) errors: Vec<PageError>,
    pub(crate) scripts: usize,
    pub(crate) pending_timers: usize,
    pub(crate) virtual_ms: u64,
    pub(crate) modals: Vec<NodeId>,
    /// Custom elements whose definition ran (`:defined`).
    pub(crate) defined: Vec<NodeId>,
    /// Elements that scripts listen on for a press or for `drop`: they get refs.
    pub(crate) listening: pageon_js::Listening,
    pub(crate) focused: Option<NodeId>,
    pub(crate) selection: Option<capture::Selection>,
    pub(crate) pending_requests: usize,
    /// The viewport's scroll offset, and scroll containers' offsets.
    pub(crate) scroll: Scroll,
    /// A navigation the scripts asked for while loading (followed by the loader).
    pub(crate) navigation: Option<pageon_js::NavRequest>,
    pub(crate) dialogs: Vec<pageon_js::Dialog>,
    pub(crate) popups: Vec<String>,
}

/// A number per loaded or parsed document, so observations of different documents are never
/// mistaken for the same page (element refs do not carry over between documents).
pub(crate) fn next_nav() -> u32 {
    static NAV: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
    NAV.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// pageon's cache directory: `$XDG_CACHE_HOME/pageon`, else `~/.cache/pageon`; `None` without
/// either (no home to keep a cache in).
pub(crate) fn cache_home() -> Option<std::path::PathBuf> {
    std::env::var_os("XDG_CACHE_HOME")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::home_dir().map(|h| h.join(".cache")))
        .map(|d| d.join("pageon"))
}

/// The encoding a document was decoded with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Encoding {
    /// WHATWG name, e.g. `UTF-8`.
    pub name: &'static str,
    /// Where it came from: `bom`, `http`, `meta` or `default` (`none` for parsed strings).
    pub source: &'static str,
}

/// Facts about a load.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Summary {
    /// Body bytes of the final response.
    pub bytes: usize,
    /// Load time in milliseconds (from the environment's clock: deterministic in replay).
    pub ms: u64,
    /// Redirects followed.
    pub redirects: usize,
    /// External stylesheets loaded.
    pub stylesheets: usize,
    /// External stylesheets that failed to load (skipped).
    pub stylesheets_failed: usize,
    /// Scripts run.
    pub scripts: usize,
    /// Page errors (uncaught exceptions, limits, unsupported scripts, failed script loads).
    pub errors: usize,
    /// Timers still pending when the page settled.
    pub pending_timers: usize,
    /// The page was still working when its time was up.
    pub busy: bool,
    /// Virtual time the page settled for (ms).
    pub virtual_ms: u64,
    /// Requests the load made, frames and preflights included (see [`Document::requests`]).
    pub requests: usize,
    /// Requests refused by the egress policy (private network, mixed content).
    pub blocked: usize,
    /// Script requests (`fetch`, XHR) still unanswered when the page settled.
    pub pending_requests: usize,
    /// Pages of a PDF.
    pub pages: usize,
}

/// What a node is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
    /// The document.
    Document,
    /// A document fragment (template contents).
    Fragment,
    /// A doctype.
    Doctype,
    /// An element.
    Element,
    /// Text.
    Text,
    /// A comment.
    Comment,
    /// A processing instruction.
    ProcessingInstruction,
}

/// A read-only view of one node.
#[derive(Debug, Clone, Copy)]
pub struct NodeRef<'a> {
    node: &'a pageon_dom::Node,
}

impl<'a> NodeRef<'a> {
    /// What the node is.
    pub fn kind(&self) -> NodeKind {
        match &self.node.data {
            NodeData::Document => NodeKind::Document,
            NodeData::DocumentFragment | NodeData::ShadowRoot { .. } => NodeKind::Fragment,
            NodeData::Doctype { .. } => NodeKind::Doctype,
            NodeData::Element { .. } => NodeKind::Element,
            NodeData::Text(_) => NodeKind::Text,
            NodeData::Comment(_) => NodeKind::Comment,
            NodeData::ProcessingInstruction { .. } => NodeKind::ProcessingInstruction,
        }
    }

    /// Element local name (`div`), if an element.
    pub fn local_name(&self) -> Option<&'a str> {
        self.node.local_name()
    }

    /// Element namespace, if an element.
    pub fn namespace(&self) -> Option<Namespace> {
        self.node.namespace()
    }

    /// Attribute value by name (no namespace).
    pub fn attr(&self, name: &str) -> Option<&'a str> {
        self.node.attr(name)
    }

    /// All attributes as `(qualified name, value)`.
    pub fn attrs(&self) -> impl Iterator<Item = (String, &'a str)> + 'a {
        self.node
            .attrs()
            .iter()
            .map(|a| (a.qualified_name(), a.value.as_str()))
    }

    /// Text of a text or comment node.
    pub fn text(&self) -> Option<&'a str> {
        match &self.node.data {
            NodeData::Text(t) | NodeData::Comment(t) => Some(t),
            _ => None,
        }
    }
}

/// A read of a tab with the agent's refs, for the vendor toolsets (`read_page`, `find`).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Read {
    /// The `ax` view filtered (viewport, interactive, all), `depth` levels deep, below `root`.
    Page {
        /// Which elements.
        filter: pageon_agent::Filter,
        /// Levels of the accessibility tree.
        depth: u32,
        /// A ref whose subtree alone is read.
        root: Option<String>,
        /// The view's budget.
        budget: Budget,
    },
    /// Elements matching the words of a query, at most `limit`.
    Find {
        /// The query.
        query: String,
        /// At most this many.
        limit: usize,
    },
    /// Search within a uniquely named top-document heading.
    FindUnder {
        /// Search words.
        query: String,
        /// From one to twenty results.
        limit: usize,
        /// Exact heading name.
        under: String,
    },
    /// One element's line, by ref.
    Line(String),
    /// The ref of the one element with a name, given in place of a ref.
    Named {
        /// `"Add to cart"` or `button "Pay"`.
        target: String,
        /// The roles to prefer when several have it.
        roles: Vec<String>,
    },
    /// What is at a viewport point.
    At(f64, f64),
    /// The page as Markdown within a budget.
    Markdown {
        /// Maximum tokens, including any definitions.
        budget: Budget,
        /// What it holds.
        options: MarkdownOptions,
    },
    /// What the page says about itself (see [`data::page_data`]), as JSON within a budget.
    Data {
        /// Maximum tokens.
        budget: Budget,
    },
    /// Records extracted with a schema (see [`data::Schema`]), as JSON.
    Extract {
        /// The schema, checked before anything is read.
        schema: serde_json::Value,
    },
}

/// How links appear in Markdown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarkdownLinks {
    /// `[text][e7]`: the ref an agent acts on in the same tab.
    #[default]
    Refs,
    /// Refs, with a definition (`[e7]: URL`) for each retained link.
    Definitions,
    /// `[text](URL)` and no refs: standard Markdown, for output no tab outlives, such as a
    /// one-shot fetch.
    Inline,
}

/// What the Markdown of a page holds. The default: the main content a person sees, with refs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MarkdownOptions {
    /// How links appear.
    pub links: MarkdownLinks,
    /// The whole page: navigation, header, footer and asides too.
    pub whole_page: bool,
    /// After the visible text, under the mark `@hidden`, the text the page holds but does not
    /// show, such as closed menus and dialogs. Injected instructions hide there: treat it with
    /// more doubt than what a person can see.
    pub hidden: bool,
    /// Where in the text to begin: 0, or the number the last line of a part names (`@more 60 %
    /// of the text is left: from=8120`). A page longer than the budget is read in parts.
    pub from: usize,
}

/// Loads the plugin in `dir` as a session would, and says what it does; or what is wrong with
/// it, by file and line.
pub fn check_plugin(dir: &std::path::Path) -> Result<String, String> {
    plugin::Plugin::load(dir)?.summary()
}

/// Dump formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Dump {
    /// Plain text of what the page shows.
    Text,
    /// The part of the plain text that begins at this position, within the budget. Its last line
    /// names where the next part begins, as in Markdown (see [`MarkdownOptions::from`]).
    TextPart(usize),
    /// HTML serialization.
    Html,
    /// Indented element outline with key attributes and quoted text.
    Tree,
    /// Element outline with boxes and flags (see [`Document::boxes`]).
    Boxes,
    /// The agent view, 4,000 tokens unless told otherwise (see [`Document::ax`]).
    Ax,
    /// The page as Markdown, same defaults (see [`Document::markdown`]).
    Markdown(MarkdownOptions),
    /// Every request of the load, one per line (see [`Document::requests`]).
    Requests,
    /// Script errors of the page and its frames, one per line.
    Errors,
    /// Recent console messages and script errors from a live tab.
    Console,
    /// What asked for styles and layouts (`offsetWidth`, `IntersectionObserver`, …) in a live
    /// tab, and what each ask cost: a table, the most computing cause first.
    Layouts,
    /// What the page says about itself: metadata, feeds and JSON-LD (see [`data::page_data`]).
    Data,
}

/// Parses an HTML string as if it were loaded from `base_url` (no network, no environment).
/// `srcdoc` frames are loaded; `src` frames are kept as failed (no environment).
pub fn parse(html: &str, base_url: &str) -> Document {
    let mut doc = parse_without_frames(html, base_url);
    frames::load_inline(&mut doc);
    doc
}

pub(crate) fn parse_without_frames(html: &str, base_url: &str) -> Document {
    Document {
        dom: pageon_dom::parse_document(html, pageon_dom::ParseOptions::default()),
        final_url: base_url.to_string(),
        status: 200,
        content_type: "text/html".into(),
        encoding: Encoding {
            name: "UTF-8",
            source: "none",
        },
        summary: Summary {
            bytes: html.len(),
            ..Summary::default()
        },
        stylesheets: Vec::new(),
        frames: Vec::new(),
        nav: next_nav(),
        js: JsState::default(),
        requests: Vec::new(),
        refusal: None,
        loaded_at: 0,
        refreshed: false,
        client: None,
        live: None,
        images: None,
        page: None,
        context: 0,
        source: None,
        usage: None,
        kept: None,
        link: String::new(),
        held: Vec::new(),
        laid_out: std::cell::RefCell::default(),
        window: std::cell::Cell::default(),
        captured: std::cell::RefCell::default(),
    }
}

impl Document {
    /// The URL after redirects.
    pub fn final_url(&self) -> &str {
        &self.final_url
    }

    /// What its relative addresses are resolved against.
    pub(crate) fn base(&self) -> Option<url::Url> {
        let own = url::Url::parse(&self.final_url).ok()?;
        let made_at = self.client.as_ref().and_then(|c| c.made_at.as_ref());
        let made_at = made_at.filter(|_| own.scheme() == "about");
        Some(self.dom().base_url(made_at.unwrap_or(&own)))
    }

    /// HTTP status of the final response (200 for files and strings).
    pub fn status(&self) -> u16 {
        self.status
    }

    fn http_status(&self) -> Option<u16> {
        (self.final_url.starts_with("https://") || self.final_url.starts_with("http://"))
            .then_some(self.status)
    }

    /// MIME type essence, e.g. `text/html`.
    pub fn content_type(&self) -> &str {
        &self.content_type
    }

    /// What a non-HTML document was read from: `pdf`, `markdown`, `text` or
    /// `server-markdown` (a Markdown answer to `LoadOptions::prefer_markdown`).
    pub fn source(&self) -> Option<&str> {
        self.source
    }

    /// The site's AI usage preferences (`Content-Usage`), as given: the response's header,
    /// else the robots.txt rule for the page when robots.txt was read.
    pub fn content_usage(&self) -> Option<&str> {
        self.usage.as_deref()
    }

    /// The encoding the bytes were decoded with.
    pub fn encoding(&self) -> Encoding {
        self.encoding
    }

    /// Load facts.
    pub fn summary(&self) -> Summary {
        self.summary
    }

    /// Document mode.
    pub fn mode(&self) -> QuirksMode {
        self.dom.quirks_mode
    }

    /// The document node.
    pub fn root(&self) -> NodeId {
        self.dom.root()
    }

    /// The node behind a handle; `None` once removed (never another node).
    pub fn node(&self, id: NodeId) -> Option<NodeRef<'_>> {
        self.dom.get(id).map(|node| NodeRef { node })
    }

    /// Parent.
    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        self.dom.parent(id)
    }

    /// Children in order.
    pub fn children(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        self.dom.children(id)
    }

    /// First child.
    pub fn first_child(&self, id: NodeId) -> Option<NodeId> {
        self.dom.first_child(id)
    }

    /// Next sibling.
    pub fn next_sibling(&self, id: NodeId) -> Option<NodeId> {
        self.dom.next_sibling(id)
    }

    /// Serializes a node (the document: the whole page) as HTML.
    pub fn to_html(&self, id: NodeId) -> String {
        self.dom.to_html(id)
    }

    /// A dump of the whole document.
    pub fn dump(&self, kind: Dump) -> String {
        match kind {
            Dump::Text => {
                let flat = self.flat_dom();
                let layout = self.layout();
                flat.text_with(
                    flat.root(),
                    |id| layout.stands_apart(id),
                    |id| markdown::seen(&layout, &flat, id),
                )
            }
            Dump::TextPart(_) => self.view(kind, Budget::o200k(4000)),
            Dump::Html => self.dom.to_html(self.dom.root()),
            Dump::Tree => self.dom.tree(self.dom.root()),
            Dump::Boxes => self.boxes(),
            Dump::Ax => self.ax(Budget::o200k(4000)),
            Dump::Markdown(_) => self.view(kind, Budget::o200k(4000)),
            // Only the live tab has the vault context to redact console messages.
            Dump::Console => "console requires a live tab".into(),
            Dump::Layouts => "layouts requires a live tab".into(),
            Dump::Data => data::page_data(self, Budget::o200k(4000)).to_string(),
            Dump::Errors => {
                let mut out = Vec::new();
                let mut stack = vec![self];
                while let Some(d) = stack.pop() {
                    out.extend(d.errors().iter().map(ToString::to_string));
                    stack.extend(d.frames().iter().filter_map(|f| f.document()));
                }
                if out.is_empty() {
                    "no script errors".into()
                } else {
                    out.join("\n")
                }
            }
            Dump::Requests => self
                .requests
                .iter()
                .map(|r| format!("{r:#}"))
                .collect::<Vec<_>>()
                .join("\n"),
        }
    }

    /// A view within a token budget (`ax`, `markdown`, `data` and `TextPart` use it; the other
    /// dumps are complete).
    pub fn view(&self, kind: Dump, budget: Budget) -> String {
        match kind {
            Dump::Boxes => self.boxes(),
            Dump::Ax => self.ax(budget),
            Dump::Markdown(o) => {
                markdown::whole(self, budget, None, o, &|s| s).part(budget, o.from)
            }
            Dump::TextPart(from) => markdown::whole_text(&self.dump(Dump::Text)).part(budget, from),
            Dump::Data => data::page_data(self, budget).to_string(),
            other => self.dump(other),
        }
    }

    /// One line about the load: URL, status, type, encoding, size, time, and the counts that
    /// are not zero (redirects, stylesheets, scripts, errors, timers, requests, blocked).
    /// The site's refusal of the agent (a block, a bot challenge, a rate limit), read from the
    /// final top-level response after the page settled. pageon never solves it.
    pub fn refusal(&self) -> Option<&pageon_net::Refusal> {
        self.refusal.as_ref()
    }

    /// How old the page is, when the site's service worker gave a copy it had kept.
    pub(crate) fn copy_age(&self) -> Option<String> {
        let s = self.kept? / 1000;
        Some(match s {
            0..60 => format!("{s} s old"),
            60..3600 => format!("{} min old", s / 60),
            _ => format!("{} h old", s / 3600),
        })
    }

    /// The page's status line.
    pub fn status_line(&self) -> String {
        let s = self.summary;
        let enc = self.encoding;
        let extras = [
            self.source.map(|src| format!(" · read as {src}")),
            (s.pages > 0).then(|| format!(" · {} page(s)", s.pages)),
            self.usage.as_ref().map(|u| format!(" · usage {u}")),
            self.copy_age().map(|age| format!(" · offline copy, {age}")),
            (s.redirects > 0).then(|| format!(" · {} redirect(s)", s.redirects)),
            (s.stylesheets + s.stylesheets_failed > 0)
                .then(|| format!(" · {} stylesheet(s)", s.stylesheets)),
            (s.stylesheets_failed > 0).then(|| format!(" · {} failed", s.stylesheets_failed)),
            (s.scripts > 0).then(|| format!(" · {} script(s)", s.scripts)),
            (s.errors > 0).then(|| format!(" · {} error(s) (--dump errors)", s.errors)),
            s.busy
                .then(|| " · still busy when its time was up".to_string()),
            (s.pending_timers > 0).then(|| format!(" · {} timer(s) pending", s.pending_timers)),
            (s.requests > 1).then(|| format!(" · {} requests", s.requests)),
            (s.blocked > 0).then(|| format!(" · {} blocked (--dump requests)", s.blocked)),
            crate::policy::withheld(&self.held).map(|sites| format!(" · held:{sites}")),
            (s.pending_requests > 0)
                .then(|| format!(" · {} request(s) pending", s.pending_requests)),
            self.refusal.as_ref().map(|r| format!(" · refused: {r}")),
        ];
        format!(
            "{} · {} · {} · {} ({}) · {} B · {} ms{}",
            pageon_agent::quote::address(&self.final_url),
            self.status,
            self.content_type,
            enc.name,
            enc.source,
            s.bytes,
            s.ms,
            extras.into_iter().flatten().collect::<String>()
        )
    }

    /// Every request the load made, in order: the document, its redirects' end, stylesheets,
    /// scripts, frames, `fetch` and XHR (with CORS preflights), each with its outcome. Blocked
    /// and CORS-refused requests are listed with the reason; so are rejected cookies. Kept on
    /// the top-level document (frames' requests included).
    pub fn requests(&self) -> &[RequestEntry] {
        &self.requests
    }

    /// Errors of the document's scripts (frames have their own).
    pub fn errors(&self) -> &[PageError] {
        &self.js.errors
    }

    /// Dialogs the scripts opened with `showModal()`, oldest first.
    pub fn modals(&self) -> &[NodeId] {
        &self.js.modals
    }

    /// The elements that scripts listened on when the page settled.
    pub(crate) fn listening(&self) -> &pageon_js::Listening {
        &self.js.listening
    }

    /// The element focused when the page settled.
    pub fn focused(&self) -> Option<NodeId> {
        self.js.focused
    }

    /// The frames of this document (each frame's document has its own frames).
    pub fn frames(&self) -> &[Frame] {
        &self.frames
    }

    /// The page state the agent views read (DOM, layout and accessibility tree of every frame),
    /// laid out in its window. Feed it to an [`Episode`] for refs that persist across steps and
    /// for diffs. Asked again of an unchanged page, it is the same one.
    pub fn capture(&self) -> Rc<Capture> {
        let key = capture::Key::of(self);
        let kept = self.captured.borrow_mut().take();
        let c = match kept.filter(|(k, _)| *k == key) {
            Some((_, c)) => {
                debug_assert!(
                    capture::same(&c, &capture::build(self)),
                    "a kept capture is not the page's"
                );
                c
            }
            None => Rc::new(capture::build(self)),
        };
        *self.captured.borrow_mut() = Some((key, c.clone()));
        c
    }

    /// The agent view: landmarks, headings, quoted text and actionable elements with refs, cut to
    /// `budget` (AX format 2).
    pub fn ax(&self, budget: Budget) -> String {
        pageon_agent::ax(&self.capture(), budget)
    }

    /// Visible main content with compact reference labels matching [`Document::ax`]. Other
    /// [`MarkdownOptions`] go through [`Document::view`].
    pub fn markdown(&self, budget: Budget) -> String {
        self.view(Dump::Markdown(MarkdownOptions::default()), budget)
    }

    /// The node a [`Target`] (from [`Episode::resolve`]) points at: the frame index (`0` = this
    /// document, then frames breadth-first, as in the capture) and the node in that frame's
    /// document.
    pub fn node_for(&self, target: &Target) -> Option<(usize, NodeId)> {
        let frame: usize = target.frame_id.strip_prefix('F')?.parse().ok()?;
        let doc = capture::frame_documents(self).into_iter().nth(frame)??;
        if doc.nav != target.document_generation {
            return None;
        }
        let (index, generation) = capture::dom_index(target.backend_node_id)?;
        // Shadow trees are walked through the composed tree (same ids).
        let composed = doc.dom().has_shadow().then(|| doc.dom().composed().dom);
        let dom = composed.as_ref().unwrap_or(doc.dom());
        let id = dom.traverse(dom.root()).find_map(|e| match e {
            pageon_dom::Edge::Enter(id)
                if id.index() == index && id.generation() & 0xffff == generation =>
            {
                Some(id)
            }
            _ => None,
        })?;
        Some((frame, id))
    }

    fn live_layout(&self, viewport: Viewport) -> Option<Rc<Layout>> {
        // Images change sizes; scripts lay out without them.
        let live = self.live.as_ref().filter(|_| self.images.is_none())?;
        let engine = live.engine.try_borrow().ok()?;
        engine.realm(live.realm)?.layout_of(&self.dom, viewport)
    }

    /// The size of the document's window.
    pub fn window(&self) -> Viewport {
        self.window.get()
    }

    /// Gives a document without a tab a window of another size (its scripts have run). In a
    /// tab, [`Action::Resize`] tells the page too.
    pub fn set_window(&self, window: Viewport) {
        self.window.set(window);
    }

    /// Styles and lays out the document in its window (stylesheets loaded with the page apply).
    /// While its scripts run and have not changed it, this is the layout they measure with.
    pub fn layout(&self) -> Rc<Layout> {
        let l = self.laid_out();
        if self.context != 0 {
            l.set_framed();
        }
        if let Some(live) = &self.live {
            l.set_drawings(Rc::new(LiveDrawings {
                engine: Rc::downgrade(&live.engine),
                realm: live.realm,
            }));
        }
        l
    }

    /// What the pointer would show of `ids`, which nobody sees now.
    pub(crate) fn revealed(&self, layout: &Layout, ids: &[NodeId]) -> Vec<pageon_layout::Revealed> {
        if ids.is_empty() {
            return Vec::new();
        }
        let live = self.live.as_ref().filter(|_| self.images.is_none());
        let engine = live.and_then(|l| Some((l.engine.try_borrow().ok()?, l.realm)));
        if let Some((engine, realm)) = &engine
            && let Some(r) = engine.realm(*realm)
        {
            return r.revealed(ids);
        }
        layout.revealed(&self.dom, ids)
    }

    fn laid_out(&self) -> Rc<Layout> {
        let viewport = self.window.get();
        if let Some(l) = self.live_layout(viewport) {
            // Kept twice, the scripts' next layout could not take this one over.
            self.laid_out.borrow_mut().take();
            return l;
        }
        let key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (
                self.dom.changes(),
                self.dom.index_bound(),
                viewport.width,
                viewport.height,
            )
                .hash(&mut h);
            self.stylesheets
                .iter()
                .for_each(|s| (s.link, s.hash()).hash(&mut h));
            (&self.js.modals, &self.js.defined, &self.final_url).hash(&mut h);
            for (id, x, y) in &self.js.scroll.elements {
                (id, x.to_bits(), y.to_bits()).hash(&mut h);
            }
            self.images
                .as_ref()
                .map(|i| (Rc::as_ptr(i) as usize, i.len()))
                .hash(&mut h);
            h.finish()
        };
        let (x, y) = self.js.scroll.viewport;
        let kept = self.laid_out.borrow_mut().take();
        let prev = match kept {
            Some((k, l)) if k == key => {
                l.set_viewport_scroll(x as f32, y as f32);
                *self.laid_out.borrow_mut() = Some((k, l.clone()));
                return l;
            }
            Some((_, l)) => Rc::try_unwrap(l).ok(),
            None => None,
        };
        let opts = pageon_layout::LayoutOptions {
            modals: &self.js.modals,
            defined: &self.js.defined,
            images: self.images.as_deref(),
            redact: &[],
            scroll: &self.js.scroll.elements,
            styles: None,
            fresh: false,
            damage: None,
        };
        let l = Rc::new(Layout::again(
            &self.dom,
            viewport,
            &self.stylesheets,
            Some(&self.final_url),
            &opts,
            prev,
        ));
        l.set_viewport_scroll(x as f32, y as f32);
        *self.laid_out.borrow_mut() = Some((key, l.clone()));
        l
    }

    /// The element outline with boxes (`x,y w×h`, whole CSS px) and flags (`hidden`,
    /// `offscreen`, `covered-by:<tag>`); elements that are not rendered are omitted.
    pub fn boxes(&self) -> String {
        boxes::dump(&self.dom, &self.layout())
    }

    /// The DOM as it renders: the composed tree when the page has shadow trees (same ids),
    /// else the DOM itself.
    pub fn flat_dom(&self) -> std::borrow::Cow<'_, Dom> {
        if self.dom.has_shadow() {
            std::borrow::Cow::Owned(self.dom.composed().dom)
        } else {
            std::borrow::Cow::Borrowed(&self.dom)
        }
    }

    /// The underlying document model (mutations, traversal).
    pub fn dom(&self) -> &Dom {
        &self.dom
    }

    /// Mutable access to the document model. The document is its holder's from then on: the
    /// page's scripts no longer see or change it.
    pub fn dom_mut(&mut self) -> &mut Dom {
        self.live = None;
        self.laid_out.get_mut().take();
        &mut self.dom
    }
}
