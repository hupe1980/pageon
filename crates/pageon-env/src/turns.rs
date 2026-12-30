//! Whether a page may run its next task: not when the time of the command is up.
//!
//! The answer depends on how fast the machine is, so a step keeps which questions were
//! answered with no, and a replay answers the same ones so, however long it takes.

use std::cell::RefCell;

/// The questions of a step answered with no: `(first, how many in a row)`, counted from 1.
pub type Stops = Vec<(u64, u64)>;

#[derive(Default)]
struct Turns {
    asked: u64,
    stops: Stops,
    /// The answers of a recording; without them, the time decides.
    replay: Option<Stops>,
    /// The same, for the step that begins next.
    next: Option<Stops>,
}

thread_local! {
    static TURNS: RefCell<Turns> = RefCell::default();
}

/// Whether the next task may run. Asked before each.
pub fn go_on() -> bool {
    TURNS.with_borrow_mut(|t| {
        t.asked += 1;
        let n = t.asked;
        let stop = match &t.replay {
            Some(stops) => stops
                .iter()
                .any(|(from, count)| (*from..from + count).contains(&n)),
            None => crate::command_remaining().is_some_and(|left| left.is_zero()),
        };
        if stop {
            match t.stops.last_mut() {
                Some((from, count)) if *from + *count == n => *count += 1,
                _ => t.stops.push((n, 1)),
            }
        }
        !stop
    })
}

/// The answers for the step that begins next, from a recording.
pub fn serve(stops: Option<Stops>) {
    TURNS.with_borrow_mut(|t| t.next = stops);
}

/// A step begins: `replay` has its answers when it is run again.
pub fn begin(replay: Option<Stops>) {
    TURNS.with_borrow_mut(|t| {
        *t = Turns {
            replay: replay.or(t.next.take()),
            ..Turns::default()
        }
    });
}

/// The questions of this step answered with no: none if the page's work was not cut.
pub fn stops() -> Stops {
    TURNS.with_borrow(|t| t.stops.clone())
}

#[test]
#[allow(clippy::disallowed_methods)]
fn a_replay_gives_the_recorded_answers() {
    begin(None);
    let now = std::time::Instant::now();
    assert!(go_on());
    crate::with_deadline(now, || {
        assert!(!go_on());
        assert!(!go_on());
    });
    assert!(go_on());
    assert_eq!(stops(), [(2, 2)]);

    // On a machine that is fast, and on one that is slow.
    for end in [now + std::time::Duration::from_secs(60), now] {
        serve(Some(vec![(2, 2)]));
        begin(None);
        crate::with_deadline(end, || {
            assert_eq!([(); 4].map(|()| go_on()), [true, false, false, true]);
        });
        assert_eq!(stops(), [(2, 2)]);
    }
    // The step after it is no replay.
    begin(None);
    assert!(stops().is_empty());
    assert!(!crate::with_deadline(now, go_on));
}
