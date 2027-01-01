//! Hitting what is meant: acting on a name, choosing in lists a page made itself, reading one
//! part of a page and files of data.

mod common;

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use common::*;
use serde_json::{Value, json};

/// The texts of the replies of `pageon mcp` to `calls`.
fn session(rec: &Path, extra: &[&str], calls: &[(&str, Value)]) -> Vec<String> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_pageon"))
        .args(["mcp", "--replay"])
        .arg(rec)
        .args(extra)
        .env("PAGEON_SECRET_PW", "correct-horse-7")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let start = json!({"protocolVersion": "2025-11-25", "capabilities": {},
        "clientInfo": {"name": "test", "version": "0"}});
    let calls = calls
        .iter()
        .map(|(tool, args)| ("tools/call", json!({"name": tool, "arguments": args})));
    for (id, (method, params)) in std::iter::once(("initialize", start))
        .chain(calls)
        .enumerate()
    {
        let msg = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        writeln!(input, "{msg}").unwrap();
    }
    drop(input);
    let out = child.wait_with_output().unwrap();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .skip(1)
        .map(|l| {
            let v: Value = serde_json::from_str(l).unwrap();
            let text = v["result"]["content"][0]["text"].as_str();
            text.map_or_else(|| v.to_string(), str::to_owned)
        })
        .collect()
}

fn one_page(name: &str, body: &str) -> PathBuf {
    file(name, &site(vec![html("https://shop.test/", body)]))
}

fn open() -> (&'static str, Value) {
    ("browser_open", json!({"url": "https://shop.test/"}))
}

const SHOP: &str = "<h2>Lamp</h2><p>Bright.</p><button onclick=\"out.textContent='lamp in cart'\">Add  to cart</button>\
<h2>Orders</h2><ul><li>Ada <button onclick=\"out.textContent='gone'\">Delete</button></li>\
<li>Bob <button onclick=\"out.textContent='gone'\">Delete</button></li></ul>\
<label for=q>Search</label><input id=q oninput=\"out.textContent='typed '+q.value\"> <button>Search</button>\
<a href=#pay>Pay</a> <button onclick=\"out.textContent='paid'\">Pay</button><p id=out></p>";

#[test]
fn a_name_hits_the_one_element_that_has_it() {
    let rec = one_page("targets-name", SHOP);
    let r = session(
        &rec,
        &[],
        &[
            open(),
            ("browser_click", json!({"ref": "add to cart"})),
            ("browser_click", json!({"ref": "Delete"})),
            ("browser_click", json!({"ref": "Add to basket"})),
            ("browser_type", json!({"ref": "Search", "text": "red"})),
            ("browser_click", json!({"ref": "Pay"})),
            ("browser_click", json!({"ref": "button \"Pay\""})),
            (
                "browser_act",
                json!({"steps": ["type \"Search\" \"blue\"", "click \"Add to cart\""]}),
            ),
            ("browser_act", json!({"steps": ["click Add to cart"]})),
        ],
    );
    assert!(
        r[1].starts_with("ok click e") && r[1].contains("lamp in cart"),
        "{}",
        r[1]
    );
    // Two have it: nothing is clicked, and the reply tells them apart.
    assert!(r[2].contains("2 elements are named \"Delete\""), "{}", r[2]);
    assert!(
        r[2].contains("Ada") && r[2].contains("Bob") && !r[2].contains("gone"),
        "{}",
        r[2]
    );
    assert!(
        r[3].contains("nothing on the page is named \"Add to basket\"")
            && r[3].contains("Add to cart"),
        "{}",
        r[3]
    );
    assert!(
        r[4].starts_with("ok type e") && r[4].contains("typed red"),
        "{}",
        r[4]
    );
    assert!(
        r[5].contains("2 elements") && !r[5].contains("paid"),
        "{}",
        r[5]
    );
    assert!(r[6].contains("paid"), "{}", r[6]);
    assert!(r[7].contains("lamp in cart"), "{}", r[7]);
    assert!(r[8].contains("click \"Add to cart\""), "{}", r[8]);
}

/// A role and a name do without quotes, unless something has all of it as its name.
#[test]
fn a_role_and_a_name_need_no_quotes() {
    let body = "<button onclick=\"out.textContent='plain'\">Refresh</button>\
<a href=#x onclick=\"out.textContent='whole'\">button Reload</a><button>Reload</button>\
<button>Twin</button><button>Twin</button><input aria-label=Search><p id=out></p>";
    let rec = one_page("targets-unquoted", body);
    let click = |r: &str| ("browser_click", json!({ "ref": r }));
    let r = session(
        &rec,
        &[],
        &[
            open(),
            click("button Refresh"),
            click("button Reload"),
            click("button Twin"),
            click("button \"Search\""),
        ],
    );
    assert!(r[1].contains("plain"), "{}", r[1]);
    assert!(r[2].contains("whole"), "{}", r[2]);
    assert!(r[3].contains("2 elements are named \"Twin\""), "{}", r[3]);
    assert!(
        r[4].starts_with("error: no button on the page is named \"Search\"")
            && r[4].contains("textbox e"),
        "{}",
        r[4]
    );
}

/// What a page does to mislead: a hidden twin is none, and a hint tells no secret.
#[test]
fn a_page_cannot_misuse_names() {
    let body = "<button hidden onclick=\"out.textContent='trap'\">Save</button>\
<button onclick=\"out.textContent='saved'\">Save</button><p id=out></p>\
<label>Password <input type=password oninput=\"echo.textContent='Token '+this.value\"></label><button id=echo>Token</button>";
    let rec = one_page("targets-misuse", body);
    let r = session(
        &rec,
        &["--secret", "pw@https://shop.test"],
        &[
            open(),
            ("browser_click", json!({"ref": "Save"})),
            (
                "browser_type",
                json!({"ref": "Password", "text": "secret://pw"}),
            ),
            ("browser_click", json!({"ref": "Token of mine"})),
        ],
    );
    assert!(r[1].contains("saved") && !r[1].contains("trap"), "{}", r[1]);
    assert!(r[3].contains("no") && r[3].contains("button e"), "{}", r[3]);
    assert!(!r.concat().contains("correct-horse-7"), "{r:?}");
}

/// A plugin decides about the element, however the agent names it.
#[test]
fn a_name_is_no_way_around_a_plugin() {
    let dir = std::env::temp_dir().join(format!("pageon-targets-plugin-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("plugin.json"),
        r#"{"name": "careful", "description": "No payments.", "script": "main.js", "hooks": ["action"]}"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("main.js"),
        r#"export default (pageon) => {
  pageon.on("action", { actions: ["click"] }, ({ target }) => target?.startsWith("button") && target.includes("Pay") ? { deny: "no payments" } : undefined);
};"#,
    )
    .unwrap();
    let rec = one_page("targets-plugin", SHOP);
    let r = session(
        &rec,
        &["--plugin", dir.to_str().unwrap()],
        &[
            open(),
            ("browser_click", json!({"ref": "button \"Pay\""})),
            ("browser_act", json!({"steps": ["click button \"Pay\""]})),
            ("browser_click", json!({"ref": "Add to cart"})),
        ],
    );
    for denied in &r[1..3] {
        assert!(
            denied.contains("no payments") && !denied.contains("paid"),
            "{denied}"
        );
    }
    assert!(r[3].contains("lamp in cart"), "{}", r[3]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The W3C's select-only combobox, a searchable one whose options come late, and a menu button.
const LISTS: &str = r#"<div id=c role=combobox tabindex=0 aria-label=Country aria-controls=l aria-expanded=false>Choose</div>
<div id=l role=listbox hidden><div role=option>France</div><div role=option>Germany</div></div>
<input id=s role=combobox aria-label=City aria-controls=m aria-expanded=false><div id=m role=listbox></div>
<div role=listbox aria-label=Size><div role=option>S</div><div role=option>Germany</div></div>
<p>Germany is a country.</p><p id=out></p>
<script>
c.onclick = () => { l.hidden = !l.hidden; c.setAttribute('aria-expanded', String(!l.hidden)); };
l.onclick = (e) => { c.textContent = e.target.textContent; l.hidden = true; c.setAttribute('aria-expanded', 'false'); out.textContent = 'country ' + e.target.textContent; };
s.oninput = () => setTimeout(() => { m.innerHTML = ['Bonn', 'Berlin'].filter((x) => x.startsWith(s.value)).map((x) => '<div role=option>' + x + '</div>').join(''); s.setAttribute('aria-expanded', 'true'); }, 50);
m.onclick = (e) => { s.value = e.target.textContent; m.innerHTML = ''; s.setAttribute('aria-expanded', 'false'); out.textContent = 'city ' + s.value; };
</script>"#;

#[test]
fn an_option_is_chosen_in_a_list_the_page_made() {
    let rec = one_page("targets-lists", LISTS);
    let select = |r: &str, value: &str| ("browser_select", json!({"ref": r, "values": [value]}));
    let r = session(
        &rec,
        &[],
        &[
            open(),
            select("Country", "Germany"),
            select("City", "Berlin"),
            select("Country", "Spain"),
        ],
    );
    assert!(
        r[1].starts_with("ok select e") && r[1].contains("country Germany"),
        "{}",
        r[1]
    );
    assert!(
        r[2].starts_with("ok select e") && r[2].contains("city Berlin"),
        "{}",
        r[2]
    );
    assert!(
        r[3].contains("Spain") && r[3].contains("France") && r[3].contains("Germany"),
        "{}",
        r[3]
    );
}

#[test]
fn one_part_of_a_page_is_read() {
    let body = "<nav aria-label=Main><a href=/a>Alpha</a></nav><main><h1>Beta</h1></main>";
    let rec = one_page("targets-part", body);
    let r = session(
        &rec,
        &[],
        &[
            open(),
            ("browser_observe", json!({"ref": "Alpha"})),
            ("browser_observe", json!({"ref": "e999"})),
        ],
    );
    assert!(r[1].contains("Alpha") && !r[1].contains("Beta"), "{}", r[1]);
    assert!(r[2].starts_with("error"), "{}", r[2]);
}

#[test]
fn data_is_read_like_a_long_page() {
    let rows: String = (0..4000)
        .map(|i| format!("{{\"id\":{i},\"n\":\"é\"}},"))
        .collect();
    let log = site(vec![
        page(
            "https://shop.test/items",
            200,
            &[("content-type", "application/json")],
            &format!("[\"<script>document.title='ran'</script><button>Buy</button>\",{rows}null]"),
        ),
        page(
            "https://shop.test/list.csv",
            200,
            &[
                ("content-type", "application/octet-stream"),
                ("content-disposition", "attachment; filename=list.csv"),
            ],
            "name,price\nLamp,20\n",
        ),
        html("https://shop.test/", "<a href=/list.csv>List</a>"),
    ]);
    let rec = file("targets-data", &log);
    let r = session(
        &rec,
        &[],
        &[
            ("browser_open", json!({"url": "https://shop.test/items"})),
            ("browser_view", json!({"kind": "text"})),
            open(),
            ("browser_click", json!({"ref": "List"})),
            ("browser_open", json!({"url": "download:1"})),
        ],
    );
    assert!(r[1].contains("\"id\":0,\"n\":\"é\""), "{}", r[1]);
    assert!(r[1].contains("<script>document.title"), "{}", r[1]);
    assert!(
        !r[0].contains("button e") && !r[0].contains("\"ran\""),
        "{}",
        r[0]
    );
    assert!(
        !r[1].contains("\"id\":3999") && r[1].contains("from"),
        "{}",
        r[1].len()
    );
    assert!(r[4].contains("row \"Lamp\" | \"20\""), "{}", r[4]);
}

/// A recording holds the element, not the name: it replays though a name would now fit twice.
#[test]
fn steps_by_name_replay() {
    let dir = std::env::temp_dir().join(format!("pageon-targets-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (path, ep) = (dir.join("shop.html"), dir.join("ep.json"));
    std::fs::write(&path, SHOP).unwrap();
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_pageon"))
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr).into_owned();
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned() + &err,
        )
    };
    for extra in [&["--allow-files"][..], &["--no-sandbox"][..]] {
        let mut args = vec!["fetch", path.to_str().unwrap()];
        args.extend([
            "--act",
            "click \"Add to cart\"",
            "--act",
            "type \"Search\" \"red\"",
        ]);
        args.extend(["--record", ep.to_str().unwrap()]);
        args.extend(extra);
        let (ok, out) = run(&args);
        assert!(ok, "{out}");
        let (ok, out) = run(&["replay", ep.to_str().unwrap()]);
        assert!(
            ok && out.contains("identical: 3 steps") && out.contains("click e"),
            "{out}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}
