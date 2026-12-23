//! `No-Vary-Search` (draft-ietf-httpbis-no-vary-search, in the RFC Editor queue): which
//! query parameters, and whether their order, a stored response does not vary on. The cache
//! reuses a response for another URL that is equivalent under its config, so a link with a
//! different `utm_source` hits the page already loaded.
//!
//! The field is a structured dictionary (RFC 9651): `key-order` (boolean), and either
//! `params` or `except` (an inner list of strings). Anything malformed, of the wrong type, or
//! both `params` and `except` gives the default config: the query must match exactly.

/// What a stored response says about its URL's query.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Config {
    /// Parameter order does not matter (`key-order`).
    key_order: bool,
    /// Which parameters are compared.
    params: Params,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Params {
    /// Every parameter except these (`params=(...)`; empty is the default).
    Ignore(Vec<String>),
    /// Only these (`except=(...)`).
    Keep(Vec<String>),
}

impl Default for Params {
    fn default() -> Self {
        Self::Ignore(Vec::new())
    }
}

impl Config {
    /// The config of a response's `No-Vary-Search` field values (combined in order).
    pub(crate) fn of(headers: &[(String, String)]) -> Self {
        let values: Vec<&str> = headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case("no-vary-search"))
            .map(|(_, v)| v.as_str())
            .collect();
        if values.is_empty() {
            return Self::default();
        }
        parse(&values.join(", ")).unwrap_or_default()
    }

    /// Whether this is the default (exact query match), which needs no lookup by path.
    pub(crate) fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Whether `a` and `b` are the same URL under this config: everything before the query
    /// equal (fragments ignored), and the queries equal after dropping the parameters it does
    /// not vary on and, with `key-order`, sorting by name.
    pub(crate) fn equivalent(&self, a: &str, b: &str) -> bool {
        let ((base_a, query_a), (base_b, query_b)) = (split(a), split(b));
        if base_a != base_b {
            return false;
        }
        if self.is_default() {
            return query_a == query_b;
        }
        self.pairs(query_a) == self.pairs(query_b)
    }

    fn pairs(&self, query: Option<&str>) -> Vec<(String, String)> {
        let mut pairs: Vec<(String, String)> =
            url::form_urlencoded::parse(query.unwrap_or("").as_bytes())
                .filter(|(name, _)| match &self.params {
                    Params::Ignore(names) => !names.iter().any(|n| n == name),
                    Params::Keep(names) => names.iter().any(|n| n == name),
                })
                .map(|(n, v)| (n.into_owned(), v.into_owned()))
                .collect();
        if self.key_order {
            // "Code unit less than": UTF-16 order, which differs from `str` order above U+FFFF.
            pairs.sort_by(|(x, _), (y, _)| x.encode_utf16().cmp(y.encode_utf16()));
        }
        pairs
    }
}

/// The URL before its query, and its query (`None` without `?`); the fragment dropped.
pub(crate) fn split(url: &str) -> (&str, Option<&str>) {
    let url = url.split_once('#').map_or(url, |(u, _)| u);
    match url.split_once('?') {
        Some((base, query)) => (base, Some(query)),
        None => (url, None),
    }
}

/// A header string as a query name: `+` is a space, then percent-decoded as UTF-8.
fn decode_name(s: &str) -> String {
    let plus = s.replace('+', " ");
    percent_encoding::percent_decode_str(&plus)
        .decode_utf8_lossy()
        .into_owned()
}

fn parse(value: &str) -> Option<Config> {
    let mut key_order = None;
    let mut params = None;
    let mut except = None;
    for (key, member) in Parser::new(value).dictionary()? {
        match key.as_str() {
            "key-order" => key_order = Some(member),
            "params" => params = Some(member),
            "except" => except = Some(member),
            _ => {}
        }
    }
    let strings = |m: Member| match m {
        Member::Inner(items) => items
            .into_iter()
            .map(|i| match i {
                Bare::Str(s) => Some(decode_name(&s)),
                _ => None,
            })
            .collect::<Option<Vec<_>>>(),
        Member::Item(_) => None,
    };
    let key_order = match key_order {
        None => false,
        Some(Member::Item(Bare::Bool(b))) => b,
        Some(_) => return None,
    };
    let params = match (params, except) {
        (Some(_), Some(_)) => return None,
        (Some(p), None) => Params::Ignore(strings(p)?),
        (None, Some(e)) => Params::Keep(strings(e)?),
        (None, None) => Params::default(),
    };
    Some(Config { key_order, params })
}

#[derive(Debug)]
enum Member {
    Item(Bare),
    Inner(Vec<Bare>),
}

/// A bare item; only the types the field uses are kept.
#[derive(Debug)]
enum Bare {
    Bool(bool),
    Str(String),
    Other,
}

/// An RFC 9651 dictionary parser, strict as the RFC asks; parameters are parsed and dropped.
struct Parser<'a> {
    s: &'a [u8],
    i: usize,
}

impl<'a> Parser<'a> {
    fn new(s: &'a str) -> Self {
        Self {
            s: s.as_bytes(),
            i: 0,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }

    fn eat(&mut self, c: u8) -> bool {
        let hit = self.peek() == Some(c);
        self.i += usize::from(hit);
        hit
    }

    fn skip(&mut self, ows: bool) {
        while matches!(self.peek(), Some(b' ')) || (ows && self.peek() == Some(b'\t')) {
            self.i += 1;
        }
    }

    fn dictionary(mut self) -> Option<Vec<(String, Member)>> {
        let mut out: Vec<(String, Member)> = Vec::new();
        self.skip(false);
        while self.peek().is_some() {
            let key = self.key()?;
            let member = if self.eat(b'=') {
                self.member()?
            } else {
                self.params()?;
                Member::Item(Bare::Bool(true))
            };
            out.retain(|(k, _)| *k != key);
            out.push((key, member));
            self.skip(true);
            if self.peek().is_none() {
                break;
            }
            if !self.eat(b',') {
                return None;
            }
            self.skip(true);
            self.peek()?;
        }
        Some(out)
    }

    fn key(&mut self) -> Option<String> {
        let start = self.i;
        if !matches!(self.peek()?, b'a'..=b'z' | b'*') {
            return None;
        }
        while matches!(
            self.peek(),
            Some(b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' | b'.' | b'*')
        ) {
            self.i += 1;
        }
        Some(String::from_utf8_lossy(&self.s[start..self.i]).into_owned())
    }

    fn member(&mut self) -> Option<Member> {
        if self.eat(b'(') {
            let mut items = Vec::new();
            loop {
                self.skip(false);
                if self.eat(b')') {
                    self.params()?;
                    return Some(Member::Inner(items));
                }
                items.push(self.bare()?);
                self.params()?;
                if !matches!(self.peek()?, b' ' | b')') {
                    return None;
                }
            }
        }
        let item = self.bare()?;
        self.params()?;
        Some(Member::Item(item))
    }

    fn params(&mut self) -> Option<()> {
        while self.eat(b';') {
            self.skip(false);
            self.key()?;
            if self.eat(b'=') {
                self.bare()?;
            }
        }
        Some(())
    }

    fn bare(&mut self) -> Option<Bare> {
        let c = self.peek()?;
        match c {
            b'"' => {
                self.i += 1;
                let mut out = String::new();
                loop {
                    match self.peek()? {
                        b'\\' => {
                            self.i += 1;
                            let e = self.peek()?;
                            if e != b'"' && e != b'\\' {
                                return None;
                            }
                            out.push(e as char);
                        }
                        b'"' => {
                            self.i += 1;
                            return Some(Bare::Str(out));
                        }
                        0x20..=0x7e => out.push(self.peek()? as char),
                        _ => return None,
                    }
                    self.i += 1;
                }
            }
            b'?' => {
                self.i += 1;
                let b = match self.peek()? {
                    b'0' => false,
                    b'1' => true,
                    _ => return None,
                };
                self.i += 1;
                Some(Bare::Bool(b))
            }
            b'-' | b'0'..=b'9' | b'@' => {
                self.i += 1;
                let start = self.i;
                while matches!(self.peek(), Some(b'0'..=b'9' | b'.')) {
                    self.i += 1;
                }
                let digits = &self.s[start..self.i];
                (c.is_ascii_digit() || digits.first().is_some_and(u8::is_ascii_digit))
                    .then_some(Bare::Other)
            }
            b':' => {
                self.i += 1;
                while matches!(self.peek()?, b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'+' | b'/' | b'=')
                {
                    self.i += 1;
                }
                self.eat(b':').then_some(Bare::Other)
            }
            b'%' => {
                self.i += 1;
                if !self.eat(b'"') {
                    return None;
                }
                while self.peek()? != b'"' {
                    self.i += 1;
                }
                self.i += 1;
                Some(Bare::Other)
            }
            b'A'..=b'Z' | b'a'..=b'z' | b'*' => {
                self.i += 1;
                while matches!(
                    self.peek(),
                    Some(
                        b'A'..=b'Z'
                        | b'a'..=b'z'
                        | b'0'..=b'9'
                        | b':'
                        | b'/'
                        | b'!'
                        | b'#'
                        | b'$'
                        | b'%'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~',
                    )
                ) {
                    self.i += 1;
                }
                Some(Bare::Other)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(v: &str) -> Config {
        Config::of(&[("No-Vary-Search".into(), v.into())])
    }

    #[test]
    fn the_field_parses_strictly_and_falls_back_to_the_default() {
        assert!(config(r#"params=("utm_source" "ref")"#) != Config::default());
        assert!(config("key-order").key_order);
        assert!(config("key-order=?1, unknown=tok;a=1").key_order);
        // Wrong types, both params and except, tokens for names, trailing comma, bad strings.
        for v in [
            r#"key-order="yes""#,
            "params=?1",
            "params=(a)",
            r#"params=("a"), except=("b")"#,
            r#"except="b""#,
            "key-order,",
            r#"params=("a)"#,
            r#"params=("é")"#,
            "Key-Order",
        ] {
            assert!(config(v).is_default(), "{v}");
        }
        assert!(Config::of(&[]).is_default());
    }

    #[test]
    fn urls_are_equivalent_as_the_draft_tables_say() {
        let p = config(r#"params=("utm_source" "a b")"#);
        assert!(p.equivalent("https://s/p?x=1&utm_source=mail", "https://s/p?x=1"));
        assert!(p.equivalent("https://s/p?x=1&a+b=2", "https://s/p?x=1&a%20b=3"));
        assert!(!p.equivalent("https://s/p?x=1", "https://s/p?x=2"));
        assert!(!p.equivalent("https://s/p?x=1", "https://s/q?x=1"));
        assert!(!p.equivalent("https://s/p?x=1&y=2", "https://s/p?y=2&x=1"));
        assert!(
            config(r#"key-order, params=("t")"#)
                .equivalent("https://s/p?x=1&y=2&t=9#frag", "https://s/p?y=2&x=1")
        );
        let keep = config(r#"except=("id")"#);
        assert!(keep.equivalent("https://s/p?id=7&sid=1", "https://s/p?sid=2&id=7"));
        assert!(!keep.equivalent("https://s/p?id=7", "https://s/p?id=8"));
        assert!(config("except=()").equivalent("https://s/p?a=1", "https://s/p"));
        // Decoded comparison: invalid UTF-8 is U+FFFD either way.
        assert!(
            config(r#"params=("z")"#).equivalent("https://s/p?a=%f6", "https://s/p?a=%ef%bf%bd")
        );
        // The default compares raw queries: `?` and none differ.
        let d = Config::default();
        assert!(!d.equivalent("https://s/p?", "https://s/p"));
        assert!(d.equivalent("https://s/p?a=1#x", "https://s/p?a=1"));
    }
}
