//! The broker calls Env synchronously through wrappers, sometimes with borrowed
//! state. Keep the deadline on this stack, outside renderer-controlled requests.
use std::cell::Cell;
use std::time::{Duration, Instant};

thread_local! {
    static END: Cell<Option<Instant>> = const { Cell::new(None) };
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

use crate::realtime::WebSocketEndpoint;
use std::cell::RefCell;
use std::sync::{Arc, Mutex, MutexGuard, Weak};

/// One decoded byte allowance shared by the broker and live stream workers.
#[derive(Clone)]
pub struct PayloadBudget(Arc<Mutex<Usage>>, Arc<tokio::sync::Notify>);

struct Usage {
    limit: usize,
    used: usize,
    websocket_tcp_bytes: u64,
    websocket_uncounted: bool,
    sockets: Vec<Weak<WebSocketEndpoint>>,
    exceeded: bool,
    cancelled: bool,
}

impl Usage {
    fn websocket_tcp(&self) -> Option<u64> {
        (!self.websocket_uncounted).then_some(self.websocket_tcp_bytes)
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
                websocket_tcp_bytes: 0,
                websocket_uncounted: false,
                sockets: Vec::new(),
                exceeded: false,
                cancelled: false,
            })),
            Arc::default(),
        )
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

    /// Read admitted bytes, effective limit, WebSocket TCP bytes and stop flag
    /// under one lock so a concurrent producer cannot split the observation.
    pub fn snapshot(&self) -> (usize, usize, Option<u64>, bool) {
        let u = self.0.lock().unwrap();
        (
            u.used,
            u.limit,
            u.websocket_tcp(),
            u.exceeded || u.cancelled,
        )
    }

    /// Admitted bytes including data still waiting for a poll.
    pub fn used(&self) -> usize {
        self.0.lock().unwrap().used
    }

    /// Successful TCP reads and writes for live WebSockets in this scope,
    /// including upgrades and TLS records. Independent of the decoded limit.
    /// `None` once a WebSocket opened whose socket the client does not expose
    /// (the `chrome` profile): a partial total would understate the traffic.
    pub fn websocket_tcp_bytes(&self) -> Option<u64> {
        self.0.lock().unwrap().websocket_tcp()
    }

    #[cfg(feature = "chrome")]
    pub(crate) fn websocket_uncounted(&self) {
        self.0.lock().unwrap().websocket_uncounted = true;
    }

    pub(crate) fn count_websocket_io(&self, n: usize) {
        let mut usage = self.0.lock().unwrap();
        usage.websocket_tcp_bytes = usage.websocket_tcp_bytes.saturating_add(n as u64);
    }

    /// Admit a complete chunk or permanently stop further admissions.
    pub fn reserve(&self, bytes: usize) -> bool {
        let mut usage = self.0.lock().unwrap();
        if usage.cancelled || usage.exceeded {
            return false;
        }
        if bytes > usage.limit.saturating_sub(usage.used) {
            usage.exceeded = true;
            self.wake(usage);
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

    fn wake(&self, mut usage: MutexGuard<'_, Usage>) {
        let sockets = std::mem::take(&mut usage.sockets);
        drop(usage);
        self.1.notify_waiters();
        for socket in sockets.into_iter().filter_map(|s| s.upgrade()) {
            socket.stop();
        }
    }

    // Register before the upgrade. A concurrent stop either sees this socket
    // or wins the lock and prevents the handshake from starting.
    pub(crate) fn register_websocket(&self, socket: &Arc<WebSocketEndpoint>) -> bool {
        let mut usage = self.0.lock().unwrap();
        if usage.cancelled || usage.exceeded {
            return false;
        }
        usage.sockets.retain(|s| s.strong_count() != 0);
        usage.sockets.push(Arc::downgrade(socket));
        true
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
                return Err(crate::NetError::TooLarge(budget.used() as u64));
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
