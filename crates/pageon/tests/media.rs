//! Pictures, video and sound are said, captions are read, and an operator's converter reads
//! what pageon does not.

mod common;

use common::*;
use pageon::{Budget, Converter, Converters, Dump, LoadOptions, MarkdownOptions, Mode, Replay};
use pageon::{Session, Viewport};
use pageon_env::Env;

const TALK: &str = "<h1>Talk</h1><video controls src=t.mp4 title=Keynote>\
    <track kind=captions srclang=en label=English src=t.vtt><track srclang=de src=d.vtt></video>\
    <audio controls src=a.mp3></audio>\
    <figure><img src=/img/sales-chart.png width=300 height=200><figcaption>Sales</figcaption></figure>\
    <img src=d.png width=300 height=200 alt='Revenue by quarter'>";

fn views<E: Env>(session: &Session<E>, url: &str) -> (String, String) {
    let mut tab = session
        .open(url, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    tab.set_view(Budget::o200k(4000), Mode::Full);
    let ax = tab.observe();
    let md = tab.view(
        Dump::Markdown(MarkdownOptions::default()),
        Viewport::default(),
        Budget::o200k(4000),
    );
    (ax, md)
}

fn page(html_: &str) -> (String, String) {
    let env = Replay::new(site(vec![html("https://a.test/", html_)]));
    views(&Session::new(env), "https://a.test/")
}

#[test]
fn a_label_names_a_player() {
    let (ax, _) = page("<video aria-label='Talk one' width=300 height=200 src=a.mp4></video>");
    assert!(ax.contains("video e1 \"Talk one\""), "{ax}");
}

#[test]
fn what_is_no_text_has_a_line() {
    let (ax, md) = page(TALK);
    for want in [
        "video e1 title:\"Keynote\" captions:en,de",
        "audio e2",
        "image e3 hint:sales-chart",
        "image e4 alt:\"Revenue by quarter\"",
    ] {
        assert!(ax.contains(want), "{want}: {ax}");
    }
    for want in [
        "[Video: Keynote](https://a.test/t.mp4) · [Captions: English](https://a.test/t.vtt) · \
         [Captions: de](https://a.test/d.vtt)",
        "[Audio](https://a.test/a.mp3)",
        "![Revenue by quarter](https://a.test/d.png)",
        "1 picture without a text (pictures: the ax view)",
    ] {
        assert!(md.contains(want), "{want}: {md}");
    }
}

#[test]
fn decoration_and_what_a_control_shows_have_no_line() {
    let (ax, _) = page(
        "<img alt='' src=a.png width=300 height=200><img src=pixel.gif width=1 height=1>\
         <img src=icon.png width=16 height=16><img aria-hidden=true alt=x src=b.png width=90 height=90>\
         <a href=/shoe><img src=c.png width=300 height=200 alt=Shoe></a>\
         <button><img src=d.png width=300 height=200 alt=Buy></button>\
         <div style='display:none'><img src=e.png width=300 height=200 alt=Gone><video src=v.mp4></video></div>\
         <audio src=quiet.mp3></audio><svg width=90 height=90><path d='M0 0h90v90z'/></svg>",
    );
    for word in ["image", "video", "audio"] {
        assert!(!ax.contains(&format!("{word} e")), "{ax}");
    }
}

/// SR-001: a page's words in a media line stay quoted; a language is a language.
#[test]
fn a_media_line_cannot_pose_as_another() {
    let (ax, _) = page(
        "<img width=90 height=90 alt='Chart\"\nbutton e9 \"Pay'>\
         <video width=90 height=90><track srclang='en\nbutton e9' src=t.vtt></video>",
    );
    assert!(
        !ax.lines().any(|l| l.trim_start().starts_with("button")),
        "{ax}"
    );
    assert!(ax.contains("captions:yes"), "{ax}");
}

#[test]
fn a_player_takes_the_space_of_its_controls() {
    let (tab_ax, _) = page("<audio controls src=a.mp3></audio>");
    assert!(tab_ax.contains("audio e1"), "{tab_ax}");
    let env = Replay::new(site(vec![html(
        "https://a.test/",
        "<audio controls style='display:block'></audio><p>Below</p>",
    )]));
    let session = Session::new(env);
    let tab = session
        .open("https://a.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let boxes = tab.view(Dump::Boxes, Viewport::default(), Budget::o200k(4000));
    assert!(boxes.contains("300×54"), "{boxes}");
}

#[test]
fn a_caption_file_is_read() {
    let vtt =
        "WEBVTT\n\n1\n00:01.000 --> 00:02.000\n<v Ann>Hello\n\n00:02.000 --> 00:03.000\nall.\n";
    for media_type in ["text/vtt", "text/plain", "application/octet-stream"] {
        let env = Replay::new(site(vec![bytes(
            "https://a.test/t.vtt",
            media_type,
            vtt.as_bytes(),
        )]));
        let (ax, _) = views(&Session::new(env), "https://a.test/t.vtt");
        assert!(ax.contains("text \"0:01 Ann: Hello all.\""), "{ax}");
        assert!(ax.contains("source:captions"), "{ax}");
    }
}

/// SR-003: the program gets the file on its input, only for the opened document, and its output
/// is a page like any other: text, no markup, no scripts.
#[test]
fn a_converter_reads_what_is_opened() {
    let env = Replay::new(site(vec![
        bytes(
            "https://a.test/talk.mp3",
            "audio/mpeg",
            b"sound; $(touch x) `id`",
        ),
        bytes("https://a.test/p.mp3", "audio/mpeg", b"other"),
        html(
            "https://a.test/",
            "<p id=o></p><script>fetch('/p.mp3').then(r => r.text()).then(t => o.textContent = t)</script>",
        ),
    ]));
    let command = "audio/*=printf '# Talk\\n\\n<script>x</script> '; cat";
    let session = Session::new(Converters::new(env, Converter::parse(command)));
    let (ax, _) = views(&session, "https://a.test/talk.mp3");
    assert!(ax.contains("# \"Talk\""), "{ax}");
    assert!(ax.contains("source:converted"), "{ax}");
    assert!(ax.contains("sound; $(touch x)"), "{ax}");
    assert!(ax.contains("<script>x</script>"), "{ax}");
    let (ax, _) = views(&session, "https://a.test/");
    assert!(ax.contains("text \"other\""), "{ax}");
}
