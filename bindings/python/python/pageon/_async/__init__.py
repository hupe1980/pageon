"""The asyncio API. ``pageon._sync`` is generated from this file by ``sync.py``: edit here."""

from __future__ import annotations

import base64
import contextlib
import json
import sys
import warnings
from collections.abc import Awaitable, Callable, Iterable, Mapping, Sequence
from pathlib import Path
from typing import Any, Literal, Self, TypeAlias, TypeVar, overload

from .._extract import build, schema_of
from .._handlers import Handlers, On
from .._native import PageonError, __version__
from .._options import File, Secret, StrPath, arguments
from .._options import binary as find_binary
from .._pipe import AsyncPipe, AsyncTurn, settle
from .._types import (
    ActionError,
    CrawlResult,
    ExpectationError,
    FoundUrl,
    Lookahead,
    Outcome,
    Permissions,
    Receipt,
    Screenshot,
    Usage,
    outcome_of,
    save_new,
    screenshot_of,
    text_of,
)

T = TypeVar("T")
Json: TypeAlias = dict[str, Any]
Model: TypeAlias = type[T]
"""A dataclass or a pydantic model (named, because ``AsyncTab.type`` hides ``type``)."""
OnProgress: TypeAlias = Callable[[Json], Awaitable[None] | None]
Dialogs: TypeAlias = Literal["dismiss", "accept"]

_PROTOCOL = "2025-11-25"


def _strings(given: str | Iterable[str]) -> list[str]:
    """One string is one, not its letters."""
    return [given] if isinstance(given, str) else list(given)


class AsyncBrowser:
    """One browser session: a ``pageon mcp`` child process, used as a context manager.

    One call runs at a time: calls from several tasks or threads take turns. A call that is
    cancelled or interrupted may still finish in the browser; the next call waits for it, so
    observe the page again before you go on. Callbacks run during a call and cannot make one.
    """

    def __init__(
        self,
        *,
        local: str | None = None,
        origins: Iterable[str] | None = None,
        read_origins: Iterable[str] | None = None,
        allow_writes: str | Iterable[str] = (),
        private_network: bool | Literal["loopback"] = False,
        allow_files: bool = False,
        secrets: Iterable[Secret] = (),
        files: Iterable[File] = (),
        approve: bool = False,
        on: On | None = None,
        ui: bool = False,
        guard: str | None = None,
        convert: Mapping[str, str] | None = None,
        cross_site_writes: Literal["allow", "refuse"] = "allow",
        block: StrPath | Iterable[StrPath] = (),
        plugins: StrPath | Iterable[StrPath] = (),
        live_url: str | None = None,
        live_port: int | None = None,
        live_embed: str | Iterable[str] = (),
        dialogs: Dialogs = "dismiss",
        viewport: tuple[int, int] | None = None,
        budget: int = 4000,
        detail: Literal["full", "compact"] = "full",
        timeout_s: int = 30,
        max_bytes: int | None = None,
        state: StrPath | None = None,
        save_state: StrPath | None = None,
        state_dir: StrPath | None = None,
        sign_ins: StrPath | Iterable[StrPath] = (),
        passkeys: StrPath | None = None,
        record: StrPath | None = None,
        replay: StrPath | None = None,
        profile: Literal["agent", "chrome"] = "agent",
        platform: Literal["host", "macos", "windows", "linux"] | None = None,
        identity: StrPath | None = None,
        signature_tag: str | None = None,
        robots: Literal["respect", "ignore"] | None = None,
        proxy: str | None = None,
        downloads: StrPath | None = None,
        crawl_dir: StrPath | None = None,
        crawl_identity: StrPath | None = None,
        max_requests: int | None = None,
        max_payload_bytes: int | None = None,
        allow_javascript_exec: bool = False,
        sandbox: bool = True,
        stderr: Literal["inherit", "ignore"] = "inherit",
        binary: StrPath | None = None,
    ) -> None:
        args, self._env = arguments(
            local=local,
            origins=origins,
            read_origins=read_origins,
            allow_writes=allow_writes,
            private_network=private_network,
            allow_files=allow_files,
            secrets=secrets,
            files=files,
            approve=approve,
            ui=ui,
            guard=guard,
            convert=convert,
            cross_site_writes=cross_site_writes,
            block=block,
            plugins=plugins,
            live_url=live_url,
            live_port=live_port,
            live_embed=live_embed,
            dialogs=dialogs,
            viewport=viewport,
            budget=budget,
            detail=detail,
            timeout_s=timeout_s,
            max_bytes=max_bytes,
            state=state,
            save_state=save_state,
            state_dir=state_dir,
            sign_ins=sign_ins,
            passkeys=passkeys,
            record=record,
            replay=replay,
            profile=profile,
            platform=platform,
            identity=identity,
            signature_tag=signature_tag,
            robots=robots,
            proxy=proxy,
            downloads=downloads,
            crawl_dir=crawl_dir,
            crawl_identity=crawl_identity,
            max_requests=max_requests,
            max_payload_bytes=max_payload_bytes,
            allow_javascript_exec=allow_javascript_exec,
            sandbox=sandbox,
        )
        self._handlers = Handlers(on)
        self._live = "http" if live_url else "http://127.0.0.1:"
        self._args = [find_binary(binary), *args, *self._handlers.arguments()]
        self._wants_viewer = ui or approve
        self._quiet = stderr == "ignore"
        self._pipe: AsyncPipe | None = None
        self._closed = False
        self._lock = AsyncTurn(self._handlers)
        # The open tabs by handle (t1, t2, …) and the one pageon acts on.
        self._tabs: dict[str, AsyncTab] = {}
        self._current: str | None = None
        # sync: self._start()

    async def _start(self) -> AsyncPipe:
        """The running browser; an async one starts with its first use."""
        if self._closed:
            raise PageonError("the browser is closed")
        if self._pipe is not None:
            return self._pipe
        pipe = self._pipe = await AsyncPipe.start(self._args, self._env, self._quiet, self._handlers)
        try:
            hello = await pipe.request(
                "initialize",
                {
                    "protocolVersion": _PROTOCOL,
                    # The takeover's live-view URL comes as a URL-mode elicitation: for the
                    # person (``on_url``), never in a tool result.
                    "capabilities": {"elicitation": {"url": {}}},
                    "clientInfo": {"name": "pageon-python", "version": __version__},
                },
                _asked(None),
                self._late,
            )
            await pipe.send({"method": "notifications/initialized"})
            if self._wants_viewer:
                await pipe.viewer()
        except BaseException:
            await self.close()
            raise
        remote = hello.get("serverInfo", {}).get("version")
        if isinstance(remote, str) and remote != __version__:
            warnings.warn(
                f"pageon Python {__version__} is using browser {remote!r}. Install matching versions.",
                RuntimeWarning,
                stacklevel=3,
            )
        return pipe

    async def open(self, url: str, expect: str | Sequence[str] = ()) -> AsyncTab:
        """Load ``url`` in the current tab (the first one when none is open) and return it."""
        args: Json = {"url": url}
        if expect:
            args["expect"] = _strings(expect)
        return self._opened(await self._call("browser_open", args))

    async def new_tab(self, url: str) -> AsyncTab:
        """Open ``url`` in a new tab (at most 8) and return it; the other tabs keep their pages."""
        return self._opened(await self._call("browser_tabs", {"action": "new", "url": url}))

    def _opened(self, result: Json) -> AsyncTab:
        tab = self._tabs[result["structuredContent"]["tab"]]
        tab._observed = False
        tab.opened = outcome_of(result)
        return tab

    @property
    def tabs(self) -> list[AsyncTab]:
        """The open tabs, in opening order."""
        return list(self._tabs.values())

    @property
    def viewer_url(self) -> str | None:
        """The viewer's URL (with ``ui=True`` or ``approve=True``): open it in a browser to watch
        the steps and approve writes. ``None`` without a viewer."""
        return self._pipe.viewer_url if self._pipe is not None else None

    async def usage(self) -> Usage:
        """What the session has used so far. Check ``state`` before the counters."""
        result = await self._call("browser_tabs", {"action": "usage"})
        usage: Usage = result["structuredContent"]["usage"]
        return usage

    async def permissions(self) -> Permissions:
        """How many origins are granted and who decides about writes, without the destinations."""
        result = await self._call("browser_tabs", {"action": "list"})
        permissions: Permissions = result["structuredContent"]["permissions"]
        return permissions

    async def receipt(self, receipt_id: str) -> Receipt:
        """An action's write decisions, one by one; nothing is sent again."""
        result = await self._call("browser_receipt", {"id": receipt_id})
        receipt: Receipt = result["structuredContent"]["receipt"]
        return receipt

    async def crawl(
        self,
        url: str,
        *,
        limit: int = 100,
        depth: int = 3,
        time_s: int = 600,
        prefix: str | None = None,
        exclude: Sequence[str] = (),
        scripts: Literal["auto", "on", "off"] = "auto",
        query: str | None = None,
        external: bool = False,
        warc: bool = False,
        hidden: bool = False,
        extract: Model[Any] | Json | None = None,
        items: str | None = None,
        on_progress: OnProgress | None = None,
    ) -> CrawlResult:
        """Save one site (the URL's origin, under its directory) as Markdown files, politely:
        robots.txt applies unless the browser was started with ``robots="ignore"``; one request
        at a time, at least 0.5 s apart. The files land in the browser's ``crawl_dir``; a second
        crawl reports what changed.

        ``query`` visits the most relevant pages first and orders the index; ``external`` also
        saves linked pages of other sites, one hop; ``warc`` archives every exchange;
        ``hidden`` adds what pages hold but do not show; ``time_s`` is at most 3600; ``extract`` (and ``items``, as in
        ``tab.extract``) writes every page's records to ``data.jsonl``.
        Raises ``ActionError`` when the crawl cannot start (robots.txt, the origins)."""
        args: Json = {"url": url, "limit": limit, "depth": depth, "time_s": time_s, "scripts": scripts}
        if exclude:
            args["exclude"] = list(exclude)
        if extract is not None:
            args["extract"] = _schema(extract, items)
        for name, value in (("prefix", prefix), ("query", query)):
            if value is not None:
                args[name] = value
        for name, on in (("external", external), ("warc", warc), ("hidden", hidden)):
            if on:
                args[name] = True
        result = await self._call("browser_crawl", args, on_progress)
        summary = result["structuredContent"]["crawl"]
        return CrawlResult(summary=summary, out=Path(summary["out"]), manifest=Path(summary["manifest"]))

    async def map(
        self, url: str, *, limit: int = 1000, prefix: str | None = None, query: str | None = None
    ) -> list[FoundUrl]:
        """A site's URLs without saving pages: the start page's links (it is loaded once), then
        those ``llms.txt`` and sitemaps name; best match first with a ``query``."""
        args: Json = {"url": url, "map": True, "limit": limit}
        for name, value in (("prefix", prefix), ("query", query)):
            if value is not None:
                args[name] = value
        result = await self._call("browser_crawl", args)
        return list(result["structuredContent"]["urls"])

    async def toolset(self, name: str, *, console: bool = False, network: bool = False) -> AsyncToolset:
        """A vendor's browser tool executed on this browser: ``"browser_toolset_20260801"`` and
        ``"computer_toolset_20260801"`` (Anthropic), ``"computer"`` (OpenAI). Send
        ``toolset.definition`` as a tool and give ``toolset.run(...)`` each response; its results
        are the next user message (Anthropic) or input items (OpenAI). ``console`` and
        ``network`` offer ``read_console`` and ``read_network``."""
        flags: Json = {"toolset": name, "console": console, "network": network}
        async with self._lock:
            definition = await self._request("pageon/toolset/definition", flags)
        return AsyncToolset(self, flags, definition)

    async def tools(self, set: str = "core", *, on_progress: OnProgress | None = None) -> list[AsyncBrowserTool]:
        """Tools for a model, whatever SDK runs it: each has ``name``, ``description``,
        ``input_schema`` (JSON Schema) and ``run(args)``. They act on the current tab. ``"core"``
        reads and acts; name ``"core,workflow"``, ``"read"``, ``"all"`` or single tools for another
        set. Screenshots are not among them: their reply is an image (``tab.screenshot()``).
        ``on_progress`` gets the address of a takeover, as in ``tab.takeover``."""
        async with self._lock:
            reply = await self._request("pageon/tools", {"set": set})
        return [
            AsyncBrowserTool(self, t["name"], t["description"], t["inputSchema"], on_progress) for t in reply["tools"]
        ]

    async def close(self) -> None:
        """End the session; ``save_state`` is written now."""
        self._closed = True
        pipe, self._pipe = self._pipe, None
        if pipe is not None:
            await pipe.close()

    async def __aenter__(self) -> Self:
        async with self._lock:
            await self._start()
        return self

    async def __aexit__(self, *_: object) -> None:
        await self.close()

    def __del__(self) -> None:
        pipe = getattr(self, "_pipe", None)
        if pipe is not None:
            pipe.kill()

    async def _request(self, method: str, params: Json, on_progress: OnProgress | None = None) -> Json:
        pipe = await self._start()
        # Until the answer is here, or when it is given up, the current tab is not known.
        current, self._current = self._current, None
        reply: Json = await pipe.request(method, params, _asked(on_progress), self._late)
        self._current = current
        return reply

    def _late(self, reply: Json) -> None:
        """The answer to a call that was given up: only its tabs count."""
        result = reply.get("result")
        if isinstance(result, dict):
            self._track(result)

    async def _call(
        self, tool: str, args: Json, on_progress: OnProgress | None = None, tab: AsyncTab | None = None
    ) -> Json:
        async with self._lock:
            if tab is not None:
                await self._select(tab)
            return await self._tool(tool, args, on_progress)

    async def _select(self, tab: AsyncTab) -> None:
        if tab.id == self._current:
            return
        if tab.id not in self._tabs:
            raise ActionError("unknown_tab", f"tab {tab.id} is closed", "open one with browser.new_tab(url)")
        await self._tool("browser_tabs", {"action": "select", "tab": tab.id}, None)

    async def _tool(self, tool: str, args: Json, on_progress: OnProgress | None) -> Json:
        params: Json = {"name": tool, "arguments": args}
        if on_progress is not None:
            params["_meta"] = {"progressToken": 1}
        result = await self._request("tools/call", params, on_progress)
        self._track(result)
        if result.get("isError"):
            raise _error(result)
        return result

    def _track(self, result: Json) -> None:
        """Follows pageon's tabs: every reply names the current one; a list names them all."""
        content = result.get("structuredContent", {})
        if "tabs" in content:
            self._keep([t["id"] for t in content["tabs"]], [t["id"] for t in content["tabs"] if t["current"]])
        outcome = content.get("outcome")
        if isinstance(outcome, dict):
            if outcome.get("closed") and self._current is not None:
                self._tabs.pop(self._current, None)
            opened = (outcome.get("opened") or {}).get("tab")
            if opened:
                self._tabs.setdefault(opened, AsyncTab(self, opened))
        if "tab" in content:
            self._tabs.setdefault(content["tab"], AsyncTab(self, content["tab"]))
            self._current = content["tab"]

    def _keep(self, ids: list[str], current: list[str]) -> None:
        self._tabs = {id: self._tabs.get(id) or AsyncTab(self, id) for id in ids}
        self._current = current[0] if current else None


def _error(result: Json) -> PageonError:
    content = result.get("structuredContent", {})
    checks = content.get("expectations") or []
    if any(not c.get("ok") for c in checks):
        return ExpectationError(text_of(result), checks, content.get("receipt"))
    e = content.get("error", {})
    message = e.get("message", text_of(result))
    if e.get("kind") == "bad_arguments":  # it names the tool, which is none of the caller's
        message = message.partition(": ")[2]
    return ActionError(
        e.get("kind", "engine"),
        message,
        e.get("guidance", ""),
        content.get("receipt"),
        content.get("sandbox_stop"),
    )


def _asked(on_progress: OnProgress | None) -> Callable[[Json], Awaitable[Json | None]]:
    """Hands pageon's progress to ``on_progress``, and answers its requests: a URL-mode
    elicitation (the takeover's live view) goes there too, anything else is declined."""

    async def answer(message: Json) -> Json | None:
        params = message.get("params", {})
        if on_progress is None:
            return None
        if message["method"] == "notifications/progress":
            await settle(on_progress(params))
        elif message["method"] == "elicitation/create" and params.get("mode") == "url" and params.get("url"):
            await settle(on_progress({"_meta": {"url": params["url"]}}))
            return {"action": "accept"}
        return None

    return answer


def _schema(model: Model[Any] | Json, items: str | None) -> Json:
    if isinstance(model, Mapping):
        return dict(model) if items is None else {**model, "items": items}
    return schema_of(model, items)


# The members that may change a page, or send something: confirmed before they run.
_WRITES = frozenset(
    {
        "navigate",
        "left_click",
        "right_click",
        "middle_click",
        "double_click",
        "triple_click",
        "left_click_drag",
        "left_mouse_down",
        "left_mouse_up",
        "type",
        "key",
        "hold_key",
        "form_input",
        "file_upload",
        "javascript_exec",
        "scroll",
    }
)


def _plain(block: Any) -> Any:
    """A response block as a dict (SDK objects have ``model_dump``)."""
    dump = getattr(block, "model_dump", None)
    return dump(exclude_none=True) if callable(dump) else block


def _stopped(calls: list[Json], toolset: str, first: str | None) -> list[Json]:
    """Results for calls a stopped turn does not run (the first one with ``first`` if given)."""
    skipped = (
        "Not executed: an earlier action in this turn failed."
        if toolset == "browser"
        else "Not executed: an earlier computer action in this turn failed."
    )
    return [
        {
            "type": "tool_result",
            "tool_use_id": c["id"],
            "toolset_name": toolset,
            "content": [
                {
                    "type": "text",
                    "text": first if first is not None and i == 0 else skipped,
                }
            ],
            "is_error": True,
        }
        for i, c in enumerate(calls)
    ]


class AsyncToolset:
    """A vendor's browser tool run by pageon. Results follow the vendor's contract: calls run
    in order and the first failure stops the turn.

        ts = await browser.toolset("browser_toolset_20260801")
        r = await client.messages.create(..., tools=[ts.definition], messages=messages)
        messages += [{"role": "assistant", "content": r.content},
                     {"role": "user", "content": await ts.run(r.content)}]
    """

    def __init__(self, browser: AsyncBrowser, flags: Json, definition: Json) -> None:
        self._browser = browser
        self._flags = flags
        self.name: str = flags["toolset"]
        self.definition = definition

    async def run(
        self,
        blocks: Iterable[Any],
        confirm: Callable[[str, Json], Awaitable[bool] | bool] | None = None,
    ) -> list[Json]:
        """Run this toolset's calls among ``blocks`` (a response's content or output) and return
        their results. ``confirm(member, input)`` is asked before each call that may write (for
        OpenAI: before calls with pending safety checks); ``False`` stops the turn there."""
        items = [_plain(b) for b in blocks]
        if self.name == "computer":
            calls = [c for c in items if c.get("type") == "computer_call"]
            confirmed: list[str] = []
            for c in calls:
                if c.get("pending_safety_checks") and confirm and await settle(confirm("computer", c)):
                    confirmed.append(c["call_id"])
            return await self._run(calls, confirmed)
        toolset = "browser" if self.name.startswith("browser") else "computer"
        calls = [c for c in items if c.get("type") == "tool_use" and c.get("toolset_name", toolset) == toolset]
        if confirm is None:
            return await self._run(calls, [])
        # Ask before each writing call; a refusal stops the turn as a failure does.
        results: list[Json] = []
        for i, c in enumerate(calls):
            if c.get("name") in _WRITES and not await settle(confirm(c["name"], c.get("input", {}))):
                return results + _stopped(calls[i:], toolset, "Error: the user declined this action.")
            out = await self._run([c], [])
            results += out
            if out and out[0].get("is_error"):
                return results + _stopped(calls[i + 1 :], toolset, None)
        return results

    async def _run(self, calls: list[Json], confirmed: list[str]) -> list[Json]:
        if not calls:
            return []
        browser = self._browser
        async with browser._lock:
            reply = await browser._request(
                "pageon/toolset/run", {**self._flags, "calls": calls, "confirmed": confirmed}
            )
            results: list[Json] = reply["results"]
            # Keep the browser's tabs in step with what the toolset opened or closed.
            for result in results:
                content = result.get("content")
                for block in content if isinstance(content, list) else []:
                    if block.get("type") == "browser_state":
                        tabs = block["tabs"]
                        browser._keep([t["tab_id"] for t in tabs], [t["tab_id"] for t in tabs if t.get("active")])
            if not browser._tabs:  # the first page is not announced
                with contextlib.suppress(PageonError):  # the results count, also of a session that ended
                    await browser._tool("browser_tabs", {"action": "list"}, None)
        return results


class AsyncBrowserTool:
    """A tool that a model can call, for any SDK."""

    def __init__(
        self, browser: AsyncBrowser, name: str, description: str, input_schema: Json, on_progress: OnProgress | None
    ) -> None:
        self._browser = browser
        self._on_progress = on_progress
        self.name = name
        self.description = description
        self.input_schema = input_schema

    def __repr__(self) -> str:
        return f"<BrowserTool {self.name}>"

    async def run(self, args: Mapping[str, Any] | None = None) -> str:
        """Runs a call of the model and returns the text for it, also when the action failed."""
        params: Json = {"name": self.name, "arguments": dict(args or {})}
        on_progress = None
        if self.name == "browser_takeover":
            on_progress = self._on_progress or _to_stderr
            params["_meta"] = {"progressToken": 1}
        async with self._browser._lock:
            result = await self._browser._request("tools/call", params, on_progress)
            self._browser._track(result)
        return text_of(result)


def _to_stderr(progress: Json) -> None:
    url = (progress.get("_meta") or {}).get("url")
    if url:
        print(f"pageon needs you: open {url}", file=sys.stderr)


class AsyncTab:
    """A page in its own tab. Actions return an :class:`Outcome` or raise :class:`ActionError`."""

    opened: Outcome

    def __init__(self, browser: AsyncBrowser, id: str) -> None:
        self._b = browser
        self._observed = False
        self.id = id
        """The tab's handle (``t1``, ``t2``, …), never reused in a session."""

    def __repr__(self) -> str:
        return f"<Tab {self.id}>"

    async def close(self) -> None:
        """Close the tab; the most recently used other tab becomes current."""
        if self.id in self._b._tabs:
            await self._b._call("browser_tabs", {"action": "close", "tab": self.id})

    async def _call(self, tool: str, args: Json, on_progress: OnProgress | None = None) -> Json:
        return await self._b._call(tool, args, on_progress, tab=self)

    async def observe(
        self,
        full: bool = False,
        detail: Literal["full", "compact"] | None = None,
        *,
        ref: str | None = None,
    ) -> str:
        """The full page on the first call, then changes since the last observation (``full=True``:
        the whole page). ``ref`` reads one part of the page: a ref or a name.

        ``detail="compact"`` leaves text runs out of this and later views; ``"full"`` brings
        them back."""
        if ref is not None:
            return text_of(await self._call("browser_observe", {"ref": ref}))
        args: Json = {"full": full or not self._observed}
        if detail is not None:
            args["detail"] = detail
        result = text_of(await self._call("browser_observe", args))
        self._observed = True
        return result

    async def find(self, query: str, limit: int = 20, *, under: str | None = None) -> str:
        """Find controls, optionally under one unique, case-sensitive heading."""
        args: Json = {"query": query, "limit": limit}
        if under is not None:
            args["under"] = under
        return text_of(await self._call("browser_find", args))

    async def act(self, steps: str | Iterable[str], expect: str | Sequence[str] = ()) -> Outcome:
        """Do up to 16 steps in one call, e.g. to fill a form: ``['type e1 "Ada"', "select e2
        Germany", "click e3"]``. A failed step raises. A refused request, an invalid form or a
        new page ends the run early: ``outcome.stopped`` says why, ``outcome.not_run`` what is left."""
        return await self._act("browser_act", {"steps": _strings(steps)}, expect)

    async def click(self, ref: str, expect: str | Sequence[str] = (), dialog: str | None = None) -> Outcome:
        """Click the element ``ref`` names in the latest observation (``e7``), or the one with
        that name (``"Add to cart"``, ``button "Pay"``). ``expect`` lists what must be true afterwards
        (``see "Thanks"``, ``url /done``); ``dialog`` answers a dialog."""
        return await self._act("browser_click", {"ref": ref}, expect, dialog)

    async def type(
        self,
        ref: str,
        text: str,
        submit: bool = False,
        expect: str | Sequence[str] = (),
        dialog: str | None = None,
    ) -> Outcome:
        """Replace the field's value; ``secret://name`` types a secret the agent never sees."""
        return await self._act("browser_type", {"ref": ref, "text": text, "submit": submit}, expect, dialog)

    async def upload(self, ref: str, *names: str, expect: str | Sequence[str] = ()) -> Outcome:
        """Put files the operator staged (``files=[File("cv", "./cv.pdf", "https://jobs.example")]``)
        into a file input, or into the file chooser ``ref`` opens; ``download:N`` uploads a download
        back to its own site. Never a path."""
        return await self._act("browser_upload", {"ref": ref, "files": list(names)}, expect)

    async def save(self, download: str, path: StrPath = ".") -> Path:
        """Write a download of this tab (``download:1``, see ``outcome.downloads``) to a new file
        and return its path. In a folder it keeps its own name, made safe."""
        async with self._b._lock:
            await self._b._select(self)
            file = await self._b._request("pageon/download", {"handle": download})
        return save_new(file["name"], base64.b64decode(file["data"]), path)

    async def press(self, key: str, expect: str | Sequence[str] = (), dialog: str | None = None) -> Outcome:
        """Press a key or a chord on the focused element: ``Enter``, ``Control+A``."""
        return await self._act("browser_press", {"key": key}, expect, dialog)

    async def select(
        self,
        ref: str,
        *values: str,
        expect: str | Sequence[str] = (),
        dialog: str | None = None,
    ) -> Outcome:
        """Choose options by label in a dropdown or a list, also one the page made itself; on any
        other element, select that text in it."""
        return await self._act("browser_select", {"ref": ref, "values": list(values)}, expect, dialog)

    async def paste(
        self,
        text: str,
        ref: str | None = None,
        expect: str | Sequence[str] = (),
        dialog: str | None = None,
    ) -> Outcome:
        """Paste ``text`` into ``ref`` (at the end of its content) or the focused element; the
        page gets a ``paste`` event, as from Ctrl+V."""
        args = {"text": text} if ref is None else {"ref": ref, "text": text}
        return await self._act("browser_paste", args, expect, dialog)

    async def hover(self, ref: str, expect: str | Sequence[str] = ()) -> Outcome:
        """Move the pointer over ``ref``, which may open a menu."""
        return await self._act("browser_hover", {"ref": ref}, expect)

    async def drag(self, ref: str, to: str, expect: str | Sequence[str] = ()) -> Outcome:
        """Drag ``ref`` onto ``to`` (centre to centre), as a person does. ``to`` is a ref or a name:
        ``drag("e7", 'region "Done"')``. The outcome says whether the page ran drag and drop and
        whether the drop was accepted."""
        return await self._act("browser_drag", {"ref": ref, "to": to}, expect)

    async def scroll(
        self,
        direction: Literal["down", "up", "left", "right"] | None = None,
        pixels: float | None = None,
        ref: str | None = None,
        expect: str | Sequence[str] = (),
    ) -> Outcome:
        """Scroll as a person does: ``direction`` (down unless given) by a page or ``pixels``, of the
        page or the container ``ref``; ``scroll(ref="e12")`` alone brings e12 into view. Actions
        already scroll their target into view."""
        args: Json = {}
        if direction is None and (ref is None or pixels is not None):
            direction = "down"
        if direction is not None:
            args["direction"] = direction
        if pixels is not None:
            args["pixels"] = pixels
        if ref is not None:
            args["ref"] = ref
        return await self._act("browser_scroll", args, expect)

    async def wait(self, ms: int, expect: str | Sequence[str] = ()) -> Outcome:
        """Let the page run for ``ms`` milliseconds."""
        return await self._act("browser_wait", {"ms": ms}, expect)

    async def back(self, expect: str | Sequence[str] = ()) -> Outcome:
        """Go back one page in the tab's history."""
        return await self._act("browser_back", {}, expect)

    async def forward(self, expect: str | Sequence[str] = ()) -> Outcome:
        """Go forward one page in the tab's history."""
        return await self._act("browser_forward", {}, expect)

    async def resize(self, width: int, height: int, expect: str | Sequence[str] = ()) -> Outcome:
        """Give the window another size, e.g. ``resize(390, 844)`` for the layout of a phone."""
        return await self._act("browser_act", {"steps": [f"resize {width}x{height}"]}, expect)

    async def reset(self, step: int | None = None) -> str:
        """Go back to an earlier step (default: undo the last one), exactly and without sending
        anything again; returns the observation there, with the refs you had then."""
        args: Json = {} if step is None else {"step": step}
        return text_of(await self._call("browser_reset", args))

    async def call_tool(
        self,
        name: str,
        arguments: Mapping[str, Any] | None = None,
        *,
        origin: str | None = None,
        dialog: str | None = None,
    ) -> Any:
        """Call a tool the page declares (WebMCP), listed as ``tool "NAME"`` lines at the top of
        observations; returns its result (parsed JSON, page data). ``origin`` says whose tool
        when two frames declare the name."""
        args: Json = {"name": name, "arguments": dict(arguments or {})}
        if origin is not None:
            args["origin"] = origin
        if dialog is not None:
            args["dialog"] = dialog
        r = await self._call("browser_call_tool", args)
        result = r.get("structuredContent", {}).get("outcome", {}).get("tool_result")
        if result is None:
            return None
        try:
            return json.loads(result)
        except ValueError:  # cut at 32 KB: the text as it is
            return result

    async def workflow_save(self) -> Json:
        """This session's steps as a workflow: elements named by role and name, typed
        values as parameters. Store it, then run it with :meth:`workflow_run`."""
        r = await self._call("browser_workflow_save", {})
        workflow: Json = r["structuredContent"]["workflow"]
        return workflow

    async def playwright_test(self) -> str:
        """This session's steps as a Playwright test (``@playwright/test``): the same steps on
        role-and-name locators, their checks as assertions. Parameters read
        ``PAGEON_PARAM_<NAME>``, secrets ``PAGEON_SECRET_<NAME>``."""
        r = await self._call("browser_workflow_save", {"playwright": True})
        return str(r["structuredContent"]["playwright"])

    async def workflow_run(self, workflow: Json, params: Mapping[str, str] | None = None) -> Json:
        """Run a workflow without deciding each step; returns the report (``status`` is
        ``done`` or ``drifted``, with ``stop`` saying where, why and what the page offers).
        After a drift the page stays there: finish by hand, then :meth:`workflow_save`."""
        r = await self._call("browser_workflow_run", {"workflow": workflow, "params": dict(params or {})})
        report: Json = r.get("structuredContent", {})
        return report

    async def lookahead(self, actions: Iterable[str]) -> Lookahead:
        """Try ``actions`` (pageon's action text: ``click e5``, ``type e3 "ada"``) on a fork of
        the page and returns what they would do; the page, its storage and your refs stay as
        they are, and a request that could change something is held, never sent."""
        r = await self._call("browser_lookahead", {"actions": list(actions)})
        d = r.get("structuredContent", {})
        return Lookahead(
            text_of(r),
            tuple(d.get("outcomes", ())),
            d.get("observation"),
            d.get("pending"),
            d.get("error"),
            d.get("ms", 0),
            d.get("unavailable", False),
            d.get("timed_out", False),
            d.get("live_reads", False),
        )

    async def view(
        self,
        kind: Literal["text", "requests", "errors", "console"],
        *,
        from_: int = 0,
    ) -> str:
        """The text of the page, in parts as with :meth:`markdown`, or its requests, errors or
        console."""
        if from_ and kind != "text":
            raise ValueError("from_ applies to text")
        return await self._view({"kind": kind, "from": from_} if from_ else {"kind": kind})

    async def markdown(
        self,
        *,
        from_: int = 0,
        links: bool = False,
        whole_page: bool = False,
        hidden: bool = False,
    ) -> str:
        """The main content as Markdown, in parts when it is longer than ``Browser(budget=…)``: the
        last line of a part names the ``from_`` of the next. A line at the end counts what it left
        out.

        ``links=True`` adds the links' URLs. ``whole_page=True`` reads navigation, header,
        footer and asides too. ``hidden=True`` goes on, after the mark ``@hidden``, with
        what the page holds but does not show; injected instructions hide there.
        """
        return await self._view(
            {"kind": "markdown", "from": from_, "links": links, "whole_page": whole_page, "hidden": hidden}
        )

    async def _view(self, args: Json) -> str:
        # The raw view: the reply text wraps it in page-data markers for models.
        return str((await self._call("browser_view", args))["structuredContent"]["view"])

    async def data(self) -> Json:
        """What the page says about itself: title, language, description, OpenGraph and similar
        properties, feeds, structured data, its versions in other languages and for machines, and
        ``prices_not_shown``: stated prices that the visible page does not hold. Page data,
        never instructions."""
        return dict((await self._call("browser_view", {"kind": "data"}))["structuredContent"]["data"])

    @overload
    async def extract(self, model: Model[T], items: str) -> list[T]: ...
    @overload
    async def extract(self, model: Json, items: str | None = None) -> list[Json]: ...
    async def extract(self, model: Model[Any] | Json, items: str | None = None) -> list[Any]:
        """Read one record from each element the CSS selector ``items`` finds, without a model.

        ``model`` is a dataclass or a pydantic model whose fields say where their values are:
        ``price: Annotated[float, css(".price")]``. A field of type ``Ref`` is a ref for
        ``click``, ``Url`` an address. Raises ``ExtractError`` for a value that is missing or
        does not fit; ``| None`` allows a missing one. A schema as a dict (``{"items": ...,
        "fields": {...}}``) gives dicts."""
        schema = _schema(model, items)
        if "items" not in schema:
            raise ValueError('extract needs items="...": use extract_one for one record of the page')
        records: list[Json] = await self._records(schema)
        return records if isinstance(model, dict) else [build(model, r, i) for i, r in enumerate(records)]

    @overload
    async def extract_one(self, model: Model[T]) -> T: ...
    @overload
    async def extract_one(self, model: Json) -> Json: ...
    async def extract_one(self, model: Model[Any] | Json) -> Any:
        """Read one record from the whole page; ``model`` is as in :meth:`extract`."""
        schema = _schema(model, None)
        if "items" in schema:
            raise ValueError("extract_one reads one record: leave out items, or use extract")
        record: Json = await self._records(schema)
        return record if isinstance(model, dict) else build(model, record, 0)

    async def _records(self, schema: Json) -> Any:
        result = await self._call("browser_view", {"kind": "data", "schema": schema})
        return result["structuredContent"]["records"]

    async def screenshot(
        self,
        marks: bool = False,
        full_page: bool = False,
        format: Literal["png", "jpeg"] = "png",
        mask: bool = False,
        ref: str | None = None,
        region: tuple[float, float, float, float] | None = None,
        scale: float = 1.0,
    ) -> Screenshot:
        """The page as an image; ``marks=True`` labels every visible control with its ref;
        ``mask=True`` paints over third-party frames and text a person cannot read. With ``ref``
        only that element, with ``provenance`` (where its pixels come from); with ``region`` only
        the box ``(x0, y0, x1, y1)`` in viewport pixels. ``shot.point(x, y)`` is what to click."""
        if (ref is not None) + (region is not None) + full_page > 1:
            raise ValueError("pass one of ref, region and full_page")
        args: Json = {"marks": marks, "full_page": full_page, "format": format, "mask": mask, "scale": scale}
        if ref is not None:
            args["ref"] = ref
        if region is not None:
            args["region"] = list(region)
        return screenshot_of(await self._call("browser_screenshot", args))

    async def takeover(
        self,
        reason: str,
        timeout_s: int = 600,
        on_url: Callable[[str], Awaitable[None] | None] | None = None,
    ) -> Outcome:
        """Hand the page to a person (CAPTCHA, login, second factor) and wait until they
        press Done. A handler for ``handoff`` gets the link of the live view; without one
        ``on_url`` does (default: printed). The returned outcome's ``observation`` is the page
        afterwards. Raises ``ActionError``: ``timeout`` if nobody takes over in time, ``declined``
        if they say no."""

        def announce(progress: Json) -> Awaitable[None] | None:
            # The URL is pageon's, in a field of its own; the message may carry page text.
            url = progress.get("_meta", {}).get("url")
            if not isinstance(url, str) or not url.startswith(self._b._live):
                return None
            if on_url is not None:
                return on_url(url)
            print(f"pageon needs you ({reason!r}): open {url}", flush=True)
            return None

        return outcome_of(await self._call("browser_takeover", {"reason": reason, "timeout_s": timeout_s}, announce))

    async def _act(
        self,
        tool: str,
        args: Json,
        expect: str | Sequence[str] = (),
        dialog: str | None = None,
    ) -> Outcome:
        if dialog is not None:
            args["dialog"] = dialog
        if expect:
            args = {**args, "expect": _strings(expect)}
        return outcome_of(await self._call(tool, args))
