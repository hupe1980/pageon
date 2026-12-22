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

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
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
            EnvCall::Fetch(req) => crate::policy::is_write(&req.method),
            EnvCall::Stream(c) => matches!(**c, StreamCall::Send { .. }),
            _ => false,
        }
    }

    pub(crate) fn record(&mut self, reply: &EnvReply) {
        let (decision, dispatch) = match reply {
            EnvReply::Fetch(Ok(_)) => (Decision::Allowed, Dispatch::Responded),
            EnvReply::Stream(Ok(_)) => (Decision::Allowed, Dispatch::Attempted),
            EnvReply::Fetch(Err(e)) | EnvReply::Stream(Err(e)) => match e {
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
            if fields["error"].is_object() {
                fields["error"]["guidance"] = json!(warning);
            }
            if let Some(value) = result.pointer_mut("/content/0/text") {
                let text = value.as_str().unwrap_or_default();
                *value = json!(format!("{warning}\n{text}"));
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
