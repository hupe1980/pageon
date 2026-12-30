//! The plugins of a session, where they take part. What they do with requests and answers is
//! inside the recording, so a replay has it without them. What they do with the steps of the
//! agent and with secrets is asked by the broker.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use pageon_env::{Acting, Arrivals, Begun, Env, NetError, PageScript, Request, Response};
use pageon_env::{StreamCall, StreamReply};
use serde_json::{Value, json};

use crate::plugin::{Hook, Plugin, Said, Seen};

/// Longest note of a plugin, in characters.
const MAX_NOTE: usize = 1000;
/// Headers that belong to the connection and to the cookie jar.
const KEPT_HEADERS: [&str; 3] = ["cookie", "host", "content-length"];

/// The plugins, in the order the operator named them.
#[derive(Debug, Default)]
pub(crate) struct Plugins {
    all: Vec<Rc<Plugin>>,
    page_scripts: Vec<PageScript>,
    /// The notes on the page before: they are not told again.
    told: RefCell<Vec<String>>,
}

/// What the handlers for `request` made of a request.
enum Asked {
    /// With what they added; `None`: as it is.
    Send(Option<Box<Request>>),
    Answered(Response),
}

impl Plugins {
    pub(crate) fn new(all: Vec<Rc<Plugin>>) -> Result<Self, String> {
        let mut page_scripts = Vec::new();
        for p in &all {
            page_scripts.extend(p.page_scripts()?);
        }
        Ok(Self {
            all,
            page_scripts,
            told: RefCell::default(),
        })
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.all.is_empty()
    }

    fn any(&self, hook: Hook) -> bool {
        self.all.iter().any(|p| p.has(hook))
    }

    fn named(&self, name: &str) -> Option<&Rc<Plugin>> {
        self.all.iter().find(|p| p.name() == name)
    }

    /// The value of `secret://PLUGIN/NAME` for `origin`; `None` when `name` is of no plugin. A
    /// failure never holds what the plugin said: it may be the value.
    pub(crate) fn secret(&self, name: &str, origin: &str) -> Option<Result<String, String>> {
        let (plugin, name) = name.split_once('/')?;
        let plugin = self.named(plugin).filter(|p| p.has(Hook::Secret))?;
        Some(plugin.handlers(Hook::Secret, &Seen::default()).and_then(|handlers| {
            for h in handlers {
                let input = json!({"name": name, "origin": origin});
                match plugin.ask(h, input, None) {
                    Ok(Said::Value(Value::Null)) => {}
                    Ok(Said::Value(Value::String(v))) if !v.is_empty() && v.len() <= 4096 => {
                        return Ok(v);
                    }
                    _ => return Err(plugin.failed("its handler for \"secret\" gave no text")),
                }
            }
            Err(format!("the plugin {} has none for {origin}", plugin.name()))
        }))
    }

    /// The tools of all plugins.
    pub(crate) fn tools(&self) -> Vec<Value> {
        let mut all = Vec::new();
        for plugin in &self.all {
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
        let plugin = self.named(plugin).filter(|p| p.has(Hook::Tool))?;
        Some(plugin.tool(tool, input))
    }

    /// The session is over.
    pub(crate) fn end(&self) {
        for plugin in &self.all {
            let ended = plugin
                .handlers(Hook::End, &Seen::default())
                .and_then(|handlers| {
                    let mut handlers = handlers.into_iter();
                    handlers.try_for_each(|h| plugin.ask(h, Value::Null, None).map(|_| ()))
                });
            if let Err(why) = ended {
                eprintln!("warning: {why}");
            }
        }
    }

    /// Asks the handlers for `request`: the first that blocks or answers decides.
    fn before(&self, req: &Request) -> Result<Asked, NetError> {
        let mut sent = None;
        if self.any(Hook::Request) {
            let shown = Shown::of(req);
            for plugin in &self.all {
                let refused = |why: String| NetError::Blocked(why);
                let handlers = plugin.handlers(Hook::Request, &shown.seen(None));
                for h in handlers.map_err(refused)? {
                    let said = plugin.ask(h, shown.input(), None).map_err(refused)?;
                    let value = match said {
                        Said::Response(r) => return Ok(Asked::Answered(made(r, &[]))),
                        Said::Value(v) => v,
                    };
                    let wrong = |why: &str| NetError::Blocked(plugin.failed(why));
                    match &value {
                        Value::Null => {}
                        Value::Object(o) if o.keys().all(|k| k == "block" || k == "headers") => {
                            if let Some(why) = value["block"].as_str() {
                                let why = plugin.told(why);
                                return Err(NetError::Blocked(format!(
                                    "the plugin {} says {}",
                                    plugin.name(),
                                    pageon_agent::quote::quote(&pageon_agent::quote::clip(
                                        &why, 300
                                    ))
                                )));
                            }
                            let req = sent.get_or_insert_with(|| Box::new(req.clone()));
                            add_headers(req, &value["headers"]).map_err(|why| wrong(&why))?;
                        }
                        _ => {
                            return Err(wrong(
                                "a handler for \"request\" gives { block: \"why\" }, { headers: { … } }, a Response or nothing",
                            ));
                        }
                    }
                }
            }
        }
        Ok(Asked::Send(sent))
    }

    /// Passes an answer through the handlers for `response`, one after the other.
    fn after(&self, req: &Request, mut answer: Response) -> Result<Response, NetError> {
        if !self.any(Hook::Response) {
            return Ok(answer);
        }
        let shown = Shown::of(req);
        for plugin in &self.all {
            let essence = |r: &Response| {
                let all = r.header("content-type").unwrap_or_default();
                let essence = all.split(';').next().unwrap_or_default();
                essence.trim().to_ascii_lowercase()
            };
            let kind = essence(&answer);
            let handlers = plugin.handlers(Hook::Response, &shown.seen(Some(&kind)));
            for h in handlers.map_err(NetError::Blocked)? {
                match plugin
                    .ask(h, shown.input(), Some(&answer))
                    .map_err(NetError::Blocked)?
                {
                    Said::Response(r) => answer = made(r, &answer.headers),
                    Said::Value(Value::Null) => {}
                    Said::Value(_) => {
                        return Err(NetError::Blocked(
                            plugin.failed("a handler for \"response\" gives a Response or nothing"),
                        ));
                    }
                }
            }
        }
        Ok(answer)
    }
}

impl pageon_env::Hooks for Plugins {
    fn action(&self, kind: &str, show: &mut dyn FnMut() -> Acting) -> Result<(), String> {
        let mut shown = None;
        for plugin in &self.all {
            let first = Seen {
                action: Some(kind),
                ..Seen::default()
            };
            if plugin.handlers(Hook::Action, &first)?.is_empty() {
                continue;
            }
            let acting = shown.get_or_insert_with(&mut *show);
            let seen = Seen {
                url: Some(&acting.url),
                ..first
            };
            for h in plugin.handlers(Hook::Action, &seen)? {
                let input = json!({
                    "kind": kind, "text": acting.text, "url": acting.url, "target": acting.target,
                });
                let said = plugin.ask(h, input, None)?;
                match &said {
                    Said::Value(Value::Null) => {}
                    Said::Value(v) if v["deny"].is_string() => {
                        let why = plugin.told(v["deny"].as_str().unwrap_or_default());
                        let why = pageon_agent::quote::clip(&why, 300);
                        return Err(format!(
                            "the plugin {} says {}",
                            plugin.name(),
                            pageon_agent::quote::quote(&why)
                        ));
                    }
                    _ => {
                        return Err(plugin.failed(
                            "a handler for \"action\" gives { deny: \"why\" } or nothing",
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    fn page(&self, url: &str, read: &mut dyn FnMut() -> (String, String)) -> Vec<String> {
        let mut page = None;
        let mut notes = Vec::new();
        for plugin in self.all.iter().filter(|p| p.has(Hook::Page)) {
            let seen = Seen {
                url: Some(url),
                ..Seen::default()
            };
            let mut said = || -> Result<(), String> {
                for h in plugin.handlers(Hook::Page, &seen)? {
                    let (title, text) = page.get_or_insert_with(&mut *read);
                    let input = json!({"url": url, "title": title, "text": text});
                    match plugin.ask(h, input, None)? {
                        Said::Value(Value::Null) => {}
                        Said::Value(v) if v["note"].is_string() => {
                            let note = plugin.told(v["note"].as_str().unwrap_or_default());
                            notes.push(format!(
                                "note from plugin {}: {}",
                                plugin.name(),
                                pageon_agent::quote::quote(&pageon_agent::quote::clip(
                                    &note, MAX_NOTE
                                ))
                            ));
                        }
                        _ => {
                            return Err(plugin.failed(
                                "a handler for \"page\" gives { note: \"…\" } or nothing",
                            ));
                        }
                    }
                }
                Ok(())
            };
            if let Err(why) = said() {
                notes.push(pageon_agent::quote::clip(&why, MAX_NOTE));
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

/// A request as a plugin sees it: no cookies, and handles in place of secrets.
struct Shown {
    url: String,
    method: String,
    kind: String,
    page: String,
}

impl Shown {
    fn of(req: &Request) -> Self {
        let kind = match req.source.destination.as_str() {
            "" | "empty" => "fetch",
            "iframe" => "frame",
            kind => kind,
        };
        Self {
            url: req.shown_url.clone().unwrap_or_else(|| req.url.clone()),
            method: req.method.clone(),
            kind: kind.into(),
            page: req.source.site.clone(),
        }
    }

    fn seen<'a>(&'a self, content_type: Option<&'a str>) -> Seen<'a> {
        Seen {
            url: Some(&self.url),
            kind: Some(&self.kind),
            content_type,
            action: None,
        }
    }

    fn input(&self) -> Value {
        json!({"url": self.url, "method": self.method, "type": self.kind, "site": self.page})
    }
}

/// An answer that a plugin made. The cookies and dates of the one it stands for stay.
fn made(r: crate::plugin::Head, of: &[(String, String)]) -> Response {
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

fn add_headers(req: &mut Request, headers: &Value) -> Result<(), String> {
    let Some(headers) = headers.as_object() else {
        return if headers.is_null() {
            Ok(())
        } else {
            Err("headers is an object of names and texts".into())
        };
    };
    for (name, value) in headers {
        let name = name.to_ascii_lowercase();
        let word = !name.is_empty()
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b));
        let value = value
            .as_str()
            .filter(|v| word && v.bytes().all(|b| b == b'\t' || (b' '..=b'~').contains(&b)));
        let Some(value) = value else {
            return Err(format!(
                "the header {name:?} has no name or text that can be sent"
            ));
        };
        if KEPT_HEADERS.contains(&name.as_str()) {
            return Err(format!("a plugin cannot set the header {name}"));
        }
        req.headers.retain(|(k, _)| !k.eq_ignore_ascii_case(&name));
        req.headers.push((name, value.to_owned()));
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
                if self.plugins.any(Hook::Response) {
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
        if !self.plugins.any(Hook::Request) {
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
