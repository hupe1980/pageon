//! Where animations and transitions end. pageon draws no frames: an element shows what it
//! shows once its animations are over.
//!
//! Stylo starts animations and transitions while it styles an element and applies their value
//! at the start. An element that started any, or whose end frames changed, is cascaded once
//! more with the last keyframes' own declarations in their place.

use crate::Pseudo;
use crate::node::N;
use std::cell::RefCell;
use style::animation::{AnimationSetKey, KeyframesIterationState};
use style::context::{CascadeInputs, SharedStyleContext, StyleContext};
use style::data::ElementData;
use style::dom::{TElement, TNode};
use style::invalidation::element::restyle_hints::RestyleHint;
use style::properties::longhands::animation_direction::computed_value::single_value::T as Direction;
use style::properties::longhands::animation_fill_mode::computed_value::single_value::T as Fill;
use style::properties::longhands::animation_play_state::computed_value::single_value::T as PlayState;
use style::properties::{ComputedValues, Importance, PropertyDeclarationBlock};
use style::rule_tree::{CascadeLevel, CascadeOrigin, RuleCascadeFlags};
use style::servo_arc::Arc;
use style::shared_lock::Locked;
use style::style_resolver::{
    PrimaryStyle, PseudoElementResolution, ResolvedStyle, StyleResolverForElement,
};
use style::stylesheets::keyframes_rule::KeyframesStepValue;
use style::stylesheets::layer_rule::LayerOrder;
use style::stylist::RuleInclusion;

type Block = Arc<Locked<PropertyDeclarationBlock>>;

/// The end frames of an element's animations: the keyframes' declarations, and all of them
/// as one block (the keyframe's own when there is one).
#[derive(Clone)]
pub(crate) struct End {
    frames: Vec<Block>,
    pub(crate) block: Block,
}

/// An animation or a transition that started.
#[derive(Debug, Clone, PartialEq)]
pub struct Started {
    /// The element, or the one the pseudo-element belongs to.
    pub element: pageon_dom::NodeId,
    /// The pseudo-element it is on.
    pub pseudo: Option<Pseudo>,
    /// The `@keyframes` name, or the property that changes.
    pub name: String,
    /// Whether it is a transition.
    pub transition: bool,
    /// Seconds until it starts (negative: it started that long ago).
    pub delay: f64,
    /// Seconds it runs; `None` for ever.
    pub duration: Option<f64>,
}

/// `block` with nothing `!important`: animations cannot be.
pub(crate) fn plain(block: &PropertyDeclarationBlock) -> PropertyDeclarationBlock {
    let mut all = PropertyDeclarationBlock::new();
    for d in block.declarations() {
        all.push(d.clone(), Importance::Normal);
    }
    all
}

/// The end frames `style` gives `el`, then what script animations give it (`script`).
fn end_of(
    el: N<'_>,
    shared: &SharedStyleContext<'_>,
    style: &ComputedValues,
    script: Option<Block>,
) -> Option<End> {
    let ui = style.get_ui();
    if script.is_none() && !ui.specifies_animations() {
        return None;
    }
    let mut frames: Vec<Block> = Vec::new();
    for (i, name) in ui.animation_name_iter().enumerate() {
        let Some(name) = name.as_atom() else { continue };
        // Scroll-driven: no time ends it.
        if !ui.animation_timeline_mod(i).is_auto() {
            continue;
        }
        let Some(keyframes) = shared.stylist.lookup_keyframes(name, el) else {
            continue;
        };
        let count = ui.animation_iteration_count_mod(i).0;
        let fill = ui.animation_fill_mode_mod(i);
        let delay = ui.animation_delay_mod(i).seconds();
        let first = match ui.animation_play_state_mod(i) {
            PlayState::Paused if delay <= 0.0 || matches!(fill, Fill::Backwards | Fill::Both) => {
                true
            }
            PlayState::Running
                if count.is_finite() && matches!(fill, Fill::Forwards | Fill::Both) =>
            {
                false
            }
            _ => continue,
        };
        // Which way its last (or first) iteration runs.
        let last = if first {
            0.0
        } else {
            (count.ceil() - 1.0).max(0.0)
        };
        let reversed = match ui.animation_direction_mod(i) {
            Direction::Normal => false,
            Direction::Reverse => true,
            Direction::Alternate => last % 2.0 == 1.0,
            Direction::AlternateReverse => last % 2.0 == 0.0,
        };
        let at = if first == reversed { 1.0 } else { 0.0 };
        for step in &keyframes.steps {
            if step.start_offset.percentage.0 == at
                && let KeyframesStepValue::Declarations { block } = &step.value
            {
                frames.push(block.clone());
            }
        }
    }
    frames.extend(script);
    let block = match &frames[..] {
        [] => return None,
        [one] => one.clone(),
        many => {
            let mut all = PropertyDeclarationBlock::new();
            for b in many {
                for d in b.read_with(shared.guards.author).declarations() {
                    all.push(d.clone(), Importance::Normal);
                }
            }
            Arc::new(el.t.guard.wrap(all))
        }
    };
    Some(End { frames, block })
}

fn same(a: Option<&End>, b: Option<&End>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            a.frames.len() == b.frames.len()
                && a.frames
                    .iter()
                    .zip(&b.frames)
                    .all(|(a, b)| Arc::ptr_eq(a, b))
        }
        _ => false,
    }
}

/// Seconds as the sheet wrote them: Stylo keeps them in single precision.
fn seconds(s: f64) -> f64 {
    (s * 1e6).round() / 1e6
}

/// Takes what Stylo started for `el` (or one of its pseudo-elements) into `started`; whether
/// it did. `before` is the style it had.
fn take(
    el: N<'_>,
    shared: &SharedStyleContext<'_>,
    pseudo: Option<Pseudo>,
    before: Option<&ComputedValues>,
    started: &RefCell<Vec<Started>>,
) -> bool {
    let key = AnimationSetKey::new(el.as_node().opaque(), pseudo.map(Pseudo::selector));
    let Some(set) = shared.animations.sets.write().remove(&key) else {
        return false;
    };
    let mut out = started.borrow_mut();
    for a in &set.animations {
        // Stylo starts every animation of a changed list; those listed before go on.
        if before.is_some_and(|b| {
            b.get_ui()
                .animation_name_iter()
                .any(|n| n.as_atom() == Some(&a.name))
        }) {
            continue;
        }
        out.push(Started {
            element: el.id,
            pseudo,
            name: a.name.to_string(),
            transition: false,
            delay: seconds(a.delay),
            duration: match a.iteration_state {
                KeyframesIterationState::Finite(_, n) => Some(seconds(a.duration * n)),
                KeyframesIterationState::Infinite(_) => None,
            },
        });
    }
    out.extend(set.transitions.iter().map(|t| Started {
        element: el.id,
        pseudo,
        name: t.property_animation.property_id().name().into_owned(),
        transition: true,
        delay: seconds(t.delay),
        duration: Some(seconds(t.property_animation.duration)),
    }));
    true
}

/// After `el` was styled: whether it has to be cascaded once more, with the hint for that.
pub(crate) fn settle(
    el: N<'_>,
    shared: &SharedStyleContext<'_>,
    data: &mut ElementData,
    before: Option<&ComputedValues>,
    started: &RefCell<Vec<Started>>,
) -> bool {
    let Some(style) = data.styles.get_primary() else {
        return false;
    };
    let took = !shared.animations.sets.read().is_empty() && take(el, shared, None, before, started);
    let end = end_of(el, shared, style, el.slot().animated.clone());
    let mut at = el.slot().end.borrow_mut();
    let changed = !same(at.as_ref(), end.as_ref());
    if changed {
        *at = end;
    }
    if took || changed {
        data.hint
            .insert(RestyleHint::RESTYLE_CSS_ANIMATIONS | RestyleHint::RESTYLE_CSS_TRANSITIONS);
    }
    took || changed
}

/// [`settle`] for the pseudo-elements of `el`, done with their own cascade. Whether any
/// changed.
pub(crate) fn settle_pseudos<'a>(
    el: N<'a>,
    context: &mut StyleContext<'_, N<'a>>,
    data: &mut ElementData,
    before: &[Option<Arc<ComputedValues>>; 2],
    started: &RefCell<Vec<Started>>,
) -> bool {
    let mut any = false;
    for (which, before) in Pseudo::ALL.into_iter().zip(before) {
        let pseudo = which.selector();
        let Some(style) = data.styles.pseudos.get(&pseudo).cloned() else {
            continue;
        };
        let shared = context.shared;
        let took = !shared.animations.sets.read().is_empty()
            && take(el, shared, Some(which), before.as_deref(), started);
        let end = end_of(el, shared, &style, None);
        if !took && end.is_none() && before.is_none() {
            continue;
        }
        let tree = shared.stylist.rule_tree();
        let mut rules = style.rules().clone();
        for (origin, block) in [
            (CascadeOrigin::Transitions, None),
            (CascadeOrigin::Animations, end.as_ref()),
        ] {
            tree.replace_single_rule_at_level(
                CascadeLevel::new(origin),
                LayerOrder::root(),
                block.map(|e| e.block.borrow_arc()),
                &mut rules,
            );
        }
        let Some(primary) = data
            .styles
            .primary
            .clone()
            .filter(|_| rules != *style.rules())
        else {
            continue;
        };
        let inputs = CascadeInputs {
            rules: Some(rules),
            visited_rules: style.visited_rules().cloned(),
            flags: style.flags.for_cascade_inputs(),
            included_cascade_flags: RuleCascadeFlags::empty(),
        };
        let new = StyleResolverForElement::new(
            el,
            context,
            RuleInclusion::All,
            PseudoElementResolution::IfApplicable,
        )
        .cascade_style_and_visited_for_pseudo_with_default_parents(
            inputs,
            &pseudo,
            &PrimaryStyle {
                style: ResolvedStyle(primary),
                reused_via_rule_node: false,
            },
        );
        data.styles.pseudos.set(&pseudo, new.0);
        any = true;
    }
    any
}
