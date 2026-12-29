//! The history of a tab: one list of steps for its document and all frames in it (HTML
//! "session history"). A step says for each of them which entry it shows.

use pageon_js::{HistoryAt, Place};
use std::collections::BTreeMap;
use std::rc::Rc;

/// The most steps a tab keeps (Chrome's figure); the oldest go first.
pub(crate) const MAX_STEPS: usize = 50;

/// How a load changes the history.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Enter {
    /// The first document of a frame: no step.
    First,
    /// A step; the one before is skipped by the agent's `back` unless there was a user
    /// activation.
    Push {
        /// Someone clicked or typed.
        activated: bool,
    },
    Replace,
    /// The entry stays: a reload, or a move that made it the current one already.
    Keep,
}

/// What a document of the tab shows in a step, and the frames in it.
#[derive(Debug, Clone)]
pub(crate) struct Node {
    pub(crate) place: Rc<Place>,
    /// The viewport scroll when the entry was left.
    pub(crate) scroll: (f64, f64),
    /// The address the `<iframe>` named when the frame was made.
    pub(crate) named: Rc<str>,
    /// The frames, by the order in which the document made them.
    frames: BTreeMap<u32, Node>,
}

impl Node {
    fn new(place: Rc<Place>, named: Rc<str>) -> Self {
        Self {
            place,
            scroll: (0.0, 0.0),
            named,
            frames: BTreeMap::new(),
        }
    }

    pub(crate) fn at(&self, way: &[u32]) -> Option<&Self> {
        way.iter().try_fold(self, |n, k| n.frames.get(k))
    }

    fn at_mut(&mut self, way: &[u32]) -> Option<&mut Self> {
        way.iter().try_fold(self, |n, k| n.frames.get_mut(k))
    }

    fn each(&mut self, f: &mut impl FnMut(&mut Self)) {
        f(self);
        for n in self.frames.values_mut() {
            n.each(f);
        }
    }

    fn same(&self, other: &Self) -> bool {
        self.place.id == other.place.id
            && self.frames.len() == other.frames.len()
            && self
                .frames
                .iter()
                .zip(&other.frames)
                .all(|((a, x), (b, y))| a == b && x.same(y))
    }

    /// Takes over the frames that `now` has and this step does not know: they stay as they are.
    fn fill(&mut self, now: &Self) {
        if self.place.doc != now.place.doc {
            return;
        }
        for (k, n) in &now.frames {
            match self.frames.get_mut(k) {
                Some(own) => own.fill(n),
                None => {
                    self.frames.insert(*k, n.clone());
                }
            }
        }
    }

    fn differs(&self, to: &Self, way: &mut Vec<u32>, out: &mut Vec<Change>) {
        let load = self.place.doc != to.place.doc;
        if self.place.id != to.place.id {
            out.push(Change {
                way: way.clone(),
                load,
            });
        }
        if load {
            return;
        }
        for (k, n) in &self.frames {
            if let Some(to) = to.frames.get(k) {
                way.push(*k);
                n.differs(to, way, out);
                way.pop();
            }
        }
    }
}

/// A document that shows another entry in another step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Change {
    /// The way to the frame; empty for the tab's document.
    pub(crate) way: Vec<u32>,
    /// It is an entry of another document.
    pub(crate) load: bool,
}

/// A step of the history.
#[derive(Debug, Clone)]
pub(crate) struct Step {
    pub(crate) root: Node,
    /// The page went on from here without a user activation: the agent's `back` and `forward`
    /// skip it (Chrome's history-manipulation intervention).
    pub(crate) skippable: bool,
}

/// The steps of a tab, and the current one. Never empty.
#[derive(Debug, Clone)]
pub(crate) struct Steps {
    pub(crate) all: Vec<Step>,
    pub(crate) index: usize,
}

impl Default for Steps {
    fn default() -> Self {
        Self::new(String::new())
    }
}

impl Steps {
    /// The history of a tab that opens `url`.
    pub(crate) fn new(url: String) -> Self {
        let place = Rc::new(Place::new(url, 1, 0));
        Self {
            all: vec![Step {
                root: Node::new(place, "".into()),
                skippable: false,
            }],
            index: 0,
        }
    }

    /// What the document at the end of `way` shows now.
    pub(crate) fn node(&self, way: &[u32]) -> Option<&Node> {
        self.all[self.index].root.at(way)
    }

    /// What the tab's document shows now.
    pub(crate) fn root(&self) -> &Node {
        &self.all[self.index].root
    }

    /// The history once the document at the end of `way` is replaced by the one numbered `doc`,
    /// at `url`.
    pub(crate) fn next(&self, way: &[u32], mode: Enter, doc: u64, url: &str, named: &str) -> Self {
        let mut s = self.clone();
        let mut place = Place::new(url.to_string(), doc, 0);
        let before = self.node(way).cloned();
        match (mode, before) {
            (Enter::Keep, Some(before)) => s.renumber(before.place.doc, doc),
            (Enter::Push { activated }, Some(before)) => {
                let node = Node::new(Rc::new(place), before.named);
                s.push(way, node, activated);
            }
            (Enter::Replace, Some(before)) => {
                if crate::frames::origin_of(&before.place.url) == crate::frames::origin_of(url) {
                    place.key.clone_from(&before.place.key);
                }
                let node = Node::new(Rc::new(place), before.named);
                s.each(&before.place.id, |n| *n = node.clone());
                s.tidy();
            }
            _ => {
                s.remove(way);
                let node = Node::new(Rc::new(place), named.into());
                if let Some((k, around)) = way.split_last()
                    && let Some(n) = s.all[s.index].root.at_mut(around)
                {
                    n.frames.insert(*k, node);
                }
            }
        }
        s
    }

    /// A step in which the document at the end of `way` shows `node`.
    fn push(&mut self, way: &[u32], node: Node, activated: bool) {
        let left = &mut self.all[self.index];
        let mut step = Step {
            root: left.root.clone(),
            skippable: false,
        };
        left.skippable |= !activated;
        if let Some(n) = step.root.at_mut(way) {
            *n = node;
        }
        self.all.truncate(self.index + 1);
        self.all.push(step);
        // Steps that a page made by itself go first, so that one which floods the history cannot
        // bury the agent's way back.
        let last = self.all.len() - 1;
        if self.all.len() > MAX_STEPS {
            let i = self.all[..last].iter().position(|s| s.skippable);
            self.all.remove(i.unwrap_or(0));
        }
        self.index = self.all.len() - 1;
    }

    /// The document at the end of `way` made an entry in place, scrolled to `scroll` before.
    pub(crate) fn push_within(
        &mut self,
        way: &[u32],
        place: Rc<Place>,
        scroll: (f64, f64),
        activated: bool,
    ) {
        let Some(mut node) = self.node(way).cloned() else {
            return;
        };
        self.scrolled(way, scroll);
        node.place = place;
        node.scroll = (0.0, 0.0);
        self.push(way, node, activated);
    }

    /// The entry of the document at the end of `way` is another one now. Its address before.
    pub(crate) fn replace_within(&mut self, way: &[u32], place: &Rc<Place>) -> Option<String> {
        let before = self.node(way)?.place.clone();
        self.each(&before.id, |n| n.place = place.clone());
        Some(before.url.clone())
    }

    /// The document at the end of `way` came from `url` in the end.
    pub(crate) fn landed(&mut self, way: &[u32], url: &str) {
        if let Some(id) = self.node(way).map(|n| n.place.id.clone()) {
            self.each(&id, |n| Rc::make_mut(&mut n.place).url = url.to_string());
        }
    }

    /// Where the document at the end of `way` is scrolled, as it leaves its entry.
    pub(crate) fn scrolled(&mut self, way: &[u32], to: (f64, f64)) {
        if let Some(id) = self.node(way).map(|n| n.place.id.clone()) {
            self.each(&id, |n| n.scroll = to);
        }
    }

    /// The state for `navigation` of the entry that the document at the end of `way` shows.
    pub(crate) fn share(&mut self, way: &[u32], state: &pageon_js::State) {
        if let Some(id) = self.node(way).map(|n| n.place.id.clone()) {
            self.each(&id, |n| {
                Rc::make_mut(&mut n.place).shared = Some(state.clone());
            });
        }
    }

    /// Changes the entry `id` in every step that has it.
    fn each(&mut self, id: &str, mut f: impl FnMut(&mut Node)) {
        for s in &mut self.all {
            s.root.each(&mut |n| {
                if n.place.id == id {
                    f(n);
                }
            });
        }
    }

    /// All entries of the document `from` are entries of `to`, which was loaded in its place.
    fn renumber(&mut self, from: u64, to: u64) {
        for s in &mut self.all {
            s.root.each(&mut |n| {
                if n.place.doc == from {
                    Rc::make_mut(&mut n.place).doc = to;
                }
            });
        }
    }

    /// The step `root` as far as the documents around the end of `way` are those of now.
    fn around<'a>(&self, root: &'a Node, way: &[u32]) -> Option<&'a Node> {
        let (mut n, mut now) = (root, self.root());
        for k in way {
            if n.place.doc != now.place.doc {
                return None;
            }
            n = n.frames.get(k)?;
            now = now.frames.get(k)?;
        }
        Some(n)
    }

    /// Forgets the frame at the end of `way`, and steps in which only it moved.
    pub(crate) fn remove(&mut self, way: &[u32]) {
        let Some((k, around)) = way.split_last() else {
            return;
        };
        let Some(doc) = self.node(around).map(|n| n.place.doc) else {
            return;
        };
        for s in &mut self.all {
            s.root.each(&mut |n| {
                if n.place.doc == doc {
                    n.frames.remove(k);
                }
            });
        }
        self.tidy();
    }

    /// Joins steps next to each other that show the same.
    fn tidy(&mut self) {
        let mut i = 1;
        while i < self.all.len() {
            if self.all[i - 1].root.same(&self.all[i].root) {
                self.all.remove(i - 1);
                if self.index >= i {
                    self.index -= 1;
                }
            } else {
                i += 1;
            }
        }
    }

    /// What the document at the end of `way` may know: its own entries, and how many steps the
    /// tab has.
    pub(crate) fn at(&self, way: &[u32]) -> Option<HistoryAt> {
        let mut at = HistoryAt {
            places: Vec::new(),
            index: 0,
            step: self.index,
            steps: self.all.len(),
        };
        self.node(way)?;
        for (i, s) in self.all.iter().enumerate() {
            let Some(n) = self.around(&s.root, way) else {
                continue;
            };
            if at.places.last().is_none_or(|p| p.id != n.place.id) {
                at.places.push(n.place.clone());
            }
            if i == self.index {
                at.index = at.places.len() - 1;
            }
        }
        Some(at)
    }

    /// The step next to the current one in which the document at the end of `way` shows the
    /// entry `id`.
    pub(crate) fn step_of(&self, way: &[u32], id: &str) -> Option<usize> {
        let shows = |s: &Step| self.around(&s.root, way).is_some_and(|n| n.place.id == id);
        let steps = self.all.iter().enumerate().filter(|(_, s)| shows(s));
        steps.map(|(i, _)| i).min_by_key(|i| i.abs_diff(self.index))
    }

    /// The documents that show another entry in step `i`, outer ones first.
    pub(crate) fn changes(&self, i: usize) -> Vec<Change> {
        let mut out = Vec::new();
        self.root()
            .differs(&self.all[i].root, &mut Vec::new(), &mut out);
        out
    }

    /// Makes step `i` the current one.
    pub(crate) fn go(&mut self, i: usize) {
        let now = self.root().clone();
        self.all[i].root.fill(&now);
        self.index = i;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const USER: Enter = Enter::Push { activated: true };

    /// A page with two frames, the first of which moved twice and the second once in between.
    fn moved() -> Steps {
        Steps::new("https://a.test/".into())
            .next(&[0], Enter::First, 10, "https://a.test/f", "f")
            .next(&[1], Enter::First, 11, "https://b.test/g", "g")
            .next(&[0], USER, 12, "https://a.test/f2", "f")
            .next(&[1], USER, 13, "https://b.test/g2", "g")
            .next(&[0], USER, 14, "https://a.test/f3", "f")
    }

    fn urls(s: &Steps, way: &[u32]) -> Vec<String> {
        let at = s.at(way).map(|a| a.places).unwrap_or_default();
        at.iter().map(|p| p.url.clone()).collect()
    }

    #[test]
    fn a_frame_knows_its_own_entries() {
        let s = moved();
        assert_eq!(s.all.len(), 4);
        assert_eq!(urls(&s, &[]), ["https://a.test/"]);
        assert_eq!(
            urls(&s, &[0]),
            ["https://a.test/f", "https://a.test/f2", "https://a.test/f3"]
        );
        assert_eq!(urls(&s, &[1]), ["https://b.test/g", "https://b.test/g2"]);
        let at = s.at(&[1]).map(|a| (a.index, a.step, a.steps));
        assert_eq!(at, Some((1, 3, 4)));
    }

    #[test]
    fn a_step_changes_what_differs() {
        let mut s = moved();
        let only = |way: &[u32]| {
            vec![Change {
                way: way.to_vec(),
                load: true,
            }]
        };
        assert_eq!(s.changes(2), only(&[0]));
        s.go(2);
        assert_eq!(s.changes(1), only(&[1]));
        assert_eq!(s.changes(0).len(), 2);
        // The page itself is left: nothing else counts.
        let mut s = s.next(&[], USER, 2, "https://c.test/", "");
        assert_eq!(s.all.len(), 4);
        assert_eq!(s.changes(2), only(&[]));
        assert_eq!(urls(&s, &[]).len(), 2);
        s.go(2);
        // Loaded again, it has its entries again, and its frames are known.
        let s = s.next(&[], Enter::Keep, 3, "https://a.test/", "");
        assert_eq!(s.changes(1), only(&[1]));
        assert_eq!(urls(&s, &[0]).len(), 2);
    }

    #[test]
    fn steps_of_a_frame_that_is_gone_go() {
        let mut s = moved();
        s.remove(&[0]);
        assert_eq!((s.all.len(), s.index), (2, 1));
        assert_eq!(s.changes(0).len(), 1);
        assert!(s.at(&[0]).is_none());
    }

    #[test]
    fn a_frame_that_came_later_stays() {
        let s = Steps::new("https://a.test/".into());
        let mut s = {
            let mut t = s.clone();
            let place = Rc::new(Place::new("https://a.test/#x".into(), 1, 1));
            t.push_within(&[], place, (0.0, 0.0), true);
            t
        }
        .next(&[0], Enter::First, 10, "https://a.test/f", "f");
        let to = s.changes(0);
        assert_eq!(to.len(), 1);
        assert!(!to[0].load);
        s.go(0);
        assert!(s.node(&[0]).is_some());
    }

    #[test]
    fn a_flood_of_steps_goes_before_the_way_back() {
        let mut s = Steps::new("https://a.test/".into()).next(&[], USER, 2, "https://b.test/", "");
        for n in 0..200 {
            let by_itself = Enter::Push { activated: false };
            s = s.next(&[], by_itself, 3 + n, "https://b.test/x", "");
        }
        assert_eq!(s.all.len(), MAX_STEPS);
        assert_eq!(s.all[0].root.place.url, "https://a.test/");
        assert!(!s.all[0].skippable && s.all[1].skippable);
    }
}
