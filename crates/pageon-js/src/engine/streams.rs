//! WebSockets and event streams of the pages.

use super::*;

impl Engine {
    /// Performs one queued realtime operation (outside tasks; the page's events in tasks).
    pub(super) fn stream_op(&mut self, op: crate::dom::realtime::Op, env: &dyn pageon_env::Env) {
        use crate::dom::realtime::{self as rt, Op};
        use pageon_env::StreamCall;
        match op {
            Op::Open { realm, obj } => {
                let Some(call) = self.with_cx(realm, |cx| rt::handshake(cx, obj)).flatten() else {
                    return;
                };
                let reply = env.stream(&call);
                let (id, fired) =
                    self.guarded(|e| e.with_cx(realm, |cx| rt::opened(cx, obj, reply)).flatten());
                self.terminated(fired, "network task");
                if let Some(id) = id {
                    self.shared
                        .borrow_mut()
                        .streams
                        .open
                        .insert(id, (realm, obj));
                }
            }
            Op::Send {
                realm,
                obj,
                bytes,
                text,
            } => {
                let len = bytes.len();
                let Some(call) = self
                    .with_cx(realm, |cx| rt::send_call(cx, obj, bytes, text))
                    .flatten()
                else {
                    return;
                };
                let result = env.stream(&call);
                let (close, fired) = self.guarded(|e| {
                    e.with_cx(realm, |cx| rt::sent(cx, obj, len, result))
                        .flatten()
                });
                self.terminated(fired, "network task");
                if let Some((id, why)) = close {
                    self.shared.borrow_mut().streams.open.remove(&id);
                    let reason: String = why.chars().take(60).collect();
                    let _ = env.stream(&StreamCall::Close {
                        id,
                        code: 1008,
                        reason,
                    });
                }
            }
            Op::Close {
                realm,
                obj,
                code,
                reason,
            } => {
                let Some(id) = self.with_cx(realm, |cx| rt::conn(cx, obj)).flatten() else {
                    return;
                };
                let _ = env.stream(&StreamCall::Close { id, code, reason });
                // An event stream ends here; a WebSocket when the server's close arrives.
                let sse = self.realm(realm).is_some_and(|r| {
                    matches!(
                        r.st.borrow().slot(obj),
                        Some(crate::realm::Slot::EventSource(_))
                    )
                });
                if sse {
                    self.shared.borrow_mut().streams.open.remove(&id);
                }
            }
        }
    }

    /// Runs the messages that arrived as tasks, in arrival order (a live environment waits
    /// up to `wait_ms` of real time for the first); the number of tasks run.
    pub(super) fn stream_poll(&mut self, env: &dyn pageon_env::Env, wait_ms: u64) -> usize {
        self.stream_listen(env, wait_ms, false)
    }

    /// Lets `ms` of real time pass, or less if a message arrives, while the page's clock
    /// stands still: a server gets time to change. None passes in a replay.
    pub fn rest(&mut self, ms: u64, env: &dyn pageon_env::Env) {
        self.stream_listen(env, ms, true);
    }

    fn stream_listen(&mut self, env: &dyn pageon_env::Env, wait_ms: u64, idle: bool) -> usize {
        use pageon_env::{StreamCall, StreamEvent, StreamReply};
        let now = self.shared.borrow().now as u64;
        let Ok(StreamReply::Events(events)) = env.stream(&StreamCall::Poll { now, wait_ms, idle })
        else {
            return 0;
        };
        let mut n = 0;
        for (id, ev) in events {
            let entry = self.shared.borrow().streams.open.get(&id).copied();
            let Some((realm, obj)) = entry else { continue };
            if matches!(ev, StreamEvent::Closed { .. }) {
                self.shared.borrow_mut().streams.open.remove(&id);
            }
            n += 1;
            let (_, fired) = self.guarded(|e| {
                e.with_cx(realm, |cx| crate::dom::realtime::deliver(cx, obj, ev));
            });
            self.terminated(fired, "message");
            self.shared.borrow_mut().tag_errors(realm);
        }
        n
    }

    /// Closes every realtime connection of the page (its documents are going away).
    pub fn close_streams(&mut self, env: &dyn pageon_env::Env) {
        let ids: Vec<u64> = {
            let mut sh = self.shared.borrow_mut();
            sh.streams.ops.clear();
            let mut ids: Vec<u64> = sh.streams.open.drain().map(|(id, _)| id).collect();
            ids.sort_unstable();
            ids
        };
        for id in ids {
            let _ = env.stream(&pageon_env::StreamCall::Close {
                id,
                code: 1001,
                reason: String::new(),
            });
        }
    }

    /// Closes the realtime connections of one document or worker.
    pub(super) fn close_streams_of(&mut self, realm: usize, env: &dyn pageon_env::Env) {
        let ids: Vec<u64> = {
            let mut sh = self.shared.borrow_mut();
            sh.streams.ops.retain(|o| o.realm() != realm);
            let mut ids: Vec<u64> = sh
                .streams
                .open
                .extract_if(|_, (r, _)| *r == realm)
                .map(|(id, _)| id)
                .collect();
            ids.sort_unstable();
            ids
        };
        for id in ids {
            let _ = env.stream(&pageon_env::StreamCall::Close {
                id,
                code: 1001,
                reason: String::new(),
            });
        }
    }

    /// Whether the page holds realtime connections (or is about to open one).
    pub fn has_streams(&self) -> bool {
        let sh = self.shared.borrow();
        !sh.streams.open.is_empty() || !sh.streams.ops.is_empty()
    }
}
