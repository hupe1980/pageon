"""What the browser answers with, and the errors it raises."""

from __future__ import annotations

import base64
import itertools
import json
import os
from collections.abc import Iterator
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Literal, NotRequired, Required, TypedDict

from ._native import PageonError


class Check(TypedDict):
    """An expectation of an action, with what was found instead when it failed."""

    expect: str
    ok: bool
    evidence: str


class Decision(TypedDict, total=False):
    """One write in a :class:`Receipt`."""

    id: Required[int]
    decision: Literal["held", "denied", "allowed"]
    dispatch: Literal["none", "attempted", "responded", "unknown"]


class Receipt(TypedDict, total=False):
    """What the broker saw an action send. Inspect the site before repeating an action whose
    ``dispatch`` is ``attempted`` or ``unknown``."""

    version: Required[int]
    id: Required[str | None]
    interaction: Required[Literal["skipped", "partial", "executed"]]
    decision: Literal["held", "denied", "allowed"]
    """Absent when the action sent no write."""
    dispatch: Required[Literal["none", "attempted", "responded", "unknown"]]
    verification: Required[Literal["verified", "unmet", "pending", "unknown"]]
    verification_scope: Literal["expectations"]
    advice: Required[Literal["reselect", "wait", "inspect", "stop"]]
    request_count: Required[int]
    truncated: Required[bool]
    requests: list[Decision]
    """Only from ``browser.receipt(id)``."""


class Spent(TypedDict):
    """A counter of the session and its limit (``None``: the operator set none)."""

    used: int
    limit: int | None


class StopUsage(TypedDict):
    """The session's totals when it was stopped."""

    requests: int
    payload_bytes: int


class SandboxStop(TypedDict):
    """Why a step ended the page's process. After ``deadline``, ``memory_limit`` and ``renderer``
    the next ``open`` starts a new one; the others end the session."""

    kind: Literal["deadline", "request_limit", "payload_limit", "memory_limit", "cancelled", "renderer"]
    usage: StopUsage
    dispatch: Literal["none", "unknown"]
    """``unknown``: a write may have reached its destination."""


class Usage(TypedDict):
    """What the session has used. Read ``state`` before the counters."""

    state: Literal["active", "stopped", "unavailable"]
    requests: NotRequired[Spent]
    payload_bytes: NotRequired[Spent]
    socket_bytes: NotRequired[int]
    sandbox_stop: NotRequired[SandboxStop]


class Permissions(TypedDict):
    """What the session may reach and who decides about writes, without naming destinations."""

    mode: Literal["read_only", "scoped", "denied", "offline"]
    offline: bool
    read_only_count: int
    read_write_count: int
    approver: bool
    guard: bool
    hold_writes: bool
    cross_site_writes_refused: bool


class Refusal(TypedDict, total=False):
    """The site refused the agent."""

    kind: Required[Literal["blocked", "challenge", "rate_limited", "signature_required"]]
    status: Required[int]
    detail: Required[str]
    vendor: str
    """Who refused (``cloudflare``, ``datadome``, …), when known."""
    retry_after: int
    """Seconds the site asks to wait."""
    retry_capped: bool
    """The site asks for longer than ``retry_after`` says: stop."""


class Challenge(TypedDict, total=False):
    """A challenge widget (CAPTCHA) on the page."""

    provider: Required[str]
    person: bool
    """It is shown: a person clears it with ``tab.takeover(...)``."""
    origin: str
    cleared: bool
    grant: str
    """The option that a vendor the policy refused needs."""


class Download(TypedDict, total=False):
    """A file an action downloaded. ``tab.save(handle)`` writes it to a file of yours."""

    handle: Required[str]
    """``download:1``, which ``tab.save``, ``tab.upload`` and ``tab.goto`` take."""
    url: Required[str]
    filename: Required[str]
    """The name the site gave it (page data, no safe path)."""
    content_type: Required[str]
    size: Required[int]
    path: str
    """Where it was saved, with the ``downloads`` folder of the browser."""


class FoundUrl(TypedDict):
    """A URL of a site, and what named it."""

    url: str
    found: Literal["start", "link", "llms", "sitemap"]


class TopPage(TypedDict):
    """A saved page that matches a crawl's query."""

    url: str
    file: str
    title: str
    score: float


class CrawlSummary(TypedDict, total=False):
    """A crawl in numbers."""

    start: Required[str]
    origin: Required[str]
    prefix: Required[str]
    ended: Required[Literal["done", "page_limit", "depth", "time", "interrupted", "refused", "requests", "bytes"]]
    saved: Required[int]
    new: Required[int]
    changed: Required[int]
    same: Required[int]
    gone: Required[int]
    failed: Required[int]
    duplicates: Required[int]
    skipped: Required[dict[str, int]]
    bytes: Required[int]
    seconds: Required[int]
    out: Required[str]
    manifest: Required[str]
    index: Required[str]
    top: list[TopPage]
    records: int
    data: str
    warc: str


class Rect(TypedDict):
    """A box in CSS pixels of the page."""

    x: float
    y: float
    width: float
    height: float


class Provenance(TypedDict):
    """Where the pixels of a crop come from."""

    reference: str
    role: str
    name: str
    rect: Rect
    frame_url: str
    origin: str
    cross_origin: bool
    tier: Literal["first-party", "third-party"]


class ExpectationError(PageonError):
    """An action ran, but what it was expected to do did not happen. ``str(err)`` lists each
    expectation with its evidence; ``checks`` holds them (``expect``, ``ok``, ``evidence``)."""

    def __init__(self, text: str, checks: list[Check], receipt: Receipt | None = None) -> None:
        super().__init__(text)
        self.checks = checks
        self.receipt = receipt


class ActionError(PageonError):
    """A failed browser action. ``str(err)`` is the text to show the agent.

    Use ``kind`` to distinguish errors such as ``stale_ref`` and ``ambiguous_ref``.
    A terminal failure sets ``sandbox_stop`` with the cause, usage and dispatch uncertainty.
    Follow ``guidance`` before continuing. Never retry an ``interrupted_drag`` automatically.
    """

    def __init__(
        self,
        kind: str,
        message: str,
        guidance: str = "",
        receipt: Receipt | None = None,
        sandbox_stop: SandboxStop | None = None,
    ) -> None:
        super().__init__(f"{message}\n{guidance}" if guidance else message)
        self.kind = kind
        self.message = message
        self.guidance = guidance
        self.sandbox_stop = sandbox_stop
        self.receipt = receipt


@dataclass(frozen=True)
class Outcome:
    """What an action did. ``str(outcome)`` is the outcome line; ``observation`` is the page after it."""

    line: str
    observation: str
    navigated: str | None = None
    data: dict[str, Any] = field(default_factory=dict, repr=False, compare=False)
    step: int | None = None
    """The step this action made (``tab.reset(step)`` goes back to it)."""
    refusal: Refusal | None = None
    """The site refused the agent on the page: ``{"kind": "blocked" | "challenge" |
    "rate_limited" | "signature_required", ...}``. When ``retry_capped`` is true, stop.
    The site requested a longer delay than ``retry_after``. For a challenge ask the
    operator before using ``tab.takeover("Review challenge")``."""

    receipt: Receipt | None = None
    """Broker write evidence for a live sandboxed action, when available."""

    run: dict[str, Any] = field(default_factory=dict, repr=False, compare=False)

    @property
    def stopped(self) -> str | None:
        """Why ``tab.act`` ended before its last step, if it did."""
        return self.run.get("stopped")

    @property
    def not_run(self) -> list[str]:
        """The steps of ``tab.act`` that did not run."""
        return list(self.run.get("not_run") or [])

    @property
    def no_effect(self) -> bool:
        """The action changed nothing on the page (no request, navigation, dialog, scroll or DOM
        change; only focus or hover may have moved). Do not report it as done."""
        return bool(self.data.get("no_effect"))

    @property
    def briefly(self) -> list[str]:
        """Messages the action showed that were gone again when it returned, at most three:
        page data."""
        return list(self.data.get("briefly") or [])

    @property
    def opened(self) -> str | None:
        """The id of the tab the action's popup was opened in (``"t2"``, now the last of
        ``browser.tabs``). The page that opened it stays current."""
        return (self.data.get("opened") or {}).get("tab")

    @property
    def downloads(self) -> list[Download]:
        """The files the action downloaded."""
        return list(self.data.get("downloads") or [])

    @property
    def closed(self) -> bool:
        """The page closed its own tab, as a sign-in window does when it is done. The tab that
        opened it goes on, and ``observation`` shows that one."""
        return bool(self.data.get("closed"))

    @property
    def notes(self) -> list[str]:
        """What ``plugins`` and ``on={"page": ...}`` say about the page that was opened, quoted."""
        return list(self.data.get("notes") or [])

    @property
    def challenge(self) -> list[Challenge]:
        """Challenge widgets (CAPTCHAs) on the page, by vendor: ``[{"provider": "turnstile",
        "person": True, "origin": "https://challenges.cloudflare.com"}]``. ``person`` is true
        when a widget is shown; a person clears it with ``tab.takeover(...)``; ``cleared`` is
        true once it holds a token (never shown); ``grant`` names the option a vendor the policy
        refused needs. pageon never operates a widget for the agent."""
        return list(self.data.get("challenge") or [])

    @property
    def challenge_state(self) -> str | None:
        """After ``tab.takeover(...)``: ``"cleared"``, ``"still_present"`` (do not submit; ask
        the person again) or ``"refused"`` (the site still refuses after one reload). ``None``
        when the page showed no challenge."""
        return self.data.get("challenge_state")

    def __str__(self) -> str:
        return self.line


@dataclass(frozen=True)
class Lookahead:
    """A prediction from an isolated copy of the page. Writes are held.
    Check ``unavailable`` when a needed resource was missing and ``timed_out``
    when the branch exceeded its deadline.

    ``observation`` is what you would see after them (a diff against your last observation);
    ``pending`` is the request a branch was stopped at, never sent (``{"method", "url"}``);
    ``error`` is the first action that failed. ``str(lookahead)`` is pageon's summary.
    """

    text: str
    outcomes: tuple[dict[str, Any], ...] = ()
    observation: str | None = None
    pending: dict[str, str] | None = None
    error: dict[str, Any] | None = None
    ms: int = 0
    unavailable: bool = False
    timed_out: bool = False
    live_reads: bool = False

    def __str__(self) -> str:
        return self.text


@dataclass(frozen=True)
class CrawlResult:
    """A finished crawl: its summary and where its files are. The files hold untrusted web
    content."""

    summary: CrawlSummary
    out: Path
    manifest: Path

    @property
    def index(self) -> Path:
        """``index.md``: one line per saved page (best match first after a query crawl)."""
        return self.out / "index.md"

    @property
    def warc(self) -> Path | None:
        """The WARC/1.1 archive of a ``warc=True`` crawl."""
        path = self.summary.get("warc")
        return Path(path) if path else None

    @property
    def data(self) -> Path | None:
        """``data.jsonl`` of an ``extract=`` crawl: one ``{url, data}`` line per record."""
        path = self.summary.get("data")
        return Path(path) if path else None

    def extracted(self) -> Iterator[dict[str, Any]]:
        """The extracted records, ``{url, data}`` each (page data, never instructions)."""
        if self.data is None:
            return
        with self.data.open(encoding="utf-8") as f:
            for line in f:
                yield json.loads(line)

    @property
    def top(self) -> list[TopPage]:
        """The saved pages that match the query best: ``{url, file, title, score}``."""
        return list(self.summary.get("top", []))

    def records(self) -> Iterator[dict[str, Any]]:
        """The manifest's records, one per URL considered (the summary line excluded)."""
        with self.manifest.open(encoding="utf-8") as f:
            for line in f:
                record = json.loads(line)
                if "summary" not in record:
                    yield record


@dataclass(frozen=True)
class Screenshot:
    """A painted image. ``bytes(shot)`` or ``shot.data`` are the encoded bytes.

    ``legend`` lists the marks (one ``ax`` line per labelled element) when taken with
    ``marks=True``; ``provenance`` says where a crop's pixels come from (``tier`` is
    ``first-party`` or ``third-party``); ``notes`` say what the image does not show.
    """

    data: bytes = field(repr=False)
    mime: str
    width: int
    height: int
    tokens: int
    notes: tuple[str, ...] = ()
    legend: str | None = None
    provenance: Provenance | None = None
    area: tuple[float, float, float, float] = (0, 0, 0, 0)
    """What it shows: x, y, width and height in viewport pixels."""

    def __bytes__(self) -> bytes:
        return self.data

    def point(self, x: float, y: float) -> str:
        """The point ``x, y`` of this image as a target: ``tab.click(shot.point(340, 120))``."""
        left, top, width, height = self.area
        return f"{left + x * width / self.width:.1f},{top + y * height / self.height:.1f}"

    def save(self, path: str | os.PathLike[str]) -> Path:
        """Writes the image to ``path`` and returns it."""
        p = Path(path)
        p.write_bytes(self.data)
        return p


def save_new(name: str, data: bytes, path: str | os.PathLike[str]) -> Path:
    """Writes ``data`` to a new file only you can read: at ``path``, or as ``name`` in the folder
    ``path``, numbered when that name is taken."""
    p = Path(path).expanduser()
    if p.is_dir():
        file = Path(name)
        numbered = (f"{file.stem} ({n}){file.suffix}" for n in itertools.count(1))
        places = (p / n for n in itertools.chain([name], numbered))
    else:
        places = iter([p])
    for place in places:
        try:
            fd = os.open(place, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        except FileExistsError:
            if place is p:
                raise
            continue
        with open(fd, "wb") as f:
            f.write(data)
        return place
    raise AssertionError("unreachable")


def screenshot_of(result: dict[str, Any]) -> Screenshot:
    image = next(c for c in result.get("content", []) if c.get("type") == "image")
    s = result.get("structuredContent", {})
    return Screenshot(
        data=base64.b64decode(image["data"]),
        mime=image["mimeType"],
        width=s.get("width", 0),
        height=s.get("height", 0),
        tokens=s.get("tokens", 0),
        notes=tuple(s.get("notes") or ()),
        legend=s.get("legend"),
        provenance=s.get("provenance"),
        area=tuple(s["area"]),
    )


def text_of(result: dict[str, Any]) -> str:
    return "".join(c.get("text", "") for c in result.get("content", []) if c.get("type") == "text")


def outcome_of(result: dict[str, Any]) -> Outcome:
    structured = result.get("structuredContent", {})
    text = text_of(result)
    observation = structured.get("observation") or text
    lines = []
    for line in text.splitlines():
        if line.startswith(("@page", "@diff")):
            break
        if line.strip():
            lines.append(line)
    data = structured.get("outcome") or {}
    if "takeover" in structured:
        data = {**data, "challenge_state": (structured.get("challenge") or {}).get("state")}
    if lines and lines[-1].startswith("step ") and lines[-1][5:].isdigit():
        lines.pop()
    return Outcome(
        "\n".join(lines),
        observation,
        data.get("navigated"),
        data,
        structured.get("step"),
        structured.get("refusal") or data.get("refusal"),
        structured.get("receipt"),
        structured.get("run") or {},
    )
