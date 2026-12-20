import os

import pytest

from pageon_bench.agent import InvalidAction, parse
from pageon_bench.runner import RunConfig
from pageon_bench.spatial import Targets


def test_protocol_identity():
    options = dict(
        model="local",
        endpoint="local",
        formats=("pageon_full",),
        tasks=("grid",),
        runs=1,
        seed=1,
        budget=4000,
        max_steps=10,
    )
    text = RunConfig(**options)
    spatial = RunConfig(**options, spatial=True)
    assert text.key() != spatial.key()
    assert text.protocol == "single-action-v1" and spatial.protocol == "spatial-v4"


@pytest.mark.parametrize("reply", ["point 1 2", "drag 1 2 3 4"])
def test_opt_in(reply):
    with pytest.raises(InvalidAction):
        parse(reply)
    assert parse(reply, spatial=True).verb == reply.split()[0]


@pytest.mark.parametrize(
    "reply",
    [
        "drag 1 2 3",
        "point -1 5",
        "point nan 1",
        "point 1 2;done",
        "point 1 2.0\nclick e1",
        "drag 1 2 1 2",
        "point 2 3 4",
    ],
)
def test_invalid_geometry(reply):
    with pytest.raises(InvalidAction):
        parse(reply, spatial=True)


@pytest.fixture
def page():
    if not os.getenv("PAGEON_TEST_CHROMIUM"):
        pytest.skip("set PAGEON_TEST_CHROMIUM=1 to run live spatial checks")
    # BrowserGym owns a shared synchronous Playwright runtime after the first trial.
    from browsergym.core import _get_global_playwright

    with _get_global_playwright().chromium.launch() as browser:
        page = browser.new_page(viewport={"width": 300, "height": 200})
        page.set_content("""<style>body{margin:0}li{display:block;width:100px;height:40px}</style>
        <li>One</li><li>Two</li><li style="visibility:hidden">PRIVATE</li>
        <svg width="100" height="50"><circle id="PRIVATE" cx="30" cy="20" r="6"/></svg>
        <li style="opacity:0">PRIVATE</li>""")
        yield page


def test_visibility(page):
    import pageon

    for budget in (1, 12, 100, 4000):
        with Targets(page) as targets:
            targets.prepare(budget)
            text = targets.observe("word " * 300, budget)
            assert pageon.count_tokens(text) <= budget
            assert "PRIVATE" not in text
            if budget == 4000:
                assert "One" in text and "30 140" in text
                assert targets.command(parse("point 30 140", spatial=True)) == "mouse_click(30, 140)"
                assert "mouse" in targets.command(parse("drag 50 20 50 60", spatial=True))
            else:
                if "50 20" not in text:
                    with pytest.raises(InvalidAction):
                        targets.command(parse("point 50 20", spatial=True))


@pytest.mark.parametrize(
    "change",
    [
        "el.replaceWith(el.cloneNode(true))",
        "el.style.marginLeft='10px'",
        "el.style.opacity=0",
        "el.textContent='Other'",
        "el.insertAdjacentHTML('afterend','<div style=\"position:fixed;inset:0\"></div>')",
    ],
)
def test_stale_target(page, change):
    with Targets(page) as targets:
        targets.prepare(4000)
        page.locator("li").nth(1).evaluate("el => {" + change + "}")
        with pytest.raises(InvalidAction):
            targets.command(parse("drag 50 20 50 60", spatial=True))


def test_grid_labels_and_hidden_children(page):
    page.set_content("""<style>li{float:left;width:60px;height:60px;display:block}</style>
    <li><div>Left</div></li><li><div>Right</div></li>
    <li><div style="opacity:0">PRIVATE</div></li>""")
    with Targets(page) as targets:
        centers = targets.prepare(4000)
        assert '"Left" | ' in centers and '"Right"' in centers
        assert "PRIVATE" not in centers
        with pytest.raises(InvalidAction):
            targets.command(parse("point 3 3", spatial=True))


@pytest.mark.parametrize(
    "task,run_index", [("drag-items", 0), ("drag-items-grid", 0), *(("grid-coordinate", i) for i in range(3))]
)
def test_miniwob_reward(task, run_index, tmp_path, monkeypatch):
    """Fixed-seed controls use only the goal and displayed centers."""
    if not os.getenv("PAGEON_TEST_MINIWOB"):
        pytest.skip("set PAGEON_TEST_MINIWOB=1 after installing local fixtures and Chromium")
    import re

    from pageon_bench.agent import Usage
    from pageon_bench.capture import read_capture
    from pageon_bench.cli import miniwob_url
    from pageon_bench.runner import play

    monkeypatch.delenv("MINIWOB_URL", raising=False)
    monkeypatch.setenv("MINIWOB_URL", miniwob_url())

    class Controller:
        def act(self, messages):
            view = messages[-1]["content"]
            goal = view.splitlines()[0]
            cells = re.findall(r'(\d+ \d+) (?:li|circle)(?: "([^"]+)")?', view)
            if task == "grid-coordinate":
                x, y = map(int, re.search(r"\((-?\d+),\s*(-?\d+)\)", goal).groups())
                assert "plot X Y" in view
                return f"plot {x} {y}", Usage()
            name = goal.split()[2]
            (start,) = [pair for pair, label in cells if label == name]
            if task == "drag-items":
                assert "2nd position" in goal
                dest = cells[1][0]
            else:
                assert "bottom right" in goal
                dest = cells[-1][0]
            return f"drag {start} {dest}", Usage()

    cfg = RunConfig("control", "", ("pageon_full",), (task,), 1, 1, 4000, 1, spatial=True)
    episode = play(task, "pageon_full", cfg, run_index, Controller(), tmp_path)
    assert episode.success, episode
    (step,) = episode.steps
    assert step["observation_tokens"] <= cfg.budget
    assert read_capture(tmp_path / step["capture"])["extras"]["spatial"].startswith(("Centers", "Chart"))


def draw_chart(page):
    # Independent scatter grid. X decreases to the right, Y increases down.
    marks = "".join(
        f'<circle cx="{x}" cy="{y}" r="6" id="secret-{x}-{y}"/>' for y in (30, 70, 110) for x in (60, 110, 160, 210)
    )
    ticks = "".join(
        f'<text x="{x}" y="143">{v}</text>' for x, v in zip((60, 110, 160, 210), (40, 30, 20, 10), strict=True)
    )
    ticks += "".join(f'<text x="30" y="{y}">{v}</text>' for y, v in zip((30, 70, 110), (-5, 0, 5), strict=True))
    page.set_content(f"""<style>body{{margin:0}}text{{text-anchor:middle;dominant-baseline:middle}}</style>
        <svg width="280" height="180">{marks}{ticks}</svg>""")


def test_axis_values(page):
    draw_chart(page)
    with Targets(page) as targets:
        view = targets.prepare(2000)
        assert "plot X Y" in view and "secret" not in view
        assert targets.command(parse("point 160 30", spatial=True)) == "mouse_click(160, 30)"
        assert targets.command(parse("plot 20 -5", spatial=True)) == "mouse_click(160, 30)"
        with pytest.raises(InvalidAction):
            targets.command(parse("plot 21 -5", spatial=True))
        targets.prepare(80)
        with pytest.raises(InvalidAction):
            targets.command(parse("plot 20 -5", spatial=True))


@pytest.mark.parametrize(
    "change",
    [
        "el.remove()",
        "el.style.opacity=0",
        "el.style.fill='transparent'",
        "el.style.fillOpacity=0",
        "el.style.fill='none'",
        "el.textContent='45'",
        "el.parentNode.insertAdjacentHTML('beforeend', '<text x=\"60\" y=\"143\">99</text>')",
        "el.style.visibility='hidden'",
    ],
)
def test_axis_recheck(page, change):
    draw_chart(page)
    with Targets(page) as targets:
        assert "plot X Y" in targets.prepare(4000)
        page.locator("text").first.evaluate("el => {" + change + "}")
        with pytest.raises(InvalidAction):
            targets.command(parse("plot 20 -5", spatial=True))
    with Targets(page) as targets:
        assert "plot X Y" not in targets.prepare(4000)


def test_plot_grammar():
    assert parse("plot -2 0", spatial=True).ident == "-2 0"
    with pytest.raises(InvalidAction):
        parse("plot 0 0")
    for reply in ["plot +1 4;", "plot 0.1 1", "plot 1 1 2", "plot 1e5 2", "plot inf 3"]:
        with pytest.raises(InvalidAction):
            parse(reply, spatial=True)


def test_competing_scales(page):
    draw_chart(page)
    page.locator("svg").evaluate("""svg => {
      for (const tick of [...svg.querySelectorAll('text')].slice(0,4)) {
        const second = tick.cloneNode(true);
        second.setAttribute('y','10');
        second.textContent = String(Number(tick.textContent) + 10);
        svg.append(second);
      }
    }""")
    with Targets(page) as targets:
        assert "plot X Y" not in targets.prepare(4000)


def test_covered_label(page):
    draw_chart(page)
    page.evaluate("""() => document.body.insertAdjacentHTML('beforeend',
        '<div style="position:fixed;left:45px;top:130px;width:30px;height:30px"></div>')""")
    with Targets(page) as targets:
        assert "plot X Y" not in targets.prepare(4000)
