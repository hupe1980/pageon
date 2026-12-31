//! What a tool answers.

use super::*;

/// Checks the expectations of an action that ran, puts the answers at the top of its reply
/// (`structuredContent.expectations`), makes the reply an error when one failed, and keeps
/// them on the recorded step for workflows.
pub(super) fn verify(
    surface: Surface,
    b: &mut dyn Backend,
    expects: &[crate::verify::Expect],
    written: &[String],
    result: &mut Value,
) {
    if result["isError"].as_bool().unwrap_or(false) {
        return;
    }
    let outcome: Option<Outcome> =
        serde_json::from_value(result["structuredContent"]["outcome"].clone()).ok();
    let checks: Vec<crate::verify::Check> = expects
        .iter()
        .zip(written)
        .map(|(e, w)| crate::verify::check(e, w, outcome.as_ref(), &mut BackendFacts(b)))
        .collect();
    if let Some(rec) = b.recorder() {
        rec.checks(written.to_vec());
    }
    let failed = checks.iter().filter(|c| !c.ok).count();
    let mut lines: Vec<String> = checks.iter().map(ToString::to_string).collect();
    let at_rest = |o: &Outcome| o.action.starts_with("wait ") && o.settled.pending_timers == 0;
    if failed > 0 && outcome.as_ref().is_some_and(at_rest) {
        lines.push(format!(
            "The page has no timer left and may stay as it is. To ask the server again, {}",
            Fix::Open.render(surface)
        ));
    }
    let text = result["content"][0]["text"].as_str().unwrap_or_default();
    result["content"][0]["text"] = json!(format!("{}\n{text}", lines.join("\n")));
    result["structuredContent"]["expectations"] = json!(checks);
    if failed > 0 {
        result["isError"] = json!(true);
    }
}

/// Puts a line at the top of a reply and the structured `signed_in` beside it.
pub(super) fn prepend(result: &mut Value, line: &str, signed_in: Value) {
    let text = result["content"][0]["text"].as_str().unwrap_or_default();
    result["content"][0]["text"] = json!(format!("{line}\n{text}"));
    result["structuredContent"]["signed_in"] = signed_in;
}

/// Page-derived text between markers that name the page's origin and carry a random id, new
/// for each reply: the page cannot know the id, so it cannot end the block. No randomness, no
/// reply.
pub(crate) fn bounded(url: Option<&str>, text: &str) -> Result<String, String> {
    let origin = url
        .and_then(|u| url::Url::parse(u).ok())
        .map(|u| match u.origin() {
            o @ url::Origin::Tuple(..) => o.ascii_serialization(),
            url::Origin::Opaque(_) => format!("{}://", u.scheme()),
        })
        .unwrap_or_else(|| "about://".into());
    let mut id = [0u8; 8];
    getrandom::fill(&mut id).map_err(|e| format!("no randomness for the page-data id: {e}"))?;
    // 64 bits as 20 decimal digits: o200k splits digits in threes, so every id costs the
    // same few tokens (hex varies with the draw).
    let id = format!("{:020}", u64::from_le_bytes(id));
    Ok(format!(
        "<page-data origin=\"{origin}\" id=\"{id}\">\n{text}\n</page-data id=\"{id}\">"
    ))
}

/// Page text as a reply's text: [`bounded`] for models (MCP), as is for the command line,
/// Python and Rust, which print or parse it.
pub(super) fn for_model(
    surface: Surface,
    b: &mut dyn Backend,
    text: String,
) -> Result<String, String> {
    if surface != Surface::Mcp {
        return Ok(text);
    }
    let url = b.current_url();
    bounded(url.as_deref(), &text)
}

pub(super) fn text_result(text: String, structured: Value) -> Value {
    json!({"content": [{"type": "text", "text": text}], "structuredContent": structured})
}

/// Adds the step number to a result: `structuredContent.step` and a last line.
pub(super) fn stepped(b: &dyn Backend, mut result: Value) -> Value {
    // Console lines are read on request (the toolsets' read_console), not handed to every
    // model with every outcome.
    if let Some(o) = result["structuredContent"]["outcome"].as_object_mut() {
        o.remove("console");
    }
    // A site's refusal is surfaced at the top; the observation text starts with it.
    if let Some(r) = result["structuredContent"]["outcome"]
        .get("refusal")
        .cloned()
    {
        result["structuredContent"]["refusal"] = r;
    }
    let Some(n) = b.recorder().map(|r| r.len()).filter(|n| *n > 0) else {
        return result;
    };
    let step = n - 1;
    if let Some(t) = result["content"][0]["text"].as_str() {
        result["content"][0]["text"] = json!(format!("{t}\nstep {step}"));
    }
    result["structuredContent"]["step"] = json!(step);
    result
}

/// `browser_reset`: rebuilds the tabs as they were at a step, from the session's own recording.
pub(super) fn reset(surface: Surface, b: &mut dyn Backend, step: Option<u64>) -> Value {
    let Some(rec) = b.recorder() else {
        return tool_error(
            "unsupported",
            "this session keeps no recording".into(),
            Fix::Open.render(surface),
        );
    };
    let n = rec.len();
    if n == 0 {
        return tool_error("no_page", no_page(), Fix::Open.render(surface));
    }
    let steps = rec.steps();
    let k = match step {
        Some(s) => usize::try_from(s).unwrap_or(usize::MAX),
        // The last action, with the time its expectations took.
        None => {
            let waited = steps.iter().rev();
            let waited = waited.take_while(|s| s.action.starts_with("await "));
            n.saturating_sub(2 + waited.count())
        }
    };
    if k >= n {
        let why = if rec.truncated() {
            format!(
                "step {k} is not in the session's recording, which stopped at step {} (interruption or size limit)",
                n - 1
            )
        } else {
            format!("step {k} does not exist")
        };
        return tool_error("bad_step", why, format!("pass a step from 0 to {}", n - 1));
    }
    if let Err(e) = b.set_aside() {
        return tool_error("engine", e, Fix::Open.render(surface));
    }
    // What the steps downloaded was saved when they ran.
    let dir = b.keep().dir.take();
    let r = match b.recorder().map(|rec| rec.rewind(k)) {
        Some(Err(e)) => {
            b.keep().dir = dir;
            b.settle(true);
            return tool_error("bad_step", e, format!("pass a step from 0 to {}", n - 1));
        }
        _ => crate::replay::rerun(&mut Steps(b), &steps, k, &mut |_, _| {}),
    };
    b.again(None);
    b.keep().dir = dir;
    if let Err(d) = r {
        if let Some(rec) = b.recorder() {
            rec.cancel();
        }
        let kept = b.settle(true);
        let diff = d.diff().join("\n");
        let guidance = if kept {
            "nothing changed: the page is as before this call. Go on from it".to_string()
        } else {
            Fix::Open.render(surface)
        };
        return json!({
            "content": [{"type": "text", "text": format!(
                "error: cannot reset exactly: {d}\n{diff}\n{guidance}"
            )}],
            "structuredContent": {"error": {"kind": "diverged", "message": d.to_string(),
                "guidance": guidance, "divergence": d}},
            "isError": true,
        });
    }
    b.settle(false);
    // The agent goes on with the refs it has read in the other tabs.
    let now = b.tabs().current_id();
    for h in b.tabs().handles() {
        if Some(h) != now && b.select(h) {
            let _ = b.observe(false);
        }
    }
    if let Some(h) = now {
        b.select(h);
    }
    let obs = b.observe(true).unwrap_or_else(|e| e);
    let action = &steps[k].action;
    let text = format!("ok reset to step {k} ({action}); nothing was sent again\n\n{obs}");
    json!({"content": [{"type": "text", "text": text}],
        "structuredContent": {"step": k, "observation": obs}})
}

/// A picture and what it shows; `whole` is the viewport it is a part of.
pub(super) fn image_result(img: &crate::Image, whole: Option<&crate::Image>) -> Value {
    use base64::Engine as _;
    let block = |i: &crate::Image| json!({"type": "image", "data": base64::engine::general_purpose::STANDARD.encode(&i.bytes), "mimeType": i.format.mime()});
    let mut text = img.summary();
    if let Some(p) = img.place() {
        text.push_str(&format!("\n{p}"));
    }
    for n in &img.notes {
        text.push_str(&format!("\n{n}"));
    }
    if let Some(l) = &img.legend {
        text.push_str(&format!("\n{l}"));
    }
    if let Some(p) = &img.provenance {
        text.push_str(&format!("\n{p}"));
    }
    let mut content = vec![block(img)];
    if let Some(w) = whole {
        text.push_str(&format!(
            "\nsecond picture: the viewport, small, the part outlined ({} tokens)",
            w.tokens
        ));
        content.push(block(w));
    }
    content.push(json!({"type": "text", "text": text}));
    let a = img.area;
    json!({
        "content": content,
        "structuredContent": {
            "width": img.width, "height": img.height, "scale": img.scale, "tokens": img.tokens,
            "area": [a.x, a.y, a.width, a.height],
            "notes": img.notes, "legend": img.legend, "provenance": img.provenance,
        },
    })
}

/// Replace partial page output while retaining the negotiated protocol envelope.
pub(super) fn report_stop(surface: Surface, result: &mut Value, stop: crate::SandboxStop) {
    use crate::StopKind;
    let message = match stop.kind {
        StopKind::Deadline => "The page did not answer in time",
        StopKind::RequestLimit => "Session request limit reached",
        StopKind::PayloadLimit => "Session payload limit reached",
        StopKind::MemoryLimit => "Renderer memory limit reached",
        StopKind::Cancelled => "Session cancelled by host",
        StopKind::Renderer => "Renderer stopped responding",
    };
    let mut guidance = if stop.kind.recoverable() {
        format!(
            "The session goes on without its tabs: {}",
            Fix::Open.render(surface)
        )
    } else {
        "The session is over: start a new one".into()
    };
    if stop.dispatch == crate::StopDispatch::Unknown {
        guidance.insert_str(
            0,
            "Write outcome unknown: check the destination before retrying. ",
        );
    }
    let mut failure = tool_error("sandbox_stopped", message.into(), guidance);
    failure["structuredContent"]["sandbox_stop"] = json!(stop);
    for key in ["_meta", "resultType"] {
        if let Some(value) = result.get_mut(key) {
            failure[key] = value.take();
        }
    }
    *result = failure;
}

pub(super) fn tool_error(kind: &str, message: String, guidance: String) -> Value {
    // Errors quote URLs (a failed navigation): credential parameters stay out.
    let message = pageon_env::redact_params(&message).into_owned();
    let guidance = pageon_env::redact_params(&guidance).into_owned();
    json!({
        "content": [{"type": "text", "text": format!("error: {message}\n{guidance}")}],
        "structuredContent": {"error": {"kind": kind, "message": message, "guidance": guidance}},
        "isError": true,
    })
}

pub(super) type Reply = Result<Value, (i64, String)>;
