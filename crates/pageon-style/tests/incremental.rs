//! Styles brought up to date from the document's change log equal a fresh styling, after
//! random changes to every geometry fixture.

use pageon_dom::{Dom, Edge, NodeData, NodeId, ParseOptions, Pointed, parse_document};
use pageon_style::Styler;

const PROPERTIES: &[&str] = &[
    "display",
    "color",
    "font-weight",
    "visibility",
    "position",
    "background-color",
    "opacity",
    "float",
    "text-align",
    "z-index",
    "width",
    "height",
    "margin-left",
    "border-top-width",
];

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) as usize) % n.max(1)
    }
}

fn elements(dom: &Dom) -> Vec<NodeId> {
    let roots: Vec<NodeId> = std::iter::once(dom.root())
        .chain(dom.shadow_hosts().map(|(_, r)| r))
        .collect();
    roots
        .into_iter()
        .flat_map(|r| dom.traverse(r).collect::<Vec<_>>())
        .filter_map(|e| match e {
            Edge::Enter(id) => {
                matches!(dom.get(id).map(|n| &n.data), Some(NodeData::Element { .. })).then_some(id)
            }
            Edge::Leave(_) => None,
        })
        .collect()
}

fn sheets(dom: &Dom) -> Vec<String> {
    elements(dom)
        .into_iter()
        .filter(|&id| dom.get(id).is_some_and(|n| n.is_html("style")))
        .map(|id| {
            dom.children(id)
                .filter_map(|c| match dom.get(c).map(|n| &n.data) {
                    Some(NodeData::Text(t)) => Some(t.clone()),
                    _ => None,
                })
                .collect()
        })
        .collect()
}

/// Sheets a page adds, edits, moves and removes while it runs: rules Stylo's stylesheet
/// invalidation indexes, and ones it gives up on (`:has()`, layer order, `@keyframes`).
const POOL: &[&str] = &[
    "* { z-index: 2 }",
    "div:has(> span) { color: rgb(1, 2, 3) }",
    "@layer base { .a { font-weight: 700 } } @layer top { .a { font-weight: 100 } }",
    "@layer top, base;",
    "@media (min-width: 600px) { li { text-align: center } }",
    ":root { --c: rgb(9, 9, 9) } p { color: var(--c) }",
    "@keyframes spin { to { opacity: .2 } } .a { animation-name: spin }",
    "@keyframes in { from { opacity: 0; color: rgb(5, 5, 5) } } .a { animation: in 1s } b { animation: in 1s both reverse }",
    "@keyframes to { 40% { z-index: 3 } to { opacity: .4; color: var(--c, inherit); z-index: 6 } } .a, li { animation: to 1s forwards }",
    "@keyframes spin { from { opacity: .1 } to { opacity: .9; float: right } } span { animation: spin 1s infinite, to 2s 1s both } p { animation: spin 1s paused }",
    "* { transition: all .2s } .a { opacity: .35; background-color: rgb(1, 1, 9) }",
    "p { transition: color 1s, opacity 2s 1s } .a p, p.a { animation: in 1s 2 alternate forwards; opacity: .5 }",
    "@font-face { font-family: X; src: url(x.woff) } body { visibility: hidden }",
    ".a + * { float: right }",
    "#main { background-color: red } li:first-child { display: none }",
    ".a:has(span) b { opacity: .3 } :has(> #x) + * { text-align: right }",
    "body:has(input:checked) li { color: rgb(7, 7, 7) } ul:has(:not(li)) { float: left }",
    "*:has(+ .a) { z-index: 4 } *:has(~ #main) { font-weight: 200 }",
    "div:has(> .a + *) { visibility: hidden } :has(p:empty) > * { opacity: .7 }",
    "ul:has(> :last-child:not(.a)) { background-color: blue } :not(:has(*)) { z-index: 5 }",
    "div:has(:is(.a b, #x > *)) { text-align: center } body:has([popover]:popover-open) p { float: left }",
    "body:has([open]) .a i { z-index: 21 } html:has(.a:not(.b)) ul > li { opacity: .75 }",
    ".a:has(b) ~ div .b { font-weight: 600 } :is(.a:has(i), #main) > p { text-align: right }",
    "div:not(:has(.a)) li { visibility: hidden } .b .a:has(:hover) + * span { z-index: 22 }",
    "body:has(.a) { color: rgb(1, 1, 9) } body:has(#x) *::before { content: 'h' }",
    "li:nth-child(1 of .a) { color: rgb(8, 8, 8) } :nth-child(odd of :has(b)) { opacity: .6 }",
    ":nth-last-child(2 of .a, #main) { visibility: hidden } :has(> [style]) { z-index: 9 }",
    "li:hover > * { color: rgb(1, 1, 1) } :hover + * { float: left } :active { opacity: .1 }",
    ":focus-within { background-color: green } :focus ~ * { z-index: 11 } div:has(:hover) { opacity: .2 }",
    ":target { color: rgb(2, 2, 2) } :lang(de) { text-align: right } :not(:lang(de)) > b { z-index: 12 }",
    ":disabled { opacity: .3 } :enabled + * { color: rgb(3, 3, 3) } fieldset:disabled label { float: right }",
    "form:invalid { background-color: red } :valid { z-index: 13 } :required { font-weight: 800 } :optional { float: left }",
    ":indeterminate + label { color: rgb(4, 4, 4) } :checked ~ p { visibility: hidden } :default { z-index: 14 }",
    ":read-write { color: rgb(6, 6, 6) } p:read-only { opacity: .8 } :placeholder-shown { float: right } details[open]:open { z-index: 15 }",
    ":in-range { opacity: .9 } :out-of-range { opacity: .4 } :nth-child(1 of :hover) { font-weight: 900 }",
    "div, ul, .a { container-type: inline-size } @container (min-width: 500px) { * { z-index: 31 } p { display: none } }",
    "section, li { container: c / size } @container c (min-height: 60px) { * { width: 10px } div { container-type: size } }",
    "@container (width < 400px) { .a, li { color: rgb(9, 9, 9) } *::before { content: 'x' } }",
];

/// What a sheet can grow by: rules, and text that changes how the end of the sheet before it
/// parses (an unclosed block or comment, a string, a namespace), so that it must not be parsed
/// on its own.
const TAILS: &[&str] = &[
    " .a { color: rgb(5, 6, 7) }",
    " @keyframes grow { to { opacity: .5 } } li { animation-name: grow }",
    " @layer base { li { font-weight: 300 } }",
    " p:has(+ div) { display: none }",
    " *:has(.a > *) ~ * { color: rgb(4, 4, 4) }",
    " #main { visibility: hidden",
    " /* unclosed",
    " } li { float: left }",
    " div::after { content: '{' } div { z-index: 7 }",
    " @import url(x.css); li { color: red }",
];

/// Changes the sheets beside the document's own; what changed.
fn edit_sheets(extra: &mut Vec<String>, rng: &mut Rng) -> String {
    let pick = POOL[rng.below(POOL.len())].to_string();
    match (rng.below(5), extra.len()) {
        (0, _) | (_, 0) => {
            let at = rng.below(extra.len() + 1);
            extra.insert(at, pick);
            format!("sheet added at {at}")
        }
        (4, n) => {
            let at = rng.below(n);
            let tail = TAILS[rng.below(TAILS.len())];
            extra[at].push_str(tail);
            format!("sheet {at} grew by {tail:?}")
        }
        (1, n) => {
            let at = rng.below(n);
            extra.remove(at);
            format!("sheet {at} removed")
        }
        (2, n) => {
            let at = rng.below(n);
            extra[at] = pick;
            format!("sheet {at} edited")
        }
        (_, n) => {
            let (a, b) = (rng.below(n), rng.below(n));
            extra.swap(a, b);
            format!("sheets {a} and {b} swapped")
        }
    }
}

fn mutate(dom: &mut Dom, rng: &mut Rng, classes: &[String]) -> String {
    let skip = ["html", "head", "body", "style"];
    let els: Vec<NodeId> = elements(dom)
        .into_iter()
        .filter(|&id| {
            !skip
                .iter()
                .any(|t| dom.get(id).is_some_and(|n| n.is_html(t)))
        })
        .collect();
    if els.is_empty() {
        return String::new();
    }
    let el = els[rng.below(els.len())];
    let kind = rng.below(15);
    match kind {
        9..=11 => {
            let how = [
                Pointed::Hover,
                Pointed::Focus,
                Pointed::Target,
                Pointed::Press,
            ];
            let to = (rng.below(5) > 0).then_some(el);
            dom.point(how[rng.below(4)], to);
        }
        12 => {
            let names = [
                "disabled",
                "required",
                "open",
                "readonly",
                "checked",
                "lang",
                "contenteditable",
                "placeholder",
                "min",
                "hidden",
                "width",
                "height",
                "align",
                "bgcolor",
                "border",
                "hspace",
                "type",
            ];
            let name = names[rng.below(names.len())];
            let value = match name {
                "lang" => "de-AT",
                "width" | "height" | "border" | "hspace" => "7",
                "align" => "right",
                "bgcolor" => "#f00",
                "type" => "image",
                _ => "",
            };
            if dom.get(el).is_some_and(|n| n.attr(name).is_some()) {
                let _ = dom.remove_attr(el, name);
            } else {
                let _ = dom.set_attr(el, name, value);
            }
        }
        13 => dom.control_mut(el).indeterminate = rng.below(2) == 0,
        14 => dom.control_mut(el).value = Some(["", "x", "7"][rng.below(3)].into()),
        0 => {
            let c = classes
                .get(rng.below(classes.len()))
                .cloned()
                .unwrap_or_default();
            let _ = dom.set_attr(el, "class", &c);
        }
        1 => {
            let v = [
                "display:none",
                "color:red",
                "font-weight:700",
                "position:absolute",
                "opacity:.5",
            ];
            let _ = dom.set_attr(el, "style", v[rng.below(v.len())]);
        }
        2 => {
            let _ = dom.remove_attr(el, "class");
            let _ = dom.remove_attr(el, "style");
        }
        3 => {
            let _ = dom.set_attr(el, "id", ["main", "x", "hero"][rng.below(3)]);
        }
        4 => {
            let _ = dom.remove(el);
        }
        5 => {
            let to = els[rng.below(els.len())];
            if !std::iter::successors(Some(to), |&n| dom.parent(n)).any(|n| n == el) {
                let _ = dom.detach(el);
                let _ = dom.append(to, el);
            }
        }
        6 => {
            if let Some(p) = dom.parent(el)
                && let Some(first) = dom.children(p).next()
                && first != el
            {
                let _ = dom.detach(el);
                let _ = dom.insert_before(p, el, first);
            }
        }
        7 => {
            dom.control_mut(el).checked = Some(rng.below(2) == 0);
        }
        _ => {
            let open = dom.popover_open(el);
            dom.set_popover_open(el, !open);
        }
    }
    format!("change {kind}")
}

#[test]
fn styles_from_the_change_log_equal_a_fresh_styling() {
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../pageon-layout/tests/geometry");
    let mut pages: Vec<_> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{e}"))
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "html"))
        .collect();
    pages.sort();
    let extra = "<style>li:first-child{color:red} li+li{font-weight:700} input:checked+label{color:blue} \
        p:empty{display:none} li:last-child{text-align:right} li~p{z-index:3} li+li b{float:left} \
        div:first-child>span{visibility:hidden} *+*{position:relative} .a{color:green} #main{opacity:.5} [popover]:popover-open{display:block}</style>\
        <ul><li>a<li>b<li>c</ul><input type=checkbox><label>x</label><p></p><div class=a popover>p</div>";
    let mut sources: Vec<(String, String)> = pages
        .iter()
        .map(|p| {
            let name = p
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            (
                name,
                std::fs::read_to_string(p).unwrap_or_else(|e| panic!("{e}")),
            )
        })
        .collect();
    sources.push(("selectors".into(), extra.into()));
    sources.push((
        "form".into(),
        "<style>:focus{z-index:21} a:hover{color:red}</style><form id=x><fieldset><legend><input></legend>\
         <input required><label>r</label><input type=number min=1 max=5 value=3><label>n</label>\
         <input type=radio name=g><label>g</label><input type=radio name=g checked><label>h</label></fieldset>\
         <input type=checkbox><label>c</label><select><optgroup><option>1<option>2</optgroup></select>\
         <textarea placeholder=t></textarea><button>go</button><details><summary>s</summary><p>d</p></details></form>\
         <ul lang=de><li><a href=a>a</a><ul><li><b>deep</b></ul><li><p contenteditable>e<b>f</b></p></ul>".into(),
    ));
    sources.push((
        "shadow".into(),
        "<style>my-card{--c:green} my-card::part(t){font-weight:700}</style>\
         <my-card class=a><template shadowrootmode=open><style>:host{display:block} \
         ::slotted(p){color:red} :host(:has(.a)){z-index:6} i:has(+ *){opacity:.4} b:has(*){color:blue} .x{color:var(--c)} b{float:left}</style><b class=x part=t>s</b>\
         <slot></slot><i>in</i></template><p>slotted</p><span slot=none>lost</span></my-card>"
            .into(),
    ));
    // `:has()` in sheets of the document, of a host and of a host in it, about the same elements.
    sources.push((
        "shadows".into(),
        "<style>my-app:has(.a) i{z-index:3} div:has(#x) p{opacity:.5}</style>\
         <div><my-app><template shadowrootmode=open><style>:host(:has(.a)) b{color:red} \
         ::slotted(:has(b)){z-index:7} :has(.b) ~ u{float:left}</style><b>1</b><s class=b>2</s><u>3</u>\
         <my-in><template shadowrootmode=open><style>::slotted(:has(i)){font-weight:700} \
         :host(:has(.b)) em{opacity:.2}</style><em>4</em><slot></slot></template><slot></slot></my-in></template>\
         <p class=a>5<b>6</b></p><div class=b>7<i>8</i></div></my-app><p id=x>9<i>10</i></p></div>"
            .into(),
    ));
    // Two seeds: the second once found slot fallback content left styled. More of them:
    // `PAGEON_SEEDS=150 cargo test -p pageon-style --test incremental`.
    let more = std::env::var("PAGEON_SEEDS")
        .ok()
        .and_then(|n| n.parse().ok());
    let runs: Vec<(String, String, u64)> = sources
        .into_iter()
        .flat_map(|(p, h)| {
            let seeds = [7, 29].into_iter().chain(100..100 + more.unwrap_or(0));
            seeds.map(move |s| (p.clone(), h.clone(), s))
        })
        .collect();
    for (page, html, seed) in runs {
        let mut dom = parse_document(&html, ParseOptions::default());
        let css = sheets(&dom);
        let css: Vec<&str> = css.iter().map(String::as_str).collect();
        let classes: Vec<String> = elements(&dom)
            .into_iter()
            .filter_map(|id| {
                dom.get(id)
                    .and_then(|n| n.attr("class"))
                    .map(str::to_string)
            })
            .chain(["a".into()])
            .collect();
        let mut kept = Styler::new(1280.0, 720.0, "about:blank");
        kept.set_sheets(
            &css.iter()
                .map(|s| (pageon_style::text_hash(s), *s, ""))
                .collect::<Vec<_>>(),
        );
        let first = dom.take_style_changes();
        kept.sync(&dom, &first, pageon_style::Page::default());
        let mut rng = Rng(page.len() as u64 + seed);
        let mut extra: Vec<String> = Vec::new();
        for step in 0..40 {
            // Now and then only the sheets change, or nothing.
            let mut what = String::new();
            // Changes come in batches: one selector can lose two of its parts at once.
            for _ in 0..rng.below(5) {
                what = format!("{what}, {}", mutate(&mut dom, &mut rng, &classes));
            }
            // Half the steps also change sheets: some before the document's, some after.
            if rng.below(2) == 0 {
                what = format!("{what}, {}", edit_sheets(&mut extra, &mut rng));
            }
            let half = extra.len() / 2;
            let all: Vec<(u64, &str, &str)> = extra[..half]
                .iter()
                .map(String::as_str)
                .chain(css.iter().copied())
                .chain(extra[half..].iter().map(String::as_str))
                .map(|s| (pageon_style::text_hash(s), s, ""))
                .collect();
            kept.set_sheets(&all);
            let changes = dom.take_style_changes();
            kept.sync(&dom, &changes, pageon_style::Page::default());
            let mut fresh = Styler::new(1280.0, 720.0, "about:blank");
            fresh.set_sheets(&all);
            fresh.restyle_all(&dom);
            // Containers of any size, another on each step, as if laid out.
            let size = |id: NodeId| {
                let n = id.index() as usize * 7 + step;
                (!n.is_multiple_of(5)).then_some(((n % 11) as f32 * 100.0, (n % 3) as f32 * 50.0))
            };
            for styler in [&mut kept, &mut fresh] {
                // Hidden elements ask for containers too, when their styles are read.
                loop {
                    for id in elements(&dom) {
                        let _ = styler.computed(&dom, id);
                    }
                    if styler.resize_containers(&dom, size).is_none() {
                        break;
                    }
                }
            }
            for id in elements(&dom) {
                for p in PROPERTIES {
                    let a = fresh.value(&dom, id, p);
                    let b = kept.value(&dom, id, p);
                    assert_eq!(
                        a,
                        b,
                        "{page} step {step} ({what}): {p} of {id:?} <{}>",
                        dom.get(id).and_then(|n| n.local_name()).unwrap_or_default()
                    );
                }
            }
        }
    }
}

/// An element moved among its siblings is matched again: others stand after it.
#[test]
fn a_moved_element_is_an_anchor_too() {
    let mut dom = parse_document(
        "<style>b:has(~ i) { z-index: 1 } b:has(+ i) { opacity: .5 }</style><p><i></i><b></b></p>",
        ParseOptions::default(),
    );
    let find = |dom: &Dom, tag: &str| {
        elements(dom)
            .into_iter()
            .find(|&e| dom.get(e).and_then(|n| n.local_name()) == Some(tag))
            .unwrap_or_else(|| panic!("{tag}"))
    };
    let (p, i, b) = (find(&dom, "p"), find(&dom, "i"), find(&dom, "b"));
    let mut styler = Styler::new(800.0, 600.0, "about:blank");
    let texts = sheets(&dom);
    styler.set_sheets(
        &texts
            .iter()
            .map(|s| (pageon_style::text_hash(s), s.as_str(), ""))
            .collect::<Vec<_>>(),
    );
    let first = dom.take_style_changes();
    styler.sync(&dom, &first, pageon_style::Page::default());
    assert_eq!(styler.value(&dom, b, "z-index").as_deref(), Some("auto"));
    let _ = dom.detach(b);
    let _ = dom.insert_before(p, b, i);
    let changes = dom.take_style_changes();
    styler.sync(&dom, &changes, pageon_style::Page::default());
    assert_eq!(styler.value(&dom, b, "z-index").as_deref(), Some("1"));
    assert_eq!(styler.value(&dom, b, "opacity").as_deref(), Some("0.5"));
}

fn styled(dom: &mut Dom) -> Styler {
    let mut styler = Styler::new(800.0, 600.0, "about:blank");
    let texts = sheets(dom);
    styler.set_sheets(
        &texts
            .iter()
            .map(|s| (pageon_style::text_hash(s), s.as_str(), ""))
            .collect::<Vec<_>>(),
    );
    let first = dom.take_style_changes();
    styler.sync(dom, &first, pageon_style::Page::default());
    styler
}

#[test]
fn a_changed_attribute_that_attr_reads_is_a_change_of_style() {
    let mut dom = parse_document(
        "<style>b::before { content: attr(data-n) }</style><b data-n=1></b>",
        ParseOptions::default(),
    );
    let b = elements(&dom)
        .into_iter()
        .find(|&e| dom.get(e).is_some_and(|n| n.is_html("b")))
        .unwrap_or_else(|| panic!("b"));
    let mut styler = styled(&mut dom);
    let content = |s: &Styler, dom: &Dom| {
        s.pseudo_value(dom, b, pageon_style::Pseudo::Before, "content")
            .unwrap_or_default()
    };
    assert_eq!(content(&styler, &dom), "\"1\"");
    let _ = dom.set_attr(b, "data-n", "2");
    let changes = dom.take_style_changes();
    styler.sync(&dom, &changes, pageon_style::Page::default());
    assert_eq!(content(&styler, &dom), "\"2\"");
}

/// Took 46 seconds optimised when each inserted element was looked up in a list.
#[test]
#[allow(clippy::disallowed_methods)] // the time shows that no list is searched
fn thousands_of_elements_put_between_siblings_restyle_in_time() {
    let mut dom = parse_document(
        &format!(
            "<style>p+p {{ color: red }}</style><div>{}",
            "<p></p>".repeat(8000)
        ),
        ParseOptions::default(),
    );
    let mut styler = styled(&mut dom);
    let old: Vec<NodeId> = elements(&dom)
        .into_iter()
        .filter(|&e| dom.get(e).is_some_and(|n| n.is_html("p")))
        .collect();
    let paragraph = dom.get(old[0]).map(|n| n.data.clone());
    for &p in old.iter().step_by(2) {
        let new = dom.create(paragraph.clone().unwrap_or(NodeData::Document));
        if let Some(parent) = dom.parent(p) {
            let _ = dom.insert_before(parent, new, p);
        }
    }
    let started = std::time::Instant::now();
    let changes = dom.take_style_changes();
    styler.sync(&dom, &changes, pageon_style::Page::default());
    let first = styler.value(&dom, old[0], "color");
    assert_eq!(first.as_deref(), Some("rgb(255, 0, 0)"));
    assert!(started.elapsed().as_secs() < 30, "{:?}", started.elapsed());
}

/// A restyle reports the elements it gave new styles, and whether layout can differ; what
/// it reported once is not reported again.
#[test]
fn a_restyle_reports_what_it_changed_once() {
    let mut dom = parse_document(
        r#"<style>.wide { width: 50px } .red { color: red }</style>
        <div id="a">a</div><div id="b">b</div><div id="c">c</div>"#,
        ParseOptions::default(),
    );
    let find = |dom: &Dom, name: &str| {
        elements(dom)
            .into_iter()
            .find(|&e| dom.get(e).and_then(|n| n.attr("id")) == Some(name))
            .unwrap_or_else(|| panic!("#{name}"))
    };
    let (a, b, c) = (find(&dom, "a"), find(&dom, "b"), find(&dom, "c"));
    let mut styler = Styler::new(800.0, 600.0, "about:blank");
    let texts = sheets(&dom);
    styler.set_sheets(
        &texts
            .iter()
            .map(|s| (pageon_style::text_hash(s), s.as_str(), ""))
            .collect::<Vec<_>>(),
    );
    let first = dom.take_style_changes();
    let all = styler.sync(&dom, &first, pageon_style::Page::default());
    assert!(all.changed.iter().all(|c| c.layout), "first styles: layout");
    let _ = dom.set_attr(a, "class", "red");
    let _ = dom.set_attr(b, "class", "wide");
    let changes = dom.take_style_changes();
    let r = styler.sync(&dom, &changes, pageon_style::Page::default());
    let of = |e| r.changed.iter().find(|x| x.element == e).copied();
    assert_eq!(of(a).map(|x| x.layout), Some(false), "{:?}", r.changed);
    assert_eq!(of(b).map(|x| x.layout), Some(true), "{:?}", r.changed);
    assert_eq!(of(c), None, "{:?}", r.changed);
    // Nothing changed since: nothing is reported (the damage was cleared).
    let _ = dom.set_attr(c, "data-x", "1");
    let changes = dom.take_style_changes();
    let r = styler.sync(&dom, &changes, pageon_style::Page::default());
    assert!(r.changed.iter().all(|x| x.element == c), "{:?}", r.changed);
}

/// A child added under a parent whose children match sibling and edge selectors restyles the
/// elements beside it, not the parent's subtree (a script measuring text appends a probe to
/// `<body>` and removes it again, thousands of times on some pages).
#[test]
fn a_new_child_restyles_its_neighbours_not_the_parent() {
    let rows: String = (0..300)
        .map(|i| format!("<div class=row><span>{i}</span><b>x</b></div>"))
        .collect();
    let mut dom = parse_document(
        &format!(
            "<style>.row:last-child{{color:red}} .row+.row{{font-weight:700}} \
             .row:first-child{{opacity:.5}}</style><main>{rows}</main><p><i class=row id=probe>p</i></p>"
        ),
        ParseOptions::default(),
    );
    let mut styler = Styler::new(800.0, 600.0, "about:blank");
    let texts = sheets(&dom);
    styler.set_sheets(
        &texts
            .iter()
            .map(|s| (pageon_style::text_hash(s), s.as_str(), ""))
            .collect::<Vec<_>>(),
    );
    let first = dom.take_style_changes();
    styler.sync(&dom, &first, pageon_style::Page::default());
    let find = |dom: &Dom, tag: &str| {
        elements(dom)
            .into_iter()
            .find(|&e| dom.get(e).is_some_and(|n| n.is_html(tag)))
            .unwrap()
    };
    let (main, p, probe) = (find(&dom, "main"), find(&dom, "p"), find(&dom, "i"));
    let last = dom.children(main).last().unwrap();
    let _ = dom.append(main, probe);
    let changes = dom.take_style_changes();
    let r = styler.sync(&dom, &changes, pageon_style::Page::default());
    assert!(r.styled <= 8, "restyled {} elements", r.styled);
    assert_eq!(
        styler.value(&dom, last, "color").as_deref(),
        Some("rgb(0, 0, 0)")
    );
    assert_eq!(
        styler.value(&dom, probe, "color").as_deref(),
        Some("rgb(255, 0, 0)")
    );
    let _ = dom.append(p, probe);
    let changes = dom.take_style_changes();
    let r = styler.sync(&dom, &changes, pageon_style::Page::default());
    assert!(r.styled <= 8, "restyled {} elements", r.styled);
    assert_eq!(
        styler.value(&dom, last, "color").as_deref(),
        Some("rgb(255, 0, 0)")
    );
}

/// A sheet that grew at its end styles as the whole sheet would: rules appended after a
/// complete rule are styled on their own (only what they reach is restyled); text that
/// continues an unclosed block, comment or string is not split off.
#[test]
fn a_grown_sheet_styles_as_one_sheet() {
    let html = "<ul><li id=only>a</li><li>b</li><li>c</li></ul><p>p</p><div>d</div>";
    let cases = [
        ("li { color: red }", " #only { float: left }"),
        ("#main { visibility: hidden", " } li { float: left }"),
        ("li { color: red } /* note", " */ li { float: left }"),
        ("div::after { content: '", "' } li { float: left }"),
        ("li { color: red }", " @layer x { li { float: left } }"),
    ];
    for (base, tail) in cases {
        let mut dom = parse_document(html, ParseOptions::default());
        let grown = format!("{base}{tail}");
        let mut kept = Styler::new(1280.0, 720.0, "about:blank");
        kept.set_sheets(&[(pageon_style::text_hash(base), base, "")]);
        let first = dom.take_style_changes();
        kept.sync(&dom, &first, pageon_style::Page::default());
        kept.set_sheets(&[(pageon_style::text_hash(&grown), &grown, "")]);
        let r = kept.sync(&dom, &[], pageon_style::Page::default());
        let mut fresh = Styler::new(1280.0, 720.0, "about:blank");
        fresh.set_sheets(&[(pageon_style::text_hash(&grown), &grown, "")]);
        fresh.restyle_all(&dom);
        for id in elements(&dom) {
            for p in PROPERTIES {
                assert_eq!(
                    fresh.value(&dom, id, p),
                    kept.value(&dom, id, p),
                    "{base:?} + {tail:?}: {p} of {id:?}"
                );
            }
        }
        if tail == " #only { float: left }" {
            assert!(r.full.is_none() && r.changed.len() == 1, "{r:?}");
        }
    }
}

/// Under a `:has()` rule, a change its argument mentions restyles the anchors above it, and
/// any other change restyles none of them.
#[test]
fn only_changes_an_argument_mentions_restyle_anchors() {
    let rows: String = (0..300)
        .map(|i| format!("<div class=row><span>{i}</span><b>x</b></div>"))
        .collect();
    let mut dom = parse_document(
        &format!(
            "<style>main:has(.on) .row{{color:red}} .row:has(> .on){{opacity:.5}}</style>\
             <main>{rows}</main>"
        ),
        ParseOptions::default(),
    );
    let mut styler = Styler::new(800.0, 600.0, "about:blank");
    let texts = sheets(&dom);
    styler.set_sheets(
        &texts
            .iter()
            .map(|s| (pageon_style::text_hash(s), s.as_str(), ""))
            .collect::<Vec<_>>(),
    );
    let mut sync = |dom: &mut Dom| {
        let changes = dom.take_style_changes();
        styler
            .sync(dom, &changes, pageon_style::Page::default())
            .styled
    };
    sync(&mut dom);
    let spans: Vec<NodeId> = elements(&dom)
        .into_iter()
        .filter(|&e| dom.get(e).is_some_and(|n| n.is_html("span")))
        .collect();
    // Not mentioned: a class, an attribute, an element that comes and goes.
    let _ = dom.set_attr(spans[7], "class", "off");
    assert!(sync(&mut dom) <= 8);
    let _ = dom.set_attr(spans[7], "data-x", "1");
    assert!(sync(&mut dom) <= 8);
    let (row, before) = (dom.parent(spans[7]).unwrap(), dom.parent(spans[8]).unwrap());
    let _ = dom.append(before, spans[7]);
    assert!(sync(&mut dom) <= 8);
    let _ = dom.append(row, spans[7]);
    assert!(sync(&mut dom) <= 8);
    // Mentioned: the main element's rows, once for any number of changes.
    for &s in &spans[..100] {
        let _ = dom.set_attr(s, "class", "on");
    }
    let n = sync(&mut dom);
    assert!((300..=910).contains(&n), "restyled {n} elements");
}

/// `html:has(…) .page` restyles the page's part it names, not the whole document; and when a
/// selector loses two of its parts at once, what it matched is still found.
#[test]
fn an_anchor_restyles_what_its_selector_names() {
    let rows = "<div class=row><b>x</b></div>".repeat(300);
    let css = "html:has(.menu[open]) .page { z-index: 1 } .x .a:has(.b) .c { z-index: 2 } \
               .y ~ .d:has(.b) + .e .c { z-index: 3 }";
    let build = |css: &str| {
        let mut s = Styler::new(800.0, 600.0, "about:blank");
        s.set_sheets(&[(pageon_style::text_hash(css), css, "")]);
        s
    };
    let html = format!(
        "<div class=menu></div><div class=page><div>{rows}</div></div><div class=x><div class=a><i class=b></i><p class=c></p></div></div>\
         <div class=y></div><div class=d><i class=b></i></div><div class=e><p class=c></p></div>"
    );
    let find = |dom: &Dom, class: &str| -> Vec<NodeId> {
        let has = |&e: &NodeId| dom.get(e).is_some_and(|n| n.attr("class") == Some(class));
        elements(dom).into_iter().filter(has).collect()
    };
    let mut dom = parse_document(&html, ParseOptions::default());
    let mut styler = build(css);
    let first = dom.take_style_changes();
    styler.sync(&dom, &first, pageon_style::Page::default());
    let (menu, page) = (find(&dom, "menu")[0], find(&dom, "page")[0]);
    for (open, z) in [(true, "1"), (false, "auto")] {
        if open {
            let _ = dom.set_attr(menu, "open", "");
        } else {
            let _ = dom.remove_attr(menu, "open");
        }
        let changes = dom.take_style_changes();
        let n = styler
            .sync(&dom, &changes, pageon_style::Page::default())
            .styled;
        assert!(n < 10, "restyled {n} elements");
        assert_eq!(styler.value(&dom, page, "z-index").as_deref(), Some(z));
    }
    // Each pair of parts goes in one batch.
    for (one, argument) in [("a", 0), ("x", 0), ("d", 1), ("y", 1)] {
        let mut dom = parse_document(&html, ParseOptions::default());
        let mut styler = build(css);
        let first = dom.take_style_changes();
        styler.sync(&dom, &first, pageon_style::Page::default());
        let (c, b) = (find(&dom, "c")[argument], find(&dom, "b")[argument]);
        assert_ne!(styler.value(&dom, c, "z-index").as_deref(), Some("auto"));
        let _ = dom.remove_attr(find(&dom, one)[0], "class");
        let _ = dom.remove_attr(b, "class");
        let changes = dom.take_style_changes();
        styler.sync(&dom, &changes, pageon_style::Page::default());
        assert_eq!(
            styler.value(&dom, c, "z-index").as_deref(),
            Some("auto"),
            ".{one} and its argument"
        );
    }
}

/// A state restyles what a sheet's selectors read of it, and nothing when none does.
#[test]
fn a_state_no_sheet_reads_restyles_nothing() {
    let rows = "<li><a href=x>x</a></li>".repeat(300);
    let mut dom = parse_document(&format!("<ul>{rows}</ul>"), ParseOptions::default());
    let links: Vec<NodeId> = elements(&dom)
        .into_iter()
        .filter(|&e| dom.get(e).is_some_and(|n| n.is_html("a")))
        .collect();
    let mut hover = |css: &str| {
        let mut styler = Styler::new(800.0, 600.0, "about:blank");
        styler.set_sheets(&[(pageon_style::text_hash(css), css, "")]);
        dom.point(Pointed::Hover, Some(links[0]));
        let changes = dom.take_style_changes();
        styler.sync(&dom, &changes, pageon_style::Page::default());
        dom.point(Pointed::Hover, Some(links[200]));
        let changes = dom.take_style_changes();
        styler
            .sync(&dom, &changes, pageon_style::Page::default())
            .changed
            .len()
    };
    assert_eq!(hover("a { color: red }"), 0);
    assert_eq!(hover("a:hover { color: red }"), 2);
}

/// `:active` and `:hover` follow the slots: without its slot, what is pressed is inside
/// nothing.
#[test]
fn a_slot_that_leaves_ends_what_is_pressed_through_it() {
    let mut dom = parse_document(
        "<style>:active { opacity: .5 }</style><my-app><template shadowrootmode=open>\
         <div><slot></slot></div></template><p>a</p></my-app>",
        ParseOptions::default(),
    );
    let find = |dom: &Dom, tag: &str| {
        elements(dom)
            .into_iter()
            .find(|&id| dom.get(id).is_some_and(|n| n.local_name() == Some(tag)))
            .unwrap_or_else(|| panic!("{tag}"))
    };
    let css = sheets(&dom).remove(0);
    let mut styler = Styler::new(1280.0, 720.0, "about:blank");
    styler.set_sheets(&[(1, &css, "")]);
    let (html, p, slot) = (find(&dom, "html"), find(&dom, "p"), find(&dom, "slot"));
    dom.point(Pointed::Press, Some(p));
    let changes = dom.take_style_changes();
    styler.sync(&dom, &changes, pageon_style::Page::default());
    assert_eq!(styler.value(&dom, html, "opacity").as_deref(), Some("0.5"));
    let _ = dom.remove(slot);
    let changes = dom.take_style_changes();
    styler.sync(&dom, &changes, pageon_style::Page::default());
    assert_eq!(styler.value(&dom, html, "opacity").as_deref(), Some("1"));
}

/// Each selector around a `:has()` is a walk through what is in its anchor: with many of them
/// the anchor's subtree is restyled instead, once.
#[test]
fn many_selectors_around_a_has_restyle_the_subtree_once() {
    let rows: String = (0..400)
        .map(|i| format!("<p class=r{}></p>", i % 200))
        .collect();
    for (rules, whole) in [(20, false), (200, true)] {
        let css: String = (0..rules)
            .map(|i| format!("html:has(.menu[open]) .r{i} {{ z-index: {i} }} "))
            .collect();
        let mut dom = parse_document(
            &format!("<div class=menu></div>{rows}"),
            ParseOptions::default(),
        );
        let mut styler = Styler::new(800.0, 600.0, "about:blank");
        styler.set_sheets(&[(1, &css, "")]);
        let first = dom.take_style_changes();
        styler.sync(&dom, &first, pageon_style::Page::default());
        let all = elements(&dom);
        let menu = |e: &&NodeId| {
            dom.get(**e)
                .is_some_and(|n| n.attr("class") == Some("menu"))
        };
        let menu = *all.iter().find(menu).unwrap_or_else(|| panic!("menu"));
        let _ = dom.set_attr(menu, "open", "");
        let changes = dom.take_style_changes();
        let n = styler
            .sync(&dom, &changes, pageon_style::Page::default())
            .styled;
        let want = if whole { 400..=all.len() } else { 40..=45 };
        assert!(want.contains(&n), "{rules} rules restyled {n} elements");
        for (i, &e) in all[all.len() - 400..].iter().enumerate() {
            let z = styler.value(&dom, e, "z-index");
            let want = (i % 200 < rules).then(|| (i % 200).to_string());
            assert_eq!(z.as_deref(), Some(want.as_deref().unwrap_or("auto")), "{i}");
        }
    }
}
