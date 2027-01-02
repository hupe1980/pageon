//! Running a document's scripts while it loads: classic scripts at their parse position, then
//! `defer`/`async` scripts in document order, `DOMContentLoaded`, `load`, and settling on the
//! virtual clock. Everything the scripts fetch goes through the same `Env`.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use pageon_dom::{Dom, NodeData, NodeId, ParseOptions, Parser, Step, encoding};
use pageon_env::Env;
use pageon_js::policy::{pass_of, read_head};
use pageon_js::realm::Target;
use pageon_js::{Engine, Limits, PageError, PageErrorKind, RealmConfig, ScriptKind};
use pageon_layout::Stylesheet;
use pageon_net::{Client, Dest, FetchRequest, Net};
use url::Url;

/// What running a document's scripts produced.
pub(crate) struct Ran {
    pub(crate) dom: Dom,
    pub(crate) stylesheets: Vec<Stylesheet>,
    pub(crate) stylesheets_failed: usize,
    pub(crate) errors: Vec<PageError>,
    pub(crate) scripts: usize,
    pub(crate) pending_timers: usize,
    pub(crate) virtual_ms: u64,
    pub(crate) modals: Vec<NodeId>,
    pub(crate) defined: Vec<NodeId>,
    pub(crate) listening: pageon_js::Listening,
    pub(crate) focused: Option<NodeId>,
    pub(crate) scroll: crate::Scroll,
    pub(crate) pending_requests: usize,
    pub(crate) navigation: Option<pageon_js::NavRequest>,
    pub(crate) dialogs: Vec<pageon_js::Dialog>,
    pub(crate) popups: Vec<String>,
    /// The running engine, when kept (tabs).
    pub(crate) live: Option<crate::LiveDoc>,
}

/// A script that runs after parsing, in document order (`defer` classic and module scripts).
enum Deferred {
    Classic(NodeId, Url),
    /// A module script: its URL (`src`, or the document URL for inline text) and inline text.
    Module(NodeId, Url, Option<String>),
}

struct Run<'e> {
    engine: Rc<RefCell<Engine>>,
    realm: usize,
    dom: Rc<RefCell<Dom>>,
    base: Url,
    client: Client,
    env: &'e dyn Env,
    net: Rc<RefCell<Net>>,
    now: u64,
    deferred: Vec<Deferred>,
    inline: usize,
    sheets_seen: HashSet<NodeId>,
    stylesheets: Vec<Stylesheet>,
    stylesheets_failed: usize,
    /// Parsed `<link rel=stylesheet>`s fetched, and whether they loaded: each gets its `load`
    /// or `error` event once parsing ends (`onload="this.media='all'"` applies a sheet).
    sheet_events: Vec<(NodeId, bool)>,
}

impl Run<'_> {
    /// Fetches stylesheets parsed so far (scripts may read styles and geometry).
    fn sync_stylesheets(&mut self) {
        let mut styles = Vec::new();
        let links: Vec<(NodeId, String)> = {
            let dom = self.dom.borrow();
            dom.traverse(dom.root())
                .filter_map(|e| match e {
                    pageon_dom::Edge::Enter(id)
                        if dom.get(id).is_some_and(|n| n.is_html("style")) =>
                    {
                        if self.sheets_seen.insert(id) {
                            styles.push(id);
                        }
                        None
                    }
                    // Links a script inserted are loaded by the engine.
                    pageon_dom::Edge::Enter(id)
                        if !self.sheets_seen.contains(&id) && dom.cssom_text(id).is_none() =>
                    {
                        let n = dom.get(id)?;
                        let rel = n.attr("rel").unwrap_or_default().to_ascii_lowercase();
                        (n.is_html("link")
                            && rel.split_ascii_whitespace().any(|t| t == "stylesheet")
                            && !rel.contains("alternate"))
                        .then(|| (id, n.attr("href").unwrap_or_default().to_string()))
                    }
                    _ => None,
                })
                .collect()
        };
        if links.is_empty() && styles.is_empty() {
            return;
        }
        let loaded = self.stylesheets.len();
        for (id, href) in links {
            self.sheets_seen.insert(id);
            let base = self.dom.borrow().base_url(&self.base);
            let Ok(url) = base.join(href.trim()) else {
                self.stylesheets_failed += 1;
                self.sheet_events.push((id, false));
                continue;
            };
            let mut req = FetchRequest::subresource(url, Dest::Style, self.client.clone());
            let node = self.dom.borrow();
            req.pass.referrer = node.get(id).and_then(pageon_js::policy::referrer_of);
            drop(node);
            let mut engine = self.engine.borrow_mut();
            let res = engine.get(&self.net, req, self.env, self.now);
            drop(engine);
            match res {
                Ok(r) if (200..300).contains(&r.status) => {
                    let charset = r
                        .header("content-type")
                        .and_then(encoding::charset_param)
                        .unwrap_or("utf-8");
                    let (css, _) = encoding::decode(&r.body, Some(charset));
                    let css = pageon_layout::imports::absolute(&css, &r.url);
                    self.stylesheets.push(Stylesheet::new(id, css));
                    self.sheet_events.push((id, true));
                }
                _ => {
                    self.stylesheets_failed += 1;
                    self.sheet_events.push((id, false));
                }
            }
        }
        let imported = crate::load::fetch_imports(
            &mut self.dom.borrow_mut(),
            &styles,
            &self.stylesheets[loaded..],
            &self.client,
            self.env,
            &self.net,
            self.now,
            Some(&self.engine),
        );
        if self.stylesheets.len() == loaded && !imported {
            return;
        }
        if let Some(r) = self.engine.borrow().realm(self.realm).cloned() {
            let mut st = r.st.borrow_mut();
            st.stylesheets.clone_from(&self.stylesheets);
            st.mutations += 1;
        }
    }

    /// Fetches an external script's text.
    fn fetch_script(&mut self, url: &Url, node: NodeId) -> Option<String> {
        let mut req = FetchRequest::subresource(url.clone(), Dest::Script, self.client.clone());
        req.pass = pass_of(&self.dom.borrow(), node, true);
        let mut engine = self.engine.borrow_mut();
        let res = engine.get(&self.net, req, self.env, self.now);
        drop(engine);
        match res {
            Err(e) if e.by_policy() => None,
            Ok(r) if (200..300).contains(&r.status) => {
                let charset = r
                    .header("content-type")
                    .and_then(encoding::charset_param)
                    .unwrap_or("utf-8");
                Some(encoding::decode(&r.body, Some(charset)).0)
            }
            Ok(r) => {
                self.engine.borrow_mut().report_in(
                    self.realm,
                    PageErrorKind::Load,
                    format!("script failed to load: HTTP {}", r.status),
                    url.as_str(),
                );
                None
            }
            Err(e) => {
                self.engine.borrow_mut().report_in(
                    self.realm,
                    PageErrorKind::Load,
                    format!("script failed to load: {e}"),
                    url.as_str(),
                );
                None
            }
        }
    }

    /// Fetches and runs the external classic script `node`, then tells the element how it went.
    fn external(&mut self, url: &Url, node: NodeId) {
        let code = self.fetch_script(url, node);
        let mut engine = self.engine.borrow_mut();
        if let Some(code) = &code {
            engine.run_script(self.realm, code, url.as_str(), Some(node));
        }
        let kind = if code.is_some() { "load" } else { "error" };
        engine.fire(self.realm, Target::Node(node), kind, false);
    }

    /// Applies what the parsed `<head>` says of the document's policies.
    fn read_head(&self) {
        read_head(&mut self.dom.borrow_mut(), &self.client);
    }

    /// A script element reached by the parser.
    fn script(&mut self, node: NodeId) {
        self.read_head();
        let (k, src, deferred, text, started, nomodule) = {
            let dom = self.dom.borrow();
            let Some(n) = dom.get(node) else { return };
            let started = self
                .engine
                .borrow()
                .realm(self.realm)
                .is_some_and(|r| r.st.borrow().started_scripts.contains(&node));
            let text: String = dom
                .children(node)
                .filter_map(|c| match &dom.get(c)?.data {
                    NodeData::Text(t) => Some(t.clone()),
                    _ => None,
                })
                .collect();
            let src = n.attr("src").map(str::to_string);
            let deferred =
                src.is_some() && (n.attr("defer").is_some() || n.attr("async").is_some());
            (
                pageon_js::script_kind(n),
                src,
                deferred,
                text,
                started,
                n.attr("nomodule").is_some(),
            )
        };
        if started {
            return;
        }
        if let Some(r) = self.engine.borrow().realm(self.realm).cloned() {
            let mut st = r.st.borrow_mut();
            st.started_scripts.insert(node);
            if st.scripting_disabled() {
                return;
            }
        }
        let base = self.dom.borrow().base_url(&self.base);
        let joined = match src.as_deref().map(|s| base.join(s.trim())) {
            Some(Ok(u)) => Some(u),
            Some(Err(_)) => {
                self.engine.borrow_mut().report_in(
                    self.realm,
                    PageErrorKind::Load,
                    "invalid script URL",
                    src.unwrap_or_default(),
                );
                return;
            }
            None => None,
        };
        let pass = pass_of(&self.dom.borrow(), node, true);
        let may_run = |text: &str| self.engine.borrow().may_run(self.realm, text, &pass);
        match k {
            ScriptKind::Data => {}
            // Module-supporting browsers skip `nomodule` scripts (the legacy bundle).
            ScriptKind::Classic if nomodule => {}
            // Module scripts run after parsing, in document order with `defer` scripts.
            ScriptKind::Module => {
                let inline = joined.is_none().then_some(text);
                let url = joined.unwrap_or_else(|| self.base.clone());
                self.deferred.push(Deferred::Module(node, url, inline));
            }
            ScriptKind::ImportMap => match joined {
                Some(url) => self.engine.borrow_mut().report_in(
                    self.realm,
                    PageErrorKind::Unsupported,
                    "External import maps are not supported",
                    url.as_str(),
                ),
                None if may_run(&text) => self
                    .engine
                    .borrow_mut()
                    .register_import_map(self.realm, &text),
                None => {}
            },
            ScriptKind::Classic => match joined {
                Some(url) => {
                    if deferred {
                        self.deferred.push(Deferred::Classic(node, url));
                    } else {
                        self.sync_stylesheets();
                        self.external(&url, node);
                    }
                }
                None if !may_run(&text) => {}
                None => {
                    self.inline += 1;
                    self.sync_stylesheets();
                    // Inline scripts are named by their document, as browsers name them.
                    let name = self
                        .engine
                        .borrow()
                        .realm(self.realm)
                        .map(|r| r.st.borrow().url.clone())
                        .unwrap_or_else(|| format!("<inline #{}>", self.inline));
                    self.engine
                        .borrow_mut()
                        .run_script(self.realm, &text, &name, Some(node));
                }
            },
        }
        // Scripts this one inserted, and imports it started, run before parsing goes on.
        self.engine.borrow_mut().run_scripts(self.env);
    }
}

/// The settings of a document's realm (its `crypto` key: 256 bits through the seam, the OS
/// live, the recording in replay, separate from `Math.random`'s seed).
fn config(
    client: &Client,
    env: &dyn Env,
    net: &Rc<RefCell<Net>>,
    (url, origin): (&str, &str),
    options: &crate::LoadOptions,
) -> Result<RealmConfig, pageon_env::NetError> {
    let mut crypto_key = [0u8; 32];
    for chunk in crypto_key.chunks_mut(8) {
        chunk.copy_from_slice(&env.random_u64()?.to_le_bytes());
    }
    Ok(RealmConfig {
        url: url.to_string(),
        origin: origin.to_string(),
        navigator: env.profile().navigator(),
        viewport: options.viewport,
        stylesheets: Vec::new(),
        client: client.clone(),
        net: net.clone(),
        accept_dialogs: options.dialogs == crate::DialogPolicy::Accept,
        crypto_key,
    })
}

/// The settings of a service worker that serves the document of `client`.
pub(crate) fn worker(
    client: &Client,
    v: &pageon_net::service_workers::Version,
    env: &dyn Env,
    net: &Rc<RefCell<Net>>,
    options: &crate::LoadOptions,
) -> Result<RealmConfig, pageon_env::NetError> {
    let client = pageon_js::worker_client(client, v);
    let origin = v.url.origin().ascii_serialization();
    config(&client, env, net, (v.url.as_str(), &origin), options)
}

/// The engine `origin` has in the page, or a new one, which the page then keeps for that
/// origin, and the time since `started` if it was made now.
pub(crate) fn engine(
    page: Option<&crate::frames::Page>,
    origin: &str,
    env: &dyn Env,
    started: u64,
) -> Result<(Rc<RefCell<Engine>>, u64), pageon_env::NetError> {
    if let Some(e) = page
        .filter(|_| origin != "null")
        .and_then(|p| p.engine(origin))
    {
        return Ok((e, 0));
    }
    let now = env.now_ms()?;
    let seed = env.random_u64()?;
    startup_snapshot();
    let e = Rc::new(RefCell::new(Engine::new(now, seed, Limits::default())));
    if let Some(p) = page {
        let top = p.frames.borrow().entries[0].origin.clone();
        e.borrow_mut().share_code(&top, origin);
        // Every opaque origin is its own: its engine is never shared.
        let key = if origin == "null" {
            format!("null#{}", p.engines.borrow().len())
        } else {
            origin.to_string()
        };
        p.engines.borrow_mut().insert(key, e.clone());
    }
    Ok((e, now.saturating_sub(started)))
}

/// Adds a document's realm to the engine of its origin. Places it in the page's frame tree. `started`:
/// when the navigation began.
fn realm(
    dom: &Rc<RefCell<Dom>>,
    client: &Client,
    env: &dyn Env,
    net: &Rc<RefCell<Net>>,
    options: &crate::LoadOptions,
    start: &crate::load::Start<'_>,
    (url, origin, started): (&str, &str, u64),
) -> Result<(Rc<RefCell<Engine>>, usize), pageon_env::NetError> {
    let (engine, took) = self::engine(start.page.map(|(p, _)| p), origin, env, started)?;
    let cfg = config(client, env, net, (url, origin), options)?;
    // The document whose place it takes, if this engine ran it: it gets its window object.
    let before = start.page.and_then(|(p, context)| {
        let (e, realm) = p.frames.borrow().entries.get(context as usize)?.before?;
        (e == engine.borrow().id()).then_some(realm)
    });
    let realm = engine
        .borrow_mut()
        .add_realm_after(dom.clone(), cfg, before);
    if let Some((p, context)) = start.page {
        let id = engine.borrow().id();
        p.frames.borrow_mut().run_by(context, id, realm);
        engine
            .borrow_mut()
            .set_frame(realm, p.frames.clone(), context);
    }
    engine.borrow_mut().took(realm, took);
    if let Some((at, by)) = &start.history {
        engine
            .borrow_mut()
            .arrive(realm, (*at).clone(), by.cloned());
    }
    Ok((engine, realm))
}

/// Whether any element has an inline event handler (`onload="…"`).
fn has_inline_handlers(dom: &Dom) -> bool {
    dom.traverse(dom.root()).any(|e| match e {
        pageon_dom::Edge::Enter(n) => dom
            .get(n)
            .is_some_and(|x| x.attrs().iter().any(|a| a.local_name().starts_with("on"))),
        pageon_dom::Edge::Leave(_) => false,
    })
}

/// Whether the document has something to read or to use before its deferred scripts ran: a
/// heading with text, a link, a button or a field. A word like "Loading" is not enough.
fn readable(dom: &Dom) -> bool {
    let (mut left_out, mut headings) = (0usize, 0usize);
    for e in dom.traverse(dom.root()) {
        let (enters, id) = match e {
            pageon_dom::Edge::Enter(id) => (true, id),
            pageon_dom::Edge::Leave(id) => (false, id),
        };
        let Some(n) = dom.get(id) else { continue };
        let is = |tags: &[&str]| tags.iter().any(|t| n.is_html(t));
        let count = |c: &mut usize| if enters { *c += 1 } else { *c -= 1 };
        if is(&["script", "style", "template", "noscript"]) || n.attr("hidden").is_some() {
            count(&mut left_out);
        } else if is(&["h1", "h2", "h3", "h4", "h5", "h6"]) {
            count(&mut headings);
        }
        if !enters || left_out > 0 {
            continue;
        }
        let hidden = || {
            n.attr("type")
                .is_some_and(|t| t.eq_ignore_ascii_case("hidden"))
        };
        if is(&["button", "select", "textarea"])
            || (is(&["a"]) && n.attr("href").is_some())
            || (is(&["input"]) && !hidden())
            || matches!(&n.data, NodeData::Text(t) if headings > 0 && !t.trim().is_empty())
        {
            return true;
        }
    }
    false
}

/// The URL and origin of a document: its client's, or what it inherits (`about:srcdoc`).
fn identity(client: &Client, start: &crate::load::Start<'_>) -> (String, String) {
    // A sandbox without `allow-same-origin`: an opaque origin.
    let opaque = client.opaque().then(|| "null".to_string());
    match start.inherit {
        Some((url, origin)) => (
            url.to_string(),
            opaque.unwrap_or_else(|| origin.to_string()),
        ),
        None => (
            client.url.to_string(),
            opaque.unwrap_or_else(|| crate::frames::origin_of(client.url.as_str())),
        ),
    }
}

/// Parses `text` as the document at `url`, running its scripts; timers run once the page
/// settles ([`crate::frames::run`]). A page without
/// scripts or inline handlers never starts the JavaScript engine, unless its origin already
/// runs one in the page (its frames and windows can then reach it). The running engine is
/// returned for the page's frames and tabs.
pub(crate) fn run(
    text: &str,
    client: &Client,
    env: &dyn Env,
    net: &Rc<RefCell<Net>>,
    now: u64,
    options: crate::LoadOptions,
    start: crate::load::Start<'_>,
) -> Result<Ran, pageon_env::NetError> {
    let init: Vec<&crate::load::InitScript> = options
        .init_scripts
        .iter()
        .filter(|s| s.world.is_none())
        .filter(|s| s.urls.is_empty() || s.urls.iter().any(|p| p.takes(client.url.as_str())))
        .collect();
    let url = &client.url;
    let (doc_url, origin) = identity(client, &start);
    if let Some((p, context)) = start.page
        && let Some(e) = p.frames.borrow_mut().entries.get_mut(context as usize)
    {
        e.origin.clone_from(&origin);
    }
    let mut parser = Parser::new(ParseOptions { scripting: true });
    let dom = parser.dom();
    parser.feed(text);
    let begin = |dom: &Rc<RefCell<Dom>>| -> Result<Run<'_>, pageon_env::NetError> {
        let (engine, realm) = realm(
            dom,
            client,
            env,
            net,
            &options,
            &start,
            (&doc_url, &origin, now),
        )?;
        // The client's functions and scripts, before any of the document's own.
        for name in &options.bindings {
            engine.borrow_mut().add_binding(realm, name);
        }
        for s in &init {
            let name = format!("pageon-init-script-{}", s.id);
            engine
                .borrow_mut()
                .as_client(realm, |e| e.run_script(realm, &s.source, &name, None));
        }
        Ok(Run {
            engine,
            realm,
            dom: dom.clone(),
            base: client.base().clone(),
            client: client.clone(),
            env,
            net: net.clone(),
            now,
            deferred: Vec::new(),
            inline: 0,
            sheets_seen: HashSet::new(),
            stylesheets: Vec::new(),
            stylesheets_failed: 0,
            sheet_events: Vec::new(),
        })
    };
    let joins = start.page.is_some_and(|(p, _)| p.engine(&origin).is_some())
        || !init.is_empty()
        || !options.bindings.is_empty();
    let mut run: Option<Run<'_>> = if joins { Some(begin(&dom)?) } else { None };
    if let Some(r) = run.as_ref() {
        r.engine.borrow().set_parsing(r.realm, true);
    }
    while let Step::Script(node) = parser.step() {
        if run.is_none() {
            let r = begin(&dom)?;
            r.engine.borrow().set_parsing(r.realm, true);
            run = Some(r);
        }
        if let Some(r) = run.as_mut() {
            // Custom elements parsed since the last script are constructed now.
            r.engine.borrow_mut().parsed(r.realm);
            r.script(node);
            // What the script wrote is parsed next, right after it.
            let written = r.engine.borrow().take_written(r.realm);
            parser.write(&written);
        }
    }
    drop(parser.finish());
    read_head(&mut dom.borrow_mut(), client);
    if let Some(r) = run.as_ref() {
        r.engine.borrow().set_parsing(r.realm, false);
    }
    if let Some(r) = run.as_mut() {
        r.engine.borrow_mut().parsed(r.realm);
    }
    if run.is_none() && has_inline_handlers(&dom.borrow()) {
        run = Some(begin(&dom)?);
    }
    let Some(mut r) = run else {
        let mut dom =
            Rc::try_unwrap(dom).map_or_else(|shared| shared.borrow().clone(), RefCell::into_inner);
        let (stylesheets, stylesheets_failed) =
            crate::load::fetch_stylesheets(&mut dom, client, env, net, now);
        return Ok(Ran {
            dom,
            stylesheets,
            stylesheets_failed,
            errors: Vec::new(),
            scripts: 0,
            pending_timers: 0,
            virtual_ms: 0,
            modals: Vec::new(),
            defined: Vec::new(),
            listening: pageon_js::Listening::default(),
            focused: None,
            scroll: crate::Scroll::default(),
            pending_requests: 0,
            navigation: None,
            dialogs: Vec::new(),
            popups: Vec::new(),
            live: None,
        });
    };
    let realm = r.realm;
    r.sync_stylesheets();
    let engine = r.engine.clone();
    engine.borrow_mut().set_ready_state(realm, "interactive");
    if !r.deferred.is_empty() && readable(&dom.borrow()) {
        net.borrow().hurry_scripts(env, client.frame_id);
    }
    for d in std::mem::take(&mut r.deferred) {
        match d {
            Deferred::Classic(node, url) => r.external(&url, node),
            Deferred::Module(node, url, inline) => {
                r.sync_stylesheets();
                let pass = pass_of(&dom.borrow(), node, true);
                engine.borrow_mut().run_module(
                    realm,
                    &url,
                    inline.as_deref(),
                    Some(node),
                    &pass,
                    env,
                );
            }
        }
        engine.borrow_mut().run_scripts(env);
    }
    // Every parsed stylesheet link is fetched by now; each says whether it loaded.
    r.sync_stylesheets();
    for (id, loaded) in std::mem::take(&mut r.sheet_events) {
        let kind = if loaded { "load" } else { "error" };
        engine
            .borrow_mut()
            .fire(realm, Target::Node(id), kind, false);
    }
    engine.borrow_mut().run_scripts(env);
    let root = dom.borrow().root();
    // In a page, a document's `load` waits for its frames, which load after it parsed.
    let load_pending = start.page.is_some() && {
        let d = dom.borrow();
        d.traverse(root).any(|x| match x {
            pageon_dom::Edge::Enter(id) => d.get(id).is_some_and(|n| n.is_html("iframe")),
            pageon_dom::Edge::Leave(_) => false,
        })
    };
    let mut e = engine.borrow_mut();
    e.fire(realm, Target::Node(root), "DOMContentLoaded", true);
    e.load_images(realm);
    if !load_pending {
        e.set_ready_state(realm, "complete");
        e.fire(realm, Target::Window, "load", false);
    }
    // A service worker that controls the page may have a new version.
    e.renew(realm);
    // A URL with a fragment opens scrolled to its target.
    if let Some(f) = url.fragment() {
        e.scroll_to_fragment(realm, f);
    }
    let scroll = crate::Scroll::of(&e, realm);
    let (modals, defined, focused) = e
        .realm(realm)
        .map(|x| {
            let st = x.st.borrow();
            (
                st.modals.clone(),
                st.custom.defined(),
                x.dom.borrow().focused(),
            )
        })
        .unwrap_or_default();
    let listening = e.listening(realm);
    let errors = e.errors_of(realm);
    let scripts = e.scripts_run();
    let (navigation, dialogs, popups) = e.take_requests(realm);
    drop(e);
    let Run {
        stylesheets,
        stylesheets_failed,
        ..
    } = r;
    let snapshot = dom.borrow().clone();
    Ok(Ran {
        dom: snapshot,
        stylesheets,
        stylesheets_failed,
        errors,
        scripts,
        pending_timers: 0,
        virtual_ms: 0,
        modals,
        defined,
        listening,
        focused,
        scroll,
        pending_requests: 0,
        navigation,
        dialogs,
        popups,
        live: Some(crate::LiveDoc {
            engine,
            realm,
            dom,
            load_pending: std::cell::Cell::new(load_pending),
        }),
    })
}

/// Starts a running engine for a document loaded without one (no scripts), so a tab can act
/// on it, or adds its realm to the engine its origin runs in the page.
pub(crate) fn start_live(
    doc: &crate::Document,
    env: &dyn Env,
    net: &Rc<RefCell<Net>>,
    options: crate::LoadOptions,
    page: Option<&crate::frames::Page>,
) -> Result<crate::LiveDoc, pageon_env::NetError> {
    let Some(client) = doc
        .client
        .clone()
        .or_else(|| Url::parse(&doc.final_url).ok().map(|u| Client::top(&u)))
    else {
        return Err(pageon_env::NetError::Io(format!(
            "{} is not a URL",
            doc.final_url
        )));
    };
    let dom = Rc::new(RefCell::new(doc.dom.clone()));
    read_head(&mut dom.borrow_mut(), &client);
    let origin = page
        .and_then(|p| {
            p.frames
                .borrow()
                .entries
                .get(doc.context as usize)
                .map(|e| e.origin.clone())
        })
        .unwrap_or_else(|| crate::frames::origin_of(client.url.as_str()));
    let at = page.and_then(|p| p.steps.borrow().at(&p.way(doc.context)));
    let start = crate::load::Start {
        page: page.map(|p| (p, doc.context)),
        history: at.as_ref().map(|at| (at, None)),
        ..Default::default()
    };
    let (engine, realm) = realm(
        &dom,
        &client,
        env,
        net,
        &options,
        &start,
        (&doc.final_url, &origin, 0),
    )?;
    engine.borrow_mut().took(realm, doc.summary.ms);
    if let Some(r) = engine.borrow().realm(realm) {
        let mut st = r.st.borrow_mut();
        st.stylesheets.clone_from(&doc.stylesheets);
        st.ready_state = "complete";
        st.milestones = pageon_js::Milestones::passed(r.arrival.get());
        st.autofocus.done = true;
        st.mutations += 1;
    }
    Ok(crate::LiveDoc {
        engine,
        realm,
        dom,
        load_pending: std::cell::Cell::new(false),
    })
}

/// Starts engines from the V8 startup snapshot this build embeds (made by build.rs; empty in
/// a cross build, where engines build everything as before).
pub(crate) fn startup_snapshot() {
    static BLOB: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/v8.snap"));
    if !BLOB.is_empty() {
        pageon_js::snapshot::install(BLOB);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_page_with_something_to_use_is_readable() {
        let readable = |html: &str| {
            let scripting = pageon_dom::ParseOptions { scripting: true };
            super::readable(&pageon_dom::parse_document(html, scripting))
        };
        for yes in [
            "<h1><span>Title</span></h1>",
            "<a href=/x>x</a>",
            "<button>Go</button>",
            "<input name=q>",
        ] {
            assert!(readable(yes), "{yes}");
        }
        for no in [
            "<div id=root>Loading</div>",
            "<h1> </h1>",
            "<a>x</a>",
            "<input type=Hidden>",
            "<noscript><h1>Turn on scripts</h1></noscript>",
            "<template><button>Go</button></template>",
            "<div hidden><button>Go</button></div>",
        ] {
            assert!(!readable(no), "{no}");
        }
    }
}
