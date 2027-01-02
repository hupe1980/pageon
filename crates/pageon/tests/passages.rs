//! Part of a text: an editor shows its paragraphs, a field shows what is selected in it, and
//! `select` takes a passage as the agent reads it.

mod common;

use common::{html, site};
use pageon::{LoadOptions, Replay, Secret, Secrets, Session};

const LETTER: &str = r#"<button id=bold onmousedown="event.preventDefault()" onclick="getSelection().getRangeAt(0).surroundContents(document.createElement('b'))">Bold</button>
<div id=letter contenteditable=true aria-label=Letter><h2>Visit</h2><p>Shall we meet on <i>Mon</i>day?</p>
<p>Monday also suits the painters.</p><ul><li>the key</li><li>two lamps</li></ul></div>
<textarea aria-label=Note>Call Ada
on Monday. Monday is best.</textarea>
<div contenteditable=true aria-label=Short>Only <b>one</b> line</div>
<div contenteditable=true aria-label=Loose>First words<div>second line</div><div>third line</div></div>"#;

fn page(body: &str) -> Replay {
    Replay::new(site(vec![html("https://a.test/", body)]))
}

macro_rules! tab {
    ($session:ident, $tab:ident, $env:expr) => {
        let $session = Session::new($env);
        let mut $tab = $session
            .open("https://a.test/", LoadOptions::default())
            .unwrap_or_else(|e| panic!("{e}"));
        $tab.observe();
    };
}

macro_rules! act {
    ($tab:ident, $step:expr) => {
        $tab.act($step.parse().unwrap_or_else(|e| panic!("{e}")))
            .unwrap_or_else(|e| panic!("{}: {e}", $step))
            .to_string()
    };
}

#[test]
fn an_editor_shows_its_paragraphs() {
    tab!(session, tab, page(LETTER));
    let view = tab.observe_full();
    for line in [
        "textbox e2 \"Letter\"\n",
        "line e3 \"Visit\" heading\n",
        "line e4 \"Shall we meet on Monday?\"\n",
        "line e5 \"Monday also suits the painters.\"\n",
        "line e6 \"the key\" item\n",
        "line e7 \"two lamps\" item\n",
        "\"Note\" =\"Call Ada on Monday. Monday is best.\"\n",
        "\"Short\" =\"Only one line\"\n",
        "\"Loose\" =\"First words second line third line\"\n",
    ] {
        assert!(view.contains(line), "{line} is not in\n{view}");
    }
}

const LINKS: &str = r#"<div contenteditable=true aria-label=Post><p>Hello my <a href="/link">own link</a> world</p>
<ul><li><label contenteditable=false><input type=checkbox aria-label=Done></label><div><p>buy <a href="/milk">milk</a></p></div></li></ul></div>
<div contenteditable=true aria-label=One><a href="/only">only this</a></div>"#;

#[test]
fn an_editor_names_its_links_and_boxes() {
    tab!(session, tab, page(LINKS));
    let view = tab.observe_full();
    let want = "\
textbox e1 \"Post\"
  line e2 \"Hello my own link world\"
    link e3 \"own link\"
  checkbox e4 \"Done\"
  line e5 \"buy milk\"
    link e6 \"milk\"
textbox e7 \"One\" =\"only this\"
  link e8 \"only this\"";
    assert!(view.contains(want), "{view}");
    let inline = pageon::Dump::Markdown(pageon::MarkdownOptions {
        links: pageon::MarkdownLinks::Inline,
        ..Default::default()
    });
    let text = tab.view(inline, pageon::Budget::o200k(4000));
    for to in ["/link", "/milk", "/only"] {
        assert!(text.contains(to), "{to} is not in {text}");
    }
    // A click puts the caret there, as in a browser; a box is ticked.
    act!(tab, "click e3");
    assert_eq!(tab.url(), "https://a.test/");
    act!(tab, "click e4");
    let view = tab.observe_full();
    assert!(view.contains("checkbox e4 \"Done\" checked"), "{view}");
}

#[test]
fn a_passage_is_selected_and_shown() {
    tab!(session, tab, page(LETTER));
    act!(tab, "select e5 \"Monday\"");
    let view = tab.observe_full();
    assert!(
        view.contains("\"Letter\" selected:\"Monday\" focused"),
        "{view}"
    );
    act!(tab, "click \"Bold\"");
    let page = tab.view(pageon::Dump::Html, pageon::Budget::o200k(4000));
    assert!(page.contains("<b>Monday</b> also suits"), "{page}");
    assert!(page.contains("meet on <i>Mon</i>day?"), "{page}");
    // Across paragraphs, and as the view writes a gap between them.
    act!(tab, "select \"Letter\" \"painters. the key two\"");
    let view = tab.observe_full();
    assert!(
        view.contains("selected:\"painters. the key two\""),
        "{view}"
    );
    act!(tab, "press Shift+ArrowRight");
    act!(tab, "press Shift+ArrowRight");
    let view = tab.observe_full();
    assert!(
        view.contains("selected:\"painters. the key two l\""),
        "{view}"
    );
    act!(tab, "press ArrowRight");
    assert!(!tab.observe_full().contains("selected:"));
}

/// A paragraph cannot have the focus: its editor has it, and a page's own buttons ask for it.
#[test]
fn a_press_in_an_editor_leaves_the_focus_with_the_editor() {
    let body = r#"<div id=ed contenteditable=true aria-label=Ed><p>One two</p><p><a href=/x style=display:block>Three</a></p></div>
        <p id=at>-</p><script>for (const k of ['focusin', 'focusout']) document.addEventListener(k, e =>
        at.textContent += ' ' + k + ':' + (e.target.id || e.target.tagName))</script>"#;
    tab!(session, tab, page(body));
    act!(tab, "click \"One two\"");
    act!(tab, "click \"Three\"");
    act!(tab, "type \"One two\" \"Four\"");
    let view = tab.observe_full();
    assert!(view.contains("- focusin:ed\""), "{view}");
    assert!(
        view.contains("line e2 \"Four\"\n  link e3 \"Three\""),
        "{view}"
    );
    // What only changes the selection did something.
    for step in [
        "select \"Ed\" \"Three\"",
        "press Shift+ArrowLeft",
        "press ArrowLeft",
    ] {
        let did = act!(tab, step);
        assert!(!did.contains("no effect"), "{step}: {did}");
    }
}

/// Up and Down go from line to line, also over the gap between blocks and an empty paragraph.
#[test]
fn arrows_go_from_paragraph_to_paragraph() {
    let body = r#"<div contenteditable=true aria-label=Ed><p>One two</p><p><br></p><ul><li>a key</li></ul>
        <p>Three four five six</p></div><div contenteditable=true aria-label=Grid><table><tr><td>A1<td>B1<br>B2<tr><td>C1<td>D1</table></div>"#;
    tab!(session, tab, page(body));
    act!(tab, "click \"One two\"");
    act!(tab, "press Home");
    for (step, selected) in [
        ("press Shift+ArrowDown", "One two"),
        ("press Shift+ArrowDown", "One two"),
        ("press Shift+ArrowDown", "One two a key"),
        ("press Shift+End", "One two a key Three four five six"),
        ("press Shift+ArrowUp", "One two a key"),
    ] {
        act!(tab, step);
        let view = tab.observe_full();
        let want = format!("selected:\"{selected}\"");
        assert!(view.contains(&want), "{want} is not in\n{view}");
    }
    act!(tab, "select \"Grid\" \"B1\"");
    act!(tab, "press ArrowLeft");
    act!(tab, "press ArrowDown");
    act!(tab, "press ArrowDown");
    act!(tab, "press Shift+End");
    let view = tab.observe_full();
    assert!(view.contains("selected:\"D1\""), "{view}");
}

#[test]
fn a_text_in_several_places_says_which_was_taken() {
    tab!(session, tab, page(LETTER));
    let did = act!(tab, "select \"Note\" \"Monday\"");
    assert!(did.contains("the first of 2 places"), "{did}");
    let did = act!(tab, "select \"Note\" \"Ada on Monday\"");
    assert!(!did.contains("places"), "{did}");
    let view = tab.observe_full();
    assert!(view.contains("selected:\"Ada on Monday\""), "{view}");
    act!(tab, "type \"Ben on Friday\"");
    let view = tab.observe_full();
    assert!(
        view.contains("=\"Call Ben on Friday. Monday is best.\""),
        "{view}"
    );
}

/// Keys can select half a secret, which no redaction would find.
#[test]
fn what_is_selected_in_a_secret_is_not_shown() {
    let body = r#"<input aria-label=Code><input type=password value=letmein99 aria-label=Word>
        <input aria-label=Copy><button onclick="const [a,,c] = document.querySelectorAll('input'); c.value = 'Your code: ' + a.value">Go</button>"#;
    let env = Secrets::new(page(body)).with(
        "code",
        Secret::value("blue-harbour-7").origins(["https://a.test"]),
    );
    tab!(session, tab, env);
    act!(tab, "type \"Code\" secret://code");
    act!(tab, "click \"Go\"");
    for field in ["textbox \"Code\"", "\"Word\"", "textbox \"Copy\""] {
        act!(tab, format!("click {field}"));
        act!(tab, "press End");
        for _ in 0..5 {
            act!(tab, "press Shift+ArrowLeft");
        }
        let view = tab.observe_full();
        assert!(!view.contains("selected:"), "{field}: {view}");
        for half in ["bour", "ur-7", "in99"] {
            assert!(!view.contains(half), "{field}: {view}");
        }
    }
}
