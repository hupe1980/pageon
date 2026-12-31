//! Extensions in other languages: handlers that take and give JSON. A plugin folder has them in
//! JavaScript, and the packages for Python and TypeScript hand on those of their users.

use serde_json::{Value, json};

use crate::extension::{
    Acting, Approval, Event, Extension, Handoff, OnRequest, Outgoing, Page, Seen,
};
use crate::{Response, Verdict};

/// A handler and what it wants to see.
#[derive(Debug, Clone, serde::Deserialize)]
pub(crate) struct Handler {
    pub(crate) event: Event,
    #[serde(default)]
    pub(crate) filter: Filter,
}

/// What a handler wants to see. An empty list stands for all.
#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Filter {
    urls: Vec<Pattern>,
    types: Vec<String>,
    content_types: Vec<String>,
    actions: Vec<String>,
}

impl Filter {
    pub(crate) fn takes(&self, seen: &Seen<'_>) -> bool {
        let word = |all: &[String], one: Option<&str>| {
            all.is_empty() || one.is_none_or(|one| all.iter().any(|w| w == one))
        };
        word(&self.types, seen.kind)
            && word(&self.actions, seen.action)
            && (self.content_types.is_empty()
                || seen.content_type.is_none_or(|t| {
                    self.content_types
                        .iter()
                        .any(|own| match own.strip_suffix('*') {
                            Some(start) => t.starts_with(start),
                            None => t == own,
                        })
                }))
            && (self.urls.is_empty()
                || seen
                    .url
                    .is_none_or(|url| self.urls.iter().any(|p| p.takes(url))))
    }
}

/// Addresses, as extensions of browsers write them: `https://*.example/shop/*`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct Pattern {
    scheme: String,
    host: String,
    path: String,
}

impl TryFrom<String> for Pattern {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        let help = || {
            format!(
                "{text:?} is no address pattern: write https://*.example/* or *://shop.example/cart*"
            )
        };
        let (scheme, rest) = text.split_once("://").ok_or_else(help)?;
        let (host, path) = rest.split_once('/').ok_or_else(help)?;
        let name = host.strip_prefix("*.").unwrap_or(host);
        let known = matches!(scheme, "*" | "http" | "https" | "ws" | "wss");
        if !known || name.is_empty() || (name.contains('*') && host != "*") {
            return Err(help());
        }
        Ok(Self {
            scheme: scheme.into(),
            host: host.to_ascii_lowercase(),
            path: format!("/{path}"),
        })
    }
}

impl From<Pattern> for String {
    fn from(p: Pattern) -> Self {
        format!("{}://{}{}", p.scheme, p.host, p.path)
    }
}

impl Pattern {
    /// Whether an address is one of these. `*` in the host stands for whole names only, so that
    /// no other site can look like the one that is meant.
    pub(crate) fn takes(&self, url: &str) -> bool {
        let Ok(url) = url::Url::parse(url) else {
            return false;
        };
        let scheme = match self.scheme.as_str() {
            "*" => matches!(url.scheme(), "http" | "https" | "ws" | "wss"),
            own => own == url.scheme(),
        };
        let name = url.host_str().unwrap_or_default();
        let with_port = match url.port() {
            Some(port) => format!("{name}:{port}"),
            None => name.to_owned(),
        };
        let host = |own: &str| match own.strip_prefix("*.") {
            Some(site) => {
                let sub =
                    |n: &str| n == site || n.strip_suffix(site).is_some_and(|n| n.ends_with('.'));
                sub(name) || sub(&with_port)
            }
            None => own == "*" || own == name || own == with_port,
        };
        let path = &url[url::Position::BeforePath..url::Position::AfterQuery];
        scheme && host(&self.host) && glob(&self.path, path)
    }
}

/// `*` stands for any text.
fn glob(pattern: &str, text: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = text.strip_prefix(first) else {
        return false;
    };
    let mut parts: Vec<&str> = parts.collect();
    let Some(last) = parts.pop() else {
        return rest.is_empty();
    };
    for part in parts {
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    rest.ends_with(last)
}

/// What a handler said.
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Said {
    Value(Value),
    Response(Head),
}

/// The start of an answer that a handler made; its body is beside it.
#[derive(Debug, serde::Deserialize)]
pub(crate) struct Head {
    pub(crate) status: u16,
    pub(crate) headers: Vec<(String, String)>,
    #[serde(skip)]
    pub(crate) body: Vec<u8>,
}

impl From<Head> for Response {
    fn from(h: Head) -> Self {
        Self {
            status: h.status,
            headers: h.headers,
            body: h.body,
            cache: Default::default(),
        }
    }
}

/// The status and the headers of an answer, without its cookies.
pub(crate) fn head_of(r: &Response) -> Value {
    let headers = r.headers.iter().filter(|(k, _)| k != "set-cookie");
    json!({"status": r.status, "headers": headers.collect::<Vec<_>>()})
}

/// Handlers somewhere else.
pub(crate) trait Handlers {
    fn name(&self) -> &str;
    fn events(&self) -> Vec<Event>;
    /// The handlers of an event whose filter takes what is `seen`, by number.
    fn takes(&self, event: Event, seen: &Seen<'_>) -> Result<Vec<usize>, String>;
    /// Asks a handler. `answer`: the answer of the network, for `response`.
    fn ask(&self, handler: usize, input: Value, answer: Option<&Response>) -> Result<Said, String>;
    /// Tells a handler of a handoff, which it answers now or later.
    fn hand_off(&self, handler: usize, input: Value, handoff: Handoff) -> Result<(), String> {
        settle(self.ask(handler, input, None)?, handoff)
    }
}

/// What the answer of a handler for `handoff` does.
pub(crate) fn settle(said: Said, handoff: Handoff) -> Result<(), String> {
    match said {
        // It passed the link on: the person says when they are done.
        Said::Value(Value::Null) => Ok(()),
        Said::Value(v) if v["done"] == true => {
            handoff.done();
            Ok(())
        }
        Said::Value(v) if v["refuse"].is_string() => {
            handoff.refuse(v["refuse"].as_str().unwrap_or_default());
            Ok(())
        }
        _ => Err(wrong(
            Event::Handoff,
            "{ done: true }, { refuse: \"why\" } or nothing",
        )),
    }
}

fn wrong(event: Event, gives: &str) -> String {
    format!("a handler for \"{event}\" gives {gives}")
}

/// Handlers as an [`Extension`].
pub(crate) struct Scripted<T>(pub(crate) T);

fn request_input(r: &Outgoing) -> Value {
    json!({"url": r.url, "method": r.method, "type": r.kind, "site": r.site})
}

fn action_input(a: &Acting) -> Value {
    json!({"kind": a.kind(), "text": a.text, "url": a.url, "target": a.target})
}

impl<T: Handlers> Extension for Scripted<T> {
    fn name(&self) -> &str {
        self.0.name()
    }

    fn events(&self) -> Vec<Event> {
        self.0.events()
    }

    fn wants(&self, event: Event, seen: &Seen<'_>) -> bool {
        // Handlers that do not start refuse, when they are asked.
        self.0
            .takes(event, seen)
            .map_or(true, |handlers| !handlers.is_empty())
    }

    fn request(&self, r: &Outgoing) -> Result<OnRequest, String> {
        let seen = Seen {
            url: Some(&r.url),
            kind: Some(&r.kind),
            ..Seen::default()
        };
        let mut more = Vec::new();
        for h in self.0.takes(Event::Request, &seen)? {
            let value = match self.0.ask(h, request_input(r), None)? {
                Said::Response(head) => return Ok(OnRequest::Answer(head.into())),
                Said::Value(v) => v,
            };
            match &value {
                Value::Null => {}
                Value::Object(o) if o.keys().all(|k| k == "block" || k == "headers") => {
                    match &value["block"] {
                        Value::Null => {}
                        Value::String(why) => return Ok(OnRequest::Block(why.clone())),
                        // It meant to block: `{ block: true }` must not send.
                        _ => return Err("block is the reason, a text".into()),
                    }
                    let headers = match &value["headers"] {
                        Value::Null => continue,
                        Value::Object(o) => o,
                        _ => return Err("headers is an object of names and texts".into()),
                    };
                    for (name, value) in headers {
                        let value = value.as_str().ok_or_else(|| {
                            format!("the header {name:?} has no text that can be sent")
                        })?;
                        more.push((name.clone(), value.to_owned()));
                    }
                }
                _ => {
                    return Err(wrong(
                        Event::Request,
                        "{ block: \"why\" }, { headers: { … } }, a Response or nothing",
                    ));
                }
            }
        }
        Ok(if more.is_empty() {
            OnRequest::Send
        } else {
            OnRequest::Headers(more)
        })
    }

    fn response(&self, r: &Outgoing, answer: &Response) -> Result<Option<Response>, String> {
        let kind = content_type(answer);
        let seen = Seen {
            url: Some(&r.url),
            kind: Some(&r.kind),
            content_type: Some(&kind),
            ..Seen::default()
        };
        let mut other: Option<Response> = None;
        for h in self.0.takes(Event::Response, &seen)? {
            let now = other.as_ref().unwrap_or(answer);
            match self.0.ask(h, request_input(r), Some(now))? {
                Said::Response(head) => other = Some(head.into()),
                Said::Value(Value::Null) => {}
                Said::Value(_) => return Err(wrong(Event::Response, "a Response or nothing")),
            }
        }
        Ok(other)
    }

    fn page(&self, page: &Page) -> Result<Vec<String>, String> {
        let seen = Seen {
            url: Some(&page.url),
            ..Seen::default()
        };
        let mut notes = Vec::new();
        for h in self.0.takes(Event::Page, &seen)? {
            let input = json!({"url": page.url, "title": page.title, "text": page.text});
            match self.0.ask(h, input, None)? {
                Said::Value(Value::Null) => {}
                Said::Value(v) if v["note"].is_string() => {
                    notes.push(v["note"].as_str().unwrap_or_default().to_owned());
                }
                _ => return Err(wrong(Event::Page, "{ note: \"…\" } or nothing")),
            }
        }
        Ok(notes)
    }

    fn action(&self, a: &Acting) -> Result<Verdict, String> {
        let seen = Seen {
            url: Some(&a.url),
            action: Some(a.kind()),
            ..Seen::default()
        };
        let mut verdict = Verdict::Allow;
        for h in self.0.takes(Event::Action, &seen)? {
            match self.0.ask(h, action_input(a), None)? {
                Said::Value(Value::Null) => {}
                Said::Value(v) if v["deny"].is_string() => {
                    let why = v["deny"].as_str().unwrap_or_default();
                    return Ok(Verdict::Deny(why.to_owned()));
                }
                Said::Value(v) if v["ask"] == true => verdict = Verdict::Ask,
                _ => {
                    return Err(wrong(
                        Event::Action,
                        "{ deny: \"why\" }, { ask: true } or nothing",
                    ));
                }
            }
        }
        Ok(verdict)
    }

    fn secret(&self, name: &str, origin: &str) -> Result<Option<String>, String> {
        for h in self.0.takes(Event::Secret, &Seen::default())? {
            match self
                .0
                .ask(h, json!({"name": name, "origin": origin}), None)?
            {
                Said::Value(Value::Null) => {}
                Said::Value(Value::String(v)) => return Ok(Some(v)),
                _ => return Err(wrong(Event::Secret, "a text or nothing")),
            }
        }
        Ok(None)
    }

    fn approve(&self, what: Approval<'_>) -> Result<bool, String> {
        let handlers = self.0.takes(Event::Approve, &Seen::default())?;
        let input = approval_input(&what);
        for h in &handlers {
            match self.0.ask(*h, input.clone(), None)? {
                Said::Value(Value::Bool(true)) => {}
                Said::Value(Value::Bool(false) | Value::Null) => return Ok(false),
                _ => return Err(wrong(Event::Approve, "true or false")),
            }
        }
        Ok(!handlers.is_empty())
    }

    fn handoff(&self, handoff: Handoff) -> Result<(), String> {
        let input = json!({
            "reason": handoff.reason, "challenges": handoff.challenges,
            "url": handoff.url, "link": handoff.link,
        });
        // One answers for the page: the first that takes it.
        match self.0.takes(Event::Handoff, &Seen::default())?.first() {
            Some(&h) => self.0.hand_off(h, input, handoff),
            None => Err("it has no handler for \"handoff\"".into()),
        }
    }

    fn end(&self) {
        let ended = self
            .0
            .takes(Event::End, &Seen::default())
            .and_then(|handlers| {
                let mut handlers = handlers.into_iter();
                handlers.try_for_each(|h| self.0.ask(h, Value::Null, None).map(|_| ()))
            });
        if let Err(why) = ended {
            eprintln!("warning: {}: {why}", self.name());
        }
    }
}

fn approval_input(what: &Approval<'_>) -> Value {
    let mut input = match what {
        Approval::Send(e) => json!({
            "method": e.method, "url": e.url, "origin": e.origin,
            "labels": e.labels, "cause": e.cause, "sends": e.sends,
        }),
        Approval::Act(a) => json!({"action": action_input(a), "url": a.url}),
    };
    input["question"] = json!(what.question());
    input
}

/// The type of an answer without its parameters.
pub(crate) fn content_type(r: &Response) -> String {
    let all = r.header("content-type").unwrap_or_default();
    let essence = all.split(';').next().unwrap_or_default();
    essence.trim().to_ascii_lowercase()
}
