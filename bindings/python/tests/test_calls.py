"""One browser under threads, tasks, interrupts and cancelling: every caller gets its own answer."""

from __future__ import annotations

import asyncio
import inspect
import os
import re
import signal
import subprocess
import sys
import threading
import time
from collections.abc import Coroutine, Iterator
from concurrent.futures import ThreadPoolExecutor
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any, TypeVar

import pytest
from pageon import (
    ActionError,
    AsyncBrowser,
    AsyncTab,
    AsyncToolset,
    Browser,
    PageonError,
    Tab,
    Toolset,
)
from test_browser import BIN

pytestmark = pytest.mark.skipif(BIN is None, reason="build the binary: cargo build -p pageon")


T = TypeVar("T")


def run(main: Coroutine[Any, Any, T]) -> T:
    """`asyncio.run` in a thread of its own: Playwright, which BrowserGym's tests start, keeps a loop on this one."""
    with ThreadPoolExecutor(1) as thread:
        return thread.submit(asyncio.run, main).result()


@pytest.fixture(scope="module")
def site() -> Iterator[str]:
    """Pages that say their path; those under /slow/ take a second."""

    class Handler(BaseHTTPRequestHandler):
        def do_GET(self) -> None:
            if self.path.startswith("/slow/"):
                time.sleep(1)
            body = f"<h1>{self.path}</h1>".encode()
            self.send_response(200)
            self.send_header("Content-Type", "text/html")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *_: object) -> None:
            pass

    class Server(ThreadingHTTPServer):
        request_queue_size = 64  # macOS resets what does not fit, and the default is 5

    server = Server(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    yield f"localhost:{server.server_port}"
    server.shutdown()
    server.server_close()


def test_an_interrupted_call_leaves_its_answer_to_no_one_else(site: str) -> None:
    def interrupt(*_: object) -> None:
        raise KeyboardInterrupt

    before = signal.signal(signal.SIGALRM, interrupt)
    try:
        with Browser(binary=BIN, local=site) as browser:
            tab = browser.open(f"{site}/one")
            signal.setitimer(signal.ITIMER_REAL, 0.3)
            with pytest.raises(KeyboardInterrupt):
                browser.open(f"{site}/slow/two")
            # The next call waits for the given-up one, and gets its own answer.
            assert browser.usage()["state"] == "active"
            assert "/slow/two" in tab.view("text")
            assert "GET 200" in tab.view("requests")
    finally:
        signal.signal(signal.SIGALRM, before)


def test_ctrl_c_in_a_terminal_reaches_the_caller_only(site: str) -> None:
    """A terminal sends SIGINT to every process of the group."""
    code = f"""
import os, signal, threading, pageon
signal.signal(signal.SIGINT, signal.default_int_handler)  # a shell starts background jobs without it
with pageon.Browser(binary={os.fspath(BIN or "")!r}, local={site!r}) as browser:
    tab = browser.open("{site}/one")
    threading.Timer(0.3, os.killpg, (0, signal.SIGINT)).start()
    try:
        browser.open("{site}/slow/two")
    except KeyboardInterrupt:
        print("interrupted")
    print(tab.view("text"))
"""
    ran = subprocess.run(
        [sys.executable, "-c", code], capture_output=True, text=True, timeout=60, start_new_session=True
    )
    assert ran.stdout.split() == ["interrupted", "/slow/two"], ran.stderr


def test_threads_take_turns(site: str) -> None:
    with Browser(binary=BIN, local=site) as browser, ThreadPoolExecutor(8) as pool:
        tabs = [browser.new_tab(f"{site}/{i}") for i in range(4)]

        def read(n: int) -> bool:
            return tabs[n % 4].view("text").strip() == f"/{n % 4}"

        assert all(pool.map(read, range(40)))


def test_a_cancelled_call_leaves_the_browser_usable(site: str) -> None:
    async def main() -> None:
        async with AsyncBrowser(binary=BIN, local=site) as browser:
            tab = await browser.open(f"{site}/one")
            with pytest.raises(TimeoutError):
                async with asyncio.timeout(0.3):
                    await browser.new_tab(f"{site}/slow/two")
            assert await tab.view("text") == "/one"
            # The tab the given-up call opened is known.
            assert [t.id for t in browser.tabs] == ["t1", "t2"]
            assert "/slow/two" in await browser.tabs[1].view("text")

    run(main())


def test_browsers_on_one_loop_do_not_block_it(site: str) -> None:
    async def main() -> float:
        worst = 0.0

        async def watch() -> None:
            nonlocal worst
            while True:
                at = time.perf_counter()
                await asyncio.sleep(0.005)
                worst = max(worst, time.perf_counter() - at - 0.005)

        async def visit(n: int) -> None:
            async with AsyncBrowser(binary=BIN, local=site) as browser:
                for path in ("slow", "b", "c"):
                    tab = await browser.open(f"{site}/{path}/{n}")
                    assert await tab.view("text") == f"/{path}/{n}"

        watcher = asyncio.create_task(watch())
        at = time.perf_counter()
        await asyncio.gather(*(visit(n) for n in range(8)))
        took = time.perf_counter() - at
        watcher.cancel()
        assert took < 6, "one after the other they take 8 seconds"
        return worst

    worst = run(main())
    print(f"longest stall {worst * 1000:.0f} ms")
    assert worst < 0.5, "a call that blocks the loop stalls it for the second /slow/ takes"


def test_no_process_is_left(site: str) -> None:
    def alive(pid: int) -> bool:
        try:
            os.kill(pid, 0)
        except ProcessLookupError:
            return False
        return True

    async def cancelled() -> int:
        browser = AsyncBrowser(binary=BIN, local=site)
        task = asyncio.create_task(browser.open(f"{site}/slow/one"))
        await asyncio.sleep(0.4)
        assert browser._pipe is not None
        pid = browser._pipe._proc.pid
        task.cancel()
        with pytest.raises(asyncio.CancelledError):
            await task
        await browser.close()
        with pytest.raises(PageonError, match="closed"):
            await browser.open(f"{site}/one")
        return pid

    assert not alive(run(cancelled()))
    browser = Browser(binary=BIN, local=site)
    assert browser._pipe is not None
    pid = browser._pipe._proc.pid
    del browser
    for _ in range(50):
        if not alive(pid):
            break
        time.sleep(0.1)
    assert not alive(pid)


def test_a_dead_browser_says_so(site: str) -> None:
    with Browser(binary=BIN, local=site) as browser:
        browser.open(f"{site}/one")
        assert browser._pipe is not None
        browser._pipe._proc.kill()
        with pytest.raises(PageonError, match="exited with status -9"):
            browser.open(f"{site}/two")


def test_errors_are_raised_in_both(site: str) -> None:
    async def main() -> None:
        async with AsyncBrowser(binary=BIN, local=site) as browser:
            tab = await browser.open(f"{site}/one")
            with pytest.raises(ActionError) as err:
                await tab.click("e99")
            assert err.value.kind == "unknown_ref"

    run(main())
    with Browser(binary=BIN, local=site) as browser, pytest.raises(ActionError) as err:
        browser.open(f"{site}/one").click("e99")
    assert err.value.kind == "unknown_ref"


@pytest.mark.parametrize("pair", [(Browser, AsyncBrowser), (Tab, AsyncTab), (Toolset, AsyncToolset)])
def test_both_apis_are_the_same(pair: tuple[type, type]) -> None:
    def public(cls: type) -> dict[str, tuple[str, str]]:
        out = {}
        for name, member in vars(cls).items():
            if name.startswith("_") and name != "__init__":
                continue
            member = member.fget if isinstance(member, property) else member
            if callable(member):
                doc = member.__doc__ or ""
                assert doc or name == "__init__", f"{cls.__name__}.{name} has no docstring"
                signature = re.sub(r"Awaitable\[\w+\] \| |Async|\bawait ", "", str(inspect.signature(member)))
                out[name] = signature, re.sub(r"Async|\bawait ", "", doc)
        return out

    sync, asynchronous = pair
    assert public(sync) == public(asynchronous)


def test_the_generated_api_is_current() -> None:
    pytest.importorskip("ruff")
    script = Path(__file__).parents[1] / "sync.py"
    ran = subprocess.run([sys.executable, script, "--check"], capture_output=True, text=True)
    assert ran.returncode == 0, ran.stderr


def test_a_model_of_any_sdk_drives_the_browser_with_its_tools(site: str) -> None:
    with Browser(local=site) as browser:
        tools = {t.name: t for t in browser.tools()}
        assert "browser_screenshot" not in tools and "browser_crawl" not in tools
        assert all(t.description and t.input_schema["type"] == "object" for t in tools.values())
        assert "/one" in tools["browser_open"].run({"url": f"http://{site}/one"})
        assert "e999" in tools["browser_click"].run({"ref": "e999"})  # a failure is text too
        assert len(browser.tabs) == 1
        assert [t.name for t in browser.tools("browser_crawl")] == ["browser_crawl"]
        with pytest.raises(PageonError, match="unknown tool or group"):
            browser.tools("nope")

    async def main() -> str:
        async with AsyncBrowser(local=site) as browser:
            opener = next(t for t in await browser.tools("read") if t.name == "browser_open")
            return await opener.run({"url": f"http://{site}/two"})

    assert "/two" in run(main())


@pytest.mark.parametrize("stderr", ["inherit", "ignore"])
def test_messages_of_the_browser_can_stay_out_of_stderr(stderr: Any, capsys: pytest.CaptureFixture[str]) -> None:
    with Browser(ui=True, stderr=stderr) as browser:
        assert browser.viewer_url
    assert ("viewer:" in capsys.readouterr().err) == (stderr == "inherit")
