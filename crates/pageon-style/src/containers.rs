//! `@container` rules. Stylo knows them but parses them for Gecko only: they pass its parser
//! as `@supports` rules that hold the condition, and are put in place in the parsed sheet.
//! The `container` shorthand is Gecko's too: it is written as its two properties. So are the
//! names of cut text: `-webkit-line-clamp` is written as `line-clamp`, and the legacy box it
//! needs as the `flow-root` that browsers compute for it.

use crate::GUARD;
use std::borrow::Cow;
use style::context::QuirksMode;
use style::servo_arc::Arc;
use style::shared_lock::{Locked, SharedRwLockReadGuard};
use style::stylesheets::container_rule::{ContainerCondition, ContainerConditions, ContainerRule};
use style::stylesheets::supports_rule::SupportsCondition;
use style::stylesheets::{
    AppearanceBaseRule, CssRule, CssRuleType, CssRules, LayerBlockRule, MediaRule, Origin,
    ScopeRule, StartingStyleRule, StyleRule, SupportsRule, UrlExtraData,
};
use style_traits::arc_slice::ArcSlice;

const MARK: &str = "--pageon-container:";

const CLAMP: &str = "-webkit-line-clamp";

/// `css` (a sheet, a `style` attribute or the condition of `@supports`) with its `@container`
/// rules as `@supports` rules, its `container` declarations as `container-name` and
/// `container-type`, and its cut text in the names Stylo's Servo build knows.
pub fn marked(css: &str) -> Cow<'_, str> {
    let cuts = css.contains("line-clamp");
    if !cuts
        && !crate::has_at_rule(css, "@container")
        && !names_shorthand(css)
        && !css.contains(":-webkit-box)")
        && !css.contains(": -webkit-box)")
    {
        return Cow::Borrowed(css);
    }
    let b = css.as_bytes();
    let mut out = String::with_capacity(css.len() + 256);
    let (mut i, mut done) = (0, 0);
    // A declaration can start here.
    let mut starts = true;
    // A condition of `@supports` can start here.
    let mut asks = false;
    while i < b.len() {
        let start = std::mem::replace(&mut starts, matches!(b[i], b'{' | b'}' | b';'));
        let ask = std::mem::replace(&mut asks, b[i] == b'(');
        match b[i] {
            b'\\' => i += 1,
            b' ' | b'\t' | b'\n' | b'\r' | b'\x0c' => (starts, asks) = (start, ask),
            b'-' if (start || ask) && names(&css[i..], CLAMP).is_some() => {
                out.push_str(&css[done..i]);
                done = i + "-webkit-".len();
                i += CLAMP.len();
                continue;
            }
            b'd' | b'D' if start || ask => {
                // Without a cut beside it the legacy box is a flexible box, which pageon leaves
                // to the modern value that pages write too.
                let end = css[i..].find('}').map_or(css.len(), |n| i + n);
                let from = css[..i].rfind('{').map_or(0, |n| n + 1);
                if let Some(value) = names(&css[i..], "display")
                    && let Some(len) = css[i + value..].find([';', '}', ')', '!'])
                    && let Some(modern) = legacy_box(css[i + value..i + value + len].trim())
                    && (ask || css[from..end].contains("line-clamp"))
                {
                    out.push_str(&css[done..i + value]);
                    out.push_str(modern);
                    done = i + value + len;
                    i = done;
                    continue;
                }
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                (starts, asks) = (start, ask);
                i = css[i + 2..].find("*/").map_or(b.len(), |end| i + end + 3);
            }
            b'c' | b'C' if start => {
                if let Some((len, longhands)) = shorthand(&css[i..]) {
                    out.push_str(&css[done..i]);
                    out.push_str(&longhands);
                    done = i + len;
                    i = done;
                    continue;
                }
            }
            q @ (b'"' | b'\'') => {
                i += 1;
                while i < b.len() && b[i] != q && b[i] != b'\n' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
            }
            b'@' if at_container(&b[i..]) => {
                let from = i + "@container".len();
                if let Some(len) = css[from..].find(['{', ';', '}'])
                    && b[from + len] == b'{'
                    && b[from].is_ascii()
                    && !b[from].is_ascii_alphanumeric()
                    && !matches!(b[from], b'-' | b'_')
                {
                    out.push_str(&css[done..i]);
                    out.push_str("@supports (");
                    out.push_str(MARK);
                    out.push_str(&css[from..from + len]);
                    out.push(')');
                    done = from + len;
                    i = done;
                    continue;
                }
            }
            _ => {}
        }
        i += 1;
    }
    out.push_str(&css[done..]);
    Cow::Owned(out)
}

/// Where the value of `property` begins when `css` starts with a declaration of it.
fn names(css: &str, property: &str) -> Option<usize> {
    let n = property.len();
    let rest = css
        .get(..n)
        .filter(|w| w.eq_ignore_ascii_case(property))
        .map(|_| &css[n..])?;
    let colon = rest.len() - rest.trim_start().len();
    rest[colon..].starts_with(':').then_some(n + colon + 1)
}

/// What browsers compute for the legacy box of text that is cut after some lines.
pub(crate) fn legacy_box(display: &str) -> Option<&'static str> {
    match display {
        d if d.eq_ignore_ascii_case("-webkit-box") => Some("flow-root"),
        d if d.eq_ignore_ascii_case("-webkit-inline-box") => Some("inline-block"),
        _ => None,
    }
}

fn names_shorthand(css: &str) -> bool {
    css.match_indices("container")
        .any(|(i, word)| css[i + word.len()..].trim_start().starts_with(':'))
}

/// The length of the `container` declaration `css` starts with, and its two properties.
fn shorthand(css: &str) -> Option<(usize, String)> {
    let word = "container".len();
    if !css.get(..word)?.eq_ignore_ascii_case("container") {
        return None;
    }
    let len = css.find([';', '{', '}']).unwrap_or(css.len());
    // `container:hover {` is a selector.
    if css[len..].starts_with('{') {
        return None;
    }
    let value = css[word..len].trim_start().strip_prefix(':')?;
    let (value, important) = match value.split_once('!') {
        Some((value, flag)) if flag.trim().eq_ignore_ascii_case("important") => {
            (value, " !important")
        }
        Some(_) => return None,
        None => (value, ""),
    };
    let (name, kind) = match value.split_once('/') {
        Some((name, kind)) => (name.trim(), kind.trim()),
        None => (value.trim(), "normal"),
    };
    let wide = ["inherit", "initial", "unset", "revert", "revert-layer"]
        .iter()
        .any(|w| name.eq_ignore_ascii_case(w));
    let known = ["normal", "size", "inline-size", "scroll-state"];
    // What is no valid value is left for the parser to drop.
    if name.is_empty()
        || name.contains(['(', '"', '\'', ','])
        || kind.is_empty()
        || !kind
            .split_ascii_whitespace()
            .all(|k| known.iter().any(|w| k.eq_ignore_ascii_case(w)))
        || wide && value.contains('/')
    {
        return None;
    }
    let kind = if wide { name } else { kind };
    Some((
        len,
        format!("container-name:{name}{important};container-type:{kind}{important}"),
    ))
}

fn at_container(b: &[u8]) -> bool {
    b.get(.."@container".len())
        .is_some_and(|w| w.eq_ignore_ascii_case(b"@container"))
}

/// `rules` with the marked rules as container rules; `None` when there are none.
pub(crate) fn placed(
    rules: &Arc<Locked<CssRules>>,
    guard: &SharedRwLockReadGuard<'_>,
    url: &UrlExtraData,
) -> Option<Arc<Locked<CssRules>>> {
    let list = &rules.read_with(guard).0;
    let inner = |rules: &Arc<Locked<CssRules>>| placed(rules, guard, url);
    let mut out: Option<Vec<CssRule>> = None;
    for (i, rule) in list.iter().enumerate() {
        // `Some(None)`: the rule goes.
        let new: Option<Option<CssRule>> = match rule {
            CssRule::Supports(r) => match condition(&r.condition) {
                Some(text) => Some(conditions(text, url).map(|conditions| {
                    CssRule::Container(Arc::new(ContainerRule {
                        conditions,
                        rules: inner(&r.rules).unwrap_or_else(|| r.rules.clone()),
                        source_location: r.source_location,
                    }))
                })),
                None => inner(&r.rules).map(|rules| {
                    Some(CssRule::Supports(Arc::new(SupportsRule {
                        condition: r.condition.clone(),
                        rules,
                        enabled: r.enabled,
                        source_location: r.source_location,
                    })))
                }),
            },
            CssRule::Media(r) => inner(&r.rules).map(|rules| {
                Some(CssRule::Media(Arc::new(MediaRule {
                    media_queries: r.media_queries.clone(),
                    rules,
                    source_location: r.source_location,
                })))
            }),
            CssRule::LayerBlock(r) => inner(&r.rules).map(|rules| {
                Some(CssRule::LayerBlock(Arc::new(LayerBlockRule {
                    name: r.name.clone(),
                    rules,
                    source_location: r.source_location,
                })))
            }),
            CssRule::Scope(r) => inner(&r.rules).map(|rules| {
                Some(CssRule::Scope(Arc::new(ScopeRule {
                    bounds: r.bounds.clone(),
                    rules,
                    source_location: r.source_location,
                })))
            }),
            CssRule::StartingStyle(r) => inner(&r.rules).map(|rules| {
                Some(CssRule::StartingStyle(Arc::new(StartingStyleRule {
                    rules,
                    source_location: r.source_location,
                })))
            }),
            CssRule::AppearanceBase(r) => inner(&r.rules).map(|rules| {
                Some(CssRule::AppearanceBase(Arc::new(AppearanceBaseRule {
                    rules,
                    source_location: r.source_location,
                })))
            }),
            CssRule::Style(r) => {
                let r = r.read_with(guard);
                r.rules.as_ref().and_then(inner).map(|rules| {
                    Some(CssRule::Style(Arc::new(GUARD.wrap(StyleRule {
                        selectors: r.selectors.clone(),
                        block: r.block.clone(),
                        rules: Some(rules),
                        source_location: r.source_location,
                    }))))
                })
            }
            _ => None,
        };
        match new {
            Some(new) => out.get_or_insert_with(|| list[..i].to_vec()).extend(new),
            None => {
                if let Some(out) = &mut out {
                    out.push(rule.clone());
                }
            }
        }
    }
    out.map(|rules| CssRules::new(rules, &GUARD))
}

/// The condition a marked rule holds.
fn condition(c: &SupportsCondition) -> Option<&str> {
    match c {
        SupportsCondition::Parenthesized(c) => condition(c),
        SupportsCondition::Declaration(d) => d.0.trim_start().strip_prefix(MARK),
        _ => None,
    }
}

fn conditions(text: &str, url: &UrlExtraData) -> Option<ContainerConditions> {
    let context = style::parser::ParserContext::new(
        Origin::Author,
        url,
        Some(CssRuleType::Container),
        style_traits::ParsingMode::DEFAULT,
        QuirksMode::NoQuirks,
        Default::default(),
        None,
        None,
        Default::default(),
    );
    cssparser::Parser::new(text)
        .parse_entirely(|p| p.parse_comma_separated(|p| ContainerCondition::parse(&context, p)))
        .ok()
        .map(|c| ContainerConditions(ArcSlice::from_iter(c.into_iter())))
}

#[cfg(test)]
mod tests {
    use super::marked;

    #[test]
    fn cut_text_is_named_as_stylo_knows_it() {
        for (css, want) in [
            (
                "a{display:-webkit-box;-webkit-line-clamp:2}b{display:-webkit-box;display:flex}",
                "a{display:flow-root;line-clamp:2}b{display:-webkit-box;display:flex}",
            ),
            (
                "-webkit-line-clamp: 3; display: -webkit-inline-box !important",
                "line-clamp: 3; display: inline-block!important",
            ),
            (
                "@supports (-webkit-line-clamp:1) and (display: -webkit-box){}",
                "@supports (line-clamp:1) and (display: flow-root){}",
            ),
            (
                "a{content:\"-webkit-line-clamp:2\";--display:-webkit-box}",
                "a{content:\"-webkit-line-clamp:2\";--display:-webkit-box}",
            ),
            (
                ".display:hover{-webkit-line-clamp:var(--n)}",
                ".display:hover{line-clamp:var(--n)}",
            ),
        ] {
            let norm = |s: &str| s.replace(' ', "");
            assert_eq!(norm(&marked(css)), norm(want));
        }
    }

    #[test]
    fn container_rules_are_marked_and_nothing_else() {
        assert_eq!(
            marked("a{} @Container card (width > 1px) { b{} }"),
            "a{} @supports (--pageon-container: card (width > 1px) ){ b{} }"
        );
        for same in [
            "a{ content: '@container {' } /* @container x { */",
            "@container-x { }",
            "@container; a{}",
            "@container",
            "a{} @container x",
            "é @containeré{}",
            "container:hover { } a{ x: container }",
            "a{ container: b / c; container: b / size / size; container: / size; container: }",
            "a{ container: unset / size; container: b !x; my-container: b; --container: b }",
            "a{ b: 'container: c' } /* container: c */ container-name:x",
        ] {
            assert_eq!(marked(same), same);
        }
    }

    #[test]
    fn the_shorthand_is_written_as_its_two_properties() {
        for (css, longhands) in [
            (
                "a{ Container : b c / inline-size !important; container-x: y } @container b (width) {}",
                "a{ container-name:b c !important;container-type:inline-size !important; \
                 container-x: y } @supports (--pageon-container: b (width) ){}",
            ),
            (
                "color: red; /* é */ container: é",
                "color: red; /* é */ container-name:é;container-type:normal",
            ),
            (
                "a{container:inherit}",
                "a{container-name:inherit;container-type:inherit}",
            ),
        ] {
            assert_eq!(marked(css), longhands);
        }
    }
}
