//! The broker calls Env synchronously through wrappers, sometimes with borrowed
//! state. Keep the deadline on this stack, outside renderer-controlled requests.
use std::cell::Cell;
use std::time::{Duration, Instant};

thread_local! {
    static END: Cell<Option<Instant>> = const { Cell::new(None) };
    /// Time spent [`off_the_clock`] and not yet taken.
    static HELD: Cell<Duration> = const { Cell::new(Duration::ZERO) };
    /// In [`off_the_clock`]: a question inside another is part of its time.
    static ASKING: Cell<bool> = const { Cell::new(false) };
}

/// Runs `ask`, in which a person decides, for at most `most`: that time counts toward no
/// command, so an answer that takes a while does not end the page's work.
#[allow(clippy::disallowed_methods)] // A person answers in real time.
pub fn off_the_clock<T>(most: Duration, ask: impl FnOnce() -> T) -> T {
    struct Asked(bool, Option<Instant>);
    impl Drop for Asked {
        fn drop(&mut self) {
            ASKING.set(self.0);
            END.set(self.1);
        }
    }
    let began = Instant::now();
    let asked = Asked(ASKING.replace(true), END.replace(began.checked_add(most)));
    let answer = ask();
    let took = began.elapsed();
    let inner = asked.0;
    drop(asked);
    give_back(took);
    if inner {
        return answer;
    }
    HELD.set(HELD.get() + took);
    answer
}

/// The work of a command begins on this thread, and has `limit` (`None`: no end).
#[allow(clippy::disallowed_methods)]
pub fn start_work(limit: Option<Duration>) {
    END.set(limit.and_then(|l| Instant::now().checked_add(l)));
}

/// Moves the end of the running command on by `time`.
pub fn give_back(time: Duration) {
    END.set(END.get().map(|end| end.checked_add(time).unwrap_or(end)));
}

/// The time spent [`off_the_clock`] since the last call.
pub fn take_held() -> Duration {
    HELD.replace(Duration::ZERO)
}

/// Time left in the current synchronous broker call. Custom environments can
/// clip their own waits to this duration. Worker threads must receive it explicitly.
#[allow(clippy::disallowed_methods)] // A broker deadline uses real elapsed time.
pub fn command_remaining() -> Option<Duration> {
    END.get()
        .map(|end| end.saturating_duration_since(Instant::now()))
}

/// Scope a host deadline to a synchronous call. Nested calls may only shorten it.
pub fn with_deadline<T>(end: Instant, call: impl FnOnce() -> T) -> T {
    struct Restore(Option<Instant>);
    impl Drop for Restore {
        fn drop(&mut self) {
            END.set(self.0);
        }
    }
    let old = END.get();
    let _restore = Restore(old);
    END.set(Some(old.map_or(end, |outer| outer.min(end))));
    call()
}

#[test]
#[allow(clippy::disallowed_methods)]
fn nested_calls_cannot_extend_or_leak_a_deadline() {
    let now = Instant::now();
    assert_eq!(command_remaining(), None);
    with_deadline(now, || {
        with_deadline(now + Duration::from_secs(60), || {
            assert_eq!(command_remaining(), Some(Duration::ZERO));
        });
        assert_eq!(command_remaining(), Some(Duration::ZERO));
    });
    assert_eq!(command_remaining(), None);
}

use pageon_transport::Counters;
use std::cell::RefCell;
use std::sync::{Arc, Mutex, MutexGuard};

/// One decoded byte allowance shared by the broker and live stream workers.
#[derive(Clone)]
pub struct PayloadBudget(Arc<Mutex<Usage>>, Arc<tokio::sync::Notify>);

struct Usage {
    limit: usize,
    used: usize,
    /// What one command may receive, and `used` when it began.
    command: (usize, usize),
    /// The socket counters of every transport that carried this session's traffic.
    sockets: Vec<Arc<Counters>>,
    exceeded: bool,
    cancelled: bool,
}

impl Usage {
    fn socket_bytes(&self) -> u64 {
        self.sockets.iter().fold(0, |n, c| {
            n.saturating_add(c.read()).saturating_add(c.written())
        })
    }
}

// Only a synchronous call can settle prepaid bytes. Workers get the counter,
// never the credit for the reply currently being constructed.
thread_local! {
    static ACTIVE: RefCell<Option<(PayloadBudget, usize)>> = const { RefCell::new(None) };
}

impl PayloadBudget {
    /// Start a fresh session.
    pub fn new(limit: usize) -> Self {
        Self(
            Arc::new(Mutex::new(Usage {
                limit,
                used: 0,
                command: (usize::MAX, 0),
                sockets: Vec::new(),
                exceeded: false,
                cancelled: false,
            })),
            Arc::default(),
        )
    }

    /// Starts a command, which may take `limit` bytes: past them its transfers fail, and the
    /// session goes on.
    pub fn begin_command(&self, limit: usize) {
        let mut usage = self.0.lock().unwrap();
        usage.command = (limit, usage.used);
    }

    /// Lower the limit without refunding bytes already consumed.
    pub fn tighten(&self, limit: usize) {
        let mut usage = self.0.lock().unwrap();
        usage.limit = usage.limit.min(limit);
        if usage.used > usage.limit {
            usage.exceeded = true;
            self.wake(usage);
        }
    }

    /// Read admitted bytes, effective limit, socket bytes and stop flag
    /// under one lock so a concurrent producer cannot split the observation.
    pub fn snapshot(&self) -> (usize, usize, u64, bool) {
        let u = self.0.lock().unwrap();
        (u.used, u.limit, u.socket_bytes(), u.exceeded || u.cancelled)
    }

    /// Admitted bytes including data still waiting for a poll.
    pub fn used(&self) -> usize {
        self.0.lock().unwrap().used
    }

    /// Bytes read and written on every socket that carried this session's traffic (HTTP,
    /// event streams, WebSockets), below TLS: headers, framing, TLS records and read-ahead
    /// included. In both profiles. Independent of the decoded limit.
    pub fn socket_bytes(&self) -> u64 {
        self.0.lock().unwrap().socket_bytes()
    }

    /// Counts a transport's sockets toward this session (once per transport).
    pub(crate) fn count_sockets(&self, counters: &Arc<Counters>) {
        let mut usage = self.0.lock().unwrap();
        if !usage.sockets.iter().any(|c| Arc::ptr_eq(c, counters)) {
            usage.sockets.push(counters.clone());
        }
    }

    /// Admit a complete chunk or permanently stop further admissions.
    pub fn reserve(&self, bytes: usize) -> bool {
        self.take(bytes, false)
    }

    fn take(&self, bytes: usize, local: bool) -> bool {
        let mut usage = self.0.lock().unwrap();
        if usage.cancelled || usage.exceeded {
            return false;
        }
        if bytes > usage.limit.saturating_sub(usage.used) {
            usage.exceeded = true;
            self.wake(usage);
            return false;
        }
        let (command, from) = usage.command;
        if !local && bytes > command.saturating_sub(usage.used - from) {
            return false;
        }
        usage.used += bytes;
        true
    }

    /// Whether a producer has exceeded the session allowance.
    pub fn exceeded(&self) -> bool {
        self.0.lock().unwrap().exceeded
    }

    /// Stop this session and interrupt live transports.
    pub fn cancel(&self) {
        let mut usage = self.0.lock().unwrap();
        usage.cancelled = true;
        self.wake(usage);
    }

    // Live streams wait on this and drop their sockets.
    fn wake(&self, usage: MutexGuard<'_, Usage>) {
        drop(usage);
        self.1.notify_waiters();
    }

    /// Whether a host explicitly cancelled the session.
    pub fn cancelled(&self) -> bool {
        self.0.lock().unwrap().cancelled
    }

    /// Whether the host cancelled the session or a producer exceeded its limit.
    pub fn stopped(&self) -> bool {
        let usage = self.0.lock().unwrap();
        usage.cancelled || usage.exceeded
    }

    pub(crate) async fn wait_for_stop(&self) {
        // Register before checking so a concurrent notification cannot be lost.
        let wake = self.1.notified();
        if !self.stopped() {
            wake.await;
        }
    }

    /// Run one environment call and return its already charged reply bytes.
    pub fn scope<T>(&self, call: impl FnOnce() -> T) -> (T, usize) {
        struct Restore(Option<(PayloadBudget, usize)>);
        impl Drop for Restore {
            fn drop(&mut self) {
                ACTIVE.replace(self.0.take());
            }
        }
        let _restore = Restore(ACTIVE.replace(Some((self.clone(), 0))));
        let result = call();
        (
            result,
            ACTIVE.with_borrow(|a| a.as_ref().map_or(0, |(_, n)| *n)),
        )
    }

    /// Whether a background producer can interrupt a wait in this scope.
    pub fn is_active() -> bool {
        ACTIVE.with_borrow(Option::is_some)
    }

    /// Check the current broker call after a potentially blocking approval.
    pub fn current_stopped() -> bool {
        Self::current_stop_reason().is_some()
    }

    /// The reason this broker call must stop, safe for a host diagnostic.
    pub fn current_stop_reason() -> Option<&'static str> {
        ACTIVE.with_borrow(|a| {
            let (budget, _) = a.as_ref()?;
            let usage = budget.0.lock().unwrap();
            if usage.cancelled {
                Some("session cancelled by host")
            } else if usage.exceeded {
                Some("session payload limit reached")
            } else {
                None
            }
        })
    }

    pub(crate) fn current() -> Option<Self> {
        ACTIVE.with_borrow(|a| a.as_ref().map(|(budget, _)| budget.clone()))
    }

    /// Why [`PayloadBudget::reserve`] refused.
    pub(crate) fn refusal(&self) -> crate::NetError {
        let usage = self.0.lock().unwrap();
        if usage.exceeded || usage.cancelled {
            crate::NetError::TooLarge(usage.used as u64)
        } else {
            crate::NetError::Blocked(format!(
                "limit: one step may load {} MiB",
                usage.command.0 >> 20
            ))
        }
    }

    /// Counts `bytes` that did not come from the network: only the session's limit applies.
    pub fn reserve_local(&self, bytes: usize) -> bool {
        self.take(bytes, true)
    }

    pub(crate) fn delivered(&self, bytes: usize) {
        ACTIVE.with_borrow_mut(|a| {
            if let Some((owner, paid)) = a
                && Arc::ptr_eq(&owner.0, &self.0)
            {
                *paid += bytes;
            }
        });
    }
}

pub(crate) fn admit_chunk(bytes: usize) -> Result<(), crate::NetError> {
    ACTIVE.with_borrow_mut(|a| {
        if let Some((budget, paid)) = a {
            if !budget.reserve(bytes) {
                return Err(budget.refusal());
            }
            *paid += bytes;
        }
        Ok(())
    })
}

#[test]
fn nested_sessions_keep_failed_transfer_costs_separate() {
    let outer = PayloadBudget::new(5);
    let inner = PayloadBudget::new(2);
    let (_, paid) = outer.scope(|| {
        admit_chunk(2).unwrap();
        let (_, paid) = inner.scope(|| {
            admit_chunk(2).unwrap();
            assert!(admit_chunk(1).is_err());
        });
        assert_eq!(paid, 2);
        admit_chunk(3).unwrap();
    });
    assert_eq!(paid, 5);
    assert_eq!(inner.used(), 2);
    assert!(inner.exceeded());
    assert!(!outer.exceeded());
    assert!(admit_chunk(10).is_ok());
}

#[test]
fn only_one_producer_gets_the_last_byte() {
    let budget = PayloadBudget::new(1);
    let barrier = std::sync::Barrier::new(2);
    std::thread::scope(|s| {
        let worker = s.spawn(|| {
            barrier.wait();
            budget.reserve(1)
        });
        barrier.wait();
        let http = budget.scope(|| admit_chunk(1)).0.is_ok();
        assert_ne!(http, worker.join().unwrap());
    });
    assert_eq!(budget.used(), 1);
    assert!(budget.exceeded());
}

#[test]
fn one_command_does_not_spend_the_session() {
    let budget = PayloadBudget::new(100);
    budget.begin_command(10);
    assert!(budget.reserve(8));
    assert!(!budget.reserve(3), "past the command's part");
    assert!(!budget.stopped());
    assert!(matches!(
        budget.scope(|| admit_chunk(3)).0,
        Err(crate::NetError::Blocked(_))
    ));
    budget.begin_command(10);
    assert!(budget.reserve(10));
    assert_eq!(budget.used(), 18);
    // The session's own limit still ends it.
    budget.begin_command(1000);
    assert!(!budget.reserve(90));
    assert!(budget.stopped());
}

#[test]
#[allow(clippy::disallowed_methods)]
fn a_person_who_decides_costs_no_time() {
    let wait = Duration::from_millis(60);
    with_deadline(Instant::now() + Duration::from_millis(40), || {
        let left = off_the_clock(Duration::from_secs(5), || {
            std::thread::sleep(wait);
            command_remaining()
        });
        assert!(left.is_some_and(|l| l > Duration::from_secs(1)));
        assert!(command_remaining().is_some_and(|l| !l.is_zero()));
        assert!(take_held() >= wait);
        assert_eq!(take_held(), Duration::ZERO);
        // A question inside another counts once.
        let began = Instant::now();
        off_the_clock(Duration::from_secs(5), || {
            off_the_clock(Duration::from_secs(5), || std::thread::sleep(wait));
        });
        assert!(take_held() <= began.elapsed());
    });
    assert_eq!(command_remaining(), None);
}
