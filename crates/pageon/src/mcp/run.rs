//! Running the steps of a call: one action, or the list of `browser_act`.

use serde_json::{Value, json};

use super::{Backend, tool_error};
use crate::verify::{Expect, PATIENCE_MS};
use crate::{Action, ActionError, Outcome, Surface};

/// Most steps in one call.
pub(super) const MAX_STEPS: usize = 16;
/// Most page time the `wait` steps of one call take together (ms).
const MAX_WAIT_MS: u64 = 60_000;

/// The steps of `args[key]`, all parsed before any runs, or the reply that says which is wrong.
pub(super) fn parse(b: &dyn Backend, args: &Value, key: &str) -> Result<Vec<Action>, Value> {
    let texts: Vec<&str> = args[key]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let example = "write steps as in `click e5`, `type e3 \"ada\"` or `press Enter`";
    if texts.is_empty() || texts.len() > MAX_STEPS {
        let why = format!("{key} takes 1 to {MAX_STEPS} steps, not {}", texts.len());
        return Err(tool_error("invalid_action", why, example.into()));
    }
    let mut steps = Vec::new();
    let mut waits = 0u64;
    for (i, t) in texts.iter().enumerate() {
        let step = match t.parse::<Action>() {
            // Scripts only where the operator allowed them.
            Ok(Action::Eval(_)) if !b.offer().javascript_exec => {
                return Err(tool_error(
                    "unsupported",
                    "eval is not enabled in this session".into(),
                    "the operator enables it with --allow-javascript-exec".into(),
                ));
            }
            Ok(a) => a,
            Err(e) => {
                let why = format!("step {}: {e}; nothing ran", i + 1);
                return Err(tool_error("invalid_action", why, example.into()));
            }
        };
        if let Action::Meanwhile(_) = &step {
            let why = format!(
                "step {}: a page gets such time by itself; nothing ran",
                i + 1
            );
            return Err(tool_error("invalid_action", why, example.into()));
        }
        if let Action::Wait(ms) | Action::Await(ms) | Action::Hold(_, ms) = &step {
            waits = waits.saturating_add(*ms);
        }
        steps.push(step);
    }
    if waits > MAX_WAIT_MS {
        let why = format!("the steps wait {waits} ms; at most {MAX_WAIT_MS} ms in one call");
        return Err(tool_error("invalid_action", why, example.into()));
    }
    Ok(steps)
}

/// The tool that does what a step does: a server that does not serve it refuses the step too.
pub(super) fn tool_of(step: &str) -> Option<&'static str> {
    let verb = step.split_whitespace().next()?.to_ascii_lowercase();
    Some(match verb.as_str() {
        "click" | "hold" => "browser_click",
        "type" => "browser_type",
        "upload" => "browser_upload",
        "press" => "browser_press",
        "select" => "browser_select",
        "paste" => "browser_paste",
        "hover" => "browser_hover",
        "drag" => "browser_drag",
        // Other ways to look at the page.
        "scroll" | "resize" => "browser_scroll",
        "wait" | "await" => "browser_wait",
        "back" => "browser_back",
        "forward" => "browser_forward",
        "goto" | "open" => "browser_open",
        "tool" => "browser_call_tool",
        _ => return None,
    })
}

/// What the steps of a call did.
pub(super) struct Ran {
    /// What they did together: the last outcome, with the requests and downloads of all.
    pub outcome: Option<Outcome>,
    /// Steps that ran.
    pub ran: usize,
    /// The outcome line of each step with nothing to report beyond that it ran.
    plain: Vec<Option<String>>,
    /// Why the call ended before its last step.
    pub stopped: Option<String>,
    /// The step after those that ran failed.
    pub failed: Option<ActionError>,
    /// The steps that did not run, as text.
    pub not_run: Vec<String>,
    /// The steps of the call.
    pub steps: usize,
}

impl Ran {
    /// How the call ended early, for the top of the reply.
    pub fn told(&self, surface: Surface) -> Option<String> {
        let mut out = match (&self.failed, &self.stopped) {
            (Some(e), _) => format!(
                "error: step {} of {} failed: {e}\n{}",
                self.ran + 1,
                self.steps,
                e.guidance_for(surface)
            ),
            (None, Some(why)) => {
                format!("stopped after step {} of {}: {why}", self.ran, self.steps)
            }
            (None, None) => return None,
        };
        if !self.not_run.is_empty() {
            out.push_str(&format!("\nnot run: {}", self.not_run.join("; ")));
        }
        Some(out)
    }

    /// The observation, whose first lines are the outcomes of the steps: those that only ran
    /// become one (`ok steps 1–6`), as the agent wrote them itself.
    pub fn fold(&self, observation: &str) -> String {
        let lines: Vec<&str> = observation.lines().collect();
        let same = |i: usize| {
            let plain = self.plain.get(i).and_then(Option::as_deref);
            plain.is_some() && plain == lines.get(i).copied()
        };
        let mut out: Vec<String> = Vec::new();
        let mut i = 0;
        while i < self.ran && i < lines.len() {
            let run = (i..self.ran).take_while(|&j| same(j)).count();
            if run > 1 {
                out.push(format!("ok steps {}–{}", i + 1, i + run));
            } else {
                out.push(lines[i].to_string());
            }
            i += run.max(1);
        }
        out.extend(lines[i..].iter().map(ToString::to_string));
        out.join("\n")
    }

    /// The same as data.
    pub fn data(&self) -> Value {
        json!({"steps": self.steps, "ran": self.ran, "stopped": self.stopped, "not_run": self.not_run})
    }
}

/// Runs `steps` in order, each as a call of its own would. A step that fails ends the call, and
/// so does one after which the next was not meant for the page as it is now.
pub(super) fn run(b: &mut dyn Backend, steps: Vec<Action>) -> Ran {
    let total = steps.len();
    let mut out = Ran {
        outcome: None,
        ran: 0,
        plain: Vec::new(),
        stopped: None,
        failed: None,
        not_run: Vec::new(),
        steps: total,
    };
    let clip = |a: Action| pageon_agent::quote::clip(&a.to_string(), 80);
    let mut steps = steps.into_iter();
    for step in steps.by_ref() {
        if b.client().stopped() {
            out.stopped = Some("the call was cancelled".into());
            out.not_run.push(clip(step));
            break;
        }
        match b.act(step) {
            Ok(o) => {
                out.ran += 1;
                let line = o.to_string();
                out.plain
                    .push((line == format!("ok {}", o.action)).then_some(line));
                let why = (out.ran < total).then(|| why_stop(&o)).flatten();
                out.outcome = Some(match out.outcome.take() {
                    Some(before) => before.then(o),
                    None => o,
                });
                if why.is_some() {
                    out.stopped = why;
                    break;
                }
            }
            Err(e) => {
                out.failed = Some(e);
                break;
            }
        }
    }
    out.not_run.extend(steps.map(clip));
    out
}

/// Why the steps after this outcome must not run.
fn why_stop(o: &Outcome) -> Option<String> {
    if let Some(r) = o.requests.iter().find(|r| crate::policy::was_refused(r)) {
        return crate::policy::failure(r);
    }
    if !o.invalid.is_empty() {
        return Some("the form was not sent".into());
    }
    if o.closed {
        return Some("the page closed its tab".into());
    }
    if o.navigated.is_some() && !o.same_document {
        return Some("another page loaded".into());
    }
    o.refusal.as_ref().map(|_| "the site refused".into())
}

/// Lets the page's clock run while `expects` do not hold yet, at most `patience` ms.
pub(super) fn wait_for(
    b: &mut dyn Backend,
    expects: &[Expect],
    outcome: &mut Outcome,
    patience: u64,
) {
    if expects.is_empty() || outcome.requests.iter().any(crate::policy::was_refused) {
        return;
    }
    crate::verify::wait_for(expects, outcome, patience, &mut super::BackendFacts(b));
}

/// How long the expectations of a call to `tool` may take: `browser_wait` says it itself.
pub(super) fn patience(tool: &str, args: &Value) -> u64 {
    match tool {
        "browser_wait" => args["ms"].as_u64().unwrap_or(0),
        _ => PATIENCE_MS,
    }
}

/// The call that is left after `ran` steps, the last of which is to be done again: what an
/// approval runs.
pub(super) fn rest(params: &Value, ran: usize) -> Value {
    let mut rest = params.clone();
    if ran < 2 {
        return rest;
    }
    let args = &params["arguments"];
    if let Some(steps) = args["steps"].as_array() {
        rest["arguments"]["steps"] = json!(steps[(ran - 1).min(steps.len())..]);
    } else {
        // `browser_type` with submit: the text is there, Enter is left.
        rest["name"] = json!("browser_press");
        rest["arguments"] = json!({"key": "Enter"});
        for k in ["dialog", "expect"] {
            if !args[k].is_null() {
                rest["arguments"][k] = args[k].clone();
            }
        }
    }
    rest
}

/// Checks a call's arguments against the schema the tool lists: the first that is unknown, of
/// another type or missing, and what the tool takes.
pub(super) fn arguments(tool: &Value, args: &Value) -> Result<(), String> {
    let schema = &tool["inputSchema"];
    let empty = serde_json::Map::new();
    let known = schema["properties"].as_object().unwrap_or(&empty);
    let names = || match known.keys().map(String::as_str).collect::<Vec<_>>() {
        n if n.is_empty() => "it takes none".to_string(),
        n => format!("it takes {}", n.join(", ")),
    };
    let given = match args {
        Value::Null => &empty,
        Value::Object(o) => o,
        _ => return Err(format!("the arguments are not an object; {}", names())),
    };
    for (k, v) in given {
        let Some(want) = known.get(k) else {
            let k = pageon_agent::quote::clip(k, 40);
            return Err(format!("unknown argument {k:?}; {}", names()));
        };
        matches(k, want, v)?;
    }
    let required = schema["required"].as_array().into_iter().flatten();
    for k in required.filter_map(Value::as_str) {
        if given.get(k).is_none_or(Value::is_null) {
            return Err(format!("missing argument {k:?}; {}", names()));
        }
    }
    Ok(())
}

fn matches(name: &str, want: &Value, v: &Value) -> Result<(), String> {
    let Some(kind) = want["type"].as_str() else {
        return Ok(());
    };
    let ok = match kind {
        "string" => v.is_string(),
        "boolean" => v.is_boolean(),
        "integer" => v.is_i64() || v.is_u64(),
        "number" => v.is_number(),
        "array" => v.is_array(),
        "object" => v.is_object(),
        _ => true,
    };
    if !ok {
        // Its type alone: the value may be a password in the wrong place.
        let given = match v {
            Value::Null => "null",
            Value::Bool(_) => "a boolean",
            Value::Number(_) => "a number",
            Value::String(_) => "a string",
            Value::Array(_) => "an array",
            Value::Object(_) => "an object",
        };
        let article = if matches!(kind, "integer" | "array" | "object") {
            "an"
        } else {
            "a"
        };
        return Err(format!("{name:?} takes {article} {kind}, not {given}"));
    }
    if let Some(allowed) = want["enum"].as_array()
        && !allowed.contains(v)
    {
        let all: Vec<String> = allowed.iter().map(ToString::to_string).collect();
        return Err(format!("{name:?} takes {}", all.join(" or ")));
    }
    for item in v.as_array().into_iter().flatten() {
        matches(name, &want["items"], item).map_err(|e| format!("{e} (in the array)"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_checked_against_the_schema() {
        let tool = json!({"inputSchema": {"properties": {
            "ref": {"type": "string"},
            "limit": {"type": "integer"},
            "detail": {"type": "string", "enum": ["full", "compact"]},
            "expect": {"type": "array", "items": {"type": "string"}},
        }, "required": ["ref"]}});
        let says = |args: Value| arguments(&tool, &args).err().unwrap_or_default();
        assert_eq!(says(json!({"ref": "e1", "limit": 3})), "");
        assert_eq!(
            says(json!({"reff": "e1"})),
            "unknown argument \"reff\"; it takes detail, expect, limit, ref"
        );
        assert_eq!(
            says(json!({"ref": 5})),
            "\"ref\" takes a string, not a number"
        );
        assert_eq!(
            says(json!({"ref": "e1", "limit": "20"})),
            "\"limit\" takes an integer, not a string"
        );
        assert_eq!(
            says(json!({"ref": "e1", "detail": "some"})),
            "\"detail\" takes \"full\" or \"compact\""
        );
        assert_eq!(
            says(json!({"ref": "e1", "expect": [1]})),
            "\"expect\" takes a string, not a number (in the array)"
        );
        assert!(says(json!({"limit": 1})).starts_with("missing argument \"ref\""));
        assert!(says(json!([1])).starts_with("the arguments are not an object"));
    }

    #[test]
    fn steps_that_only_ran_are_one_line() {
        let p = |s: &str| Some(s.to_string());
        let ran = Ran {
            outcome: None,
            ran: 5,
            plain: vec![p("ok a"), p("ok b"), None, p("ok d"), p("ok e")],
            stopped: None,
            failed: None,
            not_run: Vec::new(),
            steps: 5,
        };
        assert_eq!(
            ran.fold("ok a\nok b\nok c · more\nok d\nok e v1→v2\n@page\n  x"),
            "ok steps 1–2\nok c · more\nok d\nok e v1→v2\n@page\n  x"
        );
        // Lines that are not the steps' stay.
        assert_eq!(ran.fold("other\nok b"), "other\nok b");
    }

    #[test]
    fn what_is_left_after_an_approval() {
        let act = json!({"name": "browser_act", "arguments": {"steps": ["a", "b", "c"], "expect": ["x"]}});
        assert_eq!(rest(&act, 1), act);
        assert_eq!(rest(&act, 2)["arguments"]["steps"], json!(["b", "c"]));
        let typed = json!({"name": "browser_type", "arguments": {"ref": "e1", "text": "t", "submit": true, "expect": ["x"]}});
        assert_eq!(
            rest(&typed, 2),
            json!({"name": "browser_press", "arguments": {"key": "Enter", "expect": ["x"]}})
        );
    }
}
