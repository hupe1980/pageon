//! Caption files (WebVTT, SubRip): what is said, with times.

use super::{escape, page};

/// A pause of this length starts a new paragraph, in seconds.
const PAUSE: f64 = 2.0;
/// So does this much text.
const LONG: usize = 500;

/// Seconds of `01:02:03.456`, `02:03.456` or `01:02:03,456`.
fn seconds(s: &str) -> Option<f64> {
    let mut total = 0.0;
    for part in s.trim().split(':') {
        let n: f64 = part.replace(',', ".").parse().ok()?;
        total = total * 60.0 + n;
    }
    (total.is_finite() && total >= 0.0).then_some(total)
}

fn clock(at: f64) -> String {
    let s = at as u64;
    match s / 3600 {
        0 => format!("{}:{:02}", s / 60, s % 60),
        h => format!("{h}:{:02}:{:02}", s / 60 % 60, s % 60),
    }
}

/// A line of a cue without its markup; `<v Ann>` names the speaker.
fn spoken(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        let Some(end) = rest[i..].find('>') else {
            rest = &rest[i..];
            break;
        };
        let tag = &rest[i + 1..i + end];
        // `<v Ann>` or `<v.loud Ann>`.
        if let Some((_, speaker)) = tag.split_once(' ')
            && tag.starts_with(['v'])
            && matches!(tag.as_bytes().get(1), Some(b' ' | b'.'))
        {
            out.push_str(speaker.trim());
            out.push_str(": ");
        }
        rest = &rest[i + end + 1..];
    }
    out.push_str(rest);
    for (name, c) in [
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&nbsp;", " "),
        ("&lrm;", ""),
        ("&rlm;", ""),
        ("&amp;", "&"),
    ] {
        out = out.replace(name, c);
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The page of a caption file: a paragraph for what is said without a pause, after its time.
pub(crate) fn captions(text: &str) -> String {
    let mut body = String::new();
    let mut said = String::new();
    let mut last = String::new();
    let mut end = f64::NEG_INFINITY;
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        // Header, notes, styles and cue numbers have no arrow.
        let Some((from, to)) = line.split_once("-->") else {
            continue;
        };
        let to = to.split_whitespace().next().unwrap_or_default();
        let (Some(from), Some(to)) = (seconds(from), seconds(to)) else {
            continue;
        };
        let mut cue = Vec::new();
        for line in lines.by_ref().take_while(|l| !l.trim().is_empty()) {
            let line = spoken(line);
            // Captions that roll repeat the line before.
            if !line.is_empty() && line != last {
                last.clone_from(&line);
                cue.push(line);
            }
        }
        if cue.is_empty() {
            end = end.max(to);
            continue;
        }
        if said.is_empty() || from - end >= PAUSE || said.len() > LONG {
            finish(&mut body, &mut said);
            said = clock(from);
        }
        said.push(' ');
        said.push_str(&cue.join(" "));
        end = to;
    }
    finish(&mut body, &mut said);
    page("", &body)
}

fn finish(body: &mut String, said: &mut String) {
    if !said.is_empty() {
        body.push_str("<p>");
        escape(body, said);
        body.push_str("</p>");
        said.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paragraphs(file: &str) -> Vec<String> {
        let html = captions(file);
        let parts = html.split("<p>").skip(1);
        parts.map(|p| p.replace("</p>", "")).collect()
    }

    #[test]
    fn cues_read_as_paragraphs() {
        let vtt = "WEBVTT - Talk\n\nSTYLE\n::cue { color: red }\n\nNOTE no one says this\n\n\
            1\n00:01.000 --> 00:03.000 align:start\n<v Ann>Hello &amp; <i>welcome</i>\n\n\
            00:03.500 --> 00:05.000\nto the talk.\n\n01:05:00.000 --> 01:05:02.000\n<v.loud Bob>Thanks.\n";
        assert_eq!(
            paragraphs(vtt),
            [
                "0:01 Ann: Hello &amp; welcome to the talk.",
                "1:05:00 Bob: Thanks."
            ]
        );
        let srt = "1\r\n00:00:01,000 --> 00:00:02,000\r\nOne\r\n\r\n2\r\n00:00:02,100 --> 00:00:03,000\r\nTwo\r\n";
        assert_eq!(paragraphs(srt), ["0:01 One Two"]);
    }

    #[test]
    fn rolling_captions_say_a_line_once() {
        let vtt = "WEBVTT\n\n00:00.000 --> 00:01.000\nfirst line\n\n\
            00:01.000 --> 00:02.000\nfirst line\nsecond line\n\n00:02.000 --> 00:03.000\nsecond line\n";
        assert_eq!(paragraphs(vtt), ["0:00 first line second line"]);
    }

    /// SR-002: markup in a caption is text, and a broken file is read in one pass.
    #[test]
    fn a_hostile_file_is_only_text() {
        let vtt = "WEBVTT\n\n00:00.000 --> 00:01.000\n&lt;script&gt;alert(1)&lt;/script&gt; <b\n\n\
            x --> y\nlost\n\n99999999999999999999:00 --> 1e999\nlost";
        assert_eq!(
            paragraphs(vtt),
            ["0:00 &lt;script&gt;alert(1)&lt;/script&gt; &lt;b"]
        );
        let many = "00:00.000 --> 00:01.000\n<<<<<<<<<<<<<<<<\n\n".repeat(100_000);
        assert!(captions(&many).len() < 1 << 20);
    }
}
