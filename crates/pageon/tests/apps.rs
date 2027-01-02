//! What web apps need to start (spec 188): objects of same-origin frames, rules in rules,
//! `caches`, customized built-in elements, `Audio`.

mod common;

use common::{html, page, site};
use pageon::{Budget, Dump, LoadOptions, Replay, Session};

/// The text of the page the first exchange answers.
fn shown(exchanges: Vec<pageon_env::Exchange>) -> String {
    let start = exchanges[0].url.clone();
    let session = Session::new(Replay::new(site(exchanges)));
    let tab = session
        .open(&start, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let text = tab.view(Dump::Text, Budget::o200k(4000));
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

const SAY: &str = "<!doctype html><pre id=o></pre><script>
  const o = document.getElementById('o'), say = s => o.append(s + ' ');
  const tries = f => { try { return f(); } catch (e) { return e.name; } };</script>";

/// The text of one page at `url`.
fn text_at(url: &str, body: &str) -> String {
    shown(vec![html(url, &format!("{SAY}{body}"))])
}

fn text(body: &str) -> String {
    text_at("https://a.test/", body)
}

#[test]
fn a_page_reads_a_frame_of_its_origin_as_the_frame_does() {
    let got = text(
        "<iframe id=f></iframe><script>
         const w = f.contentWindow, d = w.document;
         d.body.innerHTML = '<form name=one><input name=user value=ada></form><p style=\"color: red\" data-k=v>x</p>';
         w.word = 'global';
         w.localStorage.setItem('k', 'stored');
         say(d.getElementsByTagName('head')[0].localName);
         say(d.forms[0] === d.forms.one);
         say(d.forms[0].elements.user.value);
         say(d.querySelectorAll('p')[0].style.color);
         say(d.querySelector('p').dataset.k);
         say(w.localStorage.k);
         say(w.word);
         say(Object.keys(d.querySelector('p').dataset));
         say('0' in d.forms);
         say(d.childNodes[0].ownerDocument === d);
         say(d.forms[0] instanceof w.HTMLFormElement);</script>",
    );
    assert_eq!(got, "head true ada red v stored global k true true true");
}

/// [SR-001]: the hooks enter the context of an object the caller holds, never one it does not.
#[test]
fn a_frame_of_another_origin_stays_closed() {
    let got = shown(vec![
        html(
            "https://a.test/",
            &format!(
                "{SAY}<iframe id=f name=other src=https://b.test/></iframe><script>
                 addEventListener('load', () => {{
                   const w = f.contentWindow;
                   say(f.contentDocument);
                   for (const get of [() => w.document, () => w.secret, () => w.localStorage, () => w['form'],
                                      () => frames[0].secret, () => frames.other.secret, () => Object.keys(w).includes('secret')])
                     say(tries(get));
                 }});</script>"
            ),
        ),
        html(
            "https://b.test/",
            "<form id=form></form><script>secret = 'leak'; localStorage.x = 1</script>",
        ),
    ]);
    let got = got.split(" [").next().unwrap_or_default();
    assert!(got.starts_with("null SecurityError SecurityError"), "{got}");
    assert!(!got.contains("leak") && !got.contains("true"), "{got}");
}

#[test]
fn rules_in_rules_change_the_page() {
    let got = text(
        "<style id=s>@media all { } @layer base { #a { width: 10px } }
           @supports (display: grid) { @media all { #b { width: 20px } } }</style>
         <div id=a></div><div id=b></div><script>
         const sheet = s.sheet, media = sheet.cssRules[0], layer = sheet.cssRules[1], deep = sheet.cssRules[2].cssRules[0];
         const width = e => getComputedStyle(e).width;
         say(media.constructor.name); say(media.cssRules.length); say(media.conditionText); say(media.media.mediaText);
         say(layer.constructor.name); say(layer.name);
         say(width(a)); say(width(b));
         say(media.insertRule('#a { width: 30px }', 0)); say(width(a));
         media.insertRule('#a { width: 40px }', media.cssRules.length); say(width(a)); say(media.cssRules.length);
         say(media.cssRules[1].parentRule === media); say(media.cssRules[1].parentStyleSheet === sheet);
         media.cssRules[1].style.width = '45px'; say(width(a)); say(a.offsetWidth);
         media.deleteRule(1); say(width(a));
         deep.insertRule('#b { width: 50px }', 1); say(width(b));
         deep.cssRules[1].selectorText = '#a'; say(width(b));
         say(tries(() => media.deleteRule(9))); say(tries(() => media.insertRule('nonsense', 0)));
         say(sheet.cssRules.length);
         say(media.insertRule('#a { height: 7px', 0)); say(a.offsetHeight); say(media.cssRules.length);
         sheet.deleteRule(0); say(a.offsetHeight); say(tries(() => sheet.insertRule('{}')));</script>",
    );
    assert_eq!(
        got,
        "CSSMediaRule 0 all all CSSLayerBlockRule base 10px 20px 0 30px 40px 2 true true 45px 45 30px 50px 20px \
         IndexSizeError SyntaxError 3 0 7 2 0 SyntaxError"
    );
}

#[test]
fn each_kind_of_rule_has_its_interface() {
    let got = text(
        "<style id=s>@layer a { } @container box (width > 1px) { } @supports (color: red) { }
           @keyframes k { from { top: 0 } 50% { top: 1px } } @font-face { font-family: F; src: url(f) }
           @property --p { syntax: '*'; inherits: false }</style>
         <script>
         for (const r of s.sheet.cssRules) say(r.constructor.name + ':' + (r.name ?? r.conditionText ?? r.style?.fontFamily));
         const k = s.sheet.cssRules[3];
         say(k.cssRules[1].keyText); k.appendRule('to { top: 2px }'); say(k.cssRules.length);
         say(k.findRule('50%') !== null);
         say('CSSLayerBlockRule' in globalThis);</script>",
    );
    assert!(
        got.starts_with("CSSLayerBlockRule:a CSSContainerRule:"),
        "{got}"
    );
    for part in [
        "CSSSupportsRule:(color: red)",
        "CSSKeyframesRule:k",
        "CSSFontFaceRule:F",
        "CSSPropertyRule:--p",
    ] {
        assert!(got.contains(part), "{part}: {got}");
    }
    assert!(got.ends_with("50% 3 true true"), "{got}");
}

/// [SR-004]: nested groups are split one level at a time; their text counts to the sheet's.
#[test]
fn deep_and_large_groups_do_not_end_the_page() {
    let got = text(
        "<style id=s></style><style id=t></style><script>
         const deep = '@media all{'.repeat(10000) + '#x{top:0}' + '}'.repeat(10000);
         tries(() => s.sheet.insertRule(deep, 0));
         let r = s.sheet.cssRules[0], n = 0;
         while (r?.cssRules?.length && n < 40) { r = r.cssRules[0]; n++; }
         say('deep');
         t.sheet.insertRule('@media all{}', 0);
         const big = '#x{--a:\"' + 'x'.repeat(4 << 20) + '\"}';
         for (let i = 0; i < 8; i++) t.sheet.cssRules[0].insertRule(big, 0);
         say(t.sheet.cssRules[0].cssRules.length);</script>",
    );
    assert_eq!(got, "deep 3");
}

#[test]
fn style_takes_names_with_dashes() {
    let got = text(
        "<p id=p style='--own: 1'></p><script>
         p.style['background-image'] = 'none'; p.style['margin-top'] = '3px';
         say(p.style['background-image']); say(p.style.marginTop); say('margin-top' in p.style);
         say(p.style['--own']); say('--own' in p.style); say(p.style['no-such']);
         say(getComputedStyle(p)['margin-top']);</script>",
    );
    assert_eq!(got, "none 3px true undefined false undefined 3px");
}

#[test]
fn caches_keep_what_a_page_puts_in() {
    let got = shown(vec![
        html(
            "https://a.test/",
            &format!(
                "{SAY}<script>(async () => {{
                 say(await caches.has('v1'));
                 const c = await caches.open('v1');
                 await c.put('/a?x=1', new Response('one', {{headers: {{'x-h': 'y', vary: 'accept'}}}}));
                 const hit = await c.match('/a?x=1');
                 say(await hit.text()); say(hit.headers.get('x-h'));
                 say(await (await c.match('/a?x=1')).text());
                 say(await c.match('/a')); say((await c.match('/a', {{ignoreSearch: true}})).status);
                 await c.add('/data.txt');
                 say(await (await caches.match('/data.txt')).text());
                 say((await c.keys()).map(r => new URL(r.url).pathname));
                 await c.put('/a?x=1', new Response('two')); say((await c.matchAll()).length);
                 say(await c.delete('/a?x=1')); say(await c.delete('/a?x=1'));
                 say(await c.add('/missing').catch(e => e.name));
                 say(await c.put(new Request('/p', {{method: 'POST'}}), new Response('')).catch(e => e.name));
                 say(await caches.keys()); say(await caches.delete('v1')); say(await caches.has('v1'));
                 say(caches instanceof CacheStorage); say(tries(() => new CacheStorage()));
                 }})();</script>"
            ),
        ),
        page(
            "https://a.test/data.txt",
            200,
            &[("content-type", "text/plain")],
            "fetched",
        ),
        page("https://a.test/missing", 404, &[], "no"),
    ]);
    assert_eq!(
        got,
        "false one y one undefined 200 fetched /a,/data.txt 2 true false TypeError TypeError v1 true false true TypeError"
    );
}

#[test]
fn wrong_calls_on_a_cache_say_so() {
    let got = shown(vec![
        html(
            "https://a.test/",
            &format!(
                "{SAY}<script>(async () => {{
                 const c = await caches.open('v1'), no = p => p.then(() => 'no error', e => e.name);
                 say(await no(c.put('/a'))); say(await no(c.match())); say(await no(caches.open()));
                 say(await no(c.addAll(['/data.txt', '/data.txt']))); say((await c.keys()).length);
                 say(await no(c.addAll(['/data.txt', '/missing']))); say((await c.keys()).length);
                 say(await no(c.put('/a', new Response('x', {{headers: {{vary: '*'}}}}))));
                 const used = new Response('x'); await used.text(); say(await no(c.put('/a', used)));
                 }})();</script>"
            ),
        ),
        page("https://a.test/data.txt", 200, &[], "fetched"),
        page("https://a.test/data.txt", 200, &[], "fetched"),
        page("https://a.test/data.txt", 200, &[], "fetched"),
        page("https://a.test/missing", 404, &[], "no"),
    ]);
    assert_eq!(
        got,
        "TypeError TypeError TypeError InvalidStateError 0 TypeError 0 TypeError TypeError"
    );
}

/// [SR-002]
#[test]
fn caches_hold_a_bounded_number_of_bytes() {
    let got = text(
        "<script>(async () => {
         const c = await caches.open('big'), chunk = new Uint8Array(16 << 20);
         let n = 0, error = 'none';
         for (; n < 8; n++) { try { await c.put('/' + n, new Response(chunk)); } catch (e) { error = e.name; break; } }
         say(error); say(n < 5);
         await c.delete('/0'); await c.put('/again', new Response(chunk)); say('room');
         })();</script>",
    );
    assert_eq!(got, "QuotaExceededError true room");
}

#[test]
fn caches_need_a_secure_page() {
    let probe = "<script>say(typeof caches); say('CacheStorage' in window);</script>";
    assert_eq!(text_at("http://a.test/", probe), "undefined false");
    assert_eq!(text(probe), "object true");
}

#[test]
fn built_in_elements_can_be_customized() {
    let got = text(
        "<a is=x-link href=/parsed id=p>Parsed</a><p id=q></p><script>
         class Link extends HTMLAnchorElement {
           static observedAttributes = ['title'];
           constructor() { super(); this.made = 'made'; }
           connectedCallback() { say('in:' + (this.id || 'none')); }
           attributeChangedCallback(n, o, v) { say(n + '=' + v); }
         }
         customElements.define('x-link', Link, {extends: 'a'});
         say(p.made); say(p instanceof Link);
         const c = document.createElement('a', {is: 'x-link'}); say(c.made); c.title = 't'; c.id = 'c'; q.append(c);
         q.insertAdjacentHTML('beforeend', '<a is=x-link id=h href=/h>Inner</a>');
         const n = new Link(); say(n.localName); n.id = 'n'; q.append(n);
         say(document.createElement('x-link') instanceof Link);
         say(document.createElement('b', {is: 'x-link'}) instanceof Link);
         say(tries(() => customElements.define('y-link', class extends HTMLElement {}, {extends: 'x-link'})));
         class Wrong extends HTMLDivElement {} customElements.define('x-wrong', Wrong, {extends: 'a'});
         say(tries(() => new Wrong()));
         say(tries(() => new HTMLAnchorElement()));</script>",
    );
    assert!(
        got.contains(
            "in:p made true made title=t in:c in:h a in:n false false NotSupportedError TypeError TypeError"
        ),
        "{got}"
    );
}

#[test]
fn audio_makes_an_element() {
    let got = text(
        "<script>const a = new Audio('/s.mp3'); say(a instanceof HTMLAudioElement); say(a.localName); say(a.src);
         say(a.preload); say(new Audio().hasAttribute('src')); say(tries(() => Audio()));</script>",
    );
    assert_eq!(got, "true audio https://a.test/s.mp3 auto false TypeError");
}
