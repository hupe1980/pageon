//! The windows of a session and what passes between them: who opened whom, which are closed,
//! messages, and one window sending another to an address.
//!
//! Each tab is a window. A page sees a window of another tab as a cross-origin window
//! ([`crate::frames`]), whatever its origin: tabs share no engine.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;

use crate::dom::broadcast::Cast;
use crate::frames::MAX_MAIL;
use crate::realm::NavRequest;

/// `Cross-Origin-Opener-Policy` of a document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OpenerPolicy {
    /// None given: `unsafe-none`.
    #[default]
    Open,
    /// `same-origin-allow-popups`.
    AllowPopups,
    /// `noopener-allow-popups`.
    NoOpener,
    /// `same-origin`.
    SameOrigin,
}

impl OpenerPolicy {
    /// Reads the header's value; its parameters are left out.
    pub fn parse(header: Option<&str>) -> Self {
        match header.and_then(|h| h.split(';').next()).map(str::trim) {
            Some("same-origin") => Self::SameOrigin,
            Some("same-origin-allow-popups") => Self::AllowPopups,
            Some("noopener-allow-popups") => Self::NoOpener,
            _ => Self::Open,
        }
    }
}

/// A message from one window to another.
#[derive(Debug, Clone)]
pub struct Letter {
    /// The sending window.
    pub from: u32,
    /// The window it is for.
    pub to: u32,
    /// The sender's origin.
    pub origin: String,
    /// The origin the receiver must have (`None`: any).
    pub target_origin: Option<String>,
    /// The structured clone.
    pub data: Vec<u8>,
}

/// Most things a window asks to be told of; pages rarely ask for more than one.
const MAX_HEARD: usize = 1024;

/// What a site told its documents, on the way to a window.
#[derive(Debug, Clone)]
pub struct Told {
    /// The window it is for.
    to: u32,
    /// Whose documents it is for.
    pub(crate) key: String,
    /// What is told.
    pub(crate) cast: Rc<Cast>,
}

/// Where another window sent a window.
#[derive(Debug, Clone)]
pub struct Sent {
    /// The document that asked: the navigation is its request.
    pub client: pageon_net::Client,
    /// The request (`None`: load the page again).
    pub request: Option<NavRequest>,
}

#[derive(Debug, Default)]
struct Window {
    opener: Option<u32>,
    name: String,
    /// The policy and origin of its document (`None`: nothing loaded yet).
    document: Option<(OpenerPolicy, String)>,
    /// Its address.
    url: String,
    /// A script opened it, so it may close itself.
    scripted: bool,
    /// Its opener no longer reaches it.
    cut: bool,
    closed: bool,
    sent: Option<Sent>,
    /// Its scripts ran while another tab was used.
    stirred: bool,
    /// What a window it opened did last, for its tab to say.
    told: Option<String>,
    /// Its `sessionStorage`, by storage key.
    session: HashMap<String, pageon_net::Storage>,
    /// What its documents asked to be told of: by storage key, the messages of a channel or
    /// (`None`) changes of `localStorage`.
    heard: HashSet<(String, Option<String>)>,
}

/// The windows of a session.
#[derive(Debug, Default)]
pub struct Windows {
    list: Vec<Window>,
    mail: VecDeque<Letter>,
    casts: VecDeque<Told>,
}

/// A window's place among those of its session. Dropping it closes the window.
#[derive(Debug)]
pub struct Place {
    /// The session's windows.
    pub windows: Rc<RefCell<Windows>>,
    /// This one.
    pub id: u32,
}

impl Place {
    /// Whether the window closed.
    pub fn gone(&self) -> bool {
        self.windows.borrow().gone(self.id)
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        if let Ok(mut w) = self.windows.try_borrow_mut() {
            w.close(self.id);
        }
    }
}

impl Windows {
    fn get(&self, id: u32) -> Option<&Window> {
        self.list.get(id as usize)
    }

    fn get_mut(&mut self, id: u32) -> Option<&mut Window> {
        self.list.get_mut(id as usize)
    }

    /// Adds a window. `opener` is the window it can reach; `scripted`: a page opened it.
    pub fn add(&mut self, opener: Option<u32>, name: &str, scripted: bool) -> u32 {
        self.list.push(Window {
            opener,
            name: name.to_string(),
            scripted,
            ..Window::default()
        });
        u32::try_from(self.list.len() - 1).unwrap_or(u32::MAX)
    }

    /// The open window named `name` that `by` opened.
    pub fn named(&self, by: u32, name: &str) -> Option<u32> {
        let i = self.list.iter().position(|w| {
            !name.is_empty() && w.name == name && w.opener == Some(by) && !w.closed && !w.cut
        })?;
        u32::try_from(i).ok()
    }

    /// The window's opener, unless the link was cut.
    pub fn opener(&self, id: u32) -> Option<u32> {
        self.get(id).filter(|w| !w.cut)?.opener
    }

    /// The window's name.
    pub fn name(&self, id: u32) -> &str {
        self.get(id).map_or("", |w| &w.name)
    }

    /// `closed`, as another window reads it.
    pub fn closed(&self, id: u32) -> bool {
        self.get(id).is_none_or(|w| w.closed || w.cut)
    }

    /// Whether the window closed, whoever asks.
    pub fn gone(&self, id: u32) -> bool {
        self.get(id).is_none_or(|w| w.closed)
    }

    /// Closes a window.
    pub fn close(&mut self, id: u32) {
        if let Some(w) = self.get_mut(id) {
            w.closed = true;
            w.sent = None;
            w.session = HashMap::new();
            w.heard = HashSet::new();
        }
        self.mail.retain(|l| l.to != id);
        self.casts.retain(|c| c.to != id);
    }

    /// `close()` by a script, on its own window or one it can reach: only a window that a
    /// script opened closes.
    pub fn close_by_script(&mut self, id: u32) {
        if self.get(id).is_some_and(|w| w.scripted) {
            self.close(id);
        }
    }

    /// The window's page changed to a document of `origin` with `policy`: cuts the links the
    /// policies do not allow.
    pub fn shows(&mut self, id: u32, policy: OpenerPolicy, origin: &str, url: &str) {
        let now = (policy, origin.to_string());
        let opener = self.opener(id).and_then(|o| self.get(o)?.document.clone());
        if let Some(w) = self.get_mut(id) {
            w.cut |= opener.is_some_and(|o| !linked(&o, &now));
            w.document = Some(now.clone());
            w.url = url.to_string();
        }
        for w in &mut self.list {
            if w.opener == Some(id) {
                w.cut |= w.document.as_ref().is_some_and(|d| !linked(&now, d));
            }
        }
    }

    /// The window's page moved to `url` without a load.
    pub fn moved(&mut self, id: u32, url: &str) {
        if let Some(w) = self.get_mut(id) {
            w.url = url.to_string();
        }
    }

    /// The origin and address of the window's page, as another window may read them.
    pub fn page(&self, id: u32) -> Option<(&str, &str)> {
        let w = self.get(id).filter(|w| !w.cut && !w.closed)?;
        Some((&w.document.as_ref()?.1, &w.url))
    }

    /// The windows linked with this one: its opener and those it opened.
    pub fn linked(&self, id: u32) -> Vec<u32> {
        let opened = (0..self.list.len()).filter(|&i| {
            let w = &self.list[i];
            w.opener == Some(id) && !w.cut
        });
        self.opener(id)
            .into_iter()
            .chain(opened.filter_map(|i| u32::try_from(i).ok()))
            .filter(|&i| !self.gone(i))
            .collect()
    }

    /// Sends a window to another page.
    pub fn send(&mut self, id: u32, to: Sent) {
        if !self.closed(id)
            && let Some(w) = self.get_mut(id)
        {
            w.sent = Some(to);
        }
    }

    /// Where the window was sent since the last call.
    pub fn take_sent(&mut self, id: u32) -> Option<Sent> {
        self.get_mut(id)?.sent.take()
    }

    /// Whether something waits for the window's tab: an address, or what its scripts asked for
    /// while another tab was used.
    pub fn waits(&self, id: u32) -> bool {
        self.get(id).is_some_and(|w| w.stirred || w.sent.is_some())
    }

    /// Leaves the last words of window `id` with its opener.
    pub fn tell_opener(&mut self, id: u32, line: String) {
        if let Some(w) = self.opener(id).and_then(|o| self.get_mut(o)) {
            w.told = Some(line);
            w.stirred = true;
        }
    }

    /// What was left for the window.
    pub fn take_told(&mut self, id: u32) -> Option<String> {
        self.get_mut(id)?.told.take()
    }

    /// Notes that the window's scripts ran while another tab was used.
    pub fn stir(&mut self, id: u32, on: bool) {
        if let Some(w) = self.get_mut(id) {
            w.stirred = on;
        }
    }

    /// Queues a message; `false` when too many wait.
    pub fn post(&mut self, letter: Letter) -> bool {
        if self.closed(letter.to) {
            return true;
        }
        if self.mail.len() >= MAX_MAIL {
            return false;
        }
        self.mail.push_back(letter);
        true
    }

    /// The messages for a window, in order.
    pub fn take_mail(&mut self, id: u32) -> Vec<Letter> {
        let (mine, rest) = std::mem::take(&mut self.mail)
            .into_iter()
            .partition(|l| l.to == id);
        self.mail = rest;
        Vec::from_iter::<VecDeque<Letter>>(mine)
    }

    /// The windows that messages wait for.
    pub fn with_mail(&self) -> Vec<u32> {
        let to = self.mail.iter().map(|l| l.to);
        let mut all: Vec<u32> = to.chain(self.casts.iter().map(|c| c.to)).collect();
        all.sort_unstable();
        all.dedup();
        all
    }

    /// The `sessionStorage` area of a storage key in a window (`None`: it closed).
    pub(crate) fn session_storage(
        &mut self,
        id: u32,
        key: &str,
    ) -> Option<&mut pageon_net::Storage> {
        let w = self.get_mut(id).filter(|w| !w.closed)?;
        Some(w.session.entry(key.to_string()).or_default())
    }

    /// Window `to` starts with a copy of what `from`, which opened it, has in `sessionStorage`.
    pub(crate) fn copy_session(&mut self, from: u32, to: u32) {
        let areas = self.get(from).map(|w| w.session.clone());
        if let (Some(areas), Some(w)) = (areas, self.get_mut(to)) {
            w.session = areas;
        }
    }

    /// A document in window `id` asks to be told what others of `key` say.
    pub(crate) fn hear(&mut self, id: u32, key: String, channel: Option<String>) {
        if let Some(w) = self.get_mut(id)
            && w.heard.len() < MAX_HEARD
        {
            w.heard.insert((key, channel));
        }
    }

    /// Tells the other windows that asked for it; `false` when too many wait.
    pub(crate) fn cast(&mut self, from: u32, key: &str, cast: &Rc<Cast>) -> bool {
        let channel = match &**cast {
            Cast::Message { name, .. } => Some(name.clone()),
            Cast::Storage { .. } | Cast::Database(_) => None,
        };
        let asked = (key.to_string(), channel);
        for (i, w) in self.list.iter().enumerate() {
            let to = u32::try_from(i).unwrap_or(u32::MAX);
            if to == from || w.closed || !w.heard.contains(&asked) {
                continue;
            }
            if self.casts.len() >= MAX_MAIL {
                return false;
            }
            self.casts.push_back(Told {
                to,
                key: key.to_string(),
                cast: cast.clone(),
            });
        }
        true
    }

    /// Tells one window something about the databases of a site. These are bounded where they
    /// are made: a lost one would leave a document waiting.
    pub(crate) fn tell(&mut self, to: u32, key: &str, notice: pageon_net::idb::turns::Notice) {
        if !self.gone(to) {
            self.casts.push_back(Told {
                to,
                key: key.to_string(),
                cast: Rc::new(Cast::Database(notice)),
            });
        }
    }

    /// What was told to a window, in order.
    pub(crate) fn take_casts(&mut self, id: u32) -> Vec<Told> {
        let (mine, rest): (VecDeque<Told>, _) = std::mem::take(&mut self.casts)
            .into_iter()
            .partition(|c| c.to == id);
        self.casts = rest;
        mine.into()
    }
}

/// Whether an opener and the window it opened may keep their link.
fn linked(opener: &(OpenerPolicy, String), popup: &(OpenerPolicy, String)) -> bool {
    use OpenerPolicy::{AllowPopups, NoOpener, Open, SameOrigin};
    match (opener.0, popup.0) {
        (_, NoOpener) | (SameOrigin, Open) => false,
        (Open | AllowPopups | NoOpener, Open) => true,
        (a @ (AllowPopups | SameOrigin), b) => a == b && opener.1 == popup.1,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opener_policies_cut_the_link_in_both_directions() {
        use OpenerPolicy::{AllowPopups, NoOpener, Open, SameOrigin};
        let (a, b) = ("https://a.test", "https://b.test");
        for (opener, popup, kept) in [
            ((Open, a), (Open, b), true),
            ((AllowPopups, a), (Open, b), true),
            ((NoOpener, a), (Open, b), true),
            ((SameOrigin, a), (Open, a), false),
            ((SameOrigin, a), (SameOrigin, a), true),
            ((SameOrigin, a), (SameOrigin, b), false),
            ((Open, a), (SameOrigin, a), false),
            ((Open, a), (AllowPopups, b), false),
            ((Open, a), (NoOpener, a), false),
        ] {
            let mut w = Windows::default();
            let one = w.add(None, "", false);
            w.shows(one, opener.0, opener.1, "");
            let two = w.add(Some(one), "in", true);
            w.shows(two, popup.0, popup.1, "");
            assert_eq!(w.opener(two).is_some(), kept, "{opener:?} {popup:?}");
            assert_eq!(w.closed(two), !kept, "{opener:?} {popup:?}");
            assert!(!w.gone(two));
        }
        assert_eq!(
            OpenerPolicy::parse(Some("same-origin; report-to=\"x\"")),
            SameOrigin
        );
        assert_eq!(OpenerPolicy::parse(Some("nonsense")), Open);
    }

    #[test]
    fn only_a_window_a_script_opened_closes_by_script() {
        let mut w = Windows::default();
        let one = w.add(None, "", false);
        let two = w.add(Some(one), "", true);
        w.close_by_script(one);
        w.close_by_script(two);
        assert!(!w.gone(one) && w.gone(two));
    }
}
