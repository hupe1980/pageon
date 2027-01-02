//! The service workers of a session, by storage key: what is registered for which addresses, and
//! the scripts of each version. They run in the engines of the pages (`pageon-js`); here is what
//! outlives a page.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::{Rc, Weak};

use url::Url;

/// Most registrations of one site.
pub const MAX_REGISTRATIONS: usize = 64;

/// Where a version is in its life.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Its `install` event is running.
    Installing,
    /// It waits for the pages of the version before it.
    Installed,
    /// Its `activate` event is running.
    Activating,
    /// It answers requests.
    Activated,
    /// Another one took its place, or it failed.
    Redundant,
}

impl State {
    /// `ServiceWorker.state`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Installing => "installing",
            Self::Installed => "installed",
            Self::Activating => "activating",
            Self::Activated => "activated",
            Self::Redundant => "redundant",
        }
    }
}

/// One version of a worker.
#[derive(Debug)]
pub struct Version {
    /// Its number in the session.
    pub id: u64,
    /// The registration it is of.
    pub registration: u64,
    /// The address of its script.
    pub url: Url,
    /// `type: "module"`.
    pub module: bool,
    /// Its script.
    pub script: String,
    /// The headers it came with: its policies.
    pub headers: Vec<(String, String)>,
    /// The scripts it imported, by address: the address they came from and their text.
    pub imports: RefCell<BTreeMap<String, (String, String)>>,
    /// Where it is in its life.
    pub state: Cell<State>,
    /// It listens for `fetch`.
    pub fetches: Cell<bool>,
    /// It called `skipWaiting()`.
    pub hurried: Cell<bool>,
    /// One more for each document it controls.
    pub users: Rc<()>,
}

impl Version {
    /// The script it was installed with at `url`: the address it came from and its text.
    pub fn kept(&self, url: &Url) -> Option<(Url, String)> {
        if self.module && *url == self.url {
            return Some((url.clone(), self.script.clone()));
        }
        let imports = self.imports.borrow();
        let (from, text) = imports.get(url.as_str())?;
        Some((Url::parse(from).ok()?, text.clone()))
    }

    /// Keeps a script it imported.
    pub fn keep(&self, url: &Url, from: &Url, text: &str) {
        let kept = (from.to_string(), text.to_string());
        self.imports.borrow_mut().insert(url.to_string(), kept);
    }

    /// Whether a document is controlled by it.
    pub fn used(&self) -> bool {
        Rc::strong_count(&self.users) > 1
    }
}

/// The versions of a registration.
#[derive(Debug, Clone, Default)]
pub struct Versions {
    /// The one being installed: it ends with the page that installs it.
    pub installing: Weak<Version>,
    /// The one that waits.
    pub waiting: Option<Rc<Version>>,
    /// The one that answers.
    pub active: Option<Rc<Version>>,
}

/// A worker registered for the addresses that start with `scope`.
#[derive(Debug)]
pub struct Registration {
    /// Its number in the session.
    pub id: u64,
    /// The start of the addresses.
    pub scope: Url,
    /// `updateViaCache`.
    pub via: RefCell<String>,
    /// Its versions.
    pub versions: RefCell<Versions>,
    /// `unregister()` was called; it ends with the last page it controls.
    pub ended: Cell<bool>,
}

impl Registration {
    /// The latest version there is.
    pub fn newest(&self) -> Option<Rc<Version>> {
        let v = self.versions.borrow();
        v.installing
            .upgrade()
            .or_else(|| v.waiting.clone())
            .or_else(|| v.active.clone())
    }

    /// The version that answers requests.
    pub fn active(&self) -> Option<Rc<Version>> {
        self.versions.borrow().active.clone()
    }

    /// Whether it was ended and no page uses it.
    fn over(&self) -> bool {
        self.ended.get() && !self.active().is_some_and(|v| v.used())
    }
}

/// The registrations of a session.
#[derive(Debug, Clone, Default)]
pub struct Workers {
    sites: BTreeMap<String, Vec<Rc<Registration>>>,
    last: u64,
}

impl Workers {
    /// A new number.
    pub fn number(&mut self) -> u64 {
        self.last += 1;
        self.last
    }

    /// The registrations of a site, in the order they were made.
    pub fn of(&mut self, key: &str) -> Vec<Rc<Registration>> {
        let Some(list) = self.sites.get_mut(key) else {
            return Vec::new();
        };
        list.retain(|r| r.newest().is_some());
        list.iter().filter(|r| !r.ended.get()).cloned().collect()
    }

    /// The registration `id` of a site, also one that ends.
    pub fn by_id(&self, key: &str, id: u64) -> Option<Rc<Registration>> {
        let mut all = self.sites.get(key)?.iter();
        all.find(|r| r.id == id).cloned()
    }

    /// The registration for the document at `url`: the one with the longest scope it starts
    /// with.
    pub fn matching(&mut self, key: &str, url: &Url) -> Option<Rc<Registration>> {
        if self.sites.is_empty() {
            return None;
        }
        let mut url = url.clone();
        url.set_fragment(None);
        let all = self.of(key).into_iter();
        all.filter(|r| url.as_str().starts_with(r.scope.as_str()))
            .max_by_key(|r| r.scope.as_str().len())
    }

    /// The registration of exactly `scope`, made when it is not there (`None`: too many).
    pub fn register(&mut self, key: &str, scope: &Url, via: &str) -> Option<Rc<Registration>> {
        let there = self.of(key);
        if let Some(r) = there.iter().find(|r| r.scope == *scope) {
            *r.via.borrow_mut() = via.to_string();
            return Some(r.clone());
        }
        if there.len() >= MAX_REGISTRATIONS {
            return None;
        }
        let r = Rc::new(Registration {
            id: self.number(),
            scope: scope.clone(),
            via: RefCell::new(via.to_string()),
            versions: RefCell::default(),
            ended: Cell::new(false),
        });
        // One that was ended and is registered again is a new one.
        let list = self.sites.entry(key.to_string()).or_default();
        // The page that ends one tells its worker; one whose page is gone is left here.
        if list.len() > 2 * MAX_REGISTRATIONS {
            list.retain(|r| !r.over());
        }
        list.push(r.clone());
        Some(r)
    }

    /// Takes out the registration `id` of a site.
    pub fn remove(&mut self, key: &str, id: u64) {
        if let Some(list) = self.sites.get_mut(key) {
            list.retain(|r| r.id != id);
        }
    }
}

/// The start of the addresses a worker at `script` may answer for, as an address: `scope` as the
/// page gave it, or the script's folder. `Err`: what is wrong with it.
pub fn scope(script: &Url, scope: Option<&str>, base: &Url) -> Result<Url, String> {
    if !matches!(script.scheme(), "http" | "https") {
        return Err("The URL protocol of the script is not supported.".into());
    }
    let escaped = |u: &Url| {
        let p = u.path().to_ascii_lowercase();
        p.contains("%2f") || p.contains("%5c")
    };
    let mut scope = match scope {
        Some(s) => base.join(s),
        None => script.join("./"),
    }
    .map_err(|_| "The provided scope is not a valid URL.".to_string())?;
    scope.set_fragment(None);
    if !matches!(scope.scheme(), "http" | "https") {
        return Err("The URL protocol of the scope is not supported.".into());
    }
    if escaped(script) || escaped(&scope) {
        return Err(
            "The provided scope or scriptURL includes a disallowed escape character.".into(),
        );
    }
    Ok(scope)
}

/// Whether the worker at `script` may have `scope`: its own folder, or what its server names
/// (`Service-Worker-Allowed`). `Err`: the longest scope it may have.
pub fn allowed(script: &Url, scope: &Url, header: Option<&str>) -> Result<(), String> {
    let most = match header {
        Some(h) => script
            .join(h.trim())
            .ok()
            .filter(|u| u.origin() == script.origin()),
        None => script.join("./").ok(),
    };
    let most = most.map(|u| u.path().to_string()).unwrap_or_default();
    if !most.is_empty() && scope.origin() == script.origin() && scope.path().starts_with(&most) {
        Ok(())
    } else {
        Err(most)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(s: &str) -> Url {
        Url::parse(s).unwrap_or_else(|e| panic!("{s}: {e}"))
    }

    /// 257 [SR-001]: a worker answers for its folder, unless its server allows more.
    #[test]
    fn a_scope_is_the_scripts_folder_or_what_the_server_allows() {
        let script = url("https://a.test/app/sw.js");
        let page = url("https://a.test/app/start/");
        let of = |s: Option<&str>| scope(&script, s, &page).map(String::from);
        assert_eq!(of(None).as_deref(), Ok("https://a.test/app/"));
        assert_eq!(of(Some("x#y")).as_deref(), Ok("https://a.test/app/start/x"));
        assert!(of(Some("/app/%2Fx")).is_err() && of(Some("data:x")).is_err());
        let may = |s: &str, h: Option<&str>| allowed(&script, &url(s), h);
        assert_eq!(may("https://a.test/app/x", None), Ok(()));
        assert_eq!(may("https://a.test/", None), Err("/app/".into()));
        assert_eq!(may("https://a.test/", Some("/")), Ok(()));
        assert!(may("https://a.test/app/x", Some("/other/")).is_err());
        assert!(may("https://b.test/app/", Some("https://b.test/")).is_err());
        assert!(may("https://a.test/app/x", Some("https://b.test/")).is_err());
    }

    fn version(w: &mut Workers, r: &Registration) -> Rc<Version> {
        Rc::new(Version {
            id: w.number(),
            registration: r.id,
            url: url("https://a.test/sw.js"),
            module: false,
            script: String::new(),
            headers: Vec::new(),
            imports: RefCell::default(),
            state: Cell::new(State::Activated),
            fetches: Cell::new(true),
            hurried: Cell::new(false),
            users: Rc::new(()),
        })
    }

    /// 257 [SR-001]: the longest scope wins, a site never gets the worker of another, and one
    /// that ended stays for the pages it controls only.
    #[test]
    fn a_document_gets_the_worker_of_its_site_and_place() {
        let mut w = Workers::default();
        let mut add = |key: &str, scope: &str| {
            let r = w.register(key, &url(scope), "imports");
            let r = r.unwrap_or_else(|| panic!("too many"));
            let v = version(&mut w, &r);
            r.versions.borrow_mut().active = Some(v);
            r
        };
        let all = add("https://a.test", "https://a.test/");
        let deep = add("https://a.test", "https://a.test/app/");
        let mut at = |key: &str, u: &str| w.matching(key, &url(u)).map(|r| r.id);
        assert_eq!(
            at("https://a.test", "https://a.test/app/x#y"),
            Some(deep.id)
        );
        assert_eq!(at("https://a.test", "https://a.test/other"), Some(all.id));
        assert_eq!(at("https://a.test^https://b.test", "https://a.test/"), None);
        assert_eq!(at("https://b.test", "https://b.test/"), None);
        let held = deep.active().map(|v| v.users.clone());
        deep.ended.set(true);
        assert_eq!(at("https://a.test", "https://a.test/app/x"), Some(all.id));
        assert!(held.is_some());
    }

    /// 257 [SR-001]: an installation that its page did not finish leaves nothing.
    #[test]
    fn a_version_that_was_not_installed_is_gone_with_its_page() {
        let mut w = Workers::default();
        let Some(r) = w.register("k", &url("https://a.test/"), "imports") else {
            panic!("too many")
        };
        let v = version(&mut w, &r);
        r.versions.borrow_mut().installing = Rc::downgrade(&v);
        assert_eq!(w.of("k").len(), 1);
        drop(v);
        assert!(w.of("k").is_empty());
    }
}
