//! Container queries follow the size a container has in the layout the page is seen with.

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

fn shown(obs: &str, there: &[&str], gone: &[&str]) {
    for t in there {
        assert!(obs.contains(t), "{t} is missing:\n{obs}");
    }
    for t in gone {
        assert!(!obs.contains(t), "{t} is shown:\n{obs}");
    }
}

fn view(page: &str) -> String {
    let session = Session::new(Replay::new(site(vec![html("https://c.test/", page)])));
    open(&session, "https://c.test/").1
}

const CARD: &str = "<!doctype html><style>
    body { margin: 0 }
    .box { container-type: inline-size }
    .wide { display: none }
    @container (min-width: 400px) { .wide { display: block } .narrow { display: none } }
    </style>";

#[test]
fn components_show_the_variant_that_fits() {
    // Without and with scripts: two ways a page is laid out.
    for script in ["", "<script>1</script>"] {
        let obs = view(&format!(
            "{CARD}<style>
            .outer {{ container: outer / inline-size; width: 700px; padding: 0 50px }}
            @container outer (width: 700px) {{ .named {{ display: none }} }}
            @container outer (min-width: 750px) {{ .padded {{ display: none }} }}
            @container (min-width: 600px) {{ .inner {{ width: 300px }} }}
            .half {{ width: 50% }}
            .size {{ container-type: size; height: 90px }}
            @container (height: 90px) {{ .tall {{ display: none }} }}
            </style>
            <div class=box style='width: 500px'><p class=wide>Wide A</p><p class=narrow>Narrow A</p></div>
            <div class=box style='width: 300px'><p class=wide>Wide B</p><p class=narrow>Narrow B</p></div>
            <div class=outer>
                <div class='box inner'><p class=wide>Wide C</p><p class=narrow>Narrow C</p>
                    <p class=named>Named</p><p class=padded>Padded</p></div>
                <div class='box half'><p class=wide>Wide D</p><p class=narrow>Narrow D</p></div>
            </div>
            <div class=size><p class=tall>Tall</p></div>
            <p class=wide>No container</p>{script}"
        ));
        shown(
            &obs,
            &["Wide A", "Narrow B", "Narrow C", "Padded", "Narrow D"],
            &[
                "Narrow A",
                "Wide B",
                "Wide C",
                "Named",
                "Wide D",
                "Tall",
                "No container",
            ],
        );
    }
}

#[test]
fn a_container_is_sized_without_its_content() {
    let obs = view(
        "<!doctype html><style>
        .box { container-type: inline-size } .float { float: left; padding: 5px }
        .item { flex: 1 }
        </style>
        <div class='box float' id=a><p>Some words of text</p></div>
        <div style='display: flex; width: 300px'><div class='box item' id=b>Longwordinafirstcolumn</div>
            <div class='box item' id=c>x</div></div>
        <div class=box id=d style='container-type: size'><p>Text</p></div>
        <div class=box id=e><p style='margin: 20px 0; height: 10px'>Text</p></div>
        <p id=o></p><script>
        o.textContent = [a, b, c].map(e => e.offsetWidth).concat(d.offsetHeight, e.offsetHeight).join();
        </script>",
    );
    assert!(obs.contains("10,150,150,0,50"), "{obs}");
}

#[test]
fn content_follows_a_container_that_a_script_resizes() {
    let session = Session::new(Replay::new(site(vec![html(
        "https://c.test/",
        &format!(
            "{CARD}<div class=box id=box style='width: 300px'><p class=wide id=w>Wide</p><p class=narrow>Narrow</p></div>
            <p id=o></p><button onclick=\"box.style.width = '350px'\">Shrink</button><script>
            const seen = [getComputedStyle(w).display];
            box.style.width = '500px';
            seen.push(getComputedStyle(w).display);
            box.style.width = '200px';
            seen.push(getComputedStyle(w).display, w.offsetWidth);
            box.style.width = '450px';
            seen.push(w.offsetWidth);
            o.textContent = seen.join();
            </script>"
        ),
    )])));
    let (mut tab, obs) = open(&session, "https://c.test/");
    shown(&obs, &["Wide", "none,block,none,0,450"], &["Narrow"]);
    let button = find(&obs, "button", "Shrink");
    tab.act(pageon::Action::Click(button))
        .unwrap_or_else(|e| panic!("{e}"));
    let obs = tab.observe();
    shown(&obs, &["Narrow"], &["\"Wide\""]);
}

/// Rules that change the containers they ask about: a view comes.
#[test]
fn containers_that_answer_themselves_end() {
    let nested = "<div class=box>".repeat(30) + "<p>Deep</p>" + &"</div>".repeat(30);
    let obs = view(&format!(
        "<!doctype html><style>
        .box {{ container-type: inline-size; padding: 1px }}
        @container (min-width: 500px) {{ .box {{ width: 40% }} }}
        @container (max-width: 499px) {{ .box {{ width: 900px }} }}
        </style>{nested}<p>Shown</p><script>document.body.offsetWidth</script>"
    ));
    shown(&obs, &["Shown", "Deep"], &[]);
}

#[test]
fn content_follows_an_element_that_becomes_a_container() {
    let obs = view(
        "<!doctype html><style>
        .box { width: 300px } .on { container: side / inline-size }
        @container side (width < 400px) { #w { display: none } }
        </style>
        <div class=box id=box><p id=w>Wide</p></div><p id=o></p><script>
        const seen = [getComputedStyle(w).display];
        box.className = 'box on';
        seen.push(getComputedStyle(w).display);
        box.style.containerName = 'other';
        seen.push(getComputedStyle(w).display);
        box.className = 'box';
        seen.push(getComputedStyle(w).display);
        o.textContent = seen.join();
        </script>",
    );
    assert!(obs.contains("block,none,block,block"), "{obs}");
}
