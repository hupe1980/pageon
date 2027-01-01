//! What a click sets off: links, forms and the navigations that follow.

use super::*;

/// The control a `<label>` labels (`for`, or its first labelable descendant).
pub(super) fn label_control(cx: &Cx<'_, '_, '_>, label: NodeId) -> Option<NodeId> {
    let dom = cx.dom();
    if let Some(id) = dom.get(label)?.attr("for") {
        return dom
            .find_by_id(dom.root_of(label), id)
            .filter(|&n| labelable(&dom, n));
    }
    dom.traverse(label).find_map(|e| match e {
        Edge::Enter(n) if n != label && labelable(&dom, n) => Some(n),
        _ => None,
    })
}

/// Whether a `<label>` can name the element.
pub(super) fn labelable(dom: &pageon_dom::Dom, n: NodeId) -> bool {
    dom.get(n)
        .filter(|x| x.namespace() == Some(pageon_dom::Namespace::Html))
        .is_some_and(|x| match x.local_name() {
            Some("input") => !(x.attr("type")).is_some_and(|t| t.eq_ignore_ascii_case("hidden")),
            Some("button" | "select" | "textarea" | "meter" | "output" | "progress") => true,
            _ => pageon_dom::forms::is_form_associated(dom, n),
        })
}

/// The form owner of a control (`form` attribute, or the nearest ancestor form).
pub(crate) fn form_of(cx: &Cx<'_, '_, '_>, el: NodeId) -> Option<NodeId> {
    pageon_dom::forms::owner(&cx.dom(), el)
}

pub(super) fn base_url(cx: &Cx<'_, '_, '_>) -> Option<url::Url> {
    crate::dom::document_base(cx)
}

/// The referrer policy that a link or form asks for.
pub(super) fn referrer_of(cx: &Cx<'_, '_, '_>, el: NodeId) -> Option<pageon_net::ReferrerPolicy> {
    cx.dom().get(el).and_then(crate::policy::referrer_of)
}

pub(super) fn follow_link(cx: &mut Cx<'_, '_, '_>, link: NodeId, href: &str, target: Option<&str>) {
    let href = href.trim();
    if let Some(code) = href.strip_prefix("javascript:") {
        run_javascript_url(cx, code);
        return;
    }
    let Some(url) = base_url(cx).and_then(|b| b.join(href).ok()) else {
        return;
    };
    let by = By {
        source: Some(link),
        ..By::default()
    };
    if let Some(name) = attr(cx, link, "download") {
        let ask = Ask {
            download: Some(name.clone()),
            ..Ask::by("push", url.as_str(), &by)
        };
        if !crate::dom::navigation::ask(cx, ask) {
            return;
        }
        if crate::frames::save(cx, &url, &name) {
            crate::dom::navigation::stop(cx);
            return;
        }
    }
    let request = NavRequest {
        referrer: referrer_of(cx, link),
        ..NavRequest::get(url.to_string(), false)
    };
    let mods = cx.st().mods;
    let new_tab = mods.ctrl || mods.meta || mods.shift || cx.st().button == Button::Middle;
    match (new_tab, chosen(cx, target)) {
        (true, _) | (_, Chosen::Window) => {
            if !crate::dom::sandbox_blocks(cx, |s| s.popups, "allow-popups", "opening a new window")
            {
                let target = if new_tab { Some("_blank") } else { target };
                open(cx, link, request, target);
            }
        }
        (_, Chosen::Frame(to)) => {
            crate::frames::go(cx, to, request);
        }
        (_, Chosen::This) => navigate(cx, url.as_str(), false, by),
    }
}

/// Opens a window for a link or a form. `_blank` gives it no opener unless `rel` asks for one.
pub(super) fn open(cx: &mut Cx<'_, '_, '_>, el: NodeId, request: NavRequest, target: Option<&str>) {
    let name = target.map(str::trim).unwrap_or_default();
    let blank = name.eq_ignore_ascii_case("_blank");
    let rel = attr(cx, el, "rel").unwrap_or_default();
    let has = |k: &str| rel.split_whitespace().any(|r| r.eq_ignore_ascii_case(k));
    let opener = !has("noopener") && !has("noreferrer") && (!blank || has("opener"));
    let name = if blank { "" } else { name };
    if opener
        && let Some(w) = crate::frames::window::opened(cx, name)
        && request.method == "GET"
    {
        crate::frames::window::go(cx, w, request);
        return;
    }
    let _ = crate::frames::open_window(cx, request, name, opener);
}

/// Where a link or form with this `target` navigates (HTML "choose a navigable").
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Chosen {
    /// This document (no target, `_self`; `_parent` and `_top` of the tab's document).
    This,
    /// A new window: `_blank`, or a name no frame has.
    Window,
    /// Another window of the page, by its context: it goes there, and this document stays.
    Frame(u32),
}

pub(crate) fn chosen(cx: &mut Cx<'_, '_, '_>, target: Option<&str>) -> Chosen {
    let t = target.map(str::trim).unwrap_or_default();
    if t.is_empty() || t.eq_ignore_ascii_case("_self") {
        return Chosen::This;
    }
    let (parent, top) = (
        t.eq_ignore_ascii_case("_parent"),
        t.eq_ignore_ascii_case("_top"),
    );
    if parent || top {
        let (frames, own) = crate::frames::frame_of(cx);
        let f = frames.borrow();
        return match f.entries.get(own as usize).and_then(|e| e.parent) {
            Some(p) => Chosen::Frame(if top { 0 } else { p }),
            None => Chosen::This,
        };
    }
    if t.eq_ignore_ascii_case("_blank") {
        return Chosen::Window;
    }
    crate::frames::named(cx, t).map_or(Chosen::Window, Chosen::Frame)
}

/// Runs the code of a `javascript:` URL (`javascript:void(0)` does nothing).
pub(super) fn run_javascript_url(cx: &mut Cx<'_, '_, '_>, code: &str) {
    if cx.st().scripting_disabled() {
        return;
    }
    let code = percent_encoding::percent_decode_str(code).decode_utf8_lossy();
    let address = format!("javascript:{code}");
    if !(cx.realm).may_run(Code::Address, &address, &Pass::default()) {
        return;
    }
    let scope = &mut *cx.scope;
    v8::tc_scope!(let tc, scope);
    if let Some(src) = v8::String::new(tc, &code) {
        let ok = v8::Script::compile(tc, src, None)
            .and_then(|s| s.run(tc))
            .is_some();
        if !ok
            && !tc.is_execution_terminating()
            && let Some(ex) = tc.exception()
        {
            let msg = tc.message();
            let err = crate::engine::page_error(tc, ex, msg);
            cx.realm.shared.borrow_mut().push_error(err);
        }
    }
}

/// Asks for a navigation of this document (the last request of a task wins). A change of the
/// fragment only is handled in place (`popstate`, then `hashchange` in a task).
pub(crate) fn navigate(cx: &mut Cx<'_, '_, '_>, url: &str, replace: bool, by: By) {
    let current = cx.st().url.clone();
    let replace = replace || (current == url && !by.push);
    if let (Ok(a), Ok(b)) = (url::Url::parse(&current), url::Url::parse(url))
        && b.fragment().is_some()
        && a[..url::Position::AfterQuery] == b[..url::Position::AfterQuery]
    {
        let kind = if replace { "replace" } else { "push" };
        cx.st().history.asked = None;
        let ask = Ask {
            same: true,
            hash: current != url,
            ..Ask::by(kind, url, &by)
        };
        if !crate::dom::navigation::ask(cx, ask) {
            return;
        }
        let shared = by
            .shared
            .unwrap_or_else(|| cx.st().history.current().shared.clone());
        crate::dom::session::commit(cx, url, None, shared, replace);
        let _ = crate::dom::session::moved(cx, &current, url);
        crate::dom::scroll::to_fragment(cx, b.fragment().unwrap_or_default());
        return;
    }
    let request = NavRequest {
        shared: by.shared.clone().flatten(),
        referrer: by.source.and_then(|el| referrer_of(cx, el)),
        ..NavRequest::get(url.to_string(), replace)
    };
    crate::dom::navigation::leave(cx, request, by);
}

/// Submits a form (`submitter` is the button, if any). `event`: fire `submit` first, which can
/// cancel (`requestSubmit`, buttons, implicit submission); `submit()` does not.
pub(crate) fn submit_form(
    cx: &mut Cx<'_, '_, '_>,
    form: NodeId,
    submitter: Option<NodeId>,
    event: bool,
) -> R<()> {
    // One that is in no document sends nothing.
    if !cx.dom().is_connected(form) {
        return Ok(());
    }
    // Interactive validation (HTML): unless `novalidate` or the submitter's `formnovalidate`.
    let validate = event
        && attr(cx, form, "novalidate").is_none()
        && submitter.is_none_or(|s| attr(cx, s, "formnovalidate").is_none());
    if validate && !crate::dom::validation::interactive(cx, form)? {
        return Ok(());
    }
    if event && !crate::dom::submit_event::fire(cx, form, submitter)? {
        return Ok(());
    }
    let pick = |cx: &Cx<'_, '_, '_>, sub: &str, own: &str| {
        submitter
            .and_then(|s| attr(cx, s, sub))
            .or_else(|| attr(cx, form, own))
    };
    let method = pick(cx, "formmethod", "method")
        .map(|m| m.to_ascii_lowercase())
        .unwrap_or_else(|| "get".into());
    if method == "dialog" {
        let dialog = cx
            .dom()
            .ancestors(form)
            .find(|&a| cx.dom().get(a).is_some_and(|n| n.is_html("dialog")));
        if let Some(d) = dialog {
            let rv = submitter.and_then(|s| attr(cx, s, "value"));
            crate::dom::dialog::close(cx, d, rv, submitter)?;
        }
        return Ok(());
    }
    if crate::dom::sandbox_blocks(cx, |s| s.forms, "allow-forms", "form submission") {
        return Ok(());
    }
    let Some(base) = base_url(cx) else {
        return Ok(());
    };
    let action = pick(cx, "formaction", "action").unwrap_or_default();
    let Ok(mut url) = base.join(action.trim()) else {
        return Ok(());
    };
    let policies = cx.st().client.policies.clone();
    let refused = policies.form(&url, &url);
    if !refused.is_empty() {
        for v in refused {
            policies.refuse(v);
        }
        return Ok(());
    }
    let Some(entries) = crate::dom::urls::entry_list(cx, form, submitter)? else {
        return Ok(());
    };
    let name = pick(cx, "formtarget", "target");
    let target = chosen(cx, name.as_deref());
    let replace = crate::dom::navigation::early(cx);
    if method == "post" {
        let enctype = pick(cx, "formenctype", "enctype")
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        let (body, ct) = if enctype == "multipart/form-data" {
            crate::dom::bodies::multipart(cx, &entries)
        } else {
            (
                crate::dom::urls::serialize_entries(&entries).into_bytes(),
                "application/x-www-form-urlencoded".to_string(),
            )
        };
        let post = NavRequest {
            method: "POST".into(),
            body,
            content_type: Some(ct),
            form: true,
            referrer: referrer_of(cx, form),
            ..NavRequest::get(url.to_string(), replace)
        };
        let by = By {
            source: Some(submitter.unwrap_or(form)),
            form: Some(entries),
            ..By::default()
        };
        send(cx, form, target, post, name.as_deref(), by);
        return Ok(());
    }
    let query = crate::dom::urls::serialize_entries(&entries);
    url.set_query(Some(&query));
    let request = NavRequest {
        form: true,
        referrer: referrer_of(cx, form),
        ..NavRequest::get(url.to_string(), replace)
    };
    let by = By {
        source: Some(submitter.unwrap_or(form)),
        ..By::default()
    };
    send(cx, form, target, request, name.as_deref(), by);
    Ok(())
}

/// Sends a form's request to the window it names.
pub(super) fn send(
    cx: &mut Cx<'_, '_, '_>,
    form: NodeId,
    to: Chosen,
    request: NavRequest,
    name: Option<&str>,
    by: By,
) {
    match to {
        Chosen::Window => open(cx, form, request, name),
        Chosen::Frame(to) => crate::frames::go(cx, to, request),
        Chosen::This => crate::dom::navigation::submit(cx, request, by),
    }
}

/// Gives a file input its files.
pub(crate) fn put_files(
    cx: &mut Cx<'_, '_, '_>,
    el: NodeId,
    files: Vec<std::rc::Rc<crate::dom::blobs::BlobData>>,
) {
    let names = files
        .iter()
        .filter_map(|f| Some(f.file.as_ref()?.0.clone()))
        .collect();
    cx.dom_mut().control_mut(el).files = names;
    if files.is_empty() {
        cx.st().files.remove(&el);
    } else {
        cx.st().files.insert(el, files);
    }
}

/// Sets a file input's files as a person picking them does: `input`, then `change`.
pub(crate) fn set_files(
    cx: &mut Cx<'_, '_, '_>,
    el: NodeId,
    files: Vec<crate::dom::blobs::BlobData>,
) -> R<()> {
    put_files(cx, el, files.into_iter().map(std::rc::Rc::new).collect());
    input_event(cx, el, "input", false)?;
    input_event(cx, el, "change", false)?;
    Ok(())
}

/// Resets a form (HTML): fires `reset` (cancelable); then each control returns to its default
/// value, checkedness and selectedness, user validity is cleared, and form-associated custom
/// elements get `formResetCallback`.
pub(crate) fn reset_form(cx: &mut Cx<'_, '_, '_>, form: NodeId) -> R<()> {
    if !fire(cx, Target::Node(form), "reset", true, true)? {
        return Ok(());
    }
    let controls = pageon_dom::forms::listed(&cx.dom(), form);
    for c in controls {
        put_files(cx, c, Vec::new());
        crate::dom::written::output::reset(cx, c)?;
        let (select, face) = {
            let dom = cx.dom();
            (
                dom.get(c).is_some_and(|n| n.is_html("select")),
                pageon_dom::forms::is_form_associated(&dom, c),
            )
        };
        {
            let mut dom = cx.dom_mut();
            let st = dom.control_mut(c);
            st.value = None;
            st.before_edit = None;
            st.checked = None;
            st.selection = None;
            st.from_vault = false;
            st.user_edited = false;
            st.user_validity = false;
        }
        if select {
            let options: Vec<NodeId> = {
                let dom = cx.dom();
                dom.traverse(c)
                    .filter_map(|e| match e {
                        Edge::Enter(o) if dom.get(o).is_some_and(|n| n.is_html("option")) => {
                            Some(o)
                        }
                        _ => None,
                    })
                    .collect()
            };
            for o in options {
                cx.dom_mut().control_mut(o).selected = None;
            }
        }
        if face {
            crate::dom::custom_elements::form_reset(cx, c)?;
        }
    }
    Ok(())
}

// ----- keyboard -----
