//! Per-host pacing: when the next request to a host may start, and when a host is given up.
//! Times are milliseconds on a clock the caller supplies, so the rules are tested without
//! waiting.

/// The least delay between page requests to a public host.
pub const FLOOR_MS: u64 = 500;
/// A `Crawl-delay` above this stops the host (the site asks for less than a crawl can use).
pub const MAX_CRAWL_DELAY_MS: u64 = 30_000;
/// The longest a crawl waits on `Retry-After`; a longer request stops the host.
pub const MAX_RETRY_AFTER_MS: u64 = 600_000;
/// The longest delay back-off reaches.
pub const MAX_BACKOFF_MS: u64 = 60_000;
/// Consecutive failures that stop a host.
pub const MAX_FAILURES: u32 = 5;
/// `402 Payment Required` answers that stop a host.
pub const MAX_PAYMENTS: u32 = 3;

/// How a request to the host ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// A response the crawl can use (any status but those below).
    Ok,
    /// `429` or `503`: slow down, after `Retry-After` seconds when given.
    Busy(Option<u64>),
    /// Another `5xx`, or no response.
    Failed,
    /// `402 Payment Required`.
    Payment,
    /// A bot challenge.
    Challenge,
}

/// One host's pacing state.
#[derive(Debug, Clone)]
pub struct Host {
    next_at: u64,
    delay: u64,
    floor: u64,
    failures: u32,
    payments: u32,
    stopped: Option<String>,
}

impl Host {
    /// A host's pacing: `local` (loopback or private) hosts have no floor besides the site's
    /// `Crawl-delay` (seconds).
    pub fn new(local: bool, crawl_delay: Option<f64>) -> Self {
        let asked = crawl_delay
            .filter(|d| d.is_finite() && *d > 0.0)
            .map(|d| (d * 1000.0).min(u64::MAX as f64) as u64);
        let floor = asked
            .unwrap_or(0)
            .max(if local { 0 } else { FLOOR_MS })
            .min(MAX_CRAWL_DELAY_MS);
        Self {
            next_at: 0,
            delay: floor,
            floor,
            failures: 0,
            payments: 0,
            stopped: asked.filter(|&a| a > MAX_CRAWL_DELAY_MS).map(|a| {
                format!(
                    "robots.txt asks for {} s between requests (a crawl waits at most {} s)",
                    a / 1000,
                    MAX_CRAWL_DELAY_MS / 1000
                )
            }),
        }
    }

    /// Milliseconds to wait at `now` before the next request.
    pub fn wait(&self, now: u64) -> u64 {
        self.next_at.saturating_sub(now)
    }

    /// The current delay between requests (ms).
    pub fn delay(&self) -> u64 {
        self.delay
    }

    /// Why the host was given up, if it was.
    pub fn stopped(&self) -> Option<&str> {
        self.stopped.as_deref()
    }

    /// Records a request that ended at `now` after `latency` ms.
    pub fn record(&mut self, now: u64, latency: u64, answer: Answer) {
        match answer {
            Answer::Ok => {
                self.failures = 0;
                self.delay = self
                    .floor
                    .max(latency.saturating_mul(2).min(MAX_BACKOFF_MS));
            }
            Answer::Busy(Some(s)) if s.saturating_mul(1000) > MAX_RETRY_AFTER_MS => {
                self.stopped = Some(format!(
                    "the site asked to wait {s} s (a crawl waits at most {} s)",
                    MAX_RETRY_AFTER_MS / 1000
                ));
            }
            Answer::Busy(Some(s)) => {
                self.failures += 1;
                self.delay = self.delay.max(s * 1000);
            }
            Answer::Busy(None) | Answer::Failed => {
                self.failures += 1;
                self.delay = (self.delay.max(FLOOR_MS) * 2).min(MAX_BACKOFF_MS);
            }
            Answer::Payment => {
                self.payments += 1;
                if self.payments >= MAX_PAYMENTS {
                    self.stopped = Some(format!("{MAX_PAYMENTS} pages asked for payment (402)"));
                }
            }
            Answer::Challenge => {
                self.stopped = Some("the site answered with a bot challenge".into());
            }
        }
        if self.failures >= MAX_FAILURES && self.stopped.is_none() {
            self.stopped = Some(format!("{MAX_FAILURES} requests in a row failed"));
        }
        self.next_at = now + self.delay;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_hosts_wait_at_least_the_floor_and_scale_with_latency() {
        let mut h = Host::new(false, None);
        assert_eq!(h.wait(0), 0, "the first request starts at once");
        h.record(1_000, 10, Answer::Ok);
        assert_eq!(h.wait(1_000), FLOOR_MS);
        assert_eq!(h.wait(1_400), 100);
        h.record(2_000, 800, Answer::Ok);
        assert_eq!(h.wait(2_000), 1_600, "twice the latency");
        h.record(3_000, 120_000, Answer::Ok);
        assert_eq!(h.delay(), MAX_BACKOFF_MS, "latency scaling is capped");
    }

    #[test]
    fn local_hosts_have_no_floor_but_keep_crawl_delay() {
        let mut h = Host::new(true, None);
        h.record(0, 0, Answer::Ok);
        assert_eq!(h.wait(0), 0);
        let mut h = Host::new(true, Some(0.2));
        h.record(0, 0, Answer::Ok);
        assert_eq!(h.wait(0), 200);
        let mut h = Host::new(false, Some(2.5));
        h.record(0, 0, Answer::Ok);
        assert_eq!(h.wait(0), 2_500);
        assert!(Host::new(false, Some(30.0)).stopped().is_none());
        assert!(Host::new(false, Some(31.0)).stopped().is_some());
        assert!(Host::new(false, Some(f64::NAN)).stopped().is_none());
    }

    #[test]
    fn back_off_retry_after_and_stops() {
        let mut h = Host::new(false, None);
        h.record(0, 0, Answer::Busy(Some(120)));
        assert_eq!(h.wait(0), 120_000, "Retry-After is honoured");
        h.record(0, 0, Answer::Ok);
        assert_eq!(h.wait(0), FLOOR_MS, "success resets the delay");
        h.record(0, 0, Answer::Busy(Some(601)));
        assert!(
            h.stopped().is_some(),
            "longer than 10 minutes stops the host"
        );

        let mut h = Host::new(false, None);
        let mut waits = Vec::new();
        for _ in 0..4 {
            h.record(0, 0, Answer::Failed);
            waits.push(h.wait(0));
        }
        assert_eq!(waits, [1_000, 2_000, 4_000, 8_000], "doubling");
        assert!(h.stopped().is_none());
        h.record(0, 0, Answer::Busy(None));
        assert!(
            h.stopped().is_some(),
            "five failures in a row stop the host"
        );

        let mut h = Host::new(false, None);
        for _ in 0..10 {
            h.record(0, 0, Answer::Failed);
            h.record(0, 0, Answer::Ok);
        }
        assert!(h.stopped().is_none(), "only consecutive failures count");
        let mut h = Host::new(false, None);
        for _ in 0..8 {
            h.record(0, 0, Answer::Failed);
            h.failures = 0;
        }
        assert_eq!(h.delay(), MAX_BACKOFF_MS, "doubling is capped");

        let mut h = Host::new(false, None);
        h.record(0, 0, Answer::Payment);
        h.record(0, 0, Answer::Payment);
        assert!(h.stopped().is_none());
        h.record(0, 0, Answer::Payment);
        assert!(h.stopped().is_some());
        let mut h = Host::new(false, None);
        h.record(0, 0, Answer::Challenge);
        assert!(h.stopped().is_some());
    }
}
