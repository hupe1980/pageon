//! A layout laid out again in its previous tree (updated in place) computes what a fresh layout
//! computes: every element's box and style, after random changes to real-shaped pages.

use pageon_dom::{Dom, Edge, NodeData, NodeId, ParseOptions, parse_document};
use pageon_layout::{Layout, LayoutOptions, Viewport};

/// A small deterministic generator (no dependency, same sequence on every run).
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

fn nodes(dom: &Dom, want: impl Fn(&NodeData) -> bool) -> Vec<NodeId> {
    dom.traverse(dom.root())
        .filter_map(|e| match e {
            Edge::Enter(id) => dom.get(id).filter(|n| want(&n.data)).map(|_| id),
            Edge::Leave(_) => None,
        })
        .collect()
}

fn elements(dom: &Dom) -> Vec<NodeId> {
    nodes(dom, |d| matches!(d, NodeData::Element { .. }))
}

fn is(dom: &Dom, id: NodeId, tag: &str) -> bool {
    dom.get(id).is_some_and(|n| n.is_html(tag))
}

/// One random change, as a page's script would make it.
fn mutate(dom: &mut Dom, rng: &mut Rng, classes: &[String]) -> String {
    let skip = ["html", "head", "body"];
    let els: Vec<NodeId> = elements(dom)
        .into_iter()
        .filter(|&id| !skip.iter().any(|t| is(dom, id, t)))
        .collect();
    if els.is_empty() {
        return String::new();
    }
    let el = els[rng.below(els.len())];
    let kind = rng.below(8);
    let tag = dom
        .get(el)
        .and_then(|n| n.local_name())
        .unwrap_or_default()
        .to_string();
    match kind {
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
                "width:37px",
                "padding:9px",
                "flex:1",
                "position:absolute",
            ];
            let _ = dom.set_attr(el, "style", v[rng.below(v.len())]);
        }
        2 => {
            let _ = dom.remove_attr(el, "class");
            let _ = dom.remove_attr(el, "style");
        }
        3 => {
            let texts = nodes(dom, |d| matches!(d, NodeData::Text(_)));
            if let Some(&t) = texts.get(rng.below(texts.len())) {
                let _ = dom.set_text(t, "changed text that is a little longer than before");
            }
        }
        4 => {
            let _ = dom.remove(el);
        }
        5 => {
            // Move an element under another (not into itself).
            let to = els[rng.below(els.len())];
            let inside = std::iter::successors(Some(to), |&n| dom.parent(n)).any(|n| n == el);
            if !inside {
                let _ = dom.detach(el);
                let _ = dom.append(to, el);
            }
        }
        6 => {
            let t = dom.create(NodeData::Text("new".into()));
            let _ = dom.append(el, t);
        }
        _ => {
            // Move an element before its parent's first child.
            if let Some(p) = dom.parent(el)
                && let Some(first) = dom.children(p).next()
                && first != el
            {
                let _ = dom.detach(el);
                let _ = dom.insert_before(p, el, first);
            }
        }
    }
    format!("change {kind} on <{tag}> {el:?}")
}

fn same(dom: &Dom, fresh: &Layout, again: &Layout, page: &str, step: &str) {
    for id in elements(dom) {
        assert_eq!(
            fresh.box_of(id),
            again.box_of(id),
            "{page} step {step}: box of {:?} <{}>",
            id,
            dom.get(id).and_then(|n| n.local_name()).unwrap_or_default()
        );
        for p in ["display", "color", "width"] {
            assert_eq!(
                fresh.style(id, p),
                again.style(id, p),
                "{page} step {step}: {p} of {id:?}"
            );
        }
    }
}

#[test]
fn incremental_layout_matches_a_fresh_one() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/geometry");
    let mut pages: Vec<_> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{e}"))
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "html"))
        .collect();
    pages.sort();
    // A page with an inline sheet whose text changes, and a shadow tree.
    let extra = r#"<style id=s>.a{color:red}.b{display:flex}</style>
        <div class=a><p>one</p><p class=b>two <span>three</span></p></div>
        <ul><li>x<li>y<li>z</ul><textarea>t</textarea><!-- c -->"#;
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
    sources.push(("inline".into(), extra.into()));
    let viewport = Viewport::default();
    let opts = LayoutOptions::default();
    for (page, html) in sources {
        let mut dom = parse_document(&html, ParseOptions::default());
        let classes: Vec<String> = elements(&dom)
            .into_iter()
            .filter_map(|id| {
                dom.get(id)
                    .and_then(|n| n.attr("class"))
                    .map(str::to_string)
            })
            .chain(["a".into(), "b".into()])
            .collect();
        let mut rng = Rng(page.len() as u64);
        let mut prev = Some(Layout::with_options(&dom, viewport, &[], None, &opts));
        for step in 0..40 {
            let what = mutate(&mut dom, &mut rng, &classes);
            if step % 9 == 5
                && let Some(s) = nodes(&dom, |d| matches!(d, NodeData::Text(_)))
                    .into_iter()
                    .find(|&t| dom.parent(t).is_some_and(|p| is(&dom, p, "style")))
            {
                let _ = dom.set_text(s, ".a{color:blue}.b{display:block;width:50px}");
            }
            let again = Layout::again(&dom, viewport, &[], None, &opts, prev.take());
            let fresh = Layout::with_options(&dom, viewport, &[], None, &opts);
            same(&dom, &fresh, &again, &page, &format!("{step} ({what})"));
            prev = Some(again);
        }
    }
}

/// Styles kept up to date from the document's changes, as the engine keeps them.
fn sync(styler: &mut pageon_style::Styler, dom: &mut Dom) {
    sync_into(styler, dom, &mut pageon_layout::Damage::default());
}

/// [`sync`], recording what changed for the next layout as the realm does.
fn sync_into(styler: &mut pageon_style::Styler, dom: &mut Dom, damage: &mut pageon_layout::Damage) {
    let sheets = pageon_layout::author_sheets(dom, &[], "about:blank");
    styler.set_sheets(
        &sheets
            .iter()
            .map(|(h, s, m)| (*h, s.as_str(), m.as_str()))
            .collect::<Vec<_>>(),
    );
    let changes = dom.take_style_changes();
    damage.record(dom, &changes);
    let r = styler.sync(dom, &changes, pageon_style::Page::default());
    damage.record_restyle(&r.changed);
}

/// One more change that moves boxes without restyling everything: floats, grids, contents,
/// sizes of replaced elements, hiding.
fn mutate_more(dom: &mut Dom, rng: &mut Rng) -> String {
    let els: Vec<NodeId> = elements(dom)
        .into_iter()
        .filter(|&id| {
            !["html", "head", "body", "style"]
                .iter()
                .any(|t| is(dom, id, t))
        })
        .collect();
    let Some(&el) = els.get(rng.below(els.len())) else {
        return String::new();
    };
    let v = [
        "float:left;width:60px",
        "display:grid;grid-template-columns:1fr 2fr",
        "display:contents",
        "display:inline-block;width:23px",
        "display:table-cell",
        "position:relative;top:5px",
        "overflow:hidden;height:20px",
        "font-size:31px",
        "list-style:decimal inside;display:list-item",
    ];
    // Inherited styles on the root restyle every element, most keeping their style structs.
    let root = ["color:#c03", "line-height:1.7", "letter-spacing:1px", ""];
    if rng.below(4) == 0 {
        let k = rng.below(root.len());
        let tag = if rng.below(2) == 0 { "html" } else { "body" };
        if let Some(&r) = elements(dom).iter().find(|&&id| is(dom, id, tag)) {
            let _ = dom.set_attr(r, "style", root[k]);
            return format!("root {k} on {tag}");
        }
    }
    let k = rng.below(v.len() + 2);
    match k {
        k if k < v.len() => {
            let _ = dom.set_attr(el, "style", v[k]);
        }
        k if k == v.len() => {
            let _ = dom.set_attr(el, "hidden", "");
        }
        _ => {
            let _ = dom.set_attr(el, "width", "77");
        }
    }
    format!("more {k} on {el:?}")
}

fn pixels(l: &mut Layout) -> Vec<u8> {
    let v = l.viewport();
    let area = pageon_layout::Rect {
        x: 0.0,
        y: 0.0,
        width: v.width as f32,
        height: v.height as f32,
    };
    l.paint(area, 1.0).map(|p| p.data).unwrap_or_default()
}

/// The oracle: with styles kept up to date (so unchanged elements keep their styles and the
/// layout takes over their boxes), every step's boxes and pixels equal a fresh layout's.
#[test]
fn reused_layout_matches_a_fresh_one_box_for_box_and_pixel_for_pixel() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/geometry");
    let mut sources: Vec<(String, String)> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{e}"))
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "html"))
        .map(|p| {
            let name = p
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            (
                name,
                std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{e}")),
            )
        })
        .collect();
    sources.sort();
    for (name, html) in [
        (
            "shadow-slots",
            r#"<x-card><template shadowrootmode=open><style>:host{display:block;padding:4px}
            ::slotted(p){margin:2px}</style><header><slot name=h></slot></header><slot></slot>
            </template><h2 slot=h>Title</h2><p>Body text that wraps across lines when narrow.</p>
            <p>Second</p></x-card><x-card><template shadowrootmode=open><b><slot></slot></b>
            </template>light</x-card>"#,
        ),
        (
            "floats",
            r#"<div><img width=40 height=40 style="float:left"><p>Text flowing around a float
            that is long enough to wrap twice around it.</p><p style="clear:both">cleared</p>
            <div style="overflow:hidden">a new formatting context beside the float</div></div>"#,
        ),
        (
            "numbered",
            r#"<ol reversed style="list-style-position:inside"><div><p>note</p><div><li>one
            <li><span>two</span></div></div><li value=7>seven<ul><li>in</ul><li>three</ol>
            <ol type=I start=9 style="list-style-position:inside"><section><li>nine<li>ten
            </section></ol>"#,
        ),
        (
            "tables-lists",
            r#"<table><caption>c</caption><tr><td>a<td>bb<td>ccc<tr><td colspan=2>wide<td>x
            </table><ol start=3><li>one<li>two<li style="display:none">gone<li>three</ol>
            <div style="display:table"><span>anonymous</span><i style="display:table-cell">cell</i></div>"#,
        ),
        (
            "flex-grid-contents",
            r#"<div style="display:flex;gap:3px"><span style="flex:1">a</span><span>bb</span>
            <div style="display:contents"><em>in contents</em><em>two</em></div></div>
            <div style="display:grid;grid-template-columns:repeat(3,1fr)"><b>1</b><b>2</b>
            <b>3</b><b>4</b></div><div style="position:absolute;top:10px;right:0">abs</div>
            <input value="typed"><textarea>multi
            line</textarea><button>label</button>"#,
        ),
    ] {
        sources.push((name.into(), html.into()));
    }
    let vp = Viewport::default();
    let (mut reused, mut kept, mut adopted) = (0, 0, 0);
    for (page, html) in sources {
        if std::env::var("PAGEON_ORACLE").is_ok_and(|p| !page.contains(&p)) {
            continue;
        }
        let mut dom = parse_document(&html, ParseOptions::default());
        let classes: Vec<String> = elements(&dom)
            .into_iter()
            .filter_map(|id| {
                dom.get(id)
                    .and_then(|n| n.attr("class"))
                    .map(str::to_string)
            })
            .collect();
        let mut styler = pageon_style::Styler::with_metrics(
            vp.width as f32,
            vp.height as f32,
            "about:blank",
            pageon_layout::font_metrics(),
        );
        let mut damage = pageon_layout::Damage::default();
        sync_into(&mut styler, &mut dom, &mut damage);
        let mut prev: Option<Layout> = None;
        // More steps and other seeds for a longer search: PAGEON_ORACLE_STEPS, PAGEON_ORACLE_SEED.
        // PAGEON_ORACLE_PIXELS compares pixels every step, PAGEON_ORACLE_NODAMAGE lays out
        // without damage (no adoption), PAGEON_ORACLE_DUMP=<dir> writes both renderings and
        // box trees on a pixel difference.
        let env = |k: &str, d: u64| {
            std::env::var(k)
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(d)
        };
        let mut rng = Rng(page.len() as u64 * 31 + env("PAGEON_ORACLE_SEED", 7));
        let mut history = Vec::new();
        for step in 0..env("PAGEON_ORACLE_STEPS", 16) {
            let what = if step == 0 {
                "first".to_string()
            } else if step % 3 == 0 {
                mutate_more(&mut dom, &mut rng)
            } else if step % 5 == 0 {
                // Nothing changed: everything is taken over.
                "nothing".to_string()
            } else {
                mutate(&mut dom, &mut rng, &classes)
            };
            sync_into(&mut styler, &mut dom, &mut damage);
            let opts = LayoutOptions {
                styles: Some(&styler),
                damage: std::env::var_os("PAGEON_ORACLE_NODAMAGE")
                    .is_none()
                    .then_some(&damage),
                ..LayoutOptions::default()
            };
            let mut again = Layout::again(&dom, vp, &[], None, &opts, prev.take());
            damage.reset();
            let fresh_opts = LayoutOptions {
                styles: Some(&styler),
                fresh: true,
                ..LayoutOptions::default()
            };
            let mut fresh = Layout::with_options(&dom, vp, &[], None, &fresh_opts);
            history.push(what.clone());
            let at = format!("{step} ({what})");
            let diff: Vec<String> = elements(&dom)
                .into_iter()
                .filter(|&id| fresh.box_of(id) != again.box_of(id))
                .map(|id| {
                    let name = dom.get(id).and_then(|n| n.local_name()).unwrap_or_default();
                    format!(
                        "<{name}> {id:?}: fresh {:?}, again {:?}",
                        fresh.box_of(id),
                        again.box_of(id)
                    )
                })
                .collect();
            assert!(
                diff.is_empty(),
                "{page} step {at}: {:?}\n{}\nafter {history:#?}\n{}",
                again.reuse_stats(),
                diff.join("\n"),
                dom.to_html(dom.root())
            );
            same(&dom, &fresh, &again, &page, &at);
            assert_eq!(
                fresh.document_size(),
                again.document_size(),
                "{page} {at}: size"
            );
            if step % 3 == 1 || std::env::var_os("PAGEON_ORACLE_PIXELS").is_some() {
                let (a, b) = (pixels(&mut fresh), pixels(&mut again));
                if a != b
                    && let Ok(dir) = std::env::var("PAGEON_ORACLE_DUMP")
                {
                    let _ = std::fs::write(format!("{dir}/fresh.txt"), fresh.debug_boxes());
                    let _ = std::fs::write(format!("{dir}/again.txt"), again.debug_boxes());
                    let _ = std::fs::write(format!("{dir}/fresh.rgba"), &a);
                    let _ = std::fs::write(format!("{dir}/again.rgba"), &b);
                }
                if a != b {
                    let w = vp.width as usize;
                    let at_px: Vec<(usize, usize)> = a
                        .chunks(4)
                        .zip(b.chunks(4))
                        .enumerate()
                        .filter(|(_, (x, y))| x != y)
                        .map(|(i, _)| (i % w, i / w))
                        .collect();
                    let (x0, x1) = at_px
                        .iter()
                        .fold((usize::MAX, 0), |(l, h), p| (l.min(p.0), h.max(p.0)));
                    let (y0, y1) = at_px
                        .iter()
                        .fold((usize::MAX, 0), |(l, h), p| (l.min(p.1), h.max(p.1)));
                    panic!(
                        "{page} step {at}: {} pixels differ in x {x0}..={x1}, y {y0}..={y1}\nafter {history:#?}\n{}\n{:?}",
                        at_px.len(),
                        dom.to_html(dom.root()),
                        elements(&dom)
                            .into_iter()
                            .map(|e| (
                                e,
                                dom.get(e)
                                    .and_then(|n| n.local_name())
                                    .unwrap_or_default()
                                    .to_string(),
                                dom.parent(e)
                            ))
                            .collect::<Vec<_>>()
                    );
                }
            }
            let s = again.reuse_stats();
            if step > 0 {
                reused += s.reused;
                kept += s.kept;
                adopted += s.adopted;
            }
            prev = Some(again);
        }
    }
    assert!(reused > 0, "no box was taken over");
    assert!(kept > 0, "no shaped text was kept");
    assert!(
        adopted > 0 || std::env::var_os("PAGEON_ORACLE_NODAMAGE").is_some(),
        "no subtree was adopted"
    );
}

/// Another viewport leaves nothing to take over, and the result is still exact.
#[test]
fn a_viewport_change_lays_out_fresh() {
    let mut dom = parse_document(
        "<p>Some text that wraps differently at another width.</p><div style=float:left>f</div>",
        ParseOptions::default(),
    );
    let vp = Viewport::default();
    let mut styler = pageon_style::Styler::with_metrics(
        vp.width as f32,
        vp.height as f32,
        "about:blank",
        pageon_layout::font_metrics(),
    );
    sync(&mut styler, &mut dom);
    let opts = LayoutOptions {
        styles: Some(&styler),
        ..LayoutOptions::default()
    };
    let first = Layout::again(&dom, vp, &[], None, &opts, None);
    let narrow = Viewport { width: 300, ..vp };
    let again = Layout::again(&dom, narrow, &[], None, &opts, Some(first));
    assert_eq!(again.reuse_stats().reused, 0);
    let fresh = Layout::with_options(&dom, narrow, &[], None, &opts);
    same(&dom, &fresh, &again, "viewport", "narrow");
}

/// A subtree changed while out of the document and moved back in is laid out with its
/// changes: the damage keeps changes to nodes outside the document for the layout after they
/// return, with or without a layout in between.
#[test]
fn a_subtree_changed_outside_the_document_comes_back_changed() {
    for layout_between in [false, true] {
        let mut dom = parse_document(
            "<style>.wide{width:300px}</style><main><section id=s><div id=c>child</div>\
             <p>more text</p></section></main><aside id=x>after</aside>",
            ParseOptions::default(),
        );
        let find = |dom: &Dom, want: &str| {
            elements(dom)
                .into_iter()
                .find(|&id| dom.get(id).and_then(|n| n.attr("id")) == Some(want))
                .unwrap_or_else(|| panic!("no #{want}"))
        };
        let (s, c, x) = (find(&dom, "s"), find(&dom, "c"), find(&dom, "x"));
        let vp = Viewport::default();
        let mut styler = pageon_style::Styler::with_metrics(
            vp.width as f32,
            vp.height as f32,
            "about:blank",
            pageon_layout::font_metrics(),
        );
        let mut damage = pageon_layout::Damage::default();
        sync_into(&mut styler, &mut dom, &mut damage);
        let mut prev = Some(Layout::again(
            &dom,
            vp,
            &[],
            None,
            &LayoutOptions {
                styles: Some(&styler),
                ..LayoutOptions::default()
            },
            None,
        ));
        damage.reset();
        let mut step = |dom: &mut Dom, damage: &mut pageon_layout::Damage, what: &str| {
            sync_into(&mut styler, dom, damage);
            let opts = LayoutOptions {
                styles: Some(&styler),
                damage: Some(&*damage),
                ..LayoutOptions::default()
            };
            let again = Layout::again(dom, vp, &[], None, &opts, prev.take());
            let fresh = Layout::with_options(dom, vp, &[], None, &opts);
            same(dom, &fresh, &again, "detached", what);
            prev = Some(again);
            damage.reset();
        };
        let _ = dom.detach(s);
        if layout_between {
            step(&mut dom, &mut damage, "taken out");
        }
        let _ = dom.set_attr(c, "class", "wide");
        let _ = dom.append(x, s);
        step(&mut dom, &mut damage, "back in, changed");
        assert_eq!(
            prev.as_ref().and_then(|l| l.box_of(c)).map(|r| r.width),
            Some(300.0),
            "layout between: {layout_between}"
        );
    }
}

/// A change that only repaints (colors, background, border color, opacity) lays nothing out
/// again: no box starts empty and no text is shaped again, and the result still equals a
/// fresh layout, box for box and pixel for pixel.
#[test]
fn a_paint_only_change_lays_nothing_out_again() {
    let mut dom = parse_document(
        "<style>.a{background:red;border:2px solid blue}.b{background:green;border:2px solid \
         black;color:white;opacity:.5}</style><main><p id=p class=a>Some <em>styled</em> \
         text that wraps a little.</p><p>More text.</p></main>",
        ParseOptions::default(),
    );
    let p = elements(&dom)
        .into_iter()
        .find(|&id| dom.get(id).and_then(|n| n.attr("id")) == Some("p"))
        .unwrap_or_else(|| panic!("no #p"));
    let vp = Viewport::default();
    let mut styler = pageon_style::Styler::with_metrics(
        vp.width as f32,
        vp.height as f32,
        "about:blank",
        pageon_layout::font_metrics(),
    );
    let mut damage = pageon_layout::Damage::default();
    sync_into(&mut styler, &mut dom, &mut damage);
    let opts = LayoutOptions {
        styles: Some(&styler),
        ..LayoutOptions::default()
    };
    let first = Layout::again(&dom, vp, &[], None, &opts, None);
    damage.reset();
    let _ = dom.set_attr(p, "class", "b");
    sync_into(&mut styler, &mut dom, &mut damage);
    let opts = LayoutOptions {
        styles: Some(&styler),
        damage: Some(&damage),
        ..LayoutOptions::default()
    };
    let mut again = Layout::again(&dom, vp, &[], None, &opts, Some(first));
    let stats = again.reuse_stats();
    assert_eq!((stats.fresh, stats.shaped), (0, 0), "{stats:?}");
    let mut fresh = Layout::with_options(&dom, vp, &[], None, &opts);
    same(&dom, &fresh, &again, "repaint", "class b");
    assert!(pixels(&mut again) == pixels(&mut fresh), "pixels differ");
}

/// Box ids stay bounded by the largest tree under churn (inserts and removals).
#[test]
fn box_ids_stay_bounded_under_churn() {
    let mut dom = parse_document("<main></main><p hidden></p>", ParseOptions::default());
    let proto = elements(&dom)
        .into_iter()
        .find(|&id| is(&dom, id, "p"))
        .and_then(|id| dom.get(id).map(|n| n.data.clone()))
        .unwrap_or_else(|| panic!("no p"));
    let main = elements(&dom)
        .into_iter()
        .find(|&id| is(&dom, id, "main"))
        .unwrap_or_else(|| panic!("no main"));
    let vp = Viewport::default();
    let mut styler = pageon_style::Styler::with_metrics(
        vp.width as f32,
        vp.height as f32,
        "about:blank",
        pageon_layout::font_metrics(),
    );
    let mut prev = None;
    let mut most = 0;
    // With damage, as the engine lays out: unchanged boxes are adopted, removed ones freed.
    let mut damage = pageon_layout::Damage::default();
    for round in 0..60 {
        // Twenty fresh children each round, the old ones gone.
        for c in dom.children(main).collect::<Vec<_>>() {
            let _ = dom.remove(c);
        }
        for i in 0..20 {
            let p = dom.create(proto.clone());
            let _ = dom.remove_attr(p, "hidden");
            let t = dom.create(NodeData::Text(format!("{round} {i}")));
            let _ = dom.append(p, t);
            let _ = dom.append(main, p);
        }
        sync_into(&mut styler, &mut dom, &mut damage);
        let opts = LayoutOptions {
            styles: Some(&styler),
            damage: Some(&damage),
            ..LayoutOptions::default()
        };
        let l = Layout::again(&dom, vp, &[], None, &opts, prev.take());
        damage.reset();
        if round == 0 {
            most = l.box_ids_held();
        }
        assert!(
            l.box_ids_held() <= most * 2,
            "round {round}: {} ids held",
            l.box_ids_held()
        );
        prev = Some(l);
    }
}
