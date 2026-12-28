//! XPath for pages and for BiDi clients (spec 186).

mod common;

use common::{html, site};
use pageon::{Budget, Dump, LoadOptions, Replay, Session};

const PAGE: &str = "<!doctype html><ul id=u><li class=x>One</li><li>Two <b>bold</b></li></ul>
  <a id=l href=/next>Next</a><svg><g id=g></g></svg><form id=f><input type=checkbox><input type=checkbox></form>";

/// What each piece of code gives, a line for each; an exception as its name.
fn lines(code: &[&str]) -> Vec<String> {
    let all: Vec<String> = code
        .iter()
        .map(|c| {
            format!(
                "try {{ out.push(String((() => {{ {c} }})())) }} catch (e) {{ out.push(e.name) }}"
            )
        })
        .collect();
    let page = format!(
        "{PAGE}<pre id=o></pre><script>const out = [];
         const one = (x, n = document) => document.evaluate(x, n, null, 9, null).singleNodeValue;
         {}
         document.body.textContent = out.join('\\n');</script>",
        all.join("\n")
    );
    let session = Session::new(Replay::new(site(vec![html("https://a.test/", &page)])));
    let tab = session
        .open("https://a.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let text = tab.view(Dump::Text, Budget::o200k(4000));
    text.split_whitespace().map(str::to_owned).collect()
}

fn check(cases: &[(&str, &str)]) {
    let code: Vec<&str> = cases.iter().map(|c| c.0).collect();
    let got = lines(&code);
    let want: Vec<&str> = cases.iter().map(|c| c.1).collect();
    assert_eq!(got, want);
}

#[test]
fn a_page_finds_nodes() {
    check(&[
        ("return one('//LI[@class=\"x\"]').textContent", "One"),
        ("return one('b', one('//li[2]')).textContent", "bold"),
        ("return one('//a/@href').value", "/next"),
        ("return one('//a/@href').ownerElement.id", "l"),
        ("return one('//nothing')", "null"),
        ("return one('//svg')", "null"),
        ("return one('//*[local-name()=\"g\"]').id", "g"),
        (
            "return document.evaluate('..', one('//a/@href'), null, 9).singleNodeValue.id",
            "l",
        ),
        (
            "const r = document.evaluate('//li', document, null, 7), t = []; for (let i = 0; i < r.snapshotLength; i++) t.push(r.snapshotItem(i).className); return t + '|' + r.snapshotItem(9)",
            "x,|null",
        ),
        (
            "const r = document.evaluate('//li', document); let n, c = 0; while (n = r.iterateNext()) c++; return r.resultType + ':' + c",
            "4:2",
        ),
    ]);
}

#[test]
fn results_have_types_and_errors() {
    check(&[
        (
            "const r = document.evaluate('count(//li)', document); return r.resultType + ':' + r.numberValue",
            "1:2",
        ),
        (
            "return document.evaluate('//li', document, null, 2).stringValue",
            "One",
        ),
        (
            "return document.evaluate('//p', document, null, 3).booleanValue",
            "false",
        ),
        (
            "return document.evaluate('1 = 1', document).stringValue",
            "TypeError",
        ),
        (
            "return document.evaluate('1', document, null, 9)",
            "TypeError",
        ),
        ("return document.evaluate('//li[', document)", "SyntaxError"),
        (
            "return document.evaluate('//s:g', document)",
            "NamespaceError",
        ),
        (
            "return document.evaluate('//s:g', document, p => p === 's' ? 'http://www.w3.org/2000/svg' : null, 9).singleNodeValue.id",
            "g",
        ),
        (
            "return document.evaluate('//s:g', document, {lookupNamespaceURI: () => 'http://www.w3.org/2000/svg'}, 9).singleNodeValue.id",
            "g",
        ),
        (
            "return document.evaluate('//s:g', document, () => { throw new RangeError('x') })",
            "RangeError",
        ),
        (
            "return document.evaluate('a', document.createDocumentFragment())",
            "NotSupportedError",
        ),
        (
            "return new XPathEvaluator().createExpression('//li').evaluate(document, XPathResult.UNORDERED_NODE_SNAPSHOT_TYPE).snapshotLength",
            "2",
        ),
        (
            "return document.createNSResolver(document.body) === document.body",
            "true",
        ),
        (
            "return document.createNodeIterator(document, 1, {}).nextNode()",
            "TypeError",
        ),
    ]);
}

#[test]
fn an_iterator_ends_when_the_document_changes() {
    check(&[
        (
            "const r = document.evaluate('//input', document); let n, c = 0; while (n = r.iterateNext()) { n.checked = true; c++ } return c",
            "2",
        ),
        (
            "const r = document.evaluate('//li', document), s = document.evaluate('//li', document, null, 7); r.iterateNext().remove(); let e; try { r.iterateNext() } catch (x) { e = x.name } return [r.invalidIteratorState, e, s.snapshotLength, s.snapshotItem(0).className]",
            "true,InvalidStateError,2,x",
        ),
    ]);
}

#[test]
fn an_expression_without_end_ends() {
    check(&[(
        "document.body.append(...Array.from({length: 3000}, () => document.createElement('i'))); return document.evaluate('//*[count(//*[count(//*) > 1]) > 1]', document)",
        "InvalidStateError",
    )]);
}
