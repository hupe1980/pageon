//! XML in scripts: `DOMParser`, `responseXML`, `createDocument` and the node types that go with
//! them, and XHR responses as blobs and documents.

mod common;

use common::*;
use pageon::{LoadOptions, Replay, Session};

const CHECKS: &str = r##"<!doctype html><title>checks</title><pre id=out>running</pre>
<script>
const results = {};
const ok = (name, cond, detail) => { results[name] = cond ? true : String(detail); };
const name = (f) => { try { f(); return 'none'; } catch (e) { return e.name; } };
const parse = (s, t = 'application/xml') => new DOMParser().parseFromString(s, t);
const NS = 'http://search.yahoo.com/mrss/';
const rss = parse(`<?xml version="1.0"?><!DOCTYPE rss [<!ENTITY co "A &amp; B">]>
<rss xmlns:media="${NS}"><?sort by-date?><channel><Item id="1"><media:thumb url="a.png" media:w="3"/>
<title><![CDATA[1 < 2]]></title><by>&co;</by></Item><!--end--></channel></rss>`, 'text/xml');
ok('document', rss instanceof XMLDocument && rss.contentType === 'text/xml' && rss !== document, rss);
ok('root', rss.documentElement.nodeName === 'rss' && rss.documentElement.namespaceURI === null, rss.documentElement.nodeName);
ok('case is kept', rss.querySelector('Item').tagName === 'Item' && rss.getElementsByTagName('item').length === 0, rss.querySelector('Item').tagName);
ok('CDATA and entities', rss.querySelector('title').textContent === '1 < 2' && rss.querySelector('by').textContent === 'A & B', rss.querySelector('by').textContent);
const thumb = rss.getElementsByTagName('media:thumb')[0];
ok('prefixed names', thumb && thumb.localName === 'thumb' && thumb.prefix === 'media' && thumb.namespaceURI === NS, thumb && thumb.nodeName);
ok('by namespace', rss.getElementsByTagNameNS(NS, 'thumb')[0] === thumb && rss.getElementsByTagNameNS('*', 'thumb').length === 1, rss.getElementsByTagNameNS(NS, 'thumb').length);
ok('prefixed attributes', thumb.getAttribute('media:w') === '3' && thumb.getAttributeNS(NS, 'w') === '3', thumb.getAttribute('media:w'));
const link = document.createElementNS('http://www.w3.org/2000/svg', 'use'), XL = 'http://www.w3.org/1999/xlink';
link.setAttributeNS(XL, 'xlink:href', '#a');
ok('set by namespace', link.getAttribute('xlink:href') === '#a' && link.getAttributeNS(XL, 'href') === '#a' && !link.hasAttributeNS(null, 'href') && link.outerHTML.includes('xlink:href="#a"'), link.outerHTML);
link.removeAttributeNS(XL, 'href');
ok('removed by namespace', !link.hasAttribute('xlink:href'), link.outerHTML);
ok('declarations', rss.documentElement.getAttribute('xmlns:media') === NS, rss.documentElement.getAttribute('xmlns:media'));
const pi = rss.documentElement.firstChild;
ok('instruction', pi instanceof ProcessingInstruction && pi.target === 'sort' && pi.data === 'by-date' && pi.nodeType === 7, pi);
const again = parse(new XMLSerializer().serializeToString(rss));
ok('round trip', again.getElementsByTagNameNS(NS, 'thumb').length === 1 && !again.querySelector('parsererror'), new XMLSerializer().serializeToString(rss));

const svg = parse('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1 1"><script>window.ran = 1<\/script><linearGradient/></svg>', 'image/svg+xml');
ok('svg', svg.documentElement instanceof SVGElement && svg.documentElement.getAttribute('viewBox') === '0 0 1 1' && !!svg.querySelector('linearGradient'), svg.documentElement);
document.body.append(document.importNode(svg.documentElement, true), svg.documentElement);
ok('scripts are inert', window.ran === undefined, window.ran);
const xhtml = parse('<html xmlns="http://www.w3.org/1999/xhtml"><body><p>x</p></body></html>', 'application/xhtml+xml');
ok('xhtml', xhtml.querySelector('p') instanceof HTMLElement && xhtml.contentType === 'application/xhtml+xml', xhtml.querySelector('p'));
for (const bad of ['<a><b></a>', '', 'text', '<a>&nope;</a>', '<a x=1/>', '<p:a/>'])
  ok('malformed ' + bad, !!parse(bad).querySelector('parsererror'), new XMLSerializer().serializeToString(parse(bad)));

const made = document.implementation.createDocument(NS, 'm:list', null);
ok('createDocument', made instanceof XMLDocument && made.documentElement.nodeName === 'm:list' && made.createElement('Up').nodeName === 'Up', made.documentElement.nodeName);
ok('CDATA in XML only', made.createCDATASection('<x>').data === '<x>' && name(() => document.createCDATASection('x')) === 'NotSupportedError', name(() => document.createCDATASection('x')));
ok('create instruction', document.createProcessingInstruction('a', 'b').target === 'a' && name(() => document.createProcessingInstruction('a', '?>')) === 'InvalidCharacterError', '');
ok('doctype', document.implementation.createDocumentType('html', '', '').name === 'html', '');
ok('html stays html', document instanceof HTMLDocument && !(rss instanceof HTMLDocument) && String(document) === '[object HTMLDocument]' && document.contentType === 'text/html' && document.createElement('DIV').localName === 'div', document.contentType);

const get = (url, type, mime) => new Promise((done) => {
  const x = new XMLHttpRequest();
  if (mime) x.overrideMimeType(mime);
  x.open('GET', url);
  if (type) x.responseType = type;
  x.onloadend = () => done(x);
  x.send();
});
(async () => {
  let x = await get('/feed.xml');
  ok('responseXML', x.responseXML.querySelector('b').textContent === 'hi' && x.responseXML === x.responseXML && typeof x.response === 'string', x.responseText);
  x = await get('/feed.xml', 'document');
  ok('document response', x.status === 200 && x.response && x.response.documentElement.nodeName === 'a' && x.response === x.responseXML, [x.status, x.readyState, x.responseType, x.response]);
  x = await get('/page.html', 'document');
  ok('html response', x.response.title === 'T' && x.response.contentType === 'text/html', x.response);
  x = await get('/page.html');
  ok('html is not responseXML', x.responseXML === null, x.responseXML);
  x = await get('/plain.txt', '', 'text/xml');
  ok('overrideMimeType', x.responseXML && x.responseXML.documentElement.nodeName === 'ok', x.responseXML);
  x = await get('/bad.xml');
  ok('malformed response', x.responseXML === null, x.responseXML);
  x = await get('/page.html', 'blob');
  ok('blob', x.response instanceof Blob && x.response.type === 'text/html' && (await x.response.text()).includes('<title>T') && x.response === x.response, x.response);
  ok('blob has no text', name(() => x.responseText) === 'InvalidStateError' && name(() => x.responseXML) === 'InvalidStateError', name(() => x.responseText));
  x = await get('/data.json', 'json');
  ok('json is one object', x.response.a === 1 && x.response === x.response, x.response);
  x = await get('/data.json', 'nonsense');
  ok('unknown types are ignored', x.responseType === '' && x.response === '{"a":1}', x.responseType);
})().catch((e) => ok('requests', false, e.stack)).then(() => { document.getElementById('out').textContent = JSON.stringify(results); });
</script>"##;

fn run(checks: &str) -> serde_json::Map<String, serde_json::Value> {
    let body = |path: &str, ty: &str, body: &str| {
        page(
            &format!("https://p.test{path}"),
            200,
            &[("content-type", ty)],
            body,
        )
    };
    let env = Replay::new(site(vec![
        html("https://p.test/", checks),
        body("/feed.xml", "application/rss+xml", "<a><b>hi</b></a>"),
        // A recording serves each answer once.
        body("/feed.xml", "application/rss+xml", "<a><b>hi</b></a>"),
        body("/page.html", "text/html", "<title>T</title><p>x"),
        body("/page.html", "text/html", "<title>T</title><p>x"),
        body("/data.json", "application/json", "{\"a\":1}"),
        body("/bad.xml", "text/xml", "<a><b>hi</a>"),
        body("/page.html", "text/html", "<title>T</title><p>x"),
        body("/plain.txt", "text/plain", "<ok/>"),
        body("/data.json", "application/json", "{\"a\":1}"),
    ]));
    let s = Session::new(&env);
    let tab = s
        .open("https://p.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    // External entities are never asked for.
    let asked = |r: &pageon::RequestEntry| r.url.contains("/never");
    assert!(!tab.document().requests().iter().any(asked));
    let out = text_of(tab.document(), "out");
    serde_json::from_str(&out)
        .unwrap_or_else(|e| panic!("{e}: {out}\n{:#?}", tab.document().errors()))
}

#[test]
fn xml_reads_as_in_a_browser() {
    let results = run(CHECKS);
    let failed: Vec<_> = results.iter().filter(|(_, v)| **v != true).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 36, "{results:#?}");
}

/// XML made to exhaust its reader ends soon: with a document, or with a `parsererror`.
#[test]
fn hostile_xml_ends_soon() {
    let results = run(r##"<!doctype html><pre id=out></pre><script>
const results = {};
const n = 60000;
const cases = {
  laughs: '<!DOCTYPE a [<!ENTITY e0 "ha">' + Array.from({length: 30}, (_, i) => `<!ENTITY e${i + 1} "${`&e${i};`.repeat(10)}">`).join('') + ']><a>&e30;</a>',
  flat: `<!DOCTYPE a [<!ENTITY e "${'x'.repeat(n)}">]><a>${'&e;'.repeat(n)}</a>`,
  loop: '<!DOCTYPE a [<!ENTITY a "&b;"><!ENTITY b "&a;">]><a>&a;</a>',
  illustrator: '<!DOCTYPE svg [<!ENTITY ns_svg "http://www.w3.org/2000/svg">]><a xmlns="&ns_svg;">' + 'x &amp; y '.repeat(n) + '</a>',
  external: '<!DOCTYPE a [<!ENTITY e SYSTEM "https://p.test/never">]><a>&e;</a>',
  nested: '<a>'.repeat(4000) + '</a>'.repeat(4000),
  deep: '<a>'.repeat(n) + '</a>'.repeat(n),
  namespaces: Array.from({length: n}, (_, i) => `<a xmlns:p${i}="u${i}">`).join('') + '</a>'.repeat(n),
  attributes: '<a ' + Array.from({length: n}, (_, i) => `p${i}=""`).join(' ') + '/>',
};
for (const [name, text] of Object.entries(cases)) {
  const d = new DOMParser().parseFromString(text, 'text/xml');
  results[name] = d.querySelector('parsererror') ? d.documentElement.textContent.slice(0, 200) : 'read ' + d.getElementsByTagName('a').length;
}
document.getElementById('out').textContent = JSON.stringify(results);
</script>"##);
    for refused in [
        "laughs",
        "flat",
        "loop",
        "external",
        "namespaces",
        "attributes",
    ] {
        let said = results[refused].as_str().unwrap_or_default();
        assert!(said.starts_with("error"), "{refused}: {said}");
    }
    assert_eq!(results["nested"], "read 4000");
    assert_eq!(results["illustrator"], "read 1");
}
