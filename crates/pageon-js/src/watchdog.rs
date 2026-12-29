//! The time-limit watchdog: one thread for an engine's whole life.
//!
//! Arming and disarming are two atomic writes on the engine's thread; the watchdog thread
//! sleeps through a page's burst of tasks and is parked while the engine is idle. It needs no
//! clock: it looks eight times a limit, and a task it has seen armed at nine looks in a row
//! has run for the limit at least, and for an eighth more at most.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How often the watchdog looks within one limit.
const LOOKS: u32 = 8;
/// After how many looks a task of a page that is left has run long enough.
const BRIEF: u32 = 1;
/// No task is armed.
const IDLE: u64 = 0;
/// The engine is gone.
const STOP: u64 = u64::MAX;

/// How often this process has been a fork's child: a fork copies the engine's thread only,
/// so a watchdog from before one has no thread.
static FORKS: AtomicU64 = AtomicU64::new(0);

/// Tells the watchdogs of this process that it is the child of a fork: each engine starts a
/// new watchdog thread with its next task.
pub fn forked() {
    FORKS.fetch_add(1, SeqCst);
}

/// What both threads see. `state` is `IDLE`, `STOP`, or a task's number shifted left once,
/// with the low bit set once the watchdog has ended that task.
struct Shared {
    state: AtomicU64,
    /// After how many looks a task is ended.
    looks: AtomicU32,
    /// The task waits for the network: its time stands still.
    held: AtomicBool,
    /// The watchdog is parked, or about to park.
    parked: AtomicBool,
    /// Held by the watchdog from deciding to end a task until V8 has been told.
    ending: Mutex<()>,
}

/// An engine's watchdog.
pub(crate) struct Watchdog {
    shared: Arc<Shared>,
    thread: std::thread::Thread,
    tasks: u64,
    forks: u64,
}

/// Lets the running task wait for something without using up its time.
#[derive(Clone)]
pub(crate) struct Holder(Arc<Shared>);

/// While it lives, the time of the running task stands still.
pub(crate) struct Held(Arc<Shared>);

impl Holder {
    pub(crate) fn hold(&self) -> Held {
        self.0.held.store(true, SeqCst);
        Held(self.0.clone())
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.0.held.store(false, SeqCst);
    }
}

/// An armed task: what [`Watchdog::disarm`] takes back.
pub(crate) struct Armed(u64);

impl Watchdog {
    /// Starts the watchdog thread for tasks that may run for `limit`; `end` ends the running
    /// task (V8's `terminate_execution`).
    pub(crate) fn new(limit: Duration, end: impl Fn() + Send + 'static) -> std::io::Result<Self> {
        let slice = limit / LOOKS;
        let shared = Arc::new(Shared {
            state: AtomicU64::new(IDLE),
            looks: AtomicU32::new(LOOKS),
            held: AtomicBool::new(false),
            parked: AtomicBool::new(false),
            ending: Mutex::new(()),
        });
        let theirs = shared.clone();
        let thread = std::thread::Builder::new()
            .name("watchdog".into())
            .spawn(move || watch(&theirs, slice, &end))?
            .thread()
            .clone();
        Ok(Self {
            shared,
            thread,
            tasks: 0,
            forks: FORKS.load(SeqCst),
        })
    }

    /// Whether this watchdog's thread exists in this process (see [`forked`]). One without is
    /// forgotten, not dropped: there is no thread to wake.
    pub(crate) fn alive(&self) -> bool {
        self.forks == FORKS.load(SeqCst)
    }

    /// Gives the tasks from here on an eighth of the limit, or all of it again.
    pub(crate) fn brief(&self, on: bool) {
        self.shared
            .looks
            .store(if on { BRIEF } else { LOOKS }, SeqCst);
    }

    /// What holds the time of its tasks.
    pub(crate) fn holder(&self) -> Holder {
        Holder(self.shared.clone())
    }

    /// Arms the limit for a task that starts now. One task at a time: tasks do not nest.
    pub(crate) fn arm(&mut self) -> Armed {
        self.tasks += 1;
        let state = self.tasks << 1;
        let before = self.shared.state.swap(state, SeqCst);
        debug_assert_eq!(before, IDLE, "a task was armed inside another");
        if self.shared.parked.swap(false, SeqCst) {
            self.thread.unpark();
        }
        Armed(state)
    }

    /// Disarms a task; returns whether the watchdog ended it. When it did, V8 has been told
    /// by the time this returns, so the caller's cancel is not overtaken.
    pub(crate) fn disarm(&self, armed: Armed) -> bool {
        let fired = self.shared.state.swap(IDLE, SeqCst) == armed.0 | 1;
        if fired {
            drop(self.shared.ending.lock());
        }
        fired
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        self.shared.state.store(STOP, SeqCst);
        self.thread.unpark();
    }
}

fn watch(shared: &Shared, slice: Duration, end: &impl Fn()) {
    let (mut seen, mut looks) = (IDLE, 0);
    loop {
        let state = shared.state.load(SeqCst);
        if state == STOP {
            return;
        }
        if state == IDLE || state & 1 == 1 {
            // Nothing to time: sleep until a task is armed. A task armed between the two
            // reads finds `parked` set and unparks, which makes this park return at once.
            shared.parked.store(true, SeqCst);
            if shared.state.load(SeqCst) == state {
                std::thread::park();
            }
            continue;
        }
        if state == seen {
            looks += u32::from(!shared.held.load(SeqCst));
        } else {
            (seen, looks) = (state, 0);
        }
        if looks >= shared.looks.load(SeqCst) {
            let ending = shared.ending.lock();
            if shared
                .state
                .compare_exchange(state, state | 1, SeqCst, SeqCst)
                .is_ok()
            {
                end();
            }
            drop(ending);
            continue;
        }
        std::thread::sleep(slice);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU32;

    fn counting(limit: u64) -> (Watchdog, Arc<AtomicU32>) {
        let ended = Arc::new(AtomicU32::new(0));
        let theirs = ended.clone();
        let w = Watchdog::new(Duration::from_millis(limit), move || {
            theirs.fetch_add(1, SeqCst);
        })
        .unwrap_or_else(|e| panic!("{e}"));
        (w, ended)
    }

    /// Waits until a task was ended: on a busy machine the watchdog's sleeps take far longer
    /// than they ask for.
    fn until_ended(ended: &AtomicU32) {
        for _ in 0..3000 {
            if ended.load(SeqCst) > 0 {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the task was not ended");
    }

    #[test]
    fn a_task_over_its_limit_is_ended_once() {
        let (mut w, ended) = counting(40);
        let armed = w.arm();
        until_ended(&ended);
        assert!(w.disarm(armed));
        assert_eq!(ended.load(SeqCst), 1);
        // The next task starts clean.
        let armed = w.arm();
        assert!(!w.disarm(armed));
        assert_eq!(ended.load(SeqCst), 1);
    }

    #[test]
    fn short_tasks_in_a_burst_are_not_ended() {
        let (mut w, ended) = counting(200);
        // Longer in all than the limit: no single task is.
        for _ in 0..300 {
            let armed = w.arm();
            std::thread::sleep(Duration::from_millis(1));
            assert!(!w.disarm(armed));
        }
        assert_eq!(ended.load(SeqCst), 0);
    }

    #[test]
    fn time_a_task_waits_does_not_count() {
        let (mut w, ended) = counting(100);
        let armed = w.arm();
        let held = w.holder().hold();
        std::thread::sleep(Duration::from_millis(400));
        drop(held);
        assert_eq!(ended.load(SeqCst), 0);
        until_ended(&ended);
        assert!(w.disarm(armed));
    }

    #[test]
    fn a_brief_task_has_an_eighth_of_the_limit() {
        // Ended in time only if it is brief: the whole limit is longer than the test waits.
        let (mut w, ended) = counting(400_000);
        w.shared.looks.store(0, SeqCst);
        let armed = w.arm();
        until_ended(&ended);
        assert!(w.disarm(armed));
        w.brief(false);
        assert_eq!(w.shared.looks.load(SeqCst), LOOKS);
    }

    #[test]
    fn the_thread_ends_with_its_watchdog() {
        let (w, _) = counting(40);
        let shared = w.shared.clone();
        drop(w);
        // The thread held the other reference.
        for _ in 0..200 {
            if Arc::strong_count(&shared) == 1 {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("the watchdog thread is still running");
    }
}
