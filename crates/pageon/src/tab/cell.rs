//! Types into a cell of a sheet, which takes no text itself: select it and use the keys, as a
//! person does, and keep it with Enter. Many sheets open an editor at the click or at the
//! first key.

use pageon_dom::NodeId;
use pageon_env::Env;
use pageon_js::{Engine, Mods};

/// Whether `node` is a cell that a person can enter (`role="gridcell"`).
pub(super) fn is_cell(engine: &Engine, (realm, node): (usize, NodeId)) -> bool {
    engine.realm(realm).is_some_and(|r| {
        let dom = r.dom.borrow();
        dom.get(node)
            .is_some_and(|n| n.attr("role").is_some_and(|r| r.trim() == "gridcell"))
    })
}

/// Selects the cell, types `text` and presses Enter. `false`: the keys changed nothing, or a password field
/// opened, which takes a handle only.
pub(super) fn write(
    engine: &mut Engine,
    env: &dyn Env,
    (realm, node): (usize, NodeId),
    point: Option<(f64, f64)>,
    text: &str,
) -> bool {
    if text.chars().any(char::is_control) {
        return false;
    }
    engine.click(realm, node, point);
    engine.wait(0, env);
    let before = engine.page_changes();
    if engine.focused_editable(realm)
        && let Some(editor) = engine.focused(realm)
    {
        let password = engine
            .realm(realm)
            .is_none_or(|r| crate::capture::is_password(&r.dom.borrow(), editor));
        if password {
            return false;
        }
        engine.type_text(realm, editor, text);
        engine.press(realm, "Enter");
        return true;
    }
    for c in text.chars() {
        engine.press_chord(realm, Mods::default(), c.encode_utf8(&mut [0; 4]));
        engine.wait(0, env);
    }
    let wrote = engine.focused_editable(realm) || engine.page_changes() != before;
    if wrote {
        engine.press(realm, "Enter");
    }
    wrote
}
