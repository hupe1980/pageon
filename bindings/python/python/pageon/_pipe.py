"""The JSON-RPC pipe to a ``pageon mcp`` child process, once for threads and once for asyncio.

Both match every reply to its request by id: a call that was interrupted or cancelled leaves its
reply in the pipe, which the next call reads and hands to ``late``.
"""

from __future__ import annotations

import asyncio
import contextlib
import inspect
import json
import subprocess
import sys
import threading
import traceback
from collections import deque
from collections.abc import Awaitable, Callable, Mapping, Sequence
from typing import Any, TypeVar

from ._handlers import Handlers, answered
from ._native import PageonError

T = TypeVar("T")

_CHUNK = 1 << 16
_CLOSE_S = 30.0
"""How long the browser may take to save its state and exit."""
_VIEWER_S = 10.0


class _Wire:
    """What the two pipes share: framing, request ids and what the child wrote to stderr."""

    def __init__(self, quiet: bool = False, handlers: Handlers | None = None) -> None:
        self._quiet = quiet
        self._handlers = handlers or Handlers(None)
        self._buffer = bytearray()
        self._next = 0
        self._stderr: deque[str] = deque(maxlen=20)
        self._torn = False
        self.viewer_url: str | None = None

    def _frame(self, message: dict[str, Any]) -> bytes:
        if self._torn:
            raise PageonError("a call was interrupted while it was sent\nopen another browser")
        return json.dumps({"jsonrpc": "2.0", **message}).encode() + b"\n"

    def _line(self) -> dict[str, Any] | None:
        """The next whole message in the buffer."""
        end = self._buffer.find(b"\n")
        if end < 0:
            return None
        line = bytes(self._buffer[:end])
        del self._buffer[: end + 1]
        message: dict[str, Any] = json.loads(line)
        return message

    def _said(self, line: str) -> None:
        """Hands on pageon's stderr unless it is ignored; its last lines explain an exit."""
        if line.startswith("viewer: "):
            self.viewer_url = line[len("viewer: ") :].strip()
        self._stderr.append(line)
        if not self._quiet:
            sys.stderr.write(line)

    def _answer(self, id: Any, value: Any, error: BaseException | None = None) -> dict[str, Any]:
        """The answer of a handler. The agent reads why one failed: the kind of the error only, as
        its words may hold a secret. All of it goes to stderr."""
        if error is None:
            try:
                answer = {"id": id, "result": answered(value)}
                json.dumps(answer)
                return answer
            except (TypeError, ValueError) as e:
                error = e
        traceback.print_exception(error)
        return {"id": id, "error": {"code": -32000, "message": f"it raised {type(error).__name__}"}}

    def _exit(self, status: int | None) -> PageonError:
        said = "".join(self._stderr).strip()
        return PageonError(f"pageon exited with status {status}" + (f": {said}" if said else ""))


def _refuse_nested(asking: bool) -> None:
    if asking:
        raise PageonError(
            "a handler must not call the browser that asks it: the browser waits for its answer\n"
            "answer first, or use another browser"
        )


class Turn:
    """One call at a time, for threads."""

    def __init__(self, handlers: Handlers) -> None:
        self._handlers = handlers
        self._lock = threading.Lock()

    def __enter__(self) -> None:
        _refuse_nested(threading.get_ident() in self._handlers.asking)
        self._lock.acquire()

    def __exit__(self, *_: object) -> None:
        self._lock.release()


class AsyncTurn:
    """One call at a time, for asyncio."""

    def __init__(self, handlers: Handlers) -> None:
        self._handlers = handlers
        self._lock = asyncio.Lock()

    async def __aenter__(self) -> None:
        _refuse_nested(asyncio.current_task() in self._handlers.asking)
        await self._lock.acquire()

    async def __aexit__(self, *_: object) -> None:
        self._lock.release()


def _result(reply: dict[str, Any]) -> Any:
    if "error" in reply:
        raise PageonError(reply["error"].get("message", "pageon error"))
    return reply["result"]


class Pipe(_Wire):
    """The pipe for threads."""

    def __init__(
        self,
        args: Sequence[str],
        env: Mapping[str, str],
        quiet: bool = False,
        handlers: Handlers | None = None,
    ) -> None:
        super().__init__(quiet, handlers)
        self._sending = threading.Lock()
        # Calls that were interrupted, and whose reply is still to come.
        self._given_up: set[int] = set()
        # In a process group of its own: Ctrl+C interrupts the call, not the browser.
        self._proc = subprocess.Popen(
            args,
            env=env,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            bufsize=0,
            process_group=0,
        )
        self._heard = threading.Event()
        self._drain = threading.Thread(target=self._listen, daemon=True)
        self._drain.start()

    def _listen(self) -> None:
        assert self._proc.stderr is not None
        with open(self._proc.stderr.fileno(), encoding="utf-8", errors="replace", closefd=False) as lines:
            for line in lines:
                self._said(line)
                if self.viewer_url:
                    self._heard.set()
        self._heard.set()

    def viewer(self) -> None:
        """Waits until the child has printed the viewer's URL."""
        self._heard.wait(_VIEWER_S)

    def send(self, message: dict[str, Any]) -> None:
        assert self._proc.stdin is not None
        try:
            with self._sending:
                frame = memoryview(self._frame(message))
                while frame:
                    sent = self._proc.stdin.write(frame)
                    self._torn = True
                    frame = frame[sent:]
                self._torn = False
        except (BrokenPipeError, ValueError):
            raise self._gone() from None

    def request(
        self,
        method: str,
        params: dict[str, Any],
        asked: Callable[[dict[str, Any]], dict[str, Any] | None],
        late: Callable[[dict[str, Any]], None],
    ) -> Any:
        """Sends a request and returns its result. ``asked`` sees pageon's notifications and
        answers its requests."""
        self._next += 1
        id = self._next
        self.send({"id": id, "method": method, "params": params})
        try:
            while True:
                reply = self._read()
                if reply.get("method") == "pageon/ask":
                    # Before the reply of a call that was given up, it is a question of that one,
                    # and pageon has taken it back.
                    if not self._given_up:
                        self._ask(reply)
                elif "method" in reply:
                    answer = asked(reply)
                    if "id" in reply:
                        self.send({"id": reply["id"], "result": answer or {"action": "decline"}})
                elif reply.get("id") == id:
                    self._given_up.clear()
                    return _result(reply)
                else:
                    self._given_up.discard(reply.get("id", 0))
                    late(reply)
        except PageonError:
            raise
        except BaseException:
            self._given_up.add(id)
            if self._proc.poll() is None and not self._torn:
                self.send({"method": "notifications/cancelled", "params": {"requestId": id}})
            raise

    def _ask(self, message: dict[str, Any]) -> None:
        """Calls a handler, here, while the call waits. Only a handoff has a thread: the person may
        be done before its handler is."""

        def answer() -> None:
            me = threading.get_ident()
            self._handlers.asking.add(me)
            try:
                reply = self._answer(message["id"], self._handlers.call(message["params"]))
            except Exception as e:
                reply = self._answer(message["id"], None, e)
            finally:
                self._handlers.asking.discard(me)
            self.send(reply)

        def later() -> None:
            with contextlib.suppress(PageonError):  # the browser is closed by now
                answer()

        if message["params"]["event"] == "handoff":
            threading.Thread(target=later, daemon=True).start()
        else:
            answer()

    def _read(self) -> dict[str, Any]:
        assert self._proc.stdout is not None
        while (message := self._line()) is None:
            try:
                data = self._proc.stdout.read(_CHUNK)
            except ValueError:
                data = b""
            if not data:
                raise self._gone()
            self._buffer += data
        return message

    def _gone(self) -> PageonError:
        status = self._proc.wait()
        self._drain.join(timeout=5)
        return self._exit(status)

    def kill(self) -> None:
        _kill(self._proc)

    def close(self) -> None:
        proc = self._proc
        assert proc.stdin and proc.stdout and proc.stderr
        late = threading.Timer(_CLOSE_S, proc.kill)
        late.start()
        try:
            proc.stdin.close()
            # Whatever the child still says must be read, or it cannot exit.
            while proc.stdout.read(_CHUNK):
                pass
            proc.wait()
        except ValueError:  # closed before
            pass
        finally:
            late.cancel()
            _kill(proc)
            self._drain.join(timeout=5)
            proc.stdout.close()
            proc.stderr.close()


def _kill(proc: subprocess.Popen[bytes]) -> None:
    if proc.poll() is None:
        proc.kill()
        proc.wait()


class AsyncPipe(_Wire):
    """The pipe for asyncio."""

    _proc: asyncio.subprocess.Process
    _heard: asyncio.Event
    _drain: asyncio.Task[None]
    _asks: dict[Any, asyncio.Task[None]]
    """The handlers at work, by the id of the question."""

    @classmethod
    async def start(
        cls,
        args: Sequence[str],
        env: Mapping[str, str],
        quiet: bool = False,
        handlers: Handlers | None = None,
    ) -> AsyncPipe:
        self = cls(quiet, handlers)
        self._asks = {}
        self._proc = await asyncio.create_subprocess_exec(
            *args,
            env=env,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            process_group=0,
        )
        self._heard = asyncio.Event()
        self._drain = asyncio.create_task(self._listen())
        return self

    async def _listen(self) -> None:
        assert self._proc.stderr is not None
        rest = b""
        while data := await self._proc.stderr.read(_CHUNK):
            *lines, rest = (rest + data).split(b"\n")
            for line in lines:
                self._said(line.decode(errors="replace") + "\n")
            if self.viewer_url:
                self._heard.set()
        if rest:
            self._said(rest.decode(errors="replace"))
        self._heard.set()

    async def viewer(self) -> None:
        """Waits until the child has printed the viewer's URL."""
        try:
            await asyncio.wait_for(self._heard.wait(), _VIEWER_S)
        except TimeoutError:
            pass

    async def send(self, message: dict[str, Any]) -> None:
        assert self._proc.stdin is not None
        # Whole or not at all: a cancelled drain leaves the message in the buffer.
        self._proc.stdin.write(self._frame(message))
        try:
            await self._proc.stdin.drain()
        except (BrokenPipeError, ConnectionResetError):
            raise await self._gone() from None

    async def request(
        self,
        method: str,
        params: dict[str, Any],
        asked: Callable[[dict[str, Any]], Awaitable[dict[str, Any] | None]],
        late: Callable[[dict[str, Any]], None],
    ) -> Any:
        """Sends a request and returns its result. ``asked`` sees pageon's notifications and
        answers its requests."""
        self._next += 1
        id = self._next
        try:
            await self.send({"id": id, "method": method, "params": params})
            while True:
                reply = await self._read()
                if reply.get("method") == "pageon/ask":
                    # Beside this loop: the person may be done before the handler of a handoff is.
                    self._asks[reply["id"]] = asyncio.create_task(self._ask(reply))
                elif reply.get("method") == "notifications/cancelled":
                    if ask := self._asks.pop(reply["params"]["requestId"], None):
                        ask.cancel()
                elif "method" in reply:
                    answer = await asked(reply)
                    if "id" in reply:
                        await self.send({"id": reply["id"], "result": answer or {"action": "decline"}})
                elif reply.get("id") == id:
                    return _result(reply)
                else:
                    late(reply)
        except PageonError:
            raise
        except BaseException:
            stdin = self._proc.stdin
            if self._proc.returncode is None and stdin is not None and not stdin.is_closing():
                stdin.write(self._frame({"method": "notifications/cancelled", "params": {"requestId": id}}))
            raise
        finally:
            for ask in self._asks.values():
                ask.cancel()
            self._asks.clear()

    async def _ask(self, message: dict[str, Any]) -> None:
        me = asyncio.current_task()
        self._handlers.asking.add(me)
        try:
            value = await settle(self._handlers.call(message["params"]))
            reply = self._answer(message["id"], value)
        except Exception as e:
            reply = self._answer(message["id"], None, e)
        finally:
            self._handlers.asking.discard(me)
        self._asks.pop(message["id"], None)
        await self.send(reply)

    async def _read(self) -> dict[str, Any]:
        assert self._proc.stdout is not None
        while (message := self._line()) is None:
            data = await self._proc.stdout.read(_CHUNK)
            if not data:
                raise await self._gone()
            self._buffer += data
        return message

    async def _gone(self) -> PageonError:
        status = await self._proc.wait()
        await asyncio.wait([self._drain], timeout=5)
        return self._exit(status)

    def kill(self) -> None:
        if self._proc.returncode is None:
            # Its event loop may be gone, and the transport with it.
            with contextlib.suppress(ProcessLookupError, RuntimeError):
                self._proc.kill()

    async def close(self) -> None:
        proc = self._proc
        assert proc.stdin and proc.stdout
        try:
            proc.stdin.close()
            # Whatever the child still says must be read, or it cannot exit.
            async with asyncio.timeout(_CLOSE_S):
                while await proc.stdout.read(_CHUNK):
                    pass
                await proc.wait()
                await self._drain
        except TimeoutError:
            pass
        finally:
            self.kill()


async def settle(value: Awaitable[T] | T) -> T:
    """What a callback returned, awaited when it is async."""
    if inspect.isawaitable(value):
        return await value
    return value


def settled(value: T) -> T:
    """:func:`settle` for threads."""
    return value
