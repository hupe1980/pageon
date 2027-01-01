//! The view says what is written on the page, as a person reads it: words are not split and
//! boxes are not joined, controls show what they hold, and what is left out is said.

use pageon::Budget;

fn view(html: &str, tokens: usize) -> String {
    pageon::parse(html, "https://shop.test/").ax(Budget::o200k(tokens))
}

/// The lines of the view, without its header.
fn lines(html: &str) -> Vec<String> {
    let view = view(html, 4000);
    view.lines().skip(1).map(str::to_string).collect()
}

const JOINS: &str = r#"<p>Order con<b>firm</b>ed: $<span>4</span><span>2</span></p>
<p>Now $4<sup>99</sup>, 20 m<sup>2</sup></p>
<p>Use <code style="padding:3px">map()</code>, it<sup>2</sup>. Only $999.<sup>1</sup></p>
<p>Go<span style="margin-left:8px">now</span><span style="padding:0 6px">New</span></p>
<p><i style="display:inline-block">W</i><i style="display:inline-block">o</i>w</p>
<p><i style="display:inline-block;width:80px">Left</i><i style="display:inline-block">Right</i></p>
<p>on<!-- c -->e<span hidden>no</span>s<br>two</p>
<div style="display:flex"><span>One</span><span>Two</span></div>"#;

#[test]
fn texts_are_joined_as_they_are_seen() {
    let want = [
        r#"text "Order confirmed: $42""#,
        r#"text "Now $4 99, 20 m2""#,
        r#"text "Use map(), it2. Only $999. 1""#,
        r#"text "Go now New""#,
        r#"text "Wow""#,
        r#"text "Left Right""#,
        r#"text "ones two""#,
        r#"text "One""#,
        r#"text "Two""#,
    ];
    assert_eq!(lines(JOINS), want);
    let doc = pageon::parse(JOINS, "https://shop.test/");
    let md = doc.markdown(Budget::o200k(4000));
    let text = doc.dump(pageon::Dump::Text);
    for (out, want) in [
        (&md, "Order con**firm**ed: $42"),
        (&md, "Now $4 99, 20 m2"),
        (&md, "Go now New"),
        (&md, "`map()`, it2. Only $999. 1"),
        (&text, "$999. 1"),
        (&md, "_Wo_w"),
        (&md, "One Two"),
        (&text, "Order confirmed: $42"),
        (&text, "Now $4 99, 20 m2"),
        (&text, "One\nTwo"),
    ] {
        assert!(out.contains(want), "{want:?} is not in\n{out}");
    }
}

// SR-003: what a person cannot see is not in the value.
#[test]
fn an_editor_shows_what_is_written_in_it() {
    let got = lines(
        r#"<div contenteditable=true aria-label=Letter><p>Dear <b>An</b>n,</p><p>hello</p>
        <p style="opacity:0">HIDE opacity</p><p style="color:transparent">HIDE colour</p>
        <p style="position:absolute;left:-9999px">HIDE left</p><p hidden>HIDE attribute</p>
        <p style="visibility:hidden">HIDE visibility</p></div>
        <div contenteditable=true aria-label=Empty></div>"#,
    );
    assert_eq!(
        got,
        [
            r#"textbox e1 "Letter""#,
            r#"  line e2 "Dear Ann,""#,
            r#"  line e3 "hello""#,
            r#"textbox e4 "Empty""#
        ]
    );
}

#[test]
fn controls_say_their_state() {
    let got = lines(
        r#"<button aria-pressed=true>Bold</button><button aria-pressed=false>Italic</button>
        <input readonly value=A-17 aria-label=Code><input type=range max=10 aria-label=Volume>
        <progress value=30 max=120 aria-label=Upload>30 of 120</progress><progress aria-label=Busy></progress>
        <meter value=3 max=5 aria-label=Stars></meter>
        <div role=progressbar aria-valuenow=40 style="width:50px;height:5px"></div>
        <svg width=100 height=40><title>Chart</title><defs><text>Def</text></defs><text y=20>Sales</text></svg>"#,
    );
    let want = [
        r#"button e1 "Bold" pressed"#,
        r#"button e2 "Italic" unpressed"#,
        r#"textbox e3 "Code" ="A-17" readonly"#,
        r#"slider e4 "Volume" ="5" range:0..10"#,
        r#"progressbar "Upload" ="25%""#,
        r#"progressbar "Busy""#,
        r#"meter "Stars" ="3/5""#,
        r#"progressbar ="40%""#,
        r#"text "Sales""#,
    ];
    assert_eq!(got, want);
}

#[test]
fn alerts_are_kept_before_other_text() {
    let text = "<p>Some words about the product that fill the page.</p>".repeat(60);
    let html = format!("{text}<div role=alert>Your card was declined</div>{text}");
    // In the window or below it, other text gives way first.
    for page in [
        html.clone(),
        format!("<style>p{{margin:0;font-size:4px}}</style>{html}"),
    ] {
        let small = view(&page, 200);
        assert!(
            small.contains(r#"alert "Your card was declined""#),
            "{small}"
        );
        assert!(small.contains("more:"), "{small}");
    }
}

#[test]
fn what_is_nested_too_deep_is_said() {
    // Frames of an unoptimised build are large: the stack a program's main thread has.
    let deep = std::thread::Builder::new()
        .stack_size(8 << 20)
        .spawn(|| (nested(100), nested(500)));
    let (some, deep) = deep
        .map(|t| t.join())
        .unwrap_or_else(|e| panic!("{e}"))
        .unwrap_or_else(|_| panic!("the view panicked"));
    assert!(!some.contains("not shown"));
    assert!(
        deep.contains("nested deeper than 400 levels is not shown"),
        "{deep}"
    );
}

fn nested(n: usize) -> String {
    let (open, close) = ("<div role=group>".repeat(n), "</div>".repeat(n));
    view(&format!("<p>top</p>{open}<b>in</b>{close}"), 4000)
}
