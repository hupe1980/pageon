//! Why an action failed, in words that help.

use super::*;

/// Why an element cannot be acted on.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Reason {
    /// Not rendered, or not visible.
    Hidden,
    /// A disabled form control.
    Disabled,
    /// Another element is on top (its ref, if it has one).
    Covered {
        /// The covering element's ref.
        by: Option<String>,
        /// Its buttons and links (`e12 "Accept all"`), at most 4.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        choices: Vec<String>,
    },
    /// It takes no clicks (`pointer-events: none`).
    NoPointer {
        /// The Tab key reaches it.
        #[serde(default)]
        keyboard: bool,
    },
    /// Outside the open modal dialog.
    Inert,
    /// Not a text field, textarea or editable element (for `type`).
    NotEditable,
    /// A slider or divider of the page that no key moves.
    NoKeys,
    /// Not a file input, and activating it opened no file chooser (for `upload`).
    NotFileInput,
    /// A file input without `multiple`, given several files.
    OneFile,
    /// A `<select>` without `multiple`, given several options.
    OneOption,
    /// The option to select is disabled.
    OptionDisabled {
        /// Its label: page data.
        option: String,
    },
    /// Several options have the label.
    SeveralOptions {
        /// The label.
        option: String,
        /// Their values: page data.
        values: Vec<String>,
    },
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Hidden => f.write_str("hidden"),
            Self::Disabled => f.write_str("disabled"),
            Self::Covered { by: Some(b), .. } => write!(f, "covered by {b}"),
            Self::Covered { by: None, .. } => f.write_str("covered by another element"),
            Self::NoPointer { .. } => f.write_str("it takes no clicks (pointer-events: none)"),
            Self::Inert => {
                f.write_str("inert (the page has turned it off, as beside an open dialog)")
            }
            Self::NotEditable => f.write_str("not editable"),
            Self::NoKeys => f.write_str("its value stays when keys are pressed"),
            Self::NotFileInput => {
                f.write_str("not a file input (and clicking it opened no file chooser)")
            }
            Self::OneFile => f.write_str("it takes one file (no `multiple`)"),
            Self::OneOption => f.write_str("it takes one option (no `multiple`)"),
            Self::OptionDisabled { option } => {
                write!(
                    f,
                    "the option {} is disabled",
                    pageon_agent::quote::quote(option)
                )
            }
            Self::SeveralOptions { option, .. } => {
                write!(
                    f,
                    "several options are called {}",
                    pageon_agent::quote::quote(option)
                )
            }
        }
    }
}

/// Why an action could not be done. The page is unchanged, except for [`Self::Navigation`]
/// (the action ran, the navigation it started failed; the tab keeps the old page).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ActionError {
    /// Search could not identify a valid section.
    Section(pageon_agent::SectionError),
    /// Not a ref from this tab's observations.
    UnknownRef(String),
    /// The element is gone.
    StaleRef(String),
    /// Multiple possible replacements. None inherits the original ref.
    AmbiguousRef(String, String),
    /// The tab has no download with this handle or file name.
    NoDownload {
        /// As written, `download:7`.
        asked: String,
        /// The handles there are.
        have: Vec<String>,
    },
    /// No element has the name given in place of a ref.
    NoSuchName {
        /// The target as it was given.
        target: String,
        /// The role that was given with it.
        role: Option<String>,
        /// Lines of the elements that come near.
        near: Vec<String>,
    },
    /// Several elements have the name given in place of a ref.
    AmbiguousName {
        /// The target as it was given.
        target: String,
        /// Their lines, with what stands around each.
        choices: Vec<String>,
    },
    /// A drag stopped after input may have begun.
    InterruptedDrag,
    /// The element is there but cannot take this action.
    NotActionable {
        /// The ref.
        target: String,
        /// Why.
        reason: Reason,
    },
    /// No option matches.
    NoSuchOption {
        /// The ref of the `<select>`.
        target: String,
        /// The values that matched nothing.
        missing: Vec<String>,
        /// The options' labels.
        available: Vec<String>,
    },
    /// The field takes only values of one format, and the text is none.
    Malformed {
        /// The field's ref.
        target: String,
        /// What it takes (`date`).
        kind: String,
        /// A value of the format (`2027-03-05`).
        example: String,
    },
    /// The text to select is not in the element.
    NoSuchText {
        /// The element's ref.
        target: String,
        /// The text asked for.
        text: String,
        /// Role in the last observation.
        role: String,
        /// Whether typing can change its value.
        editable: bool,
        /// How the element's text starts.
        starts: String,
    },
    /// The navigation the action started failed.
    Navigation(LoadError),
    /// An invalid key, modifier or repeat count.
    InvalidKey(String),
    /// `back` or `forward` with no page there.
    NoHistory(String),
    /// A point beyond the window of the tab: the point and the window's size.
    OutsideWindow(String, crate::Viewport),
    /// Not supported.
    Unsupported(String),
    /// Password controls accept only named secrets or an empty replacement.
    PasswordRequiresSecret,
    /// A `secret://` handle that is unknown, or not for the target's origin.
    Secret(String),
    /// A file that is not staged, not for the target's origin, or cannot be read.
    File(String),
    /// The content process failed (crashed or broke the protocol).
    Engine(String),
    /// A page tool could not be called, or failed; page text is quoted.
    Tool(String),
    /// `eval` threw or its promise was rejected (the message is page data).
    Script(String),
    /// An extraction schema was refused (the message names the field path).
    Schema(String),
    /// The target is in a challenge widget (the vendor): only a person answers one (D117).
    ChallengeWidget(String),
    /// A plugin of the operator refused it, or failed; nothing was done.
    Refused(String),
}

impl ActionError {
    /// Stable error code shared by the CLI and protocol clients.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Section(error) => match error {
                pageon_agent::SectionError::Missing => "section_missing",
                pageon_agent::SectionError::Ambiguous => "section_ambiguous",
                pageon_agent::SectionError::Invalid => "invalid_scope",
            },
            Self::InterruptedDrag => "interrupted_drag",
            Self::UnknownRef(_) => "unknown_ref",
            Self::StaleRef(_) => "stale_ref",
            Self::AmbiguousRef(..) => "ambiguous_ref",
            Self::NoSuchName { .. } => "no_such_name",
            Self::NoDownload { .. } => "no_download",
            Self::AmbiguousName { .. } => "ambiguous_name",
            Self::NotActionable { .. } => "not_actionable",
            Self::NoSuchOption { .. } => "no_such_option",
            Self::Malformed { .. } => "malformed_value",
            Self::NoSuchText { .. } => "no_such_text",
            Self::Navigation(_) => "navigation",
            Self::Unsupported(m) if m.starts_with("no page is open") => "no_page",
            Self::InvalidKey(_) => "invalid_key",
            Self::NoHistory(_) => "no_history",
            Self::OutsideWindow(..) => "outside_window",
            Self::Unsupported(_) => "unsupported",
            Self::PasswordRequiresSecret => "password_requires_secret",
            Self::Secret(_) => "secret",
            Self::File(_) => "file",
            Self::Engine(_) => "engine",
            Self::Tool(_) => "tool",
            Self::Script(_) => "script",
            Self::Schema(_) => "schema",
            Self::ChallengeWidget(_) => "challenge_widget",
            Self::Refused(_) => "refused",
        }
    }

    /// What to do next.
    pub fn guidance(&self) -> String {
        self.guidance_for(crate::Surface::Rust)
    }

    /// Recovery guidance for a particular caller.
    pub fn guidance_for(&self, surface: crate::Surface) -> String {
        use crate::error::Fix;
        match self {
            Self::InterruptedDrag => "inspect the current page before deciding what to do. Do not retry automatically".into(),
            Self::Section(pageon_agent::SectionError::Invalid) => "use a heading and query of 1–256 bytes and a limit of 1–20".into(),
            Self::Section(_) => "inspect the current headings and choose a unique visible heading, matching case".into(),
            Self::AmbiguousRef(_, hint) if !hint.is_empty() => hint.clone(),
            Self::NoDownload { have, .. } => if have.is_empty() {
                Fix::Observe.render(surface)
            } else {
                Fix::Read(have.len()).render(surface)
            },
            Self::NoSuchName { near, .. } if near.is_empty() => Fix::Observe.render(surface),
            Self::NoSuchName { near, .. } => format!("the nearest:\n{}", near.join("\n")),
            Self::AmbiguousName { choices, .. }
                if choices.iter().all(|c| c.starts_with("drawn-text ")) =>
            {
                format!("click the point of the one you mean:\n{}", choices.join("\n"))
            }
            Self::AmbiguousName { choices, .. } => {
                format!("use the ref of the one you mean:\n{}", choices.join("\n"))
            }
            Self::UnknownRef(_) | Self::StaleRef(_) | Self::AmbiguousRef(..) => Fix::Observe.render(surface),
            Self::NotActionable { reason, .. } => match reason {
                Reason::Hidden => {
                    "reveal it first (open its menu, tab or section) or pick another element"
                        .into()
                }
                Reason::Disabled => {
                    "wait until it is enabled (complete the required fields) or pick another element"
                        .into()
                }
                // Named, not chosen: what each button does is the agent's to judge.
                Reason::Covered { choices, .. } if !choices.is_empty() => {
                    format!("answer what covers it first: {}", choices.join(", "))
                }
                Reason::Covered { by: Some(b), .. } => format!("close or act on {b} first"),
                Reason::Covered { by: None, .. } => "close what covers it first".into(),
                Reason::NoPointer { keyboard: true } => {
                    "it is for the keyboard: press Tab until it has the focus, then Enter. Or \
                     hover or click the element beside it"
                        .into()
                }
                Reason::NoPointer { keyboard: false } => {
                    "act on the element that handles the click instead".into()
                }
                Reason::Inert => "act in the open dialog or menu, or close it first".into(),
                Reason::NotEditable => {
                    "type into a text field, a textarea or an editable element".into()
                }
                Reason::NoKeys => {
                    "drag it, or use the buttons or the field beside it".into()
                }
                Reason::NotFileInput => {
                    "upload to the file input, or to the button or label that opens it".into()
                }
                Reason::OneFile => "upload one file".into(),
                Reason::OneOption => "select one option".into(),
                Reason::OptionDisabled { .. } => {
                    "select another option, or do first what enables it".into()
                }
                Reason::SeveralOptions { values, .. } => {
                    use pageon_agent::quote::{clip, quote};
                    let values = values.iter().take(20).map(|v| quote(&clip(v, 60)));
                    let values = values.collect::<Vec<_>>().join(", ");
                    format!("select one by its value: {values}")
                }
            },
            Self::NoSuchOption { available, .. } => {
                use pageon_agent::quote::{clip, quote};
                let mut all: Vec<String> = available.iter().take(100).map(|o| quote(&clip(o, 80))).collect();
                if available.len() > all.len() {
                    all.push(format!("+{}", available.len() - all.len()));
                }
                format!("use one of: {}", all.join(", "))
            }
            Self::Malformed { example, .. } => format!("write it as {example}"),
            Self::NoSuchText { target, role, editable: true, .. } =>
                format!("{target} is a {role}. Use type to change its value"),
            Self::NoSuchText { target, role, starts, .. } if starts.is_empty() =>
                format!("{target} is a {role} without text. Use click on it"),
            Self::NoSuchText { starts, role, .. } => format!(
                "select text in this {role} (it reads {})",
                pageon_agent::quote::quote(starts)
            ),
            Self::Navigation(e) => e.guidance_for(surface),
            Self::InvalidKey(_) => "check the key sequence and retry. No keys were sent".into(),
            Self::NoHistory(_) => Fix::Open.render(surface),
            Self::OutsideWindow(..) => {
                "take a new screenshot for the point, or scroll the page to it first".into()
            }
            Self::Unsupported(_) => "use another action".into(),
            Self::ChallengeWidget(_) => Fix::Takeover.render(surface),
            Self::Refused(_) => {
                "nothing was done. Do something else, or ask the person who runs pageon".into()
            }
            Self::PasswordRequiresSecret => Fix::Password.render(surface),
            Self::Secret(_) => Fix::Secret.render(surface),
            Self::File(_) => Fix::Upload.render(surface),
            Self::Engine(_) => "open the page again (a new content process starts)".into(),
            Self::Tool(_) => {
                "check the tool's name and parameters in the observation, or act on the page instead"
                    .into()
            }
            Self::Script(_) => {
                "fix the expression: it runs in an isolated world over the page's document (its DOM, not its script globals)"
                    .into()
            }
            Self::Schema(_) => {
                "fix the schema: {\"items\": CSS, \"fields\": {name: CSS or {css, attr, type: text|number|url|ref, all, items, fields}}}"
                    .into()
            }
        }
    }
}

impl fmt::Display for ActionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Section(error) => f.write_str(match error {
                pageon_agent::SectionError::Missing => "no visible heading matches",
                pageon_agent::SectionError::Ambiguous => "several headings match",
                pageon_agent::SectionError::Invalid => "invalid section search",
            }),
            Self::InterruptedDrag => {
                f.write_str("the drag was let go: its target moved away, was covered or is gone")
            }
            Self::UnknownRef(r) => write!(f, "unknown ref {r}"),
            Self::NoDownload { asked, have } if have.is_empty() => {
                write!(f, "there is no {asked}: this tab has no downloads")
            }
            Self::NoDownload { asked, have } => {
                let have = have.join(", ");
                write!(f, "there is no {asked}: this tab has {have}")
            }
            Self::NoSuchName { target, role, .. } => {
                let role = role
                    .as_ref()
                    .map_or_else(|| "thing".into(), |r| format!(" {r}"));
                let name = pageon_agent::quote::quote(target);
                write!(f, "no{role} on the page is named {name}")
            }
            Self::AmbiguousName { target, choices } => write!(
                f,
                "{} elements are named {}",
                choices.len(),
                pageon_agent::quote::quote(target)
            ),
            Self::StaleRef(r) => write!(f, "{r} is gone from the page"),
            Self::AmbiguousRef(r, _) => write!(f, "{r} is gone and several controls match it"),
            Self::NotActionable { target, reason } => {
                write!(f, "{target} is not actionable: {reason}")
            }
            Self::NoSuchOption {
                target, missing, ..
            } => write!(f, "{target} has no option {}", missing.join(", ")),
            Self::Malformed { target, kind, .. } => {
                write!(f, "{target} takes only a {kind}")
            }
            Self::NoSuchText { target, text, .. } => {
                write!(
                    f,
                    "{target} has no text {}",
                    pageon_agent::quote::quote(text)
                )
            }
            Self::Navigation(e) => write!(f, "navigation failed: {e}"),
            Self::InvalidKey(message) => f.write_str(message),
            Self::NoHistory(a) => {
                let page = if a == "back" { "earlier" } else { "later" };
                write!(f, "there is no {page} page in this tab")
            }
            Self::OutsideWindow(point, v) => write!(f, "{point} is outside the {v} window"),
            Self::Unsupported(w) => write!(f, "{w} is not supported"),
            Self::PasswordRequiresSecret => f.write_str("password entry requires a named secret"),
            Self::Secret(m) => write!(f, "secret refused: {m}"),
            Self::File(m) => write!(f, "upload refused: {m}"),
            Self::Engine(m) => write!(f, "the content process failed: {m}"),
            Self::Tool(m) => write!(f, "tool failed: {m}"),
            Self::Script(m) => write!(f, "script failed: {m}"),
            Self::Schema(m) => write!(f, "schema refused: {m}"),
            Self::Refused(m) => write!(f, "refused: {m}"),
            Self::ChallengeWidget(p) => write!(
                f,
                "the target is in a {p} challenge widget, which only a person answers; pageon \
                 does not operate challenge widgets for the agent"
            ),
        }
    }
}

impl std::error::Error for ActionError {}
