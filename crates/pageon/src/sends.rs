//! What a write sends, for the person who is asked about it: names and values of forms, JSON
//! and multipart bodies, text as text, anything else by type and size.

use std::fmt;

use pageon_env::{Request, Sends};
use serde::de::{DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};

/// Larger bodies are told by their size only.
const MAX_BODY: usize = 1 << 20;
/// Most fields that are kept.
const MAX_FIELDS: usize = 200;
/// Most characters of a value, and of a name.
const MAX_VALUE: usize = 200;
const MAX_NAME: usize = 80;

/// Reads what `req` sends; `hide` puts handles in place of secrets.
pub(crate) fn read(req: &Request, hide: &dyn Fn(&str) -> String) -> Sends {
    let body = req.body.as_slice();
    let mut out = Sends::default();
    if body.is_empty() {
        return out;
    }
    let kind = req
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .map_or("", |(_, v)| v.as_str());
    let essence = kind.split(';').next().unwrap_or_default().trim();
    let essence = essence.to_ascii_lowercase();
    let text = std::str::from_utf8(body)
        .ok()
        .filter(|t| body.len() <= MAX_BODY && !t.contains('\0'));
    let mut fields = Fields {
        out: &mut out,
        hide,
    };
    let read = if body.len() > MAX_BODY {
        false
    } else if essence == "multipart/form-data" {
        multipart(kind, body, &mut fields).is_some()
    } else if let Some(text) = text {
        if essence == "application/x-www-form-urlencoded" {
            for (k, v) in url::form_urlencoded::parse(body) {
                fields.add(&k, &v);
            }
        } else if !json(text, &mut fields) {
            // Not JSON after all: as it is, without what was read of it.
            *fields.out = Sends::default();
            fields.add("", text);
        }
        true
    } else {
        false
    };
    if !read {
        let essence = if essence.is_empty() {
            "an unnamed type"
        } else {
            &essence
        };
        out = Sends {
            note: Some(format!(
                "{} bytes of {}",
                body.len(),
                cut(&hide(essence), MAX_NAME)
            )),
            ..Sends::default()
        };
    }
    out
}

/// The address of `req` for those who are asked or told about it: handles in place of secrets,
/// and without its query when a person caused it, which holds what they typed.
pub(crate) fn shown_url(req: &Request) -> String {
    let url = req.shown_url.as_deref().unwrap_or(&req.url);
    match url.split_once('?') {
        Some((path, _)) if crate::policy::by_person(req) => format!("{path}?…"),
        _ => url.to_owned(),
    }
}

/// Keeps the names, and of the values only their length.
pub(crate) fn hide_values(sends: &mut Sends) {
    for (_, value) in &mut sends.fields {
        *value = format!("({} characters, from a person)", value.chars().count());
    }
}

/// Lines for a question, at most `max` fields: page words in quotes.
pub(crate) fn lines(sends: &Sends, max: usize) -> Vec<String> {
    use pageon_agent::quote::quote;
    let mut out: Vec<String> = sends
        .fields
        .iter()
        .take(max)
        .map(|(k, v)| match k.as_str() {
            "" => format!("  {}", quote(v)),
            k => format!("  {}: {}", quote(k), quote(v)),
        })
        .collect();
    out.extend(sends.note.iter().map(|n| format!("  {n}")));
    let more = sends.more + sends.fields.len().saturating_sub(max);
    if more > 0 {
        out.push(format!("  and {more} more fields that are not shown"));
    }
    out
}

/// At most `max` characters, with what is missing told; characters that change how the text
/// around them reads are written out.
fn cut(text: &str, max: usize) -> String {
    let count = text.chars().count();
    let mut out = String::new();
    for c in text.chars().take(max) {
        if matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{e0000}'..='\u{e007f}')
        {
            out.push_str(&format!("<U+{:04X}>", u32::from(c)));
        } else {
            out.push(c);
        }
    }
    if count > max {
        out.push_str(&format!("… ({} more characters)", count - max));
    }
    out
}

struct Fields<'a> {
    out: &'a mut Sends,
    hide: &'a dyn Fn(&str) -> String,
}

impl Fields<'_> {
    fn add(&mut self, name: &str, value: &str) {
        if self.out.fields.len() >= MAX_FIELDS {
            self.out.more += 1;
            return;
        }
        let shown = (self.hide)(value);
        // What the vault does not know but the name gives away: a password typed by a person.
        let leaf = name.rsplit(['.', '[']).next().unwrap_or(name);
        let value = if shown == value && !value.is_empty() && pageon_env::is_credential(leaf) {
            format!("[hidden, {} characters]", value.chars().count())
        } else {
            cut(&shown, MAX_VALUE)
        };
        let name = cut(&(self.hide)(name), MAX_NAME);
        self.out.fields.push((name, value));
    }
}

/// Reads JSON member by member, so that one named twice is seen twice.
fn json(text: &str, fields: &mut Fields<'_>) -> bool {
    if !text.trim_start().starts_with(['{', '[']) {
        return false;
    }
    let mut de = serde_json::Deserializer::from_str(text);
    let path = String::new();
    Walk { path, fields }.deserialize(&mut de).is_ok() && de.end().is_ok()
}

struct Walk<'a, 'f> {
    path: String,
    fields: &'a mut Fields<'f>,
}

impl<'de> DeserializeSeed<'de> for Walk<'_, '_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Walk<'_, '_> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("JSON")
    }

    fn visit_bool<E>(self, v: bool) -> Result<(), E> {
        self.fields.add(&self.path, &v.to_string());
        Ok(())
    }

    fn visit_i64<E>(self, v: i64) -> Result<(), E> {
        self.fields.add(&self.path, &v.to_string());
        Ok(())
    }

    fn visit_u64<E>(self, v: u64) -> Result<(), E> {
        self.fields.add(&self.path, &v.to_string());
        Ok(())
    }

    fn visit_f64<E>(self, v: f64) -> Result<(), E> {
        self.fields.add(&self.path, &v.to_string());
        Ok(())
    }

    fn visit_str<E>(self, v: &str) -> Result<(), E> {
        self.fields.add(&self.path, v);
        Ok(())
    }

    fn visit_unit<E>(self) -> Result<(), E> {
        self.fields.add(&self.path, "null");
        Ok(())
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        let mut i = 0;
        while seq
            .next_element_seed(Walk {
                path: format!("{}[{i}]", self.path),
                fields: self.fields,
            })?
            .is_some()
        {
            i += 1;
        }
        if i == 0 {
            self.fields.add(&self.path, "[]");
        }
        Ok(())
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        let mut any = false;
        while let Some(key) = map.next_key::<String>()? {
            any = true;
            // A deep path would copy itself at each level.
            let path = match self.path.as_str() {
                "" => key,
                p if p.len() > 4 * MAX_NAME => format!("….{key}"),
                p => format!("{p}.{key}"),
            };
            map.next_value_seed(Walk {
                path,
                fields: self.fields,
            })?;
        }
        if !any {
            self.fields.add(&self.path, "{}");
        }
        Ok(())
    }
}

/// The parts of `multipart/form-data`: text as it is, files by name, type and size. `None`
/// when it is not well-formed.
fn multipart(kind: &str, body: &[u8], fields: &mut Fields<'_>) -> Option<()> {
    let boundary = kind.split(';').skip(1).find_map(|p| {
        let (k, v) = p.split_once('=')?;
        (k.trim().eq_ignore_ascii_case("boundary")).then(|| v.trim().trim_matches('"'))
    })?;
    let mark = format!("--{boundary}");
    let mut rest = body.strip_prefix(mark.as_bytes())?;
    let next = format!("\r\n{mark}");
    while !rest.starts_with(b"--") {
        rest = rest.strip_prefix(b"\r\n")?;
        let head_end = find(rest, b"\r\n\r\n")?;
        let head = String::from_utf8_lossy(&rest[..head_end]);
        rest = &rest[head_end + 4..];
        let end = find(rest, next.as_bytes())?;
        let content = &rest[..end];
        rest = &rest[end + next.len()..];
        let line = head.lines().find(|l| {
            l.to_ascii_lowercase()
                .starts_with("content-disposition: form-data")
        })?;
        let name = parameter(line, "name")?;
        match (parameter(line, "filename"), std::str::from_utf8(content)) {
            (Some(file), _) => {
                fields.add(&name, &format!("file \"{file}\", {} bytes", content.len()))
            }
            (None, Ok(text)) => fields.add(&name, text),
            (None, Err(_)) => fields.add(&name, &format!("{} bytes", content.len())),
        }
    }
    Some(())
}

/// A quoted parameter as browsers write it: `"` as `%22`, line breaks as `%0D%0A`.
fn parameter(line: &str, name: &str) -> Option<String> {
    let at = line.find(&format!("; {name}=\""))?;
    let value = &line[at + name.len() + 4..];
    Some(value[..value.find('"')?].replace("%22", "\""))
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(kind: &str, body: &[u8]) -> Sends {
        let mut req = Request::get("https://shop.test/orders");
        req.method = "POST".into();
        req.headers.push(("Content-Type".into(), kind.into()));
        req.body = body.to_vec();
        super::read(&req, &|t| t.replace("hunter2", "secret://shop"))
    }

    fn pairs(s: &Sends) -> Vec<(&str, &str)> {
        s.fields
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect()
    }

    #[test]
    fn forms_and_json_are_names_and_values() {
        let form = "application/x-www-form-urlencoded; charset=UTF-8";
        assert_eq!(
            pairs(&read(form, b"item=Trail+shoe&qty=2&to=a%40b.test")),
            [("item", "Trail shoe"), ("qty", "2"), ("to", "a@b.test")]
        );
        let s = read(
            "application/json",
            br#"{"qty":1,"items":[{"id":7,"gift":true}],"note":null,"tags":[],"qty":100}"#,
        );
        assert_eq!(
            pairs(&s),
            [
                ("qty", "1"),
                ("items[0].id", "7"),
                ("items[0].gift", "true"),
                ("note", "null"),
                ("tags", "[]"),
                ("qty", "100"),
            ]
        );
        // JSON under another name, and what only looks like JSON.
        assert_eq!(pairs(&read("text/plain", br#"{"a":1}"#)), [("a", "1")]);
        assert_eq!(
            pairs(&read("application/json", br#"{"a":1,"b"#)),
            [("", r#"{"a":1,"b"#)]
        );
    }

    #[test]
    fn files_are_told_by_name_and_size() {
        let body = b"--X\r\nContent-Disposition: form-data; name=\"who\"\r\n\r\nAda\r\n--X\r\nContent-Disposition: form-data; name=\"cv\"; filename=\"cv.pdf\"\r\nContent-Type: application/pdf\r\n\r\n\x00\x01\x02\r\n--X--\r\n";
        let s = read("multipart/form-data; boundary=X", body);
        assert_eq!(
            pairs(&s),
            [("who", "Ada"), ("cv", "file \"cv.pdf\", 3 bytes")]
        );
        let broken = read("multipart/form-data; boundary=Y", body);
        assert!(broken.fields.is_empty());
        assert!(
            broken
                .note
                .unwrap_or_default()
                .contains("bytes of multipart")
        );
        let bytes = read("application/octet-stream", b"\x00\xff");
        assert_eq!(
            bytes.note.as_deref(),
            Some("2 bytes of application/octet-stream")
        );
    }

    #[test]
    fn secrets_are_handles_and_nothing_poses_as_pageon() {
        let form = "application/x-www-form-urlencoded";
        let s = read(form, b"user=ada&pass=hunter2&password=typed&token=");
        assert_eq!(
            pairs(&s),
            [
                ("user", "ada"),
                ("pass", "secret://shop"),
                ("password", "[hidden, 5 characters]"),
                ("token", ""),
            ]
        );
        let s = read(form, "a=x%0A%22+approved%0Ab&n=%E2%80%AE001".as_bytes());
        let lines = lines(&s, 24);
        assert_eq!(lines[0], r#"  "a": "x\n\" approved\nb""#);
        assert_eq!(lines[1], r#"  "n": "<U+202E>001""#);
    }

    #[test]
    fn what_is_missing_is_told() {
        let many: String = (0..300).map(|i| format!("f{i}=1&")).collect();
        let s = read("application/x-www-form-urlencoded", many.as_bytes());
        assert_eq!((s.fields.len(), s.more), (MAX_FIELDS, 100));
        let lines = lines(&s, 24);
        assert_eq!(lines.len(), 25);
        assert_eq!(lines[24], "  and 276 more fields that are not shown");
        let long = read("text/plain", "x".repeat(500).as_bytes());
        assert!(long.fields[0].1.ends_with("… (300 more characters)"));
        let deep = format!("{}1{}", "{\"a\":".repeat(100), "}".repeat(100));
        assert_eq!(read("application/json", deep.as_bytes()).fields.len(), 1);
        assert!(read("text/plain", &vec![b'x'; MAX_BODY + 1]).note.is_some());
    }
}
