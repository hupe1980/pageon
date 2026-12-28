//! Nodes that move between a page and its frames of the same origin (spec 189).

mod common;

use common::{html, site};
use pageon::{Budget, Dump, LoadOptions, Replay, Session};

const SAY: &str = "<!doctype html><pre id=o></pre><iframe id=f></iframe><script>
  const o = document.getElementById('o'), say = s => o.append(s + ' ');
  const tries = f => { try { return f(); } catch (e) { return e.name; } };
  const w = f.contentWindow, d = w.document;</script>";

fn view(exchanges: Vec<pageon_env::Exchange>) -> String {
    let start = exchanges[0].url.clone();
    let session = Session::new(Replay::new(site(exchanges)));
    let tab = session
        .open(&start, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let errors = tab.view(Dump::Errors, Budget::o200k(4000));
    assert!(errors.contains("no script errors"), "{errors}");
    let text = tab.view(Dump::Text, Budget::o200k(4000));
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn text(script: &str) -> String {
    view(vec![html(
        "https://a.test/",
        &format!("{SAY}<script>{script}</script>"),
    )])
}

#[test]
fn an_element_moves_into_a_frame_and_back() {
    let got = text(
        "const box = document.createElement('div'), input = document.createElement('input');
         box.id = 'box'; box.own = 'kept'; box.append('text', input); input.value = 'typed';
         let clicks = 0; box.addEventListener('click', () => clicks++); box.onclick = () => clicks++;
         const style = box.style, list = box.classList, data = box.dataset;
         document.body.append(box);
         say(d.body.appendChild(box) === box);
         say(box.ownerDocument === d); say(d.getElementById('box') === box); say(document.getElementById('box'));
         say(d.body.firstElementChild === box); say(box.own); say(input.value); say(input.ownerDocument === d);
         box.click(); say(clicks);
         style.color = 'red'; list.add('c'); data.k = 'v'; say(box.outerHTML.replaceAll(' ', '_'));
         say(style === box.style); say(box.isConnected); say(box instanceof HTMLElement); say(box instanceof w.HTMLElement);
         say(box.getRootNode() === d); say(getComputedStyle(box).color.replaceAll(' ', ''));
         document.body.append(box);
         say(box.ownerDocument === document); say(d.body.childNodes.length); box.click(); say(clicks); say(input.value);
         box.remove();",
    );
    assert_eq!(
        got,
        "true true true null true kept typed true 2 \
         <div_id=\"box\"_style=\"color:_red;\"_class=\"c\"_data-k=\"v\">text<input></div> \
         true true true false true rgb(255,0,0) true 0 4 typed"
    );
}

#[test]
fn what_a_page_puts_into_its_frame_works_there() {
    let got = text(
        "const s = document.createElement('script'); s.textContent = 'window.ran = document === parent.d';
         d.head.appendChild(s); say(w.ran);
         const css = document.createElement('style'); css.textContent = 'p { color: rgb(1, 2, 3) }'; d.head.append(css);
         const p = document.createElement('p'); d.body.prepend(p, 'and text');
         say(w.getComputedStyle(p).color.replaceAll(' ', '')); say(d.body.textContent.replace(' ', '_'));
         const part = document.createDocumentFragment(); part.append(document.createElement('i'), document.createElement('b'));
         p.replaceWith(part); say(d.body.innerHTML.replace(' ', '_')); say(part.childNodes.length);
         d.querySelector('b').insertAdjacentElement('afterend', document.createElement('u'));
         d.querySelector('i').before(document.createElement('s'));
         const r = d.createRange(); r.selectNodeContents(d.body); r.collapse(true); r.insertNode(document.createElement('q'));
         say([...d.body.children].map(e => e.localName));
         say(d.adoptNode(document.createElement('a')).ownerDocument === d);
         say(tries(() => d.adoptNode(document))); say(tries(() => d.body.append(document)));
         w.parent.d = d;"
            .replace("w.parent.d = d;", "")
            .replace("const s =", "window.d = d; const s =")
            .as_str(),
    );
    assert_eq!(
        got,
        "true rgb(1,2,3) and_text <i></i><b></b>and_text 0 q,s,i,b,u true NotSupportedError HierarchyRequestError"
    );
}

#[test]
fn custom_elements_and_shadow_trees_move() {
    let got = text(
        "class Card extends HTMLElement {
           static observedAttributes = ['t'];
           constructor() { super(); this.attachShadow({mode: 'open'}).innerHTML = '<style>b { width: 9px; display: block }</style><b><slot></slot></b>'; this.n = 1; }
           connectedCallback() { say('in:' + (this.ownerDocument === d ? 'frame' : 'page')); }
           disconnectedCallback() { say('out'); }
           adoptedCallback(a, b) { say('adopted:' + (a === document) + (b === d)); }
           attributeChangedCallback(n, o, v) { say(n + '=' + v); }
         }
         customElements.define('x-card', Card);
         const c = document.createElement('x-card'); c.textContent = 'shown'; document.body.append(c);
         d.body.append(c);
         say(c.n); say(c.shadowRoot.ownerDocument === d); say(c.shadowRoot.host === c); say(c.shadowRoot.querySelector('b').offsetWidth);
         c.setAttribute('t', 1);
         say(w.customElements.get('x-card')); say(d.createElement('x-card') instanceof Card);
         c.remove();",
    );
    assert_eq!(
        got,
        "in:page out adopted:truetrue in:frame 1 true true 9 t=1 undefined false out"
    );
}

#[test]
fn a_page_asks_about_nodes_of_its_frame() {
    let got = text(
        "d.body.innerHTML = '<p id=p style=\"display: flex\">one</p><p>two</p>'; const p = d.getElementById('p');
         say(getComputedStyle(p).display);
         say(document.evaluate('//p', d, null, 7, null).snapshotLength);
         say(document.evaluate('string(//p[2])', d, null, 2, null).stringValue);
         const walker = document.createTreeWalker(d.body, NodeFilter.SHOW_ELEMENT); say(walker.nextNode() === p);
         say(document.contains(p)); say(document.body.compareDocumentPosition(p) & 1);
         say(document.isSameNode(d)); say(p.isEqualNode(document.importNode(p, true)));
         say(document.importNode(p, true).isEqualNode(p));
         say(Node.prototype.contains.call(d.body, p)); say(Element.prototype.getAttribute.call(p, 'id'));
         say(Object.getOwnPropertyDescriptor(Node.prototype, 'textContent').get.call(p));
         let heard = ''; p.addEventListener('ping', e => { heard = e.target === p; e.preventDefault(); });
         const e = new CustomEvent('ping', {bubbles: true, cancelable: true, detail: {x: 7}});
         say(p.dispatchEvent(e)); say(heard); say(e.defaultPrevented); say(e.detail.x); say(e.target === p); say(e instanceof CustomEvent);
         say(tries(() => p.appendChild(d)));
         try { p.appendChild(d) } catch (e) { say(e instanceof w.DOMException) }",
    );
    assert_eq!(
        got,
        "flex 2 two true false 1 false true true true p one false true true 7 true true HierarchyRequestError true"
    );
}

#[test]
fn observers_of_the_page_watch_its_frame() {
    let got = text(
        "(async () => {
         const next = () => new Promise(r => setTimeout(r, 50));
         const p = d.createElement('p'); p.textContent = 'x'; d.body.append(p);
         const seen = new MutationObserver((records, me) => say('mutation:' + (records[0].target === d.body) + (me === seen) + records.length));
         seen.observe(d.body, {childList: true});
         seen.observe(document.body, {childList: true});
         const moved = d.createElement('i'); d.body.append(moved); await next();
         seen.disconnect(); d.body.append('more'); await next();
         seen.observe(d.body, {childList: true}); document.body.append(moved);
         const [r] = seen.takeRecords(); say(r.removedNodes[0] === moved); moved.remove(); seen.disconnect();
         const size = new ResizeObserver(es => say('size:' + (es[0].target === p) + (es[0].contentRect.width > 0))); size.observe(p);
         const near = new IntersectionObserver((es, me) => say('seen:' + es[0].isIntersecting + (me === near))); near.observe(p);
         await next(); size.unobserve(p); near.disconnect(); p.style.width = '10px'; await next(); say('end');
         })();",
    );
    assert!(
        got.contains("mutation:truetrue1 true "),
        "one record, none after disconnect: {got}"
    );
    assert!(
        got.contains("size:truetrue") && got.contains("seen:truetrue"),
        "{got}"
    );
    assert!(got.ends_with("end"), "{got}");
}

/// [SR-002]: moving is no way to grow without end, and a node can go anywhere in between.
#[test]
fn moving_for_long_and_while_listeners_run() {
    let got = text(
        "const n = document.createElement('div'); n.append('x');
         for (let i = 0; i < 20000; i++) (i % 2 ? document : d).body.append(n);
         say(n.ownerDocument === document); say(n.textContent);
         n.addEventListener('go', e => { d.body.append(n); say(e.currentTarget === n); });
         n.dispatchEvent(new Event('go')); say(n.ownerDocument === d);
         f.remove(); say(tries(() => n.textContent)); document.body.append(n); say(n.textContent);",
    );
    assert!(
        got.starts_with("true x true true x ") && got.contains(" x x"),
        "{got}"
    );
}

/// [SR-001]
#[test]
fn nodes_of_another_origin_stay_out_of_reach() {
    let got = view(vec![
        html(
            "https://a.test/",
            "<!doctype html><pre id=o></pre><iframe id=f src=https://b.test/></iframe><script>
             addEventListener('load', () => {
               const say = s => o.append(s + ' '), tries = g => { try { return g(); } catch (e) { return e.name; } };
               const w = f.contentWindow, p = document.createElement('p');
               say(tries(() => w.document.body.append(p)));
               say(tries(() => Object.getOwnPropertyDescriptor(Window.prototype, 'document')?.get.call(w).body.append(p)));
               say(tries(() => document.adoptNode(w)));
               say(tries(() => getComputedStyle(w)));
             });</script>",
        ),
        html("https://b.test/", "<p>theirs"),
    ]);
    let own = got.split(" [").next().unwrap_or_default();
    assert_eq!(own, "SecurityError undefined TypeError TypeError");
}
