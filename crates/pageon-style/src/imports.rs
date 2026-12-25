//! `@import`: an imported sheet takes the place of its rule, inside the blocks its layer and
//! conditions stand for. The document keeps the imported sheets by URL
//! ([`Dom::import`]) and notes those a sheet names that it does not have.

use cssparser::{ParseError, Parser, Token};
use pageon_dom::Dom;
use std::borrow::Cow;
use std::fmt::Write;
use std::ops::Range;
use url::Url;

/// Most bytes of imported CSS one sheet is given.
const MAX_BYTES: usize = 8 << 20;
/// Most imports put in place in one sheet, repeated ones counted each time.
const MAX_PLACED: usize = 1024;

/// An `@import` rule: where it and its URL are in the text, and its conditions.
struct Import {
    rule: Range<usize>,
    url_at: Range<usize>,
    url: String,
    layer: Option<String>,
    supports: Option<String>,
    media: String,
}

/// The `@import` rules of a sheet: only `@charset` and `@layer` statements may precede them.
fn rules(css: &str) -> Vec<Import> {
    let mut p = Parser::new(css);
    let begin = p.position();
    let mut found = Vec::new();
    loop {
        p.skip_whitespace();
        let start = p.slice_from(begin).len();
        let import = match p.next() {
            Ok(Token::CDO | Token::CDC) => continue,
            Ok(Token::AtKeyword(n)) if n.eq_ignore_ascii_case("import") => true,
            Ok(Token::AtKeyword(n))
                if n.eq_ignore_ascii_case("layer") || n.eq_ignore_ascii_case("charset") =>
            {
                false
            }
            _ => return found,
        };
        p.skip_whitespace();
        let from = p.slice_from(begin).len();
        let url = import
            .then(|| p.try_parse(|p| p.expect_url_or_string()).ok())
            .flatten();
        let url_at = from..p.slice_from(begin).len();
        let layer = p
            .try_parse(|p| {
                p.expect_ident_matching("layer")?;
                Ok::<_, ParseError<()>>(String::new())
            })
            .or_else(|_| p.try_parse(|p| function(p, "layer")))
            .ok();
        let supports = p.try_parse(|p| function(p, "supports")).ok();
        let media = p.position();
        let end = loop {
            let at = p.position();
            match p.next() {
                Ok(Token::Semicolon) => break at,
                Ok(Token::CurlyBracketBlock) => return found,
                Ok(_) => {}
                Err(_) => break p.position(),
            }
        };
        if let Some(url) = url {
            found.push(Import {
                rule: start..p.slice_from(begin).len(),
                url_at,
                url: url.to_string(),
                layer,
                supports,
                media: p.slice(media..end).trim().to_string(),
            });
        }
    }
}

/// The arguments of the function `name`.
fn function(p: &mut Parser<'_>, name: &str) -> Result<String, ParseError<()>> {
    p.expect_function_matching(name)?;
    p.parse_nested_block(|p| {
        let from = p.position();
        while p.next().is_ok() {}
        Ok(p.slice_from(from).trim().to_string())
    })
}

/// `css` with the URLs of its imports resolved against `base`, its own URL.
pub fn absolute<'a>(css: &'a str, base: &Url) -> Cow<'a, str> {
    let found = rules(css);
    if found.is_empty() {
        return Cow::Borrowed(css);
    }
    let mut out = String::with_capacity(css.len() + 64);
    let mut done = 0;
    for i in found {
        out.push_str(&css[done..i.url_at.start]);
        let url = resolved(&i.url, base).unwrap_or_default();
        let _ = cssparser::serialize_string(&url, &mut out);
        done = i.url_at.end;
    }
    out.push_str(&css[done..]);
    Cow::Owned(out)
}

/// `css`, loaded from `url`, as the document keeps an imported sheet.
pub fn imported(css: &str, url: &Url) -> String {
    balanced(&absolute(css, url))
}

fn resolved(url: &str, base: &Url) -> Option<String> {
    let mut u = base.join(url.trim()).ok()?;
    u.set_fragment(None);
    Some(u.into())
}

/// `css` with the sheets it imports in the place of their rules. `document` is the URL of the
/// document (relative URLs of a `<style>` resolve against its base).
pub fn placed<'a>(css: &'a str, document: &str, dom: &Dom) -> Cow<'a, str> {
    let found = rules(css);
    if found.is_empty() {
        return Cow::Borrowed(css);
    }
    let Ok(document) = Url::parse(document) else {
        return Cow::Borrowed(css);
    };
    let mut place = Place {
        dom,
        base: dom.base_url(&document),
        bytes: MAX_BYTES,
        placed: 0,
        inside: Vec::new(),
        out: String::with_capacity(css.len()),
    };
    place.sheet(css, found);
    Cow::Owned(place.out)
}

struct Place<'a> {
    dom: &'a Dom,
    base: Url,
    bytes: usize,
    placed: usize,
    /// The sheets around this one: none is imported into itself.
    inside: Vec<String>,
    out: String,
}

impl Place<'_> {
    fn sheet(&mut self, css: &str, found: Vec<Import>) {
        let mut done = 0;
        for i in found {
            self.out.push_str(&css[done..i.rule.start]);
            done = i.rule.end;
            let Some(url) = resolved(&i.url, &self.base) else {
                continue;
            };
            if self.inside.contains(&url) {
                continue;
            }
            let Some(text) = self.dom.import(&url).filter(|t| !t.is_empty()) else {
                continue;
            };
            if self.placed == MAX_PLACED || text.len() > self.bytes {
                continue;
            }
            self.placed += 1;
            self.bytes -= text.len();
            let mut blocks = 0;
            if let Some(l) = &i.layer {
                let _ = write!(self.out, "@layer {l}{{");
                blocks += 1;
            }
            if let Some(s) = &i.supports {
                let _ = write!(self.out, "@supports ({s}){{");
                blocks += 1;
            }
            if !i.media.is_empty() {
                let _ = write!(self.out, "@media {}{{", i.media);
                blocks += 1;
            }
            self.inside.push(url);
            self.sheet(text, rules(text));
            self.inside.pop();
            self.out.push('\n');
            self.out.extend(std::iter::repeat_n('}', blocks));
        }
        self.out.push_str(&css[done..]);
    }
}

/// `css` with its open blocks, strings and comments closed and closers of no block dropped, so
/// that it stays where it is put.
fn balanced(css: &str) -> String {
    let b = css.as_bytes();
    let mut out = String::with_capacity(css.len() + 8);
    let mut open: Vec<char> = Vec::new();
    let (mut i, mut done) = (0, 0);
    while i < b.len() {
        match b[i] {
            b'\\' => i += 1,
            b'/' if b.get(i + 1) == Some(&b'*') => match css[i + 2..].find("*/") {
                Some(end) => i += end + 3,
                None => {
                    out.push_str(&css[done..i]);
                    (i, done) = (b.len(), b.len());
                    break;
                }
            },
            q @ (b'"' | b'\'') => {
                i += 1;
                while i < b.len() && b[i] != q && b[i] != b'\n' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                if i >= b.len() {
                    // A last backslash would escape the closing quote.
                    let end = if i > b.len() { b.len() - 1 } else { b.len() };
                    out.push_str(&css[done..end]);
                    out.push(q as char);
                    (i, done) = (b.len(), b.len());
                    break;
                }
            }
            b'(' => {
                open.push(')');
                let name = i.checked_sub(3).map(|s| &b[s..i]);
                if name.is_some_and(|n| n.eq_ignore_ascii_case(b"url")) {
                    let rest = css[i + 1..].trim_start();
                    if !rest.starts_with(['"', '\'']) {
                        // An unquoted URL holds no blocks, strings or comments.
                        i += 1;
                        while i < b.len() && b[i] != b')' {
                            i += if b[i] == b'\\' { 2 } else { 1 };
                        }
                        continue;
                    }
                }
            }
            b'{' => open.push('}'),
            b'[' => open.push(']'),
            c @ (b'}' | b')' | b']') => {
                if open.last() == Some(&(c as char)) {
                    open.pop();
                } else if open.is_empty() {
                    out.push_str(&css[done..i]);
                    done = i + 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    out.push_str(css.get(done..).unwrap_or_default());
    if i > b.len() {
        // A last backslash would escape what follows.
        out.push(' ');
    }
    out.extend(open.into_iter().rev());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(sheets: &[(&str, &str)]) -> Dom {
        let mut dom = pageon_dom::parse_document("<p>", pageon_dom::ParseOptions::default());
        for (url, css) in sheets {
            let url = Url::parse(url).unwrap_or_else(|e| panic!("{e}"));
            let css = imported(css, &url);
            dom.set_import(url.into(), css);
        }
        dom
    }

    fn place(css: &str, dom: &Dom) -> String {
        let text = placed(css, "https://a.test/dir/", dom).into_owned();
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn an_import_takes_the_place_of_its_rule() {
        let mut dom = doc(&[
            ("https://a.test/dir/x.css", "p { color: red }"),
            ("https://a.test/n/y.css", "@import '../z.css'; b{}"),
            ("https://a.test/z.css", "i{}"),
        ]);
        for (css, want) in [
            ("@import 'x.css'; a{}", "p { color: red } a{}"),
            (
                "@charset 'u'; @layer a, b; @import URL( x.css ); a{}",
                "@charset 'u'; @layer a, b; p { color: red } a{}",
            ),
            (
                "/* c */ @import url('x.css') layer(l.m) supports(display: grid) print, screen;a{}",
                "/* c */ @layer l.m{@supports (display: grid){@media print, screen{p { color: red } }}}a{}",
            ),
            ("@import 'x.css' layer;", "@layer {p { color: red } }"),
            ("@import '/n/y.css#frag';", "i{} b{}"),
            ("a{} @import 'x.css';", "a{} @import 'x.css';"),
            (
                "@layer a {} @import 'x.css';",
                "@layer a {} @import 'x.css';",
            ),
            ("@import 'none.css'; a{}", "a{}"),
            ("@import; @import 'x.css';", "@import; p { color: red }"),
        ] {
            assert_eq!(place(css, &dom), want, "{css}");
        }
        assert_eq!(dom.take_imports(), ["https://a.test/dir/none.css"]);
        assert!(dom.take_imports().is_empty(), "asked for once");
    }

    /// A sheet put inside a block stays there, however broken it is.
    #[test]
    fn a_broken_sheet_stays_in_its_place() {
        for broken in [
            "} .o{}",
            "a{",
            "a{b:c(",
            "a[",
            "a{} /* open",
            "a{content:\"open",
            "a{content:'open\\",
            "a\\",
            "a{b:url(x{",
            "a{b:url( 'x{",
            "a{b:url(x\\",
            "a{ ( } )",
            "@media x{ a{} }}} b{}",
            "a{b:']'",
            "é} ü{\\é",
            "a{b:'x\n } .o{}",
            ")]}",
            "url(",
            "\\",
            "\"",
            "/*",
        ] {
            let css = format!("@media print{{{}}}.after{{}}", balanced(broken));
            let mut p = Parser::new(&css);
            let mut tops = Vec::new();
            while let Ok(t) = p.next() {
                tops.push(format!("{t:?}"));
            }
            assert_eq!(tops.len(), 6, "{broken} -> {css}: {tops:?}");
            assert!(tops[4].contains("after"), "{broken}: {tops:?}");
        }
    }

    #[test]
    fn imports_that_repeat_or_multiply_end() {
        let dom = doc(&[
            ("https://a.test/a.css", "@import 'b.css'; .a{}"),
            (
                "https://a.test/b.css",
                "@import 'a.css'; @import 'b.css'; .b{}",
            ),
        ]);
        assert_eq!(place("@import '/a.css'; p{}", &dom), ".b{} .a{} p{}");
        let sheets: Vec<(String, String)> = (0..40)
            .map(|i| {
                let next = i + 1;
                (
                    format!("https://a.test/{i}.css"),
                    format!("@import '{next}.css'; @import '{next}.css?'; @import '{next}.css'; .x{i}{{}}"),
                )
            })
            .collect();
        let sheets: Vec<(&str, &str)> = sheets.iter().map(|(a, b)| (&**a, &**b)).collect();
        let text = place("@import '/0.css'; p{}", &doc(&sheets));
        assert!(
            text.len() < 64 << 10 && text.ends_with("p{}"),
            "{}",
            text.len()
        );
    }
}
