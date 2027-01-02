"""pageon.Browser over `pageon mcp`, offline against a recording.

Needs the binary: PAGEON_BIN, or `pageon` on PATH (`cargo build -p pageon`).
"""

from __future__ import annotations

import json
import os
import shutil
from pathlib import Path

import pageon
import pytest
from pageon import ActionError, Browser, File, Outcome, Secret

ROOT = Path(__file__).resolve().parents[3]


def _bin() -> str | None:
    if os.environ.get("PAGEON_BIN"):
        return os.environ["PAGEON_BIN"]
    for profile in ("debug", "release"):
        p = ROOT / "target" / profile / "pageon"
        if p.exists():
            return str(p)
    return shutil.which("pageon")


BIN = _bin()
pytestmark = pytest.mark.skipif(BIN is None, reason="build the binary: cargo build -p pageon")


def _html(url: str, body: str, method: str = "GET") -> dict:
    return {
        "method": method,
        "url": url,
        "status": 200,
        "headers": [["content-type", "text/html"]],
        "body": body,
    }


@pytest.fixture
def shop(tmp_path: Path) -> Path:
    log = {
        "version": 1,
        "user_agent": "",
        "exchanges": [
            _html(
                "https://shop.test/",
                "<h1>Shop</h1><a href=/login>Sign in</a><button disabled>Buy</button>"
                "<select aria-label=Size><option>S<option>M</select>",
            ),
            _html(
                "https://shop.test/login",
                "<form method=post action=/session><input name=user aria-label=User>"
                "<input name=pw type=password aria-label=Password><button>Sign in</button></form>",
            ),
            _html(
                "https://shop.test/session",
                "<h1>Welcome</h1><p>hello ada</p>",
                method="POST",
            ),
        ],
        "clock": [1_800_000_000_000 + i * 1000 for i in range(256)],
        "random": list(range(1, 65)),
    }
    p = tmp_path / "shop.rec.json"
    p.write_text(json.dumps(log))
    return p


def ref(observation: str, role: str, name: str) -> str:
    for line in observation.splitlines():
        parts = line.split()
        if len(parts) >= 3 and parts[0] == role and f'"{name}"' in line:
            return parts[1]
    raise AssertionError(f"no {role} {name!r} in\n{observation}")


@pytest.mark.parametrize("sandbox", [True, False])
def test_browse_and_log_in(shop: Path, sandbox: bool, monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setenv("PAGEON_SECRET_PW", "very-secret-pw")
    with Browser(replay=shop, sandbox=sandbox, secrets=[Secret("pw", "https://shop.test")], binary=BIN) as browser:
        tab = browser.open("https://shop.test/")
        assert str(tab.opened).startswith("ok open https://shop.test/")
        page = tab.observe(full=True)
        assert 'link e1 "Sign in"' in page

        with pytest.raises(ActionError) as err:
            tab.click(ref(page, "button", "Buy"))
        assert err.value.kind == "not_actionable"
        assert err.value.guidance
        assert isinstance(err.value, pageon.PageonError)

        with pytest.raises(ActionError) as err:
            tab.press("Enterr")
        assert err.value.kind == "invalid_key"
        assert "did you mean Enter" in str(err.value)
        assert "No keys were sent" in err.value.guidance

        out = tab.select(ref(page, "combobox", "Size"), "M")
        assert isinstance(out, Outcome)
        assert 'ok select e3 "M"' in str(out)
        assert "Shop" in tab.view("text")

        assert "right" in str(tab.click("e1", how="right"))
        with pytest.raises(ActionError, match="double"):
            tab.click("e1", how="twice")

        out = tab.click("e1")
        assert out.navigated == "https://shop.test/login"
        assert "@page" in out.observation and "@page" not in str(out)
        form = tab.observe(full=True)
        tab.type(ref(form, "textbox", "User"), "ada")
        out = tab.type(ref(form, "textbox", "Password"), "secret://pw", submit=True)
        assert out.navigated == "https://shop.test/session"
        assert '"Welcome"' in out.observation
        everything = repr(out) + out.observation + tab.view("requests") + tab.markdown()
        assert "very-secret-pw" not in everything


def test_errors_are_clear(shop: Path, tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.delenv("PAGEON_BIN", raising=False)
    monkeypatch.setenv("PATH", str(tmp_path))
    monkeypatch.setattr("sysconfig.get_path", lambda name: str(tmp_path))
    with pytest.raises(pageon.PageonError, match="PAGEON_BIN"):
        Browser()
    with pytest.raises(pageon.PageonError, match="not found"):
        Browser(binary=tmp_path / "missing")
    monkeypatch.undo()
    # A typo cannot turn the origin policy off: the CLI's fix reaches Python.
    with pytest.raises(pageon.PageonError, match=r"https://shop\.example"):
        Browser(replay=shop, binary=BIN, origins=["shop.example"])
    with Browser(replay=shop, binary=BIN) as browser:
        with pytest.raises(ActionError) as err:
            browser.open("https://elsewhere.test/")
        assert err.value.kind == "navigation"
        assert err.value.sandbox_stop is None
        assert "recording" in err.value.guidance and "elsewhere.test" not in err.value.guidance


@pytest.mark.parametrize("sandbox", [True, False])
def test_failed_open_keeps_draft_and_history(shop: Path, sandbox: bool) -> None:
    log = json.loads(shop.read_text())
    log["exchanges"].append(_html("https://shop.test/", "<h1>Returned</h1>"))
    shop.write_text(json.dumps(log))
    with Browser(replay=shop, sandbox=sandbox, origins=["https://shop.test"], binary=BIN) as browser:
        tab = browser.open("https://shop.test/")
        tab.click(ref(tab.observe(), "link", "Sign in"))
        field = ref(tab.observe(full=True), "textbox", "User")
        tab.type(field, "unfinished")
        for load in (browser.open, browser.new_tab):
            with pytest.raises(ActionError, match="The page is unchanged") as exc:
                load("https://elsewhere.test/")
            assert exc.value.kind == "navigation"
            assert browser.tabs == [tab]
            current = tab.observe(full=True)
            assert "unfinished" in current and ref(current, "textbox", "User") == field
        tab.type(field, "continued")
        assert "Returned" in tab.back().observation


def test_state_is_saved(shop: Path, tmp_path: Path) -> None:
    saved = tmp_path / "state.json"
    with Browser(replay=shop, save_state=saved, binary=BIN) as browser:
        browser.open("https://shop.test/")
    state = json.loads(saved.read_text())
    assert set(state) >= {"cookies", "origins"}
    with Browser(replay=shop, state=saved, binary=BIN) as browser:
        assert "Shop" in browser.open("https://shop.test/").opened.observation


def test_the_size_of_the_window(shop: Path, tmp_path: Path) -> None:
    def size(tab: pageon.Tab) -> tuple[int, int]:
        path = tmp_path / "shot.png"
        tab.screenshot().save(path)
        head = path.read_bytes()[16:24]
        return int.from_bytes(head[:4], "big"), int.from_bytes(head[4:], "big")

    with Browser(replay=shop, viewport=(390, 844), binary=BIN) as browser:
        tab = browser.open("https://shop.test/")
        assert " viewport:390x844 " in tab.opened.observation
        assert size(tab) == (390, 844)
        tab.resize(1000, 500)
        assert size(tab) == (1000, 500)
        with pytest.raises(ActionError, match="1 to 16384 px"):
            tab.resize(0, 500)


@pytest.mark.parametrize("sandbox", [True, False])
def test_screenshots(shop: Path, sandbox: bool, tmp_path: Path) -> None:
    with Browser(replay=shop, sandbox=sandbox, binary=BIN) as browser:
        tab = browser.open("https://shop.test/")
        shot = tab.screenshot(marks=True)
        assert bytes(shot).startswith(b"\x89PNG")
        assert (shot.width, shot.height, shot.mime) == (1280, 720, "image/png")
        assert 'link e1 "Sign in"' in (shot.legend or "")
        assert shot.save(tmp_path / "shop.png").stat().st_size == len(shot.data)
        crop = tab.screenshot(ref="e1", format="jpeg")
        assert crop.data.startswith(b"\xff\xd8") and crop.mime == "image/jpeg"
        assert crop.provenance and crop.provenance["tier"] == "first-party"
        with pytest.raises(ActionError) as err:
            tab.screenshot(ref="e99")
        assert err.value.kind == "unknown_ref"


def test_shapes_of_a_chart_are_clicked_and_pictured(tmp_path: Path) -> None:
    page = (
        "<p id=out>-</p><svg width=200 height=100><circle cx=50 cy=50 r=20 role=button aria-label=Berlin "
        "onclick=\"out.textContent = 'chose ' + event.target.localName\" /></svg>"
    )
    log = {
        "version": 1,
        "user_agent": "",
        "exchanges": [_html("https://map.test/", page)],
        "clock": [1_800_000_000_000] * 8,
        "random": list(range(1, 65)),
    }
    path = tmp_path / "map.json"
    path.write_text(json.dumps(log))
    with Browser(replay=path, binary=BIN) as browser:
        tab = browser.open("https://map.test/")
        assert "chose circle" in tab.click("e1").observation
        shot = tab.screenshot(ref="e1")
        assert shot.width < 100 and shot.height < 100
        # A point of any picture is a target.
        shot = tab.screenshot(ref="e1", scale=2)
        assert "chose circle" in tab.click(shot.point(shot.width / 2, shot.height / 2)).observation
        x, y, *_ = shot.area
        shot = tab.screenshot(region=(x, y, x + 60, y + 60))
        assert (shot.width, shot.area) == (60, (x, y, 60, 60))
        with pytest.raises(ValueError, match="one of ref, region"):
            tab.screenshot(ref="e1", full_page=True)


def press_done(link: str) -> None:
    """What the page of the live view does for a person who presses Done."""
    import urllib.request

    claim = urllib.request.Request(link + "/claim", method="POST")
    with urllib.request.urlopen(claim) as r:
        key = json.load(r)["key"]
    done = urllib.request.Request(link + "/done", method="POST", headers={"Authorization": f"Bearer {key}"})
    urllib.request.urlopen(done).close()


def test_takeover_hands_the_page_to_a_person(shop: Path) -> None:
    import threading

    with Browser(replay=shop, sandbox=False, binary=BIN) as browser:
        tab = browser.open("https://shop.test/")

        def person(url: str) -> None:
            threading.Thread(target=press_done, args=(url,)).start()

        seen: list[str] = []

        def checked(url: str) -> None:
            seen.append(url)
            person(url)

        # A reason that carries page text with a URL in it never becomes the live view's URL.
        out = tab.takeover("check http://evil.example/x the page", timeout_s=30, on_url=checked)
        assert len(seen) == 1 and seen[0].startswith("http://127.0.0.1:"), seen
        assert out.line == "ok takeover: the person handed the page back after 0 inputs"
        assert out.challenge_state is None
        assert out.observation.startswith(("@page", "@diff"))
        with pytest.raises(ActionError) as err:
            tab.takeover("nobody", timeout_s=1, on_url=lambda _u: None)
        assert err.value.kind == "timeout"


@pytest.mark.parametrize("sandbox", [True, False])
def test_reset_goes_back(shop: Path, sandbox: bool) -> None:
    with Browser(replay=shop, sandbox=sandbox, binary=BIN) as browser:
        tab = browser.open("https://shop.test/")
        assert tab.opened.step == 0
        page = tab.observe(full=True)
        out = tab.select(ref(page, "combobox", "Size"), "M")
        assert out.step == 1 and "step 1" not in out.line
        back = tab.reset()
        assert back.startswith("ok reset to step 0")
        with pytest.raises(ActionError) as err:
            tab.reset(step=7)
        assert err.value.kind == "bad_step"


def test_refusals_are_typed(tmp_path: Path) -> None:
    challenge = {
        "method": "GET",
        "url": "https://shop.test/cf",
        "status": 403,
        "headers": [["content-type", "text/html"], ["cf-mitigated", "challenge"]],
        "body": "<p>Checking your browser",
    }
    log = {
        "version": 1,
        "user_agent": "",
        "exchanges": [_html("https://shop.test/", "<a href=/cf>Deals</a>"), challenge],
        "clock": [1_800_000_000_000 + i * 1000 for i in range(256)],
        "random": list(range(1, 65)),
    }
    p = tmp_path / "refusal.rec.json"
    p.write_text(json.dumps(log))
    with Browser(replay=p, binary=BIN) as browser:
        tab = browser.open("https://shop.test/")
        assert tab.opened.refusal is None
        out = tab.click(ref(tab.observe(full=True), "link", "Deals"))
        assert out.refusal is not None
        assert (out.refusal["kind"], out.refusal["vendor"], out.refusal["status"]) == (
            "challenge",
            "cloudflare",
            403,
        )
        assert out.observation.startswith("refused: challenge by cloudflare")


def test_lookahead_sees_without_doing(shop: Path) -> None:
    with Browser(replay=shop, binary=BIN) as browser:
        tab = browser.open("https://shop.test/")
        page = tab.observe(full=True)
        la = tab.lookahead([f"click {ref(page, 'link', 'Sign in')}"])
        assert str(la).startswith("lookahead (the page is unchanged; writes were held")
        assert not la.live_reads and not la.unavailable and not la.timed_out
        assert la.pending is None and la.error is None
        assert la.observation and "Password" in la.observation
        assert "no change" in tab.observe()
        # A step that would fail is part of the answer, and so is what came before it.
        la = tab.lookahead([f"click {ref(page, 'link', 'Sign in')}", "click e999"])
        assert la.error is not None and la.error["kind"] == "unknown_ref"
        assert len(la.outcomes) == 1


def test_guard_and_mask(shop: Path) -> None:
    # A guard echoes each effect's id (the first field of the line) with its verdict.
    deny_posts = (
        'while read -r l; do id=$(printf %s "$l" | sed \'s/^{"id":\\([0-9]*\\).*/\\1/\'); '
        'case "$l" in *\'"method":"POST"\'*) '
        'echo "{\\"id\\":$id,\\"verdict\\":\\"deny\\",\\"reason\\":\\"read-only task\\"}";; '
        '*) echo "{\\"id\\":$id,\\"verdict\\":\\"allow\\"}";; esac; done'
    )
    with Browser(replay=shop, guard=deny_posts, binary=BIN) as browser:
        tab = browser.open("https://shop.test/login")
        page = tab.observe(full=True)
        tab.type(ref(page, "textbox", "User"), "ada")
        with pytest.raises(ActionError) as err:
            tab.click(ref(page, "button", "Sign in"))
        assert "guard: read-only task" in str(err.value)
        shot = tab.screenshot(mask=True)
        assert shot.width > 0


def test_workflows_save_run_and_drift(tmp_path: Path) -> None:
    login = _html(
        "https://shop.test/login",
        "<label>User <input name=user></label><a href=/next>Next</a>",
    )
    nxt = _html("https://shop.test/next", "<h1>Next</h1>")
    log = {
        "version": 1,
        "user_agent": "",
        "exchanges": [login, nxt, login, nxt],
        "clock": [1_800_000_000_000 + i * 1000 for i in range(256)],
        "random": list(range(1, 65)),
    }
    p = tmp_path / "wf.rec.json"
    p.write_text(json.dumps(log))
    with Browser(replay=p, binary=BIN) as browser:
        tab = browser.open("https://shop.test/login")
        page = tab.observe(full=True)
        tab.type(ref(page, "textbox", "User"), "ada")
        tab.click(ref(page, "link", "Next"))
        wf = tab.workflow_save()
        assert [s["do"] for s in wf["steps"]] == ["type", "click"]
        assert wf["params"] == [{"name": "user", "default": "ada"}]
        report = tab.workflow_run(wf, {"user": "bob"})
        assert report["status"] == "done", report
        with pytest.raises(ActionError) as err:
            tab.workflow_run(wf, {"nobody": "x"})
        assert err.value.kind == "invalid_workflow"


def test_call_tool(tmp_path: Path) -> None:
    page = _html(
        "https://air.test/",
        "<script>document.modelContext.registerTool({name: 'searchFlights', description: 'Find flights',"
        " execute: async ({from}) => ({from, price: 99})})</script>",
    )
    log = {
        "version": 1,
        "user_agent": "",
        "exchanges": [page],
        "clock": [1_800_000_000_000 + i * 1000 for i in range(256)],
        "random": list(range(1, 65)),
    }
    p = tmp_path / "air.rec.json"
    p.write_text(json.dumps(log))
    with Browser(replay=p, binary=BIN) as browser:
        tab = browser.open("https://air.test/")
        assert 'tool "searchFlights"' in tab.observe(full=True)
        assert tab.call_tool("searchFlights", {"from": "TXL"}) == {
            "from": "TXL",
            "price": 99,
        }
        with pytest.raises(ActionError) as err:
            tab.call_tool("nope")
        assert err.value.kind == "tool"


def test_scroll(tmp_path: Path) -> None:
    long = "<body style='margin:0'><div style='height:3000px'>Top</div><button>Deep</button></body>"
    log = {
        "version": 1,
        "user_agent": "",
        "exchanges": [_html("https://long.test/", long)],
        "clock": [1_800_000_000_000 + i * 1000 for i in range(64)],
        "random": list(range(1, 65)),
    }
    rec = tmp_path / "long.rec.json"
    rec.write_text(json.dumps(log))
    with Browser(replay=rec, binary=BIN) as browser:
        tab = browser.open("https://long.test/")
        assert "scroll:0/" in tab.observe(full=True)
        out = tab.scroll("down")
        assert "scrolled to 0,630" in str(out)
        out = tab.scroll(ref=ref(tab.observe(full=True), "button", "Deep"))
        assert "scrolled to 0," in str(out)
        tab.scroll("down", pixels=100000)
        assert "already at the end" in str(tab.scroll("down"))


@pytest.mark.parametrize("sandbox", [True, False])
def test_upload_a_staged_file(tmp_path: Path, sandbox: bool) -> None:
    cv = tmp_path / "cv.txt"
    cv.write_text("hello cv")
    log = {
        "version": 1,
        "user_agent": "",
        "exchanges": [
            _html(
                "https://jobs.test/",
                "<input type=file id=f aria-label=CV><p id=out></p>"
                "<script>f.onchange = () => out.textContent = 'got ' + f.files[0].name</script>",
            ),
        ],
        "clock": [1_800_000_000_000 + i * 1000 for i in range(256)],
        "random": list(range(1, 65)),
    }
    rec = tmp_path / "jobs.rec.json"
    rec.write_text(json.dumps(log))
    staged = [File("cv", cv, "https://jobs.test")]
    with Browser(replay=rec, sandbox=sandbox, files=staged, robots="ignore", binary=BIN) as browser:
        tab = browser.open("https://jobs.test/")
        page = tab.observe(full=True)
        tab.upload(ref(page, "file", "CV"), "cv")
        assert "got cv.txt" in tab.observe(full=True)
        with pytest.raises(ActionError) as err:
            tab.upload(ref(page, "file", "CV"), "/etc/passwd")
        assert "is not staged" in str(err.value)


@pytest.mark.parametrize("sandbox", [True, False])
def test_tabs_keep_their_pages(shop: Path, sandbox: bool) -> None:
    with Browser(replay=shop, sandbox=sandbox, binary=BIN) as browser:
        home = browser.open("https://shop.test/")
        assert home.id == "t1"
        size = ref(home.observe(full=True), "combobox", "Size")
        home.select(size, "M")
        login = browser.new_tab("https://shop.test/login")
        assert login.id == "t2"
        assert [t.id for t in browser.tabs] == ["t1", "t2"]
        # Each Tab acts on its own page, whichever is current.
        assert "combobox" in home.observe(full=True) and '"M"' in home.observe(full=True)
        user = ref(login.observe(full=True), "textbox", "User")
        login.type(user, "ada")
        assert "ada" in login.observe(full=True)
        login.close()
        assert [t.id for t in browser.tabs] == ["t1"]
        with pytest.raises(ActionError) as e:
            login.observe()
        assert e.value.kind == "unknown_tab"
        assert "Shop" in home.observe(full=True)


@pytest.mark.parametrize("sandbox", [True, False])
def test_a_message_that_is_gone_again_is_in_the_outcome(tmp_path: Path, sandbox: bool) -> None:
    page = (
        "<button onclick=\"t.textContent='Could not save';setTimeout(()=>t.textContent='',300)\">"
        "Save</button><p id=t></p>"
    )
    log = {
        "version": 1,
        "user_agent": "",
        "exchanges": [_html("https://shop.test/", page)],
        "clock": [1_800_000_000_000 + i * 1000 for i in range(256)],
        "random": list(range(1, 65)),
    }
    rec = tmp_path / "briefly.rec.json"
    rec.write_text(json.dumps(log))
    with Browser(replay=rec, sandbox=sandbox, binary=BIN) as browser:
        tab = browser.open("https://shop.test/")
        outcome = tab.click(ref(tab.observe(full=True), "button", "Save"))
        assert outcome.briefly == ["Could not save"]
        assert 'shown briefly (page data) "Could not save"' in outcome.line


@pytest.mark.parametrize("sandbox", [True, False])
def test_several_steps_in_one_call(tmp_path: Path, sandbox: bool) -> None:
    page = (
        "<label>Name <input id=n></label><button onclick=\"p.textContent='Hello '+n.value\">Greet</button>"
        "<a href=/next>Next</a><p id=p></p>"
    )
    log = {
        "version": 1,
        "user_agent": "",
        "exchanges": [_html("https://shop.test/", page), _html("https://shop.test/next", "<title>Next</title>")],
        "clock": [1_800_000_000_000 + i * 1000 for i in range(256)],
        "random": list(range(1, 65)),
    }
    rec = tmp_path / "steps.rec.json"
    rec.write_text(json.dumps(log))
    with Browser(replay=rec, sandbox=sandbox, binary=BIN) as browser:
        tab = browser.open("https://shop.test/")
        view = tab.observe(full=True)
        name, greet, link = ref(view, "textbox", "Name"), ref(view, "button", "Greet"), ref(view, "link", "Next")
        outcome = tab.act([f'type {name} "Ada"', f"click {greet}"], expect=['see "Hello Ada"'])
        assert outcome.stopped is None and outcome.not_run == []
        with pytest.raises(ActionError, match="step 2 of 3 failed"):
            tab.act([f'type {name} "Bob"', "click e999", f"click {greet}"])
        outcome = tab.act([f"click {link}", f"click {greet}"])
        assert outcome.stopped == "another page loaded"
        assert outcome.not_run == [f"click {greet}"]


@pytest.mark.parametrize("sandbox", [True, False])
def test_a_popup_is_a_tab_until_it_closes_itself(tmp_path: Path, sandbox: bool) -> None:
    shop = (
        "<button onclick=\"window.open('https://id.test/')\">Sign in</button><p id=o>out</p>"
        "<script>onmessage = e => o.textContent = e.data</script>"
    )
    login = "<button onclick=\"opener.postMessage('signed in', '*'); window.close()\">Go on</button>"
    log = {
        "version": 1,
        "user_agent": "",
        "exchanges": [_html("https://shop.test/", shop), _html("https://id.test/", login)],
        "clock": [1_800_000_000_000 + i * 1000 for i in range(256)],
        "random": list(range(1, 65)),
    }
    rec = tmp_path / "popup.rec.json"
    rec.write_text(json.dumps(log))
    with Browser(replay=rec, sandbox=sandbox, binary=BIN) as browser:
        home = browser.open("https://shop.test/")
        outcome = home.click(ref(home.observe(full=True), "button", "Sign in"))
        assert outcome.opened == "t2" and not outcome.closed
        window = browser.tabs[-1]
        assert window.id == "t2"
        outcome = window.click(ref(window.observe(full=True), "button", "Go on"))
        assert outcome.closed and "signed in" in outcome.observation
        assert browser.tabs == [home]


@pytest.mark.parametrize("sandbox", [True, False])
def test_drag_moves_a_card(tmp_path: Path, sandbox: bool) -> None:
    board = (
        "<style>section{display:block;min-height:80px}</style>"
        "<section aria-label=Todo><div role=button id=c draggable=true>Card</div></section>"
        "<section id=done aria-label=Done></section><script>"
        "c.addEventListener('dragstart', e => e.dataTransfer.setData('text/plain', 'c'));"
        "done.addEventListener('dragover', e => e.preventDefault());"
        "done.addEventListener('drop', e =>"
        " done.append(document.getElementById(e.dataTransfer.getData('text/plain'))));"
        "</script>"
    )
    log = {
        "version": 1,
        "user_agent": "",
        "exchanges": [_html("https://board.test/", board)],
        "clock": [1_800_000_000_000 + i * 1000 for i in range(256)],
        "random": list(range(1, 65)),
    }
    rec = tmp_path / "board.rec.json"
    rec.write_text(json.dumps(log))
    with Browser(replay=rec, sandbox=sandbox, binary=BIN) as browser:
        tab = browser.open("https://board.test/")
        obs = tab.observe(full=True)
        out = tab.drag(ref(obs, "button", "Card"), ref(obs, "droptarget", "Done"))
        assert "dragged (dropped)" in str(out)
        after = tab.observe(full=True)
        assert '"Card"' in after.split('"Done"')[-1], after


@pytest.mark.parametrize("sandbox", [True, False])
def test_first_observation_and_console(tmp_path: Path, sandbox: bool) -> None:
    path = tmp_path / "console.html"
    path.write_text("<h1>Diagnostics</h1><script>console.warn('check')</script>")
    with Browser(binary=BIN, allow_files=True, sandbox=sandbox) as browser:
        tab = browser.open(path.as_uri())
        assert "Diagnostics" in tab.observe()
        assert "no change" in tab.observe()
        assert 'warn "check"' in tab.view("console")
        assert "Diagnostics" in browser.open(path.as_uri()).observe()


def test_binary_order_and_warning(shop: Path, tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    import sysconfig

    from pageon._options import binary

    assert BIN is not None
    local = tmp_path / "pageon"
    scripts = tmp_path / "scripts"
    scripts.mkdir()
    installed = scripts / "pageon"
    other = tmp_path / "path"
    other.mkdir()
    decoy = other / "pageon"
    decoy.write_text("#!/bin/sh\nexit 42\n")
    decoy.chmod(0o755)
    local.symlink_to(Path(BIN).resolve())
    monkeypatch.setattr(sysconfig, "get_path", lambda name: str(scripts))
    monkeypatch.setenv("PATH", str(other))
    monkeypatch.delenv("PAGEON_BIN", raising=False)
    assert binary(None) == str(decoy)
    installed.symlink_to(local)
    assert binary(None) == str(installed)
    monkeypatch.setenv("PAGEON_BIN", str(local))
    assert binary(None) == str(local)
    monkeypatch.chdir(tmp_path)
    assert binary("pageon") == str(local)
    assert binary(installed) == str(installed)
    monkeypatch.setattr(pageon._sync, "__version__", "0.0.0-test")
    with pytest.warns(RuntimeWarning) as caught, Browser(replay=shop) as browser:
        browser.open("https://shop.test/")
        assert browser._pipe is not None
        proc = browser._pipe._proc
    browser.close()
    assert all(stream is not None and stream.closed for stream in (proc.stdin, proc.stdout, proc.stderr))
    assert len(caught) == 1
    message = str(caught[0].message)
    assert "0.0.0-test" in message and pageon.__version__ in message


@pytest.mark.parametrize("sandbox", [True, False])
def test_dialog_override_expires_and_replays(tmp_path: Path, sandbox: bool) -> None:
    import subprocess

    assert BIN is not None
    page = tmp_path / "dialogs.html"
    page.write_text("""<button onclick="this.textContent=confirm('Now?')?'yes':'no';
      setTimeout(()=>document.querySelector('p').textContent=confirm('Later?')?'late yes':'late no',5000)">Go</button>
      <button onclick="this.textContent=prompt('Name?')">Name</button><p>waiting</p>""")
    record = tmp_path / "dialogs.rec.json"
    with Browser(binary=BIN, allow_files=True, sandbox=sandbox, record=record) as browser:
        tab = browser.open(page.as_uri())
        tab.observe()
        with pytest.raises(pageon.PageonError, match="plain text"):
            tab.click("e2", dialog="secret://shop")
        with pytest.raises(pageon.PageonError, match="4096 bytes"):
            tab.click("e2", dialog="é" * 2048 + "a")
        assert '"Name"' in tab.observe(full=True)
        accepted = tab.click("e1", dialog="accept")
        assert "accepted" in str(accepted) and '"yes"' in accepted.observation
        later = tab.wait(5100)
        assert "dismissed" in str(later) and "late no" in later.observation
        prompt = tab.click("e2", dialog="Ada")
        assert 'accepted "Ada"' in str(prompt) and '"Ada"' in prompt.observation
        assert prompt.data["dialogs"][0]["answer"] == "Ada"
        boundary = tab.click("e2", dialog="é" * 2048)
        assert boundary.data["dialogs"][0]["accepted"]
        assert "dismissed" in str(tab.click("e1"))
    steps = json.loads(record.read_text())["steps"]
    assert "secret://shop" not in repr(steps)
    assert any("WithDialog" in step["input"] for step in steps)
    subprocess.run([BIN, "replay", str(record)], check=True)


def test_find_under_heading(shop: Path) -> None:
    with Browser(replay=shop, binary=BIN) as browser:
        tab = browser.open("https://shop.test/")
        assert "named by all words" in tab.find("Buy")
        found = tab.find("Buy", under="Shop")
        assert found.splitlines()[1].startswith('button e2 "Buy"')
        with pytest.raises(ActionError) as err:
            tab.find("Buy", under="shop")
        assert err.value.kind == "section_missing"


@pytest.mark.parametrize("value", ["false", "deny", "allow", 1])
def test_private_network_rejects_accidental_grants(value) -> None:
    with pytest.raises(ValueError, match="private_network"), Browser(binary=BIN, private_network=value):
        pass


def test_loopback_requires_explicit_access(shop: Path) -> None:
    with Browser(binary=BIN, replay=shop) as browser:
        with pytest.raises(ActionError) as err:
            browser.open("http://127.0.0.1:8888/")
        assert 'Browser(local="localhost:PORT")' in err.value.guidance
        assert 'private_network="loopback"' in err.value.guidance
        assert "--private-network" not in err.value.guidance
    with (
        Browser(binary=BIN, replay=shop, private_network="loopback") as browser,
        pytest.raises(ActionError, match="private network"),
    ):
        browser.open("http://10.1.2.3/")


@pytest.mark.parametrize("sandbox", [False, True])
def test_relative_files_require_permission(tmp_path: Path, monkeypatch, sandbox: bool) -> None:
    monkeypatch.chdir(tmp_path)
    (tmp_path / "page.html").write_text("<h1>Local page</h1>")
    with Browser(binary=BIN, sandbox=sandbox) as browser:
        for visit in (browser.open, browser.new_tab):
            with pytest.raises(ActionError, match="local files are off") as err:
                visit("./page.html")
            assert str(tmp_path) not in str(err.value)
            with pytest.raises(ActionError, match="private network"):
                visit("localhost:8767")
    with Browser(binary=BIN, sandbox=sandbox, allow_files=True) as browser:
        assert "Local page" in browser.open("page.html").observe()
        assert "Local page" in browser.new_tab("./page.html").observe()
        with pytest.raises(ActionError, match="no such file"):
            browser.open("./missing.html")


def test_markdown_destinations(tmp_path: Path) -> None:
    page = tmp_path / "guide.html"
    page.write_text('<main><a href="https://shop.test/guide?token=PRIVATE_CREDENTIAL">Guide</a></main>')
    with Browser(binary=BIN, allow_files=True) as browser:
        tab = browser.open(page.as_uri())
        assert "[Guide][e1]" in tab.markdown()
        assert "token=" not in tab.markdown()
        full = tab.markdown(links=True)
        assert "[e1]: https://shop.test/guide?token=[redacted]" in full
        assert "PRIVATE_CREDENTIAL" not in full


def test_hidden_text_on_request(tmp_path: Path) -> None:
    page = tmp_path / "menu.html"
    page.write_text("<main><p>Seen</p><p hidden>Veiled</p></main>")
    with Browser(binary=BIN, allow_files=True) as browser:
        tab = browser.open(page.as_uri())
        assert "Veiled" not in tab.markdown()
        assert "@hidden not visible on the page:\n\nVeiled" in tab.markdown(hidden=True)


def test_names_lists_and_wrong_arguments(tmp_path: Path) -> None:
    page = tmp_path / "shop.html"
    page.write_text(
        "<nav>Menu</nav><p id=out></p><button onclick=\"out.textContent='bought'\">Add to cart</button>"
        "<div role=listbox aria-label=Size><div role=option onclick=\"out.textContent='chose M'\">M</div></div>"
    )
    with Browser(binary=BIN, allow_files=True) as browser:
        tab = browser.open(page.as_uri())
        assert "bought" in tab.click("Add to cart").observation
        assert "chose M" in tab.select("Size", "M").observation
        part = tab.observe(ref="Size")
        assert "option" in part and "Add to cart" not in part
        with pytest.raises(ActionError, match="Add to cart") as missing:
            tab.click("Add to basket")
        assert missing.value.kind == "no_such_name"
        with pytest.raises(ActionError, match=r'^"ms" takes an integer, not a string') as wrong:
            tab.wait("1s")  # type: ignore[arg-type]
        assert wrong.value.kind == "bad_arguments"


def test_permission_summary(shop: Path) -> None:
    with Browser(binary=BIN, replay=shop, origins=[]) as browser:
        assert browser.permissions()["mode"] == "denied"
    with Browser(binary=BIN, replay=shop, read_origins=iter(["https://marker.test"])) as browser:
        assert browser.permissions()["read_only_count"] == 1
        assert "marker.test" not in str(browser.permissions())


@pytest.mark.parametrize("surface", ["python", "cli", "mcp"])
@pytest.mark.parametrize("case", ["held", "lost_reply", "ceiling", "payload"])
def test_receipt_recovery(surface: str, case: str) -> None:
    held = case == "held"
    limited = case in ("ceiling", "payload")
    import gzip
    import subprocess
    import tempfile
    import threading
    from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

    posts = []
    calls = []

    class Shop(BaseHTTPRequestHandler):
        def do_GET(self):
            calls.append(self.path)
            self.send_response(200)
            self.send_header("Content-Type", "text/html")
            self.end_headers()
            body = b"""<form><input required><button>Reject</button></form>
              <button onclick="fetch('/order?marker=NEVERSTORE',{method:'POST'}).catch(()=>{});
                document.querySelector('p').textContent='Confirmed'">Pay</button>
              <p></p>"""
            if case == "ceiling":
                body = body.replace(b".catch(()=>{});", b".catch(()=>{});fetch('/next');")
            self.wfile.write(body)

        def do_POST(self):
            posts.append(self.path)
            if case == "payload":
                self.send_response(200)
                # Fits the remaining budget on the wire, exceeds it once decoded.
                self.send_header("Content-Encoding", "gzip")
                self.end_headers()
                self.wfile.write(gzip.compress(b"NEVERSTORE" * 256))
                return
            if len(posts) == 1:
                self.close_connection = True
                return
            self.send_response(200)
            self.end_headers()

    server = ThreadingHTTPServer(("127.0.0.1", 0), Shop)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    origin = f"http://127.0.0.1:{server.server_port}"
    guard = (ROOT / "crates/pageon/tests/common/fixture-guard.sh").read_text()
    assert BIN
    try:
        with tempfile.TemporaryDirectory(dir="/tmp") as sessions:
            env = dict(os.environ, PAGEON_SESSIONS=sessions, PAGEON_SESSION="receipts")

            def cli(*args):
                return json.loads(subprocess.check_output([BIN, *args, "--json"], env=env))

            browser = None
            if surface == "cli":
                cli(
                    "open",
                    origin,
                    "--origin",
                    origin,
                    "--private-network",
                    "allow",
                    "--robots",
                    "ignore",
                    *(() if held else ("--guard", guard)),
                    *(("--max-requests", "2") if case == "ceiling" else ()),
                    *(("--max-payload-bytes", "512") if case == "payload" else ()),
                )
            else:
                browser = Browser(
                    binary=BIN,
                    origins=[origin],
                    private_network=True,
                    robots="ignore",
                    guard=None if held else guard,
                    max_requests=2 if case == "ceiling" else None,
                    max_payload_bytes=512 if case == "payload" else None,
                )
                tab = browser.open(origin)
            try:

                def action(ref, expect=()):
                    if surface == "cli":
                        return cli("click", ref, *(("--expect", expect[0]) if expect else ()))["receipt"]
                    if surface == "mcp":
                        return browser._call("browser_click", {"ref": ref, "expect": list(expect)})[
                            "structuredContent"
                        ]["receipt"]
                    return tab.click(ref, expect=expect).receipt

                assert action("e2")["dispatch"] == "none"
                if limited:
                    if surface == "cli":
                        with pytest.raises(subprocess.CalledProcessError) as failure:
                            action("e3")
                        response = json.loads(failure.value.output)
                        assert response["error"]["kind"] == "sandbox_stopped"
                        assert "NEVERSTORE" not in str(response)
                        report = response["sandbox_stop"]
                        receipt = response["receipt"]
                    else:
                        with pytest.raises(ActionError) as failure:
                            action("e3")
                        assert failure.value.kind == "sandbox_stopped"
                        assert "NEVERSTORE" not in str(failure.value)
                        report = failure.value.sandbox_stop
                        receipt = failure.value.receipt
                    assert report["kind"] == ("payload_limit" if case == "payload" else "request_limit")
                    assert report["dispatch"] == "unknown"
                    assert report["usage"]["requests"] == 2
                    assert calls == ["/"]
                else:
                    receipt = action("e3", ['see "Confirmed"'])
                if held:
                    assert receipt["decision"] == "held"
                    assert receipt["dispatch"] == "none"
                    assert not posts
                    return
                assert receipt["dispatch"] == "unknown"
                assert receipt["verification"] == "unknown"
                assert receipt["advice"] == "inspect"
                # The request over the ceiling cancels the write in flight: "unknown" is true
                # whether it had left or not. It is never sent twice.
                sent = (0, 1) if case == "ceiling" else (1,)
                assert len(posts) in sent
                before = len(calls)
                if limited:
                    for _ in range(2):
                        frozen = cli("usage")["usage"] if surface == "cli" else browser.usage()
                        assert frozen["state"] == "stopped"
                        assert frozen["sandbox_stop"] == report
                        assert "NEVERSTORE" not in str(frozen)
                detail = (
                    cli("receipt", receipt["id"])["receipt"] if surface == "cli" else browser.receipt(receipt["id"])
                )
                assert "NEVERSTORE" not in str(detail)
                assert detail["requests"][0]["dispatch"] == "unknown"
                assert len(calls) == before and len(posts) in sent
                if limited:
                    return
                assert action("e3")["verification"] == "unknown"
                assert action("e3", ['see "Confirmed"'])["verification"] == "verified"
                assert len(posts) == 3
            finally:
                if browser:
                    browser.close()
                else:
                    cli("close")
    finally:
        server.shutdown()
        server.server_close()
        thread.join()


@pytest.mark.parametrize("budget", [64, 4000])
@pytest.mark.parametrize("count,kind", [(1, "stale_ref"), (2, "ambiguous_ref")])
def test_replaced_edit_requires_reselection(shop: Path, count: int, kind: str, budget: int) -> None:
    log = json.loads(shop.read_text())
    replacement = "<button>Edit</button>" * count + "<input hidden value=PRIVATE_MARKER>"
    log["exchanges"][0]["body"] = (
        '<div id="rows"><button>Edit</button></div><button id="swap">Swap</button>'
        '<script>document.getElementById("swap").onclick = () => {'
        f'document.getElementById("rows").innerHTML = "{replacement}";'
        "}</script>"
    )
    shop.write_text(json.dumps(log))
    with Browser(replay=shop, binary=BIN, budget=budget) as browser:
        tab = browser.open("https://shop.test/")
        page = tab.observe(full=True)
        old = ref(page, "button", "Edit")
        tab.click(ref(page, "button", "Swap"))
        assert ref(tab.observe(full=True), "button", "Edit") != old
        with pytest.raises(ActionError) as err:
            tab.click(old)
        assert err.value.kind == kind
        assert err.value.guidance
        assert "PRIVATE_MARKER" not in str(err.value)
        if count == 2:
            assert 'button "Edit": e3, e4' in err.value.guidance


def test_a_crawl_ends_when_the_requests_of_its_session_are_used_up(tmp_path: Path) -> None:
    links = "".join(f"<a href=/p{i}>{i}</a>" for i in range(6))
    log = {
        "version": 1,
        "user_agent": "",
        "exchanges": [
            _html("https://docs.test/", f"<title>Start</title><p>Start</p>{links}"),
            *(_html(f"https://docs.test/p{i}", f"<title>{i}</title><p>Page {i}</p>") for i in range(6)),
        ],
        "clock": [1_800_000_000_000 + i * 1000 for i in range(256)],
        "random": list(range(1, 65)),
    }
    p = tmp_path / "used.rec.json"
    p.write_text(json.dumps(log))
    options = {"replay": p, "robots": "ignore", "crawl_dir": tmp_path / "crawls", "binary": BIN}
    with Browser(max_requests=4, **options) as browser:
        # What the session used before counts, and what the crawl used counts for the session.
        browser.open("https://docs.test/")
        result = browser.crawl("https://docs.test/")
        assert result.summary["ended"] == "requests"
        assert result.summary["failed"] == 0
        assert 0 < result.summary["saved"] < 4
        with pytest.raises(ActionError) as err:
            browser.open("https://docs.test/p1")
        assert err.value.kind == "sandbox_stopped"


def test_request_ceiling_is_shared_across_tabs(shop: Path) -> None:
    with Browser(replay=shop, max_requests=2, robots="respect", binary=BIN) as browser:
        browser.open("https://shop.test/")
        with pytest.raises(ActionError) as err:
            browser.new_tab("https://shop.test/login")
        assert err.value.kind == "sandbox_stopped"
        report = err.value.sandbox_stop
        assert report is not None
        assert report["kind"] == "request_limit"
        assert report["usage"]["requests"] == 2  # robots.txt and the first document
        assert report["dispatch"] == "none"
    with pytest.raises(ValueError, match="max_requests"):
        Browser(max_requests=1, sandbox=False, binary=BIN)


def test_payload_ceiling_counts_utf8_bytes_across_tabs(shop: Path) -> None:
    log = json.loads(shop.read_text())
    log["exchanges"][0]["body"] = "☕"
    shop.write_text(json.dumps(log))
    with Browser(replay=shop, max_payload_bytes=3, binary=BIN) as browser:
        tab = browser.open("https://shop.test/")
        assert browser.usage() == {
            "state": "active",
            "payload_bytes": {"used": 3, "limit": 3},
            "requests": {"used": 1, "limit": None},
            "socket_bytes": 0,
        }
        assert browser.tabs == [tab]
        with pytest.raises(ActionError) as err:
            browser.new_tab("https://shop.test/login")
        report = err.value.sandbox_stop
        frozen = browser.usage()
        assert frozen["state"] == "stopped"
        assert frozen["sandbox_stop"] == report
        assert frozen == browser.usage()
        assert report["kind"] == "payload_limit"
        assert report["usage"]["payload_bytes"] == 3
    with pytest.raises(ValueError, match="max_payload_bytes"):
        Browser(max_payload_bytes=0, sandbox=False, binary=BIN)


def test_a_block_list_refuses_what_it_names(tmp_path: Path) -> None:
    import threading
    from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

    seen = []

    class Shop(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_GET(self):
            seen.append(self.path)
            page = self.path == "/"
            self.send_response(200)
            self.send_header("Content-Type", "text/html" if page else "text/javascript")
            self.end_headers()
            self.wfile.write(b"<p>Lamp</p><script src=/ads.js></script><script src=/pay.js></script>" if page else b"")

    rules = tmp_path / "list.txt"
    rules.write_text("/ads.js$script\n")
    with ThreadingHTTPServer(("127.0.0.1", 0), Shop) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            for block in (rules, [rules]):
                seen.clear()
                with Browser(binary=BIN, private_network="loopback", block=block) as browser:
                    tab = browser.open(f"http://localhost:{server.server_port}/")
                    assert "filter: /ads.js$script" in tab.view("requests")
                    assert seen == ["/", "/pay.js"]
        finally:
            server.shutdown()


def test_the_program_accepts_every_option(tmp_path: Path) -> None:
    import threading
    from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

    class Shop(BaseHTTPRequestHandler):
        def log_message(self, *_: object) -> None: ...

        def do_GET(self) -> None:
            found = self.path in ("/", "/lamp")
            self.send_response(200 if found else 404)
            self.send_header("Content-Type", "text/html")
            self.end_headers()
            self.wfile.write(b"<h1>Lamps</h1><a href=/lamp>Lamp</a><p hidden>Out of stock</p>" if found else b"")

    (tmp_path / "list.txt").write_text("/ads.js$script\n")
    with ThreadingHTTPServer(("127.0.0.1", 0), Shop) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        site = f"http://localhost:{server.server_port}/"
        try:
            with Browser(
                binary=BIN,
                local=f"localhost:{server.server_port}",
                read_origins=["https://docs.example"],
                allow_files=True,
                secrets=[Secret("key", site.rstrip("/"), value="s3cret")],
                files=[File("note", tmp_path / "list.txt", origins=[site.rstrip("/")])],
                cross_site_writes="refuse",
                block=tmp_path / "list.txt",
                dialogs="accept",
                budget=2000,
                detail="compact",
                timeout_s=20,
                max_bytes=4_000_000,
                save_state=tmp_path / "state.json",
                passkeys=tmp_path / "passkeys.json",
                record=tmp_path / "session.jsonl",
                profile="agent",
                robots="ignore",
                crawl_dir=tmp_path / "crawls",
                max_requests=100,
                max_payload_bytes=8_000_000,
                allow_javascript_exec=True,
            ) as browser:
                tab = browser.open(site, expect=['see "Lamps"'])
                assert "Lamps" in tab.observe(full=True, detail="full")
                browser.crawl(
                    site, limit=5, depth=1, time_s=60, exclude=["/none"], scripts="off", external=True, hidden=True
                )
                saved = [page.read_text() for page in (tmp_path / "crawls").rglob("*.md")]
                assert any("Out of stock" in text for text in saved)
                assert f"{site}lamp" in str(browser.map(site, limit=5, query="lamp"))
        finally:
            server.shutdown()


def test_requests_go_through_the_proxy() -> None:
    import http.server
    import threading

    seen: list[str] = []

    class Proxy(http.server.BaseHTTPRequestHandler):
        def do_GET(self) -> None:
            seen.append(self.path)
            body = b"<h1>Via proxy</h1>"
            self.send_response(200)
            self.send_header("content-type", "text/html")
            self.send_header("content-length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *args: object) -> None:
            pass

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Proxy)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        proxy = f"http://127.0.0.1:{server.server_port}"
        with Browser(binary=BIN, proxy=proxy, robots="ignore") as browser:
            tab = browser.open("http://example.test/")
            assert "Via proxy" in tab.observe(full=True)
        assert seen == ["http://example.test/"]
        with pytest.raises(ValueError, match="replayed"):
            Browser(binary=BIN, proxy=proxy, replay="x.json")
    finally:
        server.shutdown()


def test_the_state_dir_keeps_the_http_cache_across_sessions(tmp_path: Path) -> None:
    import http.server
    import threading

    seen: list[str] = []

    class Site(http.server.BaseHTTPRequestHandler):
        def do_GET(self) -> None:
            seen.append(self.path)
            css = self.path == "/app.css"
            body = b"p{color:red}" if css else b"<link rel=stylesheet href=/app.css><p>Hi</p>"
            self.send_response(200)
            self.send_header("content-type", "text/css" if css else "text/html")
            self.send_header("cache-control", "max-age=600")
            self.send_header("content-length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *args: object) -> None:
            pass

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        url = f"http://127.0.0.1:{server.server_port}/"
        for _ in range(2):
            with Browser(binary=BIN, state_dir=tmp_path / "state", robots="ignore", private_network=True) as browser:
                assert "Hi" in browser.open(url).observe(full=True)
        assert seen == ["/", "/app.css"]
        with pytest.raises(ValueError, match="replayed"):
            Browser(binary=BIN, state_dir=tmp_path, replay="x.json")
    finally:
        server.shutdown()


def test_crawl_and_map(tmp_path: Path) -> None:
    words = "Notes on configuring the deployment, with enough words to be a page. " * 6
    log = {
        "version": 1,
        "user_agent": "",
        "exchanges": [
            {
                "method": "GET",
                "url": "https://docs.test/robots.txt",
                "status": 404,
                "headers": [["content-type", "text/plain"]],
                "body": "",
            },
            _html("https://docs.test/guide/", f"<title>Guide</title><p>{words}</p><a href=/guide/a>A</a>"),
            _html("https://docs.test/guide/a", f"<title>A</title><p>A. {words}</p>"),
        ],
        "clock": [1_800_000_000_000 + i * 1000 for i in range(256)],
        "random": list(range(1, 65)),
    }
    p = tmp_path / "docs.rec.json"
    p.write_text(json.dumps(log))
    seen: list[dict] = []
    with Browser(replay=p, crawl_dir=tmp_path / "crawls", binary=BIN) as browser:
        result = browser.crawl("https://docs.test/guide/", on_progress=seen.append)
        assert result.summary["saved"] == 2
        assert result.out == tmp_path / "crawls" / "docs.test"
        assert result.index.exists()
        records = list(result.records())
        assert [r["outcome"] for r in records] == ["saved", "saved"]
        assert (result.out / records[1]["file"]).read_text().count("content: untrusted web page") == 1
        assert seen and seen[-1]["progress"] == 2
        urls = browser.map("https://docs.test/guide/")
        assert urls[0] == {"url": "https://docs.test/guide/", "found": "start"}
        assert result.warc is None
        ranked = browser.crawl("https://docs.test/guide/", query="configuring deployment")
        assert ranked.top and all(t["score"] > 0 for t in ranked.top)
        assert browser.map("https://docs.test/guide/", query="deployment")[0]["found"] == "start"
        extracted = browser.crawl("https://docs.test/guide/", extract={"fields": {"text": "p"}})
        assert extracted.summary["records"] == 2
        assert [r["data"]["text"][:5] for r in extracted.extracted()] == ["Notes", "A. No"]
        assert result.data is None
        with pytest.raises(ActionError) as e:
            browser.crawl("https://docs.test/guide/", extract={"items": 1})
        assert e.value.kind == "schema"
        with pytest.raises(ActionError) as e:
            browser.crawl("https://elsewhere.test/")
        assert e.value.kind == "crawl"


def test_data_and_extract_with_refs_that_act(tmp_path: Path) -> None:
    body = (ROOT / "bench/fixtures/pages/catalog.html").read_text()
    log = {
        "version": 1,
        "user_agent": "",
        "exchanges": [_html("https://shop.test/catalog", body)],
        "clock": [1_800_000_000_000 + i * 1000 for i in range(256)],
        "random": list(range(1, 65)),
    }
    p = tmp_path / "catalog.rec.json"
    p.write_text(json.dumps(log))
    with Browser(replay=p, binary=BIN) as browser:
        tab = browser.open("https://shop.test/catalog")
        assert tab.data()["structured"][0]["@type"] == "ItemList"
        records = tab.extract(
            {
                "items": "article.product",
                "fields": {"price": {"css": ".price", "type": "number"}, "add": {"css": "button", "type": "ref"}},
            }
        )
        assert len(records) == 29
        assert records[0]["price"] == 1001.5
        tab.click(records[2]["add"])
        assert "Cart: SKU-03" in tab.view("text")
        with pytest.raises(ActionError):
            tab.extract({"items": "a", "x": 1})


def test_markdown_counts_what_it_leaves_out(tmp_path: Path) -> None:
    page = "<nav><a href=/lamps>Lamps</a></nav><main><h1>Shop</h1><p>Open daily.</p></main>"
    log = {
        "version": 1,
        "user_agent": "",
        "exchanges": [_html("https://shop.test/", page)],
        "clock": [1_800_000_000_000 + i * 1000 for i in range(256)],
        "random": list(range(1, 65)),
    }
    rec = tmp_path / "left.rec.json"
    rec.write_text(json.dumps(log))
    with Browser(replay=rec, binary=BIN) as browser:
        tab = browser.open("https://shop.test/")
        short = tab.markdown()
        assert "Lamps" not in short and "whole_page" in short.splitlines()[-1]
        assert "Lamps" in tab.markdown(whole_page=True)


def test_a_converter_reads_what_pageon_does_not(tmp_path: Path) -> None:
    sound = tmp_path / "talk.mp3"
    sound.write_bytes(b"12345")
    convert = {"audio/*": "echo '# Talk'; echo; wc -c"}
    with Browser(convert=convert, allow_files=True, binary=BIN) as browser:
        view = browser.open(sound.as_uri()).observe(full=True)
        assert "source:converted" in view and '# "Talk"' in view and '"5"' in view
    with (
        pytest.raises(pageon.PageonError, match="TYPE=COMMAND"),
        Browser(convert={"audio": "x"}, binary=BIN) as browser,
    ):
        browser.open("https://shop.test/")


def test_a_plugin_tells_the_agent_what_it_knows(tmp_path: Path) -> None:
    (tmp_path / "plugin.json").write_text('{"name": "mine", "script": "main.js", "hooks": ["page"]}')
    (tmp_path / "main.js").write_text(
        "export default (pageon) => pageon.on('page', ({title}) => ({note: `on ${title}`}));"
    )
    page = tmp_path / "page.html"
    page.write_text("<title>Shop</title><h1>Shop</h1>")
    with Browser(plugins=tmp_path, allow_files=True, binary=BIN) as browser:
        tab = browser.open(page.as_uri())
        assert tab.opened.notes == ['note from plugin mine: "on Shop"']


def test_writes_to_an_own_test_server_need_no_approval() -> None:
    import http.server
    import threading

    sent: list[bytes] = []

    class Site(http.server.BaseHTTPRequestHandler):
        def reply(self, body: bytes) -> None:
            self.send_response(200)
            self.send_header("content-type", "text/html")
            self.send_header("content-length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def do_GET(self) -> None:
            self.reply(b"<form method=post><input type=hidden name=qty value=2><button>Buy</button></form>")

        def do_POST(self) -> None:
            sent.append(self.rfile.read(int(self.headers["content-length"])))
            self.reply(b"<h1>Thanks</h1>")

        def log_message(self, *args: object) -> None:
            pass

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    own = f"http://127.0.0.1:{server.server_port}"
    try:
        with Browser(binary=BIN, allow_writes=[own], robots="ignore", private_network=True) as browser:
            tab = browser.open(own)
            done = tab.click(ref(tab.observe(), "button", "Buy"))
            assert "Thanks" in (done.observation or "")
        assert sent == [b"qty=2"]
    finally:
        server.shutdown()


def _downloads(tmp_path: Path) -> Path:
    file = _html("https://shop.test/invoice", "%PDF one")
    file["headers"] = [["content-type", "application/pdf"], ["content-disposition", "attachment; filename=invoice.pdf"]]
    log = {
        "version": 1,
        "user_agent": "",
        "exchanges": [_html("https://shop.test/", "<a href=/invoice>Invoice</a>"), file] * 2,
        "clock": [1_800_000_000_000 + i * 1000 for i in range(256)],
        "random": list(range(1, 65)),
    }
    p = tmp_path / "invoice.rec.json"
    p.write_text(json.dumps(log))
    return p


def test_a_download_is_kept(tmp_path: Path) -> None:
    kept, mine = tmp_path / "kept", tmp_path / "mine"
    mine.mkdir()
    with Browser(replay=_downloads(tmp_path), downloads=kept, binary=BIN) as browser:
        tab = browser.open("https://shop.test/")
        [file] = tab.click("e1").downloads
        assert (file["handle"], file["filename"], file["size"]) == ("download:1", "invoice.pdf", 8)
        assert Path(file["path"]).read_text() == "%PDF one"
        assert Path(file["path"]).parent == kept.resolve()
        browser.new_tab("https://shop.test/")
        assert tab.save("download:1", mine) == mine / "invoice.pdf"
        assert tab.save("download:1", mine) == mine / "invoice (1).pdf"
        named = tab.save("download:1", mine / "other.pdf")
        assert (named.read_text(), named.stat().st_mode & 0o777) == ("%PDF one", 0o600)
        with pytest.raises(FileExistsError):
            tab.save("download:1", named)
        with pytest.raises(pageon.PageonError, match="no download:7"):
            tab.save("download:7", mine)
        assert len(list(mine.iterdir())) == 3


def test_a_name_keeps_the_state_for_the_next_browser(monkeypatch: pytest.MonkeyPatch, tmp_path: Path) -> None:
    from http.server import BaseHTTPRequestHandler, HTTPServer
    from threading import Thread

    page = (
        b"<p id=out></p><script>out.textContent = localStorage.been ? 'back again' : 'new here';"
        b"localStorage.been = 1</script>"
    )

    class Site(BaseHTTPRequestHandler):
        def do_GET(self) -> None:
            self.send_response(200)
            self.send_header("content-type", "text/html")
            self.end_headers()
            self.wfile.write(page)

        def log_message(self, *args: object) -> None:
            pass

    monkeypatch.setenv("XDG_DATA_HOME", str(tmp_path))
    server = HTTPServer(("127.0.0.1", 0), Site)
    Thread(target=server.serve_forever, daemon=True).start()
    site = f"http://127.0.0.1:{server.server_port}"
    try:
        for said in ("new here", "back again"):
            with Browser(local=site, remember="shop", binary=BIN) as browser:
                assert said in browser.open(site).observe(full=True)
        with pytest.raises(pageon.PageonError, match="remember"), Browser(remember="../shop", binary=BIN) as browser:
            browser.open(site)
    finally:
        server.shutdown()
