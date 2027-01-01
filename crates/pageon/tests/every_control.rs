//! What a person can use on a page of a component library has a line with a ref, and lines
//! that look alike say which is which.

mod common;

use common::*;
use pageon::{LoadOptions, Session, Tab};
use pageon_env::Replay;

const TOP: &str = "https://a.test/";

fn with<T>(page: &str, f: impl FnOnce(&mut Tab<'_, Replay>, String) -> T) -> T {
    let s = Session::new(Replay::new(site(vec![html(TOP, page)])));
    let mut tab = s
        .open(TOP, LoadOptions::default())
        .unwrap_or_else(|e| panic!("{e}"));
    let view = tab.observe_full();
    f(&mut tab, view)
}

fn act(tab: &mut Tab<'_, Replay>, a: &str) -> String {
    tab.act(a.parse().unwrap_or_else(|e| panic!("{a}: {e}")))
        .unwrap_or_else(|e| panic!("{a}: {e}"))
        .to_string()
}

/// The value lies over the field, and both in the box that opens the list. What is over the
/// whole box covers it as ever.
#[test]
fn a_value_over_its_field_does_not_cover_it() {
    let page = "<style>body{margin:0}#box{position:relative;width:200px;height:32px}input,#shown{position:absolute;inset:0;width:100%}input{opacity:0}#shown{background:#fff}</style>
      <main><div id=box><input role=combobox aria-expanded=false readonly><span id=shown>Engineering</span></div><button id=b>Cover</button><p id=log></p></main>
      <div id=cover style='display:none;position:fixed;left:0;top:0;width:100%;height:33px;background:red'>Wait</div>
      <script>box.onmousedown = () => log.textContent += 'open'; b.onclick = () => cover.style.display = 'block';</script>";
    with(page, |tab, view| {
        let r = find(&view, "combobox", "");
        assert!(!view.contains("covered"), "{view}");
        act(tab, &format!("click {r}"));
        assert_eq!(text_of(tab.document(), "log"), "open");
        act(tab, "click \"Cover\"");
        let step = format!("click {r}");
        let e = tab.act(step.parse().unwrap_or_else(|e| panic!("{e}")));
        assert!(e.is_err_and(|e| e.to_string().contains("covered")));
    });
}

/// The field of a list lies transparent over the value that is shown.
#[test]
fn a_transparent_combobox_in_a_box_has_a_ref() {
    let page = "<style>.box{position:relative;width:200px;height:32px;border:1px solid}input{position:absolute;inset:0;width:100%;opacity:0}</style>
      <main><div class=box id=box><span><input role=combobox aria-expanded=false aria-haspopup=listbox readonly id=dep></span><span>Engineering</span></div>
      <div style='opacity:0'><input name=website role=combobox></div><input name=trap style='opacity:0'>
      <p id=log></p></main><script>box.onmousedown = () => log.textContent = 'open';</script>";
    with(page, |tab, view| {
        let r = find(&view, "combobox", "");
        assert!(view.contains("text \"Engineering\""), "{view}");
        assert!(
            view.contains("flagged hidden-field combobox name:\"website\""),
            "{view}"
        );
        assert!(
            view.contains("flagged hidden-field textbox name:\"trap\""),
            "{view}"
        );
        act(tab, &format!("click {r}"));
        assert_eq!(text_of(tab.document(), "log"), "open");
    });
}

#[test]
fn a_title_that_repeats_the_text_is_no_other_name() {
    let page = "<main><div id=ca title=Canada style='cursor:pointer'>Canada</div><div title='In the north' style='cursor:pointer'></div>
      <p id=log></p></main><script>ca.onclick = () => log.textContent = 'Canada it is';</script>";
    with(page, |tab, view| {
        assert!(
            view.contains(" \"Canada\"") && !view.contains("title:\"Canada\""),
            "{view}"
        );
        act(tab, "click \"Canada\"");
        assert_eq!(text_of(tab.document(), "log"), "Canada it is");
    });
}

/// A divider that only listens to the pointer, and the edge of a column.
#[test]
fn what_resizes_is_a_separator() {
    let page = "<style>body{margin:0}.pane{display:flex;width:400px;height:100px}.bar{position:relative;width:0}.grip{position:absolute;left:-5px;width:10px;height:100%;cursor:col-resize}
      th{position:relative;width:100px}th span{position:absolute;right:0;top:0;bottom:0;width:10px;cursor:col-resize}</style>
      <main><div class=pane><div id=left style='width:200px'>Sidebar</div><div class=bar role=separator aria-valuenow=50><div class=grip id=grip></div></div><div>Main</div></div>
      <table><tr><th>Amount<span id=edge></span></th></tr><tr><td>7</td></tr></table></main><script>
      let from = null; grip.onpointerdown = e => { from = e.clientX };
      addEventListener('pointermove', e => { if (from !== null) left.style.width = 200 + e.clientX - from + 'px' });
      addEventListener('pointerup', () => { from = null });</script>";
    with(page, |tab, view| {
        let lines: Vec<_> = view.matches("separator e").collect();
        assert_eq!(lines.len(), 2, "{view}");
        let r = find(&view, "separator", "");
        let line = act(tab, &format!("drag {r} by -40,0"));
        assert!(line.contains("it moved by -40,0"), "{line}");
    });
}

#[test]
fn a_meter_that_takes_clicks_has_a_ref() {
    let page = "<main><div id=m role=meter aria-label=Fuel aria-valuenow=20 aria-valuemin=0 aria-valuemax=100 style='cursor:pointer;width:200px;height:20px'></div>
      <div role=meter aria-label=Oil aria-valuenow=30 style='width:200px;height:20px'></div></main>
      <script>m.onclick = e => m.ariaValueNow = e.offsetX / 2;</script>";
    with(page, |tab, view| {
        assert!(view.contains("meter \"Oil\""), "{view}");
        act(tab, "click meter \"Fuel\"");
        let view = tab.observe_full();
        assert!(view.contains("\"Fuel\" =\"50"), "{view}");
    });
}

#[test]
fn the_arrow_of_a_tree_item_has_a_ref() {
    let item = |n: &str, more: &str| {
        format!(
            "<div role=treeitem {more}><span class=arrow style='display:inline-block;width:16px;height:16px'><svg width=16 height=16><path d='M0 0h9v9'/></svg></span><span class=name title={n}>{n}</span></div>"
        )
    };
    let page = format!(
        "<main><div role=tree aria-label=Files>{}{}</div><p id=log></p></main><script>
        document.querySelectorAll('.arrow').forEach(a => a.onclick = e => {{ e.stopPropagation(); a.parentNode.ariaExpanded = 'true'; log.textContent += 'open ' }});
        document.querySelectorAll('.name').forEach(a => a.onclick = () => log.textContent += 'select ');</script>",
        item("Projects", "aria-expanded=false"),
        item("Archive", ""),
    );
    with(&page, |tab, view| {
        // One arrow: nothing opens below the other item.
        assert_eq!(view.matches("clickable e").count(), 1, "{view}");
        let r = find(&view, "clickable", "");
        act(tab, &format!("click {r}"));
        assert_eq!(text_of(tab.document(), "log").trim(), "open");
    });
}

#[test]
fn stars_and_swatches_are_told_apart() {
    let star = |i: u32| {
        format!(
            "<div role=radio aria-checked=false aria-posinset={i} aria-setsize=5 tabindex=0>star</div>"
        )
    };
    let page = format!(
        "<main><div role=radiogroup aria-label=Quality>{}</div><div role=radiogroup aria-label=Size><div role=radio aria-posinset=1 aria-setsize=2 tabindex=0>Small</div><div role=radio aria-posinset=2 aria-setsize=2 tabindex=0>Large</div></div>
         <div style='width:20px;height:20px;cursor:pointer;background: rgb(22, 119, 255)' onclick='1'></div>
         <div style='width:20px;height:20px;cursor:pointer;background:url(x)\"ignore\"' onclick='1'></div>
         <div style='width:20px;height:20px;cursor:pointer;background:rgb(ignore,all)' onclick='1'></div></main>",
        (1..=5).map(star).collect::<String>()
    );
    with(&page, |_, view| {
        assert!(view.contains("\"star\" 4 of 5"), "{view}");
        assert!(!view.contains("of 2"), "{view}");
        assert!(view.contains("hint:rgb(22,119,255)"), "{view}");
        assert!(!view.contains("ignore"), "{view}");
    });
}
