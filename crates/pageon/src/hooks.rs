//! The extensions of a session, where they take part. What they do with requests and answers is
//! inside the recording, so a replay has it without them. What they do with the steps of the
//! agent and with secrets is asked by the broker.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use pageon_agent::quote::{clip, quote};
use pageon_env::{Acting, Arrivals, Begun, Env, NetError, PageScript, Request, Response};
use pageon_env::{StreamCall, StreamReply};
use serde_json::Value;

use crate::Verdict;
use crate::extension::Waiting;
use crate::extension::{Approval, Event, Extension, Handoff, OnRequest, Outgoing, Page, Seen};
use crate::plugin::Plugin;
use crate::scripted::{Scripted, content_type};

/// Longest note, in characters.
const MAX_NOTE: usize = 1000;
/// Longest reason, in characters.
const MAX_REASON: usize = 300;
/// Headers that belong to the connection and to the cookie jar.
const KEPT_HEADERS: [&str; 3] = ["cookie", "host", "content-length"];

/// An extension, and what it is called.
#[derive(Clone)]
pub(crate) struct Member {
    code: Rc<dyn Extension>,
    /// `the plugin adblock`
    who: String,
    events: Vec<Event>,
}

impl Member {
    fn new(code: Rc<dyn Extension>, what: &str) -> Self {
        Self {
            who: format!("the {what} {}", code.name()),
            events: code.events(),
            code,
        }
    }

    pub(crate) fn of(code: impl Extension + 'static) -> Self {
        Self::new(Rc::new(code), "extension")
    }

    pub(crate) fn name(&self) -> &str {
        self.code.name()
    }

    pub(crate) fn has(&self, event: Event) -> bool {
        self.events.contains(&event)
    }

    fn wants(&self, event: Event, seen: &Seen<'_>) -> bool {
        self.has(event) && self.code.wants(event, seen)
    }

    fn says(&self, why: &str) -> String {
        format!("{} says {}", self.who, quote(&clip(why, MAX_REASON)))
    }

    fn failed(&self, why: &str) -> String {
        format!("{} failed: {}", self.who, clip(why, MAX_NOTE))
    }
}

/// The extensions, in the order the operator named them.
#[derive(Default)]
pub(crate) struct Plugins {
    all: Vec<Member>,
    /// Those of them that are folders, for their tools.
    folders: Vec<Rc<Plugin>>,
    page_scripts: Vec<PageScript>,
    /// The notes on the page before: they are not told again.
    told: RefCell<Vec<String>>,
}

impl std::fmt::Debug for Plugins {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list()
            .entries(self.all.iter().map(Member::name))
            .finish()
    }
}

/// What became of a request.
enum Asked {
    /// With what was added; `None`: as it is.
    Send(Option<Box<Request>>),
    Answered(Response),
}

impl Plugins {
    pub(crate) fn new(folders: Vec<Rc<Plugin>>, others: &[Member]) -> Result<Self, String> {
        let mut page_scripts = Vec::new();
        for p in &folders {
            page_scripts.extend(p.page_scripts()?);
        }
        let own = folders
            .iter()
            .map(|p| Member::new(Rc::new(Scripted(p.clone())), "plugin"));
        Ok(Self {
            all: own.chain(others.iter().cloned()).collect(),
            folders,
            page_scripts,
            told: RefCell::default(),
        })
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.all.is_empty()
    }

    pub(crate) fn has(&self, event: Event) -> bool {
        self.all.iter().any(|m| m.has(event))
    }

    /// The value of `secret://EXTENSION/NAME` for `origin`; `None` when `name` is of none. A
    /// failure never holds what the extension said: it may be the value.
    pub(crate) fn secret(&self, name: &str, origin: &str) -> Option<Result<String, String>> {
        let (of, name) = name.split_once('/')?;
        let member = self.all.iter().find(|m| m.name() == of)?;
        if !member.has(Event::Secret) {
            return None;
        }
        Some(match member.code.secret(name, origin) {
            Ok(Some(v)) if !v.is_empty() && v.len() <= 4096 => Ok(v),
            Ok(Some(_)) => Err(member.failed("a secret has 1 to 4096 bytes")),
            Ok(None) => Err(format!("{} has none for {origin}", member.who)),
            Err(why) => {
                eprintln!("warning: {}", member.failed(&why));
                Err(format!("{} failed; its log says why", member.who))
            }
        })
    }

    /// Whether all that take `approve` say yes. `false` when there is none.
    pub(crate) fn approve(&self, what: Approval<'_>) -> bool {
        let mut asked = false;
        for m in self.all.iter().filter(|m| m.has(Event::Approve)) {
            asked = true;
            match m.code.approve(what) {
                Ok(true) => {}
                Ok(false) => return false,
                Err(why) => {
                    eprintln!("warning: {}", m.failed(&why));
                    return false;
                }
            }
        }
        asked
    }

    /// Tells the first extension that takes it of a handoff; `None` when there is none.
    pub(crate) fn hand_off(
        &self,
        reason: &str,
        challenges: &[String],
        url: String,
        link: &str,
    ) -> Option<Result<Waiting, String>> {
        let m = self.all.iter().find(|m| m.has(Event::Handoff))?;
        let (handoff, waiting) = Handoff::new(reason, challenges, url, link);
        let told = m.code.handoff(handoff);
        Some(told.map(|()| waiting).map_err(|why| m.failed(&why)))
    }

    /// The tools of all plugins.
    pub(crate) fn tools(&self) -> Vec<Value> {
        let mut all = Vec::new();
        for plugin in &self.folders {
            match plugin.tools() {
                Ok(tools) => all.extend(tools),
                Err(why) => eprintln!("warning: {why}"),
            }
        }
        all
    }

    /// Runs the tool `PLUGIN_NAME`; `None` when it is of no plugin.
    pub(crate) fn call(&self, name: &str, input: &Value) -> Option<Result<String, String>> {
        let (plugin, tool) = name.split_once('_')?;
        let plugin = self.folders.iter().find(|p| p.name() == plugin)?;
        plugin.has_tools().then(|| plugin.tool(tool, input))
    }

    /// The session is over.
    pub(crate) fn end(&self) {
        for m in self.all.iter().filter(|m| m.has(Event::End)) {
            m.code.end();
        }
    }

    /// Asks about a request: the first that blocks or answers decides.
    fn before(&self, req: &Request) -> Result<Asked, NetError> {
        let mut sent = None;
        if self.has(Event::Request) {
            let shown = outgoing(req);
            for m in &self.all {
                if !m.wants(Event::Request, &seen(&shown, None)) {
                    continue;
                }
                let failed = |why: String| NetError::Blocked(m.failed(&why));
                match m.code.request(&shown).map_err(failed)? {
                    OnRequest::Send => {}
                    OnRequest::Headers(headers) => {
                        let req = sent.get_or_insert_with(|| Box::new(req.clone()));
                        add_headers(req, headers).map_err(failed)?;
                    }
                    OnRequest::Block(why) => return Err(NetError::Blocked(m.says(&why))),
                    OnRequest::Answer(r) => return Ok(Asked::Answered(made(r, &[]))),
                }
            }
        }
        Ok(Asked::Send(sent))
    }

    /// Passes an answer through the extensions, one after the other.
    fn after(&self, req: &Request, mut answer: Response) -> Result<Response, NetError> {
        if !self.has(Event::Response) {
            return Ok(answer);
        }
        let shown = outgoing(req);
        for m in &self.all {
            let kind = content_type(&answer);
            if !m.wants(Event::Response, &seen(&shown, Some(&kind))) {
                continue;
            }
            match m.code.response(&shown, &answer) {
                Ok(Some(r)) => answer = made(r, &answer.headers),
                Ok(None) => {}
                Err(why) => return Err(NetError::Blocked(m.failed(&why))),
            }
        }
        Ok(answer)
    }
}

impl pageon_env::Hooks for Plugins {
    fn action(&self, kind: &str, show: &mut dyn FnMut() -> Acting) -> Result<(), String> {
        let mut shown = None;
        let first = Seen {
            action: Some(kind),
            ..Seen::default()
        };
        for m in &self.all {
            if !m.wants(Event::Action, &first) {
                continue;
            }
            let acting = &*shown.get_or_insert_with(&mut *show);
            match m.code.action(acting).map_err(|why| m.failed(&why))? {
                Verdict::Allow => {}
                Verdict::Deny(why) => return Err(m.says(&why)),
                Verdict::Ask if self.approve(Approval::Act(acting)) => {}
                Verdict::Ask if self.has(Event::Approve) => {
                    return Err(format!("{} asked for approval, and nobody gave it", m.who));
                }
                Verdict::Ask => {
                    return Err(format!(
                        "{} asks for approval, and no handler takes \"approve\"",
                        m.who
                    ));
                }
            }
        }
        Ok(())
    }

    fn page(&self, url: &str, read: &mut dyn FnMut() -> (String, String)) -> Vec<String> {
        let mut page = None;
        let mut notes = Vec::new();
        let seen = Seen {
            url: Some(url),
            ..Seen::default()
        };
        for m in self.all.iter().filter(|m| m.wants(Event::Page, &seen)) {
            let page = &*page.get_or_insert_with(|| {
                let (title, text) = read();
                Page::new(url, title, text)
            });
            match m.code.page(page) {
                Ok(said) => notes.extend(said.iter().map(|note| {
                    let from = m.who.trim_start_matches("the ");
                    format!("note from {from}: {}", quote(&clip(note, MAX_NOTE)))
                })),
                Err(why) => notes.push(m.failed(&why)),
            }
        }
        let before = self.told.replace(notes.clone());
        notes.retain(|n| !before.contains(n));
        notes
    }

    fn page_scripts(&self) -> &[PageScript] {
        &self.page_scripts
    }
}

/// A request as an extension sees it: no cookies, handles in place of secrets, and nothing of
/// what a person typed.
fn outgoing(req: &Request) -> Outgoing {
    let kind = match req.source.destination.as_str() {
        "" | "empty" => "fetch",
        "iframe" => "frame",
        kind => kind,
    };
    Outgoing {
        url: crate::sends::shown_url(req),
        method: req.method.clone(),
        kind: kind.into(),
        site: req.source.site.clone(),
    }
}

fn seen<'a>(shown: &'a Outgoing, content_type: Option<&'a str>) -> Seen<'a> {
    Seen {
        url: Some(&shown.url),
        kind: Some(&shown.kind),
        content_type,
        action: None,
    }
}

/// An answer that an extension made. The cookies and dates of the one it stands for stay.
fn made(r: Response, of: &[(String, String)]) -> Response {
    let kept = |k: &str| matches!(k, "set-cookie" | "date" | "last-modified");
    let mut headers: Vec<_> = of.iter().filter(|(k, _)| kept(k)).cloned().collect();
    headers.extend(r.headers.into_iter().filter(|(k, _)| !kept(k)));
    Response {
        status: r.status,
        headers,
        body: r.body,
        cache: Default::default(),
    }
}

fn add_headers(req: &mut Request, headers: Vec<(String, String)>) -> Result<(), String> {
    for (name, value) in headers {
        let name = name.to_ascii_lowercase();
        let word = !name.is_empty()
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b));
        if !word
            || !value
                .bytes()
                .all(|b| b == b'\t' || (b' '..=b'~').contains(&b))
        {
            return Err(format!(
                "the header {name:?} has no name or text that can be sent"
            ));
        }
        if KEPT_HEADERS.contains(&name.as_str()) {
            return Err(format!("the header {name} cannot be set"));
        }
        req.headers.retain(|(k, _)| !k.eq_ignore_ascii_case(&name));
        req.headers.push((name, value));
    }
    Ok(())
}

/// The network with the plugins around it.
pub(crate) struct Hooked<E: Env> {
    inner: E,
    plugins: Rc<Plugins>,
    /// Requests that are out, by ticket: their answers pass the plugins.
    out: RefCell<HashMap<u64, Request>>,
}

impl<E: Env> Hooked<E> {
    pub(crate) fn new(inner: E, plugins: Rc<Plugins>) -> Self {
        Self {
            inner,
            plugins,
            out: RefCell::default(),
        }
    }
}

impl<E: Env> Env for Hooked<E> {
    fn wraps(&self) -> Option<&dyn Env> {
        Some(&self.inner)
    }

    fn fetch(&self, req: &Request) -> Result<Response, NetError> {
        match self.plugins.before(req)? {
            Asked::Answered(r) => Ok(r),
            Asked::Send(sent) => {
                let answer = self.inner.fetch(sent.as_deref().unwrap_or(req))?;
                self.plugins.after(req, answer)
            }
        }
    }

    fn fetch_all(&self, reqs: &[Request]) -> Vec<Result<Response, NetError>> {
        if self.plugins.is_empty() {
            return self.inner.fetch_all(reqs);
        }
        let asked: Vec<_> = reqs.iter().map(|r| self.plugins.before(r)).collect();
        let sent = asked.iter().zip(reqs).filter_map(|(a, req)| match a {
            Ok(Asked::Send(sent)) => Some(sent.as_deref().unwrap_or(req).clone()),
            _ => None,
        });
        let sent: Vec<Request> = sent.collect();
        let mut answers = self.inner.fetch_all(&sent).into_iter();
        let all = reqs.iter().zip(asked);
        all.map(|(req, asked)| match asked? {
            Asked::Answered(r) => Ok(r),
            Asked::Send(_) => match answers.next() {
                Some(r) => self.plugins.after(req, r?),
                None => Err(NetError::Network("no answer".into())),
            },
        })
        .collect()
    }

    fn begin(&self, req: &Request, now_ms: u64) -> Option<Begun> {
        if self.plugins.is_empty() {
            return self.inner.begin(req, now_ms);
        }
        let sent = match self.plugins.before(req) {
            Err(e) => return Some(Begun::Done(Err(e))),
            Ok(Asked::Answered(r)) => return Some(Begun::Done(Ok(r))),
            Ok(Asked::Send(sent)) => sent,
        };
        let sent = sent.as_deref().unwrap_or(req);
        let after = |r: Response| self.plugins.after(req, r);
        Some(match self.inner.begin(sent, now_ms) {
            Some(Begun::Ticket(t)) => {
                if self.plugins.has(Event::Response) {
                    self.out.borrow_mut().insert(t, req.clone());
                }
                Begun::Ticket(t)
            }
            Some(Begun::Done(r)) => Begun::Done(r.and_then(after)),
            // The handlers were asked: it is not asked again as a fetch.
            None => Begun::Done(self.inner.fetch(sent).and_then(after)),
        })
    }

    fn arrivals(&self, now_ms: u64, wait_ms: u64) -> Arrivals {
        let mut arrived = self.inner.arrivals(now_ms, wait_ms);
        for (ticket, answer) in &mut arrived.answers {
            let Some(req) = self.out.borrow_mut().remove(ticket) else {
                continue;
            };
            let taken = std::mem::replace(answer, Err(NetError::Network(String::new())));
            *answer = taken.and_then(|r| self.plugins.after(&req, r));
        }
        arrived
    }

    fn stream(&self, call: &StreamCall) -> Result<StreamReply, NetError> {
        if let StreamCall::Open { req, kind } = call {
            return match self.plugins.before(req)? {
                Asked::Send(None) => self.inner.stream(call),
                Asked::Send(Some(req)) => self.inner.stream(&StreamCall::Open {
                    req: *req,
                    kind: kind.clone(),
                }),
                Asked::Answered(_) => Err(NetError::Blocked(
                    "a plugin answered a connection, which it can only block".into(),
                )),
            };
        }
        self.inner.stream(call)
    }

    fn preconnect(&self, req: &Request) {
        // It may be blocked.
        if !self.plugins.has(Event::Request) {
            self.inner.preconnect(req);
        }
    }

    fn now_ms(&self) -> Result<u64, NetError> {
        self.inner.now_ms()
    }

    fn random_u64(&self) -> Result<u64, NetError> {
        self.inner.random_u64()
    }

    fn preview(&self) -> Option<pageon_env::Replay> {
        self.inner.preview()
    }
}
