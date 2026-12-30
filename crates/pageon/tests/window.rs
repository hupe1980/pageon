//! The size of a tab's window: set at open, changed by `resize`, the same for scripts, layout,
//! clicks and screenshots, and never changed by a page.

mod common;

use common::*;
use pageon::{
    Action, ActionError, LoadOptions, Outcome, Replay, Sandbox, SandboxOptions, ScreenshotOptions,
    Session,
};

const SHOP: &str = "https://shop.test/";

/// A menu folded away below 600 px, whose button then moves to the other side.
const PAGE: &str = r#"<!doctype html><title>Shop</title>
<style>
body { margin: 0 } nav { display: block } #menu { position: absolute; left: 900px; top: 10px; width: 100px; height: 30px }
@media (max-width: 600px) { nav { display: none } #menu { left: 20px; top: 200px } }
iframe { width: 50%; height: 80px; border: 0 }
</style>
<nav><a href="/sale">Sale</a></nav>
<button id=menu onclick="out.textContent += ' clicked'">Menu</button>
<p id=out></p><p id=size></p>
<iframe srcdoc="<p id=in></p><script>const show = () => { document.getElementById('in').textContent = 'frame ' + innerWidth + ' screen ' + screen.width }; show(); addEventListener('resize', show)</script>"></iframe>
<div id=box style="width: 100%"></div>
<a href="/next" target="_blank">Next</a>
<script>
const log = (t) => { out.textContent += ' ' + t };
const say = () => { size.textContent = [innerWidth, innerHeight, outerWidth, screen.width, screen.height, screen.orientation.type, matchMedia('(max-width: 600px)').matches].join(' ') };
say();
addEventListener('resize', () => { log('resize'); say() });
matchMedia('(max-width: 600px)').addEventListener('change', (e) => log('media:' + e.matches));
let first = true;
new ResizeObserver(() => { if (!first) log('observer'); first = false }).observe(box);
</script>"#;

const NEXT: &str = "<title>Next</title><p id=size></p><script>size.textContent = 'next ' + innerWidth + ' ' + innerHeight</script>";

fn shop() -> Replay {
    Replay::new(site(vec![
        html(SHOP, PAGE),
        html(SHOP, PAGE),
        html("https://shop.test/next", NEXT),
        html("https://shop.test/next", NEXT),
        html(
            "https://shop.test/greedy",
            "<title>Greedy</title><button onclick=\"window.open('/next', 'w', 'width=300,height=200'); resizeTo(300, 200); resizeBy(-9, -9); moveTo(5, 5); moveBy(1, 1); size.textContent = 'still ' + innerWidth\">Go</button><p id=size></p>",
        ),
    ]))
}

fn at(size: &str) -> LoadOptions {
    LoadOptions {
        viewport: size.parse().unwrap(),
        ..LoadOptions::default()
    }
}

fn act<E: pageon::Env>(tab: &mut pageon::Tab<'_, E>, a: &str) -> Result<Outcome, ActionError> {
    tab.act(a.parse().unwrap_or_else(|e| panic!("{e}")))
}

fn sides(png: &pageon::Image) -> (u32, u32) {
    (png.width, png.height)
}

#[test]
fn a_page_opens_in_a_window_of_the_size_asked_for() {
    let env = shop();
    let s = Session::new(&env);
    let mut tab = s.open(SHOP, at("390x844")).unwrap();
    let view = tab.observe_full();
    assert!(
        view.contains("390 844 390 390 844 portrait-primary true"),
        "{view}"
    );
    assert!(view.contains("frame 195 screen 390"), "{view}");
    assert!(!view.contains("Sale"), "the menu is folded away: {view}");
    assert!(view.lines().next().unwrap().contains(" viewport:390x844"));
    assert!(
        !view.contains("resize"),
        "it never had another size: {view}"
    );
    let image = tab.screenshot(&ScreenshotOptions::default()).unwrap();
    assert_eq!(sides(&image), (390, 844));

    let env = shop();
    let s = Session::new(&env);
    let mut usual = s.open(SHOP, LoadOptions::default()).unwrap();
    let view = usual.observe_full();
    assert!(view.contains("1280 720 1280 1280 720 landscape-primary false"));
    assert!(!view.contains("viewport:"), "{view}");
}

#[test]
fn resizing_tells_the_page_and_every_reader_agrees() {
    let env = shop();
    let s = Session::new(&env);
    let mut tab = s.open(SHOP, LoadOptions::default()).unwrap();
    tab.observe();
    act(&mut tab, "resize 390x844").unwrap();
    let view = tab.observe_full();
    assert!(view.contains("resize media:true observer"), "{view}");
    assert!(view.contains("390 844 390 390 844 portrait-primary true"));
    assert!(view.contains("frame 195 screen 390"), "{view}");
    assert!(!view.contains("Sale"), "{view}");
    // The button where the narrow layout has it: the picture's pixels are the click's.
    act(&mut tab, "click 70,215").unwrap();
    assert!(tab.observe_full().contains("clicked"));
    let image = tab.screenshot(&ScreenshotOptions::default()).unwrap();
    assert_eq!(sides(&image), (390, 844));

    // The same size again is no news.
    let told = |t: &pageon::Tab<'_, _>| text_of(t.document(), "out").matches("resize").count();
    let before = told(&tab);
    act(&mut tab, "resize 390x844").unwrap();
    assert_eq!((before, told(&tab)), (1, 1));

    // Navigation, history and new tabs keep it.
    act(&mut tab, "goto https://shop.test/next").unwrap();
    assert!(tab.observe_full().contains("next 390 844"));
    act(&mut tab, "back").unwrap();
    let view = tab.observe_full();
    assert!(view.contains("390 844 390"), "{view}");
    let link = find(&view, "link", "Next");
    act(&mut tab, &format!("click {link}")).unwrap();
    let mut opened = tab.popup().expect("a tab").unwrap();
    let view = match &mut opened {
        pageon::Popup::Tab(t) => t.observe_full(),
        _ => panic!("no page"),
    };
    assert!(view.contains("next 390 844"), "{view}");
}

#[test]
fn a_size_beyond_the_limit_is_refused() {
    for bad in ["0x10", "20000x10", "10x16385"] {
        let e = format!("resize {bad}").parse::<Action>().unwrap_err();
        assert!(e.contains("1 to 16384 px"), "{e}");
    }
    for bad in ["390", "-1x5", "axb", ""] {
        let e = format!("resize {bad}").parse::<Action>().unwrap_err();
        assert!(e.contains("390x844"), "{e}");
    }
    let wire = serde_json::json!({"Resize": [0, 10]});
    assert!(serde_json::from_value::<Action>(wire).is_err());
    let options = serde_json::json!({"viewport": [99999, 10]});
    assert!(serde_json::from_value::<LoadOptions>(options).is_err());
}

#[test]
fn a_page_cannot_size_a_window() {
    let env = shop();
    let s = Session::new(&env);
    let mut tab = s.open("https://shop.test/greedy", at("800x600")).unwrap();
    let go = find(&tab.observe(), "button", "Go");
    act(&mut tab, &format!("click {go}")).unwrap();
    assert!(tab.observe_full().contains("still 800"));
    let mut opened = tab.popup().expect("a tab").unwrap();
    let view = match &mut opened {
        pageon::Popup::Tab(t) => t.observe_full(),
        _ => panic!("no page"),
    };
    assert!(view.contains("next 800 600"), "{view}");
}

#[test]
fn a_point_beyond_the_window_is_refused() {
    let env = shop();
    let s = Session::new(&env);
    let mut tab = s.open(SHOP, at("390x844")).unwrap();
    tab.observe();
    for step in ["click 640,300", "hover 10,844", "click -1,5 right"] {
        let e = act(&mut tab, step).unwrap_err();
        assert_eq!(e.kind(), "outside_window", "{step}");
        assert!(e.to_string().contains("outside the 390x844 window"), "{e}");
    }
    act(&mut tab, "click 389,843").unwrap();
}

#[test]
fn the_caged_page_is_the_same() {
    let env = shop();
    let s = Session::new(&env);
    let mut tab = s.open(SHOP, at("500x400")).unwrap();
    let mut sb = Sandbox::new(
        shop(),
        SandboxOptions {
            program: Some(env!("CARGO_BIN_EXE_pageon").into()),
            ..SandboxOptions::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let mut caged = sb.open(SHOP, at("500x400")).unwrap();
    assert_eq!(caged.observe_full().unwrap(), tab.observe_full());
    let wider: Action = "resize 1000x700".parse().unwrap();
    caged.act(wider.clone()).unwrap();
    tab.act(wider).unwrap();
    let view = tab.observe_full();
    assert!(view.contains("1000 700"), "{view}");
    assert_eq!(caged.observe_full().unwrap(), view);
    let image = caged.screenshot(&ScreenshotOptions::default()).unwrap();
    assert_eq!(sides(&image), (1000, 700));
}

/// Pages that watch elements, not the window: no `resize` listener, no other change.
#[test]
fn observers_hear_of_a_window_of_another_size() {
    let watch = "<!doctype html><title>t</title><style>body{margin:0}</style>\
         <div id=box>wide</div><p id=out>-</p><div style='height:3000px'></div><p id=far>far</p>\
         <script>const l=[],say=(t)=>{l.push(t);out.textContent=l.join(' ')};\
         new IntersectionObserver((e)=>say('seen:'+e[0].isIntersecting)).observe(far);\
         new ResizeObserver((e)=>say('width:'+e[0].contentRect.width)).observe(box);</script>";
    let around = format!(
        "<!doctype html><title>t</title><style>body{{margin:0}}iframe{{border:0;width:50vw;height:100vh}}</style><iframe srcdoc=\"{watch}\"></iframe>"
    );
    for (page, first, last) in [
        (
            watch.to_owned(),
            "width:1280 seen:false",
            "width:800 seen:true",
        ),
        (around, "width:640 seen:false", "width:400 seen:true"),
    ] {
        let env = Replay::new(site(vec![html(SHOP, &page)]));
        let session = Session::new(&env);
        let mut tab = session
            .open(SHOP, LoadOptions::default())
            .unwrap_or_else(|e| panic!("{e}"));
        let v = tab.observe();
        assert!(v.contains(first), "{v}");
        act(&mut tab, "resize 800x4000").unwrap_or_else(|e| panic!("{e}"));
        let v = tab.observe_full();
        let said = |t: &str| v.contains(t);
        assert!(last.split(' ').all(said), "{v}");
        // The same size again is no news.
        act(&mut tab, "resize 800x4000").unwrap_or_else(|e| panic!("{e}"));
        let again = tab.observe_full();
        assert_eq!(again.matches("width:").count(), 2, "{again}");
    }
}
