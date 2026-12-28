//! The loop of an agent: `ok` means it happened, a failure names its cause, and several steps
//! go in one call.

mod common;

use common::*;
use pageon::{ActionError, Budget, LoadOptions, Mode, Reason, Replay, Session, Tab};

const TRIP: &str = r#"<title>Trip</title><form>
<label>Day <input type=date id=d></label>
<label>At <input type=time></label>
<label>Month <input type=month></label>
<label>Week <input type=week></label>
<label>When <input type=datetime-local></label>
<label>Seats <input type=number></label>
<label>Volume <input type=range min=0 max=10></label>
<label>Ink <input type=color></label>
<label>Size <select><option>S<option>M<option>L</select></label></form>
<fieldset aria-disabled=true><button>Locked</button></fieldset>
<p id=log></p><script>
for (const t of ['input', 'change']) document.querySelector('form').addEventListener(t, e =>
  { document.getElementById('log').textContent += t + ':' + e.target.type + '=' + e.target.value + ' ' });
</script>"#;

fn open<'s>(session: &'s Session<Replay>, url: &str) -> (Tab<'s, Replay>, String) {
    let mut tab = session
        .open(url, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    tab.set_view(Budget::o200k(4000), Mode::Full);
    let obs = tab.observe();
    (tab, obs)
}

fn act(tab: &mut Tab<'_, Replay>, a: &str) -> pageon::Outcome {
    tab.act(a.parse().unwrap_or_else(|e| panic!("{e}")))
        .unwrap_or_else(|e| panic!("{a}: {e} ({})", e.guidance()))
}

/// The ref of the line that names `name`.
fn named(obs: &str, name: &str) -> String {
    let line = obs
        .lines()
        .find(|l| l.contains(&format!("\"{name}\"")))
        .unwrap_or_else(|| panic!("no {name:?} in\n{obs}"));
    line.split_whitespace()
        .find(|w| w.starts_with('e') && w[1..].bytes().all(|b| b.is_ascii_digit()) && w.len() > 1)
        .unwrap_or_else(|| panic!("no ref in {line:?}"))
        .to_string()
}

fn fails(tab: &mut Tab<'_, Replay>, action: &str) -> ActionError {
    let action = action.parse().unwrap_or_else(|e| panic!("{action}: {e}"));
    tab.act(action).err().unwrap_or_else(|| panic!("must fail"))
}

/// Fields with a format of their own take a value of it, show it and tell the page once;
/// any other text is an error that names the format.
#[test]
fn typed_fields_take_their_format() {
    let session = Session::new(Replay::new(site(vec![html("https://a.test/", TRIP)])));
    let (mut tab, obs) = open(&session, "https://a.test/");
    for (name, value, shown, kind) in [
        ("Day", "2027-03-05", "2027-03-05", "date"),
        ("At", "14:30", "14:30", "time"),
        ("Month", "2027-03", "2027-03", "month"),
        ("Week", "2027-W10", "2027-W10", "week"),
        (
            "When",
            "2027-03-05T14:30",
            "2027-03-05T14:30",
            "datetime-local",
        ),
        ("Seats", "12", "12", "number"),
        ("Volume", "7", "7", "range"),
        ("Ink", "#FF0000", "#ff0000", "color"),
    ] {
        let r = named(&obs, name);
        let before = tab.document().dump(pageon::Dump::Html);
        let e = fails(&mut tab, &format!("type {r} tomorrow"));
        assert!(matches!(e, ActionError::Malformed { .. }), "{name}: {e:?}");
        assert!(e.guidance().starts_with("write it as "), "{}", e.guidance());
        assert_eq!(tab.document().dump(pageon::Dump::Html), before, "{name}");
        act(&mut tab, &format!("type {r} {value}"));
        let view = tab.observe();
        assert!(view.contains(shown), "{name}: {view}");
        let log = text_of(tab.document(), "log");
        assert!(log.contains(&format!("change:{kind}={shown}")), "{log}");
    }
    // Empty clears, and a focused field takes the same values.
    let day = named(&obs, "Day");
    act(&mut tab, &format!("type {day} \"\""));
    act(&mut tab, "type \"2028-01-02\"");
    let view = tab.document().dump(pageon::Dump::Ax);
    assert!(view.contains("2028-01-02"), "{view}");
    assert!(matches!(
        fails(&mut tab, "type \"soon\""),
        ActionError::Malformed { .. }
    ));
}

/// A drop-down takes one option, and a container's `aria-disabled` counts for its controls.
#[test]
fn one_option_and_inherited_disabled() {
    let session = Session::new(Replay::new(site(vec![html("https://a.test/", TRIP)])));
    let (mut tab, obs) = open(&session, "https://a.test/");
    let size = named(&obs, "Size");
    let e = fails(&mut tab, &format!("select {size} \"M\" \"L\""));
    assert!(
        matches!(
            &e,
            ActionError::NotActionable {
                reason: Reason::OneOption,
                ..
            }
        ),
        "{e:?}"
    );
    assert_eq!(text_of(tab.document(), "log"), "");
    let locked = obs.lines().find(|l| l.contains("\"Locked\""));
    assert!(locked.is_some_and(|l| l.contains("disabled")), "{obs}");
}
