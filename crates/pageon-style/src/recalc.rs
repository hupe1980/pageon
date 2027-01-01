//! The traversal that computes styles.

use super::*;

pub(super) struct Recalc<'a> {
    pub(super) context: SharedStyleContext<'a>,
    pub(super) count: &'a Cell<usize>,
    pub(super) changed: &'a std::cell::RefCell<Vec<Changed>>,
    pub(super) started: &'a std::cell::RefCell<Vec<Started>>,
    /// The children the element in hand passed on.
    pub(super) noted: std::cell::RefCell<Vec<NodeId>>,
}

// Stylo's traversal is driven through its trait; data is reached through the slots' safe API.
impl<'dom> DomTraversal<N<'dom>> for Recalc<'_> {
    fn process_preorder<F: FnMut(N<'dom>)>(
        &self,
        context: &mut StyleContext<N<'dom>>,
        node: N<'dom>,
        mut note_child: F,
    ) {
        if let Some(el) = node.as_element() {
            #[allow(unsafe_code)]
            // SAFETY: the traversal is sequential and owns the tree's style data while it runs.
            let mut data = unsafe { el.ensure_data() };
            let before = data
                .styles
                .get_primary()
                .map(|p| std::ptr::from_ref::<ComputedValues>(p));
            let styles = &data.styles;
            let old = styles.get_primary().cloned();
            let pseudos = Pseudo::ALL.map(|p| styles.pseudos.get(&p.selector()).cloned());
            let mut noted = self.noted.borrow_mut();
            noted.clear();
            recalc_style_at(self, context, el, &mut data, |n| {
                noted.push(n.id);
                note_child(n);
            });
            if ends::settle(el, context.shared, &mut data, old.as_deref(), self.started) {
                // The element is not a candidate to share its first style with itself.
                context.thread_local.sharing_cache.clear();
                // What changed on an element before its first style has nothing to restyle.
                #[allow(unsafe_code)]
                // SAFETY: as above; it sets a flag of the element's slot.
                unsafe {
                    el.set_handled_snapshot();
                }
                // Children the first pass passed on are not passed on again.
                let noted: std::collections::HashSet<NodeId> = noted.iter().copied().collect();
                recalc_style_at(self, context, el, &mut data, |n| {
                    if !noted.contains(&n.id) {
                        note_child(n);
                    }
                });
            }
            let pseudo = ends::settle_pseudos(el, context, &mut data, &pseudos, self.started);
            if let (Some(old), Some(new)) = (&old, data.styles.get_primary())
                && container_changed(old, new)
            {
                let mut containers = el.t.containers.borrow_mut();
                containers.entry(el.id).or_default().rematch = true;
            }
            // Stylo's damage for what changed (pseudo-elements included); read once and
            // cleared, as Servo's layout does: else Stylo visits the element on every
            // traversal that passes its parent.
            let after = data
                .styles
                .get_primary()
                .map(|p| std::ptr::from_ref::<ComputedValues>(p));
            if before != after || pseudo || !data.damage.is_empty() {
                self.changed.borrow_mut().push(Changed {
                    element: el.id,
                    layout: before.is_none()
                        || pseudo
                        || data.damage.contains(RestyleDamage::RELAYOUT),
                });
            }
            data.clear_restyle_flags_and_damage();
            el.slot().styled_under.set(el.t.dom.parent(el.id));
            el.slot().inherited_from.set(parent_style(el));
            self.count.set(self.count.get() + 1);
            #[allow(unsafe_code)]
            // SAFETY: as above.
            unsafe {
                el.unset_dirty_descendants();
            }
        }
    }

    fn needs_postorder_traversal() -> bool {
        false
    }

    fn process_postorder(&self, _context: &mut StyleContext<N<'dom>>, _node: N<'dom>) {}

    fn shared_context(&self) -> &SharedStyleContext<'_> {
        &self.context
    }
}

// The traversal runs on one thread: the slots' cells are never shared across threads.
#[allow(unsafe_code)]
unsafe impl Sync for Recalc<'_> {}
