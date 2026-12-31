//! Handlers of the program that started `pageon mcp`: the packages for Python and TypeScript
//! hand on those of their users. pageon sends the request `pageon/ask` over stdio, also while a
//! tool call runs, and waits for its response.
//!
//! The program names its handlers when it starts pageon, so that a session without them sends
//! nothing more and waits for nothing.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde_json::{Value, json};

use super::backend::Client;
use crate::Response;
use crate::extension::{Event, Extension, Handoff, Seen};
use crate::scripted::{Handler, Handlers, Head, Said, Scripted, head_of, settle};

/// The longest a handler may take, and the longest a person may take to approve.
const LIMIT: Duration = Duration::from_secs(30);
const PATIENCE: Duration = Duration::from_secs(600);
/// How often the wait looks whether the client is still there.
const LOOK: Duration = Duration::from_millis(100);

/// The handlers of the program at the other end of stdio.
#[derive(Clone)]
pub struct Host(Rc<Inner>);

struct Inner {
    handlers: Vec<Handler>,
    line: RefCell<Option<Line>>,
    asked: Cell<u64>,
}

/// The way to the program.
struct Line {
    send: Box<dyn Fn(&Value)>,
    asks: Arc<Asks>,
    client: Client,
}

/// What is asked and not answered yet, by the id of the request.
#[derive(Default)]
pub(super) struct Asks(Mutex<HashMap<String, Answered>>);

type Answered = Box<dyn FnOnce(Value) + Send>;

impl Asks {
    fn all(&self) -> std::sync::MutexGuard<'_, HashMap<String, Answered>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Hands on a response; it comes back when it answers nothing asked here.
    pub(super) fn answer(&self, msg: Value) -> Option<Value> {
        let answered = msg["id"].as_str().and_then(|id| self.all().remove(id));
        match answered {
            Some(answered) => {
                answered(msg);
                None
            }
            None => Some(msg),
        }
    }

    /// No answer comes any more.
    pub(super) fn close(&self) {
        self.all().clear();
    }
}

impl std::fmt::Debug for Host {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Host")
    }
}

impl Host {
    /// Reads the handlers: `[{"event": "request", "filter": {"types": ["image"]}}, …]`.
    pub fn parse(handlers: &str) -> Result<Self, String> {
        let handlers: Vec<Handler> = serde_json::from_str(handlers).map_err(|e| e.to_string())?;
        // The program ends the session: it knows, and nobody listens any more.
        if handlers.iter().any(|h| h.event == Event::End) {
            return Err("\"end\" is no event here: the session ends with stdin".into());
        }
        Ok(Self(Rc::new(Inner {
            handlers,
            line: RefCell::default(),
            asked: Cell::new(0),
        })))
    }

    /// The handlers for [`crate::Config::extension`]. The value itself goes to
    /// [`super::McpOptions::host`].
    pub fn extension(&self) -> impl Extension + 'static {
        Scripted(self.clone())
    }

    pub(super) fn connect(&self, send: Box<dyn Fn(&Value)>, asks: Arc<Asks>, client: Client) {
        *self.0.line.borrow_mut() = Some(Line { send, asks, client });
    }

    /// Who waits for the call at work.
    pub(super) fn serves(&self, client: Client) {
        if let Some(line) = self.0.line.borrow_mut().as_mut() {
            line.client = client;
        }
    }

    /// Sends a question; `answered` gets the response.
    fn send(
        &self,
        handler: usize,
        input: &Value,
        answer: Option<&Response>,
        answered: Answered,
    ) -> Result<String, String> {
        let line = self.0.line.borrow();
        let line = line.as_ref().ok_or("nobody is connected")?;
        self.0.asked.set(self.0.asked.get() + 1);
        let id = format!("ask-{}", self.0.asked.get());
        let event = self.0.handlers[handler].event;
        let mut params = json!({"event": event, "handler": handler, "input": input});
        if let Some(r) = answer {
            params["response"] = head_of(r);
            params["response"]["body"] = json!(BASE64.encode(&r.body));
        }
        line.asks.all().insert(id.clone(), answered);
        (line.send)(&json!({"jsonrpc": "2.0", "id": id, "method": "pageon/ask", "params": params}));
        Ok(id)
    }

    /// Takes a question back.
    fn withdraw(&self, id: &str) {
        if let Some(line) = &*self.0.line.borrow() {
            line.asks.all().remove(id);
            (line.send)(
                &json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
                "params": {"requestId": id}}),
            );
        }
    }
}

/// What a response says.
fn said(msg: &Value) -> Result<Said, String> {
    if let Some(e) = msg.get("error") {
        return Err(e["message"].as_str().unwrap_or("no reason").to_owned());
    }
    let result = &msg["result"];
    let response = &result["response"];
    if response.is_null() {
        return Ok(Said::Value(result["value"].clone()));
    }
    let mut head: Head = serde_json::from_value(response.clone()).map_err(|e| e.to_string())?;
    let body = response["body"].as_str().unwrap_or_default();
    head.body = BASE64.decode(body).map_err(|e| e.to_string())?;
    Ok(Said::Response(head))
}

impl Handlers for Host {
    fn name(&self) -> &str {
        "app"
    }

    fn events(&self) -> Vec<Event> {
        self.0.handlers.iter().map(|h| h.event).collect()
    }

    fn takes(&self, event: Event, seen: &Seen<'_>) -> Result<Vec<usize>, String> {
        let all = self.0.handlers.iter().enumerate();
        Ok(all
            .filter(|(_, h)| h.event == event && h.filter.takes(seen))
            .map(|(n, _)| n)
            .collect())
    }

    #[allow(clippy::disallowed_methods)] // A program answers in real time.
    fn ask(&self, handler: usize, input: Value, answer: Option<&Response>) -> Result<Said, String> {
        let limit = match self.0.handlers[handler].event {
            Event::Approve => PATIENCE,
            _ => LIMIT,
        };
        // The step of the agent waits, but it is not the page's time.
        pageon_env::off_the_clock(limit + Duration::from_secs(5), || {
            // Nobody is asked for a call that was given up.
            let gone = || {
                let line = self.0.line.borrow();
                line.as_ref().is_none_or(|l| l.client.gone())
            };
            if gone() {
                return Err("the call was cancelled".into());
            }
            let (tell, answers) = std::sync::mpsc::sync_channel(1);
            let answered = Box::new(move |msg| {
                let _ = tell.try_send(msg);
            });
            let id = self.send(handler, &input, answer, answered)?;
            let until = std::time::Instant::now() + limit;
            loop {
                match answers.recv_timeout(LOOK) {
                    Ok(msg) => return said(&msg),
                    Err(RecvTimeoutError::Disconnected) => return Err("it is gone".into()),
                    Err(RecvTimeoutError::Timeout) => {}
                }
                let gone = gone();
                if gone || std::time::Instant::now() >= until {
                    self.withdraw(&id);
                    return Err(if gone {
                        "the call was cancelled".into()
                    } else {
                        format!("no answer within {} s", limit.as_secs())
                    });
                }
            }
        })
    }

    /// The program may take its time: the live view is served meanwhile.
    fn hand_off(&self, handler: usize, input: Value, handoff: Handoff) -> Result<(), String> {
        let answered = Box::new(move |msg: Value| {
            let refuse = handoff.refusal();
            if let Err(why) = said(&msg).and_then(|said| settle(said, handoff)) {
                refuse(format!("its handler failed: {why}"));
            }
        });
        self.send(handler, &input, None, answered).map(|_| ())
    }
}
