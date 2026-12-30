//! What a run used, and why it ended.

use super::*;

/// One counter of a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Allowance {
    /// Admitted units across the session.
    pub used: usize,
    /// The most the operator allows (`None`: no limit).
    pub limit: Option<usize>,
}

/// Broker totals captured together, without reading the current page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct SessionTotals {
    /// Request admissions across all tabs and previews.
    pub requests: Allowance,
    /// Application payload, including queued stream data.
    pub payload_bytes: Allowance,
    /// Bytes read and written on the session's sockets (HTTP, event streams, WebSockets),
    /// below TLS: headers, framing, TLS records and read-ahead included. Both profiles.
    pub socket_bytes: u64,
}

/// Session usage at the instant of inspection. No capacity is reserved.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Usage {
    /// Broker still accepts commands.
    Active(SessionTotals),
    /// Frozen when the original command failed.
    Stopped {
        /// Totals at failure.
        #[serde(flatten)]
        totals: SessionTotals,
        /// May describe an uncertain write. Never infer that retry is safe.
        sandbox_stop: SandboxStop,
    },
    /// No sandbox or a stop has been requested but has yet to settle.
    Unavailable,
}

/// Terminal failure observed by the broker. Contains no request or error text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct SandboxStop {
    /// Cause observed at teardown.
    pub kind: StopKind,
    /// Session counters shared across tabs and previews.
    pub usage: StopUsage,
    /// Whether the interrupted command may have sent a write.
    pub dispatch: StopDispatch,
}

/// Session totals when the broker recorded the failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct StopUsage {
    /// Admitted requests, including redirects and fixture lookups.
    pub requests: usize,
    /// Application bytes charged against the payload budget.
    pub payload_bytes: usize,
}

/// Cause of a terminal sandbox failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum StopKind {
    /// The command ran out of time.
    Deadline,
    /// The next request exceeded the session allowance.
    RequestLimit,
    /// The session exceeded its application byte allowance.
    PayloadLimit,
    /// The kernel confirmed a renderer group memory limit kill.
    MemoryLimit,
    /// The host cancelled the session through its control handle.
    Cancelled,
    /// Renderer exit, IPC failure or invalid protocol data.
    Renderer,
}

/// Write uncertainty for the interrupted command only.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StopDispatch {
    /// The broker recorded no possible write in this command.
    None,
    /// A write may have reached its destination. Inspect before retrying.
    Unknown,
}

/// A host-only handle for one sandbox. Cloning it never prolongs the run.
#[derive(Clone)]
pub struct SandboxControl {
    pub(super) child: Weak<Mutex<Child>>,
    pub(super) budget: pageon_env::PayloadBudget,
}

impl StopKind {
    /// Whether [`Sandbox::restart`] starts the session's pages again: not after a limit or an
    /// end its operator set.
    pub fn recoverable(self) -> bool {
        matches!(self, Self::Deadline | Self::MemoryLimit | Self::Renderer)
    }
}

impl SandboxControl {
    /// Stop admissions and terminate the renderer and its descendants. Safe to
    /// repeat after teardown. A running host callback owns its own return.
    /// Check the destination before retrying an interrupted write.
    pub fn cancel(&self) -> io::Result<()> {
        self.budget.cancel();
        if let Some(child) = self.child.upgrade() {
            child.lock().unwrap().kill()?;
        }
        Ok(())
    }

    /// Send a Unix signal to this renderer alone for host diagnostics.
    /// Returns an error if the program cannot be identified safely.
    /// Use [`Self::cancel`] to stop the whole session.
    pub fn signal_renderer(&self, signal: i32) -> io::Result<()> {
        let child = self.child.upgrade().ok_or(io::ErrorKind::NotConnected)?;
        child.lock().unwrap().signal_program(signal)
    }
}

pub(super) fn end_reason(why: String, result: std::io::Result<()>) -> String {
    match result {
        Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {
            format!("{why}. The content process did not end within 5 s")
        }
        Err(e) => format!("{why}. Could not stop the content process: {e}"),
        Ok(()) => why,
    }
}

pub(super) fn content_error(e: protocol::ProtocolError) -> String {
    match e {
        protocol::ProtocolError::Closed => "the content process exited".into(),
        other => other.to_string(),
    }
}

/// The limit in bytes, if the kernel ended the process for exceeding it.
pub(super) fn memory_reached(child: &mut Child, limit: Option<u64>) -> Option<u64> {
    limit.filter(|_| {
        child
            .receipt()
            .and_then(|r| r.run_memory)
            .is_some_and(|m| m.limit_reached)
    })
}

pub(super) fn memory_reason(bytes: u64, why: &str) -> String {
    format!("renderer memory limit reached ({bytes} bytes including descendants). {why}")
}
