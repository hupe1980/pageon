//! Bounded, one-use decisions for a host UI running outside the broker.
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use crate::{Effect, Verdict};

/// A human approval prompt.
pub type ApprovalRequest = DecisionRequest<bool>;

/// A guard prompt. Reply with a [`Verdict`].
pub type GuardRequest = DecisionRequest<Verdict>;

/// One request for a host decision. Dropping it refuses the request.
pub struct DecisionRequest<T> {
    effect: Effect,
    expires: Weak<Instant>,
    reply: SyncSender<T>,
}

impl<T> DecisionRequest<T> {
    /// Metadata from the policy. Treat page-provided labels and targets as untrusted.
    pub fn effect(&self) -> &Effect {
        &self.effect
    }

    /// Check before displaying a queued prompt. The broker may still cancel it later.
    #[allow(clippy::disallowed_methods)] // A host decision uses wall time.
    pub fn is_pending(&self) -> bool {
        self.expires
            .upgrade()
            .is_some_and(|end| Instant::now() < *end)
    }

    /// Submit one decision. Returns true if queued. Only the action outcome
    /// can tell the host whether a request actually left the browser.
    pub fn respond(self, decision: T) -> bool {
        self.is_pending() && self.reply.try_send(decision).is_ok()
    }
}

/// Make an approver for [`crate::Config::approver`] or [`crate::Policy::approver`].
/// Process the receiver on a separate thread. A full single-slot queue,
/// a disconnected UI or a timeout refuses the request. The sandbox command
/// deadline can shorten the wait. Discard expired prompts when draining the queue.
///
/// ```
/// use pageon::{Config, approval_channel};
/// use std::time::Duration;
///
/// let (approve, prompts) = approval_channel(Duration::from_secs(15));
/// let config = Config::new().origin("https://shop.example").approver(approve);
/// let ui = std::thread::spawn(move || {
///     for prompt in prompts {
///         if prompt.is_pending() {
///             // Replace this safe default with a decision from your UI.
///             prompt.respond(false);
///         }
///     }
/// });
/// // Run the browser with config, then close the prompt channel.
/// drop(config);
/// ui.join().unwrap();
/// ```
pub fn approval_channel(
    timeout: Duration,
) -> (impl Fn(&Effect) -> bool, Receiver<ApprovalRequest>) {
    let (decide, prompts) = decision_channel(timeout);
    (move |effect| decide(effect).unwrap_or(false), prompts)
}

/// Run a slow guard outside the broker with [`crate::Config::host_guard`]
/// or [`crate::Policy::guard`]. The host owns the worker and its lifetime.
/// A full queue, dropped request, timeout or cancellation denies the effect.
/// [`Verdict::Ask`] still requires a separate approver.
///
/// ```
/// use pageon::{Config, Verdict, guard_channel};
/// use std::time::Duration;
///
/// let (guard, requests) = guard_channel(Duration::from_secs(2));
/// let config = Config::new().origin("https://shop.example").host_guard(guard);
/// let worker = std::thread::spawn(move || {
///     for request in requests {
///         if request.is_pending() {
///             // Replace this default with your policy decision.
///             request.respond(Verdict::Deny("no rule matched".into()));
///         }
///     }
/// });
/// drop(config);
/// worker.join().unwrap();
/// ```
pub fn guard_channel(timeout: Duration) -> (impl Fn(&Effect) -> Verdict, Receiver<GuardRequest>) {
    let (decide, prompts) = decision_channel(timeout);
    (
        move |effect| {
            decide(effect)
                .unwrap_or_else(|| Verdict::Deny("guard failed: no timely decision".into()))
        },
        prompts,
    )
}

#[allow(clippy::disallowed_methods)] // Host time continues while page time is paused.
fn decision_channel<T>(
    timeout: Duration,
) -> (impl Fn(&Effect) -> Option<T>, Receiver<DecisionRequest<T>>) {
    let (send, prompts) = sync_channel(1);
    let decide = move |effect: &Effect| {
        let start = Instant::now();
        let limit = pageon_env::command_remaining().map_or(timeout, |left| timeout.min(left));
        let end = start.checked_add(limit)?;
        if limit.is_zero() || pageon_env::PayloadBudget::current_stopped() {
            return None;
        }
        // Only this call keeps the deadline alive. Never reuse a reply channel.
        let end = Arc::new(end);
        let (reply, answers) = sync_channel(1);
        let prompt = DecisionRequest {
            effect: effect.clone(),
            expires: Arc::downgrade(&end),
            reply,
        };
        if send.try_send(prompt).is_err() {
            return None;
        }
        loop {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() || pageon_env::PayloadBudget::current_stopped() {
                return None;
            }
            match answers.recv_timeout(crate::policy::decision_wait(left)) {
                Ok(answer) => {
                    return (Instant::now() < *end
                        && !pageon_env::PayloadBudget::current_stopped())
                    .then_some(answer);
                }
                Err(RecvTimeoutError::Disconnected) => return None,
                Err(RecvTimeoutError::Timeout) => continue,
            }
        }
    };
    (decide, prompts)
}
