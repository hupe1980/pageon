//! What the pointer, the keyboard and the URL's fragment point at: elements that
//! `:hover`, `:active`, `:focus` and `:target` match.

use crate::{Dom, NodeId, StyleChange};

/// A way an element is pointed at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pointed {
    /// The pointer is over it.
    Hover,
    /// The pointer's button went down on it and is still down.
    Press,
    /// It has the keyboard.
    Focus,
    /// The URL's fragment names it.
    Target,
}

/// The element pointed at in each way.
pub(crate) type Pointing = [Option<NodeId>; 4];

impl Pointed {
    /// Every way.
    pub const ALL: [Self; 4] = [Self::Hover, Self::Press, Self::Focus, Self::Target];
}

impl Dom {
    /// The element pointed at.
    pub fn pointed(&self, how: Pointed) -> Option<NodeId> {
        self.pointing[how as usize].filter(|&n| self.get(n).is_some())
    }

    /// Points at another element, or none.
    pub fn point(&mut self, how: Pointed, to: Option<NodeId>) {
        let from = self.pointed(how);
        self.pointing[how as usize] = to;
        if from != to {
            self.pointings += 1;
            self.log_style(StyleChange::Pointed);
        }
    }

    /// The focused element.
    pub fn focused(&self) -> Option<NodeId> {
        self.pointed(Pointed::Focus)
    }

    /// `gone` is about to leave its parent: the pointer stays over the parent; focus and the
    /// target are lost.
    pub(crate) fn point_away(&mut self, gone: NodeId) {
        for how in Pointed::ALL {
            if let Some(n) = self.pointed(how)
                && self.is_host_including_ancestor(gone, n)
            {
                let to = match how {
                    Pointed::Hover | Pointed::Press => self
                        .shadow_parent(gone)
                        .filter(|&p| self.get(p).is_some_and(|n| n.local_name().is_some())),
                    Pointed::Focus | Pointed::Target => None,
                };
                self.point(how, to);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{ParseOptions, Pointed, parse_document};

    /// A removed element is pointed at no more, and neither is a node that takes its place.
    #[test]
    fn removal_points_away() {
        let mut dom = parse_document(
            "<div id=a><p id=b><i id=c></i></p></div>",
            ParseOptions::default(),
        );
        let id = |d: &crate::Dom, s| d.find_by_id(d.root(), s).unwrap_or_else(|| panic!("{s}"));
        let (a, b, c) = (id(&dom, "a"), id(&dom, "b"), id(&dom, "c"));
        for how in [Pointed::Hover, Pointed::Focus, Pointed::Target] {
            dom.point(how, Some(c));
        }
        let _ = dom.remove(b);
        assert_eq!(dom.pointed(Pointed::Hover), Some(a));
        assert_eq!(dom.focused(), None);
        assert_eq!(dom.pointed(Pointed::Target), None);
        for _ in 0..4 {
            let _ = dom.create(crate::NodeData::Text(String::new()));
        }
        assert_eq!(dom.focused(), None);
    }
}
