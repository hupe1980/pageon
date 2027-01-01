//! Editors that draw their own lines: a field nobody sees takes the keys, and boxes beside it
//! show the text.

mod common;

use common::*;
use pageon::{LoadOptions, Session, Tab};
use pageon_env::Replay;

const TOP: &str = "https://a.test/";

fn act<E: pageon_env::Env>(tab: &mut Tab<'_, E>, a: &str) -> String {
    let action = a.parse().unwrap_or_else(|e| panic!("{a}: {e}"));
    tab.act(action)
        .unwrap_or_else(|e| panic!("{a}: {e}"))
        .to_string()
}

fn view(page: &str) -> String {
    let s = Session::new(Replay::new(site(vec![html(TOP, page)])));
    s.open(TOP, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"))
        .observe_full()
}

/// Lines at their own places, numbers beside them, a caret and a transparent field.
const OWN: &str = r#"<style>
    #view { position: relative; width: 400px; height: 200px; cursor: text; font: 14px/20px monospace }
    #view div div { position: absolute; height: 20px; white-space: pre }
    #gutter div { left: 0; width: 40px } #code div { left: 50px; right: 0 }
    #gutter, #code { position: absolute; inset: 0 }
    #caret { position: absolute; width: 2px; height: 20px }
    #input { position: absolute; width: 2px; height: 20px; opacity: 0; padding: 0; border: 0 }
    </style><button onclick="out.textContent = lines.join('|')">Save</button><p id=out></p>
    <div id=view><div id=gutter></div><div id=code></div><div id=caret></div>
    <textarea id=input aria-label=Editor></textarea></div><script>
    const lines = ['{ "a": 1,', '42', '', '}']; let at = 0, c = 0;
    function draw() {
        gutter.replaceChildren(); code.replaceChildren();
        lines.forEach((text, i) => { for (const [to, t] of [[gutter, i + 1], [code, text]]) {
            const el = document.createElement('div'); el.textContent = t; el.style.top = i * 20 + 'px'; to.append(el); } });
        caret.style.top = input.style.top = at * 20 + 'px'; caret.style.left = input.style.left = 50 + c * 8 + 'px'; }
    view.onmousedown = e => { e.preventDefault(); input.focus();
        at = Math.min(lines.length - 1, Math.floor((e.clientY - view.getBoundingClientRect().top) / 20)); c = 0; draw(); };
    input.onkeydown = e => { if (e.key === 'End') { c = lines[at].length; draw(); } };
    input.oninput = () => { const t = lines[at]; lines[at] = t.slice(0, c) + input.value + t.slice(c);
        c += input.value.length; input.value = ''; draw(); };
    draw();</script>"#;

#[test]
fn a_line_is_clicked_and_written_to() {
    let s = Session::new(Replay::new(site(vec![html(TOP, OWN)])));
    let mut tab = s
        .open(TOP, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let v = tab.observe_full();
    let names: Vec<_> = refs(&v, "line").into_iter().map(|(_, n)| n).collect();
    // The numbers beside them are none; a line of digits is one.
    assert_eq!(names.len(), 3, "{names:?}\n{v}");
    assert!(v.contains("\"42\" nr:2"), "{v}");
    assert!(!v.contains("text \"1\""), "{v}");
    assert_eq!(names[1], "42", "{v}");
    assert!(v.contains("textbox e") && v.contains("\"Editor\""), "{v}");
    assert!(!v.contains("hidden-field"), "{v}");
    act(&mut tab, &format!("click {}", find(&v, "line", "42")));
    act(&mut tab, "press End");
    act(&mut tab, "press 7");
    act(&mut tab, "click \"Save\"");
    assert_eq!(text_of(tab.document(), "out"), "{ \"a\": 1,|427||}");
}

#[test]
fn a_hidden_field_without_an_editor_stays_hidden() {
    let hide = "opacity:0;width:2px;height:20px;position:absolute";
    for page in [
        format!(
            "<div style='width:300px;height:100px'><p>Terms</p><textarea name=trap style='{hide}'></textarea></div>"
        ),
        // The cursor for text is elsewhere on the page.
        format!(
            "<p style='cursor:text'>Words</p><div style='width:300px;height:100px'><textarea name=trap style='{hide}'></textarea></div>"
        ),
        format!("<p style='cursor:text'>Words</p><textarea name=trap style='{hide}'></textarea>"),
        // A password and a name are not the text of an editor.
        format!(
            "<div style='width:300px;height:100px;cursor:text'><p>Words</p><input type=password name=trap style='{hide}'></div>"
        ),
        format!(
            "<div style='width:300px;height:100px;cursor:text'><p>Words</p><input name=trap style='{hide}'></div>"
        ),
    ] {
        let v = view(&page);
        assert!(
            v.contains("flagged hidden-field") && v.contains("name:\"trap\""),
            "{page}\n{v}"
        );
        assert!(
            refs(&v, "line").is_empty() && refs(&v, "textbox").is_empty(),
            "{page}\n{v}"
        );
    }
}

/// The shape of the editors used most.
#[test]
fn known_editors_have_lines() {
    let monaco = "<div class=monaco-editor style='width:500px;height:120px;position:relative;overflow:hidden'>
        <div class=overflow-guard style='width:500px;height:120px;position:relative;overflow:hidden'>
        <div class=margin style='position:absolute;width:40px'><div class=line-numbers style='height:20px;cursor:default'>1</div></div>
        <textarea class=inputarea aria-label='Editor content' style='position:absolute;width:1px;height:1px;opacity:0'></textarea>
        <div class='monaco-scrollable-element monaco-mouse-cursor-text' style='position:absolute;left:40px;width:460px;height:120px;cursor:text'>
        <div class=view-lines style='position:absolute;width:460px;height:40px'>
        <div class=view-line style='position:absolute;top:0;width:460px;height:20px'><span><span class=mtk1>let a = </span><span class=mtk2>1;</span></span></div>
        <div class=view-line style='position:absolute;top:20px;width:460px;height:20px'><span><span class=mtk1>done();</span></span></div>
        </div></div></div></div>";
    let ace = "<div class=ace_editor style='width:500px;height:120px;position:relative;overflow:hidden'>
        <textarea class=ace_text-input aria-label='Cursor at row 1' style='position:absolute;width:10px;height:16px;opacity:0'></textarea>
        <div class=ace_gutter style='position:absolute;width:40px;height:120px;cursor:default'><div class=ace_gutter-cell style='height:16px'>1</div></div>
        <div class=ace_scroller style='position:absolute;left:40px;right:0;top:0;bottom:0;cursor:text;overflow:hidden'>
        <div class=ace_content style='position:absolute;width:460px;height:120px'>
        <div class='ace_layer ace_marker-layer' style='position:absolute;width:460px;height:120px'><div class=ace_active-line style='position:absolute;top:0;left:0;right:0;height:16px'></div></div>
        <div class='ace_layer ace_text-layer' style='position:absolute;width:460px;height:120px'>
        <div class=ace_line_group style='height:16px;position:absolute;top:0;width:460px'><div class=ace_line style='height:16px'><span>let a = </span>1;</div></div>
        <div class=ace_line_group style='height:16px;position:absolute;top:16px;width:460px'><div class=ace_line style='height:16px'>done();</div></div>
        </div><div class='ace_layer ace_cursor-layer'><div class=ace_cursor style='position:absolute;left:30px;top:0;width:7px;height:16px'></div></div>
        </div></div></div>";
    let codemirror = "<div class=CodeMirror style='width:500px;height:120px;position:relative;overflow:hidden'>
        <div style='overflow:hidden;position:relative;width:3px;height:0'><textarea style='position:absolute;width:1000px;height:1em;outline:none' aria-label=Code></textarea></div>
        <div class=CodeMirror-scroll style='height:120px'><div class=CodeMirror-sizer style='margin-left:40px'><div class=CodeMirror-lines style='cursor:text;padding:4px 0'>
        <div style='position:relative'><div class=CodeMirror-cursors style='position:absolute'><div class=CodeMirror-cursor style='position:absolute;left:4px;top:0;height:16px'>&nbsp;</div></div>
        <div class=CodeMirror-code><div style='position:relative'><div class=CodeMirror-gutter-wrapper style='position:absolute;left:-40px'><div class=CodeMirror-linenumber style='cursor:default;width:20px'>1</div></div>
        <pre class=CodeMirror-line style='margin:0;font:13px/16px monospace'><span>let a = <span class=cm-number>1</span>;</span></pre></div>
        <pre class=CodeMirror-line style='margin:0;font:13px/16px monospace'><span>done();</span></pre></div></div></div></div></div></div>";
    for page in [monaco, ace, codemirror] {
        let v = view(page);
        let names: Vec<_> = refs(&v, "line").into_iter().map(|(_, n)| n).collect();
        assert_eq!(names, ["let a = 1;", "done();"], "{v}");
        assert_eq!(refs(&v, "textbox").len(), 1, "{v}");
        assert!(v.contains("\"let a = 1;\" nr:1"), "{v}");
    }
}
