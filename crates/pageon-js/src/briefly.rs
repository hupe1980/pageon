//! Messages a page shows only briefly. The page's clock runs ahead of the agent: a toast that
//! goes away after three seconds is gone when a click returns, and nobody has read it. A person
//! sees the page while its clock stands between two tasks, so that is when it is looked at.

use std::collections::HashSet;

use pageon_dom::{Dom, NodeData, NodeId};
use pageon_layout::{Layout, Visibility};

use crate::engine::Engine;

/// Shorter, no one reads it (ms of the page's time).
const SEEN_MS: f64 = 100.0;
/// Most looks for one action.
const LOOKS: usize = 4;
/// Most texts read in one look.
const MAX_TEXTS: usize = 20_000;
/// Most messages reported.
const MESSAGES: usize = 12;
/// Most characters of one.
const LENGTH: usize = 200;

/// What the page showed since an action began.
#[derive(Default)]
pub(crate) struct Watch {
    /// The texts there before, and those the page's own timers brought.
    known: HashSet<String>,
    /// Runs of new texts, in the order they appeared.
    new: Vec<Vec<String>>,
    /// [`Engine::page_changes`] at the last look.
    changes: u64,
    looks: usize,
    /// A timer of the page itself ran since the last look: what is new may be its own.
    pub(crate) others: bool,
}

impl Engine {
    /// From here on texts are watched, until [`Self::shown_briefly`].
    pub(crate) fn watch(&mut self) {
        let mut w = Watch {
            changes: self.page_changes(),
            ..Watch::default()
        };
        self.visible_texts(|t| {
            w.known.insert(t);
        });
        self.watch = Some(w);
    }

    /// The page stands still for `ms`: whether a person sees something new.
    pub(crate) fn look(&mut self, ms: f64) {
        if ms < SEEN_MS || self.watch.as_ref().is_none_or(|w| w.looks >= LOOKS) {
            return;
        }
        let changes = self.page_changes();
        let Some(mut w) = self.watch.take() else {
            return;
        };
        if changes != w.changes {
            w.changes = changes;
            w.looks += 1;
            let mut run: Vec<String> = Vec::new();
            let mut fresh = Vec::new();
            self.visible_texts(|t| {
                if w.known.contains(&t) {
                    fresh.extend((!run.is_empty()).then(|| std::mem::take(&mut run)));
                } else {
                    run.push(t);
                }
            });
            fresh.extend((!run.is_empty()).then_some(run));
            w.known.extend(fresh.iter().flatten().cloned());
            if !w.others {
                w.new.append(&mut fresh);
            }
        }
        w.others = false;
        self.watch = Some(w);
    }

    /// The messages that were visible since the action began and are not any more; ends the
    /// watch.
    pub fn shown_briefly(&mut self) -> Vec<String> {
        let Some(w) = self.watch.take().filter(|w| !w.new.is_empty()) else {
            return Vec::new();
        };
        let mut now = HashSet::new();
        self.visible_texts(|t| {
            now.insert(t);
        });
        let gone = |run: &Vec<String>| {
            let mut texts = run.iter().filter(|t| t.chars().any(char::is_alphabetic));
            let text = run.join(" ");
            // Progress, not a message; or a text that was still being written.
            let waiting = text.ends_with('…') || text.ends_with("...");
            let written = now.iter().any(|n| n.starts_with(&text));
            texts.clone().next().is_some()
                && texts.all(|t| !now.contains(t))
                && !waiting
                && !written
        };
        let mut out: Vec<String> = Vec::new();
        for run in w.new.iter().filter(|r| gone(r)) {
            let text: String = run.join(" ").chars().take(LENGTH).collect();
            if out.len() < MESSAGES && !out.contains(&text) {
                out.push(text);
            }
        }
        out
    }

    /// Every text a person sees, in document order.
    fn visible_texts(&self, mut f: impl FnMut(String)) {
        let mut left = MAX_TEXTS;
        for (_, r) in &self.realms {
            let l = r.layout();
            if let Ok(dom) = r.dom.try_borrow() {
                texts(&dom, &l, &mut left, &mut f);
            }
        }
    }
}

fn texts(dom: &Dom, l: &Layout, left: &mut usize, f: &mut impl FnMut(String)) {
    let mut open = vec![dom.root()];
    // Texts of one element follow each other.
    let mut last: Option<(NodeId, bool)> = None;
    while let Some(id) = open.pop() {
        let Some(n) = dom.get(id) else { continue };
        if let NodeData::Text(t) = &n.data {
            if t.trim().is_empty() {
                continue;
            }
            let Some(p) = dom.flat_parent(id) else {
                continue;
            };
            let seen = match last {
                Some((q, seen)) if q == p => seen,
                _ => {
                    l.visibility(p) == Visibility::Visible
                        && !l.out_of_sight(p)
                        && !l.text_unpainted(p)
                }
            };
            last = Some((p, seen));
            if seen {
                if *left == 0 {
                    return;
                }
                *left -= 1;
                f(t.split_whitespace().collect::<Vec<_>>().join(" "));
            }
            continue;
        }
        let kids: Vec<NodeId> = dom.children(id).collect();
        open.extend(kids.into_iter().rev());
        if let Some(root) = dom.shadow_root(id) {
            open.push(root);
        }
    }
}
