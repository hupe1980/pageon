//! Nodes by `id` and `name`, and the order of nodes in a tree, without walking the document.

use std::cmp::Ordering;
use std::sync::OnceLock;

use crate::{Dom, Edge, NodeData, NodeId};

/// Past this many carriers of one value a lookup walks the tree instead of asking for each
/// one whether it is in there: it never costs more than a walk.
const MANY: usize = 32;

type Carriers = foldhash::HashMap<Box<str>, Vec<NodeId>>;

/// The nodes carrying each `id` and `name`, whether attached or not: inserting and removing
/// subtrees leaves it alone, only attributes and freed nodes change it. Built by the first
/// lookup; a copy of the document builds its own.
#[derive(Debug, Default)]
pub(crate) struct Index(OnceLock<[Carriers; 2]>);

impl Clone for Index {
    fn clone(&self) -> Self {
        Self::default()
    }
}

fn which(local: &str) -> Option<usize> {
    match local {
        "id" => Some(0),
        "name" => Some(1),
        _ => None,
    }
}

impl Index {
    /// `node`'s attribute `local` went from `old` to `new`.
    pub(crate) fn changed(
        &mut self,
        node: NodeId,
        local: &str,
        old: Option<&str>,
        new: Option<&str>,
    ) {
        let (Some(maps), Some(at)) = (self.0.get_mut(), which(local)) else {
            return;
        };
        if old == new {
            return;
        }
        if let Some(old) = old
            && let Some(nodes) = maps[at].get_mut(old)
        {
            if let Some(i) = nodes.iter().rposition(|&n| n == node) {
                nodes.swap_remove(i);
            }
            if nodes.is_empty() {
                maps[at].remove(old);
            }
        }
        if let Some(new) = new {
            maps[at].entry(new.into()).or_default().push(node);
        }
    }

    /// `node` came to be with `data` (`there`), or is gone.
    pub(crate) fn node(&mut self, node: NodeId, data: &NodeData, there: bool) {
        if self.0.get().is_none() {
            return;
        }
        if let NodeData::Element { attrs, .. } = data {
            for a in attrs.iter().filter(|a| a.name.ns.is_empty()) {
                let value = Some(a.value.as_str());
                let (old, new) = if there { (None, value) } else { (value, None) };
                self.changed(node, &a.name.local, old, new);
            }
        }
    }
}

impl Dom {
    /// The nodes carrying `value` as `local` (`id` or `name`) anywhere in the document's
    /// storage, in no order.
    fn carriers(&self, local: usize, value: &str) -> &[NodeId] {
        let maps = self.index.0.get_or_init(|| {
            let mut index = Index(OnceLock::from(<[Carriers; 2]>::default()));
            for i in 0..self.index_bound() {
                if let Some(id) = self.node_at(i)
                    && let Some(n) = self.get(id)
                {
                    index.node(id, &n.data, true);
                }
            }
            index.0.into_inner().unwrap_or_default()
        });
        maps[local].get(value).map_or(&[], Vec::as_slice)
    }

    fn find(
        &self,
        root: NodeId,
        local: &str,
        value: &str,
        ok: impl Fn(&crate::Node) -> bool,
    ) -> Option<NodeId> {
        let nodes = self.carriers(which(local)?, value);
        if nodes.len() > MANY {
            return self.traverse(root).find_map(|e| match e {
                Edge::Enter(n) if n != root => self
                    .get(n)
                    .filter(|x| x.attr(local) == Some(value) && ok(x))
                    .map(|_| n),
                _ => None,
            });
        }
        nodes
            .iter()
            .copied()
            .filter(|&n| {
                n != root && self.get(n).is_some_and(&ok) && self.is_inclusive_ancestor(root, n)
            })
            .min_by(|&a, &b| self.tree_order(a, b).unwrap_or(Ordering::Equal))
    }

    /// The first element below `root` in tree order whose `id` is `id`.
    ///
    /// ```
    /// use pageon_dom::{ParseOptions, parse_document};
    ///
    /// let dom = parse_document("<p id=a>1</p><p id=a>2</p>", ParseOptions::default());
    /// let first = dom.find_by_id(dom.root(), "a").expect("there is one");
    /// assert_eq!(dom.text(first), "1");
    /// ```
    pub fn find_by_id(&self, root: NodeId, id: &str) -> Option<NodeId> {
        self.find(root, "id", id, |_| true)
    }

    /// The first element below `root` in tree order whose `name` is `name` and that `ok` takes.
    pub fn find_by_name(
        &self,
        root: NodeId,
        name: &str,
        ok: impl Fn(&crate::Node) -> bool,
    ) -> Option<NodeId> {
        self.find(root, "name", name, ok)
    }

    /// The elements below `root` whose `id` is `id`, in tree order; `None` when so many carry
    /// it that a walk is cheaper.
    pub fn all_by_id(&self, root: NodeId, id: &str) -> Option<Vec<NodeId>> {
        let nodes = self.carriers(0, id);
        if nodes.len() > MANY {
            return None;
        }
        let mut found: Vec<NodeId> = nodes
            .iter()
            .copied()
            .filter(|&n| n != root && self.is_inclusive_ancestor(root, n))
            .collect();
        found.sort_by(|&a, &b| self.tree_order(a, b).unwrap_or(Ordering::Equal));
        Some(found)
    }

    /// Whether `a` comes before `b` in tree order (an ancestor before its descendants);
    /// `None` when they are in different trees.
    ///
    /// ```
    /// use pageon_dom::{ParseOptions, parse_document};
    /// use std::cmp::Ordering;
    ///
    /// let dom = parse_document("<p id=a></p><p id=b></p>", ParseOptions::default());
    /// let by = |id| dom.find_by_id(dom.root(), id).expect("there is one");
    /// assert_eq!(dom.tree_order(by("a"), by("b")), Some(Ordering::Less));
    /// ```
    pub fn tree_order(&self, a: NodeId, b: NodeId) -> Option<Ordering> {
        if a == b {
            return Some(Ordering::Equal);
        }
        let path = |n: NodeId| {
            let mut p: Vec<NodeId> = std::iter::successors(Some(n), |&p| self.parent(p)).collect();
            p.reverse();
            p
        };
        let (pa, pb) = (path(a), path(b));
        let same = pa.iter().zip(&pb).take_while(|(x, y)| x == y).count();
        if same == 0 {
            return None;
        }
        Some(match (pa.get(same), pb.get(same)) {
            (Some(&x), Some(&y)) => self.sibling_order(x, y),
            (None, _) => Ordering::Less,
            _ => Ordering::Greater,
        })
    }

    /// The order of two siblings: both ways from `x` at once, so near siblings are found
    /// fast in a list of any length.
    pub(crate) fn sibling_order(&self, x: NodeId, y: NodeId) -> Ordering {
        let (mut before, mut after) = (self.prev_sibling(x), self.next_sibling(x));
        loop {
            if after == Some(y) {
                return Ordering::Less;
            }
            if before == Some(y) || (before.is_none() && after.is_none()) {
                return Ordering::Greater;
            }
            after = after.and_then(|n| self.next_sibling(n));
            before = before.and_then(|n| self.prev_sibling(n));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ParseOptions, parse_document};

    fn walk(dom: &Dom, root: NodeId, local: &str, value: &str) -> Vec<NodeId> {
        dom.traverse(root)
            .filter_map(|e| match e {
                Edge::Enter(n)
                    if n != root && dom.get(n).and_then(|x| x.attr(local)) == Some(value) =>
                {
                    Some(n)
                }
                _ => None,
            })
            .collect()
    }

    fn live(dom: &Dom) -> Vec<NodeId> {
        (0..dom.index_bound())
            .filter_map(|i| dom.node_at(i))
            .collect()
    }

    /// Every lookup answers as a walk does, whatever was inserted, moved, renamed or freed.
    #[test]
    fn lookups_equal_a_walk_under_random_changes() {
        let mut dom = parse_document(
            "<div id=a name=x><p id=b><i id=a></i></p><p name=x id=c></p></div><ul><li id=b><li></ul>",
            ParseOptions::default(),
        );
        let mut seed = 0x9e37_79b9_u64;
        let mut next = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        let values = ["a", "b", "c", "x", ""];
        for step in 0..4000 {
            let nodes = live(&dom);
            let n = nodes[next(nodes.len())];
            let m = nodes[next(nodes.len())];
            let local = ["id", "name", "class"][next(3)];
            match next(8) {
                0 | 1 => drop(dom.set_attr(n, local, values[next(5)])),
                2 => drop(dom.remove_attr(n, local)),
                3 | 4 => {
                    let copy = dom.get(n).map(|x| x.data.clone());
                    if let Some(data @ NodeData::Element { .. }) = copy {
                        let c = dom.create(data);
                        let _ = dom.append(m, c);
                    }
                }
                5 if n != dom.root() => drop(dom.append(m, n)),
                6 if n != dom.root() => drop(dom.detach(n)),
                7 if nodes.len() > 60 && n != dom.root() => drop(dom.remove(n)),
                _ => {}
            }
            if step % 7 != 0 {
                continue;
            }
            let nodes = live(&dom);
            let root = [dom.root(), nodes[next(nodes.len())]][next(2)];
            for v in values {
                let ids = walk(&dom, root, "id", v);
                assert_eq!(dom.find_by_id(root, v), ids.first().copied());
                if let Some(all) = dom.all_by_id(root, v) {
                    assert_eq!(all, ids);
                }
                assert_eq!(
                    dom.find_by_name(root, v, |_| true),
                    walk(&dom, root, "name", v).first().copied()
                );
            }
            let order: Vec<NodeId> = dom
                .traverse(dom.root())
                .filter_map(|e| match e {
                    Edge::Enter(n) => Some(n),
                    Edge::Leave(_) => None,
                })
                .collect();
            let (i, j) = (next(order.len()), next(order.len()));
            assert_eq!(dom.tree_order(order[i], order[j]), Some(i.cmp(&j)));
        }
    }

    /// An id a thousand elements carry is looked up with a walk, and the answer is the same.
    #[test]
    fn an_id_many_elements_carry() {
        let html = "<b><i id=a>x</i></b>".repeat(1000);
        let mut dom = parse_document(&html, ParseOptions::default());
        let all = walk(&dom, dom.root(), "id", "a");
        assert_eq!(all.len(), 1000);
        assert_eq!(dom.find_by_id(dom.root(), "a"), Some(all[0]));
        assert_eq!(dom.all_by_id(dom.root(), "a"), None);
        let _ = dom.detach(all[0]);
        assert_eq!(dom.find_by_id(dom.root(), "a"), Some(all[1]));
    }
}
