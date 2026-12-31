//! Your own code in a session. An [`Extension`] is asked at the events it names: before a
//! request leaves, before the agent acts, when a person is needed. Plugin folders and the
//! handlers of the Python and TypeScript packages are extensions too.
//!
//! ```
//! use pageon::extension::{Acting, Event, Extension, Handoff};
//! use pageon::{Config, Verdict};
//!
//! struct Desk;
//!
//! impl Extension for Desk {
//!     fn name(&self) -> &str {
//!         "desk"
//!     }
//!
//!     fn events(&self) -> Vec<Event> {
//!         vec![Event::Action, Event::Handoff]
//!     }
//!
//!     fn action(&self, act: &Acting) -> Result<Verdict, String> {
//!         let pay = act.target.as_deref().is_some_and(|t| t.contains("Pay"));
//!         Ok(if pay { Verdict::Deny("people pay here".into()) } else { Verdict::Allow })
//!     }
//!
//!     fn handoff(&self, handoff: Handoff) -> Result<(), String> {
//!         // Send the link where your people are. The agent waits until they press Done.
//!         println!("{}: {}", handoff.reason, handoff.link);
//!         Ok(())
//!     }
//! }
//!
//! let config = Config::new().extension(Desk).unwrap();
//! ```

use std::sync::Arc;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};

pub use pageon_env::Acting;

use crate::{Effect, Response, Verdict};

/// Where an extension can take part.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum Event {
    /// Before a request leaves.
    Request,
    /// When its answer is in.
    Response,
    /// A document was opened.
    Page,
    /// Before the agent acts.
    Action,
    /// The value of `secret://EXTENSION/NAME`.
    Secret,
    /// Something needs a yes: a write the policy holds, or an action an extension asks about.
    Approve,
    /// The agent needs a person.
    Handoff,
    /// The session ends.
    End,
}

impl std::fmt::Display for Event {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Request => "request",
            Self::Response => "response",
            Self::Page => "page",
            Self::Action => "action",
            Self::Secret => "secret",
            Self::Approve => "approve",
            Self::Handoff => "handoff",
            Self::End => "end",
        })
    }
}

/// What an extension is asked about; what is not known yet is left out.
#[derive(Debug, Default, Clone, Copy)]
#[non_exhaustive]
pub struct Seen<'a> {
    /// The address of the request or the page.
    pub url: Option<&'a str>,
    /// What a request is for (`document`, `image`, `fetch`).
    pub kind: Option<&'a str>,
    /// The type of an answer, without its parameters.
    pub content_type: Option<&'a str>,
    /// The first word of an action (`click`).
    pub action: Option<&'a str>,
}

/// A request that is about to leave: without cookies, and with handles in place of secrets.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Outgoing {
    /// The address.
    pub url: String,
    /// `GET`, `POST`, …
    pub method: String,
    /// What for: `document`, `frame`, `script`, `image`, `fetch`, …
    pub kind: String,
    /// The site of the page that asks.
    pub site: String,
}

/// What becomes of a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OnRequest {
    /// It leaves as it is.
    Send,
    /// It leaves with these headers too.
    Headers(Vec<(String, String)>),
    /// It does not leave: why.
    Block(String),
    /// It does not leave, and this is its answer.
    Answer(Response),
}

/// A document that was opened. Its title and text are the page's words.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Page {
    /// The address.
    pub url: String,
    /// The title.
    pub title: String,
    /// The start of its text, as Markdown.
    pub text: String,
}

impl Page {
    pub(crate) fn new(url: &str, title: String, text: String) -> Self {
        Self {
            url: url.to_owned(),
            title,
            text,
        }
    }
}

/// What needs a yes.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub enum Approval<'a> {
    /// A request that the policy holds.
    Send(&'a Effect),
    /// An action that an extension answered with [`Verdict::Ask`].
    Act(&'a Acting),
}

impl Approval<'_> {
    /// The question for a person. The page's words in it are quoted.
    pub fn question(&self) -> String {
        match self {
            Self::Send(effect) => effect.question(),
            Self::Act(a) => {
                let mut lines = vec![a.text.clone()];
                if let Some(t) = &a.target {
                    let t = pageon_agent::quote::clip(t, 200);
                    lines.push(format!("on {}", pageon_agent::quote::quote(&t)));
                }
                lines.push(format!("at {}", a.url));
                lines.join("\n")
            }
        }
    }
}

/// The agent needs a person. Whoever gets the link sees the page and can use it; the agent
/// goes on when they press Done, or when [`Handoff::done`] or [`Handoff::refuse`] is called,
/// from any thread. Dropping it leaves the answer to the person.
#[derive(Debug)]
#[non_exhaustive]
pub struct Handoff {
    /// Why, in the agent's words: they may carry the page's.
    pub reason: String,
    /// What the page shows for people only: the makers of the captchas on it.
    pub challenges: Vec<String>,
    /// The address of the page.
    pub url: String,
    /// The live view. Who has it can use the page until the handoff ends.
    pub link: String,
    answer: SyncSender<Result<(), String>>,
    open: std::sync::Weak<()>,
}

/// The side of pageon that waits for a [`Handoff`].
pub(crate) struct Waiting {
    answers: Receiver<Result<(), String>>,
    _open: Arc<()>,
}

impl Waiting {
    /// The answer, if there is one.
    pub(crate) fn answer(&self) -> Option<Result<(), String>> {
        self.answers.try_recv().ok()
    }
}

impl Handoff {
    pub(crate) fn new(
        reason: &str,
        challenges: &[String],
        url: String,
        link: &str,
    ) -> (Self, Waiting) {
        let (answer, answers) = sync_channel(1);
        let open = Arc::new(());
        let handoff = Self {
            reason: reason.to_owned(),
            challenges: challenges.to_vec(),
            url,
            link: link.to_owned(),
            answer,
            open: Arc::downgrade(&open),
        };
        (
            handoff,
            Waiting {
                answers,
                _open: open,
            },
        )
    }

    /// Whether the agent still waits.
    pub fn is_open(&self) -> bool {
        self.open.strong_count() > 0
    }

    /// Refuses later, also when the handoff itself is gone by then.
    pub(crate) fn refusal(&self) -> impl FnOnce(String) + Send + 'static {
        let answer = self.answer.clone();
        move |why| {
            let _ = answer.try_send(Err(why));
        }
    }

    /// The person is done. pageon looks for itself whether the page still asks for one.
    pub fn done(self) {
        let _ = self.answer.try_send(Ok(()));
    }

    /// Nobody will do it: the agent is told why.
    pub fn refuse(self, why: impl Into<String>) {
        let _ = self.answer.try_send(Err(why.into()));
    }
}

/// Code that takes part in a session ([`crate::Config::extension`]). Each method has a default
/// that changes nothing. They run on the thread of the session, which waits for them.
///
/// An error refuses what was asked about; at [`Event::Page`] it becomes a note. The agent
/// reads it; one of [`Extension::secret`] goes to stderr only.
pub trait Extension {
    /// A word of lower case letters and digits. It is in what the agent is told, and in the
    /// handles of its secrets.
    fn name(&self) -> &str;

    /// The events it takes. It is asked at no others.
    fn events(&self) -> Vec<Event>;

    /// Whether it wants this one. Nothing is made ready for an event that nobody wants.
    fn wants(&self, _event: Event, _seen: &Seen<'_>) -> bool {
        true
    }

    /// Before a request leaves. The first extension that blocks or answers decides.
    fn request(&self, _request: &Outgoing) -> Result<OnRequest, String> {
        Ok(OnRequest::Send)
    }

    /// When an answer is in: another one in its place, or `None`. Cookies stay as they came.
    fn response(
        &self,
        _request: &Outgoing,
        _response: &Response,
    ) -> Result<Option<Response>, String> {
        Ok(None)
    }

    /// A document was opened: notes on it for the agent.
    fn page(&self, _page: &Page) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }

    /// Before the agent acts. [`Verdict::Ask`] leaves it to [`Extension::approve`].
    fn action(&self, _action: &Acting) -> Result<Verdict, String> {
        Ok(Verdict::Allow)
    }

    /// The value of `secret://EXTENSION/NAME` for a page of `origin`, asked for when it is
    /// typed. `None`: it has none.
    fn secret(&self, _name: &str, _origin: &str) -> Result<Option<String>, String> {
        Ok(None)
    }

    /// Whether what is held may go. Every extension that takes the event must say yes, and
    /// [`crate::Config::approver`] too. A yes counts once.
    fn approve(&self, _what: Approval<'_>) -> Result<bool, String> {
        Ok(false)
    }

    /// The agent needs a person. Return at once: the live view is served afterwards.
    fn handoff(&self, _handoff: Handoff) -> Result<(), String> {
        Ok(())
    }

    /// The session ends.
    fn end(&self) {}
}

/// [`crate::Config::on_handoff`].
pub(crate) struct OnHandoff<F>(pub(crate) F);

impl<F: Fn(Handoff)> Extension for OnHandoff<F> {
    fn name(&self) -> &'static str {
        "person"
    }

    fn events(&self) -> Vec<Event> {
        vec![Event::Handoff]
    }

    fn handoff(&self, handoff: Handoff) -> Result<(), String> {
        (self.0)(handoff);
        Ok(())
    }
}

/// Whether `name` can name an extension.
pub(crate) fn check_name(name: &str) -> Result<(), String> {
    let fine = (1..=32).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
    if fine {
        Ok(())
    } else {
        Err(format!(
            "name {name:?}: at most 32 lower case letters and digits"
        ))
    }
}
