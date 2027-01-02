//! One tool call.

use super::*;

/// One tool call, its reply naming the tab while several are open.
pub(super) fn call(
    surface: Surface,
    b: &mut dyn Backend,
    params: &Value,
    people: People<'_>,
    notify: &mut dyn FnMut(Value),
) -> Reply {
    let name = params["name"].as_str().unwrap_or_default();
    // Told as the tool's own error, which a model reads and corrects.
    let bad = |why: String| {
        let why = match why.strip_prefix(&format!("{name}: ")) {
            Some(rest) => rest.to_string(),
            None => why,
        };
        tool_error(
            "bad_arguments",
            format!("{name}: {why}"),
            "nothing ran; correct the arguments and call it again".into(),
        )
    };
    if let Some(tool) = all_tools().iter().find(|t| t["name"] == name)
        && let Err(why) = run::arguments(tool, &params["arguments"])
    {
        return Ok(bad(why));
    }
    match call_tool(surface, b, params, people, notify) {
        Ok(r) => Ok(tagged(surface, b, r)),
        Err((-32602, why)) if !why.starts_with("unknown tool") => Ok(bad(why)),
        Err(e) => Err(e),
    }
}

pub(super) fn call_tool(
    surface: Surface,
    b: &mut dyn Backend,
    params: &Value,
    people: People<'_>,
    notify: &mut dyn FnMut(Value),
) -> Reply {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let args = params.get("arguments").cloned().unwrap_or(json!({}));
    let s = |k: &str| -> Result<String, (i64, String)> {
        args.get(k)
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| (-32602, format!("{name}: missing string argument {k:?}")))
    };
    let action = match name {
        "browser_crawl" => {
            let token = params.pointer("/_meta/progressToken").cloned();
            let stop = b.client().stop.clone();
            let mut purse = crawl::purse(b.usage());
            let reply = crawl::call(
                surface,
                b.crawls(),
                &mut purse,
                &args,
                token,
                stop.flag(),
                notify,
            );
            b.spend(purse.used);
            return Ok(reply);
        }
        "browser_receipt" => {
            if args
                .as_object()
                .is_none_or(|obj| obj.len() != 1 || !obj.contains_key("id"))
            {
                return Err((-32602, "Receipt lookups take only an id".into()));
            }
            let id = s("id")?;
            return Ok(match b.receipts().and_then(|h| h.detail(&id)) {
                Some(detail) => text_result(detail.to_string(), json!({"receipt":detail})),
                None => tool_error(
                    "unavailable",
                    "Receipt unavailable".into(),
                    "Use a recent receipt ID from this session.".into(),
                ),
            });
        }
        "browser_open" if !s("url")?.starts_with("download:") => {
            let url = s("url")?;
            return Ok(
                match crate::load::resolve_input(&url, b.allow_files())
                    .and_then(|target| tabs::visit(b, &target))
                {
                    Ok(mut o) => {
                        let expects = expectations(&args)?;
                        run::wait_for(b, &expects, &mut o, run::patience(name, &args));
                        let obs = b.observe(false).unwrap_or_else(|e| e);
                        // It begins with the step, which `o` tells as an opened address.
                        let obs = match obs.split_once('\n') {
                            Some((step, view)) if step.starts_with("ok goto ") => view.into(),
                            _ => obs,
                        };
                        let text = format!("{o}\n\n{obs}");
                        stepped(
                            b,
                            text_result(text, json!({"outcome": o, "observation": obs})),
                        )
                    }
                    Err(e) => open_error(surface, b, e),
                },
            );
        }
        "browser_observe" => {
            let mut full = args.get("full").and_then(Value::as_bool).unwrap_or(false);
            if let Some(d) = args.get("detail") {
                let detail = d
                    .as_str()
                    .and_then(pageon_agent::Detail::parse)
                    .ok_or_else(|| {
                        (
                            -32602,
                            format!("browser_observe: detail {d} is not \"full\" or \"compact\""),
                        )
                    })?;
                b.set_detail(detail);
                // Who names a detail wants to see the page in it.
                full = true;
            }
            if let Some(r) = args.get("ref").and_then(Value::as_str) {
                let part = crate::Read::Page {
                    filter: pageon_agent::Filter::All,
                    depth: u32::MAX,
                    root: Some(r.to_string()),
                    budget: b.budget(),
                };
                return Ok(match b.read(part) {
                    Ok(obs) => text_result(obs.clone(), json!({"observation": obs})),
                    Err(e) => tool_error(e.kind(), e.to_string(), e.guidance_for(surface)),
                });
            }
            return Ok(match b.observe(full) {
                Ok(obs) => text_result(obs.clone(), json!({"observation": obs})),
                Err(e) => tool_error("no_page", e, Fix::Open.render(surface)),
            });
        }
        "browser_find" => {
            let query = s("query")?;
            let scoped = args.get("under").is_some();
            let limit = match args.get("limit") {
                None => 20,
                Some(v) if scoped => v
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .unwrap_or(0),
                Some(v) => v
                    .as_u64()
                    .filter(|n| (1..=100).contains(n))
                    .ok_or_else(|| (-32602, "browser_find: limit is 1 to 100".to_string()))?
                    as usize,
            };
            if !scoped
                && !query.split(|c: char| !c.is_alphanumeric()).any(|w| {
                    w.chars().count() >= 2 || w.as_bytes().first().is_some_and(u8::is_ascii_digit)
                })
            {
                return Err((
                    -32602,
                    "browser_find: the query needs a number or a word of at least two characters, e.g. \"delete\""
                        .into(),
                ));
            }
            let read = if scoped {
                Read::FindUnder {
                    query,
                    limit,
                    under: s("under")?,
                }
            } else {
                Read::Find { query, limit }
            };
            return Ok(match b.read(read) {
                Ok(found) => text_result(found.clone(), json!({"found": found})),
                Err(e) if e.kind() == "no_page" => {
                    tool_error("no_page", no_page(), Fix::Open.render(surface))
                }
                Err(e) => tool_error(e.kind(), e.to_string(), e.guidance_for(surface)),
            });
        }
        "browser_view" if args.get("kind").and_then(Value::as_str) == Some("data") => {
            if let Some(name) = ["from", "links", "whole_page", "hidden"]
                .into_iter()
                .find(|name| args.get(*name).is_some())
            {
                let m = format!("browser_view: {name} is not for kind data: leave it out");
                return Err((-32602, m));
            }
            let read = match args.get("schema") {
                None => Read::Data { budget: b.budget() },
                Some(schema) => {
                    // Checked here too, so a bad schema costs no round trip to the page.
                    if let Err(e) = crate::data::Schema::parse(schema) {
                        let e = crate::ActionError::Schema(e);
                        return Ok(tool_error(e.kind(), e.to_string(), e.guidance_for(surface)));
                    }
                    Read::Extract {
                        schema: schema.clone(),
                    }
                }
            };
            let what = if matches!(read, Read::Data { .. }) {
                "data"
            } else {
                "records"
            };
            return Ok(match b.read(read) {
                Ok(v) => {
                    let parsed: Value = serde_json::from_str(&v).unwrap_or(Value::Null);
                    let structured = if what == "data" {
                        json!({ "data": parsed })
                    } else {
                        parsed
                    };
                    match for_model(surface, b, format!("@{what}\n{v}")) {
                        Ok(t) => text_result(t, structured),
                        Err(e) => tool_error("engine", e, Fix::Open.render(surface)),
                    }
                }
                Err(e) if e.kind() == "no_page" => {
                    tool_error("no_page", no_page(), Fix::Open.render(surface))
                }
                Err(e) => tool_error(e.kind(), e.to_string(), e.guidance_for(surface)),
            });
        }
        "browser_view" => {
            let kind = match s("kind")?.as_str() {
                "markdown" => Dump::Markdown(MarkdownOptions::default()),
                "text" => Dump::TextPart(0),
                "requests" => Dump::Requests,
                "console" => Dump::Console,
                "errors" => Dump::Errors,
                other => return Err((-32602, format!("browser_view: unknown kind {other:?}"))),
            };
            let mut kind = kind;
            if let Some(from) = args.get("from") {
                let from = from.as_u64().and_then(|n| usize::try_from(n).ok());
                match (&mut kind, from) {
                    (Dump::Markdown(o), Some(n)) => o.from = n,
                    (Dump::TextPart(at), Some(n)) => *at = n,
                    _ => {
                        let m = "browser_view: from must be the number a part of the markdown or text ended with";
                        return Err((-32602, m.into()));
                    }
                }
            }
            for name in ["links", "whole_page", "hidden"] {
                match (&mut kind, args.get(name)) {
                    (_, None) => {}
                    (Dump::Markdown(o), Some(&Value::Bool(on))) => match name {
                        "hidden" => o.hidden = on,
                        "whole_page" => o.whole_page = on,
                        _ if on => o.links = MarkdownLinks::Definitions,
                        _ => {}
                    },
                    (Dump::Markdown(_), _) => {
                        return Err((-32602, format!("browser_view: {name} must be a boolean")));
                    }
                    // What the view does anyway.
                    (_, Some(&Value::Bool(false))) => {}
                    (Dump::TextPart(_), Some(&Value::Bool(true))) if name == "whole_page" => {}
                    _ => {
                        return Err((
                            -32602,
                            format!("browser_view: {name} is for kind markdown only: leave it out"),
                        ));
                    }
                }
            }
            return Ok(
                match b.view(kind).map(|v| crate::parts::worded(v, surface)) {
                    Ok(v) => match for_model(surface, b, v.clone()) {
                        Ok(t) => text_result(t, json!({"view": v})),
                        Err(e) => tool_error("engine", e, Fix::Open.render(surface)),
                    },
                    Err(e) => tool_error("no_page", e, Fix::Open.render(surface)),
                },
            );
        }
        "browser_screenshot" => {
            let flag = |k: &str| args.get(k).and_then(Value::as_bool).unwrap_or(false);
            let format = match args.get("format").and_then(Value::as_str) {
                None | Some("png") => crate::Format::Png,
                Some("jpeg" | "jpg") => crate::Format::Jpeg { quality: 80 },
                Some(other) => {
                    return Err((
                        -32602,
                        format!("browser_screenshot: format {other:?} is not png or jpeg"),
                    ));
                }
            };
            let invalid = |e: String| (-32602, format!("browser_screenshot: {e}"));
            let element = args.get("ref").and_then(Value::as_str);
            let region = match args.get("region") {
                None | Some(Value::Null) => None,
                Some(r) => Some(super::toolset::region(r).map_err(invalid)?),
            };
            if usize::from(element.is_some())
                + usize::from(region.is_some())
                + usize::from(flag("full_page"))
                > 1
            {
                return Err(invalid("pass one of ref, region and full_page".into()));
            }
            // Who states a scale wants that picture; else it is made for a model to look at.
            let scale = args.get("scale").and_then(Value::as_f64);
            let options = crate::ScreenshotOptions {
                area: match region {
                    Some(r) => crate::Area::ViewportClip(r),
                    None if flag("full_page") => crate::Area::FullPage,
                    None => crate::Area::Viewport,
                },
                scale: scale.unwrap_or(1.0) as f32,
                fit: scale.is_none(),
                budget: scale.is_none().then(|| b.budget()),
                format,
                marks: flag("marks"),
                mask: flag("mask"),
                outline: None,
            };
            let img = match element {
                Some(r) => b.crop(r, &options),
                None => b.screenshot(&options),
            };
            return Ok(match img {
                Ok(img) => {
                    let whole = (options.fit && (element.is_some() || region.is_some()))
                        .then(|| img.overview(options.mask))
                        .flatten()
                        .and_then(|o| b.screenshot(&o).ok());
                    image_result(&img, whole.as_ref())
                }
                Err(e) => tool_error(e.kind(), e.to_string(), e.guidance_for(surface)),
            });
        }
        "browser_takeover" => {
            let (reason, secs) = match takeover_args(surface, b, &args) {
                Ok(x) => x,
                Err(r) => return r,
            };
            let progress = params
                .get("_meta")
                .and_then(|m| m.get("progressToken"))
                .cloned();
            // The reason may carry page text (through the agent): quoted and clipped, and the
            // URL travels in `_meta.url`, so clients never parse it out of the message.
            let why = pageon_agent::quote::quote(&pageon_agent::quote::clip(&reason, 200));
            // The URL is for the person, never the model: with URL elicitation the client
            // shows it to its user; otherwise it goes in the progress notification's `_meta`
            // and on stderr (both for the host and the operator). Tool results never hold it.
            let mut ready = |url: &str| {
                eprintln!("takeover: open {url} (reason {why})");
                if let Some(eid) = people.elicit {
                    notify(
                        json!({"jsonrpc": "2.0", "id": eid, "method": "elicitation/create", "params": {
                            "mode": "url",
                            "elicitationId": eid,
                            "url": url,
                            "message": takeover_message(&why),
                        }}),
                    );
                }
                if let Some(t) = &progress {
                    let mut p = json!({"progressToken": t, "progress": 0});
                    if people.elicit.is_some() {
                        p["message"] = json!(format!(
                            "A person is needed (reason {why}): the link was sent to them"
                        ));
                    } else {
                        p["message"] = json!(format!(
                            "A person is needed (reason {why}): open {url} and press Done when finished"
                        ));
                        p["_meta"] = json!({"url": url});
                    }
                    notify(
                        json!({"jsonrpc": "2.0", "method": "notifications/progress", "params": p}),
                    );
                }
            };
            let had = challenged(b);
            let live = match crate::takeover::Live::start(&reason, people.live) {
                Ok(live) => live,
                Err(e) => return Ok(takeover_done(surface, b, Err(e), secs, had, false)),
            };
            let at = b.current_url().unwrap_or_default();
            let own = people.plugins;
            let waiting = match own.and_then(|p| p.hand_off(&reason, &had, at, live.url())) {
                Some(Ok(waiting)) => Some(waiting),
                Some(Err(why)) => return Ok(nobody(why)),
                None => {
                    ready(live.url());
                    None
                }
            };
            let r = live.wait(
                std::time::Duration::from_secs(secs),
                &mut Drive(b),
                &mut || {
                    let answer = waiting.as_ref()?.answer()?;
                    Some(match answer {
                        Ok(()) => crate::takeover::Ended::Done,
                        Err(why) => crate::takeover::Ended::Refused { why },
                    })
                },
            );
            if waiting.is_none()
                && let Some(eid) = people.elicit
            {
                notify(
                    json!({"jsonrpc": "2.0", "method": "notifications/elicitation/complete",
                    "params": {"elicitationId": eid}}),
                );
            }
            return Ok(takeover_done(surface, b, r, secs, had, waiting.is_some()));
        }
        "browser_tabs" => return tabs_tool(surface, b, &args),
        "browser_reset" => {
            return Ok(reset(surface, b, args.get("step").and_then(Value::as_u64)));
        }
        "browser_workflow_save" => {
            let Some(rec) = b.recorder() else {
                return Ok(tool_error(
                    "unsupported",
                    "this session keeps no steps".into(),
                    "start the server without --replay, or record with --record".into(),
                ));
            };
            let steps = rec.steps();
            return Ok(match crate::workflow::compile(&steps) {
                Ok(wf) => {
                    let text = std::iter::once(format!(
                        "workflow: {} steps from {}{}",
                        wf.steps.len(),
                        wf.start,
                        if wf.params.is_empty() {
                            String::new()
                        } else {
                            format!(
                                "; parameters: {}",
                                wf.params
                                    .iter()
                                    .map(|p| p.name.as_str())
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            )
                        }
                    ))
                    .chain(
                        wf.steps
                            .iter()
                            .enumerate()
                            .map(|(i, s)| format!("{} {s}", i + 1)),
                    )
                    .collect::<Vec<_>>()
                    .join("\n");
                    text_result(text, json!({"workflow": wf}))
                }
                Err(e) => tool_error(
                    "no_page",
                    e,
                    format!("{} first, act, then save", Fix::Open.render(surface)),
                ),
            });
        }
        "browser_workflow_run" => {
            let wf: crate::workflow::Workflow =
                match args.get("workflow").cloned().map(serde_json::from_value) {
                    Some(Ok(w)) => w,
                    Some(Err(e)) => {
                        return Ok(tool_error(
                            "invalid_workflow",
                            format!("not a workflow: {e}"),
                            "pass the JSON returned when the workflow was saved".into(),
                        ));
                    }
                    None => return Err((-32602, "browser_workflow_run: missing workflow".into())),
                };
            let params: std::collections::HashMap<String, String> = args
                .get("params")
                .and_then(Value::as_object)
                .map(|m| {
                    m.iter()
                        .filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string())))
                        .collect()
                })
                .unwrap_or_default();
            let mut lines = Vec::new();
            let r = crate::workflow::run(
                &mut Steps(b),
                &wf,
                &params,
                LoadOptions::default(),
                &mut |l| {
                    lines.push(l.to_string());
                },
            );
            return Ok(match r {
                Ok(report) => {
                    lines.push(report.to_string());
                    if let Some(stop) = &report.stop {
                        lines.push(String::new());
                        lines.push(stop.view.clone());
                    }
                    stepped(
                        b,
                        text_result(
                            lines.join("\n"),
                            serde_json::to_value(&report).unwrap_or(Value::Null),
                        ),
                    )
                }
                Err(e) => tool_error(
                    "invalid_workflow",
                    e,
                    "pass every parameter the workflow names, as strings".into(),
                ),
            });
        }
        "browser_lookahead" => {
            let actions = match run::parse(b, &args, "actions") {
                Ok(a) => a,
                Err(refused) => return Ok(refused),
            };
            if !b.has_tab() {
                return Ok(tool_error("no_page", no_page(), Fix::Open.render(surface)));
            }
            return Ok(match b.lookahead(actions) {
                Ok(la) => {
                    let mut told = serde_json::to_value(&la).unwrap_or(Value::Null);
                    if let Some(e) = &la.error {
                        told["error"] = json!({"kind": e.kind(), "message": e.to_string(),
                            "guidance": e.guidance_for(surface)});
                    }
                    // That a step would fail is an answer, beside what the steps before it did.
                    text_result(la.display_for(surface).to_string(), told)
                }
                Err(e) if e == UNFORKABLE => tool_error(
                    "unsupported",
                    e,
                    "use a sandboxed session for lookahead".into(),
                ),
                Err(e) => tool_error("engine", e, "the page is unchanged; try again".into()),
            });
        }
        "browser_act" => match run::parse(b, &args, "steps") {
            Ok(steps) => steps,
            Err(refused) => return Ok(refused),
        },
        "browser_call_tool" => vec![Action::Tool {
            name: s("name")?,
            origin: args
                .get("origin")
                .and_then(Value::as_str)
                .map(str::to_string),
            input: args.get("arguments").cloned().unwrap_or_else(|| json!({})),
        }],
        "browser_click" => {
            let how = args.get("how").and_then(Value::as_str).unwrap_or_default();
            match Action::click_how(&s("ref")?, how) {
                Ok(a) => vec![a],
                Err(e) => {
                    return Ok(tool_error(
                        "invalid_arguments",
                        format!("browser_click: {e}"),
                        "nothing ran; correct the arguments and call it again".into(),
                    ));
                }
            }
        }
        "browser_hover" => vec![Action::hover(&s("ref")?)],
        "browser_drag" => vec![Action::Drag(s("ref")?, s("to")?)],
        "browser_scroll" => {
            let target = args.get("ref").and_then(Value::as_str).map(str::to_string);
            let direction = args.get("direction").and_then(Value::as_str);
            let by = match direction {
                None if target.is_some() => crate::ScrollBy::IntoView,
                _ => {
                    let d = direction.unwrap_or("down");
                    let text = match args.get("pixels").and_then(Value::as_f64) {
                        Some(px) => format!("scroll {d} {px}"),
                        None => format!("scroll {d}"),
                    };
                    match text.parse::<Action>() {
                        Ok(Action::Scroll { by, .. }) => by,
                        Ok(_) => crate::ScrollBy::IntoView,
                        Err(e) => return Err((-32602, format!("browser_scroll: {e}"))),
                    }
                }
            };
            vec![Action::Scroll {
                target,
                by,
                point: None,
            }]
        }
        "browser_type" => {
            let mut v = vec![Action::Type(s("ref")?, s("text")?)];
            if args.get("submit").and_then(Value::as_bool).unwrap_or(false) {
                v.push(Action::Press("Enter".into()));
            }
            v
        }
        "browser_upload" => {
            let files: Vec<String> = args
                .get("files")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            if files.is_empty() {
                return Err((
                    -32602,
                    "browser_upload: files must list staged file names".into(),
                ));
            }
            vec![Action::Upload(s("ref")?, files)]
        }
        "browser_press" => vec![Action::Press(s("key")?)],
        "browser_paste" => vec![Action::Paste(
            args.get("ref").and_then(Value::as_str).map(str::to_string),
            s("text")?,
        )],
        "browser_select" => {
            let values: Vec<String> = args
                .get("values")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect()
                })
                .filter(|v: &Vec<String>| !v.is_empty())
                .ok_or_else(|| {
                    (
                        -32602,
                        "browser_select: values must be a non-empty array of strings".to_string(),
                    )
                })?;
            vec![Action::Select(s("ref")?, values)]
        }
        "browser_wait" => {
            let ms = args
                .get("ms")
                .and_then(Value::as_u64)
                .filter(|&m| m <= 60_000)
                .ok_or_else(|| {
                    (
                        -32602,
                        "browser_wait: ms must be an integer from 0 to 60000".to_string(),
                    )
                })?;
            // With expectations, until they hold.
            let checks = args["expect"].as_array().is_some_and(|e| !e.is_empty());
            vec![Action::Wait(if checks { 0 } else { ms })]
        }
        // A download of this tab, opened as a page from its bytes.
        "browser_open" => vec![Action::Goto(s("url")?)],
        "browser_back" => vec![Action::Back],
        "browser_forward" => vec![Action::Forward],
        other => return Err((-32602, format!("unknown tool {other:?}"))),
    };
    if !b.has_tab() {
        return Ok(tool_error("no_page", no_page(), Fix::Open.render(surface)));
    }
    let answer = match args.get("dialog") {
        None => None,
        Some(Value::String(answer))
            if DIALOG_TOOLS.contains(&name)
                && !answer.starts_with("secret://")
                && answer.len() <= 4096 =>
        {
            Some(answer)
        }
        _ => {
            return Err((
                -32602,
                "dialog requires plain text up to 4096 bytes on a supported action".into(),
            ));
        }
    };
    let steps: Vec<Action> = action
        .into_iter()
        .map(|a| match answer {
            Some(answer) => Action::WithDialog(Box::new(a), answer.clone()),
            None => a,
        })
        .collect();
    let mut ran = run::run(b, steps);
    if let (0, 1, Some(e)) = (ran.ran, ran.steps, &ran.failed) {
        return Ok(tool_error(e.kind(), e.to_string(), e.guidance_for(surface)));
    }
    if let (None, None, Some(outcome)) = (&ran.failed, &ran.stopped, &mut ran.outcome) {
        let expects = expectations(&args)?;
        run::wait_for(b, &expects, outcome, run::patience(name, &args));
    }
    // The observation starts with the outcome lines of the actions, then what changed.
    let obs = b.observe(false).unwrap_or_else(|e| e);
    let obs = if ran.steps > 1 { ran.fold(&obs) } else { obs };
    let text = match ran.told(surface) {
        Some(end) => format!("{end}\n\n{obs}"),
        None => obs.clone(),
    };
    let mut result = text_result(text, json!({"outcome": ran.outcome, "observation": obs}));
    if ran.steps > 1 {
        result["structuredContent"]["run"] = ran.data();
    }
    if let Some(e) = &ran.failed {
        result["structuredContent"]["error"] = json!({
            "kind": e.kind(),
            "message": format!("step {} of {} failed: {e}", ran.ran + 1, ran.steps),
            "guidance": e.guidance_for(surface),
        });
        result["isError"] = json!(true);
    }
    Ok(stepped(b, result))
}

/// The expectations of a call.
pub(super) fn expectations(args: &Value) -> Result<Vec<crate::verify::Expect>, (i64, String)> {
    let written: Vec<&str> = args["expect"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    crate::verify::parse_all(&written).map_err(|e| (-32602, e))
}
