//! States and values of accessible nodes (ARIA attributes over native HTML state).

use pageon_dom::{Dom, NodeId};

/// A checkbox-like state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Checked {
    /// Not checked.
    False,
    /// Checked.
    True,
    /// Partially checked (`aria-checked="mixed"`, or an `indeterminate` checkbox).
    Mixed,
}

/// States of an accessible node.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct States {
    /// Checked state of checkbox-like roles.
    pub checked: Option<Checked>,
    /// Disabled (natively or by `aria-disabled`).
    pub disabled: bool,
    /// Expanded (`Some(false)` = collapsed).
    pub expanded: Option<bool>,
    /// Pressed state of a toggle button.
    pub pressed: Option<Checked>,
    /// Its value can be read but not changed.
    pub readonly: bool,
    /// Selected (options, tabs, rows).
    pub selected: bool,
    /// Required.
    pub required: bool,
    /// Invalid (`aria-invalid` other than `false`).
    pub invalid: bool,
    /// Heading level.
    pub level: Option<u8>,
    /// Modal dialog (`aria-modal="true"`, or opened with `showModal()`).
    pub modal: bool,
    /// Focused.
    pub focused: bool,
}

fn is(dom: &Dom, id: NodeId, local: &str) -> bool {
    dom.get(id).is_some_and(|n| n.is_html(local))
}

fn aria_true(dom: &Dom, id: NodeId, attr: &str) -> bool {
    dom.aria(id, attr)
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"))
}

/// The selected `<option>`s of a `<select>`: those with `selected`; for a single-select box with
/// none, the first enabled option (as browsers show it).
pub(crate) fn selected_options(dom: &Dom, select: NodeId) -> Vec<NodeId> {
    let options: Vec<NodeId> = dom
        .traverse(select)
        .filter_map(|e| match e {
            pageon_dom::Edge::Enter(id) if is(dom, id, "option") => Some(id),
            _ => None,
        })
        .collect();
    let multiple = dom
        .get(select)
        .is_some_and(|n| n.attr("multiple").is_some());
    let chosen: Vec<NodeId> = options
        .iter()
        .copied()
        .filter(|&o| {
            dom.control(o)
                .and_then(|c| c.selected)
                .unwrap_or_else(|| dom.get(o).is_some_and(|n| n.attr("selected").is_some()))
        })
        .collect();
    if multiple {
        return chosen;
    }
    if let Some(&last) = chosen.last() {
        return vec![last]; // the last `selected` wins in a single-select box
    }
    let size = dom
        .get(select)
        .and_then(|n| n.attr("size"))
        .and_then(|s| s.trim().parse::<u32>().ok())
        .unwrap_or(0);
    if size > 1 {
        return Vec::new();
    }
    options
        .into_iter()
        .find(|&o| dom.get(o).is_some_and(|n| n.attr("disabled").is_none()))
        .into_iter()
        .collect()
}

fn natively_disabled(dom: &Dom, id: NodeId) -> bool {
    let Some(n) = dom.get(id) else { return false };
    let form_control = [
        "button", "input", "select", "textarea", "optgroup", "option", "fieldset",
    ]
    .iter()
    .any(|t| n.is_html(t));
    if !form_control {
        return false;
    }
    if n.attr("disabled").is_some() {
        return true;
    }
    if n.is_html("option") {
        if let Some(p) = dom.parent(id).filter(|&p| is(dom, p, "optgroup")) {
            return dom.get(p).is_some_and(|g| g.attr("disabled").is_some());
        }
        return false;
    }
    // Inside a disabled fieldset, except within its first legend.
    let mut child = id;
    let mut cur = dom.parent(id);
    while let Some(p) = cur {
        if is(dom, p, "fieldset") && dom.get(p).is_some_and(|f| f.attr("disabled").is_some()) {
            let first_legend = dom.children(p).find(|&c| is(dom, c, "legend"));
            if first_legend != Some(child) {
                return true;
            }
        }
        child = p;
        cur = dom.parent(p);
    }
    false
}

/// Whether `aria-disabled` on a container counts for an element of this role: ARIA disables
/// the controls inside too.
fn inherits_disabled(role: &str) -> bool {
    matches!(
        role,
        "button"
            | "checkbox"
            | "combobox"
            | "link"
            | "listbox"
            | "menuitem"
            | "menuitemcheckbox"
            | "menuitemradio"
            | "option"
            | "radio"
            | "searchbox"
            | "slider"
            | "spinbutton"
            | "switch"
            | "tab"
            | "textbox"
            | "treeitem"
    )
}

/// The select looked at last and its selected options: each of its options asks.
pub(crate) type Chosen = Option<(NodeId, foldhash::HashSet<NodeId>)>;

/// States of element `id` with computed `role`.
pub(crate) fn states(dom: &Dom, id: NodeId, role: &str, chosen: &mut Chosen) -> States {
    let Some(n) = dom.get(id) else {
        return States::default();
    };
    let mut s = States::default();
    let checkable = matches!(
        role,
        "checkbox" | "radio" | "switch" | "menuitemcheckbox" | "menuitemradio"
    );
    if checkable {
        s.checked = Some(
            match dom
                .aria(id, "aria-checked")
                .map(|v| v.trim().to_ascii_lowercase())
            {
                Some(v) if v == "true" => Checked::True,
                Some(v) if v == "mixed" && role != "radio" && role != "switch" => Checked::Mixed,
                Some(v) if v == "false" => Checked::False,
                _ if role == "checkbox"
                    && n.is_html("input")
                    && dom.control(id).is_some_and(|c| c.indeterminate) =>
                {
                    Checked::Mixed
                }
                _ if n.is_html("input")
                    && dom
                        .control(id)
                        .and_then(|c| c.checked)
                        .unwrap_or(n.attr("checked").is_some()) =>
                {
                    Checked::True
                }
                _ => Checked::False,
            },
        );
    }
    s.disabled = natively_disabled(dom, id)
        || (pageon_dom::forms::is_form_associated(dom, id) && pageon_dom::forms::disabled(dom, id))
        || aria_true(dom, id, "aria-disabled")
        || (inherits_disabled(role)
            && dom
                .flat_ancestors(id)
                .any(|a| aria_true(dom, a, "aria-disabled")));
    s.expanded = match dom
        .aria(id, "aria-expanded")
        .map(|v| v.trim().to_ascii_lowercase())
    {
        Some(v) if v == "true" => Some(true),
        Some(v) if v == "false" => Some(false),
        _ if n.is_html("summary") => dom
            .parent(id)
            .filter(|&p| is(dom, p, "details"))
            .map(|p| dom.get(p).is_some_and(|d| d.attr("open").is_some())),
        _ if n.is_html("select") && role == "combobox" => Some(false),
        _ => opens(dom, id),
    };
    if role == "button" {
        s.pressed = match dom
            .aria(id, "aria-pressed")
            .map(|v| v.trim().to_ascii_lowercase())
            .as_deref()
        {
            Some("true") => Some(Checked::True),
            Some("false") => Some(Checked::False),
            Some("mixed") => Some(Checked::Mixed),
            _ => None,
        };
    }
    // Only fields of text have the attribute; ARIA has it for other widgets too.
    s.readonly = match role {
        "textbox" | "searchbox" | "spinbutton" | "combobox" if n.is_html("input") => {
            n.attr("readonly").is_some()
        }
        "textbox" if n.is_html("textarea") => n.attr("readonly").is_some(),
        "textbox" | "searchbox" | "spinbutton" | "combobox" | "slider" | "checkbox" | "switch"
        | "listbox" | "radiogroup" | "grid" | "gridcell" => aria_true(dom, id, "aria-readonly"),
        _ => false,
    };
    s.selected = aria_true(dom, id, "aria-selected")
        || (n.is_html("option")
            && std::iter::successors(dom.parent(id), |&p| dom.parent(p))
                .find(|&p| is(dom, p, "select"))
                .is_some_and(|sel| {
                    if chosen.as_ref().is_none_or(|(s, _)| *s != sel) {
                        *chosen = Some((sel, selected_options(dom, sel).into_iter().collect()));
                    }
                    chosen.as_ref().is_some_and(|(_, o)| o.contains(&id))
                }));
    s.required = aria_true(dom, id, "aria-required")
        || (["input", "select", "textarea"].iter().any(|t| n.is_html(t))
            && n.attr("required").is_some());
    s.invalid = dom
        .aria(id, "aria-invalid")
        .map(|v| v.trim().to_ascii_lowercase())
        .is_some_and(|v| !v.is_empty() && v != "false")
        || pageon_dom::forms::user_invalid(dom, id);
    if role == "heading" {
        let native = n
            .local_name()
            .and_then(|l| l.strip_prefix('h'))
            .and_then(|d| d.parse::<u8>().ok());
        let aria = dom
            .aria(id, "aria-level")
            .and_then(|v| v.trim().parse::<u8>().ok())
            .filter(|&l| l > 0);
        s.level = aria.or(native).or(Some(2));
    }
    s.modal = matches!(role, "dialog" | "alertdialog") && aria_true(dom, id, "aria-modal");
    s
}

/// Whether the popover or dialog that a button opens is shown; `None` for a button that opens
/// none, or that stands in what it names (it closes it).
fn opens(dom: &Dom, id: NodeId) -> Option<bool> {
    let n = dom
        .get(id)
        .filter(|n| n.is_html("button") || n.is_html("input"))?;
    let is = |name: &str, words: &[&str]| {
        n.attr(name)
            .is_some_and(|v| words.iter().any(|w| v.eq_ignore_ascii_case(w)))
    };
    let popover = is("command", &["toggle-popover", "show-popover"]);
    let (named, popover) = match n.attr("commandfor") {
        Some(t) if popover || is("command", &["show-modal"]) => (t, popover),
        Some(_) => return None,
        None if is("popovertargetaction", &["hide"]) => return None,
        None => (n.attr("popovertarget")?, true),
    };
    let target = dom.find_by_id(dom.tree_scope(id).unwrap_or(dom.root()), named)?;
    let t = dom.get(target)?;
    let known = if popover {
        t.attr("popover").is_some()
    } else {
        t.is_html("dialog")
    };
    if !known || dom.flat_ancestors(id).any(|a| a == target) {
        return None;
    }
    Some(if popover {
        dom.popover_open(target)
    } else {
        t.attr("open").is_some()
    })
}

/// How far a progress bar is, in percent; a meter's value, with its end where it states one.
fn amount(dom: &Dom, id: NodeId, role: &str) -> Option<String> {
    let n = dom.get(id)?;
    let native = n.is_html("progress") || n.is_html("meter");
    let read = |aria: &str, attr: &str| {
        dom.aria(id, aria)
            .or_else(|| n.attr(attr).filter(|_| native))
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|v| v.is_finite())
    };
    let now = read("aria-valuenow", "value")?;
    let end = read("aria-valuemax", "max");
    if role == "meter" {
        return Some(end.map_or(now.to_string(), |end| format!("{now}/{end}")));
    }
    let start = read("aria-valuemin", "min").unwrap_or(0.0);
    let end = end.unwrap_or(if native { 1.0 } else { 100.0 });
    (end > start).then(|| {
        let share = ((now - start) / (end - start)).clamp(0.0, 1.0);
        format!("{}%", (share * 1000.0).round() / 10.0)
    })
}

/// The value of a form control or range widget.
pub(crate) fn value(dom: &Dom, id: NodeId, role: &str) -> Option<String> {
    let n = dom.get(id)?;
    // Whatever role they have, these hold a value in a format of their own.
    if n.is_html("input")
        && n.attr("type").is_some_and(|t| {
            ["date", "month", "week", "time", "datetime-local", "color"]
                .iter()
                .any(|k| t.eq_ignore_ascii_case(k))
        })
    {
        use pageon_dom::forms;
        let v = forms::sanitize(dom, id, &forms::value(dom, id));
        return Some(v).filter(|v| !v.is_empty());
    }
    if n.is_html("input")
        && n.attr("type")
            .is_some_and(|t| t.eq_ignore_ascii_case("file"))
    {
        let files = &dom.control(id)?.files;
        return (!files.is_empty()).then(|| files.join(", "));
    }
    match role {
        "textbox" | "searchbox" | "combobox" | "spinbutton" | "slider" if n.is_html("input") => {
            let ty = n
                .attr("type")
                .map(str::to_ascii_lowercase)
                .unwrap_or_default();
            if ty == "password" {
                // Never expose a password field's value, nor its length: only that it is filled.
                let v = dom
                    .control(id)
                    .and_then(|c| c.value.clone())
                    .or_else(|| n.attr("value").map(str::to_string));
                return v.filter(|v| !v.is_empty()).map(|_| "•••".to_string());
            }
            if ty == "range" {
                use pageon_dom::forms;
                return Some(forms::sanitize(dom, id, &forms::value(dom, id)));
            }
            dom.control(id)
                .and_then(|c| c.value.clone())
                .or_else(|| n.attr("value").map(str::to_string))
        }
        "textbox" if n.is_html("textarea") => Some(
            dom.control(id)
                .and_then(|c| c.value.clone())
                .unwrap_or_else(|| crate::text_content(dom, id)),
        ),
        "combobox" | "listbox" if n.is_html("select") => selected_options(dom, id)
            .first()
            .map(|&o| crate::name::normalize(&crate::text_content(dom, o))),
        "progressbar" | "meter" => dom
            .aria(id, "aria-valuetext")
            .map(str::to_string)
            .or_else(|| amount(dom, id, role)),
        "slider" | "spinbutton" | "scrollbar" | "separator" => dom
            .aria(id, "aria-valuetext")
            .or_else(|| dom.aria(id, "aria-valuenow"))
            .or_else(|| n.attr("value"))
            .map(str::to_string),
        _ => None,
    }
}
