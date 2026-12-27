//! `innerHTML` as Chromium 160 gives it, for each kind of element.

mod common;

use common::*;
use pageon::{LoadOptions, Replay, Session};

const PAGE: &str = r#"<!doctype html><body><pre id=o></pre><script>
const R=[], t='<b a="1">&amp; & \u00a0 "q"';
for (const n of ['script','style','xmp','iframe','noembed','noframes','noscript','plaintext','textarea','title','div','option'])
  { const e=document.createElement(n); e.textContent=t; R.push(n+' '+e.innerHTML); }
const s=document.createElementNS('http://www.w3.org/2000/svg','style'); s.textContent=t; R.push('svg style '+s.innerHTML);
const d=document.createElement('div'); d.title='<a>&"\u00a0'; d.append(document.createComment('<c>')); const k=document.createElement('script'); k.type='x'; k.textContent=t; d.append(k); R.push('nested '+d.innerHTML); 
const h=document.createElement('div').attachShadow({mode:'open'}); h.innerHTML='<i title="<">a&lt;</i>'; R.push('shadow '+h.innerHTML);
const w=document.createElement('p'); w.append(d); R.push('attribute '+w.innerHTML.slice(0,40));
const pre=document.createElement('pre'); pre.textContent='\nx'; R.push('pre '+JSON.stringify(pre.innerHTML));
const tp=document.createElement('template'); tp.innerHTML='<b>&lt;</b>'; R.push('template '+tp.innerHTML);
document.getElementById('o').textContent=R.join('\n')</script>"#;

/// What Chromium 160 writes for the same page.
const CHROMIUM: &str = r#"script <b a="1">&amp; &   "q"
style <b a="1">&amp; &   "q"
xmp <b a="1">&amp; &   "q"
iframe <b a="1">&amp; &   "q"
noembed <b a="1">&amp; &   "q"
noframes <b a="1">&amp; &   "q"
noscript <b a="1">&amp; &   "q"
plaintext <b a="1">&amp; &   "q"
textarea &lt;b a="1"&gt;&amp;amp; &amp; &nbsp; "q"
title &lt;b a="1"&gt;&amp;amp; &amp; &nbsp; "q"
div &lt;b a="1"&gt;&amp;amp; &amp; &nbsp; "q"
option &lt;b a="1"&gt;&amp;amp; &amp; &nbsp; "q"
svg style &lt;b a="1"&gt;&amp;amp; &amp; &nbsp; "q"
nested <!--<c>--><script type="x"><b a="1">&amp; &   "q"</script>
shadow <i title="&lt;">a&lt;</i>
attribute <div title="&lt;a&gt;&amp;&quot;&nbsp;">
pre "\nx"
template <b>&lt;</b>"#;

fn text(page: &str, id: &str) -> String {
    let session = Session::new(Replay::new(site(vec![html("https://a.test/", page)])));
    let tab = session
        .open("https://a.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    text_of(tab.document(), id)
}

#[test]
fn raw_text_stays_raw_and_the_rest_is_escaped() {
    let ours = text(PAGE, "o");
    for (o, c) in ours.lines().zip(CHROMIUM.lines()) {
        assert_eq!(o, c);
    }
    assert_eq!(ours.lines().count(), CHROMIUM.lines().count());
}

/// How Mustache, Handlebars and Underscore pages keep their templates.
#[test]
fn a_template_in_a_script_becomes_elements() {
    let page = r#"<script id=t type="x-tmpl-mustache"><button class="b">{{name}} & more</button></script>
<div id=list></div><p id=n></p><script>
list.innerHTML = t.innerHTML.replace('{{name}}', 'Pasta');
n.textContent = list.querySelectorAll('button').length;
</script>"#;
    assert_eq!(text(page, "list"), "Pasta & more");
    assert_eq!(text(page, "n"), "1");
}
