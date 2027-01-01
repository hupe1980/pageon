//! A block of declarations that a script reads and writes (CSSOM §6.6), as Stylo parses it: a
//! value the engine does not take changes nothing, and shorthands agree with their longhands.

use std::sync::LazyLock;

use cssparser::ToCss;
use style::context::QuirksMode;
use style::properties::{
    Importance, LonghandId, PropertyDeclarationBlock, PropertyDeclarationId, PropertyId,
    ShorthandId, SourcePropertyDeclaration, parse_one_declaration_into, parse_style_attribute,
};
use style::selector_parser::SelectorParser;
use style::servo_arc::Arc;
use style::stylesheets::{CssRuleType, Origin, UrlExtraData};
use style_traits::ParsingMode;

/// Addresses are written as they were read, so nothing is resolved against this one.
static BASE: LazyLock<Option<UrlExtraData>> =
    LazyLock::new(|| Some(UrlExtraData(Arc::new(url::Url::parse("about:blank").ok()?))));

/// The longhands in alphabetical order, as a computed style lists them.
static LONGHANDS: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
    let mut names: Vec<&str> = ShorthandId::All
        .longhands()
        .chain([LonghandId::Direction, LonghandId::UnicodeBidi])
        .map(|l| l.name())
        .filter(|n| PropertyId::parse_enabled_for_all_content(n).is_ok())
        .collect();
    names.sort_unstable();
    names.dedup();
    names
});

/// The names of the properties in a computed style.
pub fn longhands() -> &'static [&'static str] {
    &LONGHANDS
}

/// A list of selectors as a rule writes it, or `None` when it does not parse.
pub fn selector_text(selectors: &str) -> Option<String> {
    let url = BASE.as_ref()?;
    let list = SelectorParser::parse_author_origin_no_namespace(selectors, url).ok()?;
    Some(list.to_css_string())
}

/// Declarations as in a `style` attribute or between the braces of a rule.
#[derive(Clone, Debug, Default)]
pub struct Declarations(PropertyDeclarationBlock);

impl Declarations {
    /// Reads `text`; what does not parse is left out.
    pub fn parse(text: &str) -> Self {
        BASE.as_ref().map_or_else(Self::default, |url| {
            Self(parse_style_attribute(
                &crate::containers::marked(text),
                url,
                None,
                QuirksMode::NoQuirks,
                CssRuleType::Style,
            ))
        })
    }

    /// How many longhands and custom properties are declared.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether nothing is declared.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The name of the declaration at `i`.
    pub fn name(&self, i: usize) -> Option<String> {
        Some(match self.0.declarations().get(i)?.id() {
            PropertyDeclarationId::Longhand(l) => l.name().to_owned(),
            PropertyDeclarationId::Custom(n) => format!("--{n}"),
        })
    }

    /// The value of a property, a shorthand too; empty when it is not declared.
    pub fn value(&self, name: &str) -> String {
        let mut out = String::new();
        if let Ok(id) = PropertyId::parse_enabled_for_all_content(name)
            && self.0.property_value_to_css(&id, &mut out).is_err()
        {
            out.clear();
        }
        out
    }

    /// Whether a property is `!important`.
    pub fn important(&self, name: &str) -> bool {
        PropertyId::parse_enabled_for_all_content(name)
            .is_ok_and(|id| self.0.property_priority(&id).important())
    }

    /// Declares `name` as `value`; an empty value removes it. Returns whether this changed the
    /// block: an unknown name or a value that does not parse does not.
    pub fn set(&mut self, name: &str, value: &str, important: bool) -> bool {
        if value.trim().is_empty() {
            return self.remove(name);
        }
        let (Ok(id), Some(url)) = (
            PropertyId::parse_enabled_for_all_content(name),
            BASE.as_ref(),
        ) else {
            return false;
        };
        let value = match name {
            "display" => crate::containers::legacy_box(value.trim()).unwrap_or(value),
            _ => value,
        };
        let mut read = SourcePropertyDeclaration::default();
        if parse_one_declaration_into(
            &mut read,
            id,
            value,
            Origin::Author,
            url,
            None,
            ParsingMode::DEFAULT,
            QuirksMode::NoQuirks,
            CssRuleType::Style,
        )
        .is_err()
        {
            return false;
        }
        let importance = if important {
            Importance::Important
        } else {
            Importance::Normal
        };
        let mut updates = Default::default();
        let changed = self.0.prepare_for_update(&read, importance, &mut updates);
        if changed {
            self.0.update(read.drain(), importance, &mut updates);
        }
        changed
    }

    /// Removes a property and, for a shorthand, its longhands. Returns whether it was there.
    pub fn remove(&mut self, name: &str) -> bool {
        let Ok(id) = PropertyId::parse_enabled_for_all_content(name) else {
            return false;
        };
        let Some(first) = self.0.first_declaration_to_remove(&id) else {
            return false;
        };
        self.0.remove_property(&id, first);
        true
    }

    /// The block as text.
    pub fn css(&self) -> String {
        let mut out = String::new();
        if self.0.to_css(&mut out).is_err() {
            out.clear();
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_that_does_not_parse_changes_nothing() {
        let mut d = Declarations::parse("color: red; width: 5px");
        for (name, value) in [
            ("width", "NaNpx"),
            ("color", "red; display: none"),
            ("color", "blue !important"),
            ("display", "-ms-grid"),
            ("no-such-thing", "1"),
        ] {
            assert!(!d.set(name, value, false), "{name}: {value}");
        }
        assert_eq!(d.css(), "color: red; width: 5px;");
    }

    #[test]
    fn shorthands_and_longhands_agree() {
        let mut d = Declarations::default();
        assert!(d.set("margin", "1px 2px", false));
        assert_eq!((d.value("margin-left"), d.len()), ("2px".into(), 4));
        assert!(d.set("margin-left", "3px", true));
        assert_eq!(d.value("margin"), "");
        assert!(d.important("margin-left") && !d.important("margin-top"));
        assert!(d.remove("margin") && d.is_empty());
    }

    #[test]
    fn addresses_and_custom_properties_stay_as_written() {
        let mut d = Declarations::parse("--My-Gap: 4px; background-image: url(a/b.png)");
        assert_eq!(d.value("--My-Gap").trim(), "4px");
        assert_eq!(d.value("background-image"), "url(\"a/b.png\")");
        assert_eq!(d.name(0).as_deref(), Some("--My-Gap"));
        assert!(d.set("--my-gap", "1px", false));
        assert_eq!(d.len(), 3);
    }

    #[test]
    fn a_computed_style_lists_longhands_only() {
        let all = longhands();
        assert!(all.len() > 150, "{}", all.len());
        assert!(all.contains(&"direction") && all.contains(&"display"));
        assert!(!all.contains(&"margin") && all.is_sorted());
    }
}
