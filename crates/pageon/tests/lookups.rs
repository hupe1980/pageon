//! Lookups by id, name and selector, as scripts see them.

mod common;

use common::*;
use pageon::{LoadOptions, Replay};
use serde_json::{Value, json};

/// Loads `body` under `doctype` and returns what the script's expression gives as JSON.
fn run(doctype: &str, body: &str, script: &str) -> Value {
    let page = format!(
        "{doctype}{body}<pre id=out></pre><script>
document.getElementById('out').textContent = JSON.stringify((() => {{ {script} }})());
</script>"
    );
    let env = Replay::new(site(vec![html("https://look.test/", &page)]));
    let doc = pageon::load("https://look.test/", &env, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    serde_json::from_str(&text_of(&doc, "out"))
        .unwrap_or_else(|e| panic!("{e}: {:?}", doc.errors()))
}

#[test]
fn scope_is_the_element_asked() {
    let v = run(
        "<!doctype html>",
        "<ul id=u><li id=a class=x><ul><li id=b class=x></ul></ul>",
        "const u = document.getElementById('u'), a = document.getElementById('a');
         return [
            [...u.querySelectorAll(':scope > .x')].map((e) => e.id),
            a.querySelector(':scope .x').id,
            a.matches(':scope.x'),
            a.closest(':scope').id,
            document.querySelector(':scope > body').localName,
         ]",
    );
    assert_eq!(v, json!([["a"], "b", true, "a", "body"]));
}

#[test]
fn names_ignore_case_only_in_quirks_mode() {
    let script = "return [document.querySelectorAll('.foo').length, document.querySelectorAll('#BAR').length, document.getElementById('BAR') === null]";
    let body = "<p class=Foo id=bar>x</p>";
    assert_eq!(run("<!doctype html>", body, script), json!([0, 0, true]));
    assert_eq!(run("", body, script), json!([1, 1, true]));
}

#[test]
fn lookups_follow_the_document() {
    let v = run(
        "<!doctype html>",
        "<div id=box><p id=x>1</p></div><form name=f></form>",
        "const id = () => document.getElementById('x')?.textContent ?? null;
         const out = [id(), typeof window.x, typeof window.f, typeof window.g];
         const n = document.createElement('p'); n.id = 'x'; n.textContent = '2';
         out.push(id());
         document.body.prepend(n); out.push(id());
         n.id = 'g'; out.push(id(), typeof window.g);
         document.getElementById('box').remove(); out.push(id(), typeof window.x);
         const t = document.createElement('template'); t.innerHTML = '<b id=x>in a template</b>';
         document.body.append(t); out.push(id(), t.content.getElementById('x').textContent);
         const host = document.createElement('div'); document.body.append(host);
         host.attachShadow({mode: 'open'}).innerHTML = '<i id=x>in a shadow tree</i>';
         out.push(id(), host.shadowRoot.getElementById('x').textContent, host.shadowRoot.querySelector('#x').localName);
         return out",
    );
    assert_eq!(
        v,
        json!([
            "1",
            "object",
            "object",
            "undefined",
            "1",
            "2",
            "1",
            "object",
            null,
            "undefined",
            null,
            "in a template",
            null,
            "in a shadow tree",
            "i"
        ])
    );
}

#[test]
fn document_positions() {
    let v = run(
        "<!doctype html>",
        "<div id=a><i id=b></i><i id=c></i><i id=d></i></div><p id=e></p>",
        "const by = (i) => document.getElementById(i);
         const at = (x, y) => by(x).compareDocumentPosition(by(y));
         return [at('a', 'a'), at('a', 'b'), at('b', 'a'), at('b', 'd'), at('d', 'b'), at('d', 'e'), at('e', 'c'),
            by('a').compareDocumentPosition(document.createElement('b')) & 1]",
    );
    assert_eq!(v, json!([0, 20, 10, 4, 2, 4, 2, 1]));
}

#[test]
fn has_and_nth_of_select_and_style() {
    let v = run(
        "<!doctype html>",
        "<style>.card:has(img) { color: rgb(1, 2, 3) } p:has(+ .n) { display: none }
          .menu:has(:checked) ~ p { float: left } li:nth-child(1 of .on) { float: right }</style>
         <div class=card id=c><img alt=x></div><p id=p>a</p><p class=n id=n>b</p>
         <div class=menu><input type=checkbox id=i></div><p id=q>c</p>
         <ul><li id=l>1<li class=on id=m>2</ul>",
        "const css = (id, p) => getComputedStyle(document.getElementById(id))[p];
         const all = () => [css('c', 'color'), css('p', 'display'), css('q', 'float'), css('l', 'float'), css('m', 'float')];
         const out = [
            document.querySelector('div:has(> img)').id,
            document.querySelector(':nth-child(1 of .on)').id,
            CSS.supports('selector(:has(a))'),
            all(),
         ];
         document.querySelector('img').remove();
         document.getElementById('n').className = '';
         document.getElementById('i').checked = true;
         document.getElementById('l').className = 'on';
         out.push(all());
         return out",
    );
    assert_eq!(
        v,
        json!([
            "c",
            "m",
            true,
            ["rgb(1, 2, 3)", "none", "none", "none", "right"],
            ["rgb(0, 0, 0)", "block", "left", "right", "none"]
        ])
    );
}

#[test]
fn attributes_are_nodes() {
    let v = run(
        "<!doctype html>",
        "<div id=d title=t lang=en><b>x</b></div>",
        "const d = document.getElementById('d'), a = d.getAttributeNode('title');
         const fails = f => { try { f(); } catch (e) { return e.name; } };
         return [
            [a.nodeType, a.nodeName, a.nodeValue, a.textContent, a.ownerDocument === document],
            [a.parentNode, a.firstChild, a.nextSibling, a.childNodes.length, a.isConnected, a.getRootNode() === a],
            [a.contains(a), a.contains(d), d.contains(a), a.isSameNode(d.attributes.title), a.isEqualNode(a.cloneNode())],
            [a.compareDocumentPosition(d), d.compareDocumentPosition(a), a.compareDocumentPosition(a),
             a.compareDocumentPosition(d.firstChild), a.compareDocumentPosition(d.getAttributeNode('lang'))],
            (a.nodeValue = 'n', d.title), (a.textContent = 'm', d.title),
            fails(() => d.appendChild(a)), fails(() => a.appendChild(d)), new MutationObserver(() => {}).observe(a, { attributes: true }),
         ]",
    );
    assert_eq!(
        v,
        json!([
            [2, "title", "t", "t", true],
            [null, null, null, 0, false, true],
            [true, false, false, true, true],
            [10, 20, 0, 4, 36],
            "n",
            "m",
            "HierarchyRequestError",
            "HierarchyRequestError",
            null
        ])
    );
}

#[test]
fn attributes_are_made_given_and_taken() {
    let v = run(
        "<!doctype html>",
        "<p id=p class=old></p><p id=q></p>",
        "const p = document.getElementById('p'), q = document.getElementById('q');
         const fails = f => { try { f(); } catch (e) { return e.name; } };
         const a = document.createAttribute('CLASS'); a.value = 'new';
         const made = [a.name, a.value, a.ownerElement];
         const old = p.setAttributeNode(a);
         const given = [p.className, a.ownerElement === p, old.value, old.ownerElement, p.setAttributeNode(a) === a];
         a.value = 'more';
         const live = p.className, used = fails(() => q.setAttributeNode(a));
         const taken = p.removeAttributeNode(a);
         const after = [taken === a, a.value, a.ownerElement, p.hasAttribute('class'), q.setAttributeNode(a), q.className];
         const x = document.createAttributeNS('http://www.w3.org/1999/xlink', 'xlink:href'); x.value = '#i';
         q.setAttributeNodeNS(x);
         const ns = [x.namespaceURI, x.prefix, x.localName, q.getAttributeNS('http://www.w3.org/1999/xlink', 'href'),
            q.getAttributeNodeNS('http://www.w3.org/1999/xlink', 'href').name, q.getAttributeNodeNS(null, 'href')];
         return [made, given, live, used, after, ns, fails(() => document.createAttribute('a b')), fails(() => p.removeAttributeNode(a))]",
    );
    assert_eq!(
        v,
        json!([
            ["class", "new", null],
            ["new", true, "old", null, true],
            "more",
            "InUseAttributeError",
            [true, "more", null, false, null, "more"],
            [
                "http://www.w3.org/1999/xlink",
                "xlink",
                "href",
                "#i",
                "xlink:href",
                null
            ],
            "InvalidCharacterError",
            "NotFoundError"
        ])
    );
}

#[test]
fn prefixes_and_rectangles() {
    let v = run(
        "<!doctype html>",
        "<p id=p>x</p>",
        "const xml = new DOMParser().parseFromString('<r xmlns=\"urn:d\" xmlns:k=\"urn:k\"><k:c/></r>', 'text/xml');
         const c = xml.documentElement.firstChild, p = document.getElementById('p');
         return [
            [c.lookupNamespaceURI(null), c.lookupNamespaceURI('k'), c.lookupNamespaceURI('no'), c.lookupPrefix('urn:k'), c.lookupPrefix('urn:x')],
            [c.isDefaultNamespace('urn:d'), xml.isDefaultNamespace('urn:k'), p.firstChild.lookupNamespaceURI('')],
            [document.createDocumentFragment().lookupNamespaceURI(null), p.lookupNamespaceURI('xml')],
            JSON.stringify(new DOMRect(1, 2, 3, -4)),
         ]",
    );
    assert_eq!(
        v,
        json!([
            ["urn:d", "urn:k", null, "k", null],
            [true, false, "http://www.w3.org/1999/xhtml"],
            [null, "http://www.w3.org/XML/1998/namespace"],
            "{\"x\":1,\"y\":2,\"width\":3,\"height\":-4,\"top\":-2,\"right\":4,\"bottom\":2,\"left\":1}"
        ])
    );
}
