//! From a ref to the element and the point that an action hits.

use super::*;

/// A resolved ref: frame index, node, and the point of the frame's viewport to act at.
pub(super) type Resolved = (usize, NodeId, Option<(f64, f64)>);

pub(super) fn inert(doc: &Document, node: NodeId) -> bool {
    doc.dom.inert(node, doc.js.modals.last().copied())
}

/// The `<label>` elements of a control: around it, or naming its id.
pub(super) fn labels(dom: &pageon_dom::Dom, node: NodeId) -> Vec<NodeId> {
    let is_label = |id: NodeId| dom.get(id).is_some_and(|n| n.is_html("label"));
    let own = dom.get(node).and_then(|n| n.attr("id")).unwrap_or_default();
    let mut found: Vec<NodeId> = dom.ancestors(node).filter(|&a| is_label(a)).collect();
    if !own.is_empty() {
        found.extend(dom.traverse(dom.root()).filter_map(|e| match e {
            pageon_dom::Edge::Enter(id) if is_label(id) => {
                (dom.get(id)?.attr("for") == Some(own)).then_some(id)
            }
            _ => None,
        }));
    }
    found
}

pub(super) fn is_form_control(doc: &Document, id: NodeId) -> bool {
    doc.dom.get(id).is_some_and(|n| {
        matches!(
            n.local_name(),
            Some("button" | "input" | "select" | "textarea" | "option" | "optgroup" | "fieldset")
        )
    })
}

/// A form control disabled by its own attribute or a disabled `<fieldset>` ancestor.
pub(super) fn disabled(doc: &Document, id: NodeId) -> bool {
    if pageon_dom::forms::is_form_associated(&doc.dom, id) {
        return pageon_dom::forms::disabled(&doc.dom, id);
    }
    if !is_form_control(doc, id) {
        return false;
    }
    let dom = &doc.dom;
    dom.get(id).is_some_and(|n| n.attr("disabled").is_some())
        || dom.ancestors(id).any(|a| {
            dom.get(a)
                .is_some_and(|n| n.is_html("fieldset") && n.attr("disabled").is_some())
        })
}

/// What something can be dropped on without being a control, the likelier first: a column of a
/// board is a region, and often only its heading has a name.
pub(crate) const PLACES: &[&str] = &[
    "region", "group", "list", "listbox", "article", "cell", "gridcell", "listitem", "heading",
];

/// The places with the name that `target` gives, as `region "Done"`: those of the likeliest role.
/// None for a ref.
fn places(capture: &pageon_agent::Capture, target: &str) -> Vec<(String, pageon_agent::Target)> {
    let Some(Name { role, name }) = Name::of(target) else {
        return Vec::new();
    };
    let wanted = crate::verify::normal(&name);
    let mut found = pageon_agent::Episode::places(capture, PLACES);
    found.retain(|(r, n, _)| {
        role.as_ref().is_none_or(|x| x == r) && crate::verify::normal(n) == wanted
    });
    let rank = |r: &str| PLACES.iter().position(|p| *p == r);
    let best = found.iter().map(|(r, ..)| rank(r)).min();
    found.retain(|(r, ..)| Some(rank(r)) == best);
    found
        .into_iter()
        .map(|(r, n, t)| (format!("{r} {}", pageon_agent::quote::quote(&n)), t))
        .collect()
}

/// How long an action waits, on the page's clock, for what covers its target to go.
const COVER_MS: u64 = 3_000;
const COVER_STEP_MS: u64 = 250;

impl<'s, E: Env> Tab<'s, E> {
    /// The action's target as the agent last saw it: its view line and its role,
    /// name and index among equal ones.
    pub(super) fn target_of(&self, action: &Action) -> Option<(String, pageon_env::Target)> {
        if let Action::WithDialog(inner, _) = action {
            return self.target_of(inner);
        }
        let (Action::Click(r)
        | Action::Hover(r)
        | Action::Drag(r, _)
        | Action::Type(r, _)
        | Action::Select(r, _)
        | Action::Paste(Some(r), _)
        | Action::Upload(r, _)) = action
        else {
            return None;
        };
        let lines = self.episode.last_lines()?;
        let line = lines.iter().find(|l| &l.key == r)?;
        let target = crate::workflow::target_in(lines.iter().map(|l| l.text.as_str()), r)?;
        Some((self.redact(line.text.trim().to_string()), target))
    }

    /// The element at a top-level viewport point, through iframes: its frame, the element
    /// (nothing hit: the root element, as browsers do) and the point in that frame.
    pub(super) fn hit(&self, x: f64, y: f64) -> (usize, Option<NodeId>, f64, f64) {
        let metas = self.frames_meta();
        let (mut frame, mut x, mut y) = (0, x, y);
        loop {
            let Some(doc) = self.frame_document(frame) else {
                return (frame, None, x, y);
            };
            let hit = doc.layout().element_at(x as f32, y as f32).or_else(|| {
                let dom = &doc.dom;
                dom.children(dom.root())
                    .find(|&c| dom.get(c).is_some_and(|n| n.local_name().is_some()))
            });
            let Some(node) = hit else {
                return (frame, None, x, y);
            };
            match metas
                .iter()
                .position(|m| m.parent == Some(frame) && m.owner == Some(node) && m.loaded)
            {
                Some(child) => {
                    let (ox, oy) = content_origin(doc, node);
                    x -= ox;
                    y -= oy;
                    frame = child;
                }
                None => return (frame, Some(node), x, y),
            }
        }
    }

    /// Refuses a click or a move to a point beyond the window: no person's pointer gets there.
    /// A drag may leave the window.
    pub(super) fn in_window(&self, action: &Action) -> Result<(), ActionError> {
        let (x, y) = match action {
            Action::HoverAt(..) if self.pressed_frame.is_some() => return Ok(()),
            Action::ClickAt(x, y)
            | Action::HoverAt(x, y)
            | Action::PointerDown(x, y)
            | Action::ClickWith {
                at: At::Point(x, y),
                ..
            } => (*x, *y),
            _ => return Ok(()),
        };
        let v = self.doc.window();
        let inside = |n: f64, side: u32| (0.0..f64::from(side)).contains(&n);
        if inside(x, v.width) && inside(y, v.height) {
            return Ok(());
        }
        Err(ActionError::OutsideWindow(format!("{x},{y}"), v))
    }

    /// [`scroll_into_view`](Self::scroll_into_view); `centre`: also if it is fully visible.
    pub(super) fn scroll_to(
        &mut self,
        frame: usize,
        node: NodeId,
        centre: bool,
        out: &mut Outcome,
    ) -> Result<bool, ActionError> {
        let metas = self.frames_meta();
        let top = self.doc.js.scroll.viewport;
        let (mut frame, mut node) = (frame, node);
        let mut moved = false;
        loop {
            let live = self.live(frame)?;
            moved |= live
                .engine
                .borrow_mut()
                .scroll_into_view(live.realm, node, centre);
            match metas.get(frame).and_then(|m| m.parent.zip(m.owner)) {
                Some((parent, owner)) => (frame, node) = (parent, owner),
                None => break,
            }
        }
        refresh(&mut self.doc);
        let now = self.doc.js.scroll.viewport;
        if now != top {
            out.scrolled
                .push(format!("scrolled to {},{}", now.0.round(), now.1.round()));
        }
        Ok(moved)
    }

    // Only suggest ordinary top-document buttons whose visible text still matches.
    // Avoid reading descendant text, form values, or any embedded document.
    pub(super) fn recovery_button(&mut self, r: &str, name: &str) -> bool {
        let Some(key) = self.episode.key(r) else {
            return false;
        };
        if key.frame_id != "F0" {
            return false;
        }
        let Some((0, node)) = self.doc.node_for(&key) else {
            return false;
        };
        if self.check(0, node, r, &Action::Click(r.into())).is_err() {
            return false;
        }
        let dom = &self.doc.dom;
        let mut children = dom.children(node);
        dom.get(node)
            .is_some_and(|n| n.is_html("button") && n.attr("aria-disabled") != Some("true"))
            && matches!(children.next().and_then(|id| dom.get(id)).map(|n| &n.data),
                Some(pageon_dom::NodeData::Text(t)) if t.len() <= 256 && pageon_agent::quote::normalize(t) == name)
            && children.next().is_none()
            && self.doc.layout().in_viewport(node)
            && matches!(self.doc.layout().reach(node), pageon_layout::Reach::At(..))
    }

    pub(super) fn replacement_error(
        &mut self,
        r: &str,
        capture: &pageon_agent::Capture,
        ambiguous: bool,
    ) -> ActionError {
        let Some((name, refs, budget)) = self.episode.recovery(r, capture) else {
            return if ambiguous {
                ActionError::AmbiguousRef(r.into(), String::new())
            } else {
                ActionError::StaleRef(r.into())
            };
        };
        let mut error = ActionError::AmbiguousRef(r.into(), String::new());
        let refs: Vec<_> = refs
            .into_iter()
            .filter(|id| self.recovery_button(id, &name))
            .collect();
        if !refs.is_empty() && self.redact(name.clone()) == name {
            let label = pageon_agent::quote::quote(&pageon_agent::quote::clip(&name, 40));
            let hint = format!(
                "Check the row before choosing a new ref. Matching button {label}: {}",
                refs.join(", ")
            );
            if budget.count(&format!("{error}\n{hint}")) <= budget.max_tokens {
                error = ActionError::AmbiguousRef(r.into(), hint);
            }
        }
        error
    }

    /// The ref of the one element that the agent's view shows with a name. Never a guess: a name
    /// that nothing or more than one thing has is an error that shows what is there.
    pub(super) fn by_name(
        &mut self,
        capture: &pageon_agent::Capture,
        target: &str,
        roles: &[String],
    ) -> Result<String, ActionError> {
        let Some(mut asked) = Name::of(target) else {
            return Ok(target.into());
        };
        let listed = |all: Vec<pageon_agent::Element>| -> Vec<_> {
            let of =
                |e: pageon_agent::Element| Some((crate::workflow::element(&e.line)?, e.control));
            all.into_iter().filter_map(of).collect()
        };
        let of = |elements: &[((String, String, String), bool)], Name { role, name }: &Name| {
            let wanted = crate::verify::normal(name);
            let fits = |r: &String, n: &str| {
                role.as_ref().is_none_or(|x| x == r) && crate::verify::normal(n) == wanted
            };
            let all = elements.iter();
            all.filter(|((r, _, n), _)| fits(r, n))
                .cloned()
                .collect::<Vec<_>>()
        };
        let mut found = Vec::new();
        // What is behind a dialog or turned off last: the action then says why it cannot be.
        for among in [
            pageon_agent::Episode::elements,
            pageon_agent::Episode::elements_behind,
            pageon_agent::Episode::elements_off,
        ] {
            let elements = listed(among(&mut self.episode, capture));
            found = of(&elements, &asked);
            // `button Refresh`, when nothing has all of it as its name.
            if found.is_empty()
                && let Some(other) = Name::unquoted(target)
            {
                found = of(&elements, &other);
                if !found.is_empty() {
                    asked = other;
                }
            }
            if !found.is_empty() {
                break;
            }
        }
        let Name { role, name } = asked;
        // A field before its button, a control before the picture in it.
        for better in [
            &(|(e, _): &((String, String, String), bool)| roles.contains(&e.0))
                as &dyn Fn(&((String, String, String), bool)) -> bool,
            &|(_, control)| *control,
        ] {
            if found.len() > 1 && found.iter().any(better) {
                found.retain(better);
            }
        }
        if let [((_, r, _), _)] = found.as_slice() {
            return Ok(r.clone());
        }
        if found.is_empty() && roles.iter().any(|r| r == PLACES[0]) {
            let mut places = places(capture, target);
            if places.len() > 1 {
                return Err(ActionError::AmbiguousName {
                    target: name,
                    choices: places.into_iter().map(|(p, _)| p).collect(),
                });
            }
            if let Some((place, _)) = places.pop() {
                return Ok(place);
            }
        }
        let refs: Vec<_> = found.into_iter().map(|((_, r, _), _)| r).collect();
        let listed = self
            .episode
            .find(capture, &name, if refs.is_empty() { 3 } else { 100 });
        let lines = listed.lines().skip(1).map(|l| self.redact(l.to_string()));
        let of = |l: &str| crate::workflow::element(l).map(|(_, r, _)| r);
        Err(if refs.is_empty() {
            ActionError::NoSuchName {
                target: name,
                role,
                near: lines.filter(|l| of(l).is_some()).collect(),
            }
        } else {
            let mut choices: Vec<_> = lines
                .filter(|l| of(l).is_some_and(|r| refs.contains(&r)))
                .collect();
            if choices.len() < refs.len() {
                choices = refs;
            }
            ActionError::AmbiguousName {
                target: name,
                choices,
            }
        })
    }

    /// Puts refs in the place of the names in `action`.
    pub(super) fn name_targets(&mut self, action: &mut Action) -> Result<(), ActionError> {
        if !action.named() {
            return Ok(());
        }
        self.catch_up();
        let capture = self.capture();
        let mut unnamed = None;
        for (r, roles) in action.refs_with_roles() {
            let roles: Vec<_> = roles.iter().map(ToString::to_string).collect();
            match self.by_name(&capture, r, &roles) {
                Ok(found) => *r = found,
                Err(e @ ActionError::NoSuchName { .. }) => {
                    unnamed = Some((r.clone(), e));
                    break;
                }
                Err(e) => return Err(e),
            }
        }
        let Some((target, error)) = unnamed else {
            return Ok(());
        };
        // Words on a canvas are no elements: the pointer goes where they are drawn.
        let at = match action {
            Action::Click(_) | Action::Hover(_) | Action::ClickWith { .. } => {
                self.drawn_word(&target)?
            }
            _ => None,
        };
        let Some((x, y)) = at else { return Err(error) };
        match action {
            Action::Click(_) => *action = Action::ClickAt(x, y),
            Action::Hover(_) => *action = Action::HoverAt(x, y),
            Action::ClickWith { at, .. } => *at = At::Point(x, y),
            _ => {}
        }
        Ok(())
    }

    /// Where the words that `target` gives are drawn on a canvas, in the window: the page is
    /// scrolled there. None when no canvas has them.
    fn drawn_word(&mut self, target: &str) -> Result<Option<(f64, f64)>, ActionError> {
        let Some(Name { role, name }) = Name::of(target) else {
            return Ok(None);
        };
        if role.is_some_and(|r| r != "drawn-text") {
            return Ok(None);
        }
        let wanted = crate::verify::normal(&name);
        let mut found = Vec::new();
        for frame in 0..self.frames_meta().len() {
            let Some(doc) = self.frame_document(frame) else {
                continue;
            };
            let layout = doc.layout();
            for canvas in doc.dom.traverse(doc.dom.root()).filter_map(|e| match e {
                pageon_dom::Edge::Enter(n) => Some(n),
                _ => None,
            }) {
                if !doc.dom.get(canvas).is_some_and(|n| n.is_html("canvas"))
                    || !crate::markdown::shown(&layout, canvas)
                {
                    continue;
                }
                let rows = layout.written(canvas).into_iter();
                let parts = rows.flat_map(|r| r.parts).filter(|p| p.seen);
                let named = parts.filter(|p| crate::verify::normal(&p.text) == wanted);
                found.extend(named.map(|p| {
                    let middle = (p.at.x + p.at.width / 2.0, p.at.y + p.at.height / 2.0);
                    (frame, canvas, middle)
                }));
            }
        }
        if let [_, _, ..] = found.as_slice() {
            let choices = found.iter().map(|&(frame, _, at)| {
                let (x, y) = self.in_the_window(frame, at);
                format!(
                    "drawn-text {} at {x:.0},{y:.0}",
                    pageon_agent::quote::quote(&name)
                )
            });
            return Err(ActionError::AmbiguousName {
                choices: choices.take(20).collect(),
                target: name,
            });
        }
        let Some(&(frame, canvas, at)) = found.first() else {
            return Ok(None);
        };
        let env = self.session.env();
        let window = self.doc.window();
        let inside = |(x, y): (f64, f64)| {
            (0.0..f64::from(window.width)).contains(&x)
                && (0.0..f64::from(window.height)).contains(&y)
        };
        let mut point = self.in_the_window(frame, at);
        if !inside(point) {
            let mut out = Outcome::default();
            pageon_js::within(env, || self.scroll_into_view(frame, canvas, &mut out))?;
            point = self.in_the_window(frame, at);
        }
        if !inside(point) {
            // The canvas is larger than the window.
            let by = ScrollBy::Pixels(
                point.0 - f64::from(window.width) / 2.0,
                point.1 - f64::from(window.height) / 2.0,
            );
            let scroll = Action::Scroll {
                target: None,
                by,
                point: None,
            };
            pageon_js::within(env, || self.act_now(scroll, false))?;
            point = self.in_the_window(frame, at);
        }
        let doc = self.frame_document(frame);
        if !doc.is_some_and(|d| d.layout().canvas_open_at(canvas, at)) {
            return Err(ActionError::NotActionable {
                target: target.into(),
                reason: Reason::Covered {
                    by: None,
                    choices: Vec::new(),
                },
            });
        }
        Ok(Some(point))
    }

    /// A point of a frame's document in the window.
    fn in_the_window(&self, frame: usize, (x, y): (f32, f32)) -> (f64, f64) {
        let (ox, oy) = self.frame_offset(frame);
        let doc = self.frame_document(frame);
        let (sx, sy) = doc.map_or((0.0, 0.0), |d| d.js.scroll.viewport);
        (f64::from(x) - sx + ox, f64::from(y) - sy + oy)
    }

    /// The frame and node of a ref, which may be covered or out of view.
    pub(super) fn locate(&mut self, r: &str) -> Result<(usize, NodeId), ActionError> {
        let covered = match self.resolve(r) {
            Ok((frame, node, _)) => return Ok((frame, node)),
            Err(e) => e,
        };
        let is_covered = matches!(
            covered,
            ActionError::NotActionable {
                reason: Reason::Covered { .. },
                ..
            }
        );
        self.episode
            .key(r)
            .filter(|_| is_covered)
            .and_then(|key| self.doc.node_for(&key))
            .ok_or(covered)
    }

    /// Brings a ref into view as a person does, from under a bar that lies over it too, and
    /// says where to act on it.
    pub(super) fn aim(
        &mut self,
        r: &str,
        action: &Action,
        out: &mut Outcome,
    ) -> Result<Resolved, ActionError> {
        let (frame, node) = self.locate(r)?;
        // What has no box yet has one under the pointer, and can be scrolled to then.
        if self.boxless(frame, node) {
            self.point_at(frame, node, out)?;
        }
        self.scroll_into_view(frame, node, out)?;
        self.point_at(frame, node, out)?;
        let mut at = self.resolve(r);
        if at.is_err() && self.scroll_to(frame, node, true, out)? {
            at = self.resolve(r);
        }
        // What goes by itself (a toast, a closing menu, a spinner) is waited for, as a person does.
        let mut waited = 0;
        while matches!(
            at,
            Err(ActionError::NotActionable {
                reason: Reason::Covered { .. },
                ..
            })
        ) && waited < COVER_MS
            && self
                .engines()
                .iter()
                .any(|e| e.borrow().pending_timers() > 0)
        {
            self.pass(COVER_STEP_MS, out)?;
            waited += COVER_STEP_MS;
            at = self.resolve(r);
        }
        if at.is_ok() {
            out.uncovered_ms += waited;
        }
        if let Err(ActionError::NotActionable {
            reason: Reason::Covered { choices, .. },
            ..
        }) = &mut at
        {
            let capture = self.capture();
            *choices = self.episode.overlay(r, &capture);
        }
        let (frame, node, point) = at?;
        self.check(frame, node, r, action)?;
        Ok((frame, node, point))
    }

    fn boxless(&self, frame: usize, node: NodeId) -> bool {
        self.frame_document(frame)
            .is_some_and(|d| d.layout().visibility(node) == Visibility::NotRendered)
    }

    /// Moves the pointer to what shows only then, as a person does.
    fn point_at(
        &mut self,
        frame: usize,
        node: NodeId,
        out: &mut Outcome,
    ) -> Result<(), ActionError> {
        let Some(doc) = self.frame_document(frame) else {
            return Ok(());
        };
        let layout = doc.layout();
        if layout.visibility(node) == Visibility::Visible {
            return Ok(());
        }
        let revealed = doc.revealed(&layout, &[node]);
        let Some(to) = revealed.first() else {
            return Ok(());
        };
        let boxless = layout.visibility(node) == Visibility::NotRendered;
        let over = if boxless { to.pointer } else { node };
        let layout = if boxless {
            drop(layout);
            self.scroll_into_view(frame, over, out)?;
            let Some(doc) = self.frame_document(frame) else {
                return Ok(());
            };
            doc.layout()
        } else {
            layout
        };
        let Some(b) = layout.client_rect(over) else {
            return Ok(());
        };
        let at = (
            f64::from(b.x + b.width / 2.0),
            f64::from(b.y + b.height / 2.0),
        );
        drop(layout);
        let live = self.live(frame)?;
        let errors = self.frame_errors(frame);
        live.engine
            .borrow_mut()
            .hover(live.realm, to.pointer, Some(at));
        self.after(frame, &live, errors, out)
    }

    /// Resolves a ref against the page as it is now: the frame, the node, and the point where
    /// it is not covered (none: it is out of view).
    pub(super) fn resolve(&mut self, r: &str) -> Result<Resolved, ActionError> {
        let capture = self.capture();
        let known = match places(&capture, r).as_slice() {
            [(_, target)] => Ok(target.clone()),
            _ => self.episode.resolve(r, &capture),
        };
        let resolved = match known {
            Ok(t) => self
                .doc
                .node_for(&t)
                .map(|(f, n)| {
                    let reach = self.frame_document(f).map(|d| d.layout().reach(n));
                    let point = match reach {
                        Some(pageon_layout::Reach::At(x, y)) => Some((f64::from(x), f64::from(y))),
                        _ => None,
                    };
                    (f, n, point)
                })
                .ok_or_else(|| ActionError::StaleRef(r.to_string())),
            Err(RefError::Covered { covered_by }) => Err(ActionError::NotActionable {
                target: r.to_string(),
                reason: Reason::Covered {
                    by: covered_by,
                    choices: Vec::new(),
                },
            }),
            Err(RefError::Stale { .. }) if self.episode.key(r).is_some() => {
                Err(self.replacement_error(r, &capture, false))
            }
            Err(RefError::Stale { .. } | RefError::Reset) => {
                Err(ActionError::StaleRef(r.to_string()))
            }
            Err(RefError::Unknown) => Err(ActionError::UnknownRef(r.to_string())),
            Err(RefError::Ambiguous { .. }) => Err(self.replacement_error(r, &capture, true)),
        }?;
        if resolved.0 != 0 {
            self.check_frame_owners(resolved, r)?;
        }
        Ok(resolved)
    }

    // A visible edge of an iframe says nothing about the actual click point.
    // Project that point out through each parent, using the capture's viewport sizes.
    pub(super) fn check_frame_owners(
        &self,
        (frame, node, point): Resolved,
        r: &str,
    ) -> Result<(), ActionError> {
        let stale = || ActionError::StaleRef(r.into());
        let reject = |reason| ActionError::NotActionable {
            target: r.into(),
            reason,
        };
        let mut doc = &self.doc;
        let mut ancestors = Vec::new();
        for index in frame_path(doc, frame).ok_or_else(stale)? {
            let child = doc.frames().get(index).ok_or_else(stale)?;
            let owner = child.owner();
            let layout = doc.layout();
            if inert(doc, owner) {
                return Err(reject(Reason::Inert));
            }
            if !crate::markdown::shown(&layout, owner) {
                return Err(reject(Reason::Hidden));
            }
            ancestors.push((layout, owner));
            doc = child.document().ok_or_else(stale)?;
        }
        let layout = doc.layout();
        // Offscreen targets are resolved again after scrolling into view.
        if !layout.in_viewport(node) {
            return Ok(());
        }
        let Some((mut x, mut y)) = point.or_else(|| {
            layout.client_rect(node).map(|b| {
                (
                    f64::from(b.x + b.width / 2.0),
                    f64::from(b.y + b.height / 2.0),
                )
            })
        }) else {
            return Ok(());
        };
        for (layout, owner) in ancestors.into_iter().rev() {
            if !layout.in_viewport(owner) {
                break;
            }
            let (dx, dy) = frame_origin_in(&layout, owner);
            x += dx;
            y += dy;
            if layout.element_at(x as f32, y as f32) != Some(owner) {
                return Err(reject(Reason::Covered {
                    by: None,
                    choices: Vec::new(),
                }));
            }
        }
        Ok(())
    }

    /// Actionability: visible, enabled, not inert.
    pub(super) fn check(
        &mut self,
        frame: usize,
        node: NodeId,
        r: &str,
        action: &Action,
    ) -> Result<(), ActionError> {
        let not = |reason| ActionError::NotActionable {
            target: r.to_string(),
            reason,
        };
        let path = frame_path(&self.doc, frame).ok_or_else(|| ActionError::StaleRef(r.into()))?;
        let doc = doc_at(&mut self.doc, &path).ok_or_else(|| ActionError::StaleRef(r.into()))?;
        let is_option = doc.dom.get(node).is_some_and(|n| n.is_html("option"));
        let layout = doc.layout();
        // A hidden control with a visible label is a styled checkbox: a person uses the label.
        let seen = |n| layout.visibility(n) == Visibility::Visible && !layout.out_of_sight(n);
        // The transparent field of a list that opens lies in the box that shows its value.
        let sized = |n: &NodeId| {
            let b = layout.client_rect(*n);
            b.is_some_and(|b| b.width * b.height >= 1.0)
        };
        let boxed = || {
            let lists = |n: &pageon_dom::Node| n.attr("role") == Some("combobox");
            let around = std::iter::successors(doc.dom.parent(node), |&p| doc.dom.parent(p));
            doc.dom.get(node).is_some_and(lists)
                && sized(&node)
                && around.take(4).find(sized).is_some_and(seen)
        };
        let labelled = || labels(&doc.dom, node).into_iter().any(seen);
        if !is_option && !seen(node) && !labelled() && !boxed() {
            return Err(not(Reason::Hidden));
        }
        if !matches!(action, Action::Hover(_)) && disabled(doc, node) {
            return Err(not(Reason::Disabled));
        }
        if inert(doc, node) {
            return Err(not(Reason::Inert));
        }
        // The keyboard reaches such a field; the pointer does not.
        let keyboard = matches!(
            action,
            Action::Type(..) | Action::Select(..) | Action::Paste(..)
        );
        if !is_option && !keyboard && layout.reach(node) == pageon_layout::Reach::NoPointer {
            let keyboard = pageon_ax::tabbable(&doc.dom, node);
            return Err(not(Reason::NoPointer { keyboard }));
        }
        Ok(())
    }

    /// Scrolls `node` (in `frame`) into view as a person would, centring it if it is not fully
    /// visible, through its scroll containers, its frame's document and the documents of the
    /// frames around it. Reports the top-level position in the outcome. Returns whether
    /// anything moved.
    pub(crate) fn scroll_into_view(
        &mut self,
        frame: usize,
        node: NodeId,
        out: &mut Outcome,
    ) -> Result<bool, ActionError> {
        self.scroll_to(frame, node, false, out)
    }
}
