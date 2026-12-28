//! HTML element interfaces with behavior: form controls, dialogs, links, scripts, templates.

use pageon_dom::{NodeData, NodeId, forms};

use super::{collect, gone, text_content};
use crate::cv::{Cx, Error, Obj, R};
use crate::generated::Iface;
use crate::realm::{Coll, Slot, Target};

fn attr(cx: &Cx<'_, '_, '_>, id: NodeId, name: &str) -> Option<String> {
    cx.dom()
        .get(id)
        .and_then(|n| n.attr(name).map(str::to_string))
}

fn form_of(cx: &Cx<'_, '_, '_>, id: NodeId) -> Option<NodeId> {
    pageon_dom::forms::owner(&cx.dom(), id)
}

/// `HTMLInputElement`.
pub mod html_input_element {
    use super::*;
    pub use crate::dom::written::form_action::*;

    /// `valueAsNumber`: the number of a number or range input, the milliseconds (UTC) of a
    /// date, time or week, the months since 1970 of a month, else NaN.
    pub fn get_value_as_number(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        let v = get_value(cx, this)?;
        Ok(forms::as_number(&cx.dom(), this.node()?, &v).unwrap_or(f64::NAN))
    }

    /// Sets the value from a number (an empty value for NaN).
    pub fn set_value_as_number(cx: &mut Cx<'_, '_, '_>, this: Obj, v: f64) -> R<()> {
        let id = this.node()?;
        if v.is_infinite() {
            return Err(Error::Type("The value provided is infinite.".into()));
        }
        let value = forms::from_number(&cx.dom(), id, if v.is_nan() { 0.0 } else { v });
        let Some(value) = value else {
            return Err(Error::dom(
                "InvalidStateError",
                "This input element does not support Number values.",
            ));
        };
        set_value(cx, this, if v.is_nan() { String::new() } else { value })
    }

    fn step(cx: &mut Cx<'_, '_, '_>, this: Obj, n: i32) -> R<()> {
        let from = get_value(cx, this)?;
        let to = forms::stepped(&cx.dom(), this.node()?, &from, n);
        match to {
            Some(v) => set_value(cx, this, v),
            None => Err(Error::dom(
                "InvalidStateError",
                "This form element does not have an allowed value step.",
            )),
        }
    }

    pub fn step_up(cx: &mut Cx<'_, '_, '_>, this: Obj, n: i32) -> R<()> {
        step(cx, this, n)
    }

    pub fn step_down(cx: &mut Cx<'_, '_, '_>, this: Obj, n: i32) -> R<()> {
        step(cx, this, n.saturating_neg())
    }

    pub use crate::dom::validation::api::*;

    fn ty(cx: &Cx<'_, '_, '_>, id: NodeId) -> String {
        forms::input_type(&cx.dom(), id)
    }

    /// Current checkedness.
    pub(crate) fn checked(cx: &Cx<'_, '_, '_>, id: NodeId) -> bool {
        match cx.dom().control(id).and_then(|c| c.checked) {
            Some(c) => c,
            None => attr(cx, id, "checked").is_some(),
        }
    }

    /// Sets checkedness (unchecking the other radios of the group).
    pub(crate) fn set_checked_state(cx: &Cx<'_, '_, '_>, id: NodeId, on: bool) {
        if on && ty(cx, id) == "radio" {
            let group = forms::radio_group(&cx.dom(), id);
            for g in group {
                if g != id {
                    cx.dom_mut().control_mut(g).checked = Some(false);
                }
            }
        }
        cx.dom_mut().control_mut(id).checked = Some(on);
    }

    pub fn get_value(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        let id = this.node()?;
        if let Some(v) = cx.dom().control(id).and_then(|c| c.value.clone()) {
            return Ok(forms::sanitize(&cx.dom(), id, &v));
        }
        let t = ty(cx, id);
        Ok(match attr(cx, id, "value") {
            Some(v) => forms::sanitize(&cx.dom(), id, &v),
            None if t == "checkbox" || t == "radio" => "on".into(),
            None => forms::sanitize(&cx.dom(), id, ""),
        })
    }

    pub fn set_value(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        let id = this.node()?;
        let t = ty(cx, id);
        if matches!(
            t.as_str(),
            "checkbox" | "radio" | "hidden" | "submit" | "reset" | "button" | "image"
        ) {
            return cx.dom_mut().set_attr(id, "value", &v).map_err(|_| gone());
        }
        if t == "file" && !v.is_empty() {
            return Err(Error::dom(
                "InvalidStateError",
                "A file input's value can only be set to the empty string.",
            ));
        }
        let v = forms::sanitize(&cx.dom(), id, &v);
        {
            let mut dom = cx.dom_mut();
            let c = dom.control_mut(id);
            c.value = Some(v);
            c.selection = None;
            c.from_vault = false;
        }
        Ok(())
    }

    pub fn get_default_value(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        Ok(attr(cx, this.node()?, "value").unwrap_or_default())
    }

    pub fn set_default_value(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        cx.dom_mut()
            .set_attr(this.node()?, "value", &v)
            .map_err(|_| gone())
    }

    pub fn get_indeterminate(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        let id = this.node()?;
        Ok(cx.dom().control(id).is_some_and(|c| c.indeterminate))
    }

    pub fn set_indeterminate(cx: &mut Cx<'_, '_, '_>, this: Obj, v: bool) -> R<()> {
        let id = this.node()?;
        cx.dom_mut().control_mut(id).indeterminate = v;
        Ok(())
    }

    pub fn get_checked(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        Ok(checked(cx, this.node()?))
    }

    pub fn set_checked(cx: &mut Cx<'_, '_, '_>, this: Obj, v: bool) -> R<()> {
        set_checked_state(cx, this.node()?, v);
        Ok(())
    }

    pub fn get_type_(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        Ok(ty(cx, this.node()?))
    }

    pub fn set_type_(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        cx.dom_mut()
            .set_attr(this.node()?, "type", &v)
            .map_err(|_| gone())
    }

    /// `select()`: selects the whole value.
    pub fn select(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<()> {
        crate::dom::editing::sel::select(cx, this)
    }

    pub fn get_selection_start(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<u32>> {
        crate::dom::editing::sel::start(cx, this)
    }

    pub fn set_selection_start(cx: &mut Cx<'_, '_, '_>, this: Obj, v: Option<u32>) -> R<()> {
        crate::dom::editing::sel::set_start(cx, this, v.unwrap_or(0))
    }

    pub fn get_selection_end(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<u32>> {
        crate::dom::editing::sel::end(cx, this)
    }

    pub fn set_selection_end(cx: &mut Cx<'_, '_, '_>, this: Obj, v: Option<u32>) -> R<()> {
        crate::dom::editing::sel::set_end(cx, this, v.unwrap_or(0))
    }

    pub fn get_selection_direction(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<String>> {
        crate::dom::editing::sel::direction(cx, this)
    }

    pub fn set_selection_direction(cx: &mut Cx<'_, '_, '_>, this: Obj, v: Option<String>) -> R<()> {
        crate::dom::editing::sel::set_direction(cx, this, v)
    }

    pub fn set_selection_range(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        start: u32,
        end: u32,
        direction: Option<String>,
    ) -> R<()> {
        crate::dom::editing::sel::set_range(cx, this, start, end, direction)
    }

    pub fn get_form(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        Ok(form_of(cx, this.node()?).map(Obj::Node))
    }

    /// `files`: a file input's `FileList` (`null` for other types).
    pub fn get_files(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        let id = this.node()?;
        if ty(cx, id) != "file" {
            return Ok(None);
        }
        let files = cx.st().files.get(&id).cloned().unwrap_or_default();
        Ok(Some(cx.alloc(Iface::FileList, Slot::FileList(files))))
    }

    /// Setting `files` to another input's `FileList` (`null` is ignored, as in Chrome).
    pub fn set_files(cx: &mut Cx<'_, '_, '_>, this: Obj, list: Option<Obj>) -> R<()> {
        let id = this.node()?;
        let Some(list) = list else { return Ok(()) };
        let files = match cx.st().slot(list.slab()?) {
            Some(Slot::FileList(l)) => l.clone(),
            _ => return Err(Error::Type("not a FileList".into())),
        };
        if ty(cx, id) == "file" {
            cx.st().files.insert(id, files);
        }
        Ok(())
    }

    pub fn get_labels(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        labels(cx, this).map(Some)
    }

    /// `labels` of any labelable element (input, select, textarea, button, output).
    pub(crate) fn labels(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        let labels = labels_of(cx, this.node()?);
        Ok(cx.alloc(Iface::NodeList, Slot::Static(labels.into())))
    }

    /// The labels of a labelable element: `label for=id`, or wrapping labels without `for`.
    pub(crate) fn labels_of(cx: &Cx<'_, '_, '_>, id: NodeId) -> Vec<NodeId> {
        let own = attr(cx, id, "id");
        let dom = cx.dom();
        dom.traverse(dom.root())
            .filter_map(|e| match e {
                pageon_dom::Edge::Enter(n) if dom.get(n).is_some_and(|x| x.is_html("label")) => {
                    let x = dom.get(n)?;
                    let by_for = own.as_deref().is_some_and(|i| x.attr("for") == Some(i));
                    let wraps = x.attr("for").is_none() && dom.is_inclusive_ancestor(n, id);
                    (by_for || wraps).then_some(n)
                }
                _ => None,
            })
            .collect()
    }
}

/// `HTMLTextAreaElement`.
pub mod html_text_area_element {
    use super::*;

    pub fn get_labels(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        super::html_input_element::labels(cx, this)
    }

    /// `rows` and `cols`: positive numbers, else their defaults (2 and 20).
    fn positive(cx: &Cx<'_, '_, '_>, id: NodeId, name: &str, default: u32) -> u32 {
        cx.dom()
            .get(id)
            .and_then(|n| n.attr(name))
            .and_then(|v| v.trim().parse::<u32>().ok())
            .filter(|v| *v > 0)
            .unwrap_or(default)
    }

    pub fn get_rows(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<u32> {
        Ok(positive(cx, this.node()?, "rows", 2))
    }

    pub fn set_rows(cx: &mut Cx<'_, '_, '_>, this: Obj, v: u32) -> R<()> {
        let v = if v == 0 { 2 } else { v };
        cx.dom_mut()
            .set_attr(this.node()?, "rows", &v.to_string())
            .map_err(|_| gone())
    }

    pub fn get_cols(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<u32> {
        Ok(positive(cx, this.node()?, "cols", 20))
    }

    pub fn set_cols(cx: &mut Cx<'_, '_, '_>, this: Obj, v: u32) -> R<()> {
        let v = if v == 0 { 20 } else { v };
        cx.dom_mut()
            .set_attr(this.node()?, "cols", &v.to_string())
            .map_err(|_| gone())
    }
    pub use crate::dom::validation::api::*;

    pub fn get_value(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        let id = this.node()?;
        Ok(cx
            .dom()
            .control(id)
            .and_then(|c| c.value.clone())
            .unwrap_or_else(|| text_content(&cx.dom(), id)))
    }

    pub fn set_value(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        {
            let id = this.node()?;
            let mut dom = cx.dom_mut();
            let c = dom.control_mut(id);
            c.value = Some(v.replace("\r\n", "\n"));
            c.selection = None;
            c.from_vault = false;
        }
        Ok(())
    }

    pub fn get_default_value(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        Ok(text_content(&cx.dom(), this.node()?))
    }

    pub fn set_default_value(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        super::super::node::replace_with_text(cx, this.node()?, &v)
    }

    pub fn get_type_(_cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<String> {
        Ok("textarea".into())
    }

    /// `select()`: selects the whole value.
    pub fn select(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<()> {
        crate::dom::editing::sel::select(cx, this)
    }

    pub fn get_selection_start(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<u32> {
        Ok(crate::dom::editing::sel::start(cx, this)?.unwrap_or(0))
    }

    pub fn set_selection_start(cx: &mut Cx<'_, '_, '_>, this: Obj, v: u32) -> R<()> {
        crate::dom::editing::sel::set_start(cx, this, v)
    }

    pub fn get_selection_end(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<u32> {
        Ok(crate::dom::editing::sel::end(cx, this)?.unwrap_or(0))
    }

    pub fn set_selection_end(cx: &mut Cx<'_, '_, '_>, this: Obj, v: u32) -> R<()> {
        crate::dom::editing::sel::set_end(cx, this, v)
    }

    pub fn get_selection_direction(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        Ok(crate::dom::editing::sel::direction(cx, this)?.unwrap_or_default())
    }

    pub fn set_selection_direction(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        crate::dom::editing::sel::set_direction(cx, this, Some(v))
    }

    pub fn set_selection_range(
        cx: &mut Cx<'_, '_, '_>,
        this: Obj,
        start: u32,
        end: u32,
        direction: Option<String>,
    ) -> R<()> {
        crate::dom::editing::sel::set_range(cx, this, start, end, direction)
    }

    pub fn get_text_length(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<u32> {
        Ok(u32::try_from(get_value(cx, this)?.encode_utf16().count()).unwrap_or(u32::MAX))
    }
}

/// `HTMLOptionElement`.
pub mod html_option_element {
    use super::*;

    /// `new Option(text, value, defaultSelected, selected)`.
    pub fn legacy_factory(
        cx: &mut Cx<'_, '_, '_>,
        text: String,
        value: Option<String>,
        default_selected: bool,
        selected: bool,
    ) -> R<Obj> {
        crate::dom::platform::new_option(cx, text, value, default_selected, selected)
    }

    pub(crate) fn select_of(cx: &Cx<'_, '_, '_>, opt: NodeId) -> Option<NodeId> {
        let dom = cx.dom();
        std::iter::successors(dom.parent(opt), |&p| dom.parent(p))
            .find(|&p| dom.get(p).is_some_and(|n| n.is_html("select")))
    }

    /// Current selectedness (an unselected single-select box shows its first enabled option).
    pub(crate) fn selected(cx: &Cx<'_, '_, '_>, opt: NodeId) -> bool {
        is_selected(&cx.dom(), opt)
    }

    /// [`selected`] over the document alone, for live collections.
    pub(crate) fn is_selected(dom: &pageon_dom::Dom, opt: NodeId) -> bool {
        let has = |n: NodeId, a: &str| dom.get(n).is_some_and(|x| x.attr(a).is_some());
        if let Some(s) = dom.control(opt).and_then(|c| c.selected) {
            return s;
        }
        if has(opt, "selected") {
            return true;
        }
        let Some(sel) = std::iter::successors(dom.parent(opt), |&p| dom.parent(p))
            .find(|&p| dom.get(p).is_some_and(|n| n.is_html("select")))
        else {
            return false;
        };
        if has(sel, "multiple") {
            return false;
        }
        let options = collect(dom, &Coll::Options(sel));
        let any = options.iter().any(|&o| {
            dom.control(o)
                .and_then(|c| c.selected)
                .unwrap_or_else(|| has(o, "selected"))
        });
        !any && options.iter().find(|&&o| !has(o, "disabled")) == Some(&opt)
    }

    pub(crate) fn set_selected_state(cx: &Cx<'_, '_, '_>, opt: NodeId, on: bool) {
        if let Some(sel) = select_of(cx, opt).filter(|&s| on && attr(cx, s, "multiple").is_none()) {
            let options = collect(&cx.dom(), &Coll::Options(sel));
            for o in options {
                cx.dom_mut().control_mut(o).selected = Some(false);
            }
        }
        cx.dom_mut().control_mut(opt).selected = Some(on);
    }

    pub fn get_value(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        let id = this.node()?;
        Ok(attr(cx, id, "value").unwrap_or_else(|| get_text_of(cx, id)))
    }

    fn get_text_of(cx: &Cx<'_, '_, '_>, id: NodeId) -> String {
        text_content(&cx.dom(), id)
            .split_ascii_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    }

    pub fn get_text(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        Ok(get_text_of(cx, this.node()?))
    }

    pub fn set_text(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        super::super::node::replace_with_text(cx, this.node()?, &v)
    }

    pub fn get_label(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        let id = this.node()?;
        Ok(attr(cx, id, "label").unwrap_or_else(|| get_text_of(cx, id)))
    }

    pub fn get_selected(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        Ok(selected(cx, this.node()?))
    }

    pub fn set_selected(cx: &mut Cx<'_, '_, '_>, this: Obj, v: bool) -> R<()> {
        set_selected_state(cx, this.node()?, v);
        Ok(())
    }

    pub fn get_index(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<i32> {
        let id = this.node()?;
        let Some(sel) = select_of(cx, id) else {
            return Ok(0);
        };
        Ok(collect(&cx.dom(), &Coll::Options(sel))
            .iter()
            .position(|&o| o == id)
            .map_or(0, |i| i32::try_from(i).unwrap_or(0)))
    }
}

/// `HTMLSelectElement`.
pub mod html_select_element {
    use super::*;
    pub use crate::dom::validation::api::*;

    pub fn get_labels(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        super::html_input_element::labels(cx, this)
    }

    pub fn get_selected_options(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        let id = this.node()?;
        Ok(super::super::same(
            cx,
            id,
            "selectedOptions",
            Iface::HTMLCollection,
            Slot::Collection(Coll::Selected(id)),
        ))
    }

    fn options(cx: &Cx<'_, '_, '_>, id: NodeId) -> std::rc::Rc<[NodeId]> {
        crate::dom::collections::collected(cx, Coll::Options(id))
    }

    pub fn get_options(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        let id = this.node()?;
        Ok(super::super::same(
            cx,
            id,
            "options",
            Iface::HTMLOptionsCollection,
            Slot::Collection(Coll::Options(id)),
        ))
    }

    pub fn get_length(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<u32> {
        Ok(u32::try_from(options(cx, this.node()?).len()).unwrap_or(0))
    }

    pub fn set_length(cx: &mut Cx<'_, '_, '_>, this: Obj, n: u32) -> R<()> {
        super::select_options::resize(cx, this.node()?, n)
    }

    pub fn item(cx: &mut Cx<'_, '_, '_>, this: Obj, i: u32) -> R<Option<Obj>> {
        Ok(options(cx, this.node()?)
            .get(i as usize)
            .copied()
            .map(Obj::Node))
    }

    pub fn get_type_(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        Ok(if attr(cx, this.node()?, "multiple").is_some() {
            "select-multiple"
        } else {
            "select-one"
        }
        .into())
    }

    pub fn get_selected_index(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<i32> {
        let opts = options(cx, this.node()?);
        Ok(opts
            .iter()
            .position(|&o| super::html_option_element::selected(cx, o))
            .map_or(-1, |i| i32::try_from(i).unwrap_or(-1)))
    }

    pub fn set_selected_index(cx: &mut Cx<'_, '_, '_>, this: Obj, i: i32) -> R<()> {
        let opts = options(cx, this.node()?);
        for o in opts.iter() {
            cx.dom_mut().control_mut(*o).selected = Some(false);
        }
        if let Some(&o) = usize::try_from(i).ok().and_then(|i| opts.get(i)) {
            cx.dom_mut().control_mut(o).selected = Some(true);
        }
        Ok(())
    }

    pub fn get_value(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        let opts = options(cx, this.node()?);
        match opts
            .iter()
            .copied()
            .find(|&o| super::html_option_element::selected(cx, o))
        {
            Some(o) => super::html_option_element::get_value(cx, Obj::Node(o)),
            None => Ok(String::new()),
        }
    }

    pub fn set_value(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        let opts = options(cx, this.node()?);
        let mut found = false;
        for &o in opts.iter() {
            let matches = !found && super::html_option_element::get_value(cx, Obj::Node(o))? == v;
            found |= matches;
            cx.dom_mut().control_mut(o).selected = Some(matches);
        }
        Ok(())
    }
}

/// `HTMLButtonElement`.
pub mod html_button_element {
    use super::*;
    pub use crate::dom::validation::api::*;
    pub use crate::dom::written::form_action::*;

    pub fn get_labels(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        super::html_input_element::labels(cx, this)
    }

    pub fn get_type_(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        let t = attr(cx, this.node()?, "type")
            .unwrap_or_default()
            .to_ascii_lowercase();
        Ok(if matches!(t.as_str(), "submit" | "reset" | "button") {
            t
        } else {
            "submit".into()
        })
    }

    pub fn get_form(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        Ok(form_of(cx, this.node()?).map(Obj::Node))
    }
}

/// `HTMLFormElement`.
pub mod html_form_element {
    use super::*;

    pub fn get_elements(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        let id = this.node()?;
        Ok(super::super::same(
            cx,
            id,
            "elements",
            Iface::HTMLFormControlsCollection,
            Slot::Collection(Coll::FormElements(id)),
        ))
    }

    pub fn get_length(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<u32> {
        let all = crate::dom::collections::collected(cx, Coll::FormElements(this.node()?));
        Ok(u32::try_from(all.len()).unwrap_or(0))
    }

    /// `action`: the attribute resolved against the document, or the document's URL.
    pub fn get_action(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        let id = this.node()?;
        let raw = cx
            .dom()
            .get(id)
            .and_then(|n| n.attr("action").map(str::to_string))
            .unwrap_or_default();
        let base = crate::dom::document_base(cx);
        Ok(if raw.is_empty() {
            base.as_ref().map(|u| u.to_string()).unwrap_or_default()
        } else {
            base.and_then(|b| b.join(raw.trim()).ok())
                .map_or(raw, |u| u.to_string())
        })
    }

    /// An enumerated attribute's value: one of `known` (case-insensitive), else `default`.
    fn enumerated(
        cx: &Cx<'_, '_, '_>,
        id: NodeId,
        attr: &str,
        known: &[&'static str],
        default: &'static str,
    ) -> String {
        let v = cx
            .dom()
            .get(id)
            .and_then(|n| n.attr(attr).map(str::to_ascii_lowercase));
        known
            .iter()
            .find(|k| v.as_deref() == Some(**k))
            .map_or(default, |k| *k)
            .to_string()
    }

    /// `method`: `get`, `post` or `dialog`.
    pub fn get_method(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        Ok(enumerated(
            cx,
            this.node()?,
            "method",
            &["get", "post", "dialog"],
            "get",
        ))
    }

    pub fn set_method(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        cx.dom_mut()
            .set_attr(this.node()?, "method", &v)
            .map_err(|_| gone())
    }

    const ENCTYPES: &[&str] = &[
        "application/x-www-form-urlencoded",
        "multipart/form-data",
        "text/plain",
    ];

    /// `enctype`: one of the three form encodings.
    pub fn get_enctype(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        Ok(enumerated(
            cx,
            this.node()?,
            "enctype",
            ENCTYPES,
            ENCTYPES[0],
        ))
    }

    pub fn set_enctype(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        cx.dom_mut()
            .set_attr(this.node()?, "enctype", &v)
            .map_err(|_| gone())
    }

    /// `encoding`: the same as `enctype`.
    pub fn get_encoding(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        get_enctype(cx, this)
    }

    pub fn set_encoding(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        set_enctype(cx, this, v)
    }

    /// `form[name]` and `form.elements[name]`: the control with that id or name, a
    /// `RadioNodeList` when several share it, `None` when none does.
    pub(crate) fn named(cx: &mut Cx<'_, '_, '_>, form: NodeId, name: &str) -> Option<Obj> {
        if name.is_empty() {
            return None;
        }
        let version = cx.dom().changes();
        let known = cx
            .st()
            .form_names
            .as_ref()
            .filter(|n| (n.form, n.version) == (form, version))
            .map(|n| n.index.is_some());
        let controls = crate::dom::collections::collected(cx, Coll::FormElements(form));
        // Every property read from a form asks here first (`form.append`), so between changes
        // the first question is answered by a look at each control and the second one pays for
        // the index.
        let hits = if known.is_none() {
            cx.st().form_names = Some(crate::realm::FormNames {
                form,
                version,
                index: None,
            });
            let dom = cx.dom();
            controls
                .iter()
                .copied()
                .filter(|&n| {
                    dom.get(n)
                        .is_some_and(|x| x.attr("id") == Some(name) || x.attr("name") == Some(name))
                })
                .collect()
        } else {
            if known == Some(false) {
                let mut index = std::collections::HashMap::<String, Vec<NodeId>>::new();
                for &n in controls.iter() {
                    let dom = cx.dom();
                    let Some(x) = dom.get(n) else { continue };
                    let id = x.attr("id");
                    let name = x.attr("name").filter(|v| id != Some(v));
                    for key in id.into_iter().chain(name) {
                        index.entry(key.to_string()).or_default().push(n);
                    }
                }
                cx.st().form_names = Some(crate::realm::FormNames {
                    form,
                    version,
                    index: Some(index),
                });
            }
            cx.st()
                .form_names
                .as_ref()
                .and_then(|n| n.index.as_ref()?.get(name).cloned())
                .unwrap_or_default()
        };
        match hits.as_slice() {
            [] => None,
            [one] => Some(Obj::Node(*one)),
            _ => Some(cx.alloc(
                Iface::RadioNodeList,
                Slot::Collection(Coll::Radio(form, name.to_string())),
            )),
        }
    }

    /// `submit()`: submits without a `submit` event.
    pub fn submit(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<()> {
        crate::dom::input::submit_form(cx, this.node()?, None, false)
    }

    /// `checkValidity()`.
    pub fn check_validity(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        crate::dom::validation::check_form(cx, this.node()?)
    }

    /// `reportValidity()`.
    pub fn report_validity(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        crate::dom::validation::report_form(cx, this.node()?)
    }

    /// `reset()`.
    pub fn reset(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<()> {
        crate::dom::input::reset_form(cx, this.node()?)
    }

    /// `requestSubmit()`: fires `submit` (cancelable), then submits.
    pub fn request_submit(cx: &mut Cx<'_, '_, '_>, this: Obj, submitter: Option<Obj>) -> R<()> {
        let s = submitter.map(Obj::node).transpose()?;
        crate::dom::input::submit_form(cx, this.node()?, s, true)
    }
}

/// `HTMLDialogElement`.
/// `HTMLMediaElement`: an element with no media pipeline. Nothing loads or plays; the element
/// answers as a browser without the codec does, so players take their fallback path.
pub mod html_media_element {
    use super::*;

    const NETWORK_EMPTY: u16 = 0;
    const NETWORK_NO_SOURCE: u16 = 3;

    fn state(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<(NodeId, (bool, f64, f64))> {
        let id = this.node()?;
        let muted = attr(cx, id, "muted").is_some();
        let s = *cx.st().media.entry(id).or_insert((muted, 1.0, 0.0));
        Ok((id, s))
    }

    pub fn get_network_state(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<u16> {
        let id = this.node()?;
        let dom = cx.dom();
        let sourced = dom.get(id).is_some_and(|n| n.attr("src").is_some())
            || dom.children(id).any(|c| {
                dom.get(c)
                    .and_then(|n| n.local_name())
                    .is_some_and(|t| t == "source")
            });
        Ok(if sourced {
            NETWORK_NO_SOURCE
        } else {
            NETWORK_EMPTY
        })
    }

    pub fn load(_cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<()> {
        Ok(())
    }

    pub fn can_play_type(_cx: &mut Cx<'_, '_, '_>, _this: Obj, _type: String) -> R<String> {
        Ok(String::new())
    }

    pub fn get_ready_state(_cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<u16> {
        Ok(0)
    }

    pub fn get_current_time(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        Ok(state(cx, this)?.1.2)
    }

    pub fn set_current_time(cx: &mut Cx<'_, '_, '_>, this: Obj, v: f64) -> R<()> {
        let (id, (m, vol, _)) = state(cx, this)?;
        cx.st().media.insert(id, (m, vol, v.max(0.0)));
        Ok(())
    }

    pub fn get_duration(_cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<f64> {
        Ok(f64::NAN)
    }

    pub fn get_paused(_cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<bool> {
        Ok(true)
    }

    pub fn get_ended(_cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<bool> {
        Ok(false)
    }

    pub fn play(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<crate::cv::Value> {
        this.node()?;
        crate::dom::net::settled_unit(
            cx,
            Err(Error::dom(
                "NotSupportedError",
                "The element has no supported sources.",
            )),
        )
    }

    pub fn pause(_cx: &mut Cx<'_, '_, '_>, _this: Obj) -> R<()> {
        Ok(())
    }

    pub fn get_volume(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<f64> {
        Ok(state(cx, this)?.1.1)
    }

    pub fn set_volume(cx: &mut Cx<'_, '_, '_>, this: Obj, v: f64) -> R<()> {
        if !(0.0..=1.0).contains(&v) {
            return Err(Error::dom(
                "IndexSizeError",
                format!("The volume provided ({v}) is outside the range [0, 1]."),
            ));
        }
        let (id, (m, _, t)) = state(cx, this)?;
        cx.st().media.insert(id, (m, v, t));
        Ok(())
    }

    pub fn get_muted(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        Ok(state(cx, this)?.1.0)
    }

    pub fn set_muted(cx: &mut Cx<'_, '_, '_>, this: Obj, v: bool) -> R<()> {
        let (id, (_, vol, t)) = state(cx, this)?;
        cx.st().media.insert(id, (v, vol, t));
        Ok(())
    }
}

pub mod html_dialog_element {
    use super::*;

    pub fn get_return_value(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        let id = this.node()?;
        Ok(cx.st().dialog_return.get(&id).cloned().unwrap_or_default())
    }

    pub fn set_return_value(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        let id = this.node()?;
        cx.st().dialog_return.insert(id, v);
        Ok(())
    }

    pub fn show(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<()> {
        let id = this.node()?;
        if attr(cx, id, "open").is_some() {
            return Ok(());
        }
        cx.dom_mut().set_attr(id, "open", "").map_err(|_| gone())
    }

    pub fn show_modal(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<()> {
        let id = this.node()?;
        if attr(cx, id, "open").is_some() {
            if cx.st().modals.contains(&id) {
                return Ok(());
            }
            return Err(Error::dom(
                "InvalidStateError",
                "The dialog is already open as a non-modal dialog.",
            ));
        }
        let connected = {
            let dom = cx.dom();
            dom.is_inclusive_ancestor(dom.root(), id)
        };
        if !connected {
            return Err(Error::dom(
                "InvalidStateError",
                "The dialog is not connected.",
            ));
        }
        cx.dom_mut().set_attr(id, "open", "").map_err(|_| gone())?;
        cx.st().modals.push(id);
        // Dialog focusing steps: the first focusable descendant (or one with `autofocus`).
        let candidates: Vec<NodeId> = {
            let dom = cx.dom();
            dom.traverse(id)
                .filter_map(|e| match e {
                    pageon_dom::Edge::Enter(n) if n != id && super::super::is_element(&dom, n) => {
                        Some(n)
                    }
                    _ => None,
                })
                .collect()
        };
        let auto = candidates
            .iter()
            .copied()
            .find(|&n| attr(cx, n, "autofocus").is_some());
        let first = auto.or_else(|| {
            candidates
                .into_iter()
                .find(|&n| crate::dom::html_or_svg_or_math_ml_element::focusable(cx, n))
        });
        crate::dom::event_target::move_focus(cx, first)?;
        Ok(())
    }

    pub fn close(cx: &mut Cx<'_, '_, '_>, this: Obj, rv: Option<String>) -> R<()> {
        let id = this.node()?;
        if attr(cx, id, "open").is_none() {
            return Ok(());
        }
        cx.dom_mut().remove_attr(id, "open").map_err(|_| gone())?;
        cx.st().modals.retain(|&m| m != id);
        if let Some(v) = rv {
            cx.st().dialog_return.insert(id, v);
        }
        crate::dom::event_target::fire(cx, Target::Node(id), "close", false, false)?;
        Ok(())
    }
}

fn href_url(cx: &Cx<'_, '_, '_>, id: NodeId) -> Option<url::Url> {
    let h = attr(cx, id, "href")?;
    let base = crate::dom::document_base(cx)?;
    base.join(h.trim()).ok()
}

fn set_url(cx: &Cx<'_, '_, '_>, id: NodeId, f: impl FnOnce(&mut url::Url)) -> R<()> {
    if let Some(mut u) = href_url(cx, id) {
        f(&mut u);
        cx.dom_mut()
            .set_attr(id, "href", u.as_str())
            .map_err(|_| gone())?;
    }
    Ok(())
}

/// URL parts of a URL (shared by links and `location`).
pub(crate) fn url_part(u: Option<&url::Url>, part: &str) -> String {
    let Some(u) = u else { return String::new() };
    match part {
        "href" => u.to_string(),
        "origin" => u.origin().ascii_serialization(),
        "protocol" => format!("{}:", u.scheme()),
        "host" => match (u.host_str(), u.port()) {
            (Some(h), Some(p)) => format!("{h}:{p}"),
            (Some(h), None) => h.to_string(),
            _ => String::new(),
        },
        "hostname" => u.host_str().unwrap_or_default().to_string(),
        "port" => u.port().map(|p| p.to_string()).unwrap_or_default(),
        "pathname" => u.path().to_string(),
        "search" => u
            .query()
            .filter(|q| !q.is_empty())
            .map(|q| format!("?{q}"))
            .unwrap_or_default(),
        "username" => u.username().to_owned(),
        "password" => u.password().unwrap_or_default().to_owned(),
        "hash" => u
            .fragment()
            .filter(|f| !f.is_empty())
            .map(|f| format!("#{f}"))
            .unwrap_or_default(),
        _ => String::new(),
    }
}

/// `HTMLHyperlinkElementUtils`.
pub mod html_hyperlink_element_utils {
    use super::*;

    pub fn get_href(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        let id = this.node()?;
        Ok(href_url(cx, id)
            .map(|u| u.to_string())
            .or_else(|| attr(cx, id, "href"))
            .unwrap_or_default())
    }
}

/// `HyperlinkElementUtils`.
pub mod hyperlink_element_utils {
    use super::*;

    macro_rules! part {
        ($get:ident, $name:literal) => {
            pub fn $get(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
                Ok(url_part(href_url(cx, this.node()?).as_ref(), $name))
            }
        };
    }
    part!(get_origin, "origin");
    part!(get_protocol, "protocol");
    part!(get_host, "host");
    part!(get_hostname, "hostname");
    part!(get_port, "port");
    part!(get_pathname, "pathname");
    part!(get_search, "search");
    part!(get_hash, "hash");
    part!(get_username, "username");
    part!(get_password, "password");

    pub fn set_username(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        set_url(cx, this.node()?, |u| {
            let _ = u.set_username(&v);
        })
    }

    pub fn set_password(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        set_url(cx, this.node()?, |u| {
            let _ = u.set_password(Some(v.as_str()).filter(|p| !p.is_empty()));
        })
    }

    pub fn set_protocol(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        set_url(cx, this.node()?, |u| {
            let _ = u.set_scheme(v.trim_end_matches(':'));
        })
    }

    pub fn set_host(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        set_url(cx, this.node()?, |u| {
            let (h, p) = v
                .split_once(':')
                .map_or((v.as_str(), None), |(h, p)| (h, p.parse().ok()));
            let _ = u.set_host(Some(h));
            let _ = u.set_port(p);
        })
    }

    pub fn set_hostname(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        set_url(cx, this.node()?, |u| {
            let _ = u.set_host(Some(&v));
        })
    }

    pub fn set_port(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        set_url(cx, this.node()?, |u| {
            let _ = u.set_port(v.parse().ok());
        })
    }

    pub fn set_pathname(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        set_url(cx, this.node()?, |u| u.set_path(&v))
    }

    pub fn set_search(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        set_url(cx, this.node()?, |u| {
            u.set_query(Some(v.trim_start_matches('?')).filter(|q| !q.is_empty()))
        })
    }

    pub fn set_hash(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        set_url(cx, this.node()?, |u| {
            u.set_fragment(Some(v.trim_start_matches('#')).filter(|f| !f.is_empty()))
        })
    }
}

/// `HTMLScriptElement`.
pub mod html_script_element {
    use super::*;

    /// `src`: the attribute resolved against the document URL ("" if absent).
    pub fn get_src(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        let id = this.node()?;
        let Some(src) = attr(cx, id, "src") else {
            return Ok(String::new());
        };
        let base = crate::dom::document_base(cx);
        Ok(base
            .and_then(|b| b.join(src.trim()).ok())
            .map_or(src, |u| u.to_string()))
    }

    pub fn set_src(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        cx.dom_mut()
            .set_attr(this.node()?, "src", &v)
            .map_err(|_| gone())
    }

    /// `async`: the attribute, or the "force async" flag of a script made by
    /// `createElement` (such scripts run as soon as they load unless `async` is set false).
    pub fn get_async(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<bool> {
        let id = this.node()?;
        Ok(cx.st().force_async.contains(&id) || attr(cx, id, "async").is_some())
    }

    pub fn set_async(cx: &mut Cx<'_, '_, '_>, this: Obj, v: bool) -> R<()> {
        let id = this.node()?;
        cx.st().force_async.remove(&id);
        let mut dom = cx.dom_mut();
        if v {
            dom.set_attr(id, "async", "").map_err(|_| gone())
        } else {
            dom.remove_attr(id, "async").map(|_| ()).map_err(|_| gone())
        }
    }

    /// The script types pageon runs; `speculationrules` and others are not.
    pub fn supports(_cx: &mut Cx<'_, '_, '_>, ty: String) -> R<bool> {
        Ok(matches!(ty.as_str(), "classic" | "module" | "importmap"))
    }

    pub fn get_text(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        let id = this.node()?;
        let dom = cx.dom();
        Ok(dom
            .children(id)
            .filter_map(|c| match dom.get(c).map(|n| &n.data) {
                Some(NodeData::Text(t)) => Some(t.clone()),
                _ => None,
            })
            .collect())
    }

    pub fn set_text(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        super::super::node::replace_with_text(cx, this.node()?, &v)
    }
}

/// `HTMLTemplateElement`.
pub mod html_template_element {
    use super::*;

    pub fn get_content(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Obj> {
        let id = this.node()?;
        match cx.dom().get(id).map(|n| &n.data) {
            Some(NodeData::Element {
                template_contents: Some(t),
                ..
            }) => Ok(Obj::Node(*t)),
            _ => Err(gone()),
        }
    }
}

/// `HTMLAnchorElement`.
pub mod html_anchor_element {
    use super::*;

    /// `text`: the link's text content.
    pub fn get_text(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        Ok(text_content(&cx.dom(), this.node()?))
    }

    pub fn set_text(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        crate::dom::node::replace_with_text(cx, this.node()?, &v)
    }
}

/// The selectedness rules of a one-choice `<select>` whose children changed: an option that
/// comes in selected unselects the others, and one is chosen when the selected one left.
pub(crate) fn selectedness(cx: &Cx<'_, '_, '_>, parent: NodeId, added: Option<NodeId>) {
    let mut dom = cx.dom_mut();
    let is = |n: NodeId, tag: &str| dom.get(n).is_some_and(|x| x.is_html(tag));
    if !is(parent, "select") && !is(parent, "optgroup") {
        return;
    }
    let Some(sel) =
        std::iter::successors(Some(parent), |&p| dom.parent(p)).find(|&p| is(p, "select"))
    else {
        return;
    };
    if dom.get(sel).is_none_or(|x| x.attr("multiple").is_some()) {
        return;
    }
    if let Some(new) = added {
        if dom.is_chosen(new) {
            let others: Vec<NodeId> = collect(&dom, &Coll::Options(sel))
                .into_iter()
                .filter(|&o| o != new && dom.is_chosen(o))
                .collect();
            for o in others {
                dom.control_mut(o).selected = Some(false);
            }
        }
        return;
    }
    let options = collect(&dom, &Coll::Options(sel));
    if options
        .iter()
        .any(|&o| html_option_element::is_selected(&dom, o))
    {
        return;
    }
    let first = options.into_iter().find(|&o| !forms::disabled(&dom, o));
    let list = dom
        .get(sel)
        .and_then(|x| x.attr("size"))
        .and_then(|v| v.trim().parse::<u32>().ok())
        .is_some_and(|n| n > 1);
    if let Some(o) = first.filter(|_| !list) {
        dom.control_mut(o).selected = Some(true);
    }
}

/// `length` and `selectedIndex` of a `<select>`'s `options`.
pub mod html_options_collection {
    use super::*;

    pub fn get_length(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<u32> {
        crate::dom::html_collection::get_length(cx, this)
    }

    pub fn set_length(cx: &mut Cx<'_, '_, '_>, this: Obj, n: u32) -> R<()> {
        let sel = select_options::of(cx, this)?;
        select_options::resize(cx, sel, n)
    }

    pub fn get_selected_index(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<i32> {
        let sel = select_options::of(cx, this)?;
        html_select_element::get_selected_index(cx, Obj::Node(sel))
    }

    pub fn set_selected_index(cx: &mut Cx<'_, '_, '_>, this: Obj, i: i32) -> R<()> {
        let sel = select_options::of(cx, this)?;
        html_select_element::set_selected_index(cx, Obj::Node(sel), i)
    }
}

/// `add(element, before)` and `remove(index)` of `<select>` and its `options` collection
/// (`remove()` without an index is `ChildNode.remove`).
pub(crate) mod select_options {
    use super::*;

    /// The `<select>` of `this`: the element, or the select an `options` collection lists.
    fn select(cx: &mut Cx<'_, '_, '_>, args: &v8::FunctionCallbackArguments) -> R<NodeId> {
        if let Ok(o) = cx.this(args, Iface::HTMLSelectElement) {
            return o.node();
        }
        let o = cx.this(args, Iface::HTMLOptionsCollection)?;
        of(cx, o)
    }

    /// The `<select>` itself, or the one an `options` collection lists.
    pub(crate) fn of(cx: &Cx<'_, '_, '_>, o: Obj) -> R<NodeId> {
        if let Obj::Node(id) = o {
            return Ok(id);
        }
        match crate::dom::collections::slot(cx, o)? {
            Slot::Collection(Coll::Options(id)) => Ok(id),
            _ => Err(Error::Type("Illegal invocation".into())),
        }
    }

    fn options(cx: &Cx<'_, '_, '_>, id: NodeId) -> std::rc::Rc<[NodeId]> {
        crate::dom::collections::collected(cx, Coll::Options(id))
    }

    /// The most options a length or an index can ask for (Chrome's limit).
    const MAX_OPTIONS: u32 = 100_000;

    /// Sets the number of options: removes the last ones, or adds empty ones.
    pub(crate) fn resize(cx: &mut Cx<'_, '_, '_>, sel: NodeId, n: u32) -> R<()> {
        let now = options(cx, sel);
        if n > MAX_OPTIONS {
            return Ok(());
        }
        for &o in now.iter().skip(n as usize).rev() {
            crate::dom::detach(cx, o)?;
        }
        for _ in now.len()..n as usize {
            let o = crate::dom::create_element(&mut cx.dom_mut(), html5ever::ns!(html), "option");
            crate::dom::insert(cx, sel, o, None)?;
        }
        Ok(())
    }

    /// `options[i] = option` (`None` removes the option).
    pub(crate) fn put(
        cx: &mut Cx<'_, '_, '_>,
        sel: NodeId,
        i: u32,
        option: Option<NodeId>,
    ) -> R<()> {
        let at = options(cx, sel).get(i as usize).copied();
        match (option, at) {
            (None, Some(o)) => crate::dom::detach(cx, o),
            (None, None) => Ok(()),
            (Some(new), Some(o)) if new == o => Ok(()),
            (Some(new), Some(o)) => {
                let parent = cx.dom().parent(o).unwrap_or(sel);
                crate::dom::insert(cx, parent, new, Some(o))?;
                crate::dom::detach(cx, o)
            }
            (Some(new), None) => {
                resize(cx, sel, i)?;
                crate::dom::collections::append_to(cx, Coll::Options(sel), new, |cx| {
                    crate::dom::insert(cx, sel, new, None)
                })
            }
        }
    }

    pub(crate) fn add_any(
        scope: &mut v8::PinScope,
        args: v8::FunctionCallbackArguments,
        mut rv: v8::ReturnValue,
    ) {
        crate::cv::call(scope, &args, &mut rv, |cx, args| {
            let sel = select(cx, args)?;
            let element = crate::cv::unwrap_any(cx, args.get(0))
                .and_then(|(o, _)| o.node().ok())
                .filter(|&n| {
                    matches!(
                        cx.dom().get(n).and_then(|e| e.local_name()),
                        Some("option" | "optgroup")
                    )
                })
                .ok_or_else(|| {
                    Error::Type("Failed to execute 'add': The provided value is not of type '(HTMLOptGroupElement or HTMLOptionElement)'.".into())
                })?;
            if cx.dom().is_inclusive_ancestor(element, sel) {
                return Err(Error::dom(
                    "HierarchyRequestError",
                    "The new child element contains the parent.",
                ));
            }
            let b = args.get(1);
            // `before`: an element (the option or anything under the select), an index, or
            // nothing (the end).
            let reference = if b.is_null_or_undefined() {
                None
            } else if b.is_object() {
                let n = crate::cv::unwrap_any(cx, b)
                    .and_then(|(o, _)| o.node().ok())
                    .ok_or_else(|| Error::Type("Failed to execute 'add': the 'before' argument is not an element or index.".into()))?;
                if !cx.dom().is_inclusive_ancestor(sel, n) || n == sel {
                    return Err(Error::dom(
                        "NotFoundError",
                        "The node before which the new node is to be inserted is not a child of this node.",
                    ));
                }
                Some(n)
            } else {
                let i = b.int32_value(cx.scope).unwrap_or(-1);
                usize::try_from(i)
                    .ok()
                    .and_then(|i| options(cx, sel).get(i).copied())
            };
            let parent = match reference {
                Some(r) => cx.dom().parent(r).unwrap_or(sel),
                None => sel,
            };
            crate::dom::insert(cx, parent, element, reference)?;
            cx.ret(())
        });
    }

    pub(crate) fn remove_any(
        scope: &mut v8::PinScope,
        args: v8::FunctionCallbackArguments,
        mut rv: v8::ReturnValue,
    ) {
        crate::cv::call(scope, &args, &mut rv, |cx, args| {
            let sel = select(cx, args)?;
            let is_select = cx.this(args, Iface::HTMLSelectElement).is_ok();
            if args.length() == 0 && is_select {
                crate::dom::detach(cx, sel)?;
                return cx.ret(());
            }
            let i = args.get(0).int32_value(cx.scope).unwrap_or(-1);
            if let Some(o) = usize::try_from(i)
                .ok()
                .and_then(|i| options(cx, sel).get(i).copied())
            {
                crate::dom::detach(cx, o)?;
            }
            cx.ret(())
        });
    }
}

/// `<link>`: its URL and relation (its sheet is `LinkStyle`).
pub mod html_link_element {
    use super::*;

    pub fn get_href(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        let id = this.node()?;
        Ok(href_url(cx, id)
            .map(|u| u.to_string())
            .or_else(|| attr(cx, id, "href"))
            .unwrap_or_default())
    }

    pub fn set_href(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        cx.dom_mut()
            .set_attr(this.node()?, "href", &v)
            .map_err(|_| gone())
    }

    pub fn get_rel(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        Ok(attr(cx, this.node()?, "rel").unwrap_or_default())
    }

    /// `as`: a known destination, lower-cased; anything else is empty.
    pub fn get_as_(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        let v = attr(cx, this.node()?, "as")
            .unwrap_or_default()
            .to_ascii_lowercase();
        const KNOWN: [&str; 13] = [
            "fetch",
            "audio",
            "audioworklet",
            "document",
            "embed",
            "font",
            "image",
            "manifest",
            "object",
            "paintworklet",
            "report",
            "script",
            "style",
        ];
        Ok(
            if KNOWN.contains(&v.as_str())
                || [
                    "track",
                    "video",
                    "worker",
                    "serviceworker",
                    "sharedworker",
                    "xslt",
                ]
                .contains(&v.as_str())
            {
                v
            } else {
                String::new()
            },
        )
    }

    pub fn set_as_(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        cx.dom_mut()
            .set_attr(this.node()?, "as", &v)
            .map_err(|_| gone())
    }

    pub fn set_rel(cx: &mut Cx<'_, '_, '_>, this: Obj, v: String) -> R<()> {
        cx.dom_mut()
            .set_attr(this.node()?, "rel", &v)
            .map_err(|_| gone())
    }
}
