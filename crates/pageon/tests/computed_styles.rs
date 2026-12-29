//! Computed styles answer the properties scripts read without asking; feature tests stay honest.

mod common;

use common::*;
use pageon::{LoadOptions, Session};
use pageon_env::Replay;

const TOP: &str = "https://a.test/";

/// What the page's script put into `#out`.
fn out(page: &str) -> String {
    let s = Session::new(Replay::new(site(vec![html(TOP, page)])));
    let tab = s
        .open(TOP, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let doc = tab.document();
    assert!(doc.errors().is_empty(), "{:?}", doc.errors());
    text_of(doc, "out")
}

#[test]
fn properties_that_are_not_laid_out_have_their_initial_value() {
    assert_eq!(
        out(
            "<p id=out style='color:rgb(1, 2, 3)'></p><script>const e = document.getElementById('out'), c = getComputedStyle(e);\
             e.textContent = [c.writingMode, c['writing-mode'], c.getPropertyValue('writing-mode'), c.webkitWritingMode, c.resize,\
             c.scrollSnapType, c.webkitLineClamp, c.WebkitLineClamp, c.columnRuleColor, c.webkitTextStroke,\
             getComputedStyle(e, '::before').orphans, 'writingMode' in c].join('|')</script>"
        ),
        "horizontal-tb|horizontal-tb|horizontal-tb|horizontal-tb|none|none|none|none|rgb(1, 2, 3)|0px rgb(1, 2, 3)|2|true"
    );
}

#[test]
fn feature_tests_do_not_claim_them() {
    assert_eq!(
        out(
            "<style>#out{color:red;writing-mode:vertical-rl} @supports (writing-mode:vertical-rl){#out{color:blue}}</style><p id=out></p>\
             <script>const e = document.getElementById('out'), rule = document.styleSheets[0].cssRules[0].style;\
             e.textContent = [CSS.supports('writing-mode', 'vertical-rl'), CSS.supports('(writing-mode: vertical-rl)'),\
             'writingMode' in e.style, e.style.writingMode, 'writingMode' in rule, rule.writingMode, getComputedStyle(e).color,\
             getComputedStyle(e).anchorName].join('|')</script>"
        ),
        "false|false|false||false||rgb(255, 0, 0)|"
    );
}
