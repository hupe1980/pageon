//! Moves through the history of a tab, and changes of it, by the page that is shown.

use pageon_js::{HistoryOp, NavRequest, Place};
use std::rc::Rc;

use crate::frames::Page;
use crate::{Document, Frame, LiveDoc};

/// Who moves the tab through its history.
#[derive(Debug, Clone, Copy)]
pub(crate) enum By<'a> {
    /// The agent: no page can stop it.
    Agent,
    /// The document at the end of a way; `heard`: it was asked with `navigate` already.
    Page { way: &'a [u32], heard: bool },
}

/// What came of a move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Went {
    /// The page did not let it happen.
    Nowhere,
    /// Who asked may not do that.
    Refused,
    /// Documents moved in place, or frames are asked for.
    There,
    /// The tab has to load the document of the step.
    Elsewhere,
}

/// A document that has another address without a load.
#[derive(Debug)]
pub(crate) struct Changed {
    pub(crate) way: Vec<u32>,
    pub(crate) from: String,
    pub(crate) to: String,
    /// By a move through the history.
    pub(crate) moved: bool,
}

/// The frame at the end of `way`.
fn frame_mut<'a>(doc: &'a mut Document, page: &Page, way: &[u32]) -> Option<&'a mut Frame> {
    let mut frames = &mut doc.frames;
    for n in 1..=way.len() {
        let here = |f: &Frame| f.context.is_some_and(|c| page.way(c) == way[..n]);
        let f = frames.iter_mut().find(|f| here(f))?;
        if n == way.len() {
            return Some(f);
        }
        frames = &mut f.document.as_deref_mut()?.frames;
    }
    None
}

impl Page {
    /// The tab's document and those in its frames, outer ones first, by the way to them.
    fn documents(&self, root: &Document) -> Vec<(Vec<u32>, Rc<LiveDoc>)> {
        fn walk(d: &Document, page: &Page, out: &mut Vec<(Vec<u32>, Rc<LiveDoc>)>) {
            if let Some(live) = &d.live {
                out.push((page.way(d.context), live.clone()));
            }
            for f in &d.frames {
                if let Some(d) = f.document.as_deref() {
                    walk(d, page, out);
                }
            }
        }
        let mut out = Vec::new();
        walk(root, self, &mut out);
        out
    }

    /// Tells the documents where they are in the tab's history.
    pub(crate) fn sync_history(&self, root: &Document) {
        let steps = self.steps.borrow();
        for (way, live) in self.documents(root) {
            if let Some(at) = steps.at(&way) {
                live.engine.borrow_mut().set_history(live.realm, at);
            }
        }
    }

    /// Applies what the documents did to the history (`pushState`, `replaceState`, fragment
    /// navigations), then the moves through it that they ask for, in order. Whether there were
    /// moves.
    pub(crate) fn apply_history(&self, root: &mut Document) -> bool {
        let mut ops = Vec::new();
        for (way, live) in self.documents(root) {
            let own = live.engine.borrow_mut().take_history(live.realm);
            ops.extend(own.into_iter().map(|(n, op)| (n, way.clone(), op)));
        }
        // A page and its frames may act in one task.
        ops.sort_by_key(|(n, ..)| *n);
        let any = !ops.is_empty();
        let mut moves = Vec::new();
        for (_, way, op) in ops {
            match op {
                HistoryOp::Push {
                    place,
                    scroll,
                    activated,
                } => {
                    let to = place.url.clone();
                    let mut steps = self.steps.borrow_mut();
                    steps.push_within(&way, place, scroll, activated);
                    drop(steps);
                    self.changed(root, &way, to, false);
                }
                HistoryOp::Replace(place) => {
                    let before = self.steps.borrow_mut().replace_within(&way, &place);
                    if before.is_some_and(|u| u != place.url) {
                        self.changed(root, &way, place.url.clone(), false);
                    }
                }
                // A change of the address does not wait; a move through the history does.
                HistoryOp::Traverse { delta, to, asked } => moves.push((way, delta, to, asked)),
            }
        }
        if any {
            self.sync_history(root);
        }
        let moved = !moves.is_empty();
        for (way, delta, to, heard) in moves {
            let i = {
                let steps = self.steps.borrow();
                match &to {
                    Some(id) => steps.step_of(&way, id),
                    None => i32::try_from(steps.index)
                        .ok()
                        .and_then(|i| usize::try_from(i.checked_add(delta)?).ok())
                        .filter(|i| *i < steps.all.len()),
                }
            };
            let Some(i) = i else { continue };
            match self.go(root, i, By::Page { way: &way, heard }) {
                Went::There | Went::Nowhere => {}
                Went::Refused => {
                    let documents = self.documents(root);
                    if let (Some(to), Some((_, live))) =
                        (to, documents.iter().find(|(w, _)| *w == way))
                    {
                        let mut e = live.engine.borrow_mut();
                        e.refuse_history(live.realm, Some(to));
                    }
                }
                Went::Elsewhere => {
                    self.leaves_for.set(Some(i));
                    break;
                }
            }
        }
        moved
    }

    /// Goes to step `i`: documents that show another entry of theirs there move in place
    /// (`popstate`), others are asked for, with their state.
    pub(crate) fn go(&self, root: &mut Document, i: usize, by: By<'_>) -> Went {
        let documents = self.documents(root);
        let live = |way: &[u32]| {
            let d = documents.iter().find(|(w, _)| w == way);
            d.map(|(_, l)| l.clone())
        };
        let changes = self.steps.borrow().changes(i);
        // A sandbox may keep a frame from moving the tab, as from sending it elsewhere.
        if let By::Page { way, .. } = by
            && !way.is_empty()
            && changes.iter().any(|c| c.way.is_empty())
            && !live(way).is_some_and(|l| l.engine.borrow().may_move_tab(l.realm))
        {
            return Went::Refused;
        }
        for c in &changes {
            let Some(live) = live(&c.way) else { continue };
            let heard = matches!(by, By::Page { way, heard: true } if way == c.way);
            let to = {
                let steps = self.steps.borrow();
                let id = steps.all[i].root.at(&c.way).map(|n| n.place.id.clone());
                let at = steps.at(&c.way);
                at.and_then(|at| at.places.iter().position(|p| Some(&p.id) == id.as_ref()))
            };
            if let Some(to) = to.filter(|_| !heard) {
                let mut e = live.engine.borrow_mut();
                if !e.may_traverse(live.realm, to, matches!(by, By::Agent)) {
                    return Went::Nowhere;
                }
            }
            let shown = crate::Scroll::of(&live.engine.borrow(), live.realm);
            let mut steps = self.steps.borrow_mut();
            steps.scrolled(&c.way, shown.viewport);
        }
        if changes.first().is_some_and(|c| c.way.is_empty() && c.load) {
            return Went::Elsewhere;
        }
        let shown: Vec<Option<Rc<Place>>> = {
            let steps = self.steps.borrow();
            let place = |way: &[u32]| steps.node(way).map(|n| n.place.clone());
            changes.iter().map(|c| place(&c.way)).collect()
        };
        self.steps.borrow_mut().go(i);
        for (c, from) in changes.iter().zip(shown) {
            let (at, node) = {
                let steps = self.steps.borrow();
                (steps.at(&c.way), steps.node(&c.way).cloned())
            };
            let (Some(at), Some(node)) = (at, node) else {
                continue;
            };
            let url = node.place.url.clone();
            if c.load {
                self.ask_for(root, &c.way, url, from);
            } else if let Some(live) = live(&c.way) {
                let mut e = live.engine.borrow_mut();
                e.restore_history(live.realm, at, node.scroll);
                drop(e);
                self.changed(root, &c.way, url, true);
            }
        }
        self.sync_history(root);
        Went::There
    }

    /// Asks for the document at `url`, an entry of the frame at the end of `way` that showed
    /// `from`, as the document around it.
    fn ask_for(&self, root: &mut Document, way: &[u32], url: String, from: Option<Rc<Place>>) {
        let around = &way[..way.len() - 1];
        let client = if around.is_empty() {
            root.client.clone()
        } else {
            frame_mut(root, self, around).and_then(|f| f.document.as_deref()?.client.clone())
        };
        let to = frame_mut(root, self, way).and_then(|f| f.context);
        if let (Some(client), Some(to)) = (client, to) {
            self.came_from
                .borrow_mut()
                .extend(from.map(|p| (way.to_vec(), p)));
            let request = NavRequest {
                reload: true,
                ..NavRequest::get(url, true)
            };
            let mut tree = self.frames.borrow_mut();
            tree.going.push(pageon_js::frames::Going {
                to,
                client,
                request,
            });
            tree.wants = true;
        }
    }

    /// Notes that the document at the end of `way` has the address `to` now.
    fn changed(&self, root: &mut Document, way: &[u32], to: String, moved: bool) {
        let from = if way.is_empty() {
            std::mem::replace(&mut root.final_url, to.clone())
        } else {
            let Some(f) = frame_mut(root, self, way) else {
                return;
            };
            if let Some(d) = f.document.as_deref_mut() {
                d.final_url.clone_from(&to);
            }
            std::mem::replace(&mut f.url, to.clone())
        };
        self.changes.borrow_mut().push(Changed {
            way: way.to_vec(),
            from,
            to,
            moved,
        });
    }
}
