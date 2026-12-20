"""The agent loop's model side: one prompt for every format, action parsing, the model call."""

from __future__ import annotations

import re
import time
from dataclasses import dataclass, field

SYSTEM = """You control a web browser to complete a task. Each turn you see the page as text.
Return exactly one action. You will see a fresh observation after it.

  click ID
  fill ID "text"
  select ID "option"
  press ID Enter
  scroll down
  done

Replace ID with an element identifier shown in the observation. Never guess an ID.
If no target is available, scroll to find it or stop with done. Say done when finished."""

VERBS = ("click", "fill", "select", "press", "scroll", "done")


@dataclass
class Action:
    verb: str
    ident: str = ""
    arg: str = ""


@dataclass
class Usage:
    prompt_tokens: int = 0
    cached_tokens: int = 0
    completion_tokens: int = 0
    latency_ms: int = 0
    extra: dict = field(default_factory=dict)


class InvalidAction(Exception):
    pass


def _ident(tok: str) -> str:
    return tok.strip().strip("\"'`").replace("[ref=", "").strip("[]@*:,.")


def _quoted(rest: str) -> str | None:
    m = re.search(r'"((?:[^"\\]|\\.)*)"', rest)
    return m.group(1).replace('\\"', '"') if m else None


def _parse_line(line: str) -> Action | None:
    words = line.strip().strip("`").strip().split()
    if not words or words[0].lower().rstrip(":") not in VERBS:
        return None
    verb = words[0].lower().rstrip(":")
    rest = words[1:]
    if rest and rest[0].upper() == "ID":  # the model echoed the placeholder word
        rest = rest[1:]
    if verb == "done":
        return Action("done")
    if verb == "scroll":
        return Action("scroll", arg="up" if rest and rest[0].lower().startswith("up") else "down")
    if not rest:
        return None
    ident = _ident(rest[0])
    if not ident:
        return None
    tail = " ".join(rest[1:])
    if verb in ("fill", "select"):
        arg = _quoted(tail)
        if arg is None:
            return None
        return Action(verb, ident, arg)
    if verb == "press":
        return Action(verb, ident, rest[1].strip('"') if len(rest) > 1 else "Enter")
    return Action(verb, ident)


def parse(reply: str, *, spatial: bool = False) -> Action:
    """Consume only the first action. Later lines refer to the same observation."""
    for line in reply.splitlines():
        fields = line.strip().strip("`").split()
        if fields and fields[0] == "plot":
            if not spatial or len(fields) != 3 or not all(re.fullmatch(r"-?[0-9]{1,6}", v) for v in fields[1:]):
                raise InvalidAction("Use plot X Y with two displayed integer tick values.")
            return Action("plot", " ".join(fields[1:]))
        if fields and fields[0] in ("point", "drag"):
            count = 3 if fields[0] == "point" else 5
            if (
                not spatial
                or len(fields) != count
                or not all(re.fullmatch(r"[0-9]{1,6}", v) for v in fields[1:])
                or fields[1:3] == fields[3:]
            ):
                raise InvalidAction("Use the available actions and distinct displayed centers.")
            return Action(fields[0], " ".join(fields[1:3]), " ".join(fields[3:]))
        if action := _parse_line(line):
            return action
    raise InvalidAction("Use one supported action with a visible ID, scroll, or done.")


def _q(s: str | None) -> str:
    return '"' + (s or "").replace("\\", "\\\\").replace('"', '\\"') + '"'


def to_browsergym(action: Action, bid: str | tuple[float, float] | None) -> str:
    """BrowserGym high-level action string: bid actions, or coordinate actions when the
    target has no bid (``bid`` is then the element's viewport centre)."""
    q = _q
    if isinstance(bid, tuple):
        x, y = round(bid[0], 1), round(bid[1], 1)
        match action.verb:
            case "click":
                return f"mouse_click({x}, {y})"
            case "fill":
                return f"mouse_click({x}, {y})\nkeyboard_press('ControlOrMeta+a')\nkeyboard_type({q(action.arg)})"
            case "press":
                return f"mouse_click({x}, {y})\nkeyboard_press({q(action.arg)})"
        return "noop()"
    match action.verb:
        case "click":
            return f"click({q(bid)})"
        case "fill":
            return f"fill({q(bid)}, {q(action.arg)})"
        case "select":
            return f"select_option({q(bid)}, {q(action.arg)})"
        case "press":
            return f"press({q(bid)}, {q(action.arg)})"
        case "scroll":
            return f"scroll(0, {300 if action.arg == 'down' else -300})"
    return "noop()"


class Model:
    """An OpenAI-compatible chat endpoint (mrun by default)."""

    def __init__(self, endpoint: str, model: str, seed: int) -> None:
        from openai import OpenAI

        self.client = OpenAI(base_url=endpoint, api_key="local")
        self.model = model
        self.seed = seed

    def model_hash(self) -> str:
        try:
            m = self.client.models.retrieve(self.model)
            return str(getattr(m, "id", self.model)) + ":" + str(getattr(m, "created", ""))
        except Exception:
            return self.model

    def act(self, messages: list[dict]) -> tuple[str, Usage]:
        t0 = time.monotonic()
        r = self.client.chat.completions.create(
            model=self.model,
            messages=messages,
            temperature=0,
            seed=self.seed,
            max_tokens=400,
            extra_body={"chat_template_kwargs": {"enable_thinking": False}},
        )
        u = r.usage
        details = getattr(u, "prompt_tokens_details", None)
        cached = getattr(details, "cached_tokens", 0) if details else 0
        usage = Usage(
            prompt_tokens=getattr(u, "prompt_tokens", 0) or 0,
            cached_tokens=cached or 0,
            completion_tokens=getattr(u, "completion_tokens", 0) or 0,
            latency_ms=int((time.monotonic() - t0) * 1000),
        )
        return r.choices[0].message.content or "", usage
