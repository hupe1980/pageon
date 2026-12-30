//! Sessions: loads that share cookies and Web Storage.

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;

use pageon_env::Env;
use pageon_net::{Cookie, Net, StorageState};

use crate::{Document, LoadError, LoadOptions, Tab};

/// A sequence of loads that share cookies and Web Storage, through one environment.
///
/// ```no_run
/// use pageon::{Live, LoadOptions, Session};
///
/// let session = Session::new(Live::default());
/// session.load_cookies("state.json")?; // Playwright storageState, or a cookie array
/// let doc = session.load("https://example.com/account", LoadOptions::default())?;
/// for r in doc.requests() {
///     println!("{r}");
/// }
/// # Ok::<(), pageon::LoadError>(())
/// ```
pub struct Session<E: Env> {
    env: E,
    net: Rc<RefCell<Net>>,
    /// The latest load time seen (ms), for cookie expiry outside loads.
    now: Cell<u64>,
    /// Secret values typed so far in any tab, with their handles: redacted from everything the
    /// session reports, also after the tab that typed them closed.
    secrets: RefCell<Vec<(String, String)>>,
    /// The pages open in its tabs: origin, window, page.
    pages: RefCell<Vec<(String, u32, std::rc::Weak<crate::frames::Page>)>>,
    /// Its tabs as windows that may know each other.
    windows: Rc<RefCell<pageon_js::windows::Windows>>,
    /// The session clipboard: one for every tab, never the host's.
    clipboard: RefCell<Option<pageon_js::Clip>>,
}

impl<E: Env> std::fmt::Debug for Session<E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session").finish_non_exhaustive()
    }
}

impl<E: Env> Session<E> {
    /// A session with no cookies or storage.
    pub fn new(env: E) -> Self {
        Self {
            env,
            net: Rc::new(RefCell::new(Net::default())),
            now: Cell::new(0),
            secrets: RefCell::default(),
            pages: RefCell::default(),
            windows: Rc::default(),
            clipboard: RefCell::default(),
        }
    }

    /// What the session clipboard holds.
    pub fn clipboard(&self) -> Option<pageon_js::Clip> {
        self.clipboard.borrow().clone()
    }

    /// Replaces what the session clipboard holds.
    pub fn set_clipboard(&self, clip: Option<pageon_js::Clip>) {
        *self.clipboard.borrow_mut() = clip;
    }

    /// The secret values typed so far, with their handles, the longest first.
    pub(crate) fn secrets(&self) -> std::cell::Ref<'_, Vec<(String, String)>> {
        self.secrets.borrow()
    }

    /// Keeps a secret value handed out for typing, to redact it everywhere from now on.
    pub(crate) fn keep_secret(&self, value: String, handle: String) {
        let mut s = self.secrets.borrow_mut();
        if !s.iter().any(|(v, _)| *v == value) {
            // The longest first: a secret that starts another must not leave its rest behind.
            let at = s.partition_point(|(v, _)| v.len() >= value.len());
            s.insert(at, (value, handle));
        }
    }

    /// Loads a page (URL or local path) with its stylesheets, scripts and frames.
    pub fn load(&self, input: &str, options: LoadOptions) -> Result<Document, LoadError> {
        {
            let mut net = self.net.borrow_mut();
            net.allow_private = options.allow_private_network;
            net.loopback.clone_from(&options.loopback);
            net.robots = options.robots;
            net.prefer_markdown = options.prefer_markdown;
            net.take_log();
        }
        let result = crate::load::open(input, &self.env, &self.net, options, Default::default());
        let mut doc = match result {
            Ok(crate::load::Loaded::Page(d)) => *d,
            Ok(crate::load::Loaded::Download(d)) => {
                self.net.borrow_mut().take_log();
                return Err(LoadError::UnsupportedContentType(d.content_type));
            }
            Err(e) => {
                self.net.borrow_mut().take_log();
                return Err(e);
            }
        };
        let log = self.net.borrow_mut().take_log();
        doc.summary.requests = log.len();
        doc.summary.blocked = log
            .iter()
            .filter(|e| matches!(e.outcome, pageon_net::Outcome::Blocked(_)))
            .count();
        crate::policy::note_withheld(&mut doc.held, &log);
        doc.requests = log;
        self.now.set(self.now.get().max(doc.loaded_at));
        Ok(doc)
    }

    /// The session's cookies (expired ones dropped).
    pub fn cookies(&self) -> Vec<Cookie> {
        self.net.borrow().cookies(self.now.get())
    }

    /// Adds cookies (replacing those with the same name, domain and path).
    pub fn add_cookies(&self, cookies: &[Cookie]) {
        self.net.borrow_mut().add_cookies(cookies);
    }

    /// Adds the cookies, `localStorage` and databases of a JSON file: a Playwright `storageState` file or
    /// a cookie array. Returns how many cookies were read.
    pub fn load_state(&self, path: impl AsRef<Path>) -> Result<usize, LoadError> {
        let path = path.as_ref();
        let text = std::fs::read_to_string(path)
            .map_err(|e| LoadError::Io(format!("{}: {e}", path.display())))?;
        let state = pageon_net::state::from_json(&text).map_err(|e| {
            LoadError::Io(format!(
                "{}: not a storageState file or cookie array: {e}",
                path.display()
            ))
        })?;
        self.set_storage_state(&state);
        Ok(state.cookies.len())
    }

    /// Same as [`Session::load_state`].
    pub fn load_cookies(&self, path: impl AsRef<Path>) -> Result<usize, LoadError> {
        self.load_state(path)
    }

    /// The session's cookies, `localStorage` and databases, in Playwright's `storageState`
    /// format. [`StorageState::left_out`] names what that has no place for.
    pub fn storage_state(&self) -> StorageState {
        let mut state = self.stored_text();
        pageon_js::state::add_databases(&mut self.net.borrow_mut(), &mut state);
        state
    }

    /// The same without databases.
    pub(crate) fn stored_text(&self) -> StorageState {
        self.net.borrow().storage_state(self.now.get())
    }

    /// The state and its mark, or no state when nothing changed since the one with the mark
    /// `seen`.
    pub fn storage_state_since(&self, seen: Option<u64>) -> (u64, Option<StorageState>) {
        let text = serde_json::to_string(&self.stored_text()).unwrap_or_default();
        let changes = format!("{:?}{text}", self.net.borrow().idb_keys());
        let mark = u64::from_str_radix(&pageon_env::fnv64(&changes), 16).unwrap_or_default();
        (mark, (seen != Some(mark)).then(|| self.storage_state()))
    }

    /// Adds a state's cookies, `localStorage` and databases; says what of these it could not
    /// read.
    pub fn set_storage_state(&self, state: &StorageState) -> Vec<String> {
        if !state.cookies.is_empty() || !state.origins.is_empty() {
            self.env.note(pageon_env::Note::Identity);
        }
        let mut net = self.net.borrow_mut();
        net.set_storage_state(state);
        pageon_js::state::set_databases(&mut net, state)
    }

    /// Writes [`Session::storage_state`] as Playwright `storageState` JSON.
    pub fn save_state(&self, path: impl AsRef<Path>) -> Result<(), LoadError> {
        let path = path.as_ref();
        let text = serde_json::to_string_pretty(&self.storage_state()).unwrap_or_default();
        pageon_env::write_private(path, (text + "\n").as_bytes())
            .map_err(|e| LoadError::Io(format!("{}: {e}", path.display())))
    }

    /// The environment.
    pub fn env(&self) -> &E {
        &self.env
    }

    /// Opens a live [`Tab`]. Run the example from the repository root.
    ///
    /// ```no_run
    /// use pageon::{Live, LoadOptions, Session};
    ///
    /// let session = Session::new(Live::default());
    /// let page = "./bench/fixtures/pages/checkout.html";
    /// let mut tab = session.open(page, LoadOptions::default().for_target(page))?;
    /// println!("{}", tab.observe());
    /// let outcome = tab.act("click e7".parse()?)?;
    /// println!("{outcome}");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn open(&self, input: &str, options: LoadOptions) -> Result<Tab<'_, E>, LoadError> {
        Tab::open(self, input, options, true)
    }

    /// Forgets everything the session holds (cookies, storage, cache), as a fresh session
    /// would start (a reset). Close its tabs first.
    pub fn clear(&self) {
        *self.net.borrow_mut() = Net::default();
        self.now.set(0);
    }

    pub(crate) fn net(&self) -> &Rc<RefCell<Net>> {
        &self.net
    }

    /// The session's windows.
    pub(crate) fn windows(&self) -> &Rc<RefCell<pageon_js::windows::Windows>> {
        &self.windows
    }

    /// Notes the page a tab now shows, and the window it is in.
    pub(crate) fn shows(&self, doc: &Document, window: u32) {
        let mut pages = self.pages.borrow_mut();
        pages.retain(|(_, _, p)| p.strong_count() > 0);
        if let Some(page) = &doc.page {
            let origin = crate::frames::origin_of(&doc.final_url);
            pages.push((origin, window, Rc::downgrade(page)));
        }
    }

    /// The page a window shows.
    pub(crate) fn page_in(&self, window: u32) -> Option<Rc<crate::frames::Page>> {
        let pages = self.pages.borrow();
        let mut found = pages.iter().rev().filter(|(_, w, _)| *w == window);
        found.find_map(|(_, _, p)| p.upgrade())
    }

    /// Undoes the transactions of other tabs that ones of `window` still wait for; whether there
    /// were any.
    pub(crate) fn free_databases(
        &self,
        windows: &RefCell<pageon_js::windows::Windows>,
        window: u32,
    ) -> bool {
        pageon_js::free_databases(&self.net, windows, window)
    }

    /// Before a page of `origin` loads: keeps the scripts its open pages compiled.
    pub(crate) fn keep_code(&self, origin: &str) {
        for (o, _, page) in &*self.pages.borrow() {
            if o == origin
                && let Some(page) = page.upgrade()
            {
                page.keep_code(&mut self.net.borrow_mut().code);
            }
        }
    }

    /// The latest virtual time seen (ms since the Unix epoch).
    pub(crate) fn now_ms(&self) -> u64 {
        self.now.get()
    }

    pub(crate) fn seen(&self, now: u64) {
        self.now.set(self.now.get().max(now));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tab::Action;
    use pageon_env::{Exchange, Log, Replay};

    /// `body` as a script long enough to be kept.
    fn long(body: &str) -> String {
        format!("{body}\n//{}", "x".repeat(pageon_net::code::MIN_TEXT))
    }

    fn session(files: &[(&str, &str)]) -> Session<Replay> {
        let exchanges = files.iter().map(|(url, body)| {
            let kind = if url.contains(".js") {
                "text/javascript"
            } else {
                "text/html"
            };
            Exchange {
                method: "GET".into(),
                url: (*url).into(),
                status: 200,
                headers: vec![("content-type".into(), kind.into())],
                body: Some((*body).into()),
                ..Exchange::default()
            }
        });
        // A recording answers each request once.
        let exchanges = exchanges.flat_map(|x| std::iter::repeat_n(x, 4)).collect();
        Session::new(Replay::new(Log {
            exchanges,
            clock: (0..256).map(|i| 1_800_000_000_000 + i * 1000).collect(),
            random: (1..=64).collect(),
            ..Log::default()
        }))
    }

    /// The page's text and errors after opening `urls` in one tab, and the scripts that ran
    /// from the cache on the way.
    fn visit(session: &Session<Replay>, urls: &[&str]) -> (String, Vec<String>, usize) {
        let before = session.net.borrow().code.hits();
        let mut tab = session
            .open(urls[0], LoadOptions::default())
            .unwrap_or_else(|e| panic!("{e}"));
        let mut errors = tab
            .document()
            .errors()
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>();
        for u in &urls[1..] {
            let out = tab
                .act(Action::Goto((*u).to_string()))
                .unwrap_or_else(|e| panic!("{e}"));
            errors = out.errors.iter().map(ToString::to_string).collect();
        }
        let text = tab
            .document()
            .dump(crate::Dump::Markdown(crate::MarkdownOptions::default()));
        drop(tab);
        (text, errors, session.net.borrow().code.hits() - before)
    }

    #[test]
    fn the_next_page_of_a_site_runs_kept_code() {
        let app = long(
            "function say(t) { document.body.append(t) }\nsay('app of ' + location.pathname);",
        );
        let module = long("import { b } from '/b.js'; document.body.append(b(1));");
        let b = long("export const b = (n) => 'module ' + (n + 1);");
        let fail = long("function f() {\n  null.x;\n}\nf();");
        let page = |head: &str| {
            format!(
                "<!doctype html>{head}<body><script src=/app.js></script>\
                 <script>{fail}</script><script type=module src=/m.js></script>"
            )
        };
        // The same inline script stands on another line of the second page.
        let (one, two) = (page(""), page("\n\n\n"));
        let files = [
            ("https://a.test/1", one.as_str()),
            ("https://a.test/2", &two),
            ("https://a.test/app.js", &app),
            ("https://a.test/m.js", &module),
            ("https://a.test/b.js", &b),
        ];
        let fresh = visit(&session(&files), &["https://a.test/2"]);
        assert!(
            fresh.0.contains("app of /2") && fresh.0.contains("module 2"),
            "{fresh:?}"
        );
        assert!(fresh.1[0].contains(":5:"), "{:?}", fresh.1);
        let s = session(&files);
        let second = visit(&s, &["https://a.test/1", "https://a.test/2"]);
        assert_eq!((&second.0, &second.1), (&fresh.0, &fresh.1));
        assert_eq!((fresh.2, second.2), (0, 4));

        // A second tab while the first stays open.
        let s = session(&files);
        let first = s.open("https://a.test/1", LoadOptions::default());
        assert!(first.is_ok());
        assert_eq!(visit(&s, &["https://a.test/2"]).2, 4);

        // A tab per page, as in a crawl: the first page's code is not worth keeping yet.
        let s = session(&files);
        let hits = ["1", "2", "1", "2"].map(|p| visit(&s, &[&format!("https://a.test/{p}")]).2);
        assert_eq!(hits, [0, 0, 4, 4]);
    }

    #[test]
    fn changed_text_runs_and_other_sites_share_nothing() {
        let (old, new) = (
            long("document.body.append('old')"),
            long("document.body.append('new')"),
        );
        assert_eq!(old.len(), new.len());
        let lib = "<!doctype html><body><script src=https://cdn.test/lib.js></script>";
        let framed = "<!doctype html><body><iframe src=https://f.test/></iframe>";
        let inline = |s: &str| format!("<!doctype html><body><script>{s}</script>");
        let (v1, v2) = (inline(&old), inline(&new));
        let shared = long("document.body.append('lib')");
        let frame = inline(&long("document.body.append('frame')"));
        let sandboxed = "<!doctype html><body><iframe sandbox=allow-scripts src=https://a.test/1>\
             </iframe>";
        let s = session(&[
            ("https://a.test/1", &v1),
            ("https://a.test/2", &v2),
            ("https://a.test/lib", lib),
            ("https://a.test/frame", framed),
            ("https://a.test/box", sandboxed),
            ("https://b.test/lib", lib),
            ("https://b.test/frame", framed),
            ("https://f.test/", &frame),
            ("https://cdn.test/lib.js", &shared),
        ]);
        let (text, _, hits) = visit(&s, &["https://a.test/1", "https://a.test/2"]);
        assert!(text.contains("new") && !text.contains("old"), "{text}");
        assert_eq!(hits, 0);
        // The site's own second use is a hit; another site's first is not, nor a frame's there.
        let twice = |u| visit(&s, &[u, u]).2;
        assert_eq!(twice("https://a.test/lib"), 1);
        assert_eq!(visit(&s, &["https://b.test/lib"]).2, 0);
        assert_eq!(twice("https://a.test/frame"), 1);
        assert_eq!(visit(&s, &["https://b.test/frame"]).2, 0);
        // An opaque origin neither keeps nor uses code.
        assert_eq!(twice("https://a.test/box"), 0);
    }
}
