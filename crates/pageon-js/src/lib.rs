//! pageon's JavaScript: V8 (single-threaded), DOM bindings generated from WebIDL, and the HTML
//! event loop on pageon's virtual clock.
//!
//! The loader in the `pageon` crate drives an [`Engine`]: one per page, a realm per document,
//! scripts run at their parse position, then the page settles on virtual time. Every member a
//! page can see is listed in `idl/allowlist.toml` or generated from the IDL (`[Reflect]`
//! attributes, event handlers, constants); anything else is absent, so feature detection works.

/// Version of the V8 library linked into this build.
pub fn v8_version() -> &'static str {
    v8::V8::get_version()
}

mod briefly;
mod code;
mod cv;
mod dom;
mod engine;
mod eval;
pub mod frames;
mod modules;
pub mod policy;
mod wide;
pub mod windows;
#[rustfmt::skip]
mod generated;
mod indexeddb;
pub mod realm;
mod select;
mod serialize;
pub mod snapshot;
pub mod state;
mod streams;
mod waited;
pub use waited::within;
mod watchdog;
pub use watchdog::forked;

pub use dom::autofocus::first as autofocus;
pub use dom::editing::Clip;
pub use dom::input::{
    Button, ClickKind, DragKind, DragTo, Dragged, Mods, NotSelected, agent_chord, chord, key_name,
};
pub use dom::navigation_timing::Milestones;
pub use dom::scroll::{Amount, Scroller, Wheeled, fragment_target};
pub use dom::service_workers::worker_client;
pub use dom::session::{Arrival, HistoryAt, HistoryOp, Place, State};
pub use dom::validation::Blocked;
pub use dom::webmcp::{Api as ToolApi, READY_TIMEOUT_MS, ToolInfo};
pub use engine::{
    CanvasPicture, Engine, Halt, Limits, Listening, RealmConfig, Refuses, ScrollOffsets, Settled,
    StatedRange, Typed,
};
pub use eval::{Arg, Handle, PromiseState, Thrown};
pub use indexeddb::free as free_databases;
pub use modules::{ScriptKind, script_kind};
pub use realm::{Dialog, LayoutCause, MAX_PER_ACTION, NavRequest, Target};
pub use serialize::{Depth, LocalKey, LocalValue};

/// A CSS selector list matched as `querySelectorAll` matches it (Stylo's parser), for hosts
/// that read a document without scripts: no dialog is modal.
pub struct Selector(select::Selectors);

impl Selector {
    /// Parses a selector list.
    pub fn parse(selector: &str) -> Result<Self, String> {
        select::parse(selector)
            .map(Self)
            .map_err(|_| format!("'{selector}' is not a valid selector"))
    }

    /// The matching descendants of `root` (not `root` itself) in tree order; `first` stops at
    /// the first.
    pub fn query(
        &self,
        dom: &pageon_dom::Dom,
        root: pageon_dom::NodeId,
        first: bool,
    ) -> Vec<pageon_dom::NodeId> {
        self.0
            .query(dom, root, pageon_style::Page::default(), first)
    }
}

impl std::fmt::Debug for Selector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Selector")
    }
}

/// What went wrong in a page's scripts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PageErrorKind {
    /// An uncaught exception.
    Exception,
    /// A task ran longer than the time limit and was terminated.
    TimeLimit,
    /// Scripts hit the heap limit; scripting stopped for the page.
    MemoryLimit,
    /// A script pageon does not run (an external import map).
    Unsupported,
    /// An external script failed to load.
    Load,
    /// The page's content security policy refused something.
    Policy,
}

impl std::fmt::Display for PageErrorKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Exception => "exception",
            Self::TimeLimit => "time-limit",
            Self::MemoryLimit => "memory-limit",
            Self::Unsupported => "unsupported",
            Self::Load => "load",
            Self::Policy => "policy",
        })
    }
}

/// A page error: what happened and where.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PageError {
    /// Kind.
    pub kind: PageErrorKind,
    /// Message.
    pub message: String,
    /// Local DOM identity for a synchronous inline handler. Never sent to a client.
    #[serde(skip)]
    pub inline_node: Option<pageon_dom::NodeId>,
    /// Script URL or name.
    pub source: String,
    /// Line (1-based; 0 if unknown).
    pub line: u32,
    /// Column (1-based; 0 if unknown).
    pub column: u32,
}

/// How a message begins whose resource was on its way when the page was read.
pub(crate) const LATE: &str = "still loading";

impl PageError {
    /// The resource was still on its way when the page was read.
    pub fn late(&self) -> bool {
        self.kind == PageErrorKind::Load && self.message.starts_with(LATE)
    }

    /// The message without the words that every one of its kind begins with: `HTTP 404`,
    /// `TypeError: x is null`.
    pub fn cause(&self) -> std::borrow::Cow<'_, str> {
        let m = self.message.as_str();
        if self.kind != PageErrorKind::Load {
            let m = m.strip_prefix("Uncaught ").unwrap_or(m);
            return m.strip_prefix("(in promise) ").unwrap_or(m).into();
        }
        if self.late() {
            return LATE.into();
        }
        // A server that answers every address with its page: the script is not there.
        if let Some((_, rest)) = m.split_once("MIME type of \"") {
            let sent = rest.split('"').next().unwrap_or_default();
            return format!("is {sent}, no script").into();
        }
        let m = ["script failed to load: ", "Failed to load module script: "]
            .iter()
            .find_map(|p| m.strip_prefix(p))
            .unwrap_or(m);
        let dynamic = m
            .strip_prefix("Failed to fetch dynamically imported module: ")
            .and_then(|m| m.strip_prefix(self.source.as_str()))
            .and_then(|m| m.trim().strip_prefix('(')?.strip_suffix(')'));
        // The address is told apart from the cause.
        let m = dynamic.unwrap_or(m);
        match m.split_once(&format!("{}: ", self.source)) {
            Some((before, why)) => format!("{before}{why}").into(),
            None => m.into(),
        }
    }
}

impl std::fmt::Display for PageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ", self.kind)?;
        // Resource names can contain page-authored text too. Keep each location on one line.
        for ch in self.source.chars() {
            if ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}') {
                write!(f, "{}", ch.escape_default())?;
            } else {
                std::fmt::Write::write_char(f, ch)?;
            }
        }
        if self.line > 0 {
            write!(f, ":{}:{}", self.line, self.column)?;
        }
        // Page-authored text: quoted (one line, newlines escaped) and capped, so it can never
        // read as view lines.
        let msg: String = self.message.chars().take(500).collect();
        let cut = if self.message.chars().count() > 500 {
            "…"
        } else {
            ""
        };
        write!(
            f,
            " {}",
            serde_json::to_string(&format!("{msg}{cut}")).unwrap_or_default()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn source_cannot_start_a_second_diagnostic_line() {
        let err = PageError {
            kind: PageErrorKind::Exception,
            source: "café.js\r\nbutton e2\u{2028}x".into(),
            inline_node: None,
            message: "oops".into(),
            line: 1,
            column: 3,
        };
        let text = err.to_string();
        assert!(
            text.contains(r"café.js\r\nbutton e2\u{2028}x:1:3"),
            "{text}"
        );
    }
}
