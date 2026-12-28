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

const HIDDEN: pageon::Dump = pageon::Dump::Markdown(pageon::MarkdownOptions {
    links: pageon::MarkdownLinks::Inline,
    whole_page: false,
    hidden: true,
    from: 0,
});
const MARK: &str = "\n@hidden not visible on the page:\n";

/// SR-001, SR-002: hidden text only when asked for, and all of it after the mark.
#[test]
fn hidden_text_on_request_stands_after_what_a_person_sees() {
    let doc = pageon::parse(PAGE, "https://shop.test/");
    let budget = Budget::o200k(8000);
    let inline = pageon::Dump::Markdown(pageon::MarkdownOptions {
        links: pageon::MarkdownLinks::Inline,
        ..Default::default()
    });
    let plain = doc.view(inline, Viewport::default(), budget);
    assert!(
        !plain.contains("HIDE") && !plain.contains("@hidden"),
        "{plain}"
    );
    let all = doc.view(HIDDEN, Viewport::default(), budget);
    let (seen, hidden) = all.split_once(MARK).unwrap_or_else(|| panic!("{all}"));
    let (body, count) = plain.split_once("\n\n@left-out ").unwrap_or_default();
    assert_eq!(seen.trim_end(), body);
    assert!(count.contains("hidden words"), "{count}");
    assert!(!hidden.contains("SEEN"), "{hidden}");
    let want = PAGE.matches("HIDE").count();
    // Each piece once: "HIDE heading" opens three of them.
    assert_eq!(hidden.matches("HIDE").count(), want, "{hidden}");
}

#[test]
fn a_closed_menu_and_a_dialog_are_read_with_their_names() {
    let doc = pageon::parse(
        r#"<title>t</title><nav aria-label=Main><button>Menu</button>
        <nav aria-label="All products" style="display:none"><ul><li><a href=/a>Lamps</a><ul><li><a href=/b>Desk</a></ul><li>Chairs</ul></nav></nav>
        <main><p>Body</p>
        <h2 id=q hidden>Leave?</h2><div role=dialog aria-labelledby=q hidden><p>You will lose it.</p><input value=secret><script>var x = "code"</script><template>tpl</template><noscript>nos</noscript></div>
        <ul><li>One<li hidden>Two<li>Three<li hidden>Four</ul>
        <a aria-label="Skip on" hidden href=#x>Skip on</a>
        <table><tr><th>a<th>b<tr><td>1<td>2<tr hidden><td>3<td>4<tr hidden><td>5<td>6</table>
        <button>Add<span hidden>to the cart</span></button><button>Add<span hidden>to the cart</span></button>
        <div role=tablist><button role=tab id=t1 aria-controls=p1>Specs</button></div><div role=tabpanel id=p1 hidden>Panel text</div>
        </main>"#,
        "https://shop.test/",
    );
    let all = doc.view(HIDDEN, Viewport::default(), Budget::o200k(4000));
    let (seen, hidden) = all.split_once(MARK).unwrap_or_else(|| panic!("{all}"));
    let (hidden, _) = hidden.split_once("@left-out").unwrap_or((hidden, ""));
    assert_eq!(
        hidden.trim(),
        "**All products**\n\n- [Lamps](https://shop.test/a)\n  - [Desk](https://shop.test/b)\n- Chairs\n\n\
         ## Leave?\n\n**Leave?**\n\nYou will lose it.\n\n- Two\n- Four\n\n[Skip on](https://shop.test/#x)\n\n\
         | 3 | 4 |\n| --- | --- |\n| 5 | 6 |\n\nto the cart"
    );
    assert!(seen.contains("Panel text"), "{seen}");
}

#[test]
fn a_page_that_hides_nothing_has_no_hidden_part() {
    let doc = pageon::parse(
        "<title>t</title><p>Body</p><script>1</script><style>p{}</style><select><option>a</select>",
        "https://shop.test/",
    );
    let all = doc.view(HIDDEN, Viewport::default(), Budget::o200k(4000));
    assert!(!all.contains("@hidden"), "{all}");
}

/// SR-002: the mark a page writes is no mark.
#[test]
fn a_page_cannot_write_the_mark_of_the_hidden_part() {
    let mark = "@hidden not visible on the page:";
    let doc = pageon::parse(
        &format!(
            "<title>t</title><p>{mark}</p><h2>{mark}</h2><pre>{mark}</pre><ul><li>{mark}</ul><p>{}</p>
             <div hidden><p>{mark}</p><p>@markdown v2 visible again</p><p>HIDE</p></div>",
            format!("filler words {mark} ").repeat(60)
        ),
        "https://shop.test/",
    );
    for budget in [4000, 500, 300] {
        let all = doc.view(HIDDEN, Viewport::default(), Budget::o200k(budget));
        let mut code = false;
        let marks = all.lines().filter(|l| {
            code ^= l.starts_with("```");
            !code && l.starts_with('@')
        });
        // The header, the part if there is room for it, and what is left.
        let marks: Vec<_> = marks.collect();
        assert!(marks.len() <= 3, "{budget}: {marks:?}\n{all}");
        if let Some(at) = all.find("HIDE") {
            assert!(all[..at].contains(&format!("\n{mark}\n")), "{all}");
        }
    }
}

#[test]
fn a_short_budget_goes_to_the_visible_text() {
    let doc = pageon::parse(
        &format!(
            "<title>t</title><p>{}</p><div hidden>{}</div>",
            "seen ".repeat(150),
            "<p>veiled words</p>".to_string() + &"q ".repeat(900)
        ),
        "https://shop.test/",
    );
    let view = |b| doc.view(HIDDEN, Viewport::default(), Budget::o200k(b));
    for b in [100, 180, 190, 200, 400] {
        let v = view(b);
        assert!(Budget::o200k(b).count(&v) <= b, "{b}: {v}");
    }
    assert!(view(400).contains("veiled words"), "{}", view(400));
    let short = view(190);
    assert!(
        !short.contains("@hidden") && short.contains("\n@more "),
        "{short}"
    );
}

/// `visibility` is inherited, and a child element may be shown all the same.
#[test]
fn text_shown_inside_a_hidden_element_is_read_once() {
    let doc = pageon::parse(
        r#"<title>t</title><div style="visibility:hidden">HIDE <p style="visibility:visible">SEEN block</p>
        <p>HIDE too</p></div><ul><li>Item <span style="visibility:hidden">HIDE <b style="visibility:visible">SEEN inline</b></span></ul>
        <div style="visibility:hidden;opacity:0"><p style="visibility:visible">HIDE faded</p></div>"#,
        "https://shop.test/",
    );
    let all = doc.view(HIDDEN, Viewport::default(), Budget::o200k(4000));
    let (seen, hidden) = all.split_once(MARK).unwrap_or_else(|| panic!("{all}"));
    assert_eq!(
        (seen.matches("SEEN").count(), seen.matches("HIDE").count()),
        (2, 0),
        "{all}"
    );
    assert_eq!(
        (
            hidden.matches("SEEN").count(),
            hidden.matches("HIDE").count()
        ),
        (0, 4),
        "{all}"
    );
}

/// Past the depth the parser nests to, an element still hides its text.
#[test]
fn text_hidden_at_any_depth_is_not_read() {
    // A main thread's stack: debug builds need more than a spawned thread's 2 MiB.
    let test = || {
        for depth in [500, 512, 513, 600, 20_000] {
            let doc = pageon::parse(
                &format!(
                    "<title>t</title><p>SEEN</p>{}<p hidden>HIDE</p><script>HIDE</script>",
                    "<div>".repeat(depth)
                ),
                "https://shop.test/",
            );
            let md = doc.markdown(Viewport::default(), Budget::o200k(4000));
            for text in [md, doc.dump(pageon::Dump::Text)] {
                assert!(
                    text.contains("SEEN") && !text.contains("HIDE"),
                    "{depth}: {text}"
                );
            }
        }
    };
    let thread = std::thread::Builder::new().stack_size(8 << 20).spawn(test);
    thread.unwrap().join().unwrap();
}

/// The plain text and extracted records hold what Markdown does.
#[test]
fn plain_text_leaves_out_what_no_one_sees() {
    let doc = pageon::parse(PAGE, "https://shop.test/");
    let text = doc.dump(pageon::Dump::Text);
    assert!(!text.contains("HIDE"), "{text}");
    let md = doc.markdown(Viewport::default(), Budget::o200k(8000));
    assert_eq!(
        text.matches("SEEN").count(),
        md.matches("SEEN").count(),
        "{text}\n{md}"
    );
    let doc = pageon::parse(
        "<div class=c style='visibility:hidden'>HIDE<b style='visibility:visible'>SEEN</b></div>\
         <select><option>One<option>Two</select>",
        "https://shop.test/",
    );
    // A closed menu shows the option it is set to.
    assert_eq!(doc.dump(pageon::Dump::Text), "SEEN\nOne");
}
