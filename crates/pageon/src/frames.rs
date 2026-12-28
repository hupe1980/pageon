//! Frames: `<iframe>` documents loaded with their page (`src` through the same `Env`, `srcdoc`
//! inline), breadth-first, within depth and count limits. A frame that cannot be loaded is kept
//! as failed, with the reason, never silently dropped.

use std::cell::RefCell;
use std::rc::Rc;

use pageon_dom::{Edge, NodeId};
use pageon_env::Env;
use pageon_net::{Client, Dest, FetchRequest, Net};
use url::Url;

use crate::{Document, LoadOptions};

/// A page's frames: the tree its engines share (who embeds whom, origins, mailbox) and its
/// engines by origin, so documents of one origin become realms of one engine.
#[derive(Default)]
pub(crate) struct Page {
    pub(crate) frames: Rc<RefCell<pageon_js::frames::Frames>>,
    pub(crate) engines: RefCell<std::collections::BTreeMap<String, Rc<RefCell<pageon_js::Engine>>>>,
}

impl std::fmt::Debug for Page {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Page")
            .field("frames", &self.frames.borrow().entries.len())
            .finish_non_exhaustive()
    }
}

/// Rounds of message delivery between engines after one action.
pub(crate) const MAX_PUMP: usize = 16;

impl Page {
    /// A page whose top-level document is being loaded.
    pub(crate) fn new(place: Option<&pageon_js::windows::Place>) -> Self {
        let frames = pageon_js::frames::Frames::new("null");
        frames.borrow_mut().windows = place.map(|p| (p.windows.clone(), p.id));
        Self {
            frames,
            engines: RefCell::default(),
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

    /// Settles every engine once (within `window` ms), then delivers the messages between them.
    pub(crate) fn settle(&self, env: &dyn Env, window: f64) {
        let mut left: Vec<_> = self.engines.borrow().values().cloned().collect();
        // An engine takes its messages as it settles: they are taken as they were sent.
        while let Some((i, _)) = left
            .iter()
            .enumerate()
            .min_by_key(|(_, e)| e.borrow().first_mail().unwrap_or(usize::MAX))
        {
            left.remove(i).borrow_mut().settle(window, env);
        }
        self.pump(env, window);
    }

    /// Delivers messages between engines: every engine with mail settles (within `window`
    /// ms), the one whose message was sent first before the others, until none has mail or
    /// [`MAX_PUMP`] rounds have run.
    pub(crate) fn pump(&self, env: &dyn Env, window: f64) {
        for _ in 0..MAX_PUMP {
            self.frames.borrow_mut().drop_undeliverable();
            let mut engines: Vec<_> = self
                .engines
                .borrow()
                .values()
                .filter_map(|e| Some((e.borrow().first_mail()?, e.clone())))
                .collect();
            if engines.is_empty() {
                break;
            }
            engines.sort_by_key(|(first, _)| *first);
            for (_, e) in engines {
                e.borrow_mut().settle(window, env);
            }
        }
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
}

impl Frame {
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
fn iframes(doc: &Document) -> Vec<NodeId> {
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
    let dom = doc.dom();
    let mut out = Vec::new();
    walk(dom, dom.root(), &mut out);
    out
}

/// Sends the requests for these `<iframe>`s' documents side by side, ahead of the loads that
/// take their answers one frame at a time: the frames of a document then cost the slowest
/// one's wait, not the sum. One frame gains nothing from going early.
fn send_ahead(doc: &Document, owners: &[NodeId], parent: &Parent<'_>, loading: Loading<'_>) {
    let (Some(env), Some(client)) = (loading.env, parent.client) else {
        return;
    };
    let base = parent.base.map(|b| doc.dom().base_url(b));
    let reqs: Vec<FetchRequest> = owners
        .iter()
        .filter_map(|&o| doc.dom().get(o))
        .filter(|n| n.attr("srcdoc").is_none())
        .filter_map(|n| base.as_ref()?.join(n.attr("src")?.trim()).ok())
        .filter(|u| matches!(u.scheme(), "http" | "https"))
        .filter(|u| !parent.chain.iter().any(|c| c == u.as_str()))
        .take(MAX_FRAMES)
        .map(|u| {
            let mut r = FetchRequest::subresource(u, Dest::Frame, client.clone());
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

/// Loads the frames of `root` and of its frames, level by level. With a `page` (a load whose
/// scripts run), each frame is placed in the page's frame tree and its scripts run in the
/// engine of its origin; afterwards scriptless documents of an origin that runs scripts join
/// its engine, `load` fires at each loaded `<iframe>`, and messages are delivered.
pub(crate) fn load_all(
    root: &mut Document,
    env: Option<&dyn Env>,
    net: &Rc<RefCell<Net>>,
    options: LoadOptions,
    page: Option<&Page>,
) {
    let mut count = 0;
    // Each document with its ancestor URLs (to refuse recursive frames), the origin and base
    // URL it has (inherited by `srcdoc` and `about:blank` documents), and the client its frames
    // are requested by.
    let origin = origin_of(root.final_url());
    let base = Url::parse(root.final_url()).ok();
    let client = root
        .client
        .clone()
        .or_else(|| base.as_ref().map(Client::top));
    type Level<'d> = Vec<(
        &'d mut Document,
        Vec<String>,
        String,
        Option<Url>,
        Option<Client>,
    )>;
    let mut level: Level<'_> = vec![(root, Vec::new(), origin, base, client)];
    for depth in 1..=MAX_DEPTH + 1 {
        let mut next = Vec::new();
        for (doc, ancestors, parent_origin, base, client) in level {
            let mut chain = ancestors.clone();
            chain.push(doc.final_url().to_string());
            let parent_context = doc.context;
            let mut frames = Vec::new();
            // A frame a script already gave its `about:blank` document (the engine made
            // it as the script asked) is not loaded again.
            let owners: Vec<NodeId> = iframes(doc)
                .into_iter()
                .filter(|&owner| {
                    !page.is_some_and(|p| {
                        p.frames
                            .borrow()
                            .entries
                            .iter()
                            .any(|e| e.owner == Some(owner) && e.parent == Some(parent_context))
                    })
                })
                .collect();
            send_ahead(
                doc,
                &owners,
                &Parent {
                    origin: &parent_origin,
                    base: base.as_ref(),
                    client: client.as_ref(),
                    chain: &chain,
                    context: parent_context,
                },
                Loading {
                    env,
                    net,
                    options: &options,
                    page,
                },
            );
            for owner in owners {
                frames.push(load_one(
                    doc,
                    owner,
                    &Parent {
                        origin: &parent_origin,
                        base: base.as_ref(),
                        client: client.as_ref(),
                        chain: &chain,
                        context: parent_context,
                    },
                    depth,
                    &mut count,
                    Loading {
                        env,
                        net,
                        options: &options,
                        page,
                    },
                ));
            }
            doc.frames = frames;
            let sandboxes: Vec<Option<String>> = doc
                .frames
                .iter()
                .map(|f| {
                    doc.dom()
                        .get(f.owner)
                        .and_then(|n| n.attr("sandbox"))
                        .map(str::to_string)
                })
                .collect();
            for (f, sandbox) in doc.frames.iter_mut().zip(sandboxes) {
                let inherits = f.url.starts_with("about:");
                let child_base = if inherits {
                    base.clone()
                } else {
                    Url::parse(&f.url).ok()
                };
                let child_origin = f.origin.clone();
                let child_client = if inherits {
                    client.clone()
                } else {
                    match (&client, &child_base) {
                        (Some(c), Some(u)) => Some(c.frame(u)),
                        _ => None,
                    }
                }
                .map(|c| c.sandboxed(sandbox.as_deref()));
                if let Some(child) = f.document.as_deref_mut() {
                    let child_client = child.client.clone().or(child_client);
                    next.push((child, chain.clone(), child_origin, child_base, child_client));
                }
            }
        }
        if next.is_empty() {
            break;
        }
        level = next;
    }
}

/// Where a frame is loaded from: its parent's origin, base URL, client, ancestor URLs and
/// context.
struct Parent<'a> {
    origin: &'a String,
    base: Option<&'a Url>,
    client: Option<&'a Client>,
    chain: &'a [String],
    context: u32,
}

/// What loading frames needs.
#[derive(Clone, Copy)]
struct Loading<'a> {
    env: Option<&'a dyn Env>,
    net: &'a Rc<RefCell<Net>>,
    options: &'a LoadOptions,
    page: Option<&'a Page>,
}

/// Loads the frame of one `<iframe>` of `doc` (`src` through the network, `srcdoc` and
/// `about:blank` inline), within the depth and count limits.
fn load_one(
    doc: &Document,
    owner: NodeId,
    p: &Parent<'_>,
    depth: usize,
    count: &mut usize,
    loading: Loading<'_>,
) -> Frame {
    let (parent_origin, base, client, chain, parent_context) =
        (p.origin, p.base, p.client, p.chain, p.context);
    let Loading {
        env,
        net,
        options,
        page,
    } = loading;
    let options = options.clone();
    let attr = |k: &str| {
        doc.dom()
            .get(owner)
            .and_then(|n| n.attr(k))
            .map(str::to_string)
    };
    let fail = |url: String, why: &str| Frame {
        owner,
        origin: if url.starts_with("about:") {
            parent_origin.clone()
        } else {
            origin_of(&url)
        },
        url,
        state: FrameState::Failed(why.to_string()),
        document: None,
    };
    let srcdoc = attr("srcdoc");
    let src = attr("src")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    // Against the parent document's base URL (`<base href>`).
    let frame_base = base.map(|b| doc.dom().base_url(b));
    let resolved = src.as_deref().map(|s| {
        frame_base
            .as_ref()
            .and_then(|b| b.join(s).ok())
            .map(|u| u.to_string())
    });
    let url = match (&srcdoc, &resolved) {
        (Some(_), _) => "about:srcdoc".to_string(),
        (None, Some(Some(u))) => u.clone(),
        (None, Some(None)) => src.clone().unwrap_or_default(),
        (None, None) => "about:blank".to_string(),
    };
    if depth > MAX_DEPTH {
        return fail(url, "frame nesting limit");
    }
    if *count >= MAX_FRAMES {
        return fail(url, "frame limit");
    }
    *count += 1;
    let inherits = srcdoc.is_some() || url == "about:blank";
    let sandbox = attr("sandbox");
    // A sandbox without `allow-same-origin` (its own or an ancestor's): opaque.
    let opaque = client.is_some_and(|c| c.clone().sandboxed(sandbox.as_deref()).opaque());
    // The frame's place in the page's tree, while it loads (removed if it fails).
    // A frame a script already gave a window keeps its place (its `about:blank` document
    // is replaced by the one loaded now).
    let mut added = false;
    let window = doc.layout(crate::Viewport::default()).frame_window(owner);
    let context = page.map(|p| {
        let entry = pageon_js::frames::FrameEntry {
            parent: Some(parent_context),
            owner: Some(owner),
            shadow: doc.dom().tree_scope(owner).is_some(),
            name: doc
                .dom()
                .get(owner)
                .and_then(|n| n.attr("name"))
                .unwrap_or_default()
                .to_string(),
            origin: if opaque {
                "null".into()
            } else if inherits {
                parent_origin.clone()
            } else {
                origin_of(&url)
            },
            engine: 0,
            realm: None,
            window: Some(window),
            outside: None,
        };
        let mut f = p.frames.borrow_mut();
        let at = f
            .entries
            .iter()
            .position(|e| e.owner == Some(owner) && e.parent == Some(parent_context));
        match at {
            Some(i) => {
                f.entries[i] = entry;
                u32::try_from(i).unwrap_or(u32::MAX)
            }
            None => {
                added = true;
                f.add(entry)
            }
        }
    });
    let start = crate::load::Start {
        parent: client,
        page: page.zip(context),
        sandbox: sandbox.as_deref(),
        ..Default::default()
    };
    let loaded = if inherits {
        let html = srcdoc.clone().unwrap_or_default();
        match (env, &client, page) {
            (Some(env), Some(parent), Some(_)) if options.scripts => crate::load::inline(
                &html,
                &url,
                parent_origin,
                parent,
                env,
                net,
                options.clone(),
                start,
            )
            .map_err(|e| e.to_string()),
            _ => Ok(crate::parse_without_frames(&html, &url)),
        }
    } else if chain.contains(&url) {
        Err("recursive frame".to_string())
    } else if !(url.starts_with("http://")
        || url.starts_with("https://")
        || url.starts_with("file:"))
    {
        Err(format!("unsupported frame URL {url}"))
    } else if let (Some(env), Some(client)) = (env, &client) {
        let delegate_tools = attr("allow").is_some_and(|a| {
            a.split(';')
                .any(|d| d.split_whitespace().next() == Some("tools"))
        });
        let start = crate::load::Start {
            parent: Some(client),
            delegate_tools,
            ..start
        };
        match crate::load::fetch(&url, env, net, options.clone(), start) {
            Ok(crate::load::Loaded::Page(d)) => Ok(*d),
            Ok(crate::load::Loaded::Download(_)) => Err("a download".to_string()),
            Err(e) => Err(e.to_string()),
        }
    } else {
        Err("no environment to load frames".to_string())
    };
    if loaded.is_err()
        && added
        && let Some(p) = page
    {
        p.frames.borrow_mut().entries.pop();
    }
    match loaded {
        Ok(mut child) => {
            child.context = context.unwrap_or(0);
            child.window.set(Some(window));
            Frame {
                owner,
                origin: if opaque {
                    "null".into()
                } else if inherits {
                    parent_origin.clone()
                } else {
                    origin_of(child.final_url())
                },
                url: if inherits {
                    url
                } else {
                    child.final_url().to_string()
                },
                state: FrameState::Loaded,
                document: Some(Box::new(child)),
            }
        }
        Err(why) => fail(url, &why),
    }
}

/// After a page's frames have loaded: scriptless documents of an origin that runs scripts
/// join its engine (so its other documents reach them), `load` fires at every loaded
/// `<iframe>` (deepest first), and the engines settle and deliver their messages.
pub(crate) fn connect(
    root: &mut Document,
    page: &Page,
    env: &dyn Env,
    net: &Rc<RefCell<Net>>,
    options: LoadOptions,
) {
    if root.frames.is_empty() {
        return;
    }
    join(root, page, env, net, options.clone());
    fire_loads(root);
    page.settle(env, options.settle_ms as f64);
    crate::tab::refresh(root);
}

/// Loads the frames of the `<iframe>`s scripts added to the top-level document after it loaded
/// (with a `src` or `srcdoc`; `about:blank` ones get their window from the engine), as
/// browsers load them after the script: each joins the page's frame tree (taking the place of
/// its `about:blank` window), its scripts run, and `load` fires at its `<iframe>`. `true` if
/// any was loaded.
pub(crate) fn load_inserted(
    root: &mut Document,
    page: &Page,
    env: &dyn Env,
    net: &Rc<RefCell<Net>>,
    options: &LoadOptions,
) -> bool {
    // The document as the scripts left it.
    crate::tab::refresh(root);
    let have: std::collections::HashSet<NodeId> = root.frames.iter().map(|f| f.owner).collect();
    let wanted: Vec<NodeId> = iframes(root)
        .into_iter()
        .filter(|o| !have.contains(o))
        .filter(|&o| {
            root.dom().get(o).is_some_and(|n| {
                n.attr("srcdoc").is_some()
                    || n.attr("src").is_some_and(|s| {
                        let s = s.trim();
                        !s.is_empty() && !s.eq_ignore_ascii_case("about:blank")
                    })
            })
        })
        .collect();
    if wanted.is_empty() {
        return false;
    }
    let origin = origin_of(root.final_url());
    let base = Url::parse(root.final_url()).ok();
    let client = root
        .client
        .clone()
        .or_else(|| base.as_ref().map(Client::top));
    let chain = vec![root.final_url().to_string()];
    let mut count = root.frames.len();
    let mut loaded = Vec::new();
    send_ahead(
        root,
        &wanted,
        &Parent {
            origin: &origin,
            base: base.as_ref(),
            client: client.as_ref(),
            chain: &chain,
            context: root.context,
        },
        Loading {
            env: Some(env),
            net,
            options,
            page: Some(page),
        },
    );
    for owner in wanted {
        let frame = load_one(
            root,
            owner,
            &Parent {
                origin: &origin,
                base: base.as_ref(),
                client: client.as_ref(),
                chain: &chain,
                context: root.context,
            },
            1,
            &mut count,
            Loading {
                env: Some(env),
                net,
                options,
                page: Some(page),
            },
        );
        if frame.state == FrameState::Loaded {
            loaded.push(owner);
        }
        root.frames.push(frame);
    }
    join(root, page, env, net, options.clone());
    if let Some(live) = &root.live {
        for owner in &loaded {
            live.engine.borrow_mut().fire(
                live.realm,
                pageon_js::Target::Node(*owner),
                "load",
                false,
            );
        }
    }
    page.settle(env, options.settle_ms as f64);
    crate::tab::refresh(root);
    true
}

fn join(
    doc: &mut Document,
    page: &Page,
    env: &dyn Env,
    net: &Rc<RefCell<Net>>,
    options: LoadOptions,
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
            join(d, page, env, net, options.clone());
        }
    }
}

/// Fires the window `load` each document held back for its frames, deepest first, once they
/// have loaded (or failed), with `readyState` complete; `true` if any fired.
pub(crate) fn finish_loads(doc: &mut Document) -> bool {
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

fn fire_loads(doc: &mut Document) {
    for f in &mut doc.frames {
        if let Some(d) = f.document.as_deref_mut() {
            fire_loads(d);
        }
    }
    if let Some(live) = &doc.live {
        for f in &doc.frames {
            if f.state == FrameState::Loaded {
                live.engine.borrow_mut().fire(
                    live.realm,
                    pageon_js::Target::Node(f.owner),
                    "load",
                    false,
                );
            }
        }
    }
}
