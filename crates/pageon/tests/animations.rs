//! CSS animations and transitions show where they end, and tell the page when they do.

mod common;

use common::*;
use pageon::{Budget, LoadOptions, Mode, Replay, Session, Tab};
use pageon_env::Env;

fn open<'s, E: Env>(session: &'s Session<E>, url: &str) -> (Tab<'s, E>, String) {
    let mut tab = session
        .open(url, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    tab.set_view(Budget::o200k(4000), Mode::Full);
    let obs = tab.observe();
    (tab, obs)
}

const KEYFRAMES: &str = "@keyframes in { from { opacity: 0 } } \
    @keyframes show { to { opacity: 1 } } \
    @keyframes out { to { opacity: 0 } } \
    @keyframes gone { to { visibility: hidden } }";

/// The view holds what a browser shows once its animations are over.
#[test]
fn what_animates_in_is_there_and_what_animates_out_is_not() {
    let page = format!(
        "<!doctype html><style>{KEYFRAMES}
          .hide {{ opacity: 0 }}
          .loud {{ opacity: 1 !important; animation: out 1s forwards }}
        </style>
        <p style='animation: in 1s'>From nothing</p>
        <p style='animation: in 1s 2s both'>After a delay</p>
        <p style='animation: in 1s infinite alternate'>For ever</p>
        <p class=hide style='animation: show 1s forwards'>Filled</p>
        <p class=hide style='animation: show 1s 2 alternate-reverse forwards'>Back and in</p>
        <p class=loud>Important</p>
        <p style='animation: out 1s forwards'>Faded</p>
        <p style='animation: gone 1s forwards'>Left</p>
        <p class=hide style='animation: show 1s'>Not filled</p>
        <p class=hide style='animation: show 1s 2 alternate forwards'>There and back</p>
        <p style='animation: in 1s paused'>Held</p>"
    );
    let session = Session::new(Replay::new(site(vec![html("https://a.test/", &page)])));
    let (_, obs) = open(&session, "https://a.test/");
    for there in [
        "From nothing",
        "After a delay",
        "For ever",
        "Filled",
        "Back and in",
        "Important",
    ] {
        assert!(
            obs.contains(&format!("\"{there}\"")),
            "{there} is missing:\n{obs}"
        );
    }
    for gone in ["Faded", "Left", "Not filled", "There and back", "Held"] {
        assert!(
            !obs.lines()
                .any(|l| l.starts_with(&format!("text \"{gone}"))),
            "{gone} is there:\n{obs}"
        );
    }
}

/// A dialog that leaves the document when its exit animation ends, as the component
/// libraries do it, and a panel that waits for its transition.
#[test]
fn a_dialog_that_waits_for_its_animation_closes() {
    let page = format!(
        "<!doctype html><style>{KEYFRAMES}
          [data-state=open] {{ animation: in .3s }} [data-state=closed] {{ animation: out .3s }}
          #panel {{ transition: height .2s .1s }}
        </style>
        <div role=dialog data-state=open id=d>Really delete? <button onclick=\"
          d.addEventListener('animationend', (e) => {{ if (e.animationName === 'out') d.remove() }});
          d.dataset.state = 'closed'\">Cancel</button></div>
        <div id=panel style='height: 0px'></div>
        <button onclick=\"
          const s = document.querySelector('#panel');
          s.ontransitionend = (e) => {{ s.textContent = 'Opened ' + [e.propertyName, e.elapsedTime, e.isTrusted, e instanceof TransitionEvent] }};
          s.style.height = '40px'\">More</button>"
    );
    let session = Session::new(Replay::new(site(vec![html("https://d.test/", &page)])));
    let (mut tab, obs) = open(&session, "https://d.test/");
    assert!(obs.contains("Really delete?"), "{obs}");
    for button in ["Cancel", "More"] {
        let a = format!("click {}", find(&obs, "button", button));
        tab.act(a.parse().unwrap_or_else(|e| panic!("{e}")))
            .unwrap_or_else(|e| panic!("{a}: {e}"));
    }
    let obs = tab.observe();
    assert!(!obs.contains("Really delete?"), "the dialog stayed:\n{obs}");
    assert!(obs.contains("Opened height,0.2,true,true"), "{obs}");
}

/// Scripts read the new value of a transition, and get its events and an animation's in
/// order, at a browser's times. One that is replaced or hidden before its end has none.
#[test]
fn events_come_in_order_and_values_at_once() {
    let page = format!(
        "<!doctype html><style>{KEYFRAMES}
          #t, #u {{ opacity: 0; transition: opacity .2s .1s }} .on {{ opacity: 1 !important }}
          #a {{ animation: in 1s .5s 2 }} #n {{ animation: in 1s infinite }}
          #h {{ animation: in 1s }}
          #p::before {{ content: '-'; opacity: 0; transition: color 1s; animation: show .1s forwards }}
          #p.red::before {{ color: rgb(255, 0, 0) }}
        </style><p id=t>t</p><p id=u>u</p><p id=a>a</p><p id=n>n</p><p id=h>h</p><p id=p>p</p><pre id=out></pre><script>
        const $ = (i) => document.getElementById(i), log = [];
        const t0 = performance.now();
        for (const ty of ['animationstart', 'animationend', 'transitionrun', 'transitionstart', 'transitionend'])
          document.addEventListener(ty, (e) => log.push(
            ty + ':' + e.target.id + ':' + (e.animationName || e.propertyName) + ':' + e.elapsedTime));
        requestAnimationFrame(() => setTimeout(() => {{
          const read = () => getComputedStyle($('t')).opacity;
          const old = read();
          $('t').className = $('u').className = 'on';
          log.push(old + '>' + read());
          const before = () => {{ const s = getComputedStyle($('p'), '::before'); return s.opacity + '/' + s.color.replaceAll(' ', '') }};
          const was = before();
          $('p').className = 'red';
          log.push('before:' + was + '>' + before());
          setTimeout(() => {{ $('u').style.display = 'none' }}, 150);
          setTimeout(() => {{ $('h').style.display = 'none' }}, 150);
        }}));
        setTimeout(() => {{ $('out').textContent = log.join(' ') }}, 3000);
        </script>"
    );
    let session = Session::new(Replay::new(site(vec![html("https://e.test/", &page)])));
    let (mut tab, _) = open(&session, "https://e.test/");
    let _ = tab.act("wait 3500".parse().unwrap_or_else(|e| panic!("{e}")));
    let obs = tab.observe();
    let log: Vec<&str> = obs
        .lines()
        .find(|l| l.contains("animationstart:n"))
        .unwrap_or_else(|| panic!("{obs}"))
        .split_whitespace()
        .filter(|w| w.contains(':') || w.contains('>'))
        .collect();
    let at = |what: &str| {
        log.iter()
            .position(|w| w.contains(what))
            .unwrap_or_else(|| panic!("no {what}: {log:?}"))
    };
    assert!(log.contains(&"0>1"), "{log:?}");
    let before = "before:1/rgb(0,0,0)>1/rgb(255,0,0)";
    assert!(log.contains(&before), "{log:?}");
    at("animationend:p:show:0.1");
    at("transitionend:p:color:1");
    for pair in [
        ["transitionrun:t:opacity:0", "transitionstart:t:opacity:0"],
        ["transitionstart:t:opacity:0", "transitionend:t:opacity:0.2"],
        ["transitionend:t:opacity:0.2", "animationstart:a:in:0"],
        ["animationstart:a:in:0", "animationend:a:in:2"],
    ] {
        assert!(at(pair[0]) < at(pair[1]), "{pair:?}: {log:?}");
    }
    for never in ["transitionend:u", "animationend:h", "animationend:n"] {
        assert!(!log.iter().any(|w| w.contains(never)), "{never}: {log:?}");
    }
}

/// `getComputedStyle(el, '::before')` answers for the pseudo-element: pages keep the name of
/// their breakpoint there.
#[test]
fn computed_styles_of_pseudo_elements() {
    let page = "<!doctype html><style>body { color: rgb(1, 2, 3) }
          body::before { content: 'mobile'; display: none }
          @media (min-width: 600px) { body::before { content: 'desktop' } }
        </style><p id=p>p</p><pre id=out></pre><script>
        const of = (el, p) => { const s = getComputedStyle(el, p); return s.content + '/' + s.display + '/' + s.color };
        document.getElementById('out').textContent =
          [of(document.body, '::before'), of(document.body, ':after'), of(document.body)].join(' ');
        </script>";
    let session = Session::new(Replay::new(site(vec![html("https://b.test/", page)])));
    let (_, obs) = open(&session, "https://b.test/");
    let want = r#""desktop"/none/rgb(1, 2, 3) none/inline/rgb(1, 2, 3) normal/block/rgb(1, 2, 3)"#;
    assert!(obs.replace("\\\"", "\"").contains(want), "{obs}");
}

/// A page that starts a transition again whenever one ends does not keep its view waiting.
#[test]
fn a_page_that_animates_for_ever_settles() {
    let page = "<!doctype html><style>#b { transition: opacity .1s } #b.on { opacity: .5 }</style>
        <p id=b>Carousel</p><p id=n></p><script>
        const b = document.getElementById('b');
        let ends = 0;
        b.addEventListener('transitionend', () => {
            document.getElementById('n').textContent = `ends=${++ends};`;
            b.classList.toggle('on');
        });
        requestAnimationFrame(() => setTimeout(() => { getComputedStyle(b).opacity; b.classList.add('on') }));
        </script>";
    let env = Replay::new(site(vec![html("https://l.test/", page)]));
    let session = Session::new(env);
    let (_, obs) = open(&session, "https://l.test/");
    assert!(obs.contains("Carousel"), "{obs}");
    // One end per tenth of a second on the page's own clock, until the settle window closes.
    let ends = obs.split("ends=").nth(1).and_then(|s| s.split(';').next());
    let ends: u32 = ends.and_then(|n| n.parse().ok()).unwrap_or_default();
    assert!((2..100).contains(&ends), "{obs}");
}

/// An element shown for the first time and changed in the same task: its first style and its
/// animation's end come in one pass.
#[test]
fn an_element_changed_as_it_is_first_shown_animates() {
    let page = format!(
        "<!doctype html><style>{KEYFRAMES} .card {{ animation: in 1s }}</style>
        <div id=box style='display: none'><p id=card>Fresh story</p></div>
        <script>
          getComputedStyle(box).display;
          setTimeout(() => {{ box.style.display = 'block'; card.className = 'card' }});
        </script>"
    );
    let session = Session::new(Replay::new(site(vec![html("https://a.test/", &page)])));
    let (_, obs) = open(&session, "https://a.test/");
    assert!(obs.contains("\"Fresh story\""), "{obs}");
}
