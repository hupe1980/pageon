//! Handing the page to a person, and checking it afterwards.

use super::*;
use crate::takeover::{Ended, Helped};

/// How a call reaches people.
#[derive(Clone, Copy)]
pub(super) struct People<'a> {
    /// An elicitation id when the client takes URLs for its user (URL-mode elicitation).
    pub(super) elicit: Option<&'a str>,
    pub(super) who: crate::takeover::People<'a>,
}

impl People<'_> {
    /// Whether code of the operator takes handoffs.
    pub(super) fn own(&self) -> bool {
        let handoff = crate::extension::Event::Handoff;
        self.who.plugins.is_some_and(|p| p.has(handoff))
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
    r: Result<(crate::takeover::Helped, bool), String>,
    secs: u64,
) -> Value {
    match r {
        Ok((t, _)) if t.ended == Ended::Done => {
            let obs = b.observe(false).unwrap_or_else(|e| e);
            let mut text = format!(
                "ok takeover: the person handed the page back after {} inputs",
                t.inputs
            );
            if let Some(c) = &t.challenge {
                text.push_str(&format!("\n{c}"));
            }
            text.push_str(&format!("\n\n{obs}"));
            text_result(
                text,
                json!({
                    "takeover": {"ended": t.ended, "inputs": t.inputs},
                    "challenge": t.challenge, "observation": obs,
                }),
            )
        }
        Ok((t, _)) if t.ended == Ended::ClientGone => tool_error(
            "cancelled",
            "the client went away during the takeover".into(),
            "call browser_takeover again if a person is still needed".into(),
        ),
        Ok((
            Helped {
                ended: Ended::Refused { why },
                ..
            },
            _,
        )) => nobody(format!(
            "nobody takes over: {}",
            pageon_agent::quote::quote(&pageon_agent::quote::clip(&why, 300))
        )),
        Ok((_, own)) => tool_error(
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

/// What the person reads beside the URL (the agent's reason, quoted as unverified).
pub(super) fn takeover_message(why: &str) -> String {
    format!(
        "The agent asks for your help. Its words, unverified: {why}. Open the link, help on the page, then press Done."
    )
}
