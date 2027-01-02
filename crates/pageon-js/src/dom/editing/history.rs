//! What was edited, so that it can be taken back (Ctrl+Z) and done again (Ctrl+Shift+Z).

use pageon_dom::{Boundary, Direction, Dom, Mutation, NodeId, Watch};

use super::{Kind, control_sel, control_value, input_event, set_control_sel, set_control_value};
use crate::cv::{Cx, R};
use crate::dom::selecting::select;

/// Most steps kept for a document.
const MAX_STEPS: usize = 100;
/// Most bytes of text kept for a document.
const MAX_BYTES: usize = 1 << 20;

/// The edits of a document, in order. Nothing of a field or an editor that holds a value of
/// the vault is in it.
#[derive(Debug, Default)]
pub(crate) struct History {
    done: Vec<Step>,
    undone: Vec<Step>,
    /// Typing that goes on where the last step left the caret belongs to that step.
    open: bool,
}

/// One edit, or typing without a break.
#[derive(Debug)]
enum Step {
    Field {
        el: NodeId,
        before: Held,
        after: Held,
    },
    Editor {
        host: NodeId,
        changes: Vec<Change>,
        before: Sel,
        after: Sel,
    },
}

/// A field's value and its selection.
pub(super) type Held = (String, u32, u32);
/// A selection in an editor.
pub(super) type Sel = (Boundary, Boundary);

/// A change to the tree of an editor.
#[derive(Debug)]
enum Change {
    Children {
        parent: NodeId,
        added: Option<NodeId>,
        removed: Option<NodeId>,
        next: Option<NodeId>,
    },
    Text {
        node: NodeId,
        old: String,
        new: String,
    },
}

impl Step {
    fn size(&self) -> usize {
        match self {
            Self::Field { before, after, .. } => before.0.len() + after.0.len(),
            Self::Editor { changes, .. } => changes
                .iter()
                .map(|c| match c {
                    Change::Text { old, new, .. } => old.len() + new.len(),
                    Change::Children { .. } => size_of::<Change>(),
                })
                .sum(),
        }
    }

    /// The field or the editor.
    fn target(&self) -> NodeId {
        match *self {
            Self::Field { el, .. } => el,
            Self::Editor { host, .. } => host,
        }
    }
}

impl History {
    /// What follows is a step of its own.
    pub(crate) fn close(&mut self) {
        self.open = false;
    }

    /// Whether there is something to take back, or to do again.
    pub(super) fn holds(&self, back: bool) -> bool {
        !if back { &self.done } else { &self.undone }.is_empty()
    }

    /// Drops what was done in this field or editor.
    pub(crate) fn forget(&mut self, target: NodeId) {
        self.done.retain(|s| s.target() != target);
        self.undone.retain(|s| s.target() != target);
        self.open = false;
    }

    fn add(&mut self, step: Step, kind: Kind) {
        self.undone.clear();
        let typed = kind.types();
        let goes_on = typed && self.open;
        self.open = typed;
        match (self.done.last_mut().filter(|_| goes_on), step) {
            (
                Some(Step::Field { el, after, .. }),
                Step::Field {
                    el: now,
                    before,
                    after: then,
                },
            ) if *el == now && *after == before => *after = then,
            (
                Some(Step::Editor {
                    host,
                    changes,
                    after,
                    ..
                }),
                Step::Editor {
                    host: now,
                    changes: more,
                    before,
                    after: then,
                },
            ) if *host == now && *after == before => {
                changes.extend(more);
                *after = then;
            }
            (_, step) => self.done.push(step),
        }
        let mut bytes: usize = self.done.iter().map(Step::size).sum();
        while self.done.len() > MAX_STEPS || bytes > MAX_BYTES {
            bytes -= self.done.remove(0).size();
        }
    }
}

/// An edit of a field is done.
pub(super) fn field(cx: &Cx<'_, '_, '_>, el: NodeId, before: Held, after: Held, kind: Kind) {
    let step = Step::Field { el, before, after };
    cx.st().edits.add(step, kind);
}

/// Logs what changes in an editor from here, unless it holds a value of the vault.
pub(super) fn watch(cx: &Cx<'_, '_, '_>, host: NodeId) -> Option<Watch> {
    let mut dom = cx.dom_quiet();
    let vault = dom.control(host).is_some_and(|c| c.from_vault);
    (!vault).then(|| dom.watch())
}

/// An edit of an editor is done.
pub(super) fn editor(
    cx: &Cx<'_, '_, '_>,
    host: NodeId,
    watch: Option<Watch>,
    before: Sel,
    after: Sel,
    kind: Kind,
) {
    let Some(watch) = watch else { return };
    let log = cx.dom_quiet().watched(watch);
    crate::dom::observers::update_observing(cx);
    let changes = log.and_then(|log| changes(&cx.dom(), log));
    let mut st = cx.st();
    match changes {
        Some(changes) => st.edits.add(
            Step::Editor {
                host,
                changes,
                before,
                after,
            },
            kind,
        ),
        // A script took the log, or changed what an edit does not.
        None => st.edits.forget(host),
    }
}

/// The log with the text after each change.
fn changes(dom: &Dom, log: Vec<Mutation>) -> Option<Vec<Change>> {
    let mut later = std::collections::HashMap::new();
    let mut out = Vec::with_capacity(log.len());
    for m in log.into_iter().rev() {
        out.push(match m {
            Mutation::ChildList {
                target,
                added,
                removed,
                next,
                ..
            } => Change::Children {
                parent: target,
                added,
                removed,
                next,
            },
            Mutation::CharacterData { target, old } => {
                let new = match later.insert(target, old.clone()) {
                    Some(new) => new,
                    None => dom.character_data(target)?.to_string(),
                };
                Change::Text {
                    node: target,
                    old,
                    new,
                }
            }
            Mutation::Attribute { .. } => return None,
        });
    }
    out.reverse();
    Some(out)
}

/// Undoes a change (`back`), or does it again. `false` when the tree is not as it left it.
fn turn(cx: &Cx<'_, '_, '_>, c: &Change, back: bool) -> R<bool> {
    match c {
        Change::Children {
            parent,
            added,
            removed,
            next,
        } => {
            let (goes, comes) = if back {
                (added, removed)
            } else {
                (removed, added)
            };
            let fits = {
                let dom = cx.dom();
                goes.is_none_or(|n| dom.parent(n) == Some(*parent))
                    && comes.is_none_or(|n| dom.get(n).is_some() && dom.parent(n).is_none())
                    && dom.get(*parent).is_some()
                    && (comes.is_none() || next.is_none_or(|n| dom.parent(n) == Some(*parent)))
            };
            if !fits {
                return Ok(false);
            }
            if let Some(n) = *goes {
                crate::dom::detach(cx, n)?;
            }
            if let Some(n) = *comes {
                crate::dom::insert(cx, *parent, n, *next)?;
            }
        }
        Change::Text { node, old, new } => {
            let (now, then) = if back { (new, old) } else { (old, new) };
            if cx.dom().character_data(*node) != Some(now.as_str()) {
                return Ok(false);
            }
            let _ = cx.dom_mut().set_text(*node, then);
        }
    }
    Ok(true)
}

/// Undoes all `changes`, or does them again; nothing when one does not fit.
fn turn_all(cx: &Cx<'_, '_, '_>, changes: &[Change], back: bool) -> R<bool> {
    let order: Vec<&Change> = if back {
        changes.iter().rev().collect()
    } else {
        changes.iter().collect()
    };
    for (i, c) in order.iter().enumerate() {
        if !turn(cx, c, back)? {
            for c in order[..i].iter().rev() {
                turn(cx, c, !back)?;
            }
            return Ok(false);
        }
    }
    Ok(true)
}

/// Takes the last step back (`back`), or does the last one taken back again, with the events
/// of a browser. Whether anything changed. A step that no longer fits, since a script changed
/// the field or the editor, is dropped with the others of it.
pub(crate) fn travel(cx: &mut Cx<'_, '_, '_>, back: bool, scripted: bool) -> R<bool> {
    cx.st().edits.open = false;
    let step = {
        let mut st = cx.st();
        let h = &mut st.edits;
        if back { h.done.pop() } else { h.undone.pop() }
    };
    let Some(step) = step else { return Ok(false) };
    let target = step.target();
    let kind = if back {
        Kind::HistoryUndo
    } else {
        Kind::HistoryRedo
    };
    if cx.dom().get(target).is_none() {
        return travel(cx, back, scripted);
    }
    let fits = match &step {
        Step::Field { el, before, after } => {
            let now = if back { after } else { before };
            control_value(cx, *el)? == now.0
        }
        Step::Editor { .. } => true,
    };
    let go = fits && (scripted || input_event(cx, target, "beforeinput", kind, None, Vec::new())?);
    if fits && !go {
        let mut st = cx.st();
        let h = &mut st.edits;
        if back { &mut h.done } else { &mut h.undone }.push(step);
        return Ok(false);
    }
    let done = go
        && cx.dom().get(target).is_some()
        && match &step {
            Step::Field { el, before, after } => {
                let (now, (value, s, e)) = if back {
                    (after, before)
                } else {
                    (before, after)
                };
                let fits = control_value(cx, *el)? == now.0;
                if fits {
                    set_control_value(cx, *el, value.clone());
                    set_control_sel(cx, *el, *s, *e, Direction::None)?;
                }
                fits
            }
            Step::Editor {
                changes,
                before,
                after,
                ..
            } => {
                let went = turn_all(cx, changes, back)?;
                let (s, e) = if back { *before } else { *after };
                let there = {
                    let dom = cx.dom();
                    dom.get(s.node).is_some() && dom.get(e.node).is_some()
                };
                if went && there {
                    select(cx, s, e);
                }
                went
            }
        };
    if !done {
        cx.st().edits.forget(target);
        return Ok(false);
    }
    {
        let mut st = cx.st();
        let h = &mut st.edits;
        if back { &mut h.undone } else { &mut h.done }.push(step);
    }
    input_event(cx, target, "input", kind, None, Vec::new())?;
    Ok(true)
}

/// The field's value and selection now.
pub(super) fn held(cx: &mut Cx<'_, '_, '_>, el: NodeId) -> R<Held> {
    let (s, e, _) = control_sel(cx, el)?;
    Ok((control_value(cx, el)?, s, e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pageon_dom::NodeData;

    #[test]
    fn the_history_is_bounded() {
        let el = Dom::new().create(NodeData::Text(String::new()));
        let step = |text: String| Step::Field {
            el,
            before: (String::new(), 0, 0),
            after: (text, 0, 0),
        };
        let mut h = History::default();
        for i in 0..MAX_STEPS + 20 {
            h.add(step(i.to_string()), Kind::InsertFromPaste);
        }
        assert_eq!(h.done.len(), MAX_STEPS);
        for (i, want) in [(0, "20"), (MAX_STEPS - 1, "119")] {
            assert!(matches!(&h.done[i], Step::Field { after, .. } if after.0 == want));
        }
        for _ in 0..3 {
            h.add(step("x".repeat(MAX_BYTES / 2)), Kind::InsertFromPaste);
        }
        assert!(h.done.iter().map(Step::size).sum::<usize>() <= MAX_BYTES);
        assert_eq!(h.done.len(), 2);
        // One that is too large alone is not kept.
        h.add(step("x".repeat(MAX_BYTES + 1)), Kind::InsertFromPaste);
        assert!(!h.holds(true));
    }
}
