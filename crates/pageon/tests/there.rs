//! The view shows what is there, and keys do what they do in a browser (spec 208).

mod common;

use common::*;
use pageon::{Action, ActionError, Budget, LoadOptions, Mode, Reason, Replay, Session, Tab};

/// Runs `f` on a page with this body, observed once.
fn on<T>(body: &str, f: impl FnOnce(&mut Tab<'_, Replay>, &str) -> T) -> T {
    let session = Session::new(Replay::new(site(vec![html("https://a.test/", body)])));
    let mut tab = session
        .open("https://a.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    tab.set_view(Budget::o200k(4000), Mode::Full);
    let view = tab.observe();
    f(&mut tab, &view)
}

fn view(body: &str) -> String {
    on(body, |_, v| v.to_string())
}

fn act(tab: &mut Tab<'_, Replay>, a: &str) -> pageon::Outcome {
    tab.act(a.parse::<Action>().unwrap_or_else(|e| panic!("{e}")))
        .unwrap_or_else(|e| panic!("{a}: {e} ({})", e.guidance()))
}

/// Writes the events of the page into `#log`, as `type:target=value`.
const LOG: &str = "<p id=log></p><script>const seen = [];\
for (const t of ['focus', 'input', 'change', 'blur', 'click', 'submit'])\
  document.addEventListener(t, e => { if (!e.target.id) return;\
    if (t === 'submit') e.preventDefault();\
    seen.push(t + ':' + e.target.id + (t === 'input' || t === 'change' ? '=' + e.target.value : ''));\
    log.textContent = seen.join(' '); }, true);</script>";

fn log(tab: &Tab<'_, Replay>) -> String {
    text_of(tab.document(), "log")
}

#[test]
fn a_link_around_an_image_of_unknown_size_is_there() {
    let v = view(
        "<a href=/one aria-label=One><img src=1.png></a>\
         <a href=/two><img src=2.png alt=Two></a>\
         <a href=/three title=Three><img srcset='3.png 2x'></a>\
         <a href=/four aria-label=Four><img></a>\
         <div style='width:900px'><img src=wide.png style='width:100%'></div><p id=p>below",
    );
    for name in ["One", "Two", "Three"] {
        find(&v, "link", name);
    }
    assert!(
        !v.contains("Four"),
        "without a source it takes no space: {v}"
    );
}

#[test]
fn an_image_does_not_push_what_follows_away() {
    on(
        "<body style='margin:0'><img src=wide.png style='width:100%;display:block'><p id=p>below",
        |tab, _| {
            let o = tab.act("eval p.offsetTop".parse().unwrap()).unwrap();
            let top: f64 = o.value.unwrap().parse().unwrap();
            assert!(top < 60.0, "{top}");
        },
    );
}

#[test]
fn controls_in_controls_have_their_own_lines() {
    let v = view(
        "<ul role=tree><li role=treeitem aria-expanded=true tabindex=0>Fruit\
           <ul role=group><li role=treeitem tabindex=-1>Apple<li role=treeitem tabindex=-1>Pear</ul></ul>\
         <div role=tablist><div role=tab tabindex=0>main.rs <button aria-label=Close>x</button></div></div>\
         <a href=/card>A card <button>Save it</button></a>\
         <a href=/buy><button>Buy</button></a>\
         <button><svg width=9 height=9></svg> Plain <b>text</b></button>\
         <ul role=menu><li role=menuitem tabindex=0>File<ul role=menu><li role=menuitem tabindex=0>Open</ul></ul>\
         <details open><summary>More <a href=/help>Help</a></summary>text</details>",
    );
    for (role, name) in [
        ("treeitem", "Fruit"),
        ("treeitem", "Apple"),
        ("treeitem", "Pear"),
        ("button", "Close"),
        ("button", "Save it"),
        ("menuitem", "File"),
        ("menuitem", "Open"),
        ("link", "Help"),
        ("button", "Plain text"),
    ] {
        find(&v, role, name);
    }
    assert_eq!(v.matches("\"Buy\"").count(), 1, "{v}");
    assert_eq!(v.matches("Plain").count(), 1, "{v}");
    // Below the control they are in.
    let depth = |name: &str| {
        let l = v.lines().find(|l| l.contains(name)).unwrap();
        l.len() - l.trim_start().len()
    };
    assert!(depth("\"Apple\"") > depth("\"Fruit\""), "{v}");
}

#[test]
fn areas_of_an_image_map_are_links() {
    let page = "<img src=map.png usemap='#m' width=200 height=100 style='border:5px solid'>\
        <map name=m><area shape=rect coords='0,0,100,100' href='#west' alt=West>\
        <area shape=circle coords='150,50,40' href='#east' alt=East>\
        <area shape=poly coords='100,0,110,0,110,10' alt=Nowhere></map>\
        <map name=unused><area shape=default href='#none' alt=Unused></map>";
    on(page, |tab, v| {
        assert!(!v.contains("Unused"), "{v}");
        let east = find(v, "link", "East").to_string();
        find(v, "link", "West");
        let o = act(tab, &format!("click {east}"));
        assert!(o.navigated.is_some_and(|u| u.ends_with("#east")));
    });
}

#[test]
fn what_is_not_shown_is_not_listed() {
    let v = view(
        "<canvas width=50 height=50>old canvas <a href=/x>old link</a></canvas>\
         <video width=50 height=50 controls>old video</video><audio controls>old audio</audio>\
         <iframe srcdoc='<p>in the frame'>old frame</iframe>\
         <details>bare text<summary>Title</summary><p>inside</p></details>\
         <details open>open text<summary>Other</summary></details>",
    );
    for gone in ["\"bare text", "\"inside"] {
        assert!(
            !v.contains(&format!("text {gone}")) && !v.contains("old "),
            "{gone}: {v}"
        );
    }
    assert!(
        v.contains("Title") && v.contains("open text") && v.contains("in the frame"),
        "{v}"
    );
}

#[test]
fn text_of_a_stylesheet_is_listed() {
    let v = view(
        "<style>.new::before{content:'New '}.unit::after{content:' EUR'}.dot::before{content:'•'}\
         .icon::before{content:'arrow_drop_down'}.off{display:none}.off::before{content:'Gone'}\
         .old::before{content:'Was ';visibility:hidden}\
         body::after{content:'desktop-lg';position:absolute;left:-1px;font:0/0 a;color:transparent}\
         .far::before{content:'Far';position:absolute;left:-999px}</style><p class=far>z</p>\
         <p class=new>Shoes</p><p>5<span class=unit></span></p><p class=dot>Item</p>\
         <p class=icon>Menu</p><p class=off>x</p><p class=old>y</p><button class=new>Add</button>\
         <div class=new style=cursor:pointer onclick=1><i class=unit></i></div>",
    );
    assert!(v.contains("\"New Shoes\"") && v.contains("5 EUR"), "{v}");
    find(&v, "button", "New Add");
    for gone in ["•", "arrow_drop", "Gone", "Was", "desktop", "Far"] {
        assert!(!v.contains(gone), "{gone}: {v}");
    }
    assert_eq!(v.matches("New").count(), 3, "{v}");
}

#[test]
fn breaks_and_images_part_the_words_of_a_name() {
    let v = view(
        "<a href=/1>First<br>second</a><a href=/2>Left<img src=x.png alt=''>right</a>\
         <button>One<svg width=9 height=9></svg>two</button><a href=/3>un<b>brok</b>en</a>",
    );
    find(&v, "link", "First second");
    find(&v, "link", "Left right");
    find(&v, "button", "One two");
    find(&v, "link", "unbroken");
    // An icon with a title is a word.
    let v = view("<a href=/4>Deals<span title=Premium><svg width=9 height=9></svg></span></a>");
    find(&v, "link", "Deals Premium");
}

#[test]
fn change_fires_when_the_field_is_left() {
    on(
        &format!("<input id=a aria-label=A><input id=b aria-label=B>{LOG}"),
        |tab, v| {
            act(tab, &format!("click {}", find(v, "textbox", "A")));
            act(tab, "press x y");
            assert!(!log(tab).contains("change"), "{}", log(tab));
            act(tab, "press Tab");
            assert!(
                log(tab).ends_with("input:a=xy change:a=xy blur:a focus:b"),
                "{}",
                log(tab)
            );
            // Typed and taken back: nothing changed.
            act(tab, "press z Backspace Tab");
            assert!(!log(tab).contains("change:b"), "{}", log(tab));
        },
    );
}

#[test]
fn typing_fires_change_once() {
    on(
        &format!("<input id=a aria-label=A><button id=b>B</button>{LOG}"),
        |tab, v| {
            act(tab, &format!("type {} hi", find(v, "textbox", "A")));
            act(tab, &format!("click {}", find(v, "button", "B")));
            assert_eq!(log(tab).matches("change:a=hi").count(), 1, "{}", log(tab));
        },
    );
}

#[test]
fn a_listener_that_moves_the_focus_keeps_it() {
    let page = "<input id=a aria-label=A><input id=b><input id=c>\
        <script>a.onblur = () => c.focus(); b.onfocus = () => document.title = 'wrong';</script>";
    on(page, |tab, v| {
        act(tab, &format!("click {}", find(v, "textbox", "A")));
        act(tab, "press Tab");
        let o = tab.act(
            "eval document.activeElement.id + document.title"
                .parse()
                .unwrap(),
        );
        assert!(o.unwrap().value.unwrap().contains('c'));
    });
}

#[test]
fn enter_sends_only_what_a_browser_sends() {
    let sent = |form: &str| {
        on(&format!("{form}{LOG}"), |tab, v| {
            act(tab, &format!("click {}", find(v, "textbox", "A")));
            act(tab, "press x Enter");
            log(tab)
        })
    };
    let two = sent("<form id=f><input id=a aria-label=A><input id=b></form>");
    assert!(two.ends_with("change:a=x"), "{two}");
    let one = sent("<form id=f><input id=a aria-label=A><input type=checkbox></form>");
    assert!(one.ends_with("change:a=x submit:f"), "{one}");
    let outside = sent(
        "<form id=f><input id=a aria-label=A><input id=b><button type=button id=no>No</button></form>\
         <button id=go form=f type=nonsense>Go</button>",
    );
    assert!(outside.ends_with("click:go submit:f"), "{outside}");
    let off = sent("<form id=f><input id=a aria-label=A><button disabled>Go</button></form>");
    assert!(off.ends_with("change:a=x"), "{off}");
}

#[test]
fn arrow_keys_change_controls() {
    let radios = "<input type=radio name=r id=a aria-label=A checked>\
        <input type=radio name=r id=b disabled><input type=radio name=r id=c>";
    on(&format!("{radios}{LOG}"), |tab, v| {
        act(tab, &format!("click {}", find(v, "radio", "A")));
        act(tab, "press ArrowDown");
        assert!(
            log(tab).ends_with("focus:c click:c input:c=on change:c=on"),
            "{}",
            log(tab)
        );
        act(tab, "press ArrowRight");
        assert!(log(tab).ends_with("change:a=on"), "{}", log(tab));
    });
    let after = |control: &str, role: &str, keys: &str| {
        on(&format!("{control}{LOG}"), |tab, v| {
            find(v, role, "A");
            tab.act("eval document.getElementById('a').focus()".parse().unwrap())
                .unwrap();
            act(tab, &format!("press {keys}"));
            let l = log(tab);
            let last = l.rsplit("change:a=").next().unwrap_or_default().to_string();
            assert_eq!(
                l.matches("input:").count(),
                l.matches("change:").count(),
                "{l}"
            );
            if l.contains("change:") {
                last
            } else {
                String::new()
            }
        })
    };
    let range = "<input type=range id=a aria-label=A min=0 max=50 step=5 value=20>";
    for (keys, value) in [
        ("ArrowRight", "25"),
        ("ArrowDown", "15"),
        ("Home", "0"),
        ("End", "50"),
        ("PageUp", "25"),
        ("End ArrowUp", "50"),
    ] {
        assert_eq!(after(range, "slider", keys), value, "{keys}");
    }
    let number = "<input type=number id=a aria-label=A min=1 max=9 value=8>";
    assert_eq!(after(number, "spinbutton", "ArrowUp ArrowUp"), "9");
    assert_eq!(after(number, "spinbutton", "ArrowDown"), "7");
    let any = "<input type=number id=a aria-label=A step=any value=1.5>";
    assert_eq!(after(any, "spinbutton", "ArrowUp"), "2.5");
    for off in ["readonly", "disabled"] {
        let n = format!("<input type=number id=a aria-label=A value=3 {off}>");
        assert_eq!(after(&n, "spinbutton", "ArrowUp"), "", "{off}");
    }
    let select =
        "<select id=a aria-label=A><option>1<option disabled>2<option>3<option>4<option>5</select>";
    assert_eq!(after(select, "combobox", "ArrowDown"), "3");
    assert_eq!(after(select, "combobox", "End ArrowUp"), "4");
    assert_eq!(after(select, "combobox", "PageDown"), "4");
    let stopped = format!("{range}<script>a.onkeydown = e => e.preventDefault()</script>");
    assert_eq!(after(&stopped, "slider", "End"), "");
}

#[test]
fn select_means_what_the_agent_reads() {
    let choose = |options: &str, want: &str| {
        let page = format!(
            "<main><select aria-label=S><option value=x>Choose{options}</select><p id=log>nothing</p></main>\
             <script>document.querySelector('select').onchange = (e) => log.textContent = e.target.value</script>"
        );
        on(&page, |tab, v| {
            let s = find(v, "combobox", "S");
            let done = tab.act(format!("select {s} {want}").parse().unwrap());
            let error = done.err().map(|e| format!("{e}. {}", e.guidance()));
            error.unwrap_or_else(|| log(tab))
        })
    };
    let plans = "<option value=team>Pro<option value=Pro>Business";
    assert_eq!(choose(plans, "Pro"), "team", "the label, not the value");
    assert_eq!(choose(plans, "Business"), "Pro");
    assert_eq!(choose(plans, "team"), "team", "else the value");
    // The label counts before the text it stands for.
    let short = "<option value=1 label=Berlin>BER<option value=2 label=Bern>Berlin";
    assert_eq!(choose(short, "Berlin"), "1");
    assert_eq!(choose(short, "BER"), "1");
    let twice = "<option value=paris-fr>Paris<option value=paris-us>Paris";
    let said = choose(twice, "Paris");
    let want = "several options are called \"Paris\"";
    assert!(
        said.contains(want) && said.contains("\"paris-fr\", \"paris-us\""),
        "{said}"
    );
    assert_eq!(choose(twice, "paris-us"), "paris-us");
    let same = "<option value=p>Paris<option value=p>Paris";
    assert_eq!(choose(same, "Paris"), "p", "no difference, no question");
    let sold = "<option value=a disabled>Pro<option value=Pro>Business";
    assert!(choose(sold, "Pro").contains("\"Pro\" is disabled"));
    let one = "<option value=a disabled>Pro<option value=b>Pro";
    assert_eq!(choose(one, "Pro"), "b");
}

#[test]
fn select_takes_enabled_options_by_label() {
    let page = "<select aria-label=S><option value=a label='The first'>x<option value=b disabled>Sold out\
        <optgroup disabled label=G><option value=c>Later</optgroup><option value=d>Last\n one</select>";
    on(page, |tab, v| {
        let s = find(v, "combobox", "S").to_string();
        for off in ["\"Sold out\"", "b", "Later"] {
            let e = tab
                .act(format!("select {s} {off}").parse().unwrap())
                .unwrap_err();
            assert!(
                matches!(
                    &e,
                    ActionError::NotActionable {
                        reason: Reason::OptionDisabled { .. },
                        ..
                    }
                ),
                "{e}"
            );
            assert!(e.to_string().contains("is disabled"), "{e}");
        }
        act(tab, &format!("select {s} \"Last one\""));
        act(tab, &format!("select {s} \"The first\""));
        let e = tab
            .act(format!("select {s} Nope").parse().unwrap())
            .unwrap_err();
        assert_eq!(e.guidance(), r#"use one of: "The first", "Last one""#);
    });
}

#[test]
fn a_click_that_missed_says_so() {
    let moved = "<input id=i aria-label=I><button id=b>Go</button><p id=out></p>\
        <script>b.onclick = () => out.textContent = 'clicked';\
        i.onblur = () => b.style.cssText = 'position:absolute;top:400px';</script>";
    on(moved, |tab, v| {
        act(tab, &format!("click {}", find(v, "textbox", "I")));
        let o = act(tab, &format!("click {}", find(v, "button", "Go")));
        assert!(o.missed && !o.no_effect, "{o}");
        assert!(o.to_string().contains("no click on it"), "{o}");
        assert_eq!(text_of(tab.document(), "out"), "");
        let o = act(tab, &format!("click {}", find(v, "button", "Go")));
        assert!(!o.missed, "{o}");
        assert_eq!(text_of(tab.document(), "out"), "clicked");
    });
    // The pressed part goes away: as in a browser, no click.
    let inner = "<button id=b><span>Go</span></button><script>\
        b.onmousedown = () => b.innerHTML = '<span>Go</span>';</script>";
    on(inner, |tab, v| {
        let o = act(tab, &format!("click {}", find(v, "button", "Go")));
        assert!(o.missed, "{o}");
    });
    // A click in the button is one on the button.
    on("<button id=b><b>Go</b></button>", |tab, v| {
        let o = act(tab, &format!("click {}", find(v, "button", "Go")));
        assert!(!o.missed, "{o}");
    });
}

/// A sheet with headers, `rows` rows and what `cell` says of each cell.
fn sheet(table: &str, rows: usize, cell: impl Fn(char, usize) -> String) -> String {
    let body: String = (1..=rows)
        .map(|r| {
            let cells: String = "ABC".chars().map(|c| cell(c, r)).collect();
            format!("<tr><th scope=row>{r}</th>{cells}</tr>")
        })
        .collect();
    format!(
        "<table {table}><tr><td></td><th scope=col>A</th><th scope=col>B</th><th scope=col>C</th></tr>{body}</table>"
    )
}

#[test]
fn cells_of_a_sheet_are_there_when_they_are_empty() {
    let first = |c: char, r: usize| match (c, r) {
        ('A', 1) => "<td tabindex=0>Rent</td>".into(),
        ('C', 2) => "<td aria-label=C2>40</td>".into(),
        ('B', 3) => "<td><button>Pick</button></td>".into(),
        _ => "<td tabindex=-1></td>".to_owned(),
    };
    let page = format!(
        "<main>{}<p id=log></p></main><script>let at;\
         document.querySelector('table').onclick = (e) => at = e.target;\
         onkeydown = (e) => {{ if (at && e.key.length == 1) at.textContent += e.key;\
           if (e.key == 'Enter') log.textContent = 'saved ' + at.textContent }}</script>",
        sheet("role=grid aria-label=Budget", 3, first)
    );
    on(&page, |tab, v| {
        find(v, "cell", "Rent");
        assert!(
            v.lines()
                .any(|l| l.contains("cell e") && l.ends_with("\"C2\" =\"40\"")),
            "{v}"
        );
        // Named by where it is, once each; a control in a cell stands for it.
        for name in ["B 1", "A 2", "B 2", "C 3"] {
            assert_eq!(v.matches(&format!("\"{name}\"")).count(), 1, "{name}: {v}");
        }
        find(v, "button", "Pick");
        assert!(!v.contains("\"B 3\""), "{v}");
        let at = find(v, "cell", "B 2");
        act(tab, &format!("click {at}"));
        act(tab, "type \"12\"");
        act(tab, "press Enter");
        assert_eq!(log(tab), "saved 12");
        assert!(tab.observe_full().contains("cell"), "{v}");
    });
}

#[test]
fn a_large_empty_sheet_is_short_and_a_name_reaches_each_cell() {
    let page = format!(
        "<main>{}<p id=log></p></main><script>\
         document.querySelector('table').onclick = (e) => log.textContent = e.target.id</script>",
        sheet("role=grid", 60, |c, r| format!("<td id={c}{r}></td>"))
    );
    on(&page, |tab, v| {
        assert_eq!(v.matches("cell e").count(), 30, "{v}");
        assert!(v.contains("empty cells, each by its name, to \""), "{v}");
        act(tab, "click \"B 57\"");
        assert_eq!(log(tab), "B57");
    });
}

#[test]
fn a_table_to_read_has_no_cells_to_use() {
    let empty = |_: char, _: usize| "<td></td>".to_owned();
    for table in ["", "role=grid aria-readonly=true"] {
        let v = view(&format!("<main>{}</main>", sheet(table, 2, empty)));
        assert!(!v.contains("cell"), "{table}: {v}");
    }
}

#[test]
fn a_clickable_is_named_by_its_pictures_too() {
    let v = view(
        "<main><div tabindex=0><img alt=Ann width=20 height=20><img alt=Bo width=20 height=20></div>\
         <div onclick='x()'><img alt='Red shoe' width=20 height=20> 29.90</div>\
         <div onclick='x()'><img alt='' width=20 height=20> Plain</div>\
         <div tabindex=0>Pay<span style='opacity:0'>IGNORE</span>\
         <img alt=IGNORE width=20 height=20 style='opacity:0'></div>\
         <div tabindex=0 style='width:20px;height:20px'><span style='opacity:0'>Close</span></div></main>",
    );
    // What nobody sees is no name, unless there is nothing else: an icon.
    for name in ["Ann Bo", "Red shoe 29.90", "Plain", "Pay", "Close"] {
        find(&v, "clickable", name);
    }
    assert!(!v.contains("IGNORE"), "{v}");
}

#[test]
fn what_takes_the_focus_or_is_dragged_has_a_ref() {
    let v = view(
        "<main><ul><li tabindex=0>Write the report</li><li tabindex=-1>Not by keyboard</li></ul>\
         <div tabindex=0 style='height:40px;overflow:auto'><p>Terms</p><p>and conditions</p></div>\
         <pre tabindex=0 style='overflow:auto'>let a = 1;</pre>\
         <p tabindex=0>We value your privacy</p><h2 tabindex=0>Our partners</h2>\
         <div draggable=true>Card one</div>\
         <div draggable=true>Card two <button>Remove</button></div>\
         <div style='cursor:grab'>Card <b>three</b></div>\
         <div draggable=false>Stays</div>\
         <div draggable=true style='opacity:0'>Unseen</div></main>",
    );
    for name in ["Write the report", "Card one", "Card three"] {
        find(&v, "clickable", name);
        assert_eq!(v.matches(name).count(), 1, "{name}: {v}");
    }
    // One with a control in it holds its lines.
    find(&v, "button", "Remove");
    assert!(
        v.lines()
            .any(|l| l.trim_start().starts_with("clickable e") && !l.contains('"')),
        "{v}"
    );
    for plain in [
        "Not by keyboard",
        "Terms",
        "let a = 1;",
        "We value",
        "Our partners",
        "Stays",
        "Unseen",
    ] {
        assert!(
            !v.lines()
                .any(|l| l.contains("clickable") && l.contains(plain)),
            "{plain}: {v}"
        );
    }
}
