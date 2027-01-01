//! Adapted from Blitz (blitz-dom `layout/list.rs`, MIT OR Apache-2.0).
//!
//! List item markers.

use html5ever::{LocalName, local_name};
use parley::FontFamily;
use style::computed_values::list_style_position::T as ListStylePosition;
use style::computed_values::list_style_type::T as ListStyleType;
use style::counter_style::CounterStyle;

use super::construct::Construct;
use super::parley_style;
use super::tree::{BoxId, ListItemLayout, ListItemLayoutPosition, Marker, Node, is_list};

/// The bundled bullet font first.
pub(crate) const BULLET_FONT_FAMILY: &str = "Bullet, monospace, sans-serif";

/// Gives the list items of `container` their markers: those of a list at any depth (but not
/// those of a list or an item in it), numbered as `start`, `reversed` and `value` say; those
/// right in any other box, numbered from 1.
pub(crate) fn number_list_items(cx: &mut Construct<'_>, container: BoxId) {
    let tree = &cx.tree;
    let list = is_list(&tree[container].tag);
    // The list numbers them.
    if tree[container].in_list && !list {
        return;
    }
    let mut items = Vec::new();
    let mut stack: Vec<BoxId> = tree[container].children.iter().rev().copied().collect();
    while let Some(id) = stack.pop() {
        let n = &tree[id];
        if n.primary_styles()
            .is_some_and(|s| s.get_box().display.is_list_item())
        {
            items.push(id);
        } else if n.in_list && !is_list(&n.tag) {
            stack.extend(n.children.iter().rev());
        }
    }
    let ordered = tree[container].is(&local_name!("ol"));
    let integer = |id: BoxId, name: LocalName| pageon_dom::parse_integer(tree[id].attr(&name)?);
    let reversed = ordered && tree[container].attr(&local_name!("reversed")).is_some();
    let mut next = integer(container, local_name!("start"))
        .filter(|_| ordered)
        .unwrap_or(if reversed { items.len() as i64 } else { 1 });
    let mut markers = Vec::with_capacity(items.len());
    for id in items {
        let n = integer(id, local_name!("value"))
            .filter(|_| tree[id].is(&local_name!("li")))
            .unwrap_or(next);
        next = if reversed { n - 1 } else { n + 1 };
        markers.push((id, item_marker(&tree[id], n)));
    }
    for (id, marker) in markers {
        cx.tree[id].list_item = marker.map(Box::new);
    }
}

/// The marker of list item `n`.
fn item_marker(item: &Node, n: i64) -> Option<ListItemLayout> {
    // A list that is itself an item.
    if is_list(&item.tag) {
        return None;
    }
    let styles = item.primary_styles()?;
    let marker = marker_for_style(styles.slow_clone_list_style_type(), n)?;
    let position = match styles.slow_clone_list_style_position() {
        ListStylePosition::Inside => ListItemLayoutPosition::Inside,
        ListStylePosition::Outside => ListItemLayoutPosition::Outside(Default::default()),
    };
    Some(ListItemLayout { marker, position })
}

pub(super) fn shape_marker(
    id: BoxId,
    styles: &style::properties::ComputedValues,
    marker: &Marker,
) -> Box<parley::Layout<super::tree::TextBrush>> {
    super::with_text_contexts(|fonts, layouts| {
        let mut parley_style = parley_style::style(id, styles);
        if let Some(family) = font_for_bullet_style(styles.slow_clone_list_style_type()) {
            parley_style.font_family = family;
        }
        let mut builder = layouts.tree_builder(fonts, 1.0, true, &parley_style);
        match marker {
            Marker::Char(char) => {
                let mut buf = [0u8; 4];
                builder.push_text(char.encode_utf8(&mut buf));
            }
            // Its spaces stay, as in browsers (`white-space: pre`).
            Marker::String(s) => builder.push_text(&s.replace(' ', "\u{a0}")),
        }
        let mut layout = builder.build().0;
        let width = layout.calculate_content_widths().max;
        layout.break_all_lines(Some(width));
        Box::new(layout)
    })
}

/// A short text that the page does not hold, in the font of `styles`.
pub(super) fn shape_sign(
    id: BoxId,
    styles: &style::properties::ComputedValues,
    text: &str,
    scale: f32,
) -> Box<parley::Layout<super::tree::TextBrush>> {
    super::with_text_contexts(|fonts, layouts| {
        let style = parley_style::style(id, styles);
        let mut builder = layouts.tree_builder(fonts, scale, true, &style);
        builder.push_text(text);
        let mut layout = builder.build().0;
        layout.break_all_lines(None);
        Box::new(layout)
    })
}

/// The marker of number `n` in a list style type.
fn marker_for_style(list_style_type: ListStyleType, n: i64) -> Option<Marker> {
    Some(match list_style_type.0 {
        CounterStyle::None => return None,
        CounterStyle::Name(name) => match &*name.0 {
            "disc" => Marker::Char('•'),
            "circle" => Marker::Char('◦'),
            "square" => Marker::Char('▪'),
            "disclosure-open" => Marker::Char('▾'),
            "disclosure-closed" => Marker::Char('▸'),
            name => Marker::String(format!("{}. ", counter(name, n))),
        },
        CounterStyle::String(s) => Marker::String(s.as_ref().to_string()),
        CounterStyle::Symbols { symbols, .. } => {
            let syms = &symbols.0;
            if syms.is_empty() {
                Marker::Char('•')
            } else {
                // Cycles through the symbols.
                let sym = &syms[(n - 1).rem_euclid(syms.len() as i64) as usize];
                Marker::String(match sym {
                    style::counter_style::Symbol::String(s) => s.to_string(),
                    style::counter_style::Symbol::Ident(id) => id.0.to_string(),
                })
            }
        }
    })
}

/// Bullets are drawn with the bullet font.
fn font_for_bullet_style(list_style_type: ListStyleType) -> Option<FontFamily<'static>> {
    list_style_type
        .0
        .is_bullet()
        .then(|| BULLET_FONT_FAMILY.into())
}

/// `n` in a predefined counter style; decimal in one that is not known, and for a number the
/// style has no sign for.
fn counter(style: &str, n: i64) -> String {
    const GREEK: &str = "αβγδεζηθικλμνξοπρστυφχψω";
    const LATIN: &str = "abcdefghijklmnopqrstuvwxyz";
    match style {
        "lower-alpha" | "lower-latin" => alphabetic(LATIN, n),
        "upper-alpha" | "upper-latin" => alphabetic(LATIN, n).map(|s| s.to_ascii_uppercase()),
        "lower-greek" => alphabetic(GREEK, n),
        "lower-roman" => roman(n),
        "upper-roman" => roman(n).map(|s| s.to_ascii_uppercase()),
        "decimal-leading-zero" => Some(format!("{}{:02}", if n < 0 { "-" } else { "" }, n.abs())),
        _ => None,
    }
    .unwrap_or_else(|| n.to_string())
}

/// `a`…`z`, `aa`…
fn alphabetic(signs: &str, mut n: i64) -> Option<String> {
    if n < 1 {
        return None;
    }
    let signs: Vec<char> = signs.chars().collect();
    let base = signs.len() as i64;
    let mut out = Vec::new();
    while n > 0 {
        n -= 1;
        out.push(signs[(n % base) as usize]);
        n /= base;
    }
    Some(out.iter().rev().collect())
}

fn roman(mut n: i64) -> Option<String> {
    const SIGNS: [(i64, &str); 13] = [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ];
    if !(1..=3999).contains(&n) {
        return None;
    }
    let mut out = String::new();
    for (value, sign) in SIGNS {
        while n >= value {
            out.push_str(sign);
            n -= value;
        }
    }
    Some(out)
}

#[test]
fn numbers_in_predefined_counter_styles() {
    let all = |style: &str, ns: &[i64]| ns.iter().map(|&n| counter(style, n)).collect::<Vec<_>>();
    assert_eq!(
        all("lower-alpha", &[1, 26, 27, 702, 703, 0, -1]),
        ["a", "z", "aa", "zz", "aaa", "0", "-1"]
    );
    assert_eq!(
        all("upper-roman", &[1, 4, 1994, 3999, 4000, 0]),
        ["I", "IV", "MCMXCIV", "MMMCMXCIX", "4000", "0"]
    );
    assert_eq!(
        all("decimal-leading-zero", &[1, 12, -3]),
        ["01", "12", "-03"]
    );
    assert_eq!(all("lower-greek", &[1, 24, 25]), ["α", "ω", "αα"]);
    assert_eq!(all("no-such-style", &[7]), ["7"]);
}

#[test]
fn outside_markers_only_shape_at_paint() {
    use crate::{Layout, Rect, Viewport};
    let dom = pageon_dom::parse_document("<ul><li>a<li>b</ul>", Default::default());
    let mut layout = Layout::new(&dom, Viewport::default(), &[], None);
    let counts = |layout: &Layout| {
        let mut total = 0;
        let mut shaped = 0;
        for node in &layout.tree.nodes {
            if let Some(ListItemLayout {
                position: ListItemLayoutPosition::Outside(cell),
                ..
            }) = node.list_item.as_deref()
            {
                total += 1;
                shaped += usize::from(cell.get().is_some());
            }
        }
        (total, shaped)
    };
    assert_eq!(counts(&layout), (2, 0));
    layout
        .paint(
            Rect {
                x: 0.,
                y: 0.,
                width: 500.,
                height: 500.,
            },
            1.,
        )
        .expect("paint");
    assert_eq!(counts(&layout), (2, 2));
}
