//! What an action did.

use super::*;

/// A file a navigation delivered instead of a page.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Download {
    /// The handle to upload it again (`download:1`), to its own origin.
    #[serde(default)]
    pub handle: String,
    /// URL.
    pub url: String,
    /// File name (`Content-Disposition`, or the URL's last segment).
    pub filename: String,
    /// MIME type essence.
    pub content_type: String,
    /// The bytes (base64 in JSON).
    #[serde(with = "pageon_env::b64")]
    pub bytes: Vec<u8>,
    /// Where it was saved ([`crate::Downloads`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

impl Download {
    /// Whether it can be shown as text: data, a document or plain text, but no web page,
    /// whose scripts would run.
    pub(crate) fn is_document(&self) -> bool {
        use crate::documents::Kind;
        Kind::of(&self.content_type, &self.filename).is_some_and(|k| k != Kind::Html)
    }
}

/// How settling ended.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Settle {
    /// Virtual time spent (ms).
    pub virtual_ms: u64,
    /// Timers still pending (0: the page went idle).
    pub pending_timers: usize,
}

/// Whether an action's effect is known.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Done: what it did is in the outcome and the next view.
    #[default]
    Ok,
    /// Nothing changed yet, and a timer the action set is still pending ([`Outcome::due_ms`]):
    /// the page may still be working. Wait, then look again.
    Unknown,
}

impl Status {
    pub(super) fn is_ok(&self) -> bool {
        *self == Self::Ok
    }
}

/// How far ahead an action's own timer still makes its outcome unknown (virtual ms).
pub(crate) const UNKNOWN_HORIZON_MS: u64 = 10_000;

/// What an action did.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Outcome {
    /// The action, as text (`click e5`).
    pub action: String,
    /// Whether its effect is known.
    #[serde(default, skip_serializing_if = "Status::is_ok")]
    pub status: Status,
    /// When unknown: virtual ms until the action's soonest pending timer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_ms: Option<u64>,
    /// The page was still working when the time of the command was up: it goes on in the next
    /// one (`wait MS`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub busy: bool,
    /// The URL the tab navigated to, if it did.
    pub navigated: Option<String>,
    /// The navigation stayed in the page (the history API, a fragment): no document loaded.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub same_document: bool,
    /// The frames that went to another address: a link or a form in them, or a script.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub frames: Vec<MovedFrame>,
    /// Dialogs the page opened, answered by the dialog policy.
    pub dialogs: Vec<Dialog>,
    /// Popup URLs (`window.open`, `target=_blank`). [`Tab::popup`] loads the one the action's
    /// own click opened; the others are the page's own idea: open one with [`Session::open`].
    pub popups: Vec<String>,
    /// The tab the action's popup was opened in (sessions that keep tabs by handle).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opened: Option<OpenedTab>,
    /// The page closed its own tab, as a sign-in window does when it is done.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub closed: bool,
    /// Downloads the action started (also in [`Tab::downloads`]).
    pub downloads: Vec<Download>,
    /// New page errors.
    pub errors: Vec<PageError>,
    /// Requests made.
    pub requests: Vec<RequestEntry>,
    /// How settling ended.
    pub settled: Settle,
    /// Final response status when a new HTTP document committed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_status: Option<u16>,
    /// The site refused the agent on the page this action navigated to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<crate::Refusal>,
    /// What a page tool returned, as JSON text: page data, cut at 32 KB.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_result: Option<String>,
    /// The origin of the document whose tool answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_origin: Option<String>,
    /// The called tool declared itself consequential.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub consequential: bool,
    /// What scrolled (`scrolled to 0,1440`, `scrolled e5 to 0,300`), or why nothing did
    /// (`already at the end`, `the page prevented scrolling`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scrolled: Vec<String>,
    /// The form was not submitted: its invalid fields, in tree order (at most 5).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub invalid: Vec<InvalidField>,
    /// The form was sent, and these of its fields for text were empty: their names, in tree
    /// order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sent_empty: Vec<String>,
    /// Invalid fields beyond those listed.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub invalid_more: usize,
    /// The agent's click opened a file chooser (on this ref); `upload REF NAME` fills it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_chooser: Option<String>,
    /// What a coordinate action reached: the element's line (`button e12 "Pay now"`), marked
    /// third-party when it lies in another origin's frame.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// What `eval` returned, as text: page data, cut at 50,000 characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// Console messages (level, text) the main document logged during the action (at most 200,
    /// each cut at 500 characters).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub console: Vec<(String, String)>,
    /// `type "…"` found nothing editable focused: the keys went to the page.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unfocused: bool,
    /// The number typed into a slider is not the one it has now: which one, and why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub became: Option<String>,
    /// The click did not reach the element: it moved or went away while the button was down.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub missed: bool,
    /// What the action put on the session clipboard (a copy, a page's Copy button), cut at
    /// 2,000 characters: page data.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copied: Option<String>,
    /// Messages the action showed that were gone again when it returned (at most
    /// [`Self::BRIEFLY`], the text names 3): page data.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub briefly: Vec<String>,
    /// What a drag did (HTML drag and drop, dropped or not; or the data of an intercepted
    /// drag).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drag: Option<pageon_js::Dragged>,
    /// Dialogs beyond the 20 listed (answered by the dialog policy all the same).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub dialogs_more: usize,
    /// Popups beyond the 20 listed (not opened).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub popups_more: usize,
    /// Downloads beyond the 20 listed (dropped).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub downloads_more: usize,
    /// The action changed nothing: no request, navigation, dialog, popup, download, scroll or
    /// change to the document or a control, and no timer of its own pending. Only focus,
    /// hover or pointer state may have moved.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_effect: bool,
    /// With `no_effect`: the focus moved to another element.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub refocused: bool,
    /// With `no_effect`: what would have one. A `<select>` opens its list on a screen only, and
    /// some elements take a right or a double click.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instead: Option<String>,
    /// How long the action waited, on the page's clock, until nothing covered its target.
    #[serde(default, skip_serializing_if = "no_wait")]
    pub uncovered_ms: u64,
    /// Challenge widgets (CAPTCHAs) on the page afterwards, by vendor: a person clears one in
    /// takeover; pageon never operates it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub challenge: Vec<crate::challenge::Challenge>,
    /// What plugins say about the document that was opened, quoted, and what pageon kept from
    /// the page (the clipboard).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

/// A frame that shows another document now.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MovedFrame {
    /// The address it showed before.
    pub from: String,
    /// The address it was sent to.
    pub to: String,
    /// Whether a document loaded there.
    pub loaded: bool,
}

/// A tab a popup was opened in.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OpenedTab {
    /// Its handle (`t2`); none when the page closed itself while it loaded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab: Option<String>,
    /// Its URL.
    pub url: String,
}

impl OpenedTab {
    /// The handle's number.
    pub(crate) fn handle(&self) -> Option<u32> {
        self.tab.as_ref()?.strip_prefix('t')?.parse().ok()
    }
}

impl Outcome {
    /// The popup was opened: as tab `t{tab}`, or it closed itself while it loaded.
    pub(crate) fn popup_opened(&mut self, tab: Option<u32>, opened: &Self) {
        self.popups.drain(..self.popups.len().min(1));
        self.opened = Some(OpenedTab {
            tab: tab.map(|t| format!("t{t}")),
            url: opened.navigated.clone().unwrap_or_default(),
        });
        self.requests.extend(opened.requests.iter().cloned());
        self.no_effect = false;
    }

    /// The popup was a file.
    pub(crate) fn popup_file(&mut self, file: Download) {
        self.popups.drain(..self.popups.len().min(1));
        self.downloads.push(file);
        self.no_effect = false;
    }

    /// What this and then `next` did: `next`, with the requests, downloads, dialogs,
    /// errors and popups of both.
    pub(crate) fn then(mut self, mut next: Outcome) -> Outcome {
        self.requests.append(&mut next.requests);
        self.downloads.append(&mut next.downloads);
        self.dialogs.append(&mut next.dialogs);
        self.errors.append(&mut next.errors);
        self.popups.append(&mut next.popups);
        self.also_briefly(std::mem::take(&mut next.briefly));
        next.briefly = std::mem::take(&mut self.briefly);
        next.requests = self.requests;
        next.downloads = self.downloads;
        next.dialogs = self.dialogs;
        next.errors = self.errors;
        next.popups = self.popups;
        self.frames.append(&mut next.frames);
        next.frames = self.frames;
        self.sent_empty.append(&mut next.sent_empty);
        next.sent_empty = self.sent_empty;
        self.notes.append(&mut next.notes);
        next.notes = self.notes;
        next
    }

    /// Most messages in [`Self::briefly`].
    pub const BRIEFLY: usize = 12;

    pub(crate) fn also_briefly(&mut self, texts: Vec<String>) {
        for t in texts {
            if self.briefly.len() < Self::BRIEFLY && !self.briefly.contains(&t) {
                self.briefly.push(t);
            }
        }
    }

    /// Adds what the page did while an expectation was waited for.
    pub(crate) fn absorb(&mut self, mut more: Outcome) {
        self.requests.append(&mut more.requests);
        self.downloads.append(&mut more.downloads);
        self.dialogs.append(&mut more.dialogs);
        self.errors.append(&mut more.errors);
        self.popups.append(&mut more.popups);
        self.also_briefly(more.briefly);
        self.frames.append(&mut more.frames);
        self.notes.append(&mut more.notes);
        if more.navigated.is_some() {
            self.navigated = more.navigated;
            self.same_document = more.same_document;
            self.http_status = more.http_status;
        }
        self.closed |= more.closed;
        self.opened = more.opened.or(self.opened.take());
        self.refusal = more.refusal.or(self.refusal.take());
        self.no_effect &= more.no_effect;
        self.refocused |= more.refocused;
        self.instead = more.instead.or(self.instead.take());
        self.uncovered_ms += more.uncovered_ms;
        if !more.no_effect {
            self.status = Status::Ok;
            self.due_ms = None;
        }
        self.settled.virtual_ms += more.settled.virtual_ms;
        self.settled.pending_timers = more.settled.pending_timers;
        self.busy = more.busy;
    }

    /// Nothing the action did shows in the outcome itself.
    pub(super) fn quiet(&self) -> bool {
        self.navigated.is_none()
            && self.frames.is_empty()
            && self.dialogs.is_empty()
            && self.popups.is_empty()
            && !self.closed
            && self.downloads.is_empty()
            && self.errors.is_empty()
            && self.requests.is_empty()
            && self.refusal.is_none()
            && self.tool_result.is_none()
            && self.scrolled.is_empty()
            && !self.missed
            && self.became.is_none()
            && self.invalid.is_empty()
            && self.file_chooser.is_none()
            && self.value.is_none()
            && self.copied.is_none()
            && self.briefly.is_empty()
            && self.drag.is_none()
    }
}

fn no_wait(ms: &u64) -> bool {
    *ms == 0
}

pub(super) fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// A field whose validation blocked a submission.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct InvalidField {
    /// The agent's ref for the field, if it has one.
    pub target: Option<String>,
    /// Its accessible name.
    pub name: String,
    /// Why (the validation message), clipped to 300 characters.
    pub message: String,
    /// The page set the message (`setCustomValidity`, a component's `setValidity`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub page_data: bool,
}

/// Most invalid fields an outcome lists.
pub(super) const MAX_INVALID: usize = 5;

/// Most failed requests an outcome names.
pub(super) const MAX_NAMED_FAILURES: usize = 3;
/// Most requests a page's list keeps; the oldest go first.
pub(super) const MAX_REQUESTS: usize = 2000;

impl Outcome {
    /// Whether the action can carry an answer to a dialog and had none.
    fn may_answer(&self) -> bool {
        let verb = self.action.split(' ').next().unwrap_or_default();
        matches!(verb, "click" | "type" | "select" | "paste" | "press")
            && !self.action.ends_with(" dialog \"dismiss\"")
    }
}

impl fmt::Display for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let q = |s: &str| pageon_agent::quote::quote(&pageon_agent::quote::clip(s, 300));
        // The step that opened a `data:` page repeats the page.
        let action = match self.action.split_once(' ') {
            Some((verb @ ("goto" | "open"), url)) => {
                format!("{verb} {}", pageon_agent::quote::address(url))
            }
            _ => self.action.clone(),
        };
        let mut parts = vec![match (self.status, self.due_ms) {
            (Status::Unknown, Some(ms)) => format!(
                "unknown {} · nothing changed yet; the page set a timer due in {ms} ms",
                action
            ),
            _ => format!("ok {action}"),
        }];
        if let Some(status @ 400..) = self.http_status {
            parts.push(status.to_string());
        }
        if self.busy {
            parts.push("the page is still busy and may be incomplete; wait for it to go on".into());
        }
        if self.missed {
            parts.push(
                "no click on it: it moved or went away while the button was down; observe and retry"
                    .into(),
            );
        }
        if self.unfocused {
            parts.push("nothing editable had the focus: the keys went to the page".into());
        }
        parts.extend(self.scrolled.iter().cloned());
        parts.extend(self.became.clone());
        if !self.sent_empty.is_empty() {
            let mut names: Vec<String> = self
                .sent_empty
                .iter()
                .take(MAX_INVALID)
                .map(|n| q(n))
                .collect();
            if self.sent_empty.len() > names.len() {
                names.push(format!("{} more", self.sent_empty.len() - names.len()));
            }
            parts.push(format!("sent with empty {}", names.join(", ")));
        }
        if let Some(u) = &self.navigated {
            let u = pageon_agent::quote::address(u);
            parts.push(if self.same_document {
                format!("navigated to {} (same page)", q(&u))
            } else {
                format!("navigated to {}", q(&u))
            });
        }
        for m in self.frames.iter().take(3) {
            let did = if m.loaded {
                "went to"
            } else {
                "could not load"
            };
            parts.push(format!("frame {} {did} {}", q(&m.from), q(&m.to)));
        }
        if let n @ 1.. = self.frames.len().saturating_sub(3) {
            parts.push(format!("{n} more frame(s) went on"));
        }
        for d in &self.dialogs {
            parts.push(if d.kind == "beforeunload" {
                "the page left behind warned of unsaved changes".into()
            } else if d.kind == "alert" {
                format!("alert {:?}", d.message)
            } else {
                format!(
                    "dialog {} {:?} → {}{}",
                    d.kind,
                    d.message,
                    match d.accepted {
                        true => "accepted",
                        false if self.may_answer() =>
                            "dismissed (to agree, repeat the action with dialog \"accept\")",
                        false => "dismissed",
                    },
                    d.answer
                        .as_deref()
                        .map(|a| format!(" {}", q(a)))
                        .unwrap_or_default()
                )
            });
        }
        if !self.invalid.is_empty() {
            let fields: Vec<String> = self
                .invalid
                .iter()
                .map(|f| {
                    let who = match &f.target {
                        Some(r) => format!("{r} {}", q(&f.name)),
                        None => q(&f.name),
                    };
                    let why = f.message.replace('\n', " — ");
                    if f.page_data {
                        format!("{who} (page data) {}", q(&why))
                    } else {
                        format!("{who} ({why})")
                    }
                })
                .collect();
            let mut line = format!("not submitted: {}", fields.join(", "));
            if self.invalid_more > 0 {
                line.push_str(&format!(" and {} more", self.invalid_more));
            }
            parts.push(line);
        }
        if let Some(r) = &self.file_chooser {
            parts.push(format!("file chooser for {r} (upload {r} NAME)"));
        }
        if let Some(d) = &self.drag {
            parts.push(
                match (d.intercepted.is_some(), d.html, d.dropped) {
                    (true, _, _) => "drag intercepted",
                    (_, true, true) => "dragged (dropped)",
                    (_, true, false) => "dragged (not accepted: no drop)",
                    _ => "pointer drag",
                }
                .into(),
            );
            match d.moved {
                Some((0, 0)) => parts.push("it stayed where it was".into()),
                Some((x, y)) => parts.push(format!("it moved by {x},{y}")),
                None => {}
            }
        }
        if self.dialogs_more > 0 {
            parts.push(format!("and {} more dialogs", self.dialogs_more));
        }
        if let Some(o) = &self.opened {
            parts.push(match &o.tab {
                Some(t) => format!("popup opened as tab {t} {}", q(&o.url)),
                None => format!("popup {} closed itself", q(&o.url)),
            });
        }
        if self.closed {
            parts.push("the tab closed itself".into());
        }
        for p in &self.popups {
            parts.push(format!("popup {}", q(p)));
        }
        if self.popups_more > 0 {
            parts.push(format!("and {} more popups", self.popups_more));
        }
        for d in &self.downloads {
            parts.push(format!(
                "{} {} ({}, {} B)",
                if d.handle.is_empty() {
                    "download"
                } else {
                    &d.handle
                },
                q(&d.filename),
                q(&d.content_type),
                d.bytes.len()
            ));
        }
        if self.downloads_more > 0 {
            parts.push(format!("and {} more downloads", self.downloads_more));
        }
        if let Some(e) = self.errors.first() {
            parts.push(match self.errors.len() {
                1 => format!("page error (page data) {}", q(&e.message)),
                n => format!("{n} page errors, first (page data) {}", q(&e.message)),
            });
        }
        // Frames a page sent over WebSockets are writes of their own: counted apart.
        let (frames, requests): (Vec<_>, Vec<_>) =
            self.requests.iter().partition(|r| r.method == "SEND");
        if !requests.is_empty() {
            let named: Vec<String> = requests
                .iter()
                .filter_map(|r| crate::policy::failure(r))
                .collect();
            let failed = requests
                .iter()
                .filter(|r| {
                    r.dest != pageon_net::Dest::Beacon
                        && (!matches!(r.outcome, crate::RequestOutcome::Ok)
                            || crate::policy::failure(r).is_some())
                })
                .count();
            let unsent = requests
                .iter()
                .filter(|r| {
                    r.dest == pageon_net::Dest::Beacon
                        && matches!(r.outcome, crate::RequestOutcome::Blocked(_))
                })
                .count();
            let mut r = format!("{} request(s)", requests.len());
            if unsent > 0 {
                r.push_str(&format!(" ({unsent} beacon(s) not sent)"));
            }
            if failed > 0 {
                r.push_str(&format!(" ({failed} blocked or failed"));
                if !named.is_empty() {
                    let shown = &named[..named.len().min(MAX_NAMED_FAILURES)];
                    r.push_str(&format!(": {}", shown.join(", ")));
                    if named.len() > shown.len() {
                        r.push_str(&format!(" and {} more", named.len() - shown.len()));
                    }
                }
                r.push(')');
            }
            parts.push(r);
        }
        if !frames.is_empty() {
            let refused = frames
                .iter()
                .filter(|r| !matches!(r.outcome, crate::RequestOutcome::Ok))
                .count();
            let mut r = format!("{} frame(s) sent", frames.len() - refused);
            if refused > 0 {
                r.push_str(&format!(" ({refused} refused)"));
            }
            parts.push(r);
        }
        if self.consequential {
            parts.push("consequential tool".into());
        }
        if let Some(c) = &self.copied {
            parts.push(format!(
                "copied (page data) {}",
                pageon_agent::quote::quote(c)
            ));
        }
        if !self.briefly.is_empty() {
            let texts = self
                .briefly
                .iter()
                .take(3)
                .map(|t| pageon_agent::quote::quote(t));
            parts.push(format!(
                "shown briefly (page data) {}",
                texts.collect::<Vec<_>>().join(", ")
            ));
        }
        if let Some(r) = &self.tool_result {
            let from = self
                .tool_origin
                .as_deref()
                .map(|o| format!(" from {}", q(o)))
                .unwrap_or_default();
            parts.push(format!(
                "result{from} (page data) {}",
                pageon_agent::quote::quote(r)
            ));
        }
        if let Some(r) = &self.refusal {
            parts.push(format!("refused: {r}"));
        }
        if self.uncovered_ms > 0 {
            parts.push(format!(
                "waited {} ms until nothing covered it",
                self.uncovered_ms
            ));
        }
        if self.status == Status::Unknown {
            return f.write_str(&parts.join(" · "));
        }
        if let Some(instead) = self.instead.as_ref().filter(|_| self.no_effect) {
            parts.push(format!("no effect: {instead}"));
        } else if self.no_effect {
            parts.push(
                if self.refocused {
                    "no effect but the focus: nothing else on the page changed"
                } else {
                    "no effect: nothing on the page changed"
                }
                .into(),
            );
        }
        for c in &self.challenge {
            parts.push(format!("challenge: {c}"));
        }
        // Idle at once is what an action is unless it says otherwise.
        match (self.settled.pending_timers, self.settled.virtual_ms) {
            (0, 0) => {}
            (0, ms) => parts.push(format!("settled idle after {ms} ms")),
            (n, ms) => parts.push(format!("settled after {ms} ms, {n} timer(s) pending")),
        }
        f.write_str(&parts.join(" · "))
    }
}
