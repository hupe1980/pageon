//! Broker observations during one native tool call. Never retain renderer
//! strings, guard reasons, request contents, or bearer credentials.
use std::collections::VecDeque;

use pageon_env::{NetError, StreamCall};
use serde::Serialize;
use serde_json::{Value, json};

use crate::protocol::{EnvCall, EnvReply};

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Decision {
    Denied,
    Held,
    Allowed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Dispatch {
    None,
    Attempted,
    Responded,
    Unknown,
}

#[derive(Serialize)]
pub(crate) struct Entry {
    id: usize,
    decision: Decision,
    dispatch: Dispatch,
    /// A write on its way: its answer settles `dispatch`.
    #[serde(skip)]
    ticket: Option<u64>,
}

#[derive(Default)]
pub(crate) struct History {
    /// Per sandbox command, including commands outside MCP.
    pub(crate) write_possible: bool,
    active: Option<Vec<Entry>>,
    overflow: bool,
    recent: VecDeque<(Value, Vec<Entry>)>,
}

impl History {
    pub(crate) fn begin(&mut self) {
        self.active = Some(Vec::new());
        self.overflow = false;
    }

    pub(crate) fn observes(call: &EnvCall) -> bool {
        match call {
            EnvCall::Fetch(req) | EnvCall::Begin { req, .. } => req.is_write(),
            EnvCall::Stream(c) => matches!(**c, StreamCall::Send { .. }),
            // Answers to writes on their way.
            EnvCall::Arrivals { .. } => true,
            _ => false,
        }
    }

    /// The session stopped: the outcome of every write still on its way is unknown.
    pub(crate) fn stopped(&mut self) {
        for e in self.active.iter_mut().flatten() {
            if e.ticket.take().is_some() {
                e.dispatch = Dispatch::Unknown;
            }
        }
    }

    /// A write's answer came: responded, or its outcome is unknown.
    fn arrived(&mut self, answers: &[(u64, Result<pageon_env::Response, NetError>)]) {
        let Some(entries) = &mut self.active else {
            return;
        };
        for (t, r) in answers {
            if let Some(e) = entries.iter_mut().find(|e| e.ticket == Some(*t)) {
                e.ticket = None;
                e.dispatch = if r.is_ok() {
                    Dispatch::Responded
                } else {
                    Dispatch::Unknown
                };
            }
        }
    }

    pub(crate) fn record(&mut self, reply: &EnvReply) {
        use pageon_env::Begun;
        let mut ticket = None;
        let (decision, dispatch) = match reply {
            EnvReply::Arrivals(a) => return self.arrived(&a.answers),
            EnvReply::Fetch(Ok(_)) | EnvReply::Begun(Some(Begun::Done(Ok(_)))) => {
                (Decision::Allowed, Dispatch::Responded)
            }
            EnvReply::Stream(Ok(_)) => (Decision::Allowed, Dispatch::Attempted),
            // Sent, its answer still to come.
            EnvReply::Begun(Some(Begun::Ticket(t))) => {
                ticket = Some(*t);
                (Decision::Allowed, Dispatch::Attempted)
            }
            EnvReply::Fetch(Err(e))
            | EnvReply::Stream(Err(e))
            | EnvReply::Begun(Some(Begun::Done(Err(e)))) => match e {
                NetError::Blocked(reason) if crate::policy::is_held(reason) => {
                    (Decision::Held, Dispatch::None)
                }
                NetError::Blocked(_) | NetError::NoSecret(_) => (Decision::Denied, Dispatch::None),
                _ => (Decision::Allowed, Dispatch::Unknown),
            },
            _ => return,
        };
        self.write_possible |= dispatch != Dispatch::None;
        let Some(entries) = &mut self.active else {
            return;
        };
        if entries.len() == 32 {
            self.overflow = true;
            return;
        }
        entries.push(Entry {
            id: entries.len() + 1,
            decision,
            dispatch,
            ticket,
        });
    }

    pub(crate) fn end(&mut self) -> Option<Vec<Entry>> {
        self.active.take()
    }
    pub(crate) fn finish(&mut self, entries: Vec<Entry>, result: &mut Value) {
        let fields = &mut result["structuredContent"];
        let error = fields["error"]["kind"].as_str();
        let skipped = entries.is_empty()
            && matches!(
                error,
                Some(
                    "unknown_ref"
                        | "stale_ref"
                        | "ambiguous_ref"
                        | "not_actionable"
                        | "no_such_option"
                        | "no_page"
                        | "no_such_text"
                        | "invalid_key"
                        | "password_requires_secret"
                        | "file"
                        | "secret"
                        | "unsupported"
                )
            );
        let held = entries.iter().any(|e| e.decision == Decision::Held);
        let denied = entries.iter().any(|e| e.decision == Decision::Denied);
        let has = |d| entries.iter().any(|e| e.dispatch == d);
        let dispatch = if self.overflow || has(Dispatch::Unknown) {
            Dispatch::Unknown
        } else if has(Dispatch::Attempted) {
            Dispatch::Attempted
        } else if has(Dispatch::Responded) {
            Dispatch::Responded
        } else {
            Dispatch::None
        };
        let checks = fields["expectations"].as_array();
        let (verification, advice) = if matches!(dispatch, Dispatch::Unknown | Dispatch::Attempted)
        {
            ("unknown", "inspect")
        } else if held || denied {
            ("unmet", "stop")
        } else if skipped {
            ("unmet", "reselect")
        } else if error.is_some() {
            ("unknown", "inspect")
        } else if fields["outcome"]["status"] == "unknown" {
            ("pending", "wait")
        } else if let Some(checks) = checks.filter(|c| !c.is_empty()) {
            if checks.iter().all(|c| c["ok"] == true) {
                ("verified", "stop")
            } else {
                ("unmet", "inspect")
            }
        } else {
            ("unknown", "inspect")
        };
        let mut bytes = [0; 16];
        let id = getrandom::fill(&mut bytes)
            .ok()
            .map(|()| format!("{:032x}", u128::from_le_bytes(bytes)));
        let mut summary = json!({
            "version": 1,
            "id": id,
            "interaction": if error == Some("interrupted_drag") { "partial" } else if skipped { "skipped" } else { "executed" },
            "dispatch": dispatch,
            "verification": verification,
            "advice": advice,
            "request_count": entries.len(),
            "truncated": self.overflow,
        });
        if verification == "verified" {
            summary["verification_scope"] = json!("expectations");
        }
        if !entries.is_empty() && !self.overflow {
            summary["decision"] = json!(if held {
                Decision::Held
            } else if denied {
                Decision::Denied
            } else {
                Decision::Allowed
            });
        }
        if id.is_some() {
            if self.recent.len() == 64 {
                self.recent.pop_front();
            }
            self.recent.push_back((summary.clone(), entries));
        }
        fields["receipt"] = summary;
        if matches!(dispatch, Dispatch::Unknown | Dispatch::Attempted) {
            let warning = "Write unconfirmed. Inspect the destination before any retry.";
            let id = id.map_or_else(String::new, |id| format!(" Receipt {id}."));
            if fields["error"].is_object() {
                fields["error"]["guidance"] = json!(warning);
            }
            if let Some(value) = result.pointer_mut("/content/0/text") {
                let text = value.as_str().unwrap_or_default();
                *value = json!(format!("{warning}{id}\n{text}"));
            }
        }
    }

    pub(crate) fn detail(&self, id: &str) -> Option<Value> {
        let (summary, requests) = self.recent.iter().find(|(r, _)| r["id"] == id)?;
        let mut detail = summary.clone();
        detail["requests"] = json!(requests);
        Some(detail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A write sent in the background is attempted until its answer comes, then responded;
    /// a failed answer leaves its outcome unknown; reads' answers change nothing.
    #[test]
    fn a_write_on_its_way_settles_when_its_answer_comes() {
        use pageon_env::{Arrivals, Begun, Response};
        let ok = || {
            Ok(Response {
                status: 200,
                headers: Vec::new(),
                body: Vec::new(),
                cache: pageon_env::CacheUse::Network,
            })
        };
        let arrive = |answers| {
            EnvReply::Arrivals(Arrivals {
                answers,
                waited_ms: 0,
            })
        };
        let mut h = History::default();
        h.begin();
        h.record(&EnvReply::Begun(Some(Begun::Ticket(7))));
        h.record(&EnvReply::Begun(Some(Begun::Ticket(8))));
        assert!(h.write_possible);
        let state = |h: &History| -> Vec<Dispatch> {
            h.active
                .as_ref()
                .unwrap()
                .iter()
                .map(|e| e.dispatch)
                .collect()
        };
        assert_eq!(state(&h), [Dispatch::Attempted, Dispatch::Attempted]);
        h.record(&arrive(vec![(3, ok()), (7, ok())]));
        assert_eq!(state(&h), [Dispatch::Responded, Dispatch::Attempted]);
        h.record(&arrive(vec![(8, Err(NetError::Network("reset".into())))]));
        assert_eq!(state(&h), [Dispatch::Responded, Dispatch::Unknown]);
        // Held at once: nothing was sent.
        h.record(&EnvReply::Begun(Some(Begun::Done(Err(NetError::Blocked(
            "held: POST".into(),
        ))))));
        assert_eq!(h.active.as_ref().unwrap()[2].dispatch, Dispatch::None);
    }

    #[test]
    fn bounded_redacted_history() {
        let mut history = History::default();
        for _ in 0..65 {
            history.begin();
            for _ in 0..33 {
                history.record(&EnvReply::Fetch(Err(NetError::Blocked(
                    "held: secret://MARKER".into(),
                ))));
            }
            let trace = history.end().expect("started");
            let mut r = json!({"structuredContent":{"outcome":{"receipt":{"verification":"verified"}},"expectations":[{"ok":true}]}});
            history.finish(trace, &mut r);
            let summary = &r["structuredContent"]["receipt"];
            let detail = history
                .detail(summary["id"].as_str().expect("id"))
                .expect("retained");
            assert!(summary.to_string().len() < 256);
            assert_eq!(detail["truncated"], true);
            assert_eq!(detail["dispatch"], "unknown");
            assert_eq!(detail["verification"], "unknown");
            assert_eq!(detail["requests"].as_array().map(Vec::len), Some(32));
            assert!(!detail.to_string().contains("MARKER"));
        }
        assert_eq!(history.recent.len(), 64);
        assert_eq!(
            history
                .recent
                .iter()
                .map(|(_, requests)| requests.len())
                .sum::<usize>(),
            2048
        );
    }

    #[test]
    fn separate_decisions_for_mixed_writes() {
        let mut history = History::default();
        history.begin();
        history.record(&EnvReply::Fetch(Ok(pageon_env::Response {
            status: 200,
            headers: vec![],
            body: b"MARKER".to_vec(),
            cache: Default::default(),
        })));
        history.record(&EnvReply::Fetch(Err(NetError::Blocked(
            "held: MARKER".into(),
        ))));
        let trace = history.end().expect("started");
        let mut r = json!({"structuredContent":{"expectations":[{"ok":true}]}});
        history.finish(trace, &mut r);
        let id = r["structuredContent"]["receipt"]["id"]
            .as_str()
            .expect("id");
        let detail = history.detail(id).expect("retained");
        assert_eq!(detail["requests"][0]["dispatch"], "responded");
        assert_eq!(detail["requests"][1]["decision"], "held");
        assert_eq!(detail["verification"], "unmet");
        assert!(!detail.to_string().contains("MARKER"));
    }
}
