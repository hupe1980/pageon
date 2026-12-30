//! Scripts find what they find in Chrome (spec 209).

mod common;

use common::*;
use pageon::{LoadOptions, Replay, Session, Tab};

/// Runs `f` on a page with this body; `more` are other pages of the site.
fn on<T>(body: &str, more: &[(&str, &str)], f: impl FnOnce(&mut Tab<'_, Replay>) -> T) -> T {
    let mut pages = vec![html("https://a.test/", body)];
    pages.extend(more.iter().map(|(u, b)| html(u, b)));
    let session = Session::new(Replay::new(site(pages)));
    let mut tab = session
        .open("https://a.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    f(&mut tab)
}

/// What an expression of the page gives once it is loaded.
fn value(body: &str, js: &str) -> String {
    let page = format!(
        "{body}<p id=out></p><script>setTimeout(() => {{ let v; try {{ v = {js} }} catch (e) {{ v = e }};\
         document.getElementById('out').textContent = v }}, 100)</script>"
    );
    on(&page, &[], |tab| text_of(tab.document(), "out"))
}

#[test]
fn an_animation_that_stays_styles_its_element() {
    let page = "<style>p{opacity:0;visibility:hidden}</style>\
        <p id=a>Faded in</p><p id=b>Comes back</p><p id=c>Cancelled</p><p id=d>Moves away</p>\
        <button onclick='a.getAnimations()[0].cancel()'>Cancel</button>\
        <script>const show = [{opacity:0, visibility:'hidden'}, {opacity:1, visibility:'visible'}];\
        a.animate(show, {duration:300, fill:'forwards'});\
        b.animate(show, 300);\
        c.animate(show, {duration:300, fill:'both'}).cancel();\
        d.style.cssText = 'opacity:1;visibility:visible';\
        d.animate({visibility:['visible', 'hidden']}, {duration:9, fill:'forwards'});</script>";
    on(page, &[], |tab| {
        let v = tab.observe();
        assert!(v.contains("Faded in"), "{v}");
        for gone in ["Comes back", "Cancelled", "Moves away"] {
            assert!(!v.contains(gone), "{gone}: {v}");
        }
        let cancel = format!("click {}", find(&v, "button", "Cancel"));
        tab.act(cancel.parse().unwrap()).unwrap();
        let v = tab.observe_full();
        assert!(!v.contains("Faded in"), "{v}");
    });
}

#[test]
fn an_animation_gives_the_frame_it_stays_at() {
    let opacity = |animate: &str| {
        value(
            &format!("<p id=a style='opacity:.5'>x</p><script>{animate}</script>"),
            "getComputedStyle(a).opacity",
        )
    };
    let frames = "[{opacity:.1},{opacity:.9}]";
    for (options, want) in [
        ("{duration:9,fill:'forwards',direction:'reverse'}", "0.1"),
        (
            "{duration:9,fill:'both',direction:'alternate',iterations:2}",
            "0.1",
        ),
        ("{duration:9,fill:'forwards',iterations:Infinity}", "0.5"),
        ("{duration:9,fill:'backwards'}", "0.5"),
        ("{duration:9,fill:'forwards'}", "0.9"),
    ] {
        let got = opacity(&format!("a.animate({frames},{options})"));
        assert!(got.contains(want), "{options}: {got}");
    }
    let paused = opacity(&format!(
        "a.animate({frames},{{duration:9,fill:'both'}}).pause()"
    ));
    assert!(paused.contains("0.1"), "{paused}");
    // Above the element's own style, below what is important; the later one wins.
    let page =
        "a.style.setProperty('opacity','.3','important');a.animate({opacity:.8},{fill:'forwards'})";
    assert!(opacity(page).contains("0.3"));
    let two = "a.animate({opacity:.8},{fill:'forwards'});a.animate({opacity:.6},{fill:'forwards'})";
    assert!(opacity(two).contains("0.6"));
    let kept = "const x=a.animate({opacity:.8},{fill:'forwards'});x.commitStyles();x.cancel()";
    assert!(opacity(kept).contains("0.8"));
}

#[test]
fn a_link_turns_into_its_address() {
    let page = "<a id=l href=/x?y=1>x</a><map name=m><area id=r href=/z></map>";
    let got = value(page, "[String(l), new URL(l).search, `${r}`].join(' ')");
    assert!(
        got.contains("https://a.test/x?y=1 ?y=1 https://a.test/z"),
        "{got}"
    );
}

#[test]
fn the_document_has_its_named_elements() {
    let page = "<form name=login id=f></form><img name=logo id=pic><img id=bare>\
        <form name=two></form><form name=two></form><form name=title></form>\
        <iframe name=inner srcdoc='x'></iframe>";
    let got = value(
        page,
        "[document.login === f,  document.logo === document.pic, document.bare, document.two.length, \
          typeof document.title, document.inner === frames[0], 'login' in document, document.nothing].join()",
    );
    assert!(got.contains("true,true,,2,string,true,true,"), "{got}");
}

#[test]
fn a_form_sent_into_a_frame_arrives() {
    let form = "<form id=f action=/sso target=box><input name=token value=7></form>";
    let sso = [("https://a.test/sso?token=7", "<p>Signed in</p>")];
    for page in [
        // While the page is read, before and after the frame, with and without a source.
        format!("<iframe name=box></iframe>{form}<script>f.submit()</script>"),
        format!(
            "<iframe name=box src=about:blank></iframe>{form}<script>f.submit()</script><p>end"
        ),
        format!(
            "{form}<script>const i=document.createElement('iframe');i.name='box';\
                 document.body.append(i);f.submit()</script>"
        ),
    ] {
        on(&page, &sso, |tab| {
            let v = tab.observe_full();
            assert!(v.contains("Signed in"), "{page}\n{v}");
        });
    }
}

#[test]
fn a_request_for_a_frame_that_goes_is_dropped() {
    let page = "<iframe name=box id=i></iframe><form id=f action=/sso target=box></form>\
        <script>f.submit(); i.remove()</script><p>Rest</p>";
    let env = Capture::new(site(vec![html("https://a.test/", page)]));
    let session = Session::new(&env);
    let mut tab = session
        .open("https://a.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let v = tab.observe_full();
    assert!(v.contains("Rest"), "{v}");
    assert_eq!(env.urls(), ["GET https://a.test/"]);
}

#[test]
fn removals_under_an_observer_are_told_and_stay_cheap() {
    let page = "<ul id=u></ul><script>let n = 0;\
        const o = new MutationObserver(r => n += r.reduce((s, x) => s + x.removedNodes.length, 0));\
        o.observe(document, {childList:true, subtree:true});\
        for (let i = 0; i < 20000; i++) u.append(document.createElement('li'));\
        setTimeout(() => { while (u.firstChild) u.firstChild.remove(); });</script>";
    // With one look at each registration per change this takes minutes.
    assert!(value(page, "n").contains("20000"));
}

#[test]
fn what_left_an_observed_tree_is_observed_until_the_next_delivery() {
    let page = "<div id=d><p id=p><b id=b></b></p></div><script>const got = [];\
        new MutationObserver(r => got.push(...r.map(x => x.type + ':' + x.target.id)))\
          .observe(d, {childList:true, attributes:true, subtree:true});\
        const b = document.getElementById('b'); p.remove(); b.title = 'x';\
        setTimeout(() => b.title = 'y');</script>";
    let got = value(page, "got.join()");
    assert!(got.contains("childList:d,attributes:b"), "{got}");
    assert_eq!(got.matches("attributes").count(), 1, "{got}");
}

#[test]
fn details_are_as_in_the_standards() {
    let t = value(
        "<p id=a style='transform:translate(10px,50%);height:20px'>x",
        "getComputedStyle(a).transform",
    );
    assert!(t.contains("matrix(1, 0, 0, 1, 10, 10)"), "{t}");
    let t = value(
        "<div id=a></div><script>a.innerText='one\\ntwo\\r\\n\\nthree'</script>",
        "a.innerHTML",
    );
    assert!(t.contains("one<br>two<br><br>three"), "{t}");
    let t = value(
        "<script>const s = new EventSource('/s'); s.close()</script>",
        "s.readyState",
    );
    assert!(t.contains('2'), "{t}");
    let t = value(
        "<script>const seen=[];onerror=m=>{seen.push(m);return true};\
         reportError(new Error('mine'));seen.push('after')</script>",
        "seen.join()",
    );
    assert!(t.contains("mine,after"), "{t}");
    let t = value(
        "<form id=f><input type=hidden name=_charset_></form>",
        "new FormData(f).get('_charset_')",
    );
    assert!(t.contains("UTF-8"), "{t}");
}

#[test]
fn the_focus_leaves_what_is_hidden() {
    let page = "<div id=box><input id=i></div><script>let blurred = 0;\
        i.onblur = () => blurred++; i.focus();\
        setTimeout(() => box.style.display = 'none', 50)</script>";
    let got = value(page, "[document.activeElement.tagName, blurred].join()");
    assert!(got.contains("BODY,1"), "{got}");
}

#[test]
fn a_backtick_stays_in_markdown() {
    on(
        "<p>Run <code>a `b` c</code> or <code>`x</code>",
        &[],
        |tab| {
            let md = tab.document().markdown(pageon::Budget::o200k(4000));
            assert!(md.contains("``a `b` c`` or `` `x ``"), "{md}");
        },
    );
}

#[test]
fn what_is_parsed_after_a_script_measured_is_laid_out() {
    for script in [
        "document.body.offsetHeight",
        "frames[0]",
        "getComputedStyle(document.body).width",
    ] {
        let page = format!("<iframe></iframe><p>One</p><script>{script}</script><p>Two</p>");
        on(&page, &[], |tab| {
            let v = tab.observe();
            assert!(v.contains("One") && v.contains("Two"), "{script}: {v}");
        });
    }
}
