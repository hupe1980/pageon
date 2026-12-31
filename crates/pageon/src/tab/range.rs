//! Sets a slider, a number or a divider that the page made itself: with the keys a person uses,
//! reading the value the page states after each. The value is never written.

use pageon_dom::NodeId;
use pageon_env::Env;
use pageon_js::{Engine, StatedRange};

/// Most keys pressed for one value.
const MAX_KEYS: usize = 300;
/// How long a page that changes its value later gets, on its own clock.
const LATER_MS: u64 = 50;

/// A widget being set.
struct Dial<'a> {
    engine: &'a mut Engine,
    env: &'a dyn Env,
    realm: usize,
    node: NodeId,
    now: f64,
    left: usize,
}

impl Dial<'_> {
    /// Presses `key`; `false`: the value stayed.
    fn press(&mut self, key: &str) -> bool {
        if self.left == 0 {
            return false;
        }
        self.left -= 1;
        self.engine.press(self.realm, key);
        if self.read() {
            return true;
        }
        self.engine.wait(LATER_MS, self.env);
        self.read()
    }

    /// Reads the value; `false`: it is as before, or the widget is gone.
    fn read(&mut self) -> bool {
        let now = self.engine.stated_range(self.realm, self.node);
        let Some(now) = now.map(|r| r.now) else {
            self.left = 0;
            return false;
        };
        let moved = !same(now, self.now);
        self.now = now;
        moved
    }
}

fn same(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 * a.abs().max(b.abs()).max(1.0)
}

/// Brings `node` to `asked`. What there is to say when it ends elsewhere; `Err`: it does not
/// react to keys.
pub(super) fn set(
    engine: &mut Engine,
    env: &dyn Env,
    (realm, node): (usize, NodeId),
    range: StatedRange,
    asked: f64,
) -> Result<Option<String>, ()> {
    let least = range.min.unwrap_or(f64::NEG_INFINITY);
    let most = range.max.unwrap_or(f64::INFINITY);
    let target = asked.min(most).max(least);
    if !engine.focus(realm, node) {
        return Err(());
    }
    let mut dial = Dial {
        engine,
        env,
        realm,
        node,
        now: range.now,
        left: MAX_KEYS,
    };
    if !same(dial.now, target) {
        turn(&mut dial, &range, target)?;
    }
    let now = dial.now;
    Ok(if same(now, asked) {
        None
    } else if same(now, most) && asked > most {
        Some(format!("it is at {now}, its most"))
    } else if same(now, least) && asked < least {
        Some(format!("it is at {now}, its least"))
    } else {
        Some(format!("it is at {now}, the nearest to {asked} by keys"))
    })
}

fn turn(dial: &mut Dial<'_>, range: &StatedRange, target: f64) -> Result<(), ()> {
    let off = |v: f64| (v - target).abs();
    // An end is one key away, when the page knows the key.
    for (end, key) in [(range.min, "Home"), (range.max, "End")] {
        if end.is_some_and(|end| same(end, target)) && dial.press(key) && same(dial.now, target) {
            return Ok(());
        }
    }
    let (sideways, upright) = (["ArrowRight", "ArrowLeft"], ["ArrowUp", "ArrowDown"]);
    let axes = if range.sideways {
        [sideways, upright]
    } else {
        [upright, sideways]
    };
    let from = dial.now;
    let wanted = |from: f64| usize::from(target < from);
    let Some(mut keys) = axes.into_iter().find(|keys| dial.press(keys[wanted(from)])) else {
        return Err(());
    };
    let step = (dial.now - from).abs();
    // It runs the other way, as from right to left.
    if (dial.now > from) != (target > from) {
        keys.reverse();
    }
    // In larger steps, as long as they do not pass the value.
    if off(dial.now) > 10.0 * step {
        let mut large = 10.0 * step;
        while off(dial.now) >= large {
            let from = dial.now;
            let key = ["PageUp", "PageDown"][wanted(from)];
            if !dial.press(key) || off(dial.now) >= off(from) {
                break;
            }
            large = (dial.now - from).abs();
        }
    }
    while !same(dial.now, target) {
        let from = dial.now;
        let way = wanted(from);
        if !dial.press(keys[way]) {
            break;
        }
        let passed = (dial.now > target) != (from > target);
        if off(dial.now) > off(from) {
            dial.press(keys[1 - way]);
            break;
        }
        if passed {
            break;
        }
    }
    Ok(())
}
