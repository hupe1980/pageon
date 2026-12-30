//! Draw outlines and reference labels on the screenshot without changing the page.
//! A built-in 5×7 font keeps the glyphs independent of system fonts.

use pageon_layout::{Pixmap, Rect};

/// One mark: a ref, its `ax` line and its box (top-level document CSS px).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Mark {
    pub(crate) reference: String,
    pub(crate) line: String,
    pub(crate) rect: Rect,
}

/// High-contrast colours that carry white text, cycled in document order.
const PALETTE: [[u8; 3]; 12] = [
    [230, 25, 75],
    [0, 110, 200],
    [40, 140, 60],
    [210, 100, 0],
    [145, 30, 180],
    [0, 128, 128],
    [160, 100, 30],
    [220, 40, 200],
    [0, 0, 140],
    [128, 0, 0],
    [110, 110, 0],
    [70, 70, 70],
];

/// 5×7 glyphs, one row per byte (high 5 bits used, left to right).
fn glyph(c: char) -> [u8; 7] {
    match c {
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F],
        '3' => [0x1F, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        'e' => [0x00, 0x00, 0x0E, 0x11, 0x1F, 0x10, 0x0E],
        _ => [0; 7],
    }
}

fn fill(px: &mut Pixmap, x0: i64, y0: i64, x1: i64, y1: i64, rgb: [u8; 3]) {
    let (w, h) = (i64::from(px.width), i64::from(px.height));
    for y in y0.max(0)..y1.min(h) {
        for x in x0.max(0)..x1.min(w) {
            let i = ((y * w + x) * 4) as usize;
            px.data[i..i + 3].copy_from_slice(&rgb);
            px.data[i + 3] = 255;
        }
    }
}

fn frame(px: &mut Pixmap, r: [i64; 4], t: i64, rgb: [u8; 3]) {
    let [x0, y0, x1, y1] = r;
    fill(px, x0, y0, x1, y0 + t, rgb);
    fill(px, x0, y1 - t, x1, y1, rgb);
    fill(px, x0, y0, x0 + t, y1, rgb);
    fill(px, x1 - t, y0, x1, y1, rgb);
}

type BoxPx = [i64; 4];

fn overlap(a: BoxPx, b: BoxPx) -> i64 {
    (a[2].min(b[2]) - a[0].max(b[0])).max(0) * (a[3].min(b[3]) - a[1].max(b[1])).max(0)
}

fn contains(outer: BoxPx, inner: BoxPx) -> bool {
    outer != inner
        && outer[0] <= inner[0]
        && outer[1] <= inner[1]
        && outer[2] >= inner[2]
        && outer[3] >= inner[3]
}

// Sweep the vertical band around each candidate. Keep input order for
// deterministic ties and never trade a clear control for a clearer label.
fn place(boxes: &[BoxPx], widths: &[i64], lh: i64, w: i64, h: i64) -> Vec<BoxPx> {
    let mut sorted = boxes.to_vec();
    sorted.sort_unstable_by_key(|r| r[1]);
    let tallest = sorted.iter().map(|r| r[3] - r[1]).max().unwrap_or(0);
    let mut rows = std::collections::BTreeMap::<i64, Vec<BoxPx>>::new();
    let mut labels = Vec::with_capacity(boxes.len());
    for (&r, &lw) in boxes.iter().zip(widths) {
        let [x, y, right, bottom] = r;
        let mut best = (i64::MAX, i64::MAX);
        let mut spot = [0; 4];
        for (left, top) in [
            (x, y - lh),
            (right - lw, y - lh),
            (x, bottom),
            (right - lw, bottom),
            (x - lw, y),
            (right, y),
        ] {
            let a = left.clamp(0, (w - lw).max(0));
            let b = top.clamp(0, (h - lh).max(0));
            let candidate = [a, b, a + lw, b + lh];
            let start = sorted.partition_point(|other| other[1] <= b - tallest);
            let controls = sorted[start..]
                .iter()
                .take_while(|other| other[1] < b + lh)
                .filter(|&&other| !contains(other, r))
                .map(|&other| overlap(candidate, other))
                .sum::<i64>();
            if controls > best.0 {
                continue;
            }
            let ink = rows
                .range(b - lh + 1..b + lh)
                .flat_map(|(_, row)| row)
                .map(|&other| overlap(candidate, other))
                .sum::<i64>();
            if (controls, ink) < best {
                best = (controls, ink);
                spot = candidate;
                if best == (0, 0) {
                    break;
                }
            }
        }
        rows.entry(spot[1]).or_default().push(spot);
        labels.push(spot);
    }
    labels
}

/// Draws the marks onto a painting of `area` at `scale`.
pub(crate) fn draw(px: &mut Pixmap, marks: &[Mark], area: Rect, scale: f32) {
    let k = (2.0 * scale).round().max(1.0) as i64; // device px per font pixel
    let t = (2.0 * scale).round().max(1.0) as i64; // outline thickness
    let dev = |v: f32, o: f32| ((v - o) * scale).round() as i64;
    let (w, h) = (i64::from(px.width), i64::from(px.height));
    let boxes: Vec<_> = marks
        .iter()
        .map(|m| {
            [
                dev(m.rect.x, area.x),
                dev(m.rect.y, area.y),
                dev(m.rect.x + m.rect.width, area.x),
                dev(m.rect.y + m.rect.height, area.y),
            ]
        })
        .collect();
    let widths: Vec<_> = marks
        .iter()
        .map(|m| (m.reference.len() as i64 * 6 + 1) * k)
        .collect();
    let labels = place(&boxes, &widths, 9 * k, w, h);
    for (n, m) in marks.iter().enumerate() {
        let rgb = PALETTE[n % PALETTE.len()];
        let r = boxes[n];
        frame(
            px,
            [r[0] - 1, r[1] - 1, r[2] + 1, r[3] + 1],
            1,
            [255, 255, 255],
        );
        frame(px, r, t, rgb);

        let spot = labels[n];
        fill(px, spot[0], spot[1], spot[2], spot[3], rgb);
        for (i, c) in m.reference.chars().enumerate() {
            let g = glyph(c);
            for (row, bits) in g.iter().enumerate() {
                for col in 0..5 {
                    if bits & (0x10 >> col) != 0 {
                        let x = spot[0] + (1 + i as i64 * 6 + col) * k;
                        let y = spot[1] + (1 + row as i64) * k;
                        fill(px, x, y, x + k, y + k, [255, 255, 255]);
                    }
                }
            }
        }
    }
}

/// Outlines `b` on a painting of `area` at `scale`.
pub(crate) fn outline(px: &mut Pixmap, b: Rect, area: Rect, scale: f32) {
    let to = |v: f32, o: f32| ((v - o) * scale).round() as i64;
    let r = [
        to(b.x, area.x),
        to(b.y, area.y),
        to(b.x + b.width, area.x),
        to(b.y + b.height, area.y),
    ];
    frame(
        px,
        [r[0] - 1, r[1] - 1, r[2] + 1, r[3] + 1],
        1,
        [255, 255, 255],
    );
    frame(px, r, 2, PALETTE[0]);
}

/// Paints a mask over `b` (top-level CSS px): neutral grey with a 1 px border.
pub(crate) fn cover(px: &mut Pixmap, b: Rect, area: Rect, scale: f32) {
    let to = |v: f32, o: f32| ((v - o) * scale).round() as i64;
    let r = [
        to(b.x, area.x),
        to(b.y, area.y),
        to(b.x + b.width, area.x),
        to(b.y + b.height, area.y),
    ];
    fill(px, r[0], r[1], r[2], r[3], [0x9e, 0x9e, 0x9e]);
    frame(px, r, 1, [0x61, 0x61, 0x61]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oversized_control_and_dense_fallback() {
        assert_eq!(
            place(&[[-5, -8, 125, 120]], &[26], 18, 100, 100),
            [[0, 0, 26, 18]]
        );
        // Both horizontal positions cover controls. Prefer less covered area.
        let boxes = [[20, 0, 40, 20], [0, 0, 20, 20], [40, 0, 43, 20]];
        assert_eq!(place(&boxes, &[20; 3], 20, 60, 20)[0], [40, 0, 60, 20]);
    }

    #[test]
    fn placement_corpus() {
        // Recorded 1280×720 control rectangles. Widths include glyph padding.
        let mut total = 0;
        let mut check = |boxes: &[BoxPx], widths: &[i64]| {
            let labels = place(boxes, widths, 18, 1280, 720);
            assert_eq!(labels, place(boxes, widths, 18, 1280, 720));
            total += labels.len();
            for (r, label) in boxes.iter().zip(&labels) {
                for other in boxes {
                    assert!(
                        contains(*other, *r) || overlap(*label, *other) == 0,
                        "{r:?} label {label:?} covers {other:?}"
                    );
                }
            }
            if boxes.len() == 62 {
                let clashes = labels
                    .iter()
                    .enumerate()
                    .filter(|(i, l)| {
                        labels
                            .iter()
                            .enumerate()
                            .any(|(j, o)| *i != j && overlap(**l, *o) > 0)
                    })
                    .count();
                eprintln!("labels touching another label: {clashes}");
                assert!(clashes <= 4);
            }
        };
        // checkout
        check(
            &[
                [8, 8, 83, 26],
                [8, 26, 44, 44],
                [48, 26, 98, 44],
                [50, 124, 203, 145],
                [264, 132, 337, 151],
                [345, 129, 358, 142],
                [29, 179, 42, 192],
                [109, 179, 122, 192],
                [8, 258, 161, 279],
                [165, 264, 262, 285],
                [266, 264, 334, 285],
                [8, 285, 48, 303],
            ],
            &[26, 26, 26, 26, 26, 26, 26, 26, 26, 38, 38, 38],
        );
        // engine-vocabulary
        check(&[[8, 182, 59, 203]], &[26]);
        // form-states
        check(
            &[
                [12, 83, 25, 96],
                [109, 83, 122, 96],
                [8, 103, 1272, 121],
                [8, 121, 1272, 139],
                [77, 189, 230, 210],
                [283, 197, 359, 216],
                [363, 195, 413, 216],
            ],
            &[26, 26, 26, 26, 26, 26, 26],
        );
        // hidden-fields
        check(&[[50, 80, 203, 101], [8, 183, 115, 204]], &[26, 26]);
        // i18n
        check(&[[8, 166, 82, 187], [86, 166, 142, 187]], &[26, 26]);
        // landmarks
        check(
            &[
                [8, 80, 47, 98],
                [8, 326, 86, 344],
                [8, 344, 161, 365],
                [161, 350, 195, 371],
            ],
            &[26, 26, 26, 26],
        );
        let mut list = Vec::new();
        for row in 0..31 {
            let y = 80 + 21 * row;
            let right = if row < 10 { 110 } else { 118 };
            list.extend([[48, y, right, y + 21], [right + 4, y, right + 85, y + 21]]);
        }
        let mut widths = [38; 62];
        widths[..9].fill(26);
        check(&list, &widths);
        // modal-cover
        check(
            &[
                [555, 306, 725, 415],
                [574, 375, 648, 396],
                [652, 375, 706, 396],
            ],
            &[26, 26, 26],
        );
        // nested-frames
        check(&[[18, 198, 81, 219], [91, 159, 180, 180]], &[26, 26]);
        // todo.html
        check(
            &[
                [24, 84, 177, 108],
                [181, 82, 246, 124],
                [78, 140, 175, 182],
                [79, 188, 177, 230],
                [80, 236, 179, 278],
                [24, 296, 177, 320],
                [181, 296, 334, 320],
                [339, 294, 424, 336],
                [24, 336, 54, 354],
                [58, 336, 87, 354],
                [92, 336, 134, 354],
            ],
            &[26, 26, 26, 26, 26, 26, 26, 26, 26, 38, 38],
        );
        // widget
        check(&[[96, 8, 249, 29], [253, 14, 322, 35]], &[26, 26]);
        // xorigin-iframe
        check(&[[8, 322, 54, 343]], &[26]);
        assert_eq!(total, 109);
    }
}
