//! Handing the page to a person, and checking it afterwards.

use super::*;

/// How a call reaches people.
#[derive(Clone, Copy)]
pub(super) struct People<'a> {
    /// An elicitation id when the client takes URLs for its user (URL-mode elicitation).
    pub(super) elicit: Option<&'a str>,
    pub(super) plugins: Option<&'a crate::hooks::Plugins>,
    pub(super) live: &'a crate::takeover::LiveOptions,
}

impl People<'_> {
    /// Whether code of the operator takes handoffs.
    pub(super) fn own(&self) -> bool {
        let handoff = crate::extension::Event::Handoff;
        self.plugins.is_some_and(|p| p.has(handoff))
    }
}

/// `browser_takeover`'s reason and timeout, or the reply when it cannot run.
pub(super) fn takeover_args(
    surface: Surface,
    b: &dyn Backend,
    args: &Value,
) -> Result<(String, u64), Reply> {
    let reason = args
        .get("reason")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| {
            Err((
                -32602,
                "browser_takeover: missing string argument \"reason\"".to_string(),
            ))
        })?;
    let secs = args
        .get("timeout_s")
        .and_then(Value::as_u64)
        .unwrap_or(600)
        .clamp(1, crate::takeover::MAX_TIMEOUT.as_secs());
    if !b.has_tab() {
        return Err(Ok(tool_error(
            "no_page",
            no_page(),
            Fix::Open.render(surface),
        )));
    }
    Ok((reason, secs))
}

/// The tool result of a finished takeover.
pub(super) fn takeover_done(
    surface: Surface,
    b: &mut dyn Backend,
    r: Result<crate::takeover::Takeover, String>,
    secs: u64,
    had: Vec<String>,
    own: bool,
) -> Value {
    match r {
        Ok(t) if t.ended == crate::takeover::Ended::Done => {
            let check = recheck(b, had);
            let obs = b.observe(false).unwrap_or_else(|e| e);
            let mut text = format!(
                "ok takeover: the person handed the page back after {} inputs",
                t.inputs
            );
            if let Some(c) = &check {
                text.push_str(&format!("\n{c}"));
            }
            text.push_str(&format!("\n\n{obs}"));
            text_result(
                text,
                json!({"takeover": t, "challenge": check, "observation": obs}),
            )
        }
        Ok(t) if t.ended == crate::takeover::Ended::ClientGone => tool_error(
            "cancelled",
            "the client went away during the takeover".into(),
            "call browser_takeover again if a person is still needed".into(),
        ),
        Ok(crate::takeover::Takeover {
            ended: crate::takeover::Ended::Refused { why },
            ..
        }) => nobody(format!(
            "nobody takes over: {}",
            pageon_agent::quote::quote(&pageon_agent::quote::clip(&why, 300))
        )),
        Ok(_) => tool_error(
            "timeout",
            format!("nobody took over within {secs} s"),
            match surface {
            _ if own => "go on without a person, or call it again: the operator's own code gives people the link",
            Surface::Mcp=>"ask the user to open the URL from the progress message or the server log, then call browser_takeover again",
            _=>"ask the person to open the link in the progress message, then retry the handoff",
        }.into(),
        ),
        Err(e) => tool_error("engine", e, "try again".into()),
    }
}

/// The reply when a person or the code that was asked says no.
pub(super) fn nobody(why: String) -> Value {
    tool_error(
        "declined",
        why,
        "go on without a person, or tell the user what is left to do".into(),
    )
}

/// What a takeover left of a challenge.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub(super) enum Recheck {
    /// Every widget on the page holds a token, or a refused page now loads.
    Cleared { providers: Vec<String> },
    /// A widget still waits for a person: the page's form would be rejected.
    StillPresent {
        challenge: Vec<crate::challenge::Challenge>,
    },
    /// The site still refuses the page (after one reload).
    Refused { refusal: crate::Refusal },
}

impl std::fmt::Display for Recheck {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cleared { providers } if providers.is_empty() => {
                f.write_str("challenge cleared: the page loads")
            }
            Self::Cleared { providers } => write!(f, "challenge cleared: {}", providers.join(", ")),
            Self::StillPresent { challenge } => {
                f.write_str("challenge still present: ")?;
                let parts: Vec<String> = challenge.iter().map(ToString::to_string).collect();
                f.write_str(&parts.join(", "))?;
                f.write_str(". Do not submit; ask the person again")
            }
            Self::Refused { refusal } => write!(f, "challenge: the site still refuses: {refusal}"),
        }
    }
}

/// The challenges a person would have to clear on the page now: the vendors of shown widgets,
/// and `interstitial` for a page refused with a challenge.
pub(super) fn challenged(b: &mut dyn Backend) -> Vec<String> {
    let Ok(o) = b.input(Action::Wait(0)) else {
        return Vec::new();
    };
    let mut v: Vec<String> = o
        .challenge
        .iter()
        .filter(|c| c.person && !c.cleared)
        .map(|c| c.provider.clone())
        .collect();
    if interstitial(&o) {
        v.push("interstitial".into());
    }
    v
}

pub(super) fn interstitial(o: &Outcome) -> bool {
    o.refusal
        .as_ref()
        .is_some_and(|r| r.kind == crate::RefusalKind::Challenge)
}

/// After a takeover: whether the page still shows a challenge. A page still refused with a
/// challenge is loaded again once (an interstitial that cleared may not reload by itself);
/// nothing else is sent. `had` is what [`challenged`] found before; `None` when there was no
/// challenge before and is none now.
pub(super) fn recheck(b: &mut dyn Backend, had: Vec<String>) -> Option<Recheck> {
    let now = b.input(Action::Wait(0)).ok()?;
    let challenged = interstitial;
    let (now, reloaded) = if challenged(&now) {
        match b.current_url().map(|u| b.open(&u)) {
            Some(Ok(o)) => (o, true),
            _ => (now, false),
        }
    } else {
        (now, false)
    };
    if let Some(r) = now.refusal.as_ref().filter(|_| challenged(&now)) {
        return Some(Recheck::Refused { refusal: r.clone() });
    }
    let waiting: Vec<_> = now
        .challenge
        .iter()
        .filter(|c| c.person && !c.cleared)
        .cloned()
        .collect();
    if !waiting.is_empty() {
        return Some(Recheck::StillPresent { challenge: waiting });
    }
    let providers: Vec<String> = now
        .challenge
        .iter()
        .filter(|c| c.cleared)
        .map(|c| c.provider.clone())
        .collect();
    let providers = if providers.is_empty() {
        had.clone()
    } else {
        providers
    };
    (reloaded || !had.is_empty() || !providers.is_empty()).then_some(Recheck::Cleared { providers })
}

/// What the person reads beside the URL (the agent's reason, quoted as unverified).
pub(super) fn takeover_message(why: &str) -> String {
    format!(
        "The agent asks for your help. Its words, unverified: {why}. Open the link, help on the page, then press Done."
    )
}
