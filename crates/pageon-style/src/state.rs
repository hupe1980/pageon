//! The state of an element that pseudo-classes read (`:checked`, `:hover`, `:invalid`), from
//! the document alone: the one answer for styles and for scripts' selectors.

use crate::Page;
use pageon_dom::{Dom, NodeId, Pointed, forms};
use style::selector_parser::{NonTSPseudoClass, extended_filtering};
use style_dom::ElementState as S;

/// Every state [`state`] knows.
pub(crate) const KNOWN: &[S] = &[
    S::ACTIVE,
    S::CHECKED,
    S::DEFAULT,
    S::DEFINED,
    S::DISABLED,
    S::ENABLED,
    S::FOCUS,
    S::FOCUSRING,
    S::FOCUS_WITHIN,
    S::HOVER,
    S::INDETERMINATE,
    S::INRANGE,
    S::INVALID,
    S::MODAL,
    S::OPEN,
    S::OPTIONAL_,
    S::OUTOFRANGE,
    S::PLACEHOLDER_SHOWN,
    S::POPOVER_OPEN,
    S::READONLY,
    S::READWRITE,
    S::REQUIRED,
    S::UNVISITED,
    S::URLTARGET,
    S::USER_INVALID,
    S::USER_VALID,
    S::VALID,
];

/// Whether an element matches a pseudo-class.
pub fn matches_pseudo_class(
    dom: &Dom,
    id: NodeId,
    page: Page<'_>,
    pseudo_class: &NonTSPseudoClass,
) -> bool {
    match pseudo_class {
        NonTSPseudoClass::Lang(range) => {
            language(dom, id).is_some_and(|l| extended_filtering(l, range))
        }
        NonTSPseudoClass::CustomState(name) => dom
            .internals(id)
            .is_some_and(|i| i.states.iter().any(|s| s.as_str() == &*name.0)),
        NonTSPseudoClass::MozTableBorderNonzero => dom.get(id).is_some_and(|n| {
            n.is_html("table") && n.attr("border").is_some_and(crate::node::border_nonzero)
        }),
        _ => {
            let asked = pseudo_class.state_flag();
            state(dom, id, page, asked, &crate::ShownOptions::default()).intersects(asked)
        }
    }
}

/// The element's language: the nearest `lang` (or `xml:lang`), through shadow roots.
pub(crate) fn language(dom: &Dom, id: NodeId) -> Option<&str> {
    std::iter::successors(Some(id), |&n| dom.shadow_parent(n)).find_map(|n| {
        let n = dom.get(n)?;
        let mut lang = None;
        for a in n.attrs() {
            let q = a.qual_name();
            if q.local == markup5ever::local_name!("lang") {
                if q.ns == markup5ever::ns!(xml) {
                    return Some(a.value.as_str());
                }
                lang = Some(a.value.as_str());
            } else if lang.is_none() && q.local == markup5ever::local_name!("xml:lang") {
                lang = Some(a.value.as_str());
            }
        }
        lang
    })
}

/// Whether an element's state can change without a change to itself: a control (its form, its
/// group, its value), or a custom element (its definition).
pub(crate) fn controlled(local: &str) -> bool {
    matches!(
        local,
        "button"
            | "details"
            | "dialog"
            | "fieldset"
            | "form"
            | "input"
            | "optgroup"
            | "option"
            | "progress"
            | "select"
            | "textarea"
    ) || pageon_dom::is_custom_name(local)
}

/// Those of the states `asked` the element has.
pub(crate) fn state(
    dom: &Dom,
    id: NodeId,
    page: Page<'_>,
    asked: S,
    shown: &crate::ShownOptions,
) -> S {
    let mut s = S::empty();
    let Some(node) = dom.get(id) else { return s };
    let Some(local) = node.local_name() else {
        return s;
    };
    let mut put = |flag: S, has: &dyn Fn() -> bool| {
        if asked.intersects(flag) && has() {
            s |= flag;
        }
    };
    let html = node.is_html(local);
    let within = |how: Pointed| {
        dom.pointed(how).is_some_and(|p| {
            std::iter::successors(Some(p), |&n| dom.flat_parent(n)).any(|n| n == id)
        })
    };
    put(S::HOVER, &|| within(Pointed::Hover));
    put(S::ACTIVE, &|| within(Pointed::Press));
    put(S::FOCUS_WITHIN, &|| within(Pointed::Focus));
    // Browsers show the ring by how focus came; here every focus shows it.
    put(S::FOCUS, &|| dom.focused() == Some(id));
    put(S::FOCUSRING, &|| dom.focused() == Some(id));
    put(S::URLTARGET, &|| dom.pointed(Pointed::Target) == Some(id));
    put(S::MODAL, &|| page.top_layer.contains(&id));
    put(S::POPOVER_OPEN, &|| dom.popover_open(id));
    put(S::DEFINED, &|| {
        !html || !pageon_dom::is_custom_name(local) || page.defined.contains(&id)
    });
    put(S::UNVISITED, &|| {
        matches!(local, "a" | "area") && node.attr("href").is_some()
    });
    if asked.intersects(S::READWRITE | S::READONLY) {
        let editable = forms::read_write(dom, id)
            || std::iter::successors(Some(id), |&n| dom.parent(n))
                .find_map(|n| dom.get(n)?.attr("contenteditable"))
                .is_some_and(|v| !v.eq_ignore_ascii_case("false"));
        put(S::READWRITE, &|| editable);
        put(S::READONLY, &|| !editable);
    }
    if !html || !controlled(local) {
        return s;
    }
    put(S::OPEN, &|| {
        matches!(local, "details" | "dialog") && node.attr("open").is_some()
    });
    let input = if local == "input" {
        forms::input_type(dom, id)
    } else {
        String::new()
    };
    let choice = matches!(&*input, "checkbox" | "radio");
    let listed = matches!(local, "input" | "select" | "textarea");
    if asked.intersects(S::DISABLED | S::ENABLED)
        && (matches!(
            local,
            "button" | "input" | "select" | "textarea" | "fieldset" | "optgroup" | "option"
        ) || forms::is_form_associated(dom, id))
    {
        let grouped = || {
            local == "option"
                && dom
                    .parent(id)
                    .and_then(|p| dom.get(p))
                    .is_some_and(|p| p.is_html("optgroup") && p.attr("disabled").is_some())
        };
        let disabled = if matches!(local, "option" | "optgroup") {
            node.attr("disabled").is_some() || grouped()
        } else {
            forms::disabled(dom, id)
        };
        put(S::DISABLED, &|| disabled);
        put(S::ENABLED, &|| !disabled);
    }
    put(S::CHECKED, &|| {
        (choice && forms::checked(dom, id)) || (local == "option" && chosen(dom, id, shown))
    });
    put(S::INDETERMINATE, &|| match &*input {
        "checkbox" => dom.control(id).is_some_and(|c| c.indeterminate),
        "radio" => !forms::radio_group(dom, id)
            .into_iter()
            .any(|r| forms::checked(dom, r)),
        _ => local == "progress" && node.attr("value").is_none(),
    });
    put(S::DEFAULT, &|| {
        (choice && node.attr("checked").is_some())
            || (local == "option" && node.attr("selected").is_some())
            || (submits(dom, id)
                && forms::owner(dom, id).is_some_and(|f| {
                    forms::listed(dom, f).into_iter().find(|&c| submits(dom, c)) == Some(id)
                }))
    });
    put(S::REQUIRED, &|| listed && node.attr("required").is_some());
    put(S::OPTIONAL_, &|| listed && node.attr("required").is_none());
    put(S::PLACEHOLDER_SHOWN, &|| {
        matches!(local, "input" | "textarea")
            && node.attr("placeholder").is_some()
            && forms::value(dom, id).is_empty()
    });
    let valid = S::VALID | S::INVALID | S::USER_VALID | S::USER_INVALID;
    if asked.intersects(valid) {
        let user = dom.control(id).is_some_and(|c| c.user_validity);
        let invalid = if matches!(local, "form" | "fieldset") {
            Some(forms::has_invalid(dom, id))
        } else {
            (!forms::barred(dom, id)).then(|| !forms::validity(dom, id).valid())
        };
        put(S::VALID, &|| invalid == Some(false));
        put(S::INVALID, &|| invalid == Some(true));
        put(S::USER_VALID, &|| {
            user && local != "form" && invalid == Some(false)
        });
        put(S::USER_INVALID, &|| {
            user && local != "form" && invalid == Some(true)
        });
    }
    if asked.intersects(S::INRANGE | S::OUTOFRANGE)
        && matches!(
            &*input,
            "number" | "range" | "date" | "month" | "week" | "time" | "datetime-local"
        )
        && (input == "range" || node.attr("min").is_some() || node.attr("max").is_some())
        && !forms::barred(dom, id)
    {
        let v = forms::validity(dom, id);
        let out = v.range_underflow || v.range_overflow;
        put(S::OUTOFRANGE, &|| out);
        put(S::INRANGE, &|| !out);
    }
    s
}

/// A submit button.
fn submits(dom: &Dom, id: NodeId) -> bool {
    dom.get(id).is_some_and(|n| {
        (n.is_html("input") && matches!(&*forms::input_type(dom, id), "submit" | "image"))
            || (n.is_html("button")
                && !n.attr("type").is_some_and(|t| {
                    t.eq_ignore_ascii_case("reset") || t.eq_ignore_ascii_case("button")
                }))
    })
}

/// Whether an option is selected, as its `<select>` shows it.
fn chosen(dom: &Dom, option: NodeId, shown: &crate::ShownOptions) -> bool {
    match dom
        .ancestors(option)
        .find(|&a| dom.get(a).is_some_and(|n| n.is_html("select")))
    {
        Some(select) => shown.shows(dom, select, option),
        None => dom
            .control(option)
            .and_then(|c| c.selected)
            .unwrap_or_else(|| {
                dom.get(option)
                    .is_some_and(|n| n.attr("selected").is_some())
            }),
    }
}
