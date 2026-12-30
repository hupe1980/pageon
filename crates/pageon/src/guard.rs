//! A guard as a program: any command — a script, a local model, a remote critic —
//! decides about effects. pageon writes one JSON [`Effect`] per line to its stdin, with an `id`
//! first (`{"id":7,"method":…}`), and reads one JSON verdict per line from its stdout, echoing
//! it: `{"id": 7, "verdict": "allow"}`, `{"id": 7, "verdict": "deny", "reason": "…"}` or
//! `{"id": 7, "verdict": "ask"}`. It fails closed: a crash, malformed output, a verdict for
//! another effect, a missing id, a line over 8192 bytes or a timeout denies the request and ends
//! the program; the next request starts it again. Three failures in a row deny all that follow.

use std::cell::RefCell;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::time::Duration;

use crate::policy::{Effect, Verdict};

/// How long a guard may take to answer.
pub const GUARD_TIMEOUT: Duration = Duration::from_secs(10);

enum State {
    Idle,
    Running {
        child: Child,
        requests: SyncSender<String>,
        lines: Receiver<String>,
    },
    Failed(String),
}

/// Failures in a row after which the program is not started again.
const MAX_FAILURES: u32 = 3;

/// A guard program, started on the first effect (`sh -c COMMAND`).
///
/// ```no_run
/// use pageon::{CommandGuard, Live, Policy};
///
/// let guard = CommandGuard::new("python3 critic.py");
/// let env = Policy::new(Live::default()).guard(move |e| guard.verdict(e));
/// ```
pub struct CommandGuard {
    command: String,
    timeout: Duration,
    state: RefCell<State>,
    failures: std::cell::Cell<u32>,
}

impl std::fmt::Debug for CommandGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CommandGuard")
            .field("command", &self.command)
            .finish_non_exhaustive()
    }
}

#[derive(serde::Deserialize)]
struct Answer {
    #[serde(default)]
    id: Option<u64>,
    verdict: String,
    #[serde(default)]
    reason: Option<String>,
}

impl CommandGuard {
    /// A guard running `command` through the shell, answering within [`GUARD_TIMEOUT`].
    pub fn new(command: impl Into<String>) -> Self {
        Self::with_timeout(command, GUARD_TIMEOUT)
    }

    /// The same, with another timeout.
    pub fn with_timeout(command: impl Into<String>, timeout: Duration) -> Self {
        Self {
            command: command.into(),
            timeout,
            state: RefCell::new(State::Idle),
            failures: std::cell::Cell::new(0),
        }
    }

    fn start(&self) -> Result<State, String> {
        let mut child = Command::new("sh")
            .process_group(0)
            .arg("-c")
            .arg(&self.command)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| format!("could not start {:?}: {e}", self.command))?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            stop(&mut child);
            return Err("no stdin or stdout".into());
        };
        // A guard may stop reading or flood stdout. Bound each exchange and
        // include time spent writing to its pipe in the caller's deadline.
        let (requests, pending) = sync_channel::<String>(1);
        let (tx, lines) = sync_channel(1);
        std::thread::spawn(move || {
            let mut stdin = stdin;
            let mut stdout = BufReader::new(stdout);
            for request in pending {
                let mut line = String::new();
                if writeln!(stdin, "{request}")
                    .and_then(|()| stdin.flush())
                    .is_err()
                    || stdout.by_ref().take(8193).read_line(&mut line).is_err()
                    || line.len() > 8192
                    || !line.ends_with('\n')
                    || tx.send(line).is_err()
                {
                    break;
                }
            }
        });
        Ok(State::Running {
            child,
            requests,
            lines,
        })
    }

    #[allow(clippy::disallowed_methods)] // A guard waits in wall time.
    fn ask(&self, effect: &Effect) -> Result<Verdict, String> {
        let mut state = self.state.borrow_mut();
        if let State::Failed(why) = &*state {
            return Err(why.clone());
        }
        if matches!(*state, State::Idle) {
            *state = self.start()?;
        }
        let State::Running {
            requests, lines, ..
        } = &mut *state
        else {
            return Err("the guard is not running".into());
        };
        // A queued verdict from a previous session must not match the next
        // request. Stay within the exact integer range of JSON clients.
        let id = crate::policy::approval_id().ok_or("could not allocate guard id")?;
        // `id` first, so a one-line shell guard can pick it out.
        let body = serde_json::to_string(effect).map_err(|e| e.to_string())?;
        let line = format!("{{\"id\":{id},{}", body.strip_prefix('{').unwrap_or(&body));
        requests
            .try_send(line)
            .map_err(|_| "the guard stopped reading")?;
        let timeout =
            pageon_env::command_remaining().map_or(self.timeout, |left| left.min(self.timeout));
        let start = std::time::Instant::now();
        let answer = loop {
            let left = timeout.saturating_sub(start.elapsed());
            if left.is_zero() {
                return Err(format!("no answer within {} s", timeout.as_secs_f64()));
            }
            if let Some(reason) = pageon_env::PayloadBudget::current_stop_reason() {
                return Err(reason.into());
            }
            match lines.recv_timeout(crate::policy::decision_wait(left)) {
                Ok(a) => break a,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return Err("the guard exited".into()),
            }
        };
        let a: Answer =
            serde_json::from_str(answer.trim()).map_err(|e| format!("not a verdict ({e})"))?;
        // A verdict for another effect (an extra or late answer) must never approve this one.
        match a.id {
            Some(got) if got == id => {}
            Some(got) => {
                return Err(format!(
                    "answer for effect {got} while effect {id} was asked (the guard must echo \"id\")"
                ));
            }
            None => {
                return Err(format!(
                    "a verdict without \"id\" (effect {id} was asked; the guard must echo it)"
                ));
            }
        }
        match a.verdict.as_str() {
            "allow" => Ok(Verdict::Allow),
            "ask" => Ok(Verdict::Ask),
            "deny" => Ok(Verdict::Deny(
                a.reason.unwrap_or_else(|| "denied by the guard".into()),
            )),
            other => Err(format!("unknown verdict {other:?}")),
        }
    }

    /// The guard's verdict on `effect`; a failure denies it, and the third in a row every later
    /// effect.
    pub fn verdict(&self, effect: &Effect) -> Verdict {
        match self.ask(effect) {
            Ok(v) => {
                self.failures.set(0);
                v
            }
            Err(why) => {
                self.failures.set(self.failures.get() + 1);
                // A late answer of the program that failed must not reach a later request: it
                // ends here, and another one starts.
                let next = if self.failures.get() < MAX_FAILURES {
                    State::Idle
                } else {
                    State::Failed(why.clone())
                };
                let old = std::mem::replace(&mut *self.state.borrow_mut(), next);
                if let State::Running { mut child, .. } = old {
                    stop(&mut child);
                }
                Verdict::Deny(format!("guard failed: {why}"))
            }
        }
    }
}

impl Drop for CommandGuard {
    fn drop(&mut self) {
        if let State::Running { mut child, .. } =
            std::mem::replace(&mut *self.state.borrow_mut(), State::Idle)
        {
            stop(&mut child);
        }
    }
}

// A shell pipeline can leave grandchildren holding both pipes. Signal the
// dedicated group before reaping its leader, while its PID is still reserved.
pub(crate) fn stop(child: &mut Child) {
    use rustix::process::{Pid, Signal, kill_process_group};
    let _ = kill_process_group(Pid::from_child(child), Signal::KILL);
    let _ = child.kill();
    let _ = child.wait();
}
