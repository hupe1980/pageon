//! WebMCP's declarative API: forms with `toolname` are tools; their controls are the
//! parameters.

use super::{Api, ToolInfo, valid_name};

/// Most form tools listed per document.
pub(crate) const MAX_FORM_TOOLS: usize = 64;
/// Most properties of one form tool.
const MAX_PROPERTIES: usize = 100;

/// The form tools of a realm's document (WebMCP's declarative API): every form with a valid
/// `toolname` and a `tooldescription`, under `registerTool`'s rules (secure context, the
/// `tools` permissions-policy feature); a name an imperative tool holds is skipped. Each keeps
/// its id while its form keeps its name.
pub(crate) fn declared(realm: &crate::realm::Realm) -> Vec<ToolInfo> {
    let (allowed, origin, third_party) = {
        let st = realm.st.borrow();
        let secure = pageon_net::site::trustworthy(&st.client.url);
        (
            secure && st.client.tools,
            st.origin.clone(),
            st.client.third_party(),
        )
    };
    if !allowed {
        return Vec::new();
    }
    let dom = realm.dom.borrow();
    let mut taken: Vec<String> = realm
        .st
        .borrow()
        .tools
        .iter()
        .map(|t| t.info.name.clone())
        .collect();
    let mut out = Vec::new();
    let forms: Vec<pageon_dom::NodeId> = dom
        .traverse(dom.root())
        .filter_map(|e| match e {
            pageon_dom::Edge::Enter(n) if dom.get(n).is_some_and(|x| x.is_html("form")) => Some(n),
            _ => None,
        })
        .collect();
    for form in forms {
        if out.len() >= MAX_FORM_TOOLS {
            break;
        }
        let Some(node) = dom.get(form) else { continue };
        let (Some(name), Some(description)) = (node.attr("toolname"), node.attr("tooldescription"))
        else {
            continue;
        };
        let (name, description) = (name.trim().to_string(), description.trim().to_string());
        if !valid_name(&name) || description.is_empty() || taken.contains(&name) {
            continue;
        }
        taken.push(name.clone());
        let autosubmit = node.attr("toolautosubmit").is_some();
        let id = {
            let mut st = realm.st.borrow_mut();
            match st
                .declared
                .iter()
                .find(|(f, n, _)| *f == form && *n == name)
            {
                Some(&(_, _, id)) => id,
                None => {
                    let id = {
                        let mut sh = realm.shared.borrow_mut();
                        sh.tool_seq += 1;
                        sh.tool_seq
                    };
                    st.declared.push((form, name.clone(), id));
                    id
                }
            }
        };
        out.push(ToolInfo {
            id,
            form: Some(form),
            autosubmit,
            name,
            title: None,
            description,
            input_schema: Some(schema(&dom, form).to_string()),
            output_schema: None,
            read_only: false,
            consequential: false,
            untrusted_content: false,
            debugging: false,
            api: Api::Form,
            origin: origin.clone(),
            script: "form".into(),
            third_party,
        });
    }
    // Forget the ids of forms that are no longer tools under that name.
    let live: Vec<(pageon_dom::NodeId, String)> = out
        .iter()
        .filter_map(|t| t.form.map(|f| (f, t.name.clone())))
        .collect();
    realm
        .st
        .borrow_mut()
        .declared
        .retain(|(f, n, _)| live.iter().any(|(lf, ln)| lf == f && ln == n));
    out
}

/// The controls of a form that are tool parameters, in tree order: (name, node).
pub(crate) fn parameters(
    dom: &pageon_dom::Dom,
    form: pageon_dom::NodeId,
) -> Vec<(String, pageon_dom::NodeId)> {
    let form_id = dom.get(form).and_then(|n| n.attr("id")).map(str::to_string);
    let mut out: Vec<(String, pageon_dom::NodeId)> = Vec::new();
    for e in dom.traverse(dom.root()) {
        let pageon_dom::Edge::Enter(n) = e else {
            continue;
        };
        let Some(node) = dom.get(n) else { continue };
        if !(node.is_html("input") || node.is_html("select") || node.is_html("textarea")) {
            continue;
        }
        // Its form: the `form` attribute, else the nearest form ancestor.
        let owner = match node.attr("form") {
            Some(f) => form_id.as_deref() == Some(f),
            None => {
                dom.ancestors(n)
                    .find(|&a| dom.get(a).is_some_and(|x| x.is_html("form")))
                    == Some(form)
            }
        };
        let Some(name) = node.attr("name").filter(|s| !s.is_empty()) else {
            continue;
        };
        let ty = node.attr("type").unwrap_or("text").to_ascii_lowercase();
        let excluded = node.is_html("input")
            && matches!(
                ty.as_str(),
                "submit" | "reset" | "button" | "image" | "hidden" | "file"
            );
        if !owner || excluded || node.attr("disabled").is_some() {
            continue;
        }
        // A radio group is one parameter.
        if out.iter().any(|(m, _)| m == name) {
            continue;
        }
        out.push((name.to_string(), n));
        if out.len() >= MAX_PROPERTIES {
            break;
        }
    }
    out
}

fn text_of(dom: &pageon_dom::Dom, n: pageon_dom::NodeId) -> String {
    let mut s = String::new();
    for e in dom.traverse(n) {
        if let pageon_dom::Edge::Enter(t) = e
            && let Some(pageon_dom::NodeData::Text(x)) = dom.get(t).map(|x| &x.data)
        {
            s.push_str(x);
            s.push(' ');
        }
    }
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A control's description: `toolparamdescription`, else its label's text.
fn described(dom: &pageon_dom::Dom, n: pageon_dom::NodeId) -> Option<String> {
    let node = dom.get(n)?;
    if let Some(d) = node.attr("toolparamdescription") {
        return Some(d.trim().to_string()).filter(|d| !d.is_empty());
    }
    let label = node
        .attr("id")
        .and_then(|id| {
            dom.traverse(dom.root()).find_map(|e| match e {
                pageon_dom::Edge::Enter(l)
                    if dom
                        .get(l)
                        .is_some_and(|x| x.is_html("label") && x.attr("for") == Some(id)) =>
                {
                    Some(l)
                }
                _ => None,
            })
        })
        .or_else(|| {
            dom.ancestors(n)
                .find(|&a| dom.get(a).is_some_and(|x| x.is_html("label")))
        })?;
    Some(text_of(dom, label)).filter(|t| !t.is_empty())
}

/// The options of a `<select>` or a radio group: (value, visible text).
fn choices(
    dom: &pageon_dom::Dom,
    form: pageon_dom::NodeId,
    n: pageon_dom::NodeId,
) -> Vec<(String, String)> {
    let Some(node) = dom.get(n) else {
        return Vec::new();
    };
    if node.is_html("select") {
        return dom
            .traverse(n)
            .filter_map(|e| match e {
                pageon_dom::Edge::Enter(o) if dom.get(o).is_some_and(|x| x.is_html("option")) => {
                    let text = text_of(dom, o);
                    let value = dom
                        .get(o)?
                        .attr("value")
                        .map_or_else(|| text.clone(), str::to_string);
                    Some((value, text))
                }
                _ => None,
            })
            .collect();
    }
    let name = node.attr("name").unwrap_or_default().to_string();
    dom.traverse(form)
        .filter_map(|e| match e {
            pageon_dom::Edge::Enter(r) => {
                let x = dom.get(r)?;
                let radio = x.is_html("input")
                    && x.attr("type")
                        .is_some_and(|t| t.eq_ignore_ascii_case("radio"))
                    && x.attr("name") == Some(name.as_str());
                radio.then(|| {
                    let value = x.attr("value").unwrap_or("on").to_string();
                    (value.clone(), described(dom, r).unwrap_or(value))
                })
            }
            _ => None,
        })
        .collect()
}

/// The JSON Schema of a form tool's input, from its controls.
pub(crate) fn schema(dom: &pageon_dom::Dom, form: pageon_dom::NodeId) -> serde_json::Value {
    use serde_json::{Value as J, json};
    let mut properties = serde_json::Map::new();
    let mut required = Vec::new();
    for (name, n) in parameters(dom, form) {
        let Some(node) = dom.get(n) else { continue };
        let ty = node.attr("type").unwrap_or("text").to_ascii_lowercase();
        let num = |a: &str| node.attr(a).and_then(|v| v.trim().parse::<f64>().ok());
        let mut p = if node.is_html("select") || (node.is_html("input") && ty == "radio") {
            let opts = choices(dom, form, n);
            let one = json!({
                "type": "string",
                "enum": opts.iter().map(|(v, _)| J::from(v.as_str())).collect::<Vec<_>>(),
                "anyOf": opts.iter().map(|(v, t)| json!({"const": v, "title": t})).collect::<Vec<_>>(),
            });
            if node.is_html("select") && node.attr("multiple").is_some() {
                json!({"type": "array", "items": one})
            } else {
                one
            }
        } else if node.is_html("input") && ty == "checkbox" {
            json!({"type": "boolean"})
        } else if node.is_html("input") && matches!(ty.as_str(), "number" | "range") {
            let mut p = json!({"type": "number"});
            if let Some(v) = num("min") {
                p["minimum"] = json!(v);
            }
            if let Some(v) = num("max") {
                p["maximum"] = json!(v);
            }
            p
        } else {
            json!({"type": "string"})
        };
        if let Some(d) = described(dom, n) {
            p["description"] = json!(d);
        }
        if node.attr("required").is_some() {
            required.push(J::from(name.as_str()));
        }
        properties.insert(name, p);
    }
    let mut s = json!({"type": "object", "properties": properties});
    if !required.is_empty() {
        s["required"] = J::Array(required);
    }
    s
}
