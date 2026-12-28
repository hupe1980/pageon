//! Buttons that name a command (`command`, `commandfor`): they open and close dialogs and
//! popovers without a script, and send the page's own commands (`--name`) as events.

use pageon_dom::NodeId;

use super::events::now;
use super::{dialog, popover};
use crate::cv::{Cx, Obj, R};
use crate::generated::{CommandEventInit, Iface};
use crate::realm::{EventData, Slot, Target};

/// The command of a button as the standard spells it; empty when it names none.
fn command(cx: &Cx<'_, '_, '_>, button: NodeId) -> String {
    let dom = cx.dom();
    let v = dom
        .get(button)
        .and_then(|n| n.attr("command"))
        .unwrap_or("");
    if v.starts_with("--") {
        return v.into();
    }
    let v = v.to_ascii_lowercase();
    if matches!(
        v.as_str(),
        "toggle-popover"
            | "show-popover"
            | "hide-popover"
            | "close"
            | "request-close"
            | "show-modal"
    ) {
        v
    } else {
        String::new()
    }
}

/// Whether the button takes part in commands, so that it does not send its form by itself.
pub(crate) fn has(cx: &Cx<'_, '_, '_>, button: NodeId) -> bool {
    cx.dom()
        .get(button)
        .is_some_and(|n| n.attr("command").is_some() || n.attr("commandfor").is_some())
}

/// The activation of a button with `commandfor`; true when it has a target.
pub(crate) fn invoke(cx: &mut Cx<'_, '_, '_>, button: NodeId) -> R<bool> {
    let Some(target) = popover::referred(cx, button, "commandfor") else {
        return Ok(false);
    };
    let command = command(cx, button);
    let custom = command.starts_with("--");
    let is_popover = popover::state(cx, target).is_some();
    let is_dialog = cx.dom().get(target).is_some_and(|n| n.is_html("dialog"));
    let for_dialog = matches!(command.as_str(), "close" | "request-close" | "show-modal");
    if command.is_empty() || !(custom || is_popover || (is_dialog && for_dialog)) {
        return Ok(true);
    }
    let data = EventData {
        ty: "command".into(),
        cancelable: true,
        initialized: true,
        trusted: true,
        time: now(cx),
        command: command.clone(),
        source: Some(button),
        ..EventData::default()
    };
    let e = cx.alloc(Iface::CommandEvent, Slot::Event(Box::new(data)));
    if !super::event_target::dispatch(cx, Target::Node(target), e)?
        || custom
        || !cx.dom().is_connected(target)
    {
        return Ok(true);
    }
    let source = Some(button);
    let shown = cx.dom().popover_open(target);
    match command.as_str() {
        "show-popover" | "toggle-popover" if !shown => popover::show(cx, target, false, source)?,
        "hide-popover" | "toggle-popover" if shown => popover::hide(cx, target, source)?,
        _ if !for_dialog || !is_dialog || shown => {}
        "show-modal" if !dialog::is_open(cx, target) => dialog::show(cx, target, true, source)?,
        "close" | "request-close" => {
            let value = cx
                .dom()
                .get(button)
                .and_then(|n| n.attr("value").map(str::to_owned));
            if command == "close" {
                dialog::close(cx, target, value, source)?;
            } else {
                dialog::request_close(cx, target, value, source)?;
            }
        }
        _ => {}
    }
    Ok(true)
}

/// `command` and `commandForElement` of a button.
pub(crate) mod attributes {
    use super::*;

    pub fn get_command(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        Ok(command(cx, this.node()?))
    }

    pub fn get_command_for_element(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        Ok(popover::referred(cx, this.node()?, "commandfor").map(Obj::Node))
    }

    pub fn set_command_for_element(cx: &mut Cx<'_, '_, '_>, this: Obj, v: Option<Obj>) -> R<()> {
        popover::refer(cx, this.node()?, "commandfor", v)
    }
}

/// `CommandEvent`.
pub mod command_event {
    use super::*;

    pub fn constructor(cx: &mut Cx<'_, '_, '_>, ty: String, init: CommandEventInit) -> R<Obj> {
        let data = EventData {
            ty,
            bubbles: init.bubbles,
            cancelable: init.cancelable,
            composed: init.composed,
            initialized: true,
            time: now(cx),
            command: init.command,
            source: init.source.and_then(|o| o.node().ok()),
            ..EventData::default()
        };
        Ok(cx.alloc(Iface::CommandEvent, Slot::Event(Box::new(data))))
    }

    pub fn get_source(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<Option<Obj>> {
        super::super::toggle_event::get_source(cx, this)
    }

    pub fn get_command(cx: &mut Cx<'_, '_, '_>, this: Obj) -> R<String> {
        super::super::events::ev(cx, this, |e| e.command.clone())
    }
}
