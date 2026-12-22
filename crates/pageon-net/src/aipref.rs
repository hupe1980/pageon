//! AI usage preferences (IETF aipref, draft-ietf-aipref-vocab-09): a `Content-Usage` value is
//! an RFC 9651 Dictionary whose keys are categories (`train-ai`, `ai-use`, `search`) and whose
//! values are the Tokens `y` or `n`. Anything else is "unknown", never an error: an absent key,
//! a non-Token value, another Token, or a Dictionary that does not parse.

/// The AI Use category: using an asset as input to a generative AI model, other than input the
/// user chose. A crawl for agents falls under it.
pub const AI_USE: &str = "ai-use";

/// The preference `value` states for `category`: `Some(true)` allowed (`y`), `Some(false)`
/// disallowed (`n`), `None` unknown. Duplicate keys: the last wins; parameters are ignored.
pub fn preference(value: &str, category: &str) -> Option<bool> {
    let members = parse(value)?;
    let (_, item) = members.into_iter().rev().find(|(k, _)| k == category)?;
    match item.as_deref() {
        Some("y") => Some(true),
        Some("n") => Some(false),
        _ => None,
    }
}

/// Whether any of the statements disallows `category` (most restrictive wins, vocab-09 5.1).
pub fn disallows<'a>(statements: impl IntoIterator<Item = &'a str>, category: &str) -> bool {
    statements
        .into_iter()
        .any(|s| preference(s, category) == Some(false))
}

/// The members of a Dictionary: key and, when the value is a Token, the Token. `None` when the
/// value does not parse as a Dictionary.
fn parse(input: &str) -> Option<Vec<(String, Option<String>)>> {
    let b = input.as_bytes();
    let mut i = skip_sp(b, 0);
    let mut out = Vec::new();
    if i == b.len() {
        return Some(out);
    }
    loop {
        let (key, next) = key(b, i)?;
        i = next;
        let mut token = None;
        if b.get(i) == Some(&b'=') {
            let (t, next) = bare_item(b, i + 1)?;
            token = t;
            i = next;
        }
        i = parameters(b, i)?;
        out.push((key, token));
        i = skip_ows(b, i);
        if i == b.len() {
            return Some(out);
        }
        if b[i] != b',' {
            return None;
        }
        i = skip_ows(b, i + 1);
        if i == b.len() {
            return None; // a trailing comma
        }
    }
}

fn skip_sp(b: &[u8], mut i: usize) -> usize {
    while b.get(i) == Some(&b' ') {
        i += 1;
    }
    i
}

fn skip_ows(b: &[u8], mut i: usize) -> usize {
    while matches!(b.get(i), Some(b' ' | b'\t')) {
        i += 1;
    }
    i
}

fn key(b: &[u8], i: usize) -> Option<(String, usize)> {
    let first = *b.get(i)?;
    if !(first.is_ascii_lowercase() || first == b'*') {
        return None;
    }
    let mut j = i + 1;
    while let Some(&c) = b.get(j) {
        if c.is_ascii_lowercase() || c.is_ascii_digit() || b"_-.*".contains(&c) {
            j += 1;
        } else {
            break;
        }
    }
    Some((String::from_utf8_lossy(&b[i..j]).into_owned(), j))
}

/// A bare item; returns the Token when it is one.
fn bare_item(b: &[u8], i: usize) -> Option<(Option<String>, usize)> {
    let c = *b.get(i)?;
    if c.is_ascii_alphabetic() || c == b'*' {
        let mut j = i + 1;
        while let Some(&c) = b.get(j) {
            if c.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~:/".contains(&c) {
                j += 1;
            } else {
                break;
            }
        }
        return Some((Some(String::from_utf8_lossy(&b[i..j]).into_owned()), j));
    }
    let end = match c {
        b'"' => {
            let mut j = i + 1;
            loop {
                match *b.get(j)? {
                    b'\\' => j += 2,
                    b'"' => break j + 1,
                    0x20..=0x7e => j += 1,
                    _ => return None,
                }
            }
        }
        b':' => {
            let close = b[i + 1..].iter().position(|&x| x == b':')?;
            i + close + 2
        }
        b'?' => match b.get(i + 1) {
            Some(b'0' | b'1') => i + 2,
            _ => return None,
        },
        b'-' | b'0'..=b'9' => {
            let mut j = i + 1;
            while matches!(b.get(j), Some(b'0'..=b'9' | b'.')) {
                j += 1;
            }
            j
        }
        _ => return None,
    };
    Some((None, end))
}

fn parameters(b: &[u8], mut i: usize) -> Option<usize> {
    while b.get(i) == Some(&b';') {
        i = skip_sp(b, i + 1);
        let (_, next) = key(b, i)?;
        i = next;
        if b.get(i) == Some(&b'=') {
            i = bare_item(b, i + 1)?.1;
        }
    }
    Some(i)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vocab_09_examples() {
        assert_eq!(preference("train-ai=y, search=n", "search"), Some(false));
        assert_eq!(preference("train-ai=y, search=n", "train-ai"), Some(true));
        assert_eq!(preference("train-ai=n", AI_USE), None, "absent is unknown");
        // Parameters are ignored; the last duplicate wins.
        assert_eq!(
            preference("train-ai;allow=n, train-ai=y", "train-ai"),
            Some(true)
        );
        assert_eq!(preference("ai-use=n, ai-use=y", AI_USE), Some(true));
        assert_eq!(preference("ai-use=y, ai-use=n", AI_USE), Some(false));
        // Not Tokens, or other Tokens: unknown, not errors.
        for v in [
            "ai-use",
            "ai-use=\"n\"",
            "ai-use=?0",
            "ai-use=0",
            "ai-use=no",
            "ai-use=:bg==:",
        ] {
            assert_eq!(preference(v, AI_USE), None, "{v}");
        }
        // The 6.5.1 example: every value is unknown.
        let v = "train-ai=y, train-ai, search=n, search=\"n\"";
        assert_eq!(preference(v, "train-ai"), None);
        assert_eq!(preference(v, "search"), None);
        // A Dictionary that fails to parse: unknown (uppercase keys, a trailing comma).
        for v in ["AI-USE=n", "ai-use=n,", "ai-use=n;;", "ai-use=n x"] {
            assert_eq!(preference(v, AI_USE), None, "{v}");
        }
        assert_eq!(preference("  search=y,\tai-use=n", AI_USE), Some(false));
    }

    #[test]
    fn most_restrictive_wins() {
        assert!(disallows(["ai-use=y", "ai-use=n"], AI_USE));
        assert!(!disallows(["ai-use=y", "train-ai=n", "garbage"], AI_USE));
        assert!(!disallows([], AI_USE));
    }
}
