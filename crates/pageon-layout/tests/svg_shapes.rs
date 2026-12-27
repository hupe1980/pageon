//! Shapes of inline SVGs: where they are and which one is at a point, against Chromium 160.
//! `fixtures/svg-shapes.json` holds its answers for `fixtures/svg-shapes.html`.

use pageon_dom::{Dom, Edge, NodeId, ParseOptions, parse_document};
use pageon_layout::{Layout, Viewport};
use serde_json::Value;

fn page(html: &str) -> (Dom, Layout) {
    let dom = parse_document(html, ParseOptions::default());
    let layout = Layout::new(&dom, Viewport::default(), &[], None);
    assert!(layout.error().is_none(), "{:?}", layout.error());
    (dom, layout)
}

fn find(dom: &Dom, id: &str) -> NodeId {
    dom.traverse(dom.root())
        .find_map(|e| match e {
            Edge::Enter(n) if dom.get(n).and_then(|x| x.attr("id")) == Some(id) => Some(n),
            _ => None,
        })
        .unwrap_or_else(|| panic!("#{id} missing"))
}

fn numbers(v: &Value) -> Vec<f64> {
    v.as_array()
        .map(|a| a.iter().filter_map(Value::as_f64).collect())
        .unwrap_or_default()
}

#[test]
fn shapes_are_where_chromium_has_them() {
    let (dom, l) = page(include_str!("fixtures/svg-shapes.html"));
    let chromium: Value = serde_json::from_str(include_str!("fixtures/svg-shapes.json")).unwrap();
    let mut off = Vec::new();
    let mut check = |id: &str, what: &str, got: Option<Vec<f64>>, want: &Value, by: f64| {
        let want = numbers(want);
        let got = got.unwrap_or_default();
        let same =
            got.len() == want.len() && got.iter().zip(&want).all(|(a, b)| (a - b).abs() <= by);
        if !want.is_empty() && !same {
            off.push(format!("{id} {what}: {got:.2?}, Chromium {want:?}"));
        }
    };
    for (id, want) in chromium["shapes"].as_object().unwrap() {
        // `display: none`: Chromium measures its attributes.
        if id == "gone" {
            continue;
        }
        let n = find(&dom, id);
        let r = l
            .client_rect(n)
            .map(|r| [r.x, r.y, r.width, r.height].map(f64::from).to_vec());
        check(id, "rect", r, &want["rect"], 0.15);
        check(
            id,
            "bbox",
            l.svg_bounds(n).map(Vec::from),
            &want["bbox"],
            0.1,
        );
        check(
            id,
            "screen",
            l.svg_matrix(n, true).map(Vec::from),
            &want["screen"],
            0.07,
        );
        check(
            id,
            "ctm",
            l.svg_matrix(n, false).map(Vec::from),
            &want["ctm"],
            0.07,
        );
        if let Some(length) = want["length"].as_f64() {
            let o = l.svg_outline(n);
            let got = o.as_ref().map_or(0.0, |o| o.length());
            check(
                id,
                "length",
                Some(vec![got]),
                &serde_json::json!([length]),
                length * 0.03,
            );
            // Chromium takes curves of a circle as straight lines.
            let third = o.map(|o| Vec::from(<[f64; 2]>::from(o.at_length(length / 3.0).unwrap())));
            check(id, "third", third, &want["third"], 1.0);
        }
    }
    let points = chromium["points"].as_array().unwrap();
    let mut wrong = 0;
    for p in points {
        let (x, y) = (p[0].as_f64().unwrap() as f32, p[1].as_f64().unwrap() as f32);
        let got = l
            .element_at(x, y)
            .and_then(|n| dom.get(n)?.attr("id"))
            .unwrap_or_default();
        if got != p[2].as_str().unwrap() {
            wrong += 1;
        }
    }
    assert!(off.is_empty(), "{}", off.join("\n"));
    // Edges: Chromium asks at whole pixels.
    assert!(wrong <= 4, "{wrong} of {} points", points.len());
}
