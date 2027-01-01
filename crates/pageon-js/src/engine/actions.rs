//! What a person does: pointer, keyboard, forms, clipboard and scrolling.

use super::*;
use crate::DragTo;

/// What a widget the page made says about its value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StatedRange {
    /// The value.
    pub now: f64,
    /// The least, if stated.
    pub min: Option<f64>,
    /// The most, if stated.
    pub max: Option<f64>,
    /// It moves to the left and right, not up and down.
    pub sideways: bool,
}

/// How typing ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Typed {
    /// All of it is typed.
    All,
    /// No field had the focus: the keys went to the page.
    Nowhere,
    /// It ended after this many characters.
    Stopped(usize, Halt),
}

/// Why typing stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Halt {
    /// The focus went to a field that the caller refuses.
    Refused,
    /// No field had the focus any more.
    NoField,
    /// A script of the page did not end.
    Script,
}

/// Whether typed text may not go to a field.
pub type Refuses = fn(&pageon_dom::Dom, NodeId) -> bool;

/// A frame of the page's clock.
const FRAME_MS: u64 = 16;
/// The moves of a drag.
const DRAG_MOVES: u32 = 4;
/// How many frames a target that scrolls away may take until it stands still.
const DRAG_PATIENCE: u32 = 60;

impl Engine {
    /// Runs one input task (`f` gets the realm's call context) under the time limit, with a
    /// microtask checkpoint; `None` if the realm is gone or the engine is exhausted.
    pub(crate) fn input<T>(
        &mut self,
        realm: usize,
        what: &str,
        f: impl FnOnce(&mut Cx<'_, '_, '_>) -> crate::cv::R<T>,
    ) -> Option<T> {
        if self.exhausted() || realm >= self.realms.len() {
            return None;
        }
        let _c = crate::realm::cause("input");
        let (out, fired) = self.guarded(|e| e.with_cx(realm, f));
        self.terminated(fired, what);
        out.and_then(Result::ok)
    }

    /// Records a user activation (HTML's transient activation): trusted clicks, keys and
    /// selections.
    pub(super) fn activate(&self, realm: usize) {
        if let Some(r) = self.realm(realm) {
            let now = self.shared.borrow().now - r.origin.get();
            let mut st = r.st.borrow_mut();
            st.history.activated_at = Some(now);
            st.history.opened_window = false;
        }
    }

    /// A trusted click on an element, at `point` (viewport coordinates; default its centre):
    /// pointer, mouse, focus, click, then its default action. `false` when the click did not
    /// reach it: it moved or went away while the button was down.
    pub fn click(&mut self, realm: usize, node: NodeId, point: Option<(f64, f64)>) -> bool {
        self.activate(realm);
        self.input(realm, "click", |cx| {
            crate::dom::input::click(cx, node, point)
        })
        .unwrap_or(true)
    }

    /// Whether `node` is an enabled file input, and whether it takes several files.
    pub fn file_input(&self, realm: usize, node: NodeId) -> Option<bool> {
        let r = self.realm(realm)?;
        let dom = r.dom.borrow();
        let n = dom.get(node)?;
        (n.is_html("input")
            && pageon_dom::forms::input_type(&dom, node) == "file"
            && !pageon_dom::forms::disabled(&dom, node))
        .then(|| n.attr("multiple").is_some())
    }

    /// The file input whose chooser the last activation opened, if any (cleared).
    pub fn take_chooser(&mut self, realm: usize) -> Option<NodeId> {
        self.realm(realm)?.st.borrow_mut().chooser.take()
    }

    /// Puts files into a file input as a person picking them does (`input`, `change`).
    /// Each file is `(name, type, bytes, lastModified ms)`.
    pub fn set_files(
        &mut self,
        realm: usize,
        node: NodeId,
        files: Vec<(String, String, Vec<u8>, i64)>,
    ) {
        self.activate(realm);
        let files = files
            .into_iter()
            .map(|(n, t, b, m)| crate::dom::blobs::BlobData::file(n, t, b, m))
            .collect();
        let _ = self.input(realm, "upload", |cx| {
            crate::dom::input::set_files(cx, node, files)
        });
    }

    /// Run focus handlers before the caller checks the final destination of an edit.
    pub fn focus_for_entry(&mut self, realm: usize, node: NodeId) -> bool {
        self.activate(realm);
        self.input(realm, "focus", |cx| {
            crate::dom::event_target::move_focus(cx, Some(node))?;
            Ok(cx.dom().focused() == Some(node) && crate::dom::input::takes_text(cx, node))
        })
        .unwrap_or(false)
    }

    /// The value and limits of a widget the page made: a slider, a number or a divider that says
    /// its value and takes keys. `None` for anything else, an input too.
    pub fn stated_range(&self, realm: usize, node: NodeId) -> Option<StatedRange> {
        let r = self.realm(realm)?;
        let dom = r.dom.borrow();
        let n = dom.get(node)?;
        let role = dom.aria(node, "role")?.split_ascii_whitespace().next()?;
        if n.is_html("input") || !matches!(role, "slider" | "spinbutton" | "separator") {
            return None;
        }
        let read = |name| {
            let v = dom.aria(node, name)?.trim().parse::<f64>().ok()?;
            v.is_finite().then_some(v)
        };
        let upright = dom.aria(node, "aria-orientation");
        Some(StatedRange {
            now: read("aria-valuenow")?,
            min: read("aria-valuemin"),
            max: read("aria-valuemax"),
            // A divider between two panes side by side stands upright and moves sideways.
            sideways: match role {
                "slider" => upright != Some("vertical"),
                "separator" => upright == Some("vertical"),
                _ => false,
            },
        })
    }

    /// Gives `node` the focus; `false`: it does not take it.
    pub fn focus(&mut self, realm: usize, node: NodeId) -> bool {
        self.activate(realm);
        self.input(realm, "focus", |cx| {
            crate::dom::event_target::move_focus(cx, Some(node))?;
            Ok(cx.dom().focused() == Some(node))
        })
        .unwrap_or(false)
    }

    /// The number in a slider or number field after `text` was typed into it, when it is
    /// another one: the field has limits and steps of its own.
    pub fn took_another(&self, realm: usize, node: NodeId, text: &str) -> Option<String> {
        let asked = text.trim().parse::<f64>().ok()?;
        let r = self.realm(realm)?;
        let dom = r.dom.borrow();
        let range = dom.get(node)?.is_html("input")
            && dom.get(node)?.attr("type")?.eq_ignore_ascii_case("range");
        let now = pageon_dom::forms::value(&dom, node);
        let now = pageon_dom::forms::sanitize(&dom, node, &now);
        (range && now.parse::<f64>().ok()? != asked).then_some(now)
    }

    /// What to write into a field whose type takes only values of one format, when `text` is
    /// no such value: the format's name and an example.
    pub fn malformed(
        &self,
        realm: usize,
        node: NodeId,
        text: &str,
    ) -> Option<(&'static str, &'static str)> {
        let r = self.realm(realm)?;
        pageon_dom::forms::malformed(&r.dom.borrow(), node, text)
    }

    /// Whether a `<select>` takes several options.
    pub fn takes_several(&self, realm: usize, node: NodeId) -> bool {
        self.realm(realm).is_some_and(|r| {
            r.dom
                .borrow()
                .get(node)
                .is_some_and(|n| n.attr("multiple").is_some())
        })
    }

    /// Gives the page its turn between two inputs of one action: what is due runs, and the
    /// next animation frame when the page asked for one.
    fn turn(&mut self, env: &dyn pageon_env::Env) {
        self.wait(1, env);
        let frame = {
            let sh = self.shared.borrow();
            let next = sh.timers.iter().find(|(_, t)| t.frame);
            next.map(|(due, _)| due.0 as f64 / 1000.0 - sh.now)
        };
        if let Some(ms) = frame.filter(|ms| *ms > 0.0) {
            self.wait((ms.ceil() as u64).min(FRAME_MS), env);
        }
    }

    /// Replaces an editable element's text, typing it key by key. As a person's keys do, each
    /// goes to the field that has the focus then; typing stops at one that `refuses`.
    pub fn type_text(
        &mut self,
        realm: usize,
        node: NodeId,
        text: &str,
        env: &dyn pageon_env::Env,
        refuses: Refuses,
    ) -> Typed {
        self.activate(realm);
        let set = self.input(realm, "type", |cx| {
            crate::dom::input::type_over(cx, node, text)
        });
        match set {
            Some(false) => self.type_keys(realm, text, env, refuses),
            Some(true) => Typed::All,
            None => Typed::Stopped(0, Halt::Script),
        }
    }

    /// Types into the fields that have the focus, then commits the last one.
    fn type_keys(
        &mut self,
        realm: usize,
        text: &str,
        env: &dyn pageon_env::Env,
        refuses: Refuses,
    ) -> Typed {
        for (i, ch) in text.chars().enumerate() {
            if i > 0 {
                self.turn(env);
            }
            let Some(el) = self.focused_field(realm) else {
                return Typed::Stopped(i, Halt::NoField);
            };
            if self.refused(realm, refuses) {
                return Typed::Stopped(i, Halt::Refused);
            }
            let key = self.input(realm, "type", |cx| crate::dom::input::type_key(cx, el, ch));
            if key.is_none() {
                return Typed::Stopped(i, Halt::Script);
            }
        }
        if let Some(el) = self.focused_field(realm) {
            let _ = self.input(realm, "type", |cx| crate::dom::input::commit(cx, el));
        }
        Typed::All
    }

    /// The field for text that has the focus.
    fn focused_field(&mut self, realm: usize) -> Option<NodeId> {
        self.focused(realm)
            .filter(|&f| self.editable(realm, f).is_some())
    }

    fn refused(&self, realm: usize, refuses: Refuses) -> bool {
        self.realm(realm).is_some_and(|r| {
            let dom = r.dom.borrow();
            dom.focused().is_some_and(|f| refuses(&dom, f))
        })
    }

    /// Presses a key on the focused element.
    pub fn press(&mut self, realm: usize, key: &str) {
        self.activate(realm);
        let _ = self.input(realm, "press", |cx| crate::dom::input::press(cx, key));
    }

    /// Dispatches a trusted click with the chosen button, count (1–3) and modifiers.
    pub fn click_ex(
        &mut self,
        realm: usize,
        node: NodeId,
        point: Option<(f64, f64)>,
        kind: crate::dom::input::ClickKind,
    ) {
        self.activate(realm);
        let _ = self.input(realm, "click", |cx| {
            crate::dom::input::click_ex(cx, node, point, kind)
        });
    }

    /// Presses a chord (modifiers and a key) on the focused element.
    pub fn press_chord(&mut self, realm: usize, mods: crate::dom::input::Mods, key: &str) {
        self.activate(realm);
        let _ = self.input(realm, "press", |cx| {
            crate::dom::input::press_chord(cx, mods, key)
        });
    }

    /// Holds a chord down (`repeat`: an auto-repeat `keydown`) or releases it.
    pub fn key_hold(
        &mut self,
        realm: usize,
        mods: crate::dom::input::Mods,
        key: &str,
        down: bool,
        repeat: bool,
    ) {
        if down && !repeat {
            self.activate(realm);
        }
        let _ = self.input(realm, "press", |cx| {
            crate::dom::input::key_hold(cx, mods, key, down, repeat)
        });
    }

    /// Replaces the whole value and fires input and change events without keystrokes.
    pub fn fill(&mut self, realm: usize, node: NodeId, value: &str) {
        self.activate(realm);
        let _ = self.input(realm, "fill", |cx| crate::dom::input::fill(cx, node, value));
    }

    /// Fills a vault value and prevents copying it from the field to the clipboard.
    pub fn fill_secret(&mut self, realm: usize, node: NodeId, value: &str) {
        self.activate(realm);
        let _ = self.input(realm, "fill", |cx| {
            crate::dom::input::fill_secret(cx, node, value)
        });
    }

    /// Gives the page the session clipboard (before an action).
    pub fn set_clipboard(&mut self, clip: Option<crate::dom::editing::Clip>) {
        let mut sh = self.shared.borrow_mut();
        sh.clipboard = clip;
        sh.clipboard_changed = false;
    }

    /// What the page put on the clipboard since [`Engine::set_clipboard`], if it changed it.
    pub fn take_clipboard(&mut self) -> Option<Option<crate::dom::editing::Clip>> {
        let mut sh = self.shared.borrow_mut();
        std::mem::take(&mut sh.clipboard_changed).then(|| sh.clipboard.clone())
    }

    /// Whether the page asked since then for a text on the clipboard that it did not copy.
    pub fn clipboard_kept(&mut self) -> bool {
        std::mem::take(&mut self.shared.borrow_mut().clipboard_kept)
    }

    /// Selects the first occurrence of `text` and returns false if absent.
    pub fn select_text(&mut self, realm: usize, node: NodeId, text: &str) -> bool {
        self.activate(realm);
        self.input(realm, "select", |cx| {
            crate::dom::input::select_text(cx, node, text)
        })
        .unwrap_or(false)
    }

    /// Pastes `text` (put on the clipboard first) into `node` at the end of its content, or
    /// into the focused element; `false` when nothing editable takes it.
    pub fn paste(&mut self, realm: usize, node: Option<NodeId>, text: &str) -> bool {
        self.activate(realm);
        self.input(realm, "paste", |cx| {
            if let Some(n) = node {
                crate::dom::event_target::move_focus(cx, Some(n))?;
                crate::dom::editing::caret_to_end(cx, n)?;
            }
            let focused = cx.dom().focused();
            let editable = focused.is_some_and(|f| crate::dom::input::editable(cx, f).is_some());
            crate::dom::input::paste_text(cx, text)?;
            Ok(editable)
        })
        .unwrap_or(false)
    }

    /// Whether `node` is a `<select>`.
    pub fn is_select(&self, realm: usize, node: NodeId) -> bool {
        self.realm(realm).is_some_and(|r| {
            r.dom
                .borrow()
                .get(node)
                .is_some_and(|n| n.is_html("select"))
        })
    }

    /// The start of an element's text, at most `max` characters.
    pub fn text_start(&self, realm: usize, node: NodeId, max: usize) -> String {
        self.realm(realm).map_or_else(String::new, |r| {
            let t = r.dom.borrow().text(node);
            pageon_agent_text(&t, max)
        })
    }

    /// The focused element of a realm, if any.
    pub fn focused(&self, realm: usize) -> Option<NodeId> {
        self.realm(realm).and_then(|r| r.dom.borrow().focused())
    }

    /// Whether the focused element of a realm takes text.
    pub fn focused_editable(&mut self, realm: usize) -> bool {
        self.focused(realm)
            .is_some_and(|f| self.editable(realm, f).is_some())
    }

    /// Types text at the caret of the focused element, as [`Engine::type_text`] does but
    /// without replacing anything. With no field in focus the keys go to the page.
    pub fn type_focused(
        &mut self,
        realm: usize,
        text: &str,
        env: &dyn pageon_env::Env,
        refuses: Refuses,
    ) -> Typed {
        self.activate(realm);
        if let Some(f) = self.focused(realm)
            && self.takes_text(realm, f)
        {
            let sets = self.with_cx(realm, |cx| crate::dom::input::takes_value(cx, f));
            return if sets == Some(true) {
                self.type_text(realm, f, text, env, refuses)
            } else {
                self.type_keys(realm, text, env, refuses)
            };
        }
        for (i, ch) in text.chars().enumerate() {
            if i > 0 {
                self.turn(env);
            }
            // A key of the page may open a field.
            if self.refused(realm, refuses) {
                return Typed::Stopped(i, Halt::Refused);
            }
            match ch {
                '\n' => self.press(realm, "Enter"),
                _ => self.press(realm, ch.encode_utf8(&mut [0; 4])),
            }
        }
        Typed::Nowhere
    }

    /// Selects the options of a `<select>` by label, text or value. On an error nothing changed.
    pub fn select(
        &mut self,
        realm: usize,
        node: NodeId,
        values: &[String],
    ) -> Result<(), crate::NotSelected> {
        self.activate(realm);
        self.input(realm, "select", |cx| {
            crate::dom::input::select(cx, node, values)
        })
        .unwrap_or(Ok(()))
    }

    /// The labels of the options of a `<select>` that can be chosen.
    pub fn option_labels(&mut self, realm: usize, node: NodeId) -> Vec<String> {
        self.with_cx(realm, |cx| crate::dom::input::option_labels(cx, node))
            .unwrap_or_default()
    }

    /// Scrolls `node` into view through every scroll container (centred, if it is not fully
    /// visible already): what a person does before acting on it. Returns whether anything moved.
    /// `centre`: also when it is visible (something may lie over it where it is).
    pub fn scroll_into_view(&mut self, realm: usize, node: NodeId, centre: bool) -> bool {
        self.input(realm, "scroll", |cx| {
            Ok(crate::dom::scroll::into_view(
                cx, node, "center", "center", !centre,
            ))
        })
        .unwrap_or(false)
    }

    /// A user scroll by the wheel: a trusted `wheel` event at `point` (default: the centre of
    /// `target`, else the last pointer position, else the viewport's centre), then — unless the
    /// page cancels it — `amount` on the innermost scroller from `target` (or what is under
    /// the point) that can move that way, ending at the viewport.
    pub fn wheel(
        &mut self,
        realm: usize,
        point: Option<(f64, f64)>,
        target: Option<NodeId>,
        amount: Amount,
    ) -> Wheeled {
        self.input(realm, "wheel", |cx| {
            let p = point
                .or_else(|| {
                    target.and_then(|t| {
                        cx.realm.layout().client_rect(t).map(|r| {
                            (
                                f64::from(r.x + r.width / 2.0),
                                f64::from(r.y + r.height / 2.0),
                            )
                        })
                    })
                })
                .or_else(|| cx.st().scroll.pointer);
            let p = p.unwrap_or_else(|| {
                let v = cx.st().viewport;
                (f64::from(v.width) / 2.0, f64::from(v.height) / 2.0)
            });
            crate::dom::scroll::wheel(cx, p, target, amount)
        })
        .unwrap_or(Wheeled::AtEnd)
    }

    /// Scrolls to a URL fragment (after a load whose URL has one). Returns whether it moved.
    pub fn scroll_to_fragment(&mut self, realm: usize, fragment: &str) -> bool {
        self.input(realm, "scroll", |cx| {
            Ok(crate::dom::scroll::to_fragment(cx, fragment))
        })
        .unwrap_or(false)
    }

    /// The scroll offset of the viewport (`None`) or of a scroll container.
    pub fn scroll_offset(&mut self, realm: usize, target: Option<NodeId>) -> (f64, f64) {
        self.with_cx(realm, |cx| {
            let s = target.map_or(Scroller::Viewport, |t| {
                crate::dom::scroll::scroller_of(cx, t)
            });
            crate::dom::scroll::offset(cx, s)
        })
        .unwrap_or_default()
    }

    /// Gives the page a window of another size; its documents hear of it when they settle.
    pub fn resize(&mut self, realm: usize, window: pageon_layout::Viewport) {
        let Some(r) = self.realm(realm).cloned() else {
            return;
        };
        {
            let mut st = r.st.borrow_mut();
            let before = st.viewport;
            st.window_seen.get_or_insert(before);
            st.screen = window;
            if let Some((frames, own)) = &st.frame
                && let Some(e) = frames.borrow_mut().entries.get_mut(*own as usize)
            {
                e.window = Some(window);
            }
        }
        r.set_window(window);
        self.shared.borrow_mut().render_due.insert(r.id);
    }

    /// The realm's scroll positions: the viewport's, and scroll containers' (`(node, x, y)`).
    pub fn scroll_state(&self, realm: usize) -> ((f64, f64), ScrollOffsets) {
        self.realms.get(realm).map_or_else(Default::default, |r| {
            let st = r.1.st.borrow();
            (
                st.scroll.viewport,
                st.scroll
                    .elements
                    .iter()
                    .map(|(&k, &(x, y))| (k, x, y))
                    .collect(),
            )
        })
    }

    /// Moves the pointer onto an element (at `point`; default its centre).
    pub fn hover(&mut self, realm: usize, node: NodeId, point: Option<(f64, f64)>) {
        let _ = self.input(realm, "hover", |cx| {
            crate::dom::input::hover(cx, node, point)
        });
    }

    /// Presses the pointer's button on an element at `point` (a trusted press).
    pub fn pointer_down(&mut self, realm: usize, node: NodeId, point: (f64, f64)) {
        self.activate(realm);
        let _ = self.input(realm, "pointerdown", |cx| {
            crate::dom::input::pointer_down(cx, node, point)
        });
    }

    /// Moves the pointer onto an element at `point`; with the button held from a draggable
    /// element, HTML drag and drop starts. With `intercept`, a drag that starts is not run:
    /// its data is returned (CDP drag interception).
    pub fn pointer_move(
        &mut self,
        realm: usize,
        node: NodeId,
        point: (f64, f64),
        intercept: bool,
    ) -> Option<Vec<(String, String)>> {
        self.input(realm, "pointermove", |cx| {
            crate::dom::input::pointer_move(cx, node, point, intercept)
        })
        .flatten()
    }

    /// Releases the pointer's button on an element at `point` (a drop, if dragging).
    pub fn pointer_up(&mut self, realm: usize, node: NodeId, point: (f64, f64)) -> Dragged {
        self.activate(realm);
        self.input(realm, "pointerup", |cx| {
            crate::dom::input::pointer_up(cx, node, point)
        })
        .unwrap_or_default()
    }

    /// Whether the pointer's button is held (or a drag is in progress) in a realm.
    pub fn pressed(&self, realm: usize) -> bool {
        self.realm(realm).is_some_and(|r| {
            let st = r.st.borrow();
            st.pressed.is_some() || st.drag.is_some()
        })
    }

    /// A trusted drag of `from`, with a frame of the page's clock between its parts, in which
    /// the page renders. `None`: the page took an end away, and the button is up again.
    pub fn drag(
        &mut self,
        realm: usize,
        from: NodeId,
        start: Option<(f64, f64)>,
        to: DragTo,
        env: &dyn pageon_env::Env,
    ) -> Option<Dragged> {
        self.activate(realm);
        let done = self.drag_through(realm, from, start, to, env);
        if done.is_none() {
            let _ = self.input(realm, "drag", crate::dom::input::drag_stop);
        }
        done
    }

    fn drag_through(
        &mut self,
        realm: usize,
        from: NodeId,
        start: Option<(f64, f64)>,
        to: DragTo,
        env: &dyn pageon_env::Env,
    ) -> Option<Dragged> {
        use crate::dom::input;
        let mut hold = self
            .input(realm, "drag", |cx| input::drag_press(cx, from, start, to))
            .flatten()?;
        for i in 1..=DRAG_MOVES {
            self.wait(FRAME_MS, env);
            let t = f64::from(i) / f64::from(DRAG_MOVES);
            self.input(realm, "drag", |cx| input::drag_move(cx, &mut hold, t))
                .filter(|moved| *moved)?;
            if i == 1 {
                self.input(realm, "drag", |cx| input::drag_seek(cx, &hold))?;
            }
        }
        // A list that scrolls while something is dragged takes the target along.
        for _ in 0..DRAG_PATIENCE {
            self.wait(FRAME_MS, env);
            if self.input(realm, "drag", |cx| Ok(input::drag_arrived(cx, &mut hold)))? {
                return self
                    .input(realm, "drag", |cx| input::drag_drop(cx, &hold))
                    .flatten();
            }
            self.input(realm, "drag", |cx| {
                input::drag_seek(cx, &hold)?;
                input::drag_move(cx, &mut hold, 1.0)
            })
            .filter(|moved| *moved)?;
        }
        None
    }

    /// A step of a drag a CDP client drives (`Input.dispatchDragEvent`).
    pub fn drag_from_client(
        &mut self,
        realm: usize,
        node: NodeId,
        point: (f64, f64),
        kind: DragKind,
        items: Vec<(String, String)>,
    ) -> Dragged {
        self.input(realm, "drag", |cx| {
            crate::dom::input::drag_from_client(cx, node, point, kind, items)
        })
        .unwrap_or_default()
    }

    /// Drops files on an element (a drop zone).
    pub fn drop_files(
        &mut self,
        realm: usize,
        node: NodeId,
        files: Vec<(String, String, Vec<u8>, i64)>,
    ) -> Dragged {
        self.activate(realm);
        let files = files
            .into_iter()
            .map(|(n, t, b, m)| crate::dom::blobs::BlobData::file(n, t, b, m))
            .collect();
        self.input(realm, "drop", |cx| {
            crate::dom::input::drop_files(cx, node, files)
        })
        .unwrap_or_default()
    }

    /// Whether an element (or an ancestor) listens for `drop`.
    pub fn drop_zone(&mut self, realm: usize, node: NodeId) -> bool {
        self.with_cx(realm, |cx| crate::dom::input::drop_zone(cx, node))
            .unwrap_or(false)
    }

    /// Whether an element takes typed text: `Some(true)` for form fields, `Some(false)` for
    /// `contenteditable`, `None` otherwise.
    pub fn editable(&mut self, realm: usize, node: NodeId) -> Option<bool> {
        self.with_cx(realm, |cx| crate::dom::input::editable(cx, node))
            .flatten()
    }

    /// The fields for text that a click on `node`, or Enter in it, sends empty.
    pub fn empty_beside(&mut self, realm: usize, node: NodeId) -> Vec<NodeId> {
        self.with_cx(realm, |cx| crate::dom::input::empty_beside(cx, node))
            .and_then(Result::ok)
            .unwrap_or_default()
    }

    /// Whether [`Self::type_text`] writes the element: it is editable, a slider or a colour.
    pub fn takes_text(&mut self, realm: usize, node: NodeId) -> bool {
        self.with_cx(realm, |cx| crate::dom::input::takes_text(cx, node))
            .unwrap_or(false)
    }

    /// When focus last moved in a realm, if an element there still holds it (else 0).
    pub fn focus_seq(&self, realm: usize) -> u64 {
        self.realm(realm).map_or(0, |r| {
            let st = r.st.borrow();
            if r.dom.borrow().focused().is_some() {
                st.focus_seq
            } else {
                0
            }
        })
    }
}
