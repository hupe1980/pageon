//! Loading a page: URL → (redirects) → bytes → encoding → document, all through one `Env`.

use std::cell::RefCell;
use std::rc::Rc;

use pageon_dom::{ParseOptions, encoding};
use pageon_env::Env;
use pageon_net::service_workers::{Registration, Version};
use pageon_net::{Client, Dest, FetchRequest, Net, ServiceWorkers};
use url::Url;

use crate::{Document, Encoding, LoadError, Summary, Visibility};

/// Options of a load.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct LoadOptions {
    /// Maximum redirects followed.
    pub max_redirects: usize,
    /// Run the page's scripts.
    pub scripts: bool,
    /// Virtual time (ms) a page may settle for after `load`: timers due later stay pending.
    pub settle_ms: u64,
    /// Allow requests to the private network (loopback, `localhost`, private and link-local
    /// addresses). Off by default: a page cannot reach the services next to the agent.
    pub allow_private_network: bool,
    /// Allow direct access to selected loopback destinations.
    pub loopback: pageon_env::Loopback,
    /// How `alert`/`confirm`/`prompt` are answered (they never block).
    pub dialogs: DialogPolicy,
    /// Respect robots.txt (RFC 9309, product token `pageon`) for the tab's top-level
    /// documents. Off by default, like browsers: robots.txt addresses crawlers, and a crawl
    /// ([`crate::crawl`]) respects it unless told otherwise.
    pub robots: bool,
    /// Let the caller open `file:` URLs as top-level pages. On by default (an operator naming a
    /// file); the agent-facing servers turn it off unless started with `--allow-files`, so a
    /// hijacked agent cannot open the disk. Web pages never load `file:` URLs either way.
    pub allow_files: bool,
    /// Ask for Markdown first (`Accept: text/markdown`, as sites offering Markdown for agents
    /// answer): for read-only crawls only. A Markdown answer is labelled `server-markdown`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub prefer_markdown: bool,
    /// The size of the tab's window. [`crate::Action::Resize`] changes it.
    #[serde(default, skip_serializing_if = "is_default")]
    pub viewport: crate::Viewport,
    /// Client code run in every new document before its own scripts (CDP
    /// `Page.addScriptToEvaluateOnNewDocument`, BiDi `script.addPreloadScript`), in order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub init_scripts: Vec<InitScript>,
    /// Functions of a client on the global of every new document, there before any script
    /// (CDP `Runtime.addBinding`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub bindings: Vec<String>,
    /// Load documents without the content security policies they declare (CDP
    /// `Page.setBypassCSP`). Off by default; a page cannot ask for it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bypass_csp: bool,
    /// What service workers do. On by default, as in a browser; a load that is not kept
    /// ([`load`], [`crate::crawl`], `pageon fetch`) installs none.
    pub service_workers: ServiceWorkers,
}

fn is_default(v: &crate::Viewport) -> bool {
    *v == crate::Viewport::default()
}

/// A script a protocol client registered to run in every new document.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct InitScript {
    /// The registration's identifier.
    pub id: String,
    /// JavaScript source.
    pub source: String,
    /// The isolated world it runs in (`None`: the page's main world, before its scripts).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub world: Option<String>,
    /// The addresses it runs at (`https://*.example/*`). Empty: all.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) urls: Vec<crate::scripted::Pattern>,
}

/// How page dialogs are answered.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DialogPolicy {
    /// `confirm` → `false`, `prompt` → `null` (as Playwright does by default).
    #[default]
    Dismiss,
    /// `confirm` → `true`, `prompt` → its default value.
    Accept,
}

impl Default for LoadOptions {
    fn default() -> Self {
        Self {
            max_redirects: 20,
            scripts: true,
            settle_ms: 1000,
            allow_private_network: false,
            loopback: Default::default(),
            dialogs: DialogPolicy::Dismiss,
            robots: false,
            allow_files: false,
            prefer_markdown: false,
            viewport: crate::Viewport::default(),
            init_scripts: Vec::new(),
            bindings: Vec::new(),
            bypass_csp: false,
            service_workers: ServiceWorkers::On,
        }
    }
}

impl LoadOptions {
    /// These options for a target the operator typed: a local file opens because it was named
    /// (never use this for a URL an agent chose).
    #[must_use]
    pub fn for_target(mut self, target: &str) -> Self {
        self.allow_files |= to_url(&resolve_target(target)).is_ok_and(|u| u.scheme() == "file");
        self
    }
}

/// Resolve an operator-supplied target before entering the cage. A host shorthand
/// conveys no authority to connect to a private address.
pub fn resolve_target(input: &str) -> String {
    resolve_input(input, true).unwrap_or_else(|_| input.to_owned())
}

/// Interpret agent inputs in the server process. With files disabled, never
/// probe the filesystem, expand a home directory or expose the server's cwd.
pub(crate) fn resolve_input(input: &str, files: bool) -> Result<String, LoadError> {
    if input.contains("://") || input.starts_with("about:") || input.starts_with("download:") {
        return Ok(input.to_owned());
    }
    let path = std::path::Path::new(input);
    if files
        && let Some(relative) = input.strip_prefix("~/")
        && let Some(home) = std::env::home_dir()
    {
        return Ok(home
            .join(relative.trim_start_matches('/'))
            .to_string_lossy()
            .into_owned());
    }
    // Only ambiguous bare targets need a file check. An explicit path wins
    // even if the file is absent, so typos cannot become network requests.
    let authority = input.split(['/', '?', '#']).next().unwrap_or_default();
    let host = authority.split(':').next().unwrap_or_default();
    let doc = matches!(
        host.to_ascii_lowercase().rsplit('.').next(),
        Some("html" | "htm" | "xhtml" | "pdf" | "md" | "markdown" | "txt" | "json" | "xml" | "svg")
    );
    let bare = !doc
        && !authority.contains('@')
        && !authority.contains('\\')
        && (host.eq_ignore_ascii_case("localhost")
            || (host.contains('.') && !host.starts_with('.'))
            || authority.starts_with('['));
    if bare
        && !(files && path.exists())
        && let Ok(url) = Url::parse(&format!("https://{input}"))
        && url.host().is_some()
    {
        let scheme = if crate::Loopback::Any.allows(&url) {
            "http"
        } else {
            "https"
        };
        return Ok(format!("{scheme}://{input}"));
    }
    if !bare && Url::parse(input).is_ok() {
        return Ok(input.to_owned());
    }
    if !files {
        return Err(LoadError::LocalFilesOff(input.to_owned()));
    }
    if let Some(url) = file_with_query(input) {
        return Ok(url.into());
    }
    std::path::absolute(path)
        .map(|p| p.to_string_lossy().into_owned())
        .map_err(|e| LoadError::Io(e.to_string()))
}

/// The `file:` URL of `page.html?x=1#top`: a file named exactly like the input wins.
fn file_with_query(input: &str) -> Option<Url> {
    let end = input.find(['?', '#'])?;
    let (path, rest) = input.split_at(end);
    if std::path::Path::new(input).exists() || !std::path::Path::new(path).exists() {
        return None;
    }
    let mut url = Url::from_file_path(std::path::absolute(path).ok()?).ok()?;
    let (query, fragment) = match rest.split_once('#') {
        Some((q, f)) => (q, Some(f)),
        None => (rest, None),
    };
    url.set_query(query.strip_prefix('?'));
    url.set_fragment(fragment);
    Some(url)
}

fn to_url(input: &str) -> Result<Url, LoadError> {
    let invalid = |reason: String| LoadError::InvalidUrl {
        input: input.to_string(),
        reason,
    };
    if let Ok(u) = Url::parse(input) {
        // A Windows drive letter or a scheme-looking path is not a URL scheme.
        if u.scheme().len() > 1 {
            return match u.scheme() {
                "http" | "https" | "file" | "data" => Ok(u),
                "about" if u.as_str() == "about:blank" => Ok(u),
                s => Err(LoadError::UnsupportedScheme(s.to_string())),
            };
        }
    }
    if input.contains("://") {
        return Err(invalid("malformed URL".into()));
    }
    if let Some(url) = file_with_query(input) {
        return Ok(url);
    }
    let path = std::path::absolute(input).map_err(|e| invalid(e.to_string()))?;
    Url::from_file_path(&path).map_err(|()| invalid("not an absolute path".into()))
}

/// Loads a page from a URL (`http`, `https`, `file`) or a local path, through `env`, with its
/// stylesheets, scripts and frames (see [`crate::Frame`]), in a fresh [`crate::Session`].
pub fn load(input: &str, env: &dyn Env, options: LoadOptions) -> Result<Document, LoadError> {
    crate::Session::new(env).load(input, options)
}

/// Prepares `net` for what a page does next.
pub(crate) fn prepare(net: &mut Net, options: &LoadOptions) {
    net.allow_private = options.allow_private_network;
    net.loopback.clone_from(&options.loopback);
    net.robots = options.robots;
    net.prefer_markdown = options.prefer_markdown;
    net.service_workers = options.service_workers;
    net.take_log();
}

/// The registration whose service worker the document of `client` at `url` goes through.
pub(crate) fn served_by(
    net: &RefCell<Net>,
    client: &Client,
    url: &Url,
) -> Option<Rc<Registration>> {
    if net.borrow().service_workers != ServiceWorkers::On
        || client.opaque()
        || !matches!(url.scheme(), "http" | "https")
    {
        return None;
    }
    let key = client.storage_key(&url.origin().ascii_serialization());
    net.borrow_mut().workers.matching(&key, url)
}

/// How a document is requested.
#[derive(Clone, Copy, Default)]
pub(crate) struct Start<'a> {
    /// The embedding document (frames).
    pub(crate) parent: Option<&'a Client>,
    /// The page that navigated (link, form, `location`) and what it asked for.
    pub(crate) initiator: Option<(&'a Client, &'a pageon_js::NavRequest)>,
    /// Keep the scripts running afterwards (tabs).
    pub(crate) keep: bool,
    /// The frame's `<iframe allow>` delegates "tools" (WebMCP).
    pub(crate) delegate_tools: bool,
    /// The tab's history with the document in it.
    pub(crate) steps: Option<&'a crate::steps::Steps>,
    /// Where in the history of its window the document is, and how it came to be shown.
    pub(crate) history: Option<(&'a pageon_js::HistoryAt, Option<&'a pageon_js::Arrival>)>,
    /// The page the document belongs to, and its context in the page's frame tree.
    pub(crate) page: Option<(&'a crate::frames::Page, u32)>,
    /// The URL and origin of a document that inherits its origin (`about:srcdoc`).
    pub(crate) inherit: Option<(&'a str, &'a str)>,
    /// The frame's `sandbox` attribute (on top of its parent's sandbox).
    pub(crate) sandbox: Option<&'a str>,
    /// The referrer policy the `<iframe>` asks for.
    pub(crate) referrer: Option<pageon_net::ReferrerPolicy>,
    /// A download of the tab, opened as a page from its bytes (no request).
    pub(crate) preloaded: Option<&'a crate::Download>,
    /// The window the page is shown in (tabs).
    pub(crate) place: Option<&'a pageon_js::windows::Place>,
    /// Called once the document takes the place of the one before (frames).
    pub(crate) commit: Option<&'a dyn Fn()>,
}

/// A navigation's result: a page, or a file to download.
pub(crate) enum Loaded {
    Page(Box<Document>),
    Download(crate::Download),
}

/// Script navigations followed while one page loads (client-side redirects).
pub(crate) const MAX_SCRIPT_REDIRECTS: usize = 5;

/// Page time a challenge has to clear by itself before it is reported, in ms. Checks that need no
/// person take 5 to 15 s and then load the page again.
const CHALLENGE_MS: u64 = 30_000;

/// Loads a top-level page with its frames, following navigations its scripts ask for while
/// loading (up to [`MAX_SCRIPT_REDIRECTS`]).
pub(crate) fn open(
    input: &str,
    env: &dyn Env,
    net: &Rc<RefCell<Net>>,
    options: LoadOptions,
    start: Start<'_>,
) -> Result<Loaded, LoadError> {
    let mut page = crate::frames::Page::new(start.place, start.steps);
    let first = Start {
        page: Some((&page, 0)),
        ..start
    };
    let mut loaded = fetch(input, env, net, options.clone(), first)?;
    let mut chain = vec![input.to_string()];
    loop {
        let Loaded::Page(doc) = &mut loaded else {
            return Ok(loaded);
        };
        let mut nav = settle(doc, &page, env, net, &options, options.settle_ms);
        if nav.is_none() && clears_itself(doc) {
            nav = settle(doc, &page, env, net, &options, CHALLENGE_MS);
        }
        let Some((client, nav)) = nav else {
            break;
        };
        chain.push(nav.url.clone());
        if chain.len() > MAX_SCRIPT_REDIRECTS + 1 {
            // A check that starts over each time is the site's refusal.
            if challenged(doc) {
                break;
            }
            return Err(LoadError::TooManyRedirects(chain));
        }
        page = crate::frames::Page::new(start.place, start.steps);
        let next = Start {
            initiator: Some((&client, &nav)),
            page: Some((&page, 0)),
            preloaded: None,
            ..start
        };
        loaded = fetch(&nav.url, env, net, options.clone(), next)?;
    }
    if let Loaded::Page(doc) = &mut loaded {
        autofocus(doc);
        // Tools the page said are still coming (`waitForToolsUntil`) are in the first view.
        let engines: Vec<_> = page.engines.borrow().values().cloned().collect();
        let top = doc.live.as_ref().map(|l| l.engine.clone());
        let ordered: Vec<_> = top
            .iter()
            .cloned()
            .chain(
                engines
                    .into_iter()
                    .filter(|e| top.as_ref().is_none_or(|t| !Rc::ptr_eq(t, e))),
            )
            .collect();
        if crate::frames::settle_tools(&ordered, Some(&page), env) > 0 {
            crate::tab::refresh(doc);
        }
        if start.keep {
            doc.page = Some(Rc::new(page));
        } else {
            // A load that is not kept: the documents stay as they are now, without engines.
            strip(doc);
        }
    }
    Ok(loaded)
}

/// Gives the focus to the element of a page without scripts that asks for it.
fn autofocus(doc: &mut Document) {
    if doc.live.is_some() || doc.dom.focused().is_some() {
        return;
    }
    let named = Url::parse(&doc.final_url).ok().is_some_and(|u| {
        u.fragment()
            .is_some_and(|f| pageon_js::fragment_target(&doc.dom, f).is_some())
    });
    if !named
        && let Some(id) = pageon_js::autofocus(&doc.dom, &[], |id| {
            doc.layout().visibility(id) != Visibility::NotRendered
        })
    {
        doc.dom.point(pageon_dom::Pointed::Focus, Some(id));
        doc.js.focused = Some(id);
    }
}

/// Whether the site put a challenge in the place of the page.
fn challenged(doc: &Document) -> bool {
    (doc.refusal.as_ref()).is_some_and(|r| r.kind == pageon_net::RefusalKind::Challenge)
}

/// Whether a challenge may end without a person: no widget waits for one.
fn clears_itself(doc: &Document) -> bool {
    challenged(doc) && !(crate::challenge::detect(doc).iter()).any(|c| c.person && !c.cleared)
}

/// Runs a page that was parsed: its frames, its timers for `window` ms. Where it goes instead,
/// if a script or a refresh sends it away.
fn settle(
    doc: &mut Document,
    page: &crate::frames::Page,
    env: &dyn Env,
    net: &Rc<RefCell<Net>>,
    options: &LoadOptions,
    window: u64,
) -> Option<(Client, pageon_js::NavRequest)> {
    let client = doc.client.clone()?;
    if let Some(nav) = doc.js.navigation.take() {
        return Some((client, nav));
    }
    let start = doc.live.as_ref().map(|l| l.engine.borrow().now());
    let cut = pageon_env::turns::stops();
    let went = crate::frames::run(
        doc,
        page,
        env,
        net,
        options,
        crate::frames::Ends::new(),
        window as f64,
    );
    if let (Some(live), Some(start)) = (doc.live.clone(), start) {
        let mut e = live.engine.borrow_mut();
        doc.js.virtual_ms = (e.now() - start).max(0.0) as u64;
        doc.js.pending_timers = e.pending_timers();
        doc.js.pending_requests = e.pending_requests();
        doc.js.scripts = e.scripts_run();
        let (nav, dialogs, popups) = e.take_requests(live.realm);
        doc.js.navigation = nav;
        doc.js.dialogs.extend(dialogs);
        doc.js.popups.extend(popups);
        doc.summary.virtual_ms = doc.js.virtual_ms;
        doc.summary.pending_timers = doc.js.pending_timers;
        doc.summary.busy = pageon_env::turns::stops() != cut;
        doc.summary.pending_requests = doc.js.pending_requests;
        doc.summary.scripts = doc.js.scripts;
    }
    if went.tab.is_some() {
        return went.tab;
    }
    let nav = doc.js.navigation.take().or_else(|| refresh(doc, window))?;
    Some((client, nav))
}

/// Where `<meta http-equiv="refresh">` sends a document within `within` ms: an address other
/// than its own, unless the page is a challenge, which loads itself again when it has ended. A
/// sandbox without `allow-scripts` ignores it.
pub(crate) fn refresh(doc: &Document, within: u64) -> Option<pageon_js::NavRequest> {
    if doc
        .client
        .as_ref()
        .is_some_and(|c| c.sandbox.is_some_and(|s| !s.scripts))
    {
        return None;
    }
    let dom = doc.dom();
    let content = dom.traverse(dom.root()).find_map(|e| {
        let pageon_dom::Edge::Enter(id) = e else {
            return None;
        };
        let n = dom.get(id).filter(|n| n.is_html("meta"))?;
        n.attr("http-equiv")
            .filter(|v| v.trim().eq_ignore_ascii_case("refresh"))?;
        n.attr("content")
    })?;
    let (seconds, target) = refresh_parts(content)?;
    let own = Url::parse(doc.final_url()).ok()?;
    let url = match target {
        "" => own.clone(),
        _ => doc.base()?.join(target).ok()?,
    };
    let same = url[..url::Position::AfterQuery] == own[..url::Position::AfterQuery];
    ((!same || challenged(doc))
        && matches!(url.scheme(), "http" | "https")
        && seconds * 1000.0 <= within as f64)
        .then(|| pageon_js::NavRequest::get(url.to_string(), true))
}

/// The seconds and the address of a refresh (HTML's "shared declarative refresh steps"):
/// `0; url=/next`, `3,'/next'`. Without an address (`5`) it is the document's own.
fn refresh_parts(content: &str) -> Option<(f64, &str)> {
    let s = content.trim_start();
    let digits = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    let seconds = s[..digits].parse().unwrap_or(0.0);
    let rest = s[digits..].trim_start_matches(|c: char| c.is_ascii_digit() || c == '.');
    if digits == 0 && !s.starts_with('.')
        || !rest.is_empty() && !rest.starts_with([';', ',', ' ', '\t', '\n'])
    {
        return None;
    }
    let rest = rest.trim_start();
    let rest = rest.strip_prefix([';', ',']).unwrap_or(rest).trim_start();
    let named = rest
        .get(..3)
        .filter(|k| k.eq_ignore_ascii_case("url"))
        .and_then(|_| rest[3..].trim_start().strip_prefix('='))
        .map(str::trim_start);
    let url = named.unwrap_or(rest);
    let url = match url.chars().next() {
        Some(q @ ('"' | '\'')) => url[1..].split(q).next().unwrap_or_default(),
        _ => url,
    };
    let url = url.trim();
    Some((seconds, url))
}

fn strip(doc: &mut Document) {
    doc.live = None;
    for f in &mut doc.frames {
        if let Some(d) = f.document.as_deref_mut() {
            strip(d);
        }
    }
}

/// A document without an address of its own (`srcdoc`, `blob:`) goes through the service worker
/// of the one that made it.
fn inherit(page: &crate::frames::Page, origin: &str, from: &Client, client: &Client) {
    if let Some(e) = page.engine(origin).filter(|_| !client.opaque()) {
        let to = client.generation;
        e.borrow_mut().inherit(from.generation, to);
    }
}

/// A frame document given inline (`srcdoc`, `about:blank`): no request; its scripts run with
/// its parent's origin, as one more realm of that origin's engine when the page runs one.
#[allow(clippy::too_many_arguments)]
pub(crate) fn inline(
    html: &str,
    url: &str,
    origin: &str,
    parent: &Client,
    env: &dyn Env,
    net: &Rc<RefCell<Net>>,
    options: LoadOptions,
    start: Start<'_>,
) -> Result<Document, LoadError> {
    let started = env.now_ms()?;
    let mut client = parent.heir().sandboxed(start.sandbox);
    let around = pageon_net::ReferrerPolicy::UnsafeUrl.sends(&parent.url, &parent.url);
    client.referrer = around.map(String::from).unwrap_or_default().into();
    net.borrow_mut()
        .bind_document(&mut client, start.page.map_or(0, |(_, c)| c));
    if let Some((page, _)) = start.page {
        inherit(page, origin, parent, &client);
    }
    let ran = crate::scripts::run(
        html,
        &client,
        env,
        net,
        started,
        options,
        Start {
            inherit: Some((url, origin)),
            ..start
        },
    )?;
    let end = env.now_ms()?;
    let mut doc = crate::parse_without_frames("", url);
    doc.summary = Summary {
        bytes: html.len(),
        ms: end.saturating_sub(started),
        stylesheets: ran.stylesheets.len(),
        stylesheets_failed: ran.stylesheets_failed,
        scripts: ran.scripts,
        errors: ran.errors.len(),
        pending_timers: ran.pending_timers,
        virtual_ms: ran.virtual_ms,
        pending_requests: ran.pending_requests,
        ..Summary::default()
    };
    doc.js = crate::JsState {
        off: false,
        errors: ran.errors,
        scripts: ran.scripts,
        pending_timers: ran.pending_timers,
        virtual_ms: ran.virtual_ms,
        modals: ran.modals,
        defined: ran.defined,
        listening: ran.listening,
        focused: ran.focused,
        selection: None,
        scroll: ran.scroll,
        pending_requests: ran.pending_requests,
        navigation: ran.navigation,
        dialogs: ran.dialogs,
        popups: ran.popups,
    };
    doc.dom = ran.dom;
    doc.laid_out.get_mut().take();
    doc.stylesheets = ran.stylesheets;
    doc.loaded_at = end;
    doc.client = Some(client);
    doc.live = ran.live.map(Rc::new);
    doc.context = start.page.map_or(0, |(_, c)| c);
    Ok(doc)
}

/// The file that a link with `download` saves.
pub(crate) fn save(
    s: &pageon_js::frames::Save,
    env: &dyn Env,
    net: &Rc<RefCell<Net>>,
    options: &LoadOptions,
) -> Result<crate::Download, String> {
    let file = |disposition: Option<&str>, url: &Url, media: &str, bytes: Vec<u8>| {
        let essence = media.split(';').next().unwrap_or_default();
        let content_type = match essence.trim() {
            "" => "application/octet-stream".into(),
            e => e.to_ascii_lowercase(),
        };
        // The server's name goes before the link's, and the link's before the address's.
        let named = raw_download_name(disposition);
        let mut filename = match named.or_else(|| Some(s.name.clone()).filter(|n| !n.is_empty())) {
            Some(n) => clean_name(&n),
            None => clean_name(&url_name(url)),
        };
        if filename == "download"
            && let Some(e) = pageon_env::extension(&content_type)
        {
            filename = format!("download.{e}");
        }
        crate::Download {
            path: None,
            handle: String::new(),
            url: url.to_string(),
            filename,
            content_type,
            bytes,
        }
    };
    match s.url.scheme() {
        "blob" => {
            let o = s.object.as_ref();
            let o = o.ok_or("the page has no such blob: address")?;
            Ok(file(None, &s.url, &o.content_type, o.bytes.to_vec()))
        }
        "data" => {
            let read = pageon_net::data_url(s.url.as_str());
            let (media, bytes) = read.ok_or("the data: address is malformed")?;
            let mut d = file(None, &s.url, &media, bytes);
            // Its address is its content once more.
            d.url = "data:".into();
            Ok(d)
        }
        _ => {
            let started = env.now_ms().map_err(|e| e.to_string())?;
            let mut req = FetchRequest::navigate(s.url.clone());
            req.client = Some(s.client.clone());
            req.max_redirects = options.max_redirects;
            let answer = net.borrow_mut().fetch(env, req, started);
            let r = answer.map_err(|e| e.to_string())?;
            if r.status >= 400 {
                return Err(format!("the server answered {}", r.status));
            }
            let media = r.header("content-type").unwrap_or_default().to_string();
            let disposition = r.header("content-disposition").map(str::to_string);
            Ok(file(disposition.as_deref(), &r.url, &media, r.body))
        }
    }
}

/// The file name of a download: `Content-Disposition`'s `filename*`/`filename`, else the URL's
/// last path segment.
fn download_name(disposition: Option<&str>, url: &Url) -> String {
    clean_name(&raw_download_name(disposition).unwrap_or_else(|| url_name(url)))
}

/// A file name without control characters or path separators, at most 120 characters.
fn clean_name(name: &str) -> String {
    let name: String = name
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '/' | '\\'))
        .take(120)
        .collect();
    match name.trim() {
        "" | "." | ".." => "download".into(),
        n => n.into(),
    }
}

fn raw_download_name(disposition: Option<&str>) -> Option<String> {
    let param = |name: &str| {
        disposition?.split(';').find_map(|p| {
            let (k, v) = p.split_once('=')?;
            k.trim()
                .eq_ignore_ascii_case(name)
                .then(|| v.trim().trim_matches('"').to_string())
        })
    };
    if let Some(v) = param("filename*") {
        let raw = v.rsplit("''").next().unwrap_or(&v);
        return url::form_urlencoded::parse(format!("x={}", raw.replace('+', "%2B")).as_bytes())
            .next()
            .map(|(_, v)| v.into_owned());
    }
    param("filename").filter(|v| !v.is_empty())
}

fn url_name(url: &Url) -> String {
    url.path_segments()
        .and_then(|mut s| s.next_back().map(str::to_string))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "download".into())
}

/// Loads one document with its stylesheets and scripts, without frames.
pub(crate) fn fetch(
    input: &str,
    env: &dyn Env,
    net: &Rc<RefCell<Net>>,
    options: LoadOptions,
    start: Start<'_>,
) -> Result<Loaded, LoadError> {
    // The page's scripts may wait for answers.
    pageon_js::within(env, || fetch_now(input, env, net, options, start))
}

/// Why a frame is empty whose site forbids framing.
pub(crate) const NOT_FRAMED: &str = "the site does not let other pages show it in a frame";

fn fetch_now(
    input: &str,
    env: &dyn Env,
    net: &Rc<RefCell<Net>>,
    options: LoadOptions,
    start: Start<'_>,
) -> Result<Loaded, LoadError> {
    let started = env.now_ms()?;
    // A frame has addresses a tab does not take (`data:`, `blob:`).
    let made = start.initiator.and_then(|(_, nav)| nav.object.clone());
    let made = made.filter(|_| start.parent.is_none());
    let url = match url::Url::parse(input) {
        Ok(url) if start.parent.is_some() => url,
        // Something the page that sent the tab here made itself, or a file it gave.
        Ok(url) if made.is_some() || start.preloaded.is_some() => url,
        _ => to_url(input)?,
    };
    // A page would show a document of its own making under no name: as in browsers, only who
    // drives the tab opens such an address.
    if url.scheme() == "data"
        && start.parent.is_none()
        && start.initiator.is_some()
        && made.is_none()
    {
        return Err(LoadError::UnsupportedScheme("data".into()));
    }
    if url.scheme() == "file"
        && !options.allow_files
        && start.parent.is_none()
        && start.initiator.is_none()
    {
        return Err(LoadError::LocalFilesOff(url.to_string()));
    }
    let mut req = match (start.parent, start.initiator) {
        (Some(p), None) => {
            let mut r = FetchRequest::subresource(url, Dest::Frame, p.clone());
            r.pass.referrer = start.referrer;
            r
        }
        // For the document that asked; the policy of the one around the frame says what may be
        // in it.
        (Some(p), Some((client, nav))) => {
            let by = Client {
                same_site_ancestors: p.same_site_ancestors && client.same_site_ancestors,
                policies: p.policies.clone(),
                ..client.clone()
            };
            let mut r = FetchRequest::subresource(url, Dest::Frame, by);
            r.method.clone_from(&nav.method);
            r.body.clone_from(&nav.body);
            if let Some(ct) = &nav.content_type {
                r.headers.push(("content-type".into(), ct.clone()));
            }
            r.form = nav.form.then(|| client.policies.clone());
            r.pass.referrer = nav.referrer.or(Some(client.policies.referrer()));
            r.by_user = nav.activated;
            r
        }
        (None, Some((client, nav))) => {
            let mut r = FetchRequest::navigate(url);
            r.method.clone_from(&nav.method);
            r.body.clone_from(&nav.body);
            if let Some(ct) = &nav.content_type {
                r.headers.push(("content-type".into(), ct.clone()));
            }
            r.client = Some(client.clone());
            r.form = nav.form.then(|| client.policies.clone());
            r.pass.referrer = nav.referrer;
            r.by_user = nav.activated;
            r
        }
        (None, None) => FetchRequest::navigate(url),
    };
    req.max_redirects = options.max_redirects;
    // `about:blank` is an empty document, made without a request.
    let here = |content_type: &str, body: Vec<u8>| pageon_net::Fetched {
        kind: pageon_net::Kind::Basic,
        status: 200,
        status_text: "OK".into(),
        headers: vec![("content-type".into(), content_type.to_string())],
        body,
        url: req.url.clone(),
        redirected: false,
        chain: vec![req.url.to_string()],
        referrer: String::new(),
        hidden: None,
        kept: None,
    };
    let around = |url: &Url| match start.parent {
        None => Client::top(url),
        Some(p) => p.frame(url).sandboxed(start.sandbox),
    };
    let page = start.page.map(|(p, _)| p).filter(|_| options.scripts);
    let response = if let Some(d) = start.preloaded {
        here(&d.content_type, d.bytes.clone())
    } else if let Some(o) = made {
        here(&o.content_type, o.bytes.to_vec())
    } else if req.url.as_str() == "about:blank" {
        here("text/html", Vec::new())
    } else if req.url.scheme() == "data" && start.parent.is_none() {
        let read = pageon_net::data_url(req.url.as_str());
        let (content_type, body) = read.ok_or_else(|| LoadError::InvalidUrl {
            input: "data:…".into(),
            reason: "what follows data: is malformed".into(),
        })?;
        here(&content_type, body)
    } else {
        let (mut req, mut before) = (req, Vec::new());
        loop {
            let worker = served_by(net, &around(&req.url), &req.url).zip(page);
            let ask = |req: &FetchRequest| {
                let (reg, page) = worker.as_ref()?;
                let client = around(&req.url);
                let origin = client.url.origin().ascii_serialization();
                let engine = crate::scripts::engine(Some(page), &origin, env, started)
                    .ok()?
                    .0;
                let next = net.borrow().next_generation();
                let cfg = |v: &Version| crate::scripts::worker(&client, v, env, net, &options).ok();
                engine.borrow_mut().document(reg, cfg, req, next, env)
            };
            // Who loads a page again wants it as it is now: the worker answers when the site
            // does not.
            let again = start.history.and_then(|(_, by)| by).is_some_and(|by| {
                by.kind == "reload" || (by.kind != "traverse" && by.from.url == req.url.as_str())
            });
            let first = if again { None } else { ask(&req) };
            let mut given = match first {
                Some(given) => given,
                None => {
                    let answer = net.borrow_mut().fetch(env, req.clone(), started);
                    match answer {
                        Err(e) if again && worker.is_some() && !e.by_policy() => {
                            ask(&req).ok_or(e)?
                        }
                        answer => answer?,
                    }
                }
            };
            // A worker may send a visitor elsewhere, as a server does.
            let Some(to) = given
                .sends_to()
                .filter(|_| before.len() < options.max_redirects)
            else {
                before.append(&mut given.chain);
                given.chain = before;
                break given;
            };
            if !matches!(to.scheme(), "http" | "https") {
                return Err(LoadError::InvalidUrl {
                    input: to.to_string(),
                    reason: "a service worker may send a page to http(s) addresses only".into(),
                });
            }
            before.append(&mut given.chain);
            if given.status == 303 || (given.status < 303 && req.method == "POST") {
                req.method = "GET".into();
                req.body = Vec::new();
                req.headers
                    .retain(|(k, _)| !k.eq_ignore_ascii_case("content-type"));
            }
            req.url = to;
        }
    };
    let url = response.url.clone();
    let chain = response.chain.clone();
    let mut client = match start.parent {
        // The site sent it as a file so that it does not run there: it is read, no more.
        None if start.preloaded.is_some() => Client::top(&url).sandboxed(Some("")),
        None => Client::top(&url),
        Some(p) => {
            let mut c = around(&url);
            c.tools |= p.tools && start.delegate_tools && !c.opaque();
            c
        }
    };
    client.referrer = response.referrer.as_str().into();
    if !options.bypass_csp
        && pageon_net::csp::refuses_framing(&response.headers, &url, &client.ancestors)
    {
        return Err(LoadError::Blocked {
            url: url.to_string(),
            reason: NOT_FRAMED.into(),
        });
    }
    if options.bypass_csp {
        client.policies.bypass();
    } else if matches!(url.scheme(), "about" | "data" | "blob")
        && let Some(by) = start.initiator.map(|(by, _)| by).or(start.parent)
    {
        // Made of what its maker gave: under the same policies.
        client.policies = by.policies.copy();
    }
    client
        .policies
        .add_headers(&response.headers, &url, response.status);
    client = client.confined();
    net.borrow_mut()
        .bind_document(&mut client, start.page.map_or(0, |(_, c)| c));
    let content_type = response
        .header("content-type")
        .unwrap_or("text/html")
        .to_string();
    let essence = content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let name = start.preloaded.map_or(url.path(), |d| d.filename.as_str());
    let kind = crate::documents::Kind::of(&essence, name).or_else(|| {
        // A document served as a generic download (raw file hosts do this) is still that
        // document: its own bytes say so.
        if !matches!(
            essence.as_str(),
            "application/octet-stream" | "binary/octet-stream"
        ) {
            return None;
        }
        if response.body.starts_with(b"%PDF-") {
            Some(crate::documents::Kind::Pdf)
        } else if crate::documents::is_docx(&response.body) {
            Some(crate::documents::Kind::Docx)
        } else {
            None
        }
    });
    let html = kind == Some(crate::documents::Kind::Html);
    let disposition = response.header("content-disposition");
    let attachment = disposition.is_some_and(|d| {
        d.trim_start()
            .to_ascii_lowercase()
            .starts_with("attachment")
    });
    // Markdown and data without a charset are UTF-8 (as `llms.txt`, READMEs and JSON are
    // written); plain text is what a browser takes it for.
    let charset = encoding::charset_param(&content_type)
        .or(matches!(
            kind,
            Some(crate::documents::Kind::Markdown | crate::documents::Kind::Captions)
        )
        .then_some("utf-8"))
        .or((matches!(
            kind,
            Some(crate::documents::Kind::Text | crate::documents::Kind::Table)
        ) && essence != "text/plain")
            .then_some("utf-8"));
    // A document read as a page: its HTML, what it was read from and its page count.
    let converted = match kind {
        Some(k) if !attachment && !html => convert(k, &response.body, charset).map(|(h, pages)| {
            let server = k == crate::documents::Kind::Markdown
                && essence == "text/markdown"
                && net.borrow().prefer_markdown;
            (
                h,
                if response.header(crate::convert::CONVERTED).is_some() {
                    Some("converted")
                } else if server {
                    Some("server-markdown")
                } else {
                    k.source()
                },
                pages,
            )
        }),
        _ => None,
    };
    if attachment || (!html && converted.is_none()) {
        // What a browser shows in a frame though it is no page.
        let shown = ["image/", "video/", "audio/", "text/"]
            .iter()
            .any(|t| essence.starts_with(t))
            || essence.ends_with("json")
            || essence.ends_with("xml");
        let file = start.parent.is_none() || attachment || !shown;
        if file && url.scheme() != "file" {
            return Ok(Loaded::Download(crate::Download {
                path: None,
                handle: String::new(),
                filename: download_name(disposition, &url),
                url: url.to_string(),
                content_type: essence,
                bytes: response.body,
            }));
        }
        if url.scheme() == "file" {
            return Err(LoadError::UnsupportedFile(url.to_string(), essence));
        }
        return Err(LoadError::UnsupportedContentType(essence));
    }
    if let Some(commit) = start.commit {
        commit();
    }
    if start.parent.is_none()
        && let Some(place) = start.place
        && url.as_str() != "about:blank"
    {
        let policy = response.header("cross-origin-opener-policy");
        place.windows.borrow_mut().shows(
            place.id,
            pageon_js::windows::OpenerPolicy::parse(policy),
            &url.origin().ascii_serialization(),
            url.as_str(),
        );
    }
    let (text, enc) = encoding::decode(&response.body, charset);
    let mut js = crate::JsState::default();
    let mut live = None;
    let usage = response
        .header("content-usage")
        .map(|u| u.chars().take(200).collect())
        .or_else(|| net.borrow().content_usage(&url));
    let link: Vec<&str> = response
        .headers
        .iter()
        .filter(|(k, _)| k == "link")
        .map(|(_, v)| v.as_str())
        .collect();
    let link = link.join(", ");
    let (source, pages) = converted.as_ref().map_or((None, 0), |c| (c.1, c.2));
    // A worker has every document of its scope, also one that is no HTML.
    let served = served_by(net, &client, &url).filter(|r| r.active().is_some());
    let engine = match (page, served) {
        (Some(page), Some(reg)) => {
            let origin = url.origin().ascii_serialization();
            let (engine, _) = crate::scripts::engine(Some(page), &origin, env, started)?;
            let cfg = |v: &Version| crate::scripts::worker(&client, v, env, net, &options).ok();
            let of = client.generation;
            engine.borrow_mut().control(&reg, cfg, of, env);
            Some(engine)
        }
        (Some(page), None) if !matches!(url.scheme(), "http" | "https") => {
            if let Some(p) = start.parent {
                inherit(page, &p.url.origin().ascii_serialization(), p, &client);
            }
            None
        }
        _ => None,
    };
    if html {
        // Connections to the other origins the document names open while it is parsed.
        let hints = pageon_net::hints::hints(&text, Some(&link), &url);
        net.borrow().preconnect(env, &client, hints);
        // The stylesheets and scripts the parser will reach go out together now.
        let ahead = client.heir();
        let early = pageon_net::hints::preloads(&text, &url, options.scripts, &ahead.policies)
            .into_iter()
            .map(|p| {
                let mut req = FetchRequest::subresource(p.url, p.dest, ahead.clone());
                req.pass = p.pass;
                if p.module {
                    req.mode = pageon_net::Mode::Cors;
                    req.credentials = pageon_net::Credentials::SameOrigin;
                }
                req
            })
            .collect();
        let early = match engine {
            Some(e) => e.borrow_mut().ahead(early, env),
            None => early,
        };
        net.borrow_mut().preload(env, early, started);
    }
    let window = options.viewport;
    let (dom, stylesheets, failed) = if html && options.scripts {
        let ran = crate::scripts::run(&text, &client, env, net, started, options, start)?;
        js = crate::JsState {
            off: false,
            errors: ran.errors,
            scripts: ran.scripts,
            pending_timers: ran.pending_timers,
            virtual_ms: ran.virtual_ms,
            modals: ran.modals,
            defined: ran.defined,
            listening: ran.listening,
            focused: ran.focused,
            selection: None,
            scroll: ran.scroll,
            pending_requests: ran.pending_requests,
            navigation: ran.navigation,
            dialogs: ran.dialogs,
            popups: ran.popups,
        };
        live = ran.live.map(Rc::new);
        (ran.dom, ran.stylesheets, ran.stylesheets_failed)
    } else {
        js.off = html && !options.scripts;
        let mut dom = match &converted {
            Some((h, _, _)) => pageon_dom::parse_document(h, ParseOptions::default()),
            None => pageon_dom::parse_document(&text, ParseOptions::default()),
        };
        dom.place_streamed();
        pageon_js::policy::read_head(&mut dom, &client);
        let (sheets, failed) = fetch_stylesheets(&mut dom, &client, env, net, started);
        (dom, sheets, failed)
    };
    let end = env.now_ms()?;
    let refusal = if start.parent.is_none() {
        pageon_net::refusal::classify(response.status, &response.headers, &response.body, end)
    } else {
        None
    };
    Ok(Loaded::Page(Box::new(Document {
        dom,
        final_url: url.to_string(),
        status: response.status,
        content_type: if essence.is_empty() {
            "text/html".into()
        } else {
            essence
        },
        encoding: Encoding {
            name: enc.name,
            source: enc.source.as_str(),
        },
        summary: Summary {
            bytes: response.body.len(),
            ms: end.saturating_sub(started),
            redirects: chain.len() - 1,
            stylesheets: stylesheets.len(),
            stylesheets_failed: failed,
            scripts: js.scripts,
            errors: js.errors.len(),
            pending_timers: js.pending_timers,
            virtual_ms: js.virtual_ms,
            pending_requests: js.pending_requests,
            pages,
            ..Summary::default()
        },
        stylesheets,
        frames: Vec::new(),
        nav: crate::next_nav(),
        js,
        requests: Vec::new(),
        refusal,
        loaded_at: end,
        refreshed: false,
        client: Some(client),
        live,
        images: None,
        page: None,
        context: start.page.map_or(0, |(_, c)| c),
        source,
        usage,
        kept: response.kept.map(|at| end.saturating_sub(at)),
        link,
        held: Vec::new(),
        laid_out: std::cell::RefCell::default(),
        window: std::cell::Cell::new(window),
        captured: std::cell::RefCell::default(),
    })))
}

/// Fetches `<link rel=stylesheet href>` in document order through `net` (recorded and
/// replayed with the page). Failures are counted, never fatal.
pub(crate) fn fetch_stylesheets(
    dom: &mut pageon_dom::Dom,
    client: &Client,
    env: &dyn Env,
    net: &Rc<RefCell<Net>>,
    now: u64,
) -> (Vec<pageon_layout::Stylesheet>, usize) {
    let base = &dom.base_url(client.base());
    let mut sheets = Vec::new();
    let mut styles = Vec::new();
    let mut failed = 0;
    for edge in dom.traverse(dom.root()) {
        let pageon_dom::Edge::Enter(id) = edge else {
            continue;
        };
        let Some(node) = dom.get(id) else { continue };
        if node.is_html("style") {
            styles.push(id);
        }
        if !node.is_html("link") {
            continue;
        }
        let rel = node.attr("rel").unwrap_or_default().to_ascii_lowercase();
        if !rel.split_ascii_whitespace().any(|t| t == "stylesheet") || rel.contains("alternate") {
            continue;
        }
        let Some(href) = node.attr("href").and_then(|h| base.join(h.trim()).ok()) else {
            failed += 1;
            continue;
        };
        let mut req = FetchRequest::subresource(href, Dest::Style, client.clone());
        req.pass.referrer = pageon_js::policy::referrer_of(node);
        match net.borrow_mut().fetch(env, req, now) {
            Ok(r) if (200..300).contains(&r.status) => {
                let charset = r
                    .header("content-type")
                    .and_then(encoding::charset_param)
                    .unwrap_or("utf-8");
                let (css, _) = encoding::decode(&r.body, Some(charset));
                let css = pageon_layout::imports::absolute(&css, &r.url);
                sheets.push(pageon_layout::Stylesheet::new(id, css));
            }
            _ => failed += 1,
        }
    }
    fetch_imports(dom, &styles, &sheets, client, env, net, now, None);
    (sheets, failed)
}

/// Loads what `styles` (`<style>` elements) and `sheets` import, and what that imports, each
/// level at the same time. Whether anything was asked for. `engine`: where a service worker of
/// the document runs.
#[expect(
    clippy::too_many_arguments,
    reason = "a document's parts and where it asks"
)]
pub(crate) fn fetch_imports(
    dom: &mut pageon_dom::Dom,
    styles: &[pageon_dom::NodeId],
    sheets: &[pageon_layout::Stylesheet],
    client: &Client,
    env: &dyn Env,
    net: &Rc<RefCell<Net>>,
    now: u64,
    engine: Option<&RefCell<pageon_js::Engine>>,
) -> bool {
    use pageon_layout::imports::{imported, placed};
    let document = client.url.as_str();
    for &id in styles {
        let text: String = dom
            .children(id)
            .filter_map(|c| match dom.get(c).map(|n| &n.data) {
                Some(pageon_dom::NodeData::Text(t)) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        placed(&text, document, dom);
    }
    for s in sheets {
        placed(s.css(), document, dom);
    }
    let mut any = false;
    loop {
        let level: Vec<(String, FetchRequest)> = dom
            .take_imports()
            .into_iter()
            .filter_map(|u| {
                let req =
                    FetchRequest::subresource(Url::parse(&u).ok()?, Dest::Style, client.clone());
                Some((u, req))
            })
            .collect();
        if level.is_empty() {
            return any;
        }
        any = true;
        let ahead = level.iter().map(|(_, r)| r.clone()).collect();
        let ahead = match engine {
            Some(e) => e.borrow_mut().ahead(ahead, env),
            None => ahead,
        };
        net.borrow_mut().preload(env, ahead, now);
        for (url, req) in level {
            let answer = match engine {
                Some(e) => e.borrow_mut().get(net, req, env, now),
                None => net.borrow_mut().fetch(env, req, now),
            };
            let css = match answer {
                Ok(r) if (200..300).contains(&r.status) => {
                    let charset = r
                        .header("content-type")
                        .and_then(encoding::charset_param)
                        .unwrap_or("utf-8");
                    imported(&encoding::decode(&r.body, Some(charset)).0, &r.url)
                }
                _ => String::new(),
            };
            placed(&css, document, dom);
            dom.set_import(url, css);
        }
    }
}

/// A non-HTML document as HTML, with its page count (PDFs): `None` when it cannot be read.
fn convert(
    kind: crate::documents::Kind,
    body: &[u8],
    charset: Option<&str>,
) -> Option<(String, usize)> {
    use crate::documents::{self, Kind};
    let decoded = || encoding::decode(body, charset).0;
    match kind {
        Kind::Html => None,
        Kind::Pdf => documents::pdf(body).ok().map(|p| (p.html, p.pages)),
        Kind::Docx => documents::docx(body).ok().map(|h| (h, 0)),
        Kind::Markdown => Some((documents::markdown(&decoded()), 0)),
        Kind::Text => Some((documents::text(&decoded()), 0)),
        Kind::Table => Some((documents::table(&decoded()), 0)),
        Kind::Captions => Some((documents::captions(&decoded()), 0)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Spec 182: an empty tab has the policies of the page that opened it, as its own.
    #[test]
    fn an_empty_tab_inherits_the_policy() {
        let env = crate::Replay::new(pageon_env::Log {
            clock: (0..64).collect(),
            random: (0..64).collect(),
            ..Default::default()
        });
        let net = Rc::new(RefCell::new(Net::default()));
        let own = Url::parse("https://a.test/").unwrap_or_else(|e| panic!("{e}"));
        let opener = Client::top(&own);
        opener.policies.add_meta("script-src 'none'", &own);
        let nav = pageon_js::NavRequest::get("about:blank".into(), false);
        let start = Start {
            initiator: Some((&opener, &nav)),
            ..Start::default()
        };
        let loaded = fetch("about:blank", &env, &net, LoadOptions::default(), start);
        let Ok(Loaded::Page(doc)) = loaded else {
            panic!("no page")
        };
        let policies = doc.client.map(|c| c.policies).unwrap_or_default();
        assert_eq!(policies.strings("1").len(), 1);
        policies.add_meta("form-action 'none'", &own);
        assert!(opener.policies.form(&own, &own).is_empty());
    }
}
