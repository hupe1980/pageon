//! Credentials in URL parameters: reset and magic-link tokens, OAuth codes, signed-URL
//! signatures, session ids. Their values are replaced wherever a URL or URL-encoded text
//! appears, so views and recordings never carry them.

use std::borrow::Cow;

/// What replaces a value.
pub const REDACTED: &str = "[redacted]";

/// Shortest value looked for in base64: what is left of a shorter one there fits other text.
const MIN_BASE64: usize = 6;

/// How `value` may stand in a text: as it is, as forms, `encodeURIComponent` and the URL parser
/// write it, and inside base64, where it reads in three ways, by where it begins. The longest
/// first, so that none leaves the rest of another behind.
pub fn spellings(value: &str) -> Vec<String> {
    use base64::Engine as _;
    if value.is_empty() {
        return Vec::new();
    }
    let form: String = url::form_urlencoded::byte_serialize(value.as_bytes()).collect();
    let spaced = form.replace('+', "%20");
    // What `encodeURIComponent` leaves as it is, beyond a form's `*-._`.
    let component = ["!", "'", "(", ")", "~"]
        .iter()
        .fold(spaced.clone(), |s, c| {
            s.replace(&format!("%{:02X}", c.as_bytes()[0]), c)
        });
    let mut all = vec![value.to_string(), form, spaced, component];
    if value.len() >= MIN_BASE64 {
        for before in 0..3 {
            let mut bytes = vec![0; before];
            bytes.extend_from_slice(value.as_bytes());
            // Only the characters that hold nothing but bits of the value.
            let (from, to) = ((before * 8).div_ceil(6), bytes.len() * 8 / 6);
            for engine in [
                base64::engine::general_purpose::STANDARD_NO_PAD,
                base64::engine::general_purpose::URL_SAFE_NO_PAD,
            ] {
                all.push(engine.encode(&bytes)[from..to].to_string());
            }
        }
    }
    all.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    all.dedup();
    all
}

/// Values shorter than this are left alone: credentials are long, and a script's
/// `a?key=b:c` stays intact.
const MIN_VALUE: usize = 8;

/// Parts of a parameter name that make it a credential.
const CONTAINS: &[&str] = &[
    "token",
    "secret",
    "passw",
    "signature",
    "credential",
    "session",
    "apikey",
    "api_key",
    "api-key",
];

/// Whole parameter names that are credentials.
const EXACT: &[&str] = &[
    "code",
    "key",
    "sig",
    "sid",
    "auth",
    "authorization",
    "jwt",
    "ticket",
    "otp",
    "pwd",
    "phpsessid",
];

/// Whether a field of this name holds a credential.
pub fn is_credential(name: &str) -> bool {
    is_credential_name(name.as_bytes())
}

fn is_credential_name(name: &[u8]) -> bool {
    if name.is_empty() || name.len() > 64 {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    let Ok(lower) = std::str::from_utf8(&lower) else {
        return false;
    };
    EXACT.contains(&lower) || CONTAINS.iter().any(|c| lower.contains(c))
}

fn name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'[' | b']')
}

fn value_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'%' | b'+' | b'/' | b'=')
}

/// `text` with the value of every credential parameter (`?token=…`, `&code=…`, `;jsessionid=…`,
/// or a parameter at the start, as in a form body) replaced by `[redacted]`. A value counts
/// when it has at least 8 URL characters. Idempotent.
pub fn redact_params(text: &str) -> Cow<'_, str> {
    let b = text.as_bytes();
    let mut out: Option<String> = None;
    let mut copied = 0;
    let mut i = 0;
    while let Some(off) = memchr(b'=', &b[i..]) {
        let eq = i + off;
        let mut start = eq;
        while start > 0 && name_byte(b[start - 1]) {
            start -= 1;
        }
        // A parameter starts the text or follows `?`, `&` or `;` (a path parameter). Code is
        // not a URL: `a && x=…`, `;this.x=…` (a dotted name) and `x=f(…)` are left alone.
        let boundary = start == 0
            || match b[start - 1] {
                b'?' => true,
                b'&' => start < 2 || b[start - 2] != b'&',
                b';' => !b[start..eq].contains(&b'.'),
                _ => false,
            };
        let mut end = eq + 1;
        while end < b.len() && value_byte(b[end]) {
            end += 1;
        }
        let call = b.get(end) == Some(&b'(');
        if boundary && !call && end - (eq + 1) >= MIN_VALUE && is_credential_name(&b[start..eq]) {
            let o = out.get_or_insert_with(|| String::with_capacity(text.len()));
            o.push_str(&text[copied..=eq]);
            o.push_str(REDACTED);
            copied = end;
        }
        i = end.max(eq + 1);
    }
    match out {
        None => Cow::Borrowed(text),
        Some(mut o) => {
            o.push_str(&text[copied..]);
            Cow::Owned(o)
        }
    }
}

/// Whether a recorded URL answers a request: equal, or equal once both are redacted (the
/// recording keeps the redacted form; the page may rebuild the real one).
pub(crate) fn same_url(recorded: &str, requested: &str) -> bool {
    recorded == requested || redact_params(recorded) == redact_params(requested)
}

fn memchr(needle: u8, hay: &[u8]) -> Option<usize> {
    hay.iter().position(|&b| b == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_is_found_in_every_spelling() {
        use base64::Engine as _;
        let value = "p@ss w0rd~!?";
        let hidden = |mut text: String| {
            for s in spellings(value) {
                text = text.replace(&s, "*");
            }
            text
        };
        for engine in [
            base64::engine::general_purpose::STANDARD,
            base64::engine::general_purpose::URL_SAFE,
        ] {
            for before in ["", "a", "ab", "user:", "{\"pw\":\""] {
                let text = engine.encode(format!("{before}{value}\"}}"));
                assert!(hidden(text.clone()).contains('*'), "{before}: {text}");
            }
        }
        for text in [
            "p@ss w0rd~!?",
            "p%40ss+w0rd%7E%21%3F",
            "p%40ss%20w0rd%7E%21%3F",
            "p%40ss%20w0rd~!%3F",
        ] {
            assert_eq!(hidden(text.into()), "*");
        }
        assert_eq!(hidden("other text".into()), "other text");
        assert!(spellings("").is_empty());
        assert!(!spellings("abc").contains(&"YWJj".to_string()));
    }

    #[test]
    fn credential_values_are_redacted() {
        let r = |s| redact_params(s).into_owned();
        assert_eq!(
            r("https://a.test/reset?token=abc123def456&lang=en"),
            "https://a.test/reset?token=[redacted]&lang=en"
        );
        assert_eq!(
            r("/cb?state=xyz12345678&code=4/0AX4XfWh-Q#top"),
            "/cb?state=xyz12345678&code=[redacted]#top"
        );
        assert_eq!(
            r("<a href=\"/f?X-Amz-Signature=ab12cd34ef56&amp;X-Amz-Credential=AKIA1234%2F2026\">"),
            "<a href=\"/f?X-Amz-Signature=[redacted]&amp;X-Amz-Credential=[redacted]\">"
        );
        assert_eq!(
            r("/x;jsessionid=0123456789ABCDEF?a=1"),
            "/x;jsessionid=[redacted]?a=1"
        );
        assert_eq!(
            r("password=hunter2hunter2&user=ada"),
            "password=[redacted]&user=ada"
        );
    }

    #[test]
    fn other_text_is_left_alone() {
        for s in [
            "/search?q=tokenization+guide&page=2",
            "/x?code=12&key=en",
            "n?key=r:i",
            "author=someone-famous",
            "monkey=bananas123",
            "a=b",
            "",
            "token=",
            "?token=[redacted]",
            "e7=1;this.initializeSessionAttributes=function(e){}",
            "a&&sessionToken=somefunction",
            "?x=1&sessionToken=makeToken(x)",
        ] {
            assert!(matches!(redact_params(s), Cow::Borrowed(_)), "{s}");
        }
    }

    #[test]
    fn it_is_idempotent() {
        let once =
            redact_params("?access_token=eyJhbGciOiJIUzI1NiJ9.e30.x&sig=abcdefgh123").into_owned();
        assert_eq!(redact_params(&once), once.as_str());
        assert_eq!(once, "?access_token=[redacted]&sig=[redacted]");
    }
}
