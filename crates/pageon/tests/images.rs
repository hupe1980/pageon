//! Images as scripts see them: loaded without a request (spec 187).

mod common;

use common::{html, site};
use pageon::{Budget, Dump, LoadOptions, Replay, Session};

const DOT: &str = "data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7";

/// The text of a page, whose recording has no answer for any image.
fn text(body: &str) -> String {
    let page = format!(
        "<!doctype html><pre id=o></pre><script>
         const o = document.getElementById('o'), say = s => o.append(s + ' ');
         const DOT = '{DOT}';</script>{body}"
    );
    let session = Session::new(Replay::new(site(vec![html("https://a.test/", &page)])));
    let tab = session
        .open("https://a.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let view = tab.view(Dump::Requests, Budget::o200k(4000));
    assert!(!view.contains(".png"), "an image was asked for: {view}");
    let text = tab.view(Dump::Text, Budget::o200k(4000));
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn parsed_images_load_before_the_window() {
    let got = text(
        "<img id=a src=a.png onload=\"say('a' + this.complete)\"><img src=b.png width=40 height=20>
         <template><img src=t.png onload=\"say('template')\"></template>
         <picture><source srcset='p.png 1x'><img onload=\"say('picture')\"></picture>
         <script>say(document.getElementById('a').complete);
         document.addEventListener('DOMContentLoaded', () => say('dom'));
         document.addEventListener('load', e => e.target.width === 40 && say('b' + e.target.naturalWidth), true);
         addEventListener('load', () => say('window'));</script>",
    );
    assert_eq!(got, "false dom atrue b40 picture window");
}

#[test]
fn an_image_of_a_script_loads_in_a_task_of_its_own() {
    let got = text(
        "<script>addEventListener('load', async () => {
           const i = new Image();
           i.onload = () => { say('load', i.complete); say(i.complete); say(i.naturalWidth > 0 && i.width > 0); };
           i.src = 'old.png'; i.src = 'new.png';
           say(i.complete); say(i.naturalWidth);
           Promise.resolve().then(() => say('microtask'));
           await new Promise(r => setTimeout(r, 50));
           document.body.append(i);
           await new Promise(r => setTimeout(r, 50));
           i.src = 'third.png';
           await i.decode();
           say('decoded'); say(i.complete);
           await new Promise(r => setTimeout(r, 50));
           const box = document.createElement('div');
           box.innerHTML = '<img src=in.png onload=\"say(`inserted`)\">';
           document.body.append(box);
         });</script>",
    );
    assert_eq!(
        got,
        "false 0 microtask load true true decoded true load true true inserted"
    );
}

#[test]
fn a_picture_in_the_page_has_its_size_and_a_broken_one_fails() {
    let got = text(
        "<script>addEventListener('load', async () => {
           const get = src => new Promise(r => {
             const i = new Image();
             i.onload = () => r('load' + i.naturalWidth + 'x' + i.naturalHeight);
             i.onerror = () => r('error' + i.naturalWidth);
             i.src = src;
           });
           say(await get(DOT));
           say(await get(\"data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' width='30' height='20'/>\"));
           say(await get('data:image/png;base64,AAAA'));
           say(await get(''));
           const i = new Image(); i.src = 'data:,x';
           await i.decode().catch(e => say(e.name));
         });</script>",
    );
    assert_eq!(got, "load1x1 load30x20 error0 error0 EncodingError");
}

/// A page that asks for the next image in each `load` ends as one with timers does.
#[test]
fn an_endless_chain_of_images_does_not_hold_the_page() {
    let got = text(
        "<p>Here</p><script>let n = 0; const i = new Image();
         i.onload = () => { i.src = 'x.png?' + n++; }; i.src = 'x.png';</script>",
    );
    assert_eq!(got, "Here");
}
