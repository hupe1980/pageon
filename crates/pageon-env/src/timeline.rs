//! Answers given back as late, on the page's clock, as they came when they were recorded.

use crate::{Arrivals, Begun, Exchange, NetError, Response};

/// Begun exchanges on their way to the page.
#[derive(Debug, Default)]
pub(crate) struct Timeline {
    /// Tickets rise, so they order exchanges due together as they were begun.
    due: Vec<Due>,
    /// The millisecond the page is in, and how often it has looked for answers there.
    now: u64,
    looks: u32,
}

#[derive(Debug)]
struct Due {
    ms: u64,
    look: u32,
    ticket: u64,
    answer: Result<Response, NetError>,
}

impl Timeline {
    /// What beginning `ex` at `now_ms` gives: its answer if it was recorded at once, a ticket
    /// otherwise. One that had no answer when the recording ended gets none.
    pub(crate) fn begin(&mut self, ex: &Exchange, now_ms: u64) -> Begun {
        if ex.pending() {
            return Begun::Ticket(crate::next_ticket());
        }
        let Some(ms) = ex.ms else {
            return Begun::Done(ex.response());
        };
        let ticket = crate::next_ticket();
        self.due.push(Due {
            ms: now_ms.saturating_add(ms),
            look: ex.poll,
            ticket,
            answer: ex.response(),
        });
        Begun::Ticket(ticket)
    }

    /// When the next answer is due.
    pub(crate) fn next_ms(&self) -> Option<u64> {
        self.due.iter().map(|d| d.ms).min()
    }

    /// The page looks for answers at `now_ms`.
    pub(crate) fn look(&mut self, now_ms: u64) {
        if self.now != now_ms {
            (self.now, self.looks) = (now_ms, 0);
        }
        self.looks = self.looks.saturating_add(1);
    }

    /// The look at which an answer comes at `ms`: 0 when the clock moved on to it.
    pub(crate) fn at(&mut self, ms: u64) -> u32 {
        if self.now != ms {
            (self.now, self.looks) = (ms, 0);
        }
        self.looks
    }

    pub(crate) fn arrivals(&mut self, now_ms: u64, wait_ms: u64) -> Arrivals {
        self.look(now_ms);
        self.due(now_ms, wait_ms)
    }

    /// The answers due by this look; else those due next within `wait_ms`, the page's clock
    /// moving on to them.
    pub(crate) fn due(&mut self, now_ms: u64, wait_ms: u64) -> Arrivals {
        self.due.sort_by_key(|d| (d.ms, d.look, d.ticket));
        let mut until = now_ms;
        let mut n = self
            .due
            .partition_point(|d| (d.ms, d.look) <= (now_ms, self.looks));
        if n == 0 && wait_ms > 0 {
            // One seen by a later look in the last millisecond came after the wait.
            let end = now_ms.saturating_add(wait_ms);
            let first = self.due.first().map(|d| (d.ms, d.look));
            let Some(first) = first.filter(|&(ms, look)| ms < end || ms == end && look == 0) else {
                return Arrivals {
                    answers: Vec::new(),
                    waited_ms: if self.due.is_empty() { 0 } else { wait_ms },
                };
            };
            until = first.0;
            self.at(until);
            n = self.due.partition_point(|d| (d.ms, d.look) <= first);
        }
        Arrivals {
            answers: self.due.drain(..n).map(|d| (d.ticket, d.answer)).collect(),
            waited_ms: until - now_ms,
        }
    }

    /// Nothing is on its way any more.
    pub(crate) fn clear(&mut self) {
        self.due.clear();
    }
}
