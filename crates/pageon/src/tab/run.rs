//! One action, from its ref to its outcome.

use super::*;
use crate::capture::is_password;
use crate::frames::Ends;

/// How often a wait stops for frames and messages before the clock goes on without them.
const MAX_HELD: usize = 256;

/// The work a page may do before it is looked at, for the time that passed ([`Action::Meanwhile`]).
const MEANWHILE_WORK: std::time::Duration = std::time::Duration::from_secs(1);

/// What there is to say when typing ended before the text did.
pub(super) fn halted(typed: pageon_js::Typed, text: &str) -> Option<String> {
    let pageon_js::Typed::Stopped(n, why) = typed else {
        return None;
    };
    let why = match why {
        pageon_js::Halt::Refused => {
            "then the focus went to a password field, which takes a secret://NAME only"
        }
        pageon_js::Halt::NoField => "then no field had the focus",
        pageon_js::Halt::Script => "then a script of the page did not end",
    };
    Some(format!(
        "{n} of {} characters typed: {why}",
        text.chars().count()
    ))
}

impl<'s, E: Env> Tab<'s, E> {
    // Check both sides of focus. A page may replace a field or change its type on focus.
    pub(super) fn admit_entry(
        live: &LiveDoc,
        engine: &mut pageon_js::Engine,
        node: Option<NodeId>,
        text: &str,
        paste: bool,
    ) -> Result<(), ActionError> {
        let Some(id) = node.or_else(|| engine.focused(live.realm)) else {
            return if paste {
                Err(ActionError::Unsupported(
                    "focus an editable field before pasting".into(),
                ))
            } else {
                Ok(())
            };
        };
        let protected = || {
            !text.is_empty()
                && (paste || !text.starts_with("secret://"))
                && crate::capture::is_password(&live.dom.borrow(), id)
        };
        if protected() {
            return Err(ActionError::PasswordRequiresSecret);
        }
        if node.is_some() && !engine.focus_for_entry(live.realm, id) {
            return Err(ActionError::StaleRef("entry target".into()));
        }
        if paste && !engine.focused_editable(live.realm) {
            return Err(ActionError::Unsupported(
                "focus an editable field before pasting".into(),
            ));
        }
        if protected() {
            return Err(ActionError::PasswordRequiresSecret);
        }
        Ok(())
    }

    pub(super) fn act_inner(
        &mut self,
        mut action: Action,
        person: bool,
    ) -> Result<Outcome, ActionError> {
        let env = self.session.env();
        let hooks = env.hooks();
        if matches!(action, Action::Meanwhile(_)) {
            // Nobody acts.
            return pageon_js::within(env, || self.act_now(action, person));
        }
        if !person {
            self.name_targets(&mut action)?;
            crate::taking_part::ask(hooks.as_ref(), self, &action)?;
        }
        let by_hand = person && action.activates();
        if by_hand {
            env.note(pageon_env::Note::Person(true));
        }
        let done = pageon_js::within(env, || self.act_now(action, person));
        if by_hand {
            env.note(pageon_env::Note::Person(false));
        }
        let mut done = done?;
        crate::taking_part::note(hooks.as_ref(), self, &mut done);
        self.used = env.uptime_ms();
        Ok(done)
    }

    pub(super) fn act_now(&mut self, action: Action, person: bool) -> Result<Outcome, ActionError> {
        if action.activates() {
            self.session.env().note(pageon_env::Note::Acted);
        }
        // A challenge widget is a person's to answer (D117): the agent's input never reaches one.
        if !person && let Some(p) = self.widget_target(&action) {
            return Err(ActionError::ChallengeWidget(p.into()));
        }
        self.catch_up();
        if matches!(action, Action::Meanwhile(ms) if !self.goes_on(ms)) {
            return Ok(Outcome::default());
        }
        let target = if person {
            None
        } else {
            self.target_of(&action)
        };
        let net = self.session.net().clone();
        {
            let mut n = net.borrow_mut();
            n.allow_private = self.options.allow_private_network;
            n.loopback.clone_from(&self.options.loopback);
            n.robots = self.options.robots;
            n.prefer_markdown = self.options.prefer_markdown;
            n.take_log();
            // What every request this action causes carries to the broker's guard:
            // the action, and its target as the agent last saw it.
            self.cause = Some(pageon_env::Cause {
                action: if person {
                    pageon_env::Cause::PERSON.into()
                } else {
                    self.redact(action.summary())
                },
                target: target.as_ref().map(|(line, _)| line.clone()),
                target_untrusted: false,
            });
            n.cause.clone_from(&self.cause);
        }
        // A window an earlier action opened and nobody loaded is gone.
        self.pending = None;
        let mut out = Outcome {
            action: action.to_string(),
            ..Outcome::default()
        };
        begin(self.session.env());
        let top = self.doc.js.scroll.viewport;
        let engines = self.engines();
        for e in &engines {
            e.borrow_mut().begin_action();
        }
        let changes = |es: &[Rc<std::cell::RefCell<pageon_js::Engine>>]| -> u64 {
            es.iter().map(|e| e.borrow().page_changes()).sum()
        };
        let changed_before = changes(&engines);
        let focus = self.focus();
        let selected = self.selection();
        self.push_clipboard();
        self.last_step = None;
        if !matches!(action, Action::Await(_)) {
            self.waited = None;
        }
        let empty = if person {
            Vec::new()
        } else {
            self.empty_beside(&action)
        };
        let mut result = self.run(&action, &mut out);
        if result.is_ok() {
            self.converse();
            result = self.arrive(&mut out);
            out.closed = self.place.gone();
        }
        self.pull_clipboard(&mut out);
        // Any scroll the action caused (keys, in-page links, the page's own scripts), unless
        // the action reported it already or loaded another page.
        let now = self.doc.js.scroll.viewport;
        let loaded = out.navigated.is_some() && !out.same_document;
        if now != top && !loaded && !out.scrolled.iter().any(|s| s.starts_with("scrolled to")) {
            out.scrolled
                .push(format!("scrolled to {},{}", now.0.round(), now.1.round()));
        }
        for e in &engines {
            let texts = e.borrow_mut().shown_briefly();
            // Another page took the place of this one: a person reads that.
            if !loaded {
                out.also_briefly(texts);
            }
        }
        out.busy = !pageon_env::turns::stops().is_empty();
        net.borrow_mut().cause = None;
        if !person && matches!(result, Ok(()) | Err(ActionError::Navigation(_))) {
            self.record_step(
                action.to_string(),
                serde_json::to_value(&action).unwrap_or_default(),
                target.map(|(_, t)| t),
            );
        }
        self.take_requests(&mut out);
        if out.invalid.is_empty() && (loaded || !out.requests.is_empty()) {
            out.sent_empty = empty;
        }
        // Nothing visible yet, but the page is still working on the action: say so. With no
        // timer of its own pending either, the action had no effect.
        if !person && result.is_ok() && out.quiet() && changes(&engines) == changed_before {
            out.due_ms = engines
                .iter()
                .filter_map(|e| e.borrow().caused_due_ms())
                .min()
                .filter(|ms| *ms <= UNKNOWN_HORIZON_MS);
            if out.due_ms.is_some() {
                out.status = Status::Unknown;
            } else {
                let now = self.selection();
                out.no_effect = !out.unfocused && (now.is_none() || now == selected);
                out.refocused = self.focus() != focus;
                out.instead = match &action {
                    Action::Click(r) if out.no_effect => self.instead(r),
                    _ => None,
                };
            }
        }
        self.collect_console(&mut out);
        // A console line is something the action did.
        out.no_effect &= out.console.is_empty();
        out.challenge = self.challenges(&out.requests);
        // A person's input reports the page shown now, refused or not (takeover's re-check).
        if person && out.refusal.is_none() {
            out.refusal.clone_from(&self.doc.refusal);
        }
        self.redact_outcome(&mut out);
        self.session.seen(self.doc.loaded_at.max(self.now()));
        // A page's tool can echo what was typed into it.
        let result = result.map_err(|e| match e {
            ActionError::Tool(m) => ActionError::Tool(self.redact(m)),
            e => e,
        });
        match result {
            Ok(()) => {
                if out.closed {
                    let mut w = self.place.windows.borrow_mut();
                    w.tell_opener(self.place.id, out.to_string());
                }
                if !person {
                    if matches!(action, Action::Await(_)) {
                        self.note_wait(&out);
                    } else if matches!(action, Action::Meanwhile(_)) {
                        // What a page asks its server by itself is no news.
                        let asked = std::mem::take(&mut out.requests);
                        if !out.quiet() {
                            out.requests.clone_from(&asked);
                            self.episode.note(out.to_string());
                        }
                        out.requests = asked;
                    } else {
                        self.episode.note(out.to_string());
                        if matches!(action, Action::Wait(_)) {
                            self.waited = Some((out.clone(), true));
                        }
                    }
                    if let Some(p) = &mut self.pending {
                        p.outcome = Some(out.clone());
                    }
                }
                Ok(out)
            }
            // The caller is told now: the next observation does not say it again.
            Err(e) => Err(e),
        }
    }

    pub(super) fn run(&mut self, action: &Action, out: &mut Outcome) -> Result<(), ActionError> {
        self.in_window(action)?;
        match action {
            Action::WithDialog(inner, answer) => {
                if answer.starts_with("secret://") || answer.len() > 4096 {
                    return Err(ActionError::Unsupported(
                        "dialog answers must be plain text up to 4096 bytes".into(),
                    ));
                }
                let frame = match inner.as_ref() {
                    Action::Click(r)
                    | Action::Type(r, _)
                    | Action::Select(r, _)
                    | Action::Paste(Some(r), _) => self.locate(r)?.0,
                    Action::Press(_) | Action::Paste(None, _) => self.focused_frame(),
                    Action::Tool { .. } => 0,
                    _ => {
                        return Err(ActionError::Unsupported(
                            "this action cannot take a dialog answer".into(),
                        ));
                    }
                };
                let live = self.live(frame)?;
                let realm = live
                    .engine
                    .borrow()
                    .realm(live.realm)
                    .cloned()
                    .ok_or_else(|| ActionError::Engine("missing dialog realm".into()))?;
                realm.st.borrow_mut().dialog_answer = Some(answer.clone());
                let result = self.run(inner, out);
                realm.st.borrow_mut().dialog_answer = None;
                result
            }
            Action::Goto(handle) if action.reads_download() => {
                let name = handle.trim_start_matches("download:");
                let all = &self.downloads;
                let d = all
                    .iter()
                    .find(|d| d.handle == *handle)
                    .or_else(|| all.iter().rev().find(|d| d.filename == name))
                    .cloned()
                    .ok_or_else(|| ActionError::NoDownload {
                        asked: handle.clone(),
                        have: all.iter().map(|d| d.handle.clone()).collect(),
                    })?;
                // Beside the page it came from, which keeps its refs and what was typed.
                out.popups.push(d.url.clone());
                let windows = self.place.windows.clone();
                let id = windows.borrow_mut().add(None, "", false);
                self.pending = Some(Pending {
                    place: Place { windows, id },
                    shows: Shows::File(d),
                    outcome: None,
                });
                Ok(())
            }
            Action::Goto(url) => {
                let nav = NavRequest::get(url.clone(), false);
                self.navigate(None, &nav, USER, out)
            }
            Action::Back | Action::Forward => {
                let back = *action == Action::Back;
                let Some(i) = self.next_step(back) else {
                    return Err(ActionError::NoHistory(action.to_string()));
                };
                self.traverse_to(i, out)
            }
            Action::Resize(window) => {
                self.options.viewport = *window;
                self.doc.window.set(*window);
                let live = self.live(0)?;
                let errors = self.frame_errors(0);
                live.engine.borrow_mut().resize(live.realm, *window);
                self.after(0, &live, errors, out)
            }
            Action::Wait(ms) => self.pass(*ms, out),
            Action::Meanwhile(ms) => {
                // A busy page does not make a look slow: what it does not get to, it skips.
                #[allow(clippy::disallowed_methods)] // A recording keeps where it was cut.
                let end = std::time::Instant::now() + MEANWHILE_WORK;
                self.pass_by(
                    *ms,
                    |e, ms, env| pageon_env::with_deadline(end, || e.go_on(ms, env)),
                    out,
                )
            }
            Action::Await(ms) => {
                // The page asks its server and will do it again: the server needs real time.
                let asked = |(o, _): &(Outcome, bool)| !o.requests.is_empty();
                if self.waited.as_ref().is_some_and(asked) {
                    let live = self.live(0)?;
                    let mut engine = live.engine.borrow_mut();
                    // With a connection open, the wait itself takes real time.
                    if engine.pending_timers() > 0 && !engine.has_streams() {
                        engine.rest(*ms, self.session.env());
                    }
                }
                self.pass(*ms, out)
            }
            Action::Press(spec) => {
                // Keys go to the frame that holds focus.
                let keys = key_sequence(spec).map_err(ActionError::InvalidKey)?;
                let frame = self.focused_frame();
                let live = self.live(frame)?;
                let errors = self.frame_errors(frame);
                {
                    let mut engine = live.engine.borrow_mut();
                    for (mods, key) in &keys {
                        engine.press_chord(live.realm, *mods, key);
                    }
                }
                self.after(frame, &live, errors, out)
            }
            Action::Hold(spec, ms) => {
                let (mods, key) = agent_chord(spec).map_err(ActionError::InvalidKey)?;
                let frame = self.focused_frame();
                let live = self.live(frame)?;
                let errors = self.frame_errors(frame);
                live.engine
                    .borrow_mut()
                    .key_hold(live.realm, mods, &key, true, false);
                // Chrome's auto-repeat: after 500 ms, a `keydown` every 33 ms.
                let mut held = 0u64;
                while held < *ms {
                    let step = if held < 500 {
                        (500 - held).min(*ms - held)
                    } else {
                        33.min(*ms - held)
                    };
                    live.engine.borrow_mut().wait(step, self.session.env());
                    held += step;
                    if held >= 500 && held < *ms {
                        live.engine
                            .borrow_mut()
                            .key_hold(live.realm, mods, &key, true, true);
                    }
                }
                live.engine
                    .borrow_mut()
                    .key_hold(live.realm, mods, &key, false, false);
                let r = self.after(frame, &live, errors, out);
                out.settled.virtual_ms += ms;
                r
            }
            Action::Paste(r, text) => {
                let (frame, node) = match r {
                    Some(r) => {
                        let (frame, node, _) = self.aim(r, action, out)?;
                        (frame, Some(node))
                    }
                    None => (self.focused_frame(), None),
                };
                if let (Some(r), Some(n)) = (r, node) {
                    let live = self.live(frame)?;
                    if live.engine.borrow_mut().editable(live.realm, n).is_none() {
                        return Err(ActionError::NotActionable {
                            target: r.clone(),
                            reason: Reason::NotEditable,
                        });
                    }
                }
                let live = self.live(frame)?;
                Self::admit_entry(&live, &mut live.engine.borrow_mut(), node, text, true)?;
                self.session.set_clipboard(Some(pageon_js::Clip {
                    text: text.clone(),
                    ..Default::default()
                }));
                self.push_clipboard();
                let live = self.live(frame)?;
                let errors = self.frame_errors(frame);
                let pasted = live.engine.borrow_mut().paste(live.realm, node, text);
                if !pasted {
                    out.unfocused = true;
                }
                self.after(frame, &live, errors, out)
            }
            Action::TypeFocused(text) => {
                let frame = self.focused_frame();
                let live = self.live(frame)?;
                if !text.starts_with("secret://") {
                    let engine = live.engine.borrow();
                    let bad = engine
                        .focused(live.realm)
                        .and_then(|f| engine.malformed(live.realm, f, text));
                    if let Some((kind, example)) = bad {
                        return Err(ActionError::Malformed {
                            target: "the focused field".into(),
                            kind: kind.into(),
                            example: example.into(),
                        });
                    }
                }
                Self::admit_entry(&live, &mut live.engine.borrow_mut(), None, text, false)?;
                let value = match text.strip_prefix("secret://") {
                    // The vault's rule as for `type REF`: released for the origin of the frame
                    // that holds focus, and only into an editable element there.
                    Some(name) => {
                        let live = self.live(frame)?;
                        let editable = live.engine.borrow_mut().focused_editable(live.realm);
                        if !editable {
                            return Err(ActionError::Secret(format!(
                                "secret://{name} is typed only into a focused field: nothing editable has focus"
                            )));
                        }
                        let origin = self.frame_origin(frame);
                        let v = self
                            .session
                            .env()
                            .secret(name, &origin)
                            .map_err(|e| ActionError::Secret(e.to_string()))?;
                        self.session.keep_secret(v.clone(), text.clone());
                        v
                    }
                    None => text.clone(),
                };
                let live = self.live(frame)?;
                let errors = self.frame_errors(frame);
                let typed = {
                    let mut engine = live.engine.borrow_mut();
                    match (text.starts_with("secret://"), engine.focused(live.realm)) {
                        (true, Some(f)) => {
                            engine.fill_secret(live.realm, f, &value);
                            pageon_js::Typed::All
                        }
                        _ => {
                            let env = self.session.env();
                            engine.type_focused(live.realm, &value, env, is_password)
                        }
                    }
                };
                if typed == pageon_js::Typed::Nowhere {
                    out.scrolled.clear();
                    out.unfocused = true;
                }
                out.became = halted(typed, &value);
                self.after(frame, &live, errors, out)
            }
            Action::Eval(expr) => self.eval(expr, out),
            Action::HoverAt(x, y) if self.pressed_frame.is_some() => {
                // A move with the button held: a drag step in the frame of the press.
                let (frame, hit, x, y) = self.hit(*x, *y);
                let Some(node) = hit.filter(|_| Some(frame) == self.pressed_frame) else {
                    return Ok(());
                };
                let live = self.live(frame)?;
                let errors = self.frame_errors(frame);
                let intercepted = live.engine.borrow_mut().pointer_move(
                    live.realm,
                    node,
                    (x, y),
                    self.intercept_drags,
                );
                if let Some(items) = intercepted {
                    out.drag = Some(pageon_js::Dragged {
                        html: true,
                        dropped: false,
                        intercepted: Some(items),
                        moved: None,
                    });
                }
                if !live.engine.borrow().pressed(live.realm) {
                    self.pressed_frame = None;
                }
                self.after(frame, &live, errors, out)
            }
            Action::PointerDown(x, y)
            | Action::PointerUp(x, y)
            | Action::DragEvent { x, y, .. } => {
                let (frame, hit, x, y) = self.hit(*x, *y);
                let frame = match action {
                    Action::PointerDown(..) => frame,
                    _ => self.pressed_frame.unwrap_or(frame),
                };
                let Some(node) = hit else { return Ok(()) };
                let live = self.live(frame)?;
                let errors = self.frame_errors(frame);
                {
                    let mut engine = live.engine.borrow_mut();
                    let dragged = match action {
                        Action::PointerDown(..) => {
                            engine.pointer_down(live.realm, node, (x, y));
                            None
                        }
                        Action::PointerUp(..) => Some(engine.pointer_up(live.realm, node, (x, y))),
                        Action::DragEvent { kind, items, .. } => Some(engine.drag_from_client(
                            live.realm,
                            node,
                            (x, y),
                            *kind,
                            items.clone(),
                        )),
                        _ => None,
                    };
                    out.drag = dragged.filter(|d| d.html);
                    self.pressed_frame = engine.pressed(live.realm).then_some(frame);
                }
                self.after(frame, &live, errors, out)
            }
            Action::Drag(from, to) if let Some(by) = distance(to) => {
                let by = by.map_err(ActionError::Unsupported)?;
                let (frame, node, start) = self.aim(from, action, out)?;
                let live = self.live(frame)?;
                let errors = self.frame_errors(frame);
                let at = |tab: &Self| {
                    let rect = tab.frame_document(frame)?.layout().client_rect(node)?;
                    Some((rect.x, rect.y))
                };
                let before = at(self);
                let (to, env) = (pageon_js::DragTo::By(by.0, by.1), self.session.env());
                out.drag = live
                    .engine
                    .borrow_mut()
                    .drag(live.realm, node, start, to, env);
                let settled = self.after(frame, &live, errors, out);
                let after = at(self);
                let Some(drag) = &mut out.drag else {
                    if let Some(rec) = self.session.env().recorder() {
                        rec.interrupt();
                    }
                    return Err(ActionError::InterruptedDrag);
                };
                if let (Some(a), Some(b), None) = (before, after, &out.navigated) {
                    drag.moved = Some(((b.0 - a.0).round() as i32, (b.1 - a.1).round() as i32));
                }
                settled
            }
            Action::Drag(from, to) => {
                // As a person does: bring the element into view, then drag it where the
                // target is.
                let (frame, node, start) = self.aim(from, action, out)?;
                let (tframe, target, end) = self.resolve(to)?;
                if tframe != frame {
                    return Err(ActionError::Unsupported(format!(
                        "dragging {from} into another frame ({to}): drags stay in one document"
                    )));
                }
                self.check(tframe, target, to, action)?;
                let live = self.live(frame)?;
                let errors = self.frame_errors(frame);
                let (to, env) = (pageon_js::DragTo::On(target, end), self.session.env());
                out.drag = live
                    .engine
                    .borrow_mut()
                    .drag(live.realm, node, start, to, env);
                let settled = self.after(frame, &live, errors, out);
                if out.drag.is_none() {
                    if let Some(rec) = self.session.env().recorder() {
                        rec.interrupt();
                    }
                    return Err(ActionError::InterruptedDrag);
                }
                settled
            }
            Action::ClickWith {
                at,
                button,
                count,
                mods,
                nth,
            } => {
                let (frame, node, point) = match at {
                    At::Ref(r) => self.aim(r, &Action::Click(r.clone()), out)?,
                    At::Point(x, y) => {
                        out.target = Some(self.describe_at(*x, *y));
                        let (frame, hit, x, y) = self.hit(*x, *y);
                        let Some(node) = hit else { return Ok(()) };
                        (frame, node, Some((x, y)))
                    }
                };
                let live = self.live(frame)?;
                let errors = self.frame_errors(frame);
                live.engine.borrow_mut().click_ex(
                    live.realm,
                    node,
                    point,
                    pageon_js::ClickKind {
                        button: *button,
                        count: *count,
                        mods: *mods,
                        nth: *nth,
                    },
                );
                self.after(frame, &live, errors, out)
            }
            Action::ClickAt(x, y) | Action::HoverAt(x, y) => {
                let (frame, hit, x, y) = self.hit(*x, *y);
                let Some(node) = hit else { return Ok(()) };
                let live = self.live(frame)?;
                let errors = self.frame_errors(frame);
                {
                    let mut engine = live.engine.borrow_mut();
                    if matches!(action, Action::ClickAt(..)) {
                        engine.click(live.realm, node, Some((x, y)));
                    } else {
                        engine.hover(live.realm, node, Some((x, y)));
                    }
                }
                self.after(frame, &live, errors, out)
            }
            Action::Tool {
                name,
                origin,
                input,
            } => self.call_tool(name, origin.as_deref(), input, out),
            Action::Scroll {
                target: Some(r),
                by: ScrollBy::IntoView,
                ..
            } => {
                let (frame, node) = self.locate(r)?;
                if !self.scroll_into_view(frame, node, out)? {
                    out.scrolled.push(format!("{r} is already in view"));
                }
                Ok(())
            }
            Action::Scroll { target, by, point } => {
                let (frame, node, point) = match (target, point) {
                    (Some(r), _) => {
                        let (f, n) = self.locate(r)?;
                        (f, Some(n), None)
                    }
                    // The wheel turns over whatever is at the point, in its frame.
                    (None, Some((x, y))) => {
                        let (f, hit, x, y) = self.hit(*x, *y);
                        (f, hit, Some((x, y)))
                    }
                    (None, None) => (0, None, None),
                };
                let amount = match *by {
                    ScrollBy::Page(d) => {
                        let (x, y) = d.sign();
                        pageon_js::Amount::Pages(x, y)
                    }
                    ScrollBy::Pixels(x, y) => pageon_js::Amount::Pixels(x, y),
                    ScrollBy::IntoView => {
                        return Err(ActionError::Unsupported(
                            "scrolling into view needs a ref: `scroll e12`".into(),
                        ));
                    }
                };
                let live = self.live(frame)?;
                let errors = self.frame_errors(frame);
                let wheeled = live.engine.borrow_mut().wheel(
                    live.realm,
                    point,
                    node.filter(|_| point.is_none()),
                    amount,
                );
                out.scrolled.push(match wheeled {
                    pageon_js::Wheeled::Moved(s, (x, y)) => {
                        let at = format!("{},{}", x.round(), y.round());
                        match (s, target, node) {
                            (pageon_js::Scroller::Element(id), Some(r), Some(n)) if id == n => {
                                format!("scrolled {r} to {at}")
                            }
                            (pageon_js::Scroller::Element(_), ..) => {
                                format!("scrolled a container to {at}")
                            }
                            _ => format!("scrolled to {at}"),
                        }
                    }
                    pageon_js::Wheeled::AtEnd => {
                        let back = matches!(by, ScrollBy::Page(Direction::Up | Direction::Left))
                            || matches!(by, ScrollBy::Pixels(x, y) if *x < 0.0 || *y < 0.0);
                        if back {
                            "already at the start".into()
                        } else {
                            "already at the end".into()
                        }
                    }
                    pageon_js::Wheeled::Prevented => "the page prevented scrolling".into(),
                });
                self.after(frame, &live, errors, out)
            }
            Action::Upload(r, names) => self.upload(r, names, out),
            Action::Select(r, values) if self.opens_a_list(r) => self.choose(r, values, out),
            Action::Click(r) | Action::Hover(r) | Action::Type(r, _) | Action::Select(r, _) => {
                // As a person does: bring it into view first, then act where it is now.
                let (frame, node, point) = self.aim(r, action, out)?;
                let live = self.live(frame)?;
                let errors = self.frame_errors(frame);
                {
                    let mut engine = live.engine.borrow_mut();
                    match action {
                        Action::Click(_) => {
                            out.missed = !engine.click(live.realm, node, point);
                            if engine.take_chooser(live.realm).is_some() {
                                out.file_chooser = Some(r.clone());
                            }
                        }
                        Action::Hover(_) => engine.hover(live.realm, node, point),
                        Action::Type(_, text) => {
                            if !engine.takes_text(live.realm, node)
                                && let Some(range) = engine.stated_range(live.realm, node)
                            {
                                let Ok(asked) = text.trim().parse::<f64>() else {
                                    return Err(ActionError::Malformed {
                                        target: r.clone(),
                                        kind: "number".into(),
                                        example: "a number, for example 7.5".into(),
                                    });
                                };
                                let (at, env) = ((live.realm, node), self.session.env());
                                out.became = super::range::set(&mut engine, env, at, range, asked)
                                    .map_err(|()| ActionError::NotActionable {
                                        target: r.clone(),
                                        reason: Reason::NoKeys,
                                    })?;
                                drop(engine);
                                return self.after(frame, &live, errors, out);
                            }
                            if !engine.takes_text(live.realm, node) {
                                let (at, env) = ((live.realm, node), self.session.env());
                                if text.is_empty()
                                    || text.starts_with("secret://")
                                    || !super::cell::is_cell(&engine, at)
                                    || !super::cell::write(&mut engine, env, at, point, text)
                                {
                                    return Err(ActionError::NotActionable {
                                        target: r.clone(),
                                        reason: Reason::NotEditable,
                                    });
                                }
                                out.became = Some("typed with the keys, then Enter".into());
                                drop(engine);
                                return self.after(frame, &live, errors, out);
                            }
                            if !text.starts_with("secret://")
                                && let Some((kind, example)) =
                                    engine.malformed(live.realm, node, text)
                            {
                                return Err(ActionError::Malformed {
                                    target: r.clone(),
                                    kind: kind.into(),
                                    example: example.into(),
                                });
                            }
                            Self::admit_entry(&live, &mut engine, Some(node), text, false)?;
                            match text.strip_prefix("secret://") {
                                // A secret is filled at once, as a password manager fills it:
                                // no keystrokes, so the page never holds part of it.
                                Some(name) => {
                                    let origin = self.frame_origin(frame);
                                    let v = self
                                        .session
                                        .env()
                                        .secret(name, &origin)
                                        .map_err(|e| ActionError::Secret(e.to_string()))?;
                                    self.session.keep_secret(v.clone(), text.clone());
                                    engine.fill_secret(live.realm, node, &v);
                                }
                                None => {
                                    let env = self.session.env();
                                    let typed =
                                        engine.type_text(live.realm, node, text, env, is_password);
                                    out.became = halted(typed, text).or_else(|| {
                                        engine
                                            .took_another(live.realm, node, text)
                                            .map(|v| format!("it is at {v}, the nearest it takes"))
                                    });
                                }
                            }
                        }
                        Action::Select(_, values) if !engine.is_select(live.realm, node) => {
                            let text = values.join(" ");
                            let places = engine.select_text(live.realm, node, &text);
                            if places > 1 {
                                out.became = Some(format!("the first of {places} places"));
                            }
                            if places == 0 {
                                return Err(ActionError::NoSuchText {
                                    target: r.clone(),
                                    role: self
                                        .target_of(action)
                                        .map_or_else(|| "element".into(), |(_, t)| t.role),
                                    editable: engine.takes_text(live.realm, node)
                                        || engine.stated_range(live.realm, node).is_some(),
                                    starts: engine.text_start(live.realm, node, 60),
                                    text,
                                });
                            }
                        }
                        Action::Select(_, values) => {
                            if values.len() > 1 && !engine.takes_several(live.realm, node) {
                                return Err(ActionError::NotActionable {
                                    target: r.clone(),
                                    reason: Reason::OneOption,
                                });
                            }
                            match engine.select(live.realm, node, values) {
                                Ok(()) => {}
                                Err(pageon_js::NotSelected::Missing(missing)) => {
                                    return Err(ActionError::NoSuchOption {
                                        target: r.clone(),
                                        missing,
                                        available: engine.option_labels(live.realm, node),
                                    });
                                }
                                Err(pageon_js::NotSelected::Disabled(option)) => {
                                    return Err(ActionError::NotActionable {
                                        target: r.clone(),
                                        reason: Reason::OptionDisabled { option },
                                    });
                                }
                                Err(pageon_js::NotSelected::Several(option, values)) => {
                                    return Err(ActionError::NotActionable {
                                        target: r.clone(),
                                        reason: Reason::SeveralOptions { option, values },
                                    });
                                }
                            }
                        }
                        _ => {}
                    }
                }
                self.after(frame, &live, errors, out)
            }
        }
    }

    /// The names of the fields for text that `action` sends empty with their form, of those the
    /// agent has a ref for.
    fn empty_beside(&mut self, action: &Action) -> Vec<String> {
        let at = match action {
            Action::Click(r) => self.locate(r).ok(),
            Action::Press(keys) if keys.ends_with("Enter") => {
                let frame = self.focused_frame();
                let live = self.live(frame).ok();
                live.and_then(|l| l.engine.borrow().focused(l.realm))
                    .map(|node| (frame, node))
            }
            _ => None,
        };
        let Some((frame, node)) = at else {
            return Vec::new();
        };
        let Ok(live) = self.live(frame) else {
            return Vec::new();
        };
        let empty = live.engine.borrow_mut().empty_beside(live.realm, node);
        let nav = crate::capture::frame_documents(&self.doc)
            .get(frame)
            .and_then(|d| d.as_ref().map(|d| d.nav));
        let (Some(nav), Some(lines)) = (nav, self.episode.last_lines()) else {
            return Vec::new();
        };
        let refs = empty.into_iter().filter_map(|n| {
            let backend = crate::capture::backend(frame, n);
            self.episode.ref_of(&format!("F{frame}"), nav, backend)
        });
        refs.filter_map(|r| {
            crate::workflow::target_in(lines.iter().map(|l| l.text.as_str()), &r).map(|t| t.name)
        })
        .filter(|name| !name.is_empty())
        .collect()
    }

    /// What would have an effect where a click on `r` has none.
    fn instead(&mut self, r: &str) -> Option<String> {
        let (frame, node) = self.locate(r).ok()?;
        let doc = self.frame_document(frame)?;
        let dom = doc.dom();
        if dom.get(node)?.is_html("select") {
            return Some("choose one of its options with select".into());
        }
        let others = crate::capture::Others::of(doc);
        let around = std::iter::successors(Some(node), |&n| dom.flat_parent(n));
        around
            .filter_map(|id| Some((id, dom.get(id)?)))
            .find_map(|(id, n)| {
                let how = match (others.right(n, id), others.double(n, id)) {
                    (true, true) => "a right or a double click",
                    (true, false) => "a right click",
                    (false, true) => "a double click",
                    _ => return None,
                };
                Some(format!("it takes {how}"))
            })
    }

    /// Whether `r` is a radio button, or a dropdown or a list that a page made itself, not a
    /// `<select>`.
    /// A menu is none: its items are commands, which are clicked (and which a plugin that
    /// watches clicks sees).
    fn opens_a_list(&mut self, r: &str) -> bool {
        let Ok((frame, node)) = self.locate(r) else {
            return false;
        };
        let line = self.line_of(r);
        self.frame_document(frame)
            .and_then(|d| {
                d.dom().get(node).map(|n| {
                    (
                        n.is_html("select"),
                        n.attr("aria-haspopup").map(str::to_owned),
                    )
                })
            })
            .is_some_and(|(native, popup)| {
                let role = line.split(' ').next().unwrap_or_default();
                let made = matches!(role, "combobox" | "listbox" | "radio")
                    || popup.is_some_and(|p| matches!(p.as_str(), "listbox" | "tree"));
                !native && made
            })
    }

    /// The line of `r` in the view of the page as it is now.
    fn line_of(&mut self, r: &str) -> String {
        let capture = self.capture();
        let all = self.episode.elements(&capture);
        let line = all.into_iter().find(|e| e.reference == r).map(|e| e.line);
        line.unwrap_or_default()
    }

    /// Chooses in a list that a page made itself, as a person does: open it, type to narrow it
    /// when it does not show the option, and click the option. In a group of radio buttons the
    /// options are the buttons.
    fn choose(&mut self, r: &str, values: &[String], out: &mut Outcome) -> Result<(), ActionError> {
        if values.len() > 1 && self.line_of(r).starts_with("radio ") {
            return Err(ActionError::NotActionable {
                target: r.into(),
                reason: Reason::OneOption,
            });
        }
        for value in values {
            let mut options = self.list_options(r);
            if !self.shows_its_list(r) {
                self.run(&Action::Click(r.into()), out)?;
                options = self.list_options(r);
            }
            let wanted = crate::verify::normal(value);
            let named = |options: &[(String, String)]| -> Vec<String> {
                let same = options
                    .iter()
                    .filter(|(_, n)| crate::verify::normal(n) == wanted);
                same.map(|(r, _)| r.clone()).collect()
            };
            let mut found = named(&options);
            if found.is_empty() && self.takes_typing(r) {
                self.run(&Action::Type(r.into(), value.clone()), out)?;
                let narrowed = self.list_options(r);
                found = named(&narrowed);
                if !narrowed.is_empty() {
                    options = narrowed;
                }
            }
            match found.as_slice() {
                [one] => self.run(&Action::Click(one.clone()), out)?,
                [] => {
                    return Err(ActionError::NoSuchOption {
                        target: r.into(),
                        missing: vec![value.clone()],
                        available: options.into_iter().map(|(_, n)| self.redact(n)).collect(),
                    });
                }
                _ => {
                    return Err(ActionError::AmbiguousName {
                        target: value.clone(),
                        choices: found,
                    });
                }
            }
            if out.navigated.is_some() {
                break;
            }
        }
        Ok(())
    }

    /// Whether the list of `r` is open, or `r` is the list.
    fn shows_its_list(&mut self, r: &str) -> bool {
        if matches!(self.line_of(r).split(' ').next(), Some("listbox" | "radio")) {
            return true;
        }
        let Ok((frame, node)) = self.locate(r) else {
            return false;
        };
        self.frame_document(frame).is_some_and(|d| {
            let n = d.dom().get(node);
            n.is_some_and(|n| n.attr("aria-expanded") == Some("true"))
        })
    }

    fn takes_typing(&mut self, r: &str) -> bool {
        let Ok((frame, node)) = self.locate(r) else {
            return false;
        };
        self.live(frame)
            .is_ok_and(|l| l.engine.borrow_mut().takes_text(l.realm, node))
    }

    /// The refs and names of the options that `r` shows now: those in it or in the list it
    /// names, else every option in its document. Those of a radio button are its group.
    fn list_options(&mut self, r: &str) -> Vec<(String, String)> {
        let Ok((frame, node)) = self.locate(r) else {
            return Vec::new();
        };
        let capture = self.capture();
        let all = self.episode.elements(&capture);
        let radio = all
            .iter()
            .any(|e| e.reference == r && e.line.starts_with("radio "));
        let options: Vec<_> = all
            .into_iter()
            .filter_map(|e| {
                let (role, r, name) = crate::workflow::element(&e.line)?;
                let option = match role.as_str() {
                    "option" | "treeitem" => !radio,
                    "radio" => radio,
                    _ => false,
                };
                let (at, id) = self.doc.node_for(&e.target).filter(|_| option)?;
                (at == frame).then_some((id, r, name))
            })
            .collect();
        let Some(doc) = self.frame_document(frame) else {
            return Vec::new();
        };
        let dom = doc.dom();
        if radio {
            let group = radio_group(dom, node);
            let own = options.into_iter().filter(|(id, ..)| group.contains(id));
            return own.map(|(_, r, n)| (r, n)).collect();
        }
        let ids = dom
            .get(node)
            .and_then(|n| n.attr("aria-controls").or(n.attr("aria-owns")));
        let mut lists: Vec<_> = ids
            .unwrap_or_default()
            .split_whitespace()
            .filter_map(|id| dom.find_by_id(dom.root(), id))
            .collect();
        lists.push(node);
        let inside = |id| dom.ancestors(id).any(|a| lists.contains(&a));
        let own = options.iter().any(|(id, ..)| inside(*id));
        let kept = options.iter().filter(|(id, ..)| !own || inside(*id));
        kept.map(|(_, r, n)| (r.clone(), n.clone())).collect()
    }

    /// `eval EXPR`: evaluated in the main document's isolated world `pageon-exec` (its DOM,
    /// cookies and same-origin `fetch`; never the page's script globals), settled like any
    /// action; a promise is awaited within the settle window. The value is page data.
    pub(super) fn eval(&mut self, expr: &str, out: &mut Outcome) -> Result<(), ActionError> {
        let live = self.live(0)?;
        let errors = self.frame_errors(0);
        let (world, ran) = {
            let mut engine = live.engine.borrow_mut();
            let world = engine
                .world(live.realm, "pageon-exec")
                .map_err(ActionError::Script)?;
            let ran = engine.evaluate(world, expr);
            (world, ran)
        };
        let settled = self.after(0, &live, errors, out);
        let handle = ran.map_err(|t| ActionError::Script(page_text(&t.text)))?;
        settled?;
        if out.navigated.is_some() {
            out.value = Some("undefined".into());
            return Ok(());
        }
        let mut engine = live.engine.borrow_mut();
        let value = match engine.promise_state(world, handle) {
            pageon_js::PromiseState::NotPromise => handle,
            pageon_js::PromiseState::Fulfilled(v) => v,
            pageon_js::PromiseState::Rejected(e) => {
                let why = engine
                    .describe(world, e, false)
                    .ok()
                    .and_then(|d| {
                        d.get("description")
                            .or(d.get("value"))
                            .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_string))
                    })
                    .unwrap_or_else(|| "rejected".into());
                let why = why.lines().next().unwrap_or_default().to_string();
                return Err(ActionError::Script(format!(
                    "rejected: {}",
                    page_text(&why)
                )));
            }
            pageon_js::PromiseState::Pending => {
                return Err(ActionError::Script(format!(
                    "the promise did not settle within {} ms",
                    self.options.settle_ms
                )));
            }
        };
        let d = engine
            .describe(world, value, true)
            .map_err(ActionError::Script)?;
        let text = match d.get("value") {
            Some(serde_json::Value::String(s)) => s.clone(),
            Some(v) if d.get("type").and_then(serde_json::Value::as_str) != Some("undefined") => {
                v.to_string()
            }
            _ => d
                .get("description")
                .or(d.get("unserializableValue"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or(
                    d.get("type")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("undefined"),
                )
                .to_string(),
        };
        out.value = Some(self.redact(cut_chars(&text, 50_000)));
        Ok(())
    }

    /// Adds a step to the wait that goes on, which is one line of the next observation.
    fn note_wait(&mut self, step: &Outcome) {
        let (all, mut told) = match self.waited.take() {
            None => (step.clone(), false),
            Some((mut all, told)) => {
                let is_wait = all.action.starts_with("wait ");
                all.absorb(step.clone());
                let ms = all.settled.virtual_ms;
                let action = if is_wait {
                    Action::Wait(ms)
                } else {
                    Action::Await(ms)
                };
                all.action = action.to_string();
                (all, told)
            }
        };
        let line = all.to_string();
        if told {
            self.episode.note_again(line);
        } else if !all.no_effect {
            // What an action's expectations waited for has a line once something happened.
            self.episode.note(line);
            told = true;
        }
        self.waited = Some((all, told));
    }

    /// Lets `ms` of the page's time pass in every document.
    pub(super) fn pass(&mut self, ms: u64, out: &mut Outcome) -> Result<(), ActionError> {
        self.pass_by(ms, pageon_js::Engine::wait, out)
    }

    /// The same, as `run` lets it pass in one.
    fn pass_by(
        &mut self,
        ms: u64,
        run: impl Fn(&mut pageon_js::Engine, u64, &dyn pageon_env::Env) -> pageon_js::Settled,
        out: &mut Outcome,
    ) -> Result<(), ActionError> {
        let live = self.live(0)?;
        // Every document waits as long, whatever its origin.
        let page = self.doc.page.clone();
        let engines = page.iter().flat_map(|p| p.all());
        let ends = engines.map(|e| {
            let e = e.borrow();
            (e.id(), e.now() + ms as f64)
        });
        let ends = ends.collect();
        let mut left = ms;
        for turn in 0.. {
            if let Some(p) = &page {
                p.hold(turn < MAX_HELD);
            }
            let (s, held) = {
                let mut e = live.engine.borrow_mut();
                (run(&mut e, left, self.session.env()), e.held())
            };
            if let Some(p) = &page {
                p.hold(false);
            }
            left = left.saturating_sub(s.virtual_ms);
            if !held {
                break;
            }
            // Cut short for a frame or a message; the rest of the time follows.
            self.run_frames(Ends::new(), 0.0, out);
        }
        self.run_frames(ends, ms as f64, out);
        out.settled = Settle {
            virtual_ms: ms,
            pending_timers: live.engine.borrow().pending_timers(),
        };
        self.finish(0, &live, out)?;
        if out.navigated.is_none()
            && let Some(nav) = self.late_refresh(0)
        {
            self.doc.refreshed = true;
            let client = self.doc.client.clone();
            return self.navigate(client.as_ref(), &nav, mode_of(&nav), out);
        }
        Ok(())
    }

    /// After input: settle, then collect what the page asked for and follow a navigation.
    pub(super) fn after(
        &mut self,
        frame: usize,
        live: &Rc<LiveDoc>,
        errors_before: usize,
        out: &mut Outcome,
    ) -> Result<(), ActionError> {
        let window = self.options.settle_ms as f64;
        self.after_within(frame, live, errors_before, out, window)
    }

    /// [`after`](Self::after), settling within `window` ms of virtual time.
    pub(super) fn after_within(
        &mut self,
        frame: usize,
        live: &Rc<LiveDoc>,
        errors_before: usize,
        out: &mut Outcome,
        window: f64,
    ) -> Result<(), ActionError> {
        let start = live.engine.borrow().now();
        let page = self.doc.page.clone();
        let others: Vec<_> = page
            .iter()
            .flat_map(|p| {
                p.engines
                    .borrow()
                    .values()
                    .filter(|e| !Rc::ptr_eq(e, &live.engine))
                    .map(|e| (e.clone(), e.borrow().errors().len()))
                    .collect::<Vec<_>>()
            })
            .collect();
        if let Some(page) = &page {
            let mut ends = Ends::new();
            let acted = vec![live.engine.clone()];
            // Frames the action's scripts added or sent elsewhere: loaded as browsers load them.
            if page.settle(self.session.env(), &mut ends, window, acted) {
                self.run_frames(ends, window, out);
            }
        } else {
            let env = self.session.env();
            live.engine.borrow_mut().settle(window, env);
        }
        {
            let e = live.engine.borrow();
            out.settled = Settle {
                virtual_ms: (e.now() - start).max(0.0) as u64,
                pending_timers: e.pending_timers(),
            };
        }
        // Tools the page said are still coming (`waitForToolsUntil`): waited for, bounded.
        let engines: Vec<_> = std::iter::once(live.engine.clone())
            .chain(others.iter().map(|(e, _)| e.clone()))
            .collect();
        let waited = crate::frames::settle_tools(&engines, page.as_deref(), self.session.env());
        if waited > 0 {
            out.settled.virtual_ms += waited;
            out.settled.pending_timers = live.engine.borrow().pending_timers();
        }
        let errors_doc = {
            let engine = live.engine.borrow();
            engine.errors()
        };
        out.errors
            .extend(errors_doc.into_iter().skip(errors_before));
        // Engines of frames that came in have none from before.
        for e in page.iter().flat_map(|p| p.all()) {
            if !Rc::ptr_eq(&e, &live.engine) {
                let before = others.iter().find(|(o, _)| Rc::ptr_eq(o, &e));
                let before = before.map_or(0, |(_, n)| *n);
                out.errors
                    .extend(e.borrow().errors().into_iter().skip(before));
            }
        }
        self.finish(frame, live, out)
    }

    /// Loads the frames the page asked for and settles it until `ends` (`window` ms for engines
    /// without one), then keeps what the frames brought: files, and where the tab is sent.
    fn run_frames(&mut self, ends: Ends, window: f64, out: &mut Outcome) {
        let Some(page) = self.doc.page.clone() else {
            return;
        };
        let net = self.session.net().clone();
        let env = self.session.env();
        let went = crate::frames::run(&mut self.doc, &page, env, &net, &self.options, ends, window);
        out.frames.extend(went.frames.into_iter().map(|(_, m)| m));
        self.sent = went.tab.or(self.sent.take());
        self.keep_files(&page, out);
    }

    /// Takes the files at the addresses of frames as downloads of the tab.
    pub(super) fn keep_files(&mut self, page: &crate::frames::Page, out: &mut Outcome) {
        out.downloads_more += page.downloads_more.take();
        for mut d in std::mem::take(&mut *page.downloads.borrow_mut()) {
            d.handle = format!("download:{}", self.downloads.len() + 1);
            if out.downloads.len() < pageon_js::MAX_PER_ACTION {
                out.downloads.push(d.clone());
                self.downloads.push(d);
            } else {
                out.downloads_more += 1;
            }
        }
    }

    pub(super) fn finish(
        &mut self,
        frame: usize,
        live: &Rc<LiveDoc>,
        out: &mut Outcome,
    ) -> Result<(), ActionError> {
        let (mut nav, dialogs, popups) = live.engine.borrow_mut().take_requests(live.realm);
        let blocked = live.engine.borrow_mut().take_blocked(live.realm);
        let (dialogs_more, popups_more) = live.engine.borrow_mut().take_dropped(live.realm);
        out.dialogs_more += dialogs_more;
        out.popups_more += popups_more;
        out.dialogs.extend(dialogs);
        let page = self.doc.page.as_ref();
        let popup = page.and_then(|p| p.frames.borrow_mut().popup.take());
        // The window that opens is the first one reported.
        let at = if popup.is_some() { 0 } else { out.popups.len() };
        out.popups.splice(at..at, popups);
        if let Some(p) = popup {
            self.pending = Some(Pending {
                place: Place {
                    windows: self.place.windows.clone(),
                    id: p.window,
                },
                shows: Shows::Request(Box::new(p.client), p.request),
                outcome: None,
            });
        }
        refresh(&mut self.doc);
        if !blocked.is_empty() {
            self.report_invalid(frame, blocked, out);
        }
        self.apply_history(out);
        // Where a frame sent the tab, or its own document asked to go.
        if frame != 0 {
            nav = self
                .doc
                .live
                .as_ref()
                .and_then(|l| l.engine.borrow_mut().take_navigation(l.realm));
        }
        let (initiator, nav) = match (self.sent.take(), nav) {
            (Some((client, nav)), _) => (Some(client), nav),
            (None, Some(nav)) => (self.doc.client.clone(), nav),
            (None, None) => return Ok(()),
        };
        let mode = mode_of(&nav);
        self.navigate(initiator.as_ref(), &nav, mode, out)
    }

    /// Lists the fields whose validation blocked a submission, with the agent's refs and their
    /// accessible names.
    pub(super) fn report_invalid(
        &self,
        frame: usize,
        blocked: Vec<pageon_js::Blocked>,
        out: &mut Outcome,
    ) {
        let docs = crate::capture::frame_documents(&self.doc);
        let Some(Some(doc)) = docs.get(frame) else {
            return;
        };
        let composed = doc.dom().has_shadow().then(|| doc.dom().composed().dom);
        let dom = composed.as_ref().unwrap_or(doc.dom());
        // Names as the agent sees them: text hidden by CSS is not part of a name.
        let layout = doc.layout();
        let tree = pageon_ax::Tree::build(dom, layout.error().is_none().then_some(&layout));
        let mut seen = std::collections::HashSet::new();
        let fields: Vec<&pageon_js::Blocked> =
            blocked.iter().filter(|b| seen.insert(b.node)).collect();
        out.invalid_more += fields.len().saturating_sub(MAX_INVALID);
        for b in fields.into_iter().take(MAX_INVALID) {
            // A component is reported by the field the agent types into (its anchor), unless
            // the component itself has a name.
            let own = tree.name(b.node).unwrap_or_default();
            let node = if own.is_empty() { b.focus } else { b.node };
            let backend = crate::capture::backend(frame, node);
            let target = self
                .episode
                .ref_of(&format!("F{frame}"), doc.nav, backend)
                .or_else(|| {
                    self.episode.ref_of(
                        &format!("F{frame}"),
                        doc.nav,
                        crate::capture::backend(frame, b.node),
                    )
                });
            let name = tree.name(node).unwrap_or_default().to_string();
            out.invalid.push(InvalidField {
                target,
                name: pageon_agent::quote::clip(&name, 100),
                message: pageon_agent::quote::clip(&b.message, 300),
                page_data: b.page_set,
            });
        }
    }
}

/// The radio buttons of the group of `node`: those a browser lets one of be checked, or what the
/// nearest `radiogroup` holds when the page made them itself.
fn radio_group(dom: &pageon_dom::Dom, node: NodeId) -> Vec<NodeId> {
    let named = |id, role| dom.get(id).is_some_and(|n| n.attr("role") == Some(role));
    if dom.get(node).is_some_and(|n| n.is_html("input")) {
        return pageon_dom::forms::radio_group(dom, node);
    }
    let Some(group) = dom.ancestors(node).find(|a| named(*a, "radiogroup")) else {
        return vec![node];
    };
    dom.traverse(group)
        .filter_map(|e| match e {
            pageon_dom::Edge::Enter(d) if named(d, "radio") => Some(d),
            _ => None,
        })
        .collect()
}
