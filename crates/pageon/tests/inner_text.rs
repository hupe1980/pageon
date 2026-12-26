//! `innerText` is the text as rendered (the HTML standard's rendered text collection).

mod common;

use common::*;
use pageon::{LoadOptions, Replay};

#[test]
fn inner_text_is_the_text_as_rendered() {
    let cases: &[(&str, &str)] = &[
        // Not rendered: the text content.
        (
            "<script id=t type=application/json>{\"a\": 1}</script>",
            "{\"a\": 1}",
        ),
        ("<style id=t>p { }</style>", "p { }"),
        ("<div id=t hidden>a <b>b</b>\n<p>c</div>", "a b\nc"),
        ("<div hidden><p id=t>a  b</p></div>", "a  b"),
        // What is hidden inside a rendered element is left out.
        (
            "<div id=t>a<b hidden>x</b><script>1</script><i style='visibility:hidden'>y<u style='visibility:visible'>z</u></i></div>",
            "az",
        ),
        ("<details id=t><summary>More</summary>x</details>", "More"),
        ("<div id=t>a<textarea>x</textarea>b</div>", "ab"),
        // Lines, paragraphs, white space.
        ("<div id=t> a \n <b> b</b> <i>c </i></div>", "a b c"),
        (
            "<div id=t>a<div>b</div><div><div>c</div></div>d</div>",
            "a\nb\nc\nd",
        ),
        ("<div id=t><p>a</p><p>b</p>c</div>", "a\n\nb\n\nc"),
        ("<div id=t>a <br> b</div>", "a\nb"),
        ("<pre id=t>a  b\n c</pre>", "a  b\n c"),
        (
            "<div id=t style='white-space:pre-line'>a  b \n c</div>",
            "a b\nc",
        ),
        (
            "<div id=t><span style='display:block'>a</span><span>b</span></div>",
            "a\nb",
        ),
        (
            "<div id=t style='display:flex'><span>a</span><span>b</span></div>",
            "a\nb",
        ),
        // Tables.
        (
            "<table id=t><tr><th>a<th>b<tr><td>1<td>2</table>",
            "a\tb\n1\t2",
        ),
        // Text transforms.
        (
            "<div id=t style='text-transform:uppercase'>ab <i style='text-transform:capitalize'>cd ef</i></div>",
            "AB Cd Ef",
        ),
    ];
    for (body, want) in cases {
        let page = format!(
            "<!doctype html><body>{body}<pre id=out></pre><script>
             document.getElementById('out').textContent = JSON.stringify(document.getElementById('t').innerText)</script>"
        );
        let env = Replay::new(site(vec![html("https://p.test/", &page)]));
        let doc = pageon::load("https://p.test/", &env, LoadOptions::default())
            .unwrap_or_else(|e| panic!("{e}"));
        let got: String = serde_json::from_str(&text_of(&doc, "out"))
            .unwrap_or_else(|e| panic!("{e}: {:?}", doc.errors()));
        assert_eq!(got, *want, "{body}");
    }
}
