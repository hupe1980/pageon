//! Text that its style cuts: at the end of a line (`text-overflow`) or after some lines
//! (`-webkit-line-clamp`). Layout and pictures show the cut; the view has the whole text.

mod common;

use common::{html, site};
use pageon::{LoadOptions, Replay, ScreenshotOptions, Session};

const STYLE: &str = "<style>body{margin:0;font:16px/20px Arial}div{width:120px}p{margin:0}\
.line{overflow:hidden;text-overflow:ellipsis;white-space:nowrap}\
.cut{display:-webkit-box;-webkit-box-orient:vertical;-webkit-line-clamp:2;overflow:hidden}</style>";
const LONG: &str = "Invoice number 2027 for the delivery of seven green chairs to the old house";

macro_rules! tab {
    ($session:ident, $tab:ident, $body:expr) => {
        let page = format!("{STYLE}{}", $body);
        let $session = Session::new(Replay::new(site(vec![html("https://a.test/", &page)])));
        let mut $tab = $session
            .open("https://a.test/", LoadOptions::default())
            .unwrap_or_else(|e| panic!("{e}"));
        $tab.observe();
    };
}

fn asks(body: &str, script: &str) -> String {
    tab!(session, tab, body);
    let action = pageon::Action::Eval(script.into());
    let out = tab.act(action).unwrap_or_else(|e| panic!("{e}"));
    out.value.unwrap_or_default()
}

fn picture(body: &str) -> Vec<u8> {
    tab!(session, tab, body);
    let shot = tab.screenshot(&ScreenshotOptions::default());
    shot.unwrap_or_else(|e| panic!("{e}")).bytes
}

/// How much of `LONG` the last line of `body` shows before the sign: the picture is the same as
/// that of a page that has those words and the sign as text.
fn shown(body: &str, before: &str) -> String {
    let cut = picture(body);
    let rest = &LONG[before.len()..];
    let same = (0..rest.len()).map(|n| &rest[..n]).find(|start| {
        picture(&format!(
            "<div style='white-space:pre'>{before}{}{start}&hellip;</div>",
            if before.is_empty() { "" } else { "\n" }
        )) == cut
    });
    same.unwrap_or_else(|| panic!("no start of the text with the sign looks like {body}"))
        .into()
}

#[test]
fn a_box_ends_after_the_lines_its_style_names() {
    let sizes = "[a.offsetHeight, a.scrollHeight > 60, b.offsetTop, getComputedStyle(a).display, \
        getComputedStyle(a).webkitLineClamp].join()";
    for body in [
        format!("<div id=a class=cut>{LONG}</div><p id=b>After</p>"),
        // Lines count across blocks, also when one ends with the last line.
        format!("<div id=a class=cut><p>One</p><p>{LONG}</p></div><p id=b>After</p>"),
        "<div id=a class=cut><p>One</p><section><p>Two</p></section><p>Three</p><p>Four</p></div>\
         <p id=b>After</p>"
            .into(),
    ] {
        assert_eq!(asks(&body, sizes), "40,true,40,flow-root,2", "{body}");
    }
    let padded = format!("<div id=a class=cut style='padding:5px 0 7px'>{LONG}</div>");
    assert_eq!(asks(&padded, "a.offsetHeight"), "52");
    let short = "<div id=a class=cut>Invoice</div>";
    assert_eq!(
        asks(short, "a.offsetHeight + ' ' + a.scrollHeight"),
        "20 20"
    );
}

#[test]
fn only_the_box_browsers_cut_is_cut() {
    for style in [
        "display:block",
        "display:flex",
        "-webkit-line-clamp:none",
        "height:90px",
    ] {
        let body = format!("<div id=a class=cut style='{style}'>{LONG}</div>");
        let height = asks(&body, "a.offsetHeight");
        assert!(
            height.parse::<u32>().is_ok_and(|h| h > 60),
            "{style}: {height}"
        );
    }
}

/// "Show more": a page looks whether text is cut, and a script lifts the cut.
#[test]
fn a_script_sees_and_lifts_the_cut() {
    for inner in [LONG.to_string(), format!("<p>{LONG}</p>")] {
        let body = format!("<div id=a class=cut>{inner}</div>");
        let script = "(() => { const all = []; const look = () => all.push(a.clientHeight < a.scrollHeight); \
            look(); a.style.webkitLineClamp = 'none'; look(); \
            a.style.cssText = 'display:-webkit-box;-webkit-line-clamp:1'; look(); all.push(a.offsetHeight); \
            a.style.cssText = ''; a.className = ''; a.style.display = '-webkit-box'; look(); \
            a.style.webkitLineClamp = '3'; all.push(a.offsetHeight); return all.join() })()";
        assert_eq!(
            asks(&body, script),
            "true,false,true,20,false,60",
            "{inner}"
        );
    }
    let supports = "[CSS.supports('-webkit-line-clamp', '2'), CSS.supports('(display: -webkit-box)'), \
        CSS.supports('display', '-webkit-nonsense')].join()";
    assert_eq!(asks("<p>x</p>", supports), "true,true,false");
}

#[test]
fn a_picture_ends_cut_text_in_the_sign() {
    let wide = shown(&format!("<div class=line>{LONG}</div>"), "");
    assert!((8..20).contains(&wide.len()), "{wide:?}");
    // The same in an inline element, and where a block around the text is cut.
    let bold = picture(&format!("<div class=line><b>{LONG}</b></div>"));
    assert_ne!(
        bold,
        picture(&format!(
            "<div class=line style='text-overflow:clip'><b>{LONG}</b></div>"
        ))
    );
    for body in [
        format!("<div class=cut>{LONG}</div>"),
        format!("<div class=cut><p>{LONG}</p></div>"),
    ] {
        let second = shown(&body, "Invoice number ");
        assert!(second.starts_with("2027 for"), "{second:?}");
    }
}

#[test]
fn text_that_fits_or_is_no_longer_cut_has_no_sign() {
    assert_eq!(
        picture("<div class=line>Invoice 20</div>"),
        picture("<div>Invoice 20</div>")
    );
    assert_eq!(
        picture("<div class=cut>Invoice number 20</div>"),
        picture("<div>Invoice number 20</div>")
    );
    let lifted = format!(
        "<div id=a class=cut><p>{LONG}</p></div><script>a.offsetHeight;a.className=''</script>"
    );
    assert_eq!(
        picture(&lifted),
        picture(&format!("<div><p>{LONG}</p></div>"))
    );
}

#[test]
fn the_view_has_the_whole_text_and_no_sign() {
    for class in ["line", "cut"] {
        tab!(session, tab, format!("<div class={class}>{LONG}</div>"));
        let view = tab.observe_full();
        assert!(view.contains(LONG) && !view.contains('…'), "{view}");
    }
}
