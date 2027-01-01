//! Drag and drop: trusted pointer drags, HTML drag and drop with `DataTransfer`,
//! drop zones, in-process and caged.

mod common;

use common::*;
use pageon::{Action, Budget, Dump, Files, LoadOptions, Replay, Sandbox, SandboxOptions, Session};
use pageon_env::Env;

const BOARD: &str = "<style>section{display:block;min-height:80px;margin:8px}</style>
<section id=todo aria-label=Todo><div id=c1 role=button draggable=true>Write report</div></section>
<section id=done aria-label=Done></section>
<p id=log></p>
<script>
const log = t => document.getElementById('log').textContent += t + ';';
const card = document.getElementById('c1');
card.addEventListener('dragstart', e => {
  e.dataTransfer.setData('text/plain', card.id);
  e.dataTransfer.effectAllowed = 'move';
  log('start ' + e.dataTransfer.types.join());
});
for (const col of document.querySelectorAll('section')) {
  col.addEventListener('dragover', e => {
    if (!col.dataset.seen) { col.dataset.seen = 1; log('over ' + col.id + ' [' + e.dataTransfer.getData('text/plain') + '] ' + e.dataTransfer.types.join()); }
    if (col.id === 'done') e.preventDefault();
  });
  col.addEventListener('drop', e => {
    e.preventDefault();
    const id = e.dataTransfer.getData('text/plain');
    col.append(document.getElementById(id));
    log('drop ' + id + ' on ' + col.id);
  });
}
document.addEventListener('dragend', e => log('end ' + e.dataTransfer.dropEffect));
document.addEventListener('mouseup', () => log('mouseup'));
</script>";

fn text_of_page<E: Env>(tab: &pageon::Tab<'_, E>) -> String {
    tab.view(Dump::Text, Budget::o200k(4000))
}

fn board() -> pageon_env::Log {
    site(vec![html("https://board.test/", BOARD)])
}

fn drag<E: Env>(
    tab: &mut pageon::Tab<'_, E>,
    from: (&str, &str),
    to: (&str, &str),
) -> pageon::Outcome {
    let obs = tab.observe_full();
    let a = find(&obs, from.0, from.1);
    let b = find(&obs, to.0, to.1);
    tab.act(
        format!("drag {a} {b}")
            .parse()
            .unwrap_or_else(|e| panic!("{e}")),
    )
    .unwrap_or_else(|e| panic!("{e}"))
}

#[test]
fn a_card_moves_with_html_drag_and_drop() {
    let session = Session::new(Replay::new(board()));
    let mut tab = session
        .open("https://board.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let out = drag(&mut tab, ("button", "Write report"), ("droptarget", "Done"));
    assert!(out.to_string().contains("dragged (dropped)"), "{out}");
    let t = text_of_page(&tab);
    // Data is readable at the start and the drop, protected in between (types only).
    assert!(t.contains("start text/plain;"), "{t}");
    assert!(t.contains("over done [] text/plain;"), "{t}");
    assert!(t.contains("drop c1 on done;end move;"), "{t}");
    assert!(!t.contains("mouseup"), "the drag took the pointer: {t}");
    let obs = tab.observe_full();
    let done = obs
        .split("region")
        .find(|p| p.contains("\"Done\""))
        .unwrap_or_default();
    assert!(done.contains("Write report"), "{obs}");
}

#[test]
fn a_target_that_does_not_accept_gets_no_drop() {
    let session = Session::new(Replay::new(board()));
    let mut tab = session
        .open("https://board.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let out = drag(&mut tab, ("button", "Write report"), ("droptarget", "Todo"));
    assert!(out.to_string().contains("not accepted"), "{out}");
    let t = text_of_page(&tab);
    assert!(!t.contains("drop"), "{t}");
    assert!(t.contains("end none;"), "{t}");
}

#[test]
fn pointer_driven_lists_reorder() {
    let page = "<style>li{display:block;height:40px}</style><ul id=list>
      <li role=button id=a>Alpha</li><li role=button id=b>Beta</li><li role=button id=c>Gamma</li></ul><p id=plog></p>
      <script>
      let dragging = null, moves = 0;
      list.addEventListener('pointerdown', e => { dragging = e.target; });
      document.addEventListener('pointermove', e => { if (dragging && e.buttons === 1) moves++; });
      document.addEventListener('pointerup', e => {
        if (!dragging) return;
        const over = e.target;
        if (over !== dragging && over.parentNode === list) list.insertBefore(dragging, over.nextSibling);
        plog.textContent = 'moves ' + moves + ' up on ' + over.id + ' order ' + [...list.children].map(x => x.id).join('');
        dragging = null;
      });
      list.addEventListener('click', () => plog.textContent += ' click');
      </script>";
    let session = Session::new(Replay::new(site(vec![html("https://list.test/", page)])));
    let mut tab = session
        .open("https://list.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let out = drag(&mut tab, ("button", "Alpha"), ("button", "Gamma"));
    assert!(out.to_string().contains("pointer drag"), "{out}");
    let t = text_of_page(&tab);
    // The click goes to the list, which holds press and release (UI Events, as in Chrome).
    assert!(t.contains("moves 4 up on c order bca click"), "{t}");
}

#[test]
fn a_cancelled_dragstart_stays_a_pointer_drag() {
    let page = "<div role=button draggable=true id=s>Source</div><div role=button id=t>Target</div><p id=o></p>
      <script>s.addEventListener('dragstart', e => e.preventDefault());
      document.addEventListener('mouseup', e => o.textContent = 'mouseup on ' + e.target.id);</script>";
    let session = Session::new(Replay::new(site(vec![html("https://c.test/", page)])));
    let mut tab = session
        .open("https://c.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let out = drag(&mut tab, ("button", "Source"), ("button", "Target"));
    assert!(out.to_string().contains("pointer drag"), "{out}");
    assert!(
        text_of_page(&tab).contains("mouseup on t"),
        "{}",
        text_of_page(&tab)
    );
}

#[test]
fn data_transfer_builds_file_lists() {
    // What Playwright's setInputFiles does over connectOverCDP.
    let page = "<input type=file id=f><p id=o></p><script>
      const dt = new DataTransfer();
      dt.items.add(new File(['hi there'], 'a.txt', {type: 'text/plain'}));
      dt.items.add('x', 'text/plain');
      let dup; try { dt.items.add('y', 'text/plain'); } catch (e) { dup = e.name; }
      f.files = dt.files;
      o.textContent = [dt.items.length, dt.types.join('+'), f.files.length, f.files[0].name,
        dt.items[0].kind, dt.items[1].type, dt.getData('text'), dup, dt.dropEffect, dt.effectAllowed,
        new DragEvent('drop', {dataTransfer: dt}).dataTransfer === dt].join(',');
    </script>";
    let session = Session::new(Replay::new(site(vec![html("https://d.test/", page)])));
    let tab = session
        .open("https://d.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(
        text_of_page(&tab).contains(
            "2,text/plain+Files,1,a.txt,file,text/plain,x,NotSupportedError,none,none,true"
        ),
        "{}",
        text_of_page(&tab)
    );
}

const ZONE: &str = "<div id=zone role=region aria-label='Drop files'>Drop here</div><p id=got></p><script>
  zone.addEventListener('dragover', e => e.preventDefault());
  zone.addEventListener('drop', async e => {
    e.preventDefault();
    const f = e.dataTransfer.files[0];
    got.textContent = f.name + ' ' + f.size + ' ' + (await f.text()) + ' ' + e.dataTransfer.types.join();
  });
</script>";

fn staged(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("pageon-drag-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{e}"));
    let p = dir.join("notes.txt");
    std::fs::write(&p, "dropped bytes").unwrap_or_else(|e| panic!("{e}"));
    p
}

#[test]
fn files_drop_on_drop_zones() {
    let env = Files::new(Replay::new(site(vec![html("https://zone.test/", ZONE)]))).with(
        "notes",
        staged("inproc"),
        ["https://zone.test"],
    );
    let session = Session::new(env);
    let mut tab = session
        .open("https://zone.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let obs = tab.observe_full();
    let zone = find(&obs, "droptarget", "Drop files");
    let out = tab
        .act(Action::Upload(zone.clone(), vec!["notes".into()]))
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(out.to_string().contains("dragged (dropped)"), "{out}");
    assert!(
        text_of_page(&tab).contains("notes.txt 13 dropped bytes Files"),
        "{}",
        text_of_page(&tab)
    );
    // Only staged names.
    let e = tab
        .act(Action::Upload(zone, vec!["passwd".into()]))
        .map(|o| o.to_string())
        .unwrap_or_else(|e| e.to_string());
    assert!(e.contains("not staged") && !e.contains("--file"), "{e}");
}

fn caged<E: pageon::Env>(env: E) -> Sandbox<E> {
    Sandbox::new(
        env,
        SandboxOptions {
            program: Some(env!("CARGO_BIN_EXE_pageon").into()),
            ..SandboxOptions::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"))
}

#[test]
fn caged_drags_and_drops() {
    let mut sb = caged(Replay::new(board()));
    let mut tab = sb
        .open("https://board.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let obs = tab.observe().unwrap_or_else(|e| panic!("{e}"));
    let a = find(&obs, "button", "Write report");
    let b = find(&obs, "droptarget", "Done");
    let out = tab
        .act(Action::Drag(a, b))
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(out.to_string().contains("dragged (dropped)"), "{out}");
    let env = Files::new(Replay::new(site(vec![html("https://zone.test/", ZONE)]))).with(
        "notes",
        staged("caged"),
        ["https://zone.test"],
    );
    let mut sb = caged(env);
    let mut tab = sb
        .open("https://zone.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let obs = tab.observe().unwrap_or_else(|e| panic!("{e}"));
    let zone = find(&obs, "droptarget", "Drop files");
    tab.act(Action::Upload(zone, vec!["notes".into()]))
        .unwrap_or_else(|e| panic!("{e}"));
    let obs = tab.observe().unwrap_or_else(|e| panic!("{e}"));
    assert!(obs.contains("notes.txt 13 dropped bytes Files"), "{obs}");
}

#[test]
fn replacing_either_endpoint_during_a_drag_stops_remaining_input() {
    for endpoint in ["source", "dest"] {
        let url = "https://board.test/";
        let page = format!(
            r#"<button id="source">Start</button><button id="dest">Finish</button>
            <p id="log">idle</p><script>
            const log = document.getElementById('log');
            document.getElementById('source').onpointerdown = () => {{
                log.textContent = 'pressed';
                const node = document.getElementById('{endpoint}');
                node.parentNode.replaceChild(node.cloneNode(true), node);
            }};
            document.addEventListener('pointerup', () => log.textContent = 'released');
            document.addEventListener('pointermove', () => {{
                if (log.textContent === 'pressed') log.textContent = 'moved';
            }});
            </script>"#
        );
        let rec = pageon::Recording::new(Replay::new(site(vec![html(url, &page)])));
        let session = Session::new(&rec);
        let mut tab = session.open(url, LoadOptions::default()).unwrap();
        let obs = tab.observe();
        let from = find(&obs, "button", "Start");
        let to = find(&obs, "button", "Finish");
        let result = tab.act(Action::Drag(from, to));
        assert_eq!(
            text_of(tab.document(), "log"),
            "pressed",
            "{endpoint}: {result:?}"
        );
        let err = result.unwrap_err();
        assert_eq!(err.kind(), "interrupted_drag");
        assert!(err.guidance().contains("inspect"));
        assert!(rec.log().truncated);
    }
}

#[test]
fn covering_the_destination_during_a_drag_stops_release() {
    let url = "https://board.test/";
    let page = r#"<button id="source">Start</button><button>Finish</button>
    <p id="log">idle</p><div id="cover"></div><script>
    const log = document.getElementById('log');
    document.getElementById('source').onpointerdown = () => {
        log.textContent = 'pressed';
        document.getElementById('cover').style.cssText =
            'position:fixed;inset:0;z-index:100;background:red';
    };
    document.addEventListener('pointerup', () => log.textContent = 'released');
    </script>"#;
    let env = Replay::new(site(vec![html(url, page)]));
    let session = Session::new(&env);
    let mut tab = session.open(url, LoadOptions::default()).unwrap();
    let obs = tab.observe();
    let result = tab.act(Action::Drag(
        find(&obs, "button", "Start"),
        find(&obs, "button", "Finish"),
    ));
    assert_eq!(text_of(tab.document(), "log"), "pressed", "{result:?}");
    assert_eq!(result.unwrap_err().kind(), "interrupted_drag");
}

/// Cards that move with the pointer only: no column has a ref.
const LANES: &str = r#"<main><h1>Board</h1><style>.lane{display:inline-block;width:200px;height:200px;vertical-align:top}</style>
<section class=lane aria-label=Open><h2>Open</h2><ul><li tabindex=0 aria-label=Lamp>Lamp</li></ul></section>
<section class=lane aria-label=Done><h2>Done</h2><ul></ul></section>
<div class=lane id=later><h2>Later</h2></div><div class=lane><h2>Twice</h2></div><div class=lane><h2>Twice</h2></div>
<section class=lane style="opacity:0" aria-label=Ghost></section><p id=log></p></main><script>
let held;
addEventListener('pointerdown', e => { log.textContent += 'press '; held = e.target.closest('li'); });
addEventListener('pointerup', e => {
  const lane = document.elementFromPoint(e.clientX, e.clientY)?.closest('.lane');
  if (held && lane) { lane.append(held); log.textContent += (lane.ariaLabel || lane.id) + ';'; }
});
</script>"#;

#[test]
fn a_card_is_dropped_on_a_column_by_its_name() {
    let url = "https://board.test/";
    let rec = pageon::Recording::new(Replay::new(site(vec![html(url, LANES)])));
    let session = Session::new(&rec);
    let mut tab = session.open(url, LoadOptions::default()).unwrap();
    let view = tab.observe();
    assert!(view.contains("## region \"Done\""), "{view}");
    let card = find(&view, "clickable", "Lamp");
    for to in ["region \"Done\"", "\"later\"", "\"Done\""] {
        let act: Action = format!("drag {card} {to}").parse().unwrap();
        tab.act(act).unwrap_or_else(|e| panic!("{to}: {e}"));
    }
    let done = "press Done;press later;press Done;";
    assert_eq!(text_of(tab.document(), "log"), done);
    let err = tab
        .act(Action::Drag(card.clone(), "Twice".into()))
        .unwrap_err();
    assert_eq!(err.kind(), "ambiguous_name", "{err}");
    let ghost = tab.act(Action::Drag(card.clone(), "Ghost".into()));
    assert!(ghost.is_err(), "{ghost:?}");
    let err = tab.act(Action::Drag(card, "Never".into())).unwrap_err();
    assert_eq!(err.kind(), "no_such_name", "{err}");
    assert_eq!(text_of(tab.document(), "log"), done);
    // A place is only for dropping.
    let err = tab
        .act(Action::Click("region \"Done\"".into()))
        .unwrap_err();
    assert_eq!(err.kind(), "no_such_name", "{err}");
    let log = rec.log();
    let steps: Vec<_> = log.steps.iter().map(|s| s.action.clone()).collect();
    assert!(steps[2].ends_with("heading \"Later\""), "{steps:?}");
}

/// A divider that only listens to the pointer and stops 80 px from where it starts, a card on
/// a free board, and a picture that goes nowhere.
const FREE: &str = "<style>body{margin:0}div{position:absolute;width:20px;height:20px}</style>
<div id=split role=button style='left:100px;top:10px'>Split</div>
<div id=card role=button style='left:100px;top:100px'>Card</div>
<div id=fixed role=button style='left:300px;top:10px'>Fixed</div>
<script>
for (const [el, max] of [[split, 180], [card, 900]]) {
  let from = null;
  el.onpointerdown = e => { from = [e.clientX - el.offsetLeft, e.clientY - el.offsetTop]; };
  document.addEventListener('pointermove', e => {
    if (!from || !e.isTrusted) return;
    el.style.left = Math.min(max, e.clientX - from[0]) + 'px';
    if (el === card) el.style.top = e.clientY - from[1] + 'px';
  });
  document.addEventListener('pointerup', () => { from = null; });
}
</script>";

#[test]
fn an_element_is_dragged_by_a_distance() {
    let session = Session::new(Replay::new(site(vec![html("https://free.test/", FREE)])));
    let mut tab = session
        .open("https://free.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    tab.observe();
    let mut go = |step: &str| {
        let action: Action = step.parse().unwrap_or_else(|e| panic!("{e}"));
        tab.act(action).map(|o| o.to_string())
    };
    for (step, told) in [
        ("drag \"Card\" by 120,-40", "it moved by 120,-40"),
        ("drag button \"Split\" by 50,0", "it moved by 50,0"),
        // Its page stops it at 180.
        ("drag \"Split\" by 120,0", "it moved by 30,0"),
        ("drag \"Fixed\" by 9,9", "it stayed where it was"),
        // Beyond the window the page goes on getting the pointer.
        ("drag \"Card\" by -900,0", "it moved by -900,0"),
    ] {
        let line = go(step).unwrap_or_else(|e| panic!("{step}: {e}"));
        assert!(line.contains(told), "{line}");
    }
    for wrong in ["drag e1 by 5", "drag e1 by a,b", "drag e1 by 1,99999"] {
        let e = wrong
            .parse::<Action>()
            .map_or_else(|e| e, |a| a.to_string());
        assert!(e.contains("drag e3 by 120,0"), "{e}");
    }
    let e = tab.act(Action::Drag("e1".into(), "by 5".into()));
    assert!(e.is_err_and(|e| e.to_string().contains("by 120,0")));
}

/// By a distance onto a drop zone: HTML drag and drop, as onto the zone itself.
#[test]
fn a_distance_ends_on_a_drop_zone() {
    let session = Session::new(Replay::new(board()));
    let mut tab = session
        .open("https://board.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    tab.observe();
    let step = "drag \"Write report\" by 0,90".parse();
    let out = tab
        .act(step.unwrap_or_else(|e| panic!("{e}")))
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(out.to_string().contains("dragged (dropped)"), "{out}");
    assert!(text_of_page(&tab).contains("drop c1 on done;end move;"));
}

/// What lies under a cover is not dragged, and a frame of another site gets nothing of a drag
/// that ends over it.
#[test]
fn a_distance_keeps_the_gates_and_the_document() {
    let cover = "<section role=dialog aria-label=Ask style='position:fixed;inset:0;background:#fff'>Sure?</section>";
    let frame = "<iframe src=https://other.test/ style='position:absolute;left:400px;top:0;width:300px;height:300px;border:0'></iframe>";
    let inner = "<p id=log>nothing yet</p><script>for (const t of ['pointermove', 'mousemove', 'pointerup', 'mouseup', 'dragover'])
        document.addEventListener(t, () => log.textContent = 'got ' + t);</script>";
    let session = Session::new(Replay::new(site(vec![
        html("https://free.test/covered", &format!("{FREE}{cover}")),
        html("https://free.test/", &format!("{FREE}{frame}")),
        html("https://other.test/", inner),
    ])));
    let mut tab = session
        .open("https://free.test/covered", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    tab.observe();
    let card = |by: &str| Action::Drag("button \"Card\"".into(), by.into());
    let e = tab.act(card("by 50,0"));
    assert!(e.is_err(), "{e:?}");
    let mut tab = session
        .open("https://free.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    tab.observe();
    tab.act(card("by 400,0")).unwrap_or_else(|e| panic!("{e}"));
    let view = tab.observe_full();
    assert!(view.contains("nothing yet"), "{view}");
}

/// A board that follows the pointer in its own rendering, as React libraries do: the page
/// learns of each move in the next frame and only then makes room.
const DRAWN: &str = "<style>body{margin:0}li{display:block;height:40px;width:200px}</style>
<ul id=list style='margin:0;padding:0'></ul><p id=log></p><script>
let items = ['Ada', 'Bob', 'Cid', 'Dee'], held = null, over = null, due = false;
const draw = () => { list.replaceChildren(...items.map(n => Object.assign(document.createElement('li'),
  { role: 'button', tabIndex: 0, textContent: n, onpointerdown: () => { held = n; } }))); };
const keep = new Map();
const order = () => { for (const n of items) { const li = [...list.children].find(l => l.textContent == n); list.append(li); } };
draw();
addEventListener('pointermove', e => {
  if (!held) return;
  over = Math.max(0, Math.min(items.length - 1, Math.floor(e.clientY / 40)));
  if (due) return;
  due = true;
  requestAnimationFrame(() => { due = false; if (!held) return;
    items = items.filter(n => n != held); items.splice(over, 0, held); order(); });
});
addEventListener('pointerup', e => { log.textContent = items.join() + ' ' + e.buttons; held = null; });
addEventListener('mousemove', e => { if (!held && log.dataset) log.dataset.buttons = e.buttons; });
</script>";

#[test]
fn a_list_that_makes_room_gets_each_move() {
    for (from, to, want) in [
        ("Ada", "Cid", "Bob,Cid,Ada,Dee"),
        ("Dee", "Ada", "Dee,Ada,Bob,Cid"),
    ] {
        let session = Session::new(Replay::new(site(vec![html("https://free.test/", DRAWN)])));
        let mut tab = session
            .open("https://free.test/", LoadOptions::default())
            .unwrap_or_else(|e| panic!("{e}"));
        drag(&mut tab, ("button", from), ("button", to));
        assert_eq!(text_of(tab.document(), "log"), format!("{want} 0"));
    }
}

/// HTML drag and drop in a list that moves the dragged element under the pointer, as
/// SortableJS does.
#[test]
fn a_dragged_element_may_take_the_place_of_its_target() {
    let page = "<ul id=list><li draggable=true>Ada</li><li draggable=true>Bob</li><li draggable=true>Cid</li></ul><p id=log></p><script>
      let held;
      list.ondragstart = e => { held = e.target; };
      list.ondragover = e => { e.preventDefault(); const li = e.target.closest('li');
        if (li && li != held) li.after(held); };
      list.ondragend = () => { log.textContent = [...list.children].map(l => l.textContent).join(); };
    </script>";
    let session = Session::new(Replay::new(site(vec![html("https://free.test/", page)])));
    let mut tab = session
        .open("https://free.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let obs = tab.observe_full();
    let of = |name: &str| {
        let line = obs
            .lines()
            .find(|l| l.contains(name))
            .unwrap_or_else(|| panic!("{obs}"));
        let word = line
            .split_whitespace()
            .find(|w| w.starts_with('e') && w[1..].parse::<u32>().is_ok());
        word.unwrap_or_else(|| panic!("{line}")).to_string()
    };
    let out = tab
        .act(Action::Drag(of("Ada"), of("Cid")))
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(out.to_string().contains("dragged (dropped)"), "{out}");
    assert_eq!(text_of(tab.document(), "log"), "Bob,Cid,Ada");
}

/// The page takes the target away while the button is down: nothing is released on what is
/// there instead, and the next move has no button.
#[test]
fn a_target_that_goes_during_the_moves_ends_the_drag() {
    let page = "<style>body{margin:0}button{position:absolute;left:0;width:100px;height:40px}</style>
      <button id=a style='top:0'>Start</button><button id=b style='top:200px'>Finish</button>
      <p id=log style='position:absolute;top:300px'>idle</p><script>
      let moves = 0;
      a.onpointerdown = () => { log.textContent = 'pressed'; };
      addEventListener('pointermove', e => { if (log.textContent == 'pressed' && ++moves == 2) b.remove();
        if (moves > 2) log.textContent += ' ' + e.buttons; });
      addEventListener('pointerup', () => { log.textContent += ' released'; });
    </script>";
    let session = Session::new(Replay::new(site(vec![html("https://free.test/", page)])));
    let mut tab = session
        .open("https://free.test/", LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let obs = tab.observe();
    let (a, b) = (
        find(&obs, "button", "Start"),
        find(&obs, "button", "Finish"),
    );
    let e = tab.act(Action::Drag(a.clone(), b)).unwrap_err();
    assert_eq!(e.kind(), "interrupted_drag");
    assert_eq!(text_of(tab.document(), "log"), "pressed");
    tab.act("hover 300,20".parse().unwrap_or_else(|e| panic!("{e}")))
        .unwrap_or_else(|e| panic!("{e}"));
    let log = text_of(tab.document(), "log");
    assert!(!log.contains("released") && !log.contains('1'), "{log}");
}

/// Shelves in a room that scrolls by itself while something is dragged near its edge.
fn shelves(more: &str) -> String {
    format!(
        "<style>body{{margin:0}}#room{{height:300px;width:400px;overflow:auto}}section{{height:200px;background:#eee}}</style>
        <div id=room><ul><li draggable=true>kettle</li></ul>
        <section aria-label=One></section><section aria-label=Two></section><section aria-label=Three></section><section aria-label=Four></section></div>
        <p id=log>idle</p><script>let edge = 0, on = false; const log = document.getElementById('log'), room = document.getElementById('room');
        setInterval(() => {{ if (edge) room.scrollTop += edge; {more} }}, 16);
        room.ondragstart = e => {{ on = true; e.dataTransfer.setData('text/plain', 'kettle'); }};
        addEventListener('dragover', e => {{ const b = room.getBoundingClientRect();
          edge = e.clientY > b.bottom - 50 ? 10 : e.clientY < b.top + 50 ? -10 : 0; }});
        addEventListener('dragend', () => {{ edge = 0; on = false; }});
        for (const s of document.querySelectorAll('section')) {{ s.ondragover = e => e.preventDefault();
          s.ondrop = e => {{ log.textContent = e.dataTransfer.getData('text/plain') + ' on ' + s.ariaLabel; }}; }}</script>"
    )
}

fn drag_to(page: &str, to: &str) -> (Result<String, String>, String) {
    let url = "https://board.test/";
    let session = Session::new(Replay::new(site(vec![html(url, page)])));
    let mut tab = session
        .open(url, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let action = format!("drag \"kettle\" \"{to}\"");
    let done = tab.act(action.parse().unwrap_or_else(|e| panic!("{e}")));
    let log = text_of(tab.document(), "log");
    (done.map(|o| o.to_string()).map_err(|e| e.to_string()), log)
}

#[test]
fn a_drag_follows_its_target() {
    for to in ["One", "Two", "Four"] {
        let (done, log) = drag_to(&shelves(""), to);
        assert_eq!(log, format!("kettle on {to}"), "{done:?}");
    }
}

/// It is let go after a while, over nothing.
#[test]
fn a_target_that_never_stands_still_gets_nothing() {
    let away = "if (on) document.querySelectorAll('section').forEach(s => { s.style.transform = `translateX(${(on = on + 900)}px)`; });";
    let (done, log) = drag_to(&shelves(away), "Two");
    assert_eq!(log, "idle", "{done:?}");
    let e = done.expect_err("no drop");
    assert!(e.contains("its target moved away"), "{e}");
}
