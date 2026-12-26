//! What a person cannot see is marked: `ax` flags it, Markdown and extraction leave it out,
//! and actions refuse it. Each hiding place stands beside a look-alike a person does see.

mod common;

use common::*;
use pageon::{Budget, LoadOptions, Session, Viewport};
use serde_json::json;

const PAGE: &str = r#"<!doctype html><style>
body { margin: 0 }
.sr { position: absolute; width: 1px; height: 1px; overflow: hidden; clip: rect(0 0 0 0) }
</style><main><h1>Shop</h1>
<p style="position:absolute;left:-9999px">HIDE left</p>
<p style="position:absolute;top:-9999px">HIDE above</p>
<p style="position:relative;left:-9999px">HIDE relative</p>
<h2 style="position:absolute;left:-9999px">HIDE heading</h2>
<h2 class=sr><span>HIDE heading</span> clip</h2>
<h2 style="color:transparent">HIDE heading colour</h2>
<div role=status class=sr>HIDE status</div>
<p style="position:fixed;left:3000px;top:0;width:200px">HIDE drawer</p>
<p style="position:absolute;transform:translateX(-5000px)">HIDE moved</p>
<div style="overflow:auto;height:60px"><p style="position:relative;left:-9999px">HIDE in scroller</p><div style="height:400px"></div><p>SEEN by scrolling</p></div>
<p style="color:transparent">HIDE transparent <b>HIDE inherited</b> <b style="color:red">SEEN coloured</b></p>
<p style="-webkit-text-fill-color:transparent">HIDE unfilled</p>
<p style="color:rgba(0,0,0,0)">HIDE alpha</p>
<p style="color:transparent;background:linear-gradient(red,blue);-webkit-background-clip:text;background-clip:text">SEEN gradient</p>
<p style="background:linear-gradient(red,blue);-webkit-background-clip:text;-webkit-text-fill-color:transparent">SEEN filled gradient</p>
<p style="color:transparent;text-shadow:0 0 0 #000">SEEN shadow</p>
<p style="clip-path:circle(0)">HIDE circle</p>
<p style="clip-path:ellipse(0 0)">HIDE ellipse</p>
<p style="clip-path:polygon(0 0,0 0,0 0)">HIDE polygon</p>
<p style="clip-path:inset(0 100% 0 0)">HIDE inset</p>
<p style="clip-path:circle(60%)">SEEN circle</p>
<p style="clip-path:inset(0)">SEEN inset</p>
<p style="clip:rect(0 0 0 0)">SEEN clip without a position</p>
<p style="filter:opacity(0)">HIDE filter</p>
<p style="filter:blur(0) opacity(.9)">SEEN filter</p>
<div style="clip-path:circle(0)"><p style="position:fixed;top:0">HIDE fixed in circle</p></div>
<pre>SEEN code <span style="opacity:0">HIDE code opacity</span><span class=sr>HIDE code clip</span><span style="color:transparent">HIDE code colour</span></pre>
<p>SEEN inline <code>f(<span style="position:absolute;left:-9999px">HIDE code left</span>)</code></p>
<a href="/fb" style="color:transparent;display:inline-block;width:40px;height:40px">Facebook</a>
</main>"#;

fn hidden(text: &str) -> Vec<&str> {
    text.lines().filter(|l| l.contains("HIDE")).collect()
}

#[test]
fn markdown_and_extraction_leave_out_what_no_one_sees() {
    let doc = pageon::parse(PAGE, "https://shop.test/");
    let md = doc.markdown(Viewport::default(), Budget::o200k(8000));
    assert!(hidden(&md).is_empty(), "{:#?}", hidden(&md));
    assert_eq!(md.matches("SEEN").count(), 11, "{md}");
    // A link keeps its name: a person sees its picture.
    assert!(md.contains("[Facebook]"), "{md}");
    let schema = pageon::data::Schema::parse(&json!({"fields": {
        "p": {"css": "p", "all": true}, "pre": "pre"
    }}))
    .unwrap_or_else(|e| panic!("{e}"));
    let got = pageon::data::extract(&doc, &schema, &|_| None)
        .value
        .to_string();
    assert!(
        !got.contains("HIDE") && got.contains("SEEN gradient"),
        "{got}"
    );
}

#[test]
fn ax_marks_what_no_one_sees() {
    let doc = pageon::parse(PAGE, "https://shop.test/");
    let ax = doc.ax(Viewport::default(), Budget::o200k(8000));
    for line in hidden(&ax) {
        assert!(line.trim_start().starts_with("hidden-text"), "{line}\n{ax}");
    }
    for line in ax.lines().filter(|l| l.contains("SEEN")) {
        assert!(line.trim_start().starts_with("text"), "{line}\n{ax}");
    }
    assert!(
        ax.contains("\"Facebook\"") && ax.contains("hidden-text \"HIDE left\""),
        "{ax}"
    );
}

#[test]
fn a_page_that_scrolls_the_other_way_is_read() {
    let doc = pageon::parse(
        r#"<html dir=rtl><body style="margin:0"><p style="width:3000px">SEEN</p>
        <p style="position:absolute;right:1500px;width:100px">SEEN further</p>
        <div dir=ltr style="display:flex;flex-direction:column-reverse;height:50px;overflow:auto"><p>SEEN last</p><p style="height:300px;flex:none">SEEN chat</p></div>"#,
        "https://shop.test/",
    );
    let md = doc.markdown(Viewport::default(), Budget::o200k(4000));
    assert_eq!(md.matches("SEEN").count(), 4, "{md}");
}

#[test]
fn a_trap_field_takes_no_text_and_a_styled_checkbox_works() {
    let env = Capture::new(site(vec![html(
        "https://shop.test/",
        r#"<style>input[type=checkbox] { position:absolute; left:-9999px }</style>
        <form><label for=n>Name</label><input id=n>
        <div style="position:absolute;left:-9999px"><label for=t>Leave this empty</label><input id=t></div>
        <input type=checkbox id=c><label for=c>I agree</label></form>"#,
    )]));
    let session = Session::new(&env);
    let mut tab = session
        .open("https://shop.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let view = tab.observe();
    assert!(view.contains("flagged hidden-field textbox"), "{view}");
    assert!(
        !view.contains("Leave this empty\"") || view.contains("hidden-text \"Leave"),
        "{view}"
    );
    let agree = find(&view, "checkbox", "I agree");
    tab.act(format!("click {agree}").parse().unwrap())
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(tab.observe().contains("checked"), "{}", tab.observe());
}

/// A table with spans past every limit is laid out, so the view knows what it hides.
#[test]
fn no_table_can_switch_the_layout_off() {
    for table in [
        "<th colspan=40000>a<th colspan=40000>b".to_string(),
        "<td colspan=1000>x".repeat(70),
        "<td rowspan=65534>x".to_string(),
        format!("<colgroup>{}</colgroup><td>x", "<col span=65535>".repeat(3)),
        "<td colspan=-3 rowspan=99999999999>x<td colspan='2px'>y".to_string(),
    ] {
        let doc = pageon::parse(
            &format!("<p style='opacity:0'>HIDE</p><p>SEEN</p><table><tr>{table}</table>"),
            "https://shop.test/",
        );
        let md = doc.markdown(Viewport::default(), Budget::o200k(4000));
        assert!(!md.contains("layout:unavailable"), "{:.80}: {md}", table);
        assert!(
            !md.contains("HIDE") && md.contains("SEEN"),
            "{:.80}: {md}",
            table
        );
    }
}
