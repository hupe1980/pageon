"""Handlers of your own for what happens in a session: ``Browser(on={"handoff": ask_somebody})``."""

from __future__ import annotations

import base64
import json
from collections.abc import Awaitable, Callable, Iterable, Mapping
from dataclasses import dataclass, field
from typing import Any, Literal, NotRequired, TypeAlias, TypedDict, cast

Json: TypeAlias = dict[str, Any]


@dataclass(frozen=True)
class Request:
    """A request that is about to leave: without cookies, and with handles in place of secrets."""

    url: str
    method: str
    type: str
    """What for: ``document``, ``frame``, ``script``, ``image``, ``fetch``, …"""
    site: str
    """The site of the page that asks."""


@dataclass(frozen=True)
class Response:
    """An answer: what a handler gets, and what it may give in place of one."""

    body: bytes = b""
    status: int = 200
    headers: Mapping[str, str] = field(default_factory=dict)


@dataclass(frozen=True)
class Page:
    """A document that was opened. ``title`` and ``text`` are the page's words."""

    url: str
    title: str
    text: str


@dataclass(frozen=True)
class Action:
    """What the agent is about to do."""

    kind: str
    """``click``, ``type``, …"""
    text: str
    """All of it (``click e5``), with handles in place of secrets."""
    url: str
    target: str | None
    """The line of the element, in the page's words."""


@dataclass(frozen=True)
class SecretRequest:
    """``secret://app/NAME`` is about to be typed into a page of ``origin``."""

    name: str
    origin: str


@dataclass(frozen=True)
class Approval:
    """Something needs a yes: a write that is held, or an action whose handler gave ``{"ask": True}``."""

    question: str
    """For a person: pageon's words, with those of the page quoted."""
    url: str
    method: str | None = None
    """Of a write; ``None`` for an action."""
    fields: list[tuple[str, str]] = field(default_factory=list)
    """What a write sends, with handles in place of secrets."""
    labels: list[str] = field(default_factory=list)
    action: Action | None = None


@dataclass(frozen=True)
class Handoff:
    """The agent needs a person. Whoever opens ``link`` sees the page and can use it."""

    reason: str
    """In the agent's words, which may carry the page's."""
    challenges: list[str]
    """The makers of the captchas on the page."""
    url: str
    link: str


Event: TypeAlias = Literal["request", "response", "page", "action", "secret", "approve", "handoff"]
Handler: TypeAlias = Callable[..., Any]


class Filtered(TypedDict):
    """A handler that is asked about some of its event only."""

    handler: Handler
    urls: NotRequired[Iterable[str]]
    """Address patterns: ``https://*.example/*``."""
    types: NotRequired[Iterable[str]]
    """What a request is for: ``image``, ``fetch``, …"""
    content_types: NotRequired[Iterable[str]]
    """Of an answer: ``text/html``, ``image/*``."""
    actions: NotRequired[Iterable[str]]
    """``click``, ``type``, …"""


On: TypeAlias = Mapping[Event, "Handler | Filtered | Iterable[Handler | Filtered]"]

_FILTERS = {"urls": "urls", "types": "types", "content_types": "contentTypes", "actions": "actions"}


def _approval(i: Json) -> Approval:
    action = i.get("action")
    fields = [(name, value) for name, value in (i.get("sends") or {}).get("fields", [])]
    return Approval(
        question=i["question"],
        url=i["url"],
        method=i.get("method"),
        fields=fields,
        labels=i.get("labels", []),
        action=action and Action(**action),
    )


_INPUTS: dict[str, Callable[[Json], Any]] = {
    "request": lambda i: Request(**i),
    "response": lambda i: Request(**i),
    "page": lambda i: Page(**i),
    "action": lambda i: Action(**i),
    "secret": lambda i: SecretRequest(**i),
    "approve": _approval,
    "handoff": lambda i: Handoff(**i),
}


class Handlers:
    """The handlers of one browser, in the order in which pageon numbers them."""

    def __init__(self, on: On | None) -> None:
        self._all: list[tuple[str, Handler]] = []
        self._told: list[Json] = []
        self.asking: set[Any] = set()
        """The threads or tasks that run a handler now."""
        for event, given in (on or {}).items():
            if event not in _INPUTS:
                raise ValueError(f"no event {event!r}: there are {', '.join(_INPUTS)}")
            several = given if isinstance(given, Iterable) and not isinstance(given, Mapping) else [given]
            for one in several:
                rest: Json = dict(cast("Json", one)) if isinstance(one, Mapping) else {"handler": one}
                handler = rest.pop("handler", None)
                if not callable(handler):
                    raise TypeError(f"on[{event!r}]: give a function, or a dict with one as 'handler'")
                if unknown := rest.keys() - _FILTERS.keys():
                    raise TypeError(f"on[{event!r}]: no filter {min(unknown)!r}: there are {', '.join(_FILTERS)}")
                words = {_FILTERS[k]: [v] if isinstance(v, str) else list(v) for k, v in rest.items()}
                self._all.append((event, handler))
                self._told.append({"event": event, "filter": words})

    def arguments(self) -> list[str]:
        """What the browser is started with."""
        return [f"--handlers={json.dumps(self._told)}"] if self._told else []

    def call(self, params: Json) -> Awaitable[Any] | Any:
        """Calls the handler that pageon asks."""
        event, handler = self._all[params["handler"]]
        given = _INPUTS[event](params["input"])
        if event != "response":
            return handler(given)
        r = params["response"]
        return handler(given, Response(base64.b64decode(r["body"]), r["status"], _joined(r["headers"])))


def _joined(headers: list[tuple[str, str]]) -> dict[str, str]:
    """Headers by name; those that are there several times are one, as HTTP joins them."""
    out: dict[str, str] = {}
    for name, text in headers:
        out[name] = f"{out[name]}, {text}" if name in out else text
    return out


def answered(value: Any) -> Json:
    """What a handler returned, as pageon reads it."""
    if isinstance(value, Response):
        headers = [[name.lower(), text] for name, text in value.headers.items()]
        body = base64.b64encode(value.body).decode()
        return {"response": {"status": value.status, "headers": headers, "body": body}}
    return {"value": value}
