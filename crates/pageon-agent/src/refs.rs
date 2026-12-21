//! Episode-scoped element refs. A ref never moves to a replacement node.

use foldhash::{HashMap, HashMapExt as _, HashSet};
use std::fmt;

use crate::page::NodeKey;

/// Accessible metadata for diagnosing ambiguous replacements. Never grants identity.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Signature {
    /// AX role.
    pub role: String,
    /// Accessible name (normalised).
    pub name: String,
}

/// Why a ref no longer resolves.
#[derive(Debug, Clone, PartialEq)]
pub enum Gone {
    /// The element disappeared at this step with no equivalent.
    Stale {
        /// Step at which it was last missing.
        since_step: u32,
    },
    /// Several equally good replacements exist.
    Ambiguous {
        /// The candidate elements.
        candidates: Vec<NodeKey>,
        /// Bounded name of a button eligible for recovery hints.
        button: Option<String>,
    },
    /// The document was replaced (navigation).
    Reset,
}

/// Errors resolving a ref.
#[derive(Debug, Clone, PartialEq)]
pub enum RefError {
    /// Gone with no equivalent.
    Stale {
        /// Step at which it disappeared.
        since_step: u32,
    },
    /// Several equally good replacements.
    Ambiguous {
        /// Refs of the candidates.
        candidates: Vec<String>,
    },
    /// Never issued in this episode, or malformed.
    Unknown,
    /// Retired by a navigation.
    Reset,
    /// Present but covered by another element.
    Covered {
        /// Ref of the covering element, if it has one.
        covered_by: Option<String>,
    },
}

impl RefError {
    /// Stable kind name (`stale`, `ambiguous`, `unknown`, `reset`, `covered`).
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Stale { .. } => "stale",
            Self::Ambiguous { .. } => "ambiguous",
            Self::Unknown => "unknown",
            Self::Reset => "reset",
            Self::Covered { .. } => "covered",
        }
    }
}

impl fmt::Display for RefError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stale { since_step } => {
                write!(
                    f,
                    "stale (gone since step {since_step}) — use a ref from the current page"
                )
            }
            Self::Ambiguous { candidates } => write!(
                f,
                "ambiguous ({} candidates: {}) — pick one of them",
                candidates.len(),
                candidates.join(" ")
            ),
            Self::Unknown => f.write_str("unknown-ref — use a ref shown in the current page"),
            Self::Reset => {
                f.write_str("stale (page navigated, refs reset) — use a ref from the current page")
            }
            Self::Covered {
                covered_by: Some(r),
            } => write!(f, "covered-by:{r} — close or act on {r} first"),
            Self::Covered { covered_by: None } => {
                f.write_str("covered — scroll or close what covers it first")
            }
        }
    }
}

impl std::error::Error for RefError {}

/// The ref table of one episode.
#[derive(Debug, Default)]
pub struct RefTable {
    next: u32,
    by_key: HashMap<NodeKey, u32>,
    by_ref: HashMap<u32, NodeKey>,
    sig: HashMap<u32, Signature>,
    gone: HashMap<u32, Gone>,
    nav: Option<u32>,
    refs_reset: bool,
}

/// Formats a ref number.
pub fn ref_name(n: u32) -> String {
    format!("e{n}")
}

/// Parses `e<n>`, `[ref=e<n>]` or `@e<n>`.
pub fn parse_ref(s: &str) -> Option<u32> {
    let s = s
        .trim()
        .trim_start_matches("[ref=")
        .trim_end_matches(']')
        .trim_start_matches('@');
    s.strip_prefix('e')?.parse().ok()
}

impl RefTable {
    /// Navigation retires every old ref before matching replacement signatures.
    pub(crate) fn needs_signatures(&self, nav: u32) -> bool {
        !self.by_ref.is_empty() && self.nav.is_none_or(|old| old == nav)
    }

    /// Retire missing nodes before issuing refs for a new observation.
    pub fn reconcile(&mut self, present: &[(NodeKey, Signature)], nav: u32, step: u32) {
        self.refs_reset = self.nav.replace(nav).is_some_and(|old| old != nav);
        if self.refs_reset {
            for r in self.by_ref.keys() {
                self.gone.insert(*r, Gone::Reset);
            }
            self.by_ref.clear();
            self.by_key.clear();
            self.sig.clear();
        }
        if self.by_ref.is_empty() {
            return;
        }
        let live: HashSet<_> = present.iter().map(|(key, _)| key).collect();
        let missing: Vec<_> = self
            .by_ref
            .iter()
            .filter(|(_, key)| !live.contains(key))
            .map(|(&r, _)| r)
            .collect();
        if missing.is_empty() {
            return;
        }
        // Index only fresh nodes, in document order. Bound retained candidates
        // even when a whole table of identically named controls is rebuilt.
        let mut fresh = HashMap::new();
        for (key, sig) in present {
            if !sig.name.is_empty() && !self.by_key.contains_key(key) {
                let group = fresh
                    .entry((&key.frame_id, key.nav, sig))
                    .or_insert_with(Vec::new);
                if group.len() < 3 {
                    group.push(key.clone());
                }
            }
        }
        for r in missing {
            let key = self.by_ref.remove(&r).expect("ref was live");
            self.by_key.remove(&key);
            let gone = if let Some(sig) = self.sig.remove(&r)
                && let Some(group) = fresh.get(&(&key.frame_id, key.nav, &sig))
                && group.len() > 1
            {
                Gone::Ambiguous {
                    candidates: group.clone(),
                    button: (sig.role == "button" && sig.name.len() <= 256).then_some(sig.name),
                }
            } else {
                Gone::Stale { since_step: step }
            };
            self.gone.insert(r, gone);
        }
    }

    /// The ref of an element, assigning a new one if unseen. Records its signature.
    pub fn ref_for(&mut self, key: &NodeKey, sig: Option<&Signature>) -> u32 {
        self.ref_for_owned(key, sig.cloned())
    }

    pub(crate) fn ref_for_owned(&mut self, key: &NodeKey, sig: Option<Signature>) -> u32 {
        let r = match self.by_key.get(key) {
            Some(&r) => r,
            None => {
                self.next += 1;
                let r = self.next;
                self.by_key.insert(key.clone(), r);
                self.by_ref.insert(r, key.clone());
                r
            }
        };
        if let Some(sig) = sig {
            self.sig.insert(r, sig);
        }
        r
    }

    pub(crate) fn recovery(
        &mut self,
        r: u32,
        present: &[(NodeKey, Signature)],
    ) -> Option<(String, Vec<String>)> {
        let Gone::Ambiguous {
            candidates,
            button: Some(name),
        } = self.gone.get(&r)?
        else {
            return None;
        };
        let name = name.clone();
        let candidates = candidates.clone();
        let mut refs = Vec::new();
        for key in candidates {
            if let Some((_, sig)) = present.iter().find(|(k, _)| k == &key)
                && sig.role == "button"
                && sig.name == name
            {
                refs.push(ref_name(self.ref_for(&key, Some(sig))));
            }
        }
        Some((name, refs))
    }

    pub(crate) fn is_current(&self, nav: u32) -> bool {
        self.nav == Some(nav)
    }

    /// Look up a node in its owning document without scanning the controls.
    pub fn find(&self, frame_id: &str, nav: u32, backend_id: i64) -> Option<u32> {
        self.get(&NodeKey {
            frame_id: frame_id.into(),
            nav,
            backend_id,
        })
    }

    /// The ref of an element if it already has one.
    pub fn get(&self, key: &NodeKey) -> Option<u32> {
        self.by_key.get(key).copied()
    }

    /// The element a live ref points to, or why it does not resolve.
    pub fn lookup(&self, r: u32) -> Result<&NodeKey, RefError> {
        if let Some(k) = self.by_ref.get(&r) {
            return Ok(k);
        }
        match self.gone.get(&r) {
            Some(Gone::Stale { since_step }) => Err(RefError::Stale {
                since_step: *since_step,
            }),
            Some(Gone::Reset) => Err(RefError::Reset),
            Some(Gone::Ambiguous { candidates, .. }) => Err(RefError::Ambiguous {
                candidates: candidates
                    .iter()
                    .filter_map(|k| self.get(k))
                    .map(ref_name)
                    .collect(),
            }),
            None => Err(RefError::Unknown),
        }
    }

    /// Whether the last reconcile retired refs because of a navigation.
    pub fn refs_reset(&self) -> bool {
        self.refs_reset
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(b: i64) -> NodeKey {
        NodeKey {
            frame_id: "F".into(),
            nav: 0,
            backend_id: b,
        }
    }
    fn sig(role: &str, name: &str) -> Signature {
        Signature {
            role: role.into(),
            name: name.into(),
        }
    }

    #[test]
    fn refs_are_stable_and_never_recycled() {
        let mut t = RefTable::default();
        let s = sig("button", "Pay");
        t.reconcile(&[(key(1), s.clone())], 0, 0);
        assert_eq!(t.ref_for(&key(1), Some(&s)), 1);
        t.reconcile(&[(key(1), s.clone()), (key(2), sig("link", "x"))], 0, 1);
        assert_eq!(t.ref_for(&key(1), Some(&s)), 1);
        assert_eq!(t.ref_for(&key(2), None), 2);
    }

    #[test]
    fn find_is_scoped_to_the_current_frame_and_navigation() {
        let mut table = RefTable::default();
        assert_eq!(table.find("F", 0, 1), None);
        for nav in [0, 1] {
            let node = NodeKey { nav, ..key(1) };
            table.reconcile(&[(node.clone(), sig("button", "Save"))], nav, nav);
            assert_eq!(table.find("F", nav, 1), None);
            let id = table.ref_for(&node, None);
            assert_eq!(table.find("F", nav, 1), Some(id));
            assert_eq!(table.find("other", nav, 1), None);
        }
    }

    #[test]
    fn an_identical_control_in_another_frame_cannot_inherit_a_ref() {
        let mut table = RefTable::default();
        let s = sig("button", "Pay");
        table.reconcile(&[(key(1), s.clone())], 0, 0);
        let old = table.ref_for(&key(1), Some(&s));
        let other = NodeKey {
            frame_id: "child".into(),
            ..key(1)
        };
        table.reconcile(&[(other.clone(), s.clone())], 0, 1);
        assert_ne!(table.ref_for(&other, Some(&s)), old);
        table.reconcile(&[(key(1), s.clone())], 0, 2);
        assert_ne!(table.ref_for(&key(1), Some(&s)), old);
        assert_eq!(table.lookup(old), Err(RefError::Stale { since_step: 1 }));
    }

    #[test]
    fn stale_ambiguous_and_reset() {
        let mut t = RefTable::default();
        let s = sig("button", "Pay");
        t.reconcile(&[(key(1), s.clone())], 0, 0);
        t.ref_for(&key(1), Some(&s));
        t.reconcile(&[], 0, 3);
        assert_eq!(t.lookup(1), Err(RefError::Stale { since_step: 3 }));

        let mut t = RefTable::default();
        t.reconcile(&[(key(1), s.clone())], 0, 0);
        t.ref_for(&key(1), Some(&s));
        t.reconcile(&[(key(2), s.clone()), (key(3), s.clone())], 0, 1);
        t.ref_for(&key(2), Some(&s));
        t.ref_for(&key(3), Some(&s));
        assert_eq!(
            t.lookup(1),
            Err(RefError::Ambiguous {
                candidates: vec!["e2".into(), "e3".into()]
            })
        );

        let mut t = RefTable::default();
        t.reconcile(&[(key(1), s.clone())], 0, 0);
        t.ref_for(&key(1), Some(&s));
        t.reconcile(&[(NodeKey { nav: 1, ..key(1) }, s.clone())], 1, 1);
        assert!(t.refs_reset());
        assert_eq!(t.lookup(1), Err(RefError::Reset));
        assert_eq!(t.ref_for(&NodeKey { nav: 1, ..key(1) }, Some(&s)), 2);
    }

    #[test]
    fn parses_ref_styles() {
        assert_eq!(parse_ref("e12"), Some(12));
        assert_eq!(parse_ref("[ref=e12]"), Some(12));
        assert_eq!(parse_ref("@e3"), Some(3));
        assert_eq!(parse_ref("12"), None);
    }
}
