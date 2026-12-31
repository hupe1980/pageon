"""Handlers of the user for what happens in a session, in both clients."""

from __future__ import annotations

import asyncio
import json
import os
import re
import sys
import threading
import urllib.request
from collections.abc import Awaitable, Callable
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from typing import Any

import pytest
from pageon import (
    Action,
    ActionError,
    Approval,
    AsyncBrowser,
    Browser,
    Handoff,
    Page,
    PageonError,
    Request,
    Response,
    SecretRequest,
)
from test_calls import run

BIN = os.environ.get("PAGEON_BIN")

PAGE = """<title>Shop</title><main><h1>Shop</h1><p id=a></p><p id=b></p>
<input id=k type=password aria-label=Key><p id=out></p><button>Pay now</button>
<button onclick="fetch('/order', {method: 'POST', body: 'n=1'})
  .then(() => out.textContent = 'sent', () => out.textContent = 'held')">Order</button></main><script>
const get = (url, to) => fetch(url).then((r) => r.text())
  .then((t) => to.textContent = t, () => to.textContent = 'refused');
get('/blocked', a); get('/plain', b);
k.oninput = () => out.textContent = k.value === 'sesame 7&' ? 'right' : 'wrong';</script>"""


@pytest.fixture
def shop() -> Any:
    seen: list[str] = []

    class Site(BaseHTTPRequestHandler):
        def do_GET(self) -> None:
            seen.append(f"{self.command} {self.path} {self.headers.get('x-team', '')}".strip())
            self.rfile.read(int(self.headers.get("content-length", 0)))
            body = PAGE.encode() if self.path == "/" else b"served"
            self.send_response(200)
            self.send_header("content-type", "text/html" if self.path == "/" else "text/plain")
            self.send_header("content-length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        do_POST = do_GET

        def log_message(self, *_: Any) -> None:
            pass

    server = ThreadingHTTPServer(("127.0.0.1", 0), Site)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    yield f"http://127.0.0.1:{server.server_port}", seen
    server.shutdown()


def ref(view: str, name: str) -> str:
    found = re.search(rf'^\s*\S*\s*(e\d+) .*"{name}"', view, re.M) or re.search(rf'(e\d+)\b.*"{name}"', view)
    assert found, view
    return found[1]


def press_done(link: str, *keys: str) -> None:
    """What the page of the live view does for a person who presses ``keys`` and Done."""
    with urllib.request.urlopen(urllib.request.Request(link + "/claim", method="POST")) as r:
        key = json.load(r)["key"]
    headers = {"Authorization": f"Bearer {key}"}
    for path, body in [*(("/input", {"key": k}) for k in keys), ("/done", {})]:
        data = json.dumps(body).encode()
        urllib.request.urlopen(urllib.request.Request(link + path, data, headers, method="POST")).close()


def test_every_event_reaches_a_function(shop: Any) -> None:
    origin, seen = shop
    got: list[Any] = []

    def request(r: Request) -> Any:
        got.append(r)
        if r.url.endswith("/blocked"):
            return {"block": "not needed"}
        return {"headers": {"x-team": "blue"}} if r.type == "document" else None

    def response(r: Request, answer: Response) -> Response:
        got.append(answer)
        return Response(answer.body.upper(), headers=answer.headers)

    def page(p: Page) -> dict[str, str]:
        return {"note": f"{p.title} pays: {'Pay now' in p.text}"}

    def action(a: Action) -> dict[str, str] | None:
        got.append(a)
        return {"deny": "people pay here"} if "Pay now" in (a.target or "") else None

    def secret(s: SecretRequest) -> str | None:
        return "sesame 7&" if (s.name, s.origin) == ("key", origin) else None

    on: Any = {
        "request": request,
        "response": {"handler": response, "content_types": "text/plain"},
        "page": page,
        "action": {"handler": action, "actions": ["click"]},
        "secret": secret,
    }
    with Browser(local=origin, on=on, binary=BIN) as browser:
        tab = browser.open(origin)
        view = tab.observe(full=True)
        assert "refused" in view and "SERVED" in view, view
        assert tab.opened.notes == ['note from extension app: "Shop pays: True"']
        with pytest.raises(ActionError, match="the extension app says"):
            tab.click(ref(view, "Pay now"))
        tab.type(ref(view, "Key"), "secret://app/key")
        view = tab.observe(full=True)
        assert "right" in view and "sesame" not in view, view
        with pytest.raises(ActionError, match="has none for"):
            tab.type(ref(view, "Key"), "secret://app/other")
    assert "GET / blue" in seen and not any("blocked" in s for s in seen), seen
    assert [a.kind for a in got if isinstance(a, Action)] == ["click"]
    assert [a.body for a in got if isinstance(a, Response)] == [b"served"]


@pytest.mark.parametrize(("yes", "sent"), [(True, True), (False, False), (None, False)])
def test_an_action_waits_for_a_yes(shop: Any, yes: bool | None, sent: bool) -> None:
    origin, seen = shop
    asked: list[Approval] = []

    def approve(what: Approval) -> bool | None:
        asked.append(what)
        return yes

    def action(a: Action) -> dict[str, bool] | None:
        return {"ask": True} if "Order" in (a.target or "") else None

    with Browser(local=origin, on={"action": action, "approve": approve}, binary=BIN) as browser:
        tab = browser.open(origin)
        order = ref(tab.observe(), "Order")
        if sent:
            tab.click(order)
        else:
            with pytest.raises(ActionError, match="nobody gave it"):
                tab.click(order)
    assert ("POST /order" in seen) is sent, seen
    # The yes to the click does not cover what the page then sends: that is a question of its own.
    assert [a.method for a in asked] == [None, "POST"][: 1 + sent]
    assert asked[0].action and asked[0].action.kind == "click"
    assert "Order" in asked[0].question


def test_a_held_write_is_shown_and_asked_about(shop: Any) -> None:
    origin, seen = shop
    asked: list[Approval] = []

    async def main() -> None:
        async def approve(what: Approval) -> bool:
            await asyncio.sleep(0)
            asked.append(what)
            return False

        async with AsyncBrowser(origins=[origin], local=origin, on={"approve": approve}, binary=BIN) as browser:
            tab = await browser.open(origin)
            await tab.click(ref(await tab.observe(), "Order"))
            assert "held" in await tab.observe(full=True)

    run(main())
    assert [(a.method, a.url) for a in asked] == [("POST", f"{origin}/order")]
    assert "POST /order" not in seen


def test_what_fails_refuses_and_tells_no_value(shop: Any, capfd: pytest.CaptureFixture[str]) -> None:
    origin, seen = shop

    def broken(_: Any) -> Any:
        raise LookupError("sesame 7&")

    for event in ("request", "action", "secret", "approve"):
        on: Any = {event: broken}
        if event == "approve":
            on["action"] = lambda _: {"ask": True}
        with Browser(local=origin, on=on, binary=BIN) as browser:
            if event == "request":
                with pytest.raises(ActionError) as err:
                    browser.open(origin)
                assert "it raised LookupError" in str(err.value) and not seen
            else:
                tab = browser.open(origin)
                with pytest.raises(ActionError) as err:
                    tab.type(ref(tab.observe(), "Key"), "secret://app/x")
            assert "sesame" not in str(err.value), event
    assert "LookupError: sesame" in capfd.readouterr().err, "the user sees all of it"


def test_a_handoff_goes_to_the_user(shop: Any) -> None:
    origin, _ = shop

    def person(h: Handoff) -> None:
        assert (h.reason, h.url, h.challenges) == ("sign in", f"{origin}/", [])
        press_done(h.link)

    def done(_: Handoff) -> dict[str, bool]:
        return {"done": True}

    for handler in (person, done):
        with Browser(local=origin, on={"handoff": handler}, binary=BIN) as browser:
            links: list[str] = []
            out = browser.open(origin).takeover("sign in", timeout_s=20, on_url=links.append)
            assert out.line.startswith("ok takeover")
            assert links == [], "one is told, not both"

    def fails(_: Handoff) -> None:
        raise OSError("no route")

    cases: list[tuple[Callable[[Handoff], Any], str, str]] = [
        (lambda _: {"refuse": "the office is closed"}, "declined", "the office is closed"),
        (fails, "declined", "it raised OSError"),
        (lambda _: "yes", "declined", "gives { done: true }"),
        (lambda _: None, "timeout", "within 1 s"),
    ]
    for handler, kind, said in cases:
        with Browser(local=origin, on={"handoff": handler}, binary=BIN) as browser:
            with pytest.raises(ActionError) as err:
                browser.open(origin).takeover("sign in", timeout_s=1 if kind == "timeout" else 20)
            assert err.value.kind == kind and said in str(err.value), str(err.value)


def test_a_handler_of_a_handoff_may_wait_for_its_people(shop: Any) -> None:
    origin, _ = shop
    ended: list[str] = []

    async def main() -> None:
        async def slow(_: Handoff) -> dict[str, bool]:
            await asyncio.sleep(0.3)
            return {"done": True}

        async def person_is_faster(h: Handoff) -> None:
            await asyncio.to_thread(press_done, h.link)
            try:
                await asyncio.sleep(60)
            except asyncio.CancelledError:
                ended.append("cancelled")
                raise

        handlers: list[Callable[[Handoff], Awaitable[Any]]] = [slow, person_is_faster]
        for handler in handlers:
            async with AsyncBrowser(local=origin, on={"handoff": handler}, binary=BIN) as browser:
                tab = await browser.open(origin)
                out = await tab.takeover("sign in", timeout_s=20)
                assert out.line.startswith("ok takeover")
                assert "Shop" in await tab.observe(full=True)

    run(main())
    assert ended == ["cancelled"]


def test_what_a_person_sends_is_approved_without_its_values(shop: Any) -> None:
    origin, seen = shop
    asked: list[Approval] = []

    def approve(what: Approval) -> bool:
        asked.append(what)
        return True

    def person(h: Handoff) -> None:
        press_done(h.link, "Tab", "Tab", "Tab", "Enter")

    on: Any = {"handoff": person, "approve": approve}
    with Browser(local=origin, origins=[origin], on=on, binary=BIN) as browser:
        browser.open(origin).takeover("sign in", timeout_s=20)
    assert "POST /order" in seen, seen
    assert [a.fields for a in asked] == [[("", "(3 characters, from a person)")]]
    assert "n=1" not in asked[0].question


def test_a_handler_cannot_call_the_browser_that_asks_it(shop: Any) -> None:
    origin, _ = shop
    said: list[str] = []

    def action(_: Action) -> None:
        try:
            tab.observe()
        except PageonError as e:
            said.append(str(e))

    with Browser(local=origin, on={"action": action}, binary=BIN) as browser:
        tab = browser.open(origin)
        tab.press("Tab")
        assert "Shop" in tab.observe(full=True)

    async def main() -> None:
        async def action(_: Action) -> None:
            try:
                await tab.observe()
            except PageonError as e:
                said.append(str(e))

        async with AsyncBrowser(local=origin, on={"action": action}, binary=BIN) as browser:
            tab = await browser.open(origin)
            await tab.press("Tab")

    run(main())
    assert len(said) == 2 and all("must not call the browser" in s for s in said), said


def test_a_question_of_a_call_that_was_given_up_asks_nobody() -> None:
    from pageon._handlers import Handlers
    from pageon._pipe import Pipe

    child = """
import json, sys
def say(**m): print(json.dumps(m), flush=True)
def ask(n):
    asked = {"question": n, "url": ""}
    say(id=f"ask-{n}", method="pageon/ask", params={"event": "approve", "handler": 0, "input": asked})
json.loads(input()); say(method="notifications/progress", params={})
json.loads(input()); ask("old"); say(id=1, result="late")
json.loads(input()); ask("new"); answer = json.loads(input()); say(id=2, result=answer["id"])
"""
    asked: list[str] = []
    handlers = Handlers({"approve": lambda what: asked.append(what.question)})
    pipe = Pipe([sys.executable, "-c", child], dict(os.environ), handlers=handlers)

    def interrupted(_: Any) -> None:
        raise KeyboardInterrupt

    late: list[Any] = []
    with pytest.raises(KeyboardInterrupt):
        pipe.request("a", {}, interrupted, late.append)
    assert pipe.request("b", {}, lambda _: None, late.append) == "ask-new"
    pipe.close()
    assert asked == ["new"] and [m["id"] for m in late] == [1]


def test_headers_that_are_there_twice_reach_a_handler() -> None:
    from pageon._handlers import Handlers

    got: list[Response] = []
    handlers = Handlers({"response": lambda _, answer: got.append(answer)})
    asked = {"url": "", "method": "GET", "type": "fetch", "site": ""}
    csp = [["content-security-policy", "default-src 'self'"], ["content-security-policy", "img-src *"]]
    handlers.call({"handler": 0, "input": asked, "response": {"status": 200, "headers": csp, "body": ""}})
    assert got[0].headers == {"content-security-policy": "default-src 'self', img-src *"}


def test_what_is_no_handler_is_said_at_once() -> None:
    wrong: list[tuple[Any, type[Exception], str]] = [
        ({"requests": print}, ValueError, "no event 'requests'"),
        ({"request": "print"}, TypeError, "give a function"),
        ({"request": {"handler": print, "url": "x"}}, TypeError, "no filter 'url'"),
    ]
    for on, kind, said in wrong:
        with pytest.raises(kind, match=said):
            Browser(on=on)
