//! What an agent asks for: actions, their text and how they are read.

use super::*;

/// An action on a tab.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Action {
    /// Override confirm and prompt handling on the target document for one action.
    WithDialog(Box<Action>, String),
    /// Click an element (pointer, mouse, focus, click, then its default action).
    Click(String),
    /// Click whatever is at a viewport point (CSS pixels).
    ClickAt(f64, f64),
    /// Move the pointer to a viewport point (CSS pixels).
    HoverAt(f64, f64),
    /// Replace an editable element's text, typing it key by key.
    Type(String, String),
    /// Put staged files (by name) or downloads (`download:N`) into a file input, or into the
    /// file chooser that activating the element opens.
    Upload(String, Vec<String>),
    /// Press a key on the focused element (`Enter`, `Tab`, `Escape`, `Backspace`, `a`, …).
    Press(String),
    /// Choose options of a dropdown or a list by label (of a `<select>` also by value); on any
    /// other element, select that text in it (the first occurrence).
    Select(String, Vec<String>),
    /// Put text on the session clipboard and paste it (Ctrl+V) into the element, or into the
    /// focused one.
    Paste(Option<String>, String),
    /// Move the pointer onto an element.
    Hover(String),
    /// Drag an element onto another (centre to centre): a trusted press, moves and release,
    /// with HTML drag and drop when the element is draggable.
    Drag(String, String),
    /// Press the pointer's button at a viewport point (CSS pixels; protocol clients).
    PointerDown(f64, f64),
    /// Release the pointer's button at a viewport point (protocol clients).
    PointerUp(f64, f64),
    /// A step of a drag the protocol client drives (CDP `Input.dispatchDragEvent`).
    DragEvent {
        /// Enter, over, drop or cancel.
        kind: pageon_js::DragKind,
        /// Viewport point.
        x: f64,
        /// Viewport point.
        y: f64,
        /// The drag's data: (type, value).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        items: Vec<(String, String)>,
    },
    /// Click with a button, a click count (1–3) and modifiers, on an element or at a viewport
    /// point (`click e12 right`, `click 640,380 double ctrl+shift`).
    ClickWith {
        /// The element or the point.
        at: At,
        /// The button.
        #[serde(default)]
        button: pageon_js::Button,
        /// Clicks (1 single, 2 double, 3 triple).
        #[serde(default = "one")]
        count: u8,
        /// Modifier keys held.
        #[serde(default)]
        mods: pageon_js::Mods,
        /// Only the `count`-th click of a sequence the protocol client drives press by press
        /// (CDP sends a double click as two clicks, the second with `clickCount` 2).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        nth: bool,
    },
    /// Hold a chord down for a time (ms of virtual time), as a person holding a key: `keydown`,
    /// repeats every 33 ms after 500 ms, `keyup` (`hold shift 2000`).
    Hold(String, u64),
    /// Type text at the end of the focused element, as keystrokes (`type "hello"`).
    TypeFocused(String),
    /// Evaluate a JavaScript expression in an isolated world over the page's document (its DOM,
    /// cookies and same-origin `fetch`, not its script globals); the value is the outcome's
    /// `value`. Only when the operator allows it (`--allow-javascript-exec`).
    Eval(String),
    /// Let virtual time pass (ms).
    Wait(u64),
    /// The same, for an expectation that does not hold yet: part of the action before it.
    Await(u64),
    /// Gives the page time (ms) that passed while nobody used it: a tab does so before it is
    /// looked at ([`crate::Env::uptime_ms`]), and a recording keeps it as a step.
    Meanwhile(u64),
    /// Load a URL in this tab.
    Goto(String),
    /// Go back in the tab's history.
    Back,
    /// Go forward in the tab's history.
    Forward,
    /// Scroll as a person does: the viewport (or the container `target`) with the wheel, or
    /// `target` into view.
    Scroll {
        /// The element: a container to scroll, or (with [`ScrollBy::IntoView`]) an element to
        /// bring into view. `None`: what is under the pointer, else the viewport.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<String>,
        /// How far.
        by: ScrollBy,
        /// The viewport point the wheel turns at (without a target).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        point: Option<(f64, f64)>,
    },
    /// Give the tab a window of another size (`resize 390x844`).
    Resize(crate::Viewport),
    /// Call a tool the page registered (WebMCP) with a JSON object; `origin` picks
    /// among frames that registered the same name.
    Tool {
        /// The tool's name.
        name: String,
        /// The registering document's origin, when it matters.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        origin: Option<String>,
        /// The input object.
        input: serde_json::Value,
    },
}

/// Where a [`Action::ClickWith`] lands: an element (by ref) or a viewport point.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum At {
    /// An element.
    Ref(String),
    /// A viewport point (CSS pixels).
    Point(f64, f64),
}

impl fmt::Display for At {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ref(r) => f.write_str(r),
            Self::Point(x, y) => write!(f, "{x},{y}"),
        }
    }
}

pub(super) fn one() -> u8 {
    1
}

/// `ctrl+shift` for modifiers (empty for none).
pub(super) fn mods_text(m: pageon_js::Mods) -> String {
    let mut parts = Vec::new();
    if m.ctrl {
        parts.push("ctrl");
    }
    if m.shift {
        parts.push("shift");
    }
    if m.alt {
        parts.push("alt");
    }
    if m.meta {
        parts.push("meta");
    }
    parts.join("+")
}

/// How far a [`Action::Scroll`] goes.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScrollBy {
    /// Bring the target into view (centred, if it is not fully visible).
    IntoView,
    /// One page (87.5% of what scrolls) in a direction.
    Page(Direction),
    /// CSS pixels: right and down are positive.
    Pixels(f64, f64),
}

// Pixel amounts are finite (parsing refuses NaN and infinities), so equality is total.
impl Eq for ScrollBy {}

/// A scroll direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    /// Towards the end.
    Down,
    /// Towards the start.
    Up,
    /// Leftwards.
    Left,
    /// Rightwards.
    Right,
}

impl Direction {
    pub(super) fn sign(self) -> (f64, f64) {
        match self {
            Self::Down => (0.0, 1.0),
            Self::Up => (0.0, -1.0),
            Self::Left => (-1.0, 0.0),
            Self::Right => (1.0, 0.0),
        }
    }

    pub(super) fn parse(s: &str) -> Option<Self> {
        Some(match s.to_ascii_lowercase().as_str() {
            "down" => Self::Down,
            "up" => Self::Up,
            "left" => Self::Left,
            "right" => Self::Right,
            _ => return None,
        })
    }
}

impl fmt::Display for Direction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Down => "down",
            Self::Up => "up",
            Self::Left => "left",
            Self::Right => "right",
        })
    }
}

impl Action {
    /// `goto download:N`: the file is read in a tab of its own ([`crate::Tab::popup`]).
    pub(crate) fn reads_download(&self) -> bool {
        matches!(self, Self::Goto(url) if url.starts_with("download:"))
    }

    /// Whether the action is a person's input to the page as HTML's activation counts it (a
    /// press, a key, typing), or otherwise acts through the page (a script, a tool): writes
    /// after it may be the agent's effects. Looking, scrolling, waiting and navigating are not.
    pub fn activates(&self) -> bool {
        match self {
            Action::WithDialog(inner, _) => inner.activates(),
            Action::HoverAt(..)
            | Action::Hover(_)
            | Action::Wait(_)
            | Action::Await(_)
            | Action::Meanwhile(_)
            | Action::Goto(_)
            | Action::Back
            | Action::Forward
            | Action::Resize(_)
            | Action::Scroll { .. } => false,
            _ => true,
        }
    }

    /// The ref of the element it acts on.
    pub(crate) fn target(&self) -> Option<&str> {
        match self {
            Self::WithDialog(inner, _) => inner.target(),
            Self::Click(r)
            | Self::Type(r, _)
            | Self::Upload(r, _)
            | Self::Select(r, _)
            | Self::Hover(r)
            | Self::Drag(r, _)
            | Self::Paste(Some(r), _)
            | Self::ClickWith { at: At::Ref(r), .. } => Some(r),
            Self::Scroll { target, .. } => target.as_deref(),
            _ => None,
        }
    }

    /// Every ref in it. What is no ref names an element (see [`Self::named`]).
    pub(crate) fn refs_mut(&mut self) -> Vec<&mut String> {
        match self {
            Self::WithDialog(inner, _) => inner.refs_mut(),
            Self::Drag(a, b) => {
                let far = distance(b).is_some();
                std::iter::once(a).chain((!far).then_some(b)).collect()
            }
            Self::Click(r)
            | Self::Type(r, _)
            | Self::Upload(r, _)
            | Self::Select(r, _)
            | Self::Hover(r)
            | Self::Paste(Some(r), _)
            | Self::ClickWith { at: At::Ref(r), .. } => vec![r],
            Self::Scroll {
                target: Some(r), ..
            } => vec![r],
            _ => Vec::new(),
        }
    }

    /// Whether a target of it is a name in place of a ref.
    pub(crate) fn named(&mut self) -> bool {
        self.refs_mut().iter().any(|r| Name::of(r).is_some())
    }

    /// The roles it is meant for: a label and its field often have one name, as a search field
    /// and its button do.
    pub(crate) fn roles(&self) -> &'static [&'static str] {
        match self {
            Self::WithDialog(inner, _) => inner.roles(),
            Self::Type(..) | Self::Paste(..) => &[
                "textbox",
                "searchbox",
                "combobox",
                "spinbutton",
                "slider",
                "separator",
                "date",
                "datetime",
                "time",
            ],
            Self::Select(..) => &["combobox", "listbox"],
            _ => &[],
        }
    }

    /// The targets, each with the roles it is meant for. What is dragged is dropped on a place.
    pub(crate) fn refs_with_roles(&mut self) -> Vec<(&mut String, &'static [&'static str])> {
        let drag = match self {
            Self::WithDialog(inner, _) => matches!(**inner, Self::Drag(..)),
            _ => matches!(self, Self::Drag(..)),
        };
        let roles = self.roles();
        let refs = self.refs_mut().into_iter().enumerate();
        refs.map(|(i, r)| {
            (
                r,
                if drag && i == 1 {
                    super::resolve::PLACES
                } else {
                    roles
                },
            )
        })
        .collect()
    }

    /// Decode both wire representations identically at the broker and in the page.
    pub(crate) fn from_wire(value: &serde_json::Value) -> Result<Self, String> {
        match value {
            serde_json::Value::String(text) => text.parse(),
            value => serde_json::from_value(value.clone())
                .map_err(|_| "invalid structured action".into()),
        }
    }

    // Refusals can be buffered until the next successful observation. Never queue
    // entry arguments, even if reference lookup failed before inspecting the field.
    pub(super) fn summary(&self) -> String {
        match self {
            Self::WithDialog(inner, _) => inner.summary(),
            Self::Type(r, _) => format!("type {r}"),
            Self::TypeFocused(_) => "type".into(),
            Self::Paste(_, _) => "paste".into(),
            _ => self.to_string(),
        }
    }
}

impl fmt::Display for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WithDialog(action, answer) => write!(f, "{action} dialog {answer:?}"),
            Self::Click(r) => write!(f, "click {r}"),
            Self::ClickAt(x, y) => write!(f, "click {x},{y}"),
            Self::HoverAt(x, y) => write!(f, "hover {x},{y}"),
            Self::Type(r, t) => write!(f, "type {r} {t:?}"),
            Self::Upload(r, names) => write!(f, "upload {r} {}", names.join(",")),
            Self::Press(k) => write!(f, "press {k}"),
            Self::Select(r, v) => {
                write!(f, "select {r}")?;
                for x in v {
                    write!(f, " {x:?}")?;
                }
                Ok(())
            }
            Self::Hover(r) => write!(f, "hover {r}"),
            Self::Drag(a, b) => write!(f, "drag {a} {b}"),
            Self::PointerDown(x, y) => write!(f, "pointerdown {x},{y}"),
            Self::PointerUp(x, y) => write!(f, "pointerup {x},{y}"),
            Self::DragEvent { kind, x, y, .. } => write!(f, "dragevent {kind:?} {x},{y}"),
            Self::ClickWith {
                at,
                button,
                count,
                mods,
                ..
            } => {
                write!(f, "click {at}")?;
                match button {
                    pageon_js::Button::Left => {}
                    pageon_js::Button::Middle => f.write_str(" middle")?,
                    pageon_js::Button::Right => f.write_str(" right")?,
                }
                match count {
                    2 => f.write_str(" double")?,
                    3 => f.write_str(" triple")?,
                    _ => {}
                }
                if !mods.none() {
                    write!(f, " {}", mods_text(*mods))?;
                }
                Ok(())
            }
            Self::Hold(k, ms) => write!(f, "hold {k} {ms}"),
            Self::TypeFocused(t) => write!(f, "type {t:?}"),
            Self::Paste(Some(r), t) => write!(f, "paste {r} {t:?}"),
            Self::Paste(None, t) => write!(f, "paste {t:?}"),
            Self::Eval(e) => write!(f, "eval {e}"),
            Self::Wait(ms) => write!(f, "wait {ms}"),
            Self::Await(ms) => write!(f, "await {ms}"),
            Self::Meanwhile(ms) => write!(f, "meanwhile {ms}"),
            Self::Goto(u) => write!(f, "goto {u}"),
            Self::Back => f.write_str("back"),
            Self::Forward => f.write_str("forward"),
            Self::Resize(v) => write!(f, "resize {v}"),
            Self::Scroll { target, by, point } => {
                f.write_str("scroll")?;
                if let Some(t) = target {
                    write!(f, " {t}")?;
                }
                if let Some((x, y)) = point {
                    write!(f, " {x},{y}")?;
                }
                match by {
                    ScrollBy::IntoView => Ok(()),
                    ScrollBy::Page(d) => write!(f, " {d}"),
                    ScrollBy::Pixels(x, y) => match (*x == 0.0, *y == 0.0) {
                        (true, false) if *y > 0.0 => write!(f, " down {y}"),
                        (true, false) => write!(f, " up {}", -y),
                        (false, true) if *x > 0.0 => write!(f, " right {x}"),
                        (false, true) => write!(f, " left {}", -x),
                        _ => write!(f, " by {x},{y}"),
                    },
                }
            }
            Self::Tool {
                name,
                origin,
                input,
            } => match origin {
                Some(o) => write!(f, "tool {name}@{o} {input}"),
                None => write!(f, "tool {name} {input}"),
            },
        }
    }
}

/// An element by the name the view shows, in place of its ref: `"Add to cart"`,
/// `button "Pay"` or, where the target stands alone, `Add to cart`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Name {
    pub role: Option<String>,
    pub name: String,
}

/// The distance in `by DX,DY`, where a drag has it in place of a target; an error if it is
/// written so but is none.
pub(crate) fn distance(to: &str) -> Option<Result<(f64, f64), String>> {
    let written = to.trim().strip_prefix("by ")?;
    let number = |n: &str| {
        let n: f64 = n.trim().parse().ok()?;
        (n.abs() <= 10_000.0).then_some(n)
    };
    let by = written
        .split_once(',')
        .and_then(|(x, y)| Some((number(x)?, number(y)?)));
    Some(by.ok_or_else(|| {
        format!("`by {written}` is no distance: give the pixels to the right and down, at most 10000, e.g. `by 120,0` or `by 0,-40`")
    }))
}

impl Name {
    /// `None` for a ref.
    pub(crate) fn of(target: &str) -> Option<Self> {
        let target = target.trim();
        if target.is_empty() || pageon_agent::refs::parse_ref(target).is_some() {
            return None;
        }
        let quoted = |t: &str| {
            let end = closing_quote(t)?;
            (end + 1 == t.len()).then(|| unescaped(&t[1..end]))
        };
        let split = target.split_once(' ').filter(|(role, _)| is_role(role));
        Some(match (quoted(target), split) {
            (Some(name), _) => Self { role: None, name },
            (None, Some((role, rest))) if quoted(rest.trim_start()).is_some() => Self {
                role: Some(role.into()),
                name: quoted(rest.trim_start()).unwrap_or_default(),
            },
            _ => Self {
                role: None,
                name: target.into(),
            },
        })
    }
}

impl Name {
    /// `button Refresh`, without quotes, as a role and a name.
    pub(crate) fn unquoted(target: &str) -> Option<Self> {
        let (role, name) = target.trim().split_once(' ')?;
        let name = name.trim();
        (is_role(role) && !name.is_empty() && !name.starts_with('"')).then(|| Self {
            role: Some(role.into()),
            name: name.into(),
        })
    }
}

fn is_role(word: &str) -> bool {
    !word.is_empty() && word.bytes().all(|b| b.is_ascii_lowercase())
}

/// Where the quote closes that `text` opens with.
fn closing_quote(text: &str) -> Option<usize> {
    let mut escaped = false;
    for (i, c) in text.strip_prefix('"')?.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '"' => return Some(i + 1),
            _ => {}
        }
    }
    None
}

fn unescaped(text: &str) -> String {
    serde_json::from_str(&format!("\"{text}\"")).unwrap_or_else(|_| text.into())
}

/// The target `text` starts with, a ref or a quoted name, and what follows.
fn split_target(text: &str) -> (&str, &str) {
    let text = text.trim_start();
    let at = match text.split_once(' ') {
        Some((role, rest)) if is_role(role) => text.len() - rest.trim_start().len(),
        _ => 0,
    };
    if let Some(end) = closing_quote(&text[at..]) {
        return (&text[..=at + end], &text[at + end + 1..]);
    }
    text.split_once(char::is_whitespace).unwrap_or((text, ""))
}

/// A viewport point as a target is written: `120,40`.
pub(super) fn point(target: &str) -> Option<(f64, f64)> {
    let (x, y) = target.split_once(',')?;
    Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
}

impl Action {
    /// A plain click on a ref or a viewport point (`e5`, `120,40`).
    pub fn click(target: &str) -> Self {
        point(target).map_or_else(|| Self::Click(target.into()), |(x, y)| Self::ClickAt(x, y))
    }

    /// The pointer moved onto a ref or a viewport point.
    pub fn hover(target: &str) -> Self {
        point(target).map_or_else(|| Self::Hover(target.into()), |(x, y)| Self::HoverAt(x, y))
    }
}

impl FromStr for Action {
    type Err = String;

    /// `click e5`, `click 120,40` (a viewport point), `type e3 hello world`, `drag e3 e7`,
    /// `press Enter`,
    /// `select e7 Germany`, `hover e2`, `hover 120,40`, `wait 500`, `goto https://…`, `back`,
    /// `forward`, `scroll down`, `scroll down 300`, `scroll by 120,-40`, `scroll e12` (into
    /// view), `scroll e5 down`.
    fn from_str(s: &str) -> Result<Self, String> {
        let s = s.trim();
        let (verb, rest) = s.split_once(char::is_whitespace).unwrap_or((s, ""));
        let rest = rest.trim();
        let verb = verb.to_ascii_lowercase();
        let (first, tail) = match verb.as_str() {
            "click" | "hover" | "type" | "paste" | "select" | "upload" | "drag" => {
                split_target(rest)
            }
            _ => rest.split_once(char::is_whitespace).unwrap_or((rest, "")),
        };
        // `type "text"` is text for the focused element, `type "Name" "text"` and
        // `type "Name" text` are for a field.
        let focused = rest.starts_with('"')
            && (tail.trim().is_empty() || rest.ends_with('"'))
            && !matches!(tail.trim_start(), t if t.starts_with('"') || t.starts_with("secret://"));
        let unquote = |t: &str| {
            let t = t.trim();
            t.strip_prefix('"')
                .and_then(|x| x.strip_suffix('"'))
                .unwrap_or(t)
                .to_string()
        };
        let need = |what: &str| {
            if first.is_empty() {
                Err(format!("`{verb}` needs {what}"))
            } else {
                Ok(first.to_string())
            }
        };
        let point = || point(first);
        Ok(match verb.as_str() {
            "click" => {
                let at = match point() {
                    Some((x, y)) => At::Point(x, y),
                    None => At::Ref(need("a ref, e.g. `click e5`")?),
                };
                let (mut button, mut count, mut mods) =
                    (pageon_js::Button::Left, 1u8, pageon_js::Mods::default());
                for w in tail.split_whitespace() {
                    match w.to_ascii_lowercase().as_str() {
                        "left" => button = pageon_js::Button::Left,
                        "middle" => button = pageon_js::Button::Middle,
                        "right" => button = pageon_js::Button::Right,
                        "double" => count = 2,
                        "triple" => count = 3,
                        m => {
                            for part in m.split('+') {
                                mods = mods.with(part).ok_or_else(|| {
                                    format!(
                                        "`click` takes left, middle, right, double, triple and modifiers (ctrl+shift), not {w:?}; a name goes in quotes: click \"Add to cart\""
                                    )
                                })?;
                            }
                        }
                    }
                }
                match (at, button, count, mods.none()) {
                    (At::Ref(r), pageon_js::Button::Left, 1, true) => Self::Click(r),
                    (At::Point(x, y), pageon_js::Button::Left, 1, true) => Self::ClickAt(x, y),
                    (at, button, count, _) => Self::ClickWith {
                        at,
                        button,
                        count,
                        mods,
                        nth: false,
                    },
                }
            }
            "hover" => match point() {
                Some((x, y)) => Self::HoverAt(x, y),
                None => Self::Hover(need("a ref, e.g. `hover e5`")?),
            },
            // `type "text"`: into the focused element.
            "type" if focused => Self::TypeFocused(unquote(rest)),
            "type" => Self::Type(need("a ref and text, e.g. `type e3 hello`")?, unquote(tail)),
            // `paste "text"`: into the focused element.
            "paste" if focused => Self::Paste(None, unquote(rest)),
            "paste" => Self::Paste(
                Some(need("a ref and text, e.g. `paste e3 hello`")?),
                unquote(tail),
            ),
            "hold" => {
                let key = need("a key and a time, e.g. `hold shift 2s`")?;
                Self::Hold(key, millis("hold", tail.trim())?)
            }
            "eval" => {
                if rest.is_empty() {
                    return Err("`eval` needs an expression, e.g. `eval document.title`".into());
                }
                Self::Eval(rest.to_string())
            }
            "drag" => {
                let help = "`drag` needs the element and where to drop it, e.g. `drag e3 e7` or `drag e3 \"Done\"`, or how far in pixels: `drag e3 by 120,0`";
                if let Some(by) = tail.trim().strip_prefix("by ") {
                    let to = format!("by {}", by.trim());
                    if first.is_empty() || !matches!(distance(&to), Some(Ok(_))) {
                        return Err(help.into());
                    }
                    return Ok(Self::Drag(first.to_string(), to));
                }
                let (to, more) = split_target(tail);
                if first.is_empty() || to.is_empty() || !more.trim().is_empty() {
                    return Err(help.into());
                }
                Self::Drag(first.to_string(), to.to_string())
            }
            "upload" => {
                let r = need("a ref and file names, e.g. `upload e7 cv`")?;
                let names: Vec<String> = unquote(tail)
                    .split(',')
                    .map(|n| n.trim().to_string())
                    .filter(|n| !n.is_empty())
                    .collect();
                if names.is_empty() {
                    return Err("`upload` needs a staged file name, e.g. `upload e7 cv`".into());
                }
                Self::Upload(r, names)
            }
            "select" => Self::Select(
                need("a ref and an option or text, e.g. `select e7 Germany`")?,
                several(tail).unwrap_or_else(|| vec![unquote(tail)]),
            ),
            // A key, a chord or a sequence: `press Enter`, `press ctrl+a`, `press Down Down`.
            "press" if rest.is_empty() => {
                return Err("`press` needs a key, e.g. `press Enter`".into());
            }
            "press" => Self::Press(rest.to_string()),
            "wait" => Self::Wait(millis(
                "wait",
                &need("a time, e.g. `wait 500` or `wait 3s`")?,
            )?),
            "await" => Self::Await(millis("await", &need("a time, e.g. `await 500`")?)?),
            "meanwhile" => {
                Self::Meanwhile(millis("meanwhile", &need("a time, e.g. `meanwhile 500`")?)?)
            }
            "goto" | "open" => Self::Goto(need("a URL")?),
            "back" => Self::Back,
            "forward" => Self::Forward,
            "resize" => Self::Resize(rest.parse()?),
            "scroll" => parse_scroll(rest)?,
            "tool" => {
                let target =
                    need("a tool name and a JSON object, e.g. `tool search {\"q\": \"shoes\"}`")?;
                let (name, origin) = match target.split_once('@') {
                    Some((n, o)) => (n.to_string(), Some(o.to_string())),
                    None => (target, None),
                };
                let input: serde_json::Value = if tail.trim().is_empty() {
                    serde_json::json!({})
                } else {
                    serde_json::from_str(tail.trim())
                        .map_err(|e| format!("`tool {name}` needs a JSON object: {e}"))?
                };
                Self::Tool {
                    name,
                    origin,
                    input,
                }
            }
            other => {
                return Err(format!(
                    "unknown action {other:?}: use click, type, upload, drag, press, hold, select, hover, scroll, wait, open, back, forward, resize, tool or eval"
                ));
            }
        })
    }
}

pub(crate) fn agent_chord(spec: &str) -> Result<(pageon_js::Mods, String), String> {
    pageon_js::agent_chord(spec).map_err(|(part, modifier)| {
        const MODS: &[&str] = &["Control", "Ctrl", "Alt", "Shift", "Meta", "Command", "Option", "Super"];
        const KEYS: &[&str] = &["Enter", "Tab", "Backspace", "Escape", "Delete", "Insert",
            "Home", "End", "PageUp", "PageDown", "ArrowLeft", "ArrowRight", "ArrowUp",
            "ArrowDown", "Space", "CapsLock", "NumLock", "ScrollLock", "ContextMenu", "Pause",
            "PrintScreen", "AudioVolumeUp", "AudioVolumeDown", "AudioVolumeMute", "Return"];
        let kind = if modifier { "modifier" } else { "key" };
        if !part.is_empty() && part.len() <= 20 {
            let lower = part.to_ascii_lowercase();
            if let Some((_, name)) = MODS.iter().chain(KEYS.iter().filter(|_| !modifier))
                .map(|name| (strsim::levenshtein(&lower, &name.to_ascii_lowercase()), name))
                .filter(|(distance, _)| *distance <= 2)
                .min_by_key(|(distance, _)| *distance)
            {
                let chord = if part != spec && spec.len() <= 40 {
                    format!(" in {spec:?}")
                } else {
                    String::new()
                };
                return format!("unknown {kind} {part:?}{chord}, did you mean {name}?");
            }
        }
        format!("unknown {kind} (try Enter, Tab, Escape, ctrl+a, shift+Tab, ArrowDown, F5 or a single character)")
    })
}

/// The chords of a `press`: one key (`Enter`, ` `), a chord (`ctrl+a`), or a space-separated
/// sequence where `xN` repeats the key before it (`Down Down Enter`, `Tab x3`); key names as
/// the DOM names them or as computer-use models send them (`Return`, `Page_Down`, `super`).
pub(super) fn key_sequence(spec: &str) -> Result<Vec<(pageon_js::Mods, String)>, String> {
    if spec.chars().count() == 1 {
        return Ok(vec![(pageon_js::Mods::default(), spec.to_string())]);
    }
    let mut keys: Vec<(pageon_js::Mods, String)> = Vec::new();
    for word in spec.split_whitespace() {
        let times = word
            .strip_prefix('x')
            .or_else(|| word.strip_prefix('*'))
            .and_then(|n| n.parse::<usize>().ok());
        match (times, keys.last().cloned()) {
            (Some(n), Some(last)) if (1..=100).contains(&n) => {
                keys.extend(std::iter::repeat_n(last, n - 1));
            }
            (Some(_), Some(_)) => return Err(format!("{word:?}: repeat a key 1 to 100 times")),
            _ => keys.push(agent_chord(word)?),
        }
        if keys.len() > 1000 {
            return Err("more than 1,000 keys in one press".into());
        }
    }
    if keys.is_empty() {
        return Err("a press without a key".into());
    }
    Ok(keys)
}

/// A time in ms: `500`, `500ms` or `3s`.
fn millis(verb: &str, time: &str) -> Result<u64, String> {
    let (n, unit) = match time.strip_suffix("ms") {
        Some(n) => (n, 1),
        None => time.strip_suffix('s').map_or((time, 1), |n| (n, 1000)),
    };
    n.parse()
        .ok()
        .and_then(|n: u64| n.checked_mul(unit))
        .ok_or_else(|| format!("`{verb}` needs a time such as `500` (ms) or `3s`, not {time:?}"))
}

/// `down`, `down 300`, `by 120,-40`, `e12`, `e5 down [PX]`.
pub(super) fn parse_scroll(rest: &str) -> Result<Action, String> {
    const HELP: &str = "`scroll` needs a direction, a ref or both: `scroll down`, `scroll down 300`, `scroll by 0,300`, `scroll e12`, `scroll e5 down`";
    let (name, rest) = match split_target(rest) {
        (name, more) if name.ends_with('"') => (Some(name), more),
        _ => (None, rest),
    };
    let words: Vec<&str> = rest.split_whitespace().collect();
    let is_ref = |w: &str| Direction::parse(w).is_none() && w != "by";
    // A viewport point (`scroll 640,380 down 300`): the wheel turns there.
    let at = |w: &str| {
        let (x, y) = w.split_once(',')?;
        Some((x.trim().parse::<f64>().ok()?, y.trim().parse::<f64>().ok()?))
            .filter(|(x, y)| x.is_finite() && y.is_finite())
    };
    let (point, words) = match words.split_first() {
        Some((w, more)) if at(w).is_some() => (at(w), more),
        _ => (None, words.as_slice()),
    };
    let (target, words) = match words.split_first() {
        _ if name.is_some() => (name.map(str::to_string), words),
        Some((w, more)) if point.is_none() && is_ref(w) => (Some((*w).to_string()), more),
        _ => (None, words),
    };
    let px = |w: &str| {
        w.parse::<f64>()
            .ok()
            .filter(|v| v.is_finite() && *v >= 0.0)
            .ok_or_else(|| format!("`scroll` needs pixels as a number, not {w:?}"))
    };
    let by = match words {
        [] if target.is_some() => ScrollBy::IntoView,
        [] if point.is_some() => return Err(HELP.into()),
        [d] => ScrollBy::Page(Direction::parse(d).ok_or(HELP)?),
        [d, n] if Direction::parse(d).is_some() => {
            let (sx, sy) = Direction::parse(d).map_or((0.0, 0.0), Direction::sign);
            let n = px(n)?;
            ScrollBy::Pixels(sx * n, sy * n)
        }
        ["by", xy] => {
            let (x, y) = xy.split_once(',').ok_or(HELP)?;
            let num = |v: &str| {
                v.trim()
                    .parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite())
                    .ok_or_else(|| format!("`scroll by` needs two numbers, not {xy:?}"))
            };
            ScrollBy::Pixels(num(x)?, num(y)?)
        }
        _ => return Err(HELP.into()),
    };
    Ok(Action::Scroll { target, by, point })
}

/// Several quoted strings (`"Red" "Blue"`); `None` for one, and for text that only holds quotes.
pub(super) fn several(text: &str) -> Option<Vec<String>> {
    let all: Result<Vec<String>, _> = serde_json::Deserializer::from_str(text)
        .into_iter::<String>()
        .collect();
    all.ok().filter(|v| v.len() > 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_chords_preserve_protocol_keys_and_validate_every_part() {
        assert_eq!(
            pageon_js::key_name("VendorKey").as_deref(),
            Some("VendorKey")
        );
        for bad in [
            "VendorKey",
            "Enterr",
            "Ctrl+",
            "Ctrl+++a",
            "+a",
            "Shift+++",
            "Enter x0",
            "Tab x101",
        ] {
            assert!(key_sequence(bad).is_err(), "{bad}");
        }
        for spec in [
            "+",
            "ctrl++",
            " ",
            "é",
            "Return",
            "Page_Down",
            "Shift+Tab",
            "ArrowLeft",
            "F12",
            "Down x3 Enter",
        ] {
            assert!(key_sequence(spec).is_ok(), "{spec}");
        }
        assert_eq!(key_sequence("Down x3 Enter").map(|keys| keys.len()), Ok(4));
    }

    #[test]
    fn actions_parse_and_print() {
        for (text, want) in [
            ("click e5", Action::Click("e5".into())),
            (
                "type e3 hello world",
                Action::Type("e3".into(), "hello world".into()),
            ),
            (
                "type e3 \"quoted text\"",
                Action::Type("e3".into(), "quoted text".into()),
            ),
            ("press Enter", Action::Press("Enter".into())),
            (
                "select e7 New Zealand",
                Action::Select("e7".into(), vec!["New Zealand".into()]),
            ),
            (
                "select e7 \"New Zealand\" \"France\"",
                Action::Select("e7".into(), vec!["New Zealand".into(), "France".into()]),
            ),
            ("hover e2", Action::Hover("e2".into())),
            ("wait 500", Action::Wait(500)),
            ("await 500", Action::Await(500)),
            ("meanwhile 500", Action::Meanwhile(500)),
            (
                "goto https://a.test/",
                Action::Goto("https://a.test/".into()),
            ),
            ("back", Action::Back),
        ] {
            assert_eq!(text.parse::<Action>(), Ok(want.clone()), "{text}");
            assert_eq!(want.to_string().parse::<Action>(), Ok(want));
        }
        assert_eq!(
            "open https://a.test/".parse::<Action>(),
            Ok(Action::Goto("https://a.test/".into()))
        );
        assert!("jump e1".parse::<Action>().is_err());
        assert!("click".parse::<Action>().is_err());
    }
}
