"""pageon as a Webstone Web Fetch provider. Runs inside the pinned harness's environment
(``uv run --project <harness>``): it registers the provider type ``pageon_fetch`` and hands
the rest of the command line to the harness's own runner, so scoring and evidence are the
harness's, unchanged.

The provider runs ``pageon fetch URL --dump markdown`` with pageon's defaults (agent
profile) and returns the Markdown as cleaned content.
"""

from __future__ import annotations

import json
import os
import re
import signal
import subprocess
import time
from pathlib import Path

from harness.web_fetch.models import ProviderResult
from harness.web_fetch.native_routes import NativeRoute
from harness.web_fetch.providers.base import PROVIDERS, Provider

TYPE = "pageon_fetch"

#: pageon's failing exit codes (cli.md) by the harness's stable error types. Exit 4 (an error
#: status) still prints the page, which is scored like any other.
EXIT_ERRORS = {3: "navigation_error", 6: "access_refused"}


#: A token budget no page reaches: the whole page, as other engines return it.
WHOLE_PAGE = 1_000_000


class PageonProvider(Provider):
    """``pageon fetch`` in a fresh process per task: no state carried between tasks."""

    capability_flags = frozenset({"local_network"})

    @staticmethod
    def native_answer_selection(selection):
        """Pre-call answer selection; part of the frozen policy identity."""
        return {
            "schema_version": 2,
            "content_pointer": ["content"],
            "content_format": "text",
            "result_fields": {"title": {"pointer": ["title"]}, "final_url": {"pointer": ["final_url"]}},
        }

    def native_route(self, case) -> NativeRoute:
        return NativeRoute("cli", "ordinary_markdown", ("content", "title", "final_url"))

    _process: subprocess.Popen | None = None

    def begin_call(self) -> None:
        self._process = None

    def cancel(self) -> None:
        """Stops the running fetch (the harness calls it at its deadline)."""
        p = self._process
        if p is not None and p.poll() is None:
            try:
                os.killpg(p.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            p.wait()

    @property
    def cancellation_cleanup_seconds(self) -> float:
        return 5.0

    def validate(self) -> list[str]:
        return [] if self.config.get("binary") else ["binary"]

    def fetch(self, case, timeout: float, *, native_route_ledger=None) -> ProviderResult:
        command = [
            self.config["binary"],
            "fetch",
            case.url,
            "--dump",
            "markdown",
            "--timeout",
            # pageon's own deadline ends a few seconds before the harness's, so a slow page still
            # answers with what loaded instead of timing out.
            f"{max(1, int(timeout) - 3)}s",
            # The harness scores whole pages: all of it (scrolled through, navigation and footer
            # kept), not pageon's 4,000-token main-content view for agents.
            "--whole-page",
            "--budget",
            str(WHOLE_PAGE),
            *self.config.get("args", []),
        ]
        started = time.monotonic()
        # Its own process group: cancel() stops pageon and its sandboxed renderer together.
        self._process = subprocess.Popen(
            command, stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True
        )
        try:
            stdout, stderr = self._process.communicate(timeout=timeout + 5)
        except subprocess.TimeoutExpired:
            self.cancel()
            return ProviderResult(
                ok=False,
                content="",
                final_url=case.url,
                error_type="timeout",
                error_message=f"no answer within {timeout + 5:.0f} s",
            )
        done = subprocess.CompletedProcess(command, self._process.returncode, stdout, stderr)
        out = done.stdout.decode("utf-8", "replace")
        err = done.stderr.decode("utf-8", "replace")
        final_url, status = summary(err, case.url)
        metadata = {"elapsed_ms": round((time.monotonic() - started) * 1000), "exit_code": done.returncode}
        if done.returncode not in (0, 4):
            kind = EXIT_ERRORS.get(done.returncode, "engine_error")
            if done.returncode == 3 and "robots.txt" in err:
                kind = "robots_disallowed"
            return ProviderResult(
                ok=False,
                content=out,
                status_code=status,
                final_url=final_url,
                error_type=kind,
                error_message=last_line(err),
                metadata=metadata,
            )
        name = title(out)
        if content_type(err).startswith("text/plain"):
            # A plain-text document: pageon's Markdown fences it to keep its layout. The text
            # itself is the answer, declared as plain text, as Chromium's document projection
            # declares a text file.
            out = plain_text(out)
            metadata["answer_format"] = "plain_text"
        return ProviderResult(
            ok=True, content=out, status_code=status, final_url=final_url, title=name, metadata=metadata
        )


def content_type(stderr: str) -> str:
    """The media type from the summary line (``URL · 200 · text/html · …``)."""
    for line in stderr.splitlines():
        parts = line.split(" · ")
        if len(parts) >= 3 and "/" in parts[2]:
            return parts[2].strip().lower()
    return ""


def plain_text(markdown: str) -> str:
    """The text of a fenced plain-text document view, without the view's header and fence."""
    lines = markdown.splitlines()
    if lines and lines[0].startswith("@markdown"):
        lines = lines[1:]
    while lines and not lines[0].strip():
        lines = lines[1:]
    if lines and lines[0].startswith("```"):
        fence = lines[0]
        end = max((i for i, line in enumerate(lines) if i > 0 and line == fence), default=None)
        if end is not None:
            lines = lines[1:end]
    return "\n".join(lines) + "\n"


def summary(stderr: str, url: str) -> tuple[str, int | None]:
    """The final URL and status from the summary line (``URL · 200 · text/html · …``)."""
    for line in stderr.splitlines():
        parts = line.split(" · ")
        if len(parts) >= 2 and parts[0].startswith(("http://", "https://")) and parts[1].isdigit():
            return parts[0], int(parts[1])
    return url, None


HEADER = re.compile(r'^@markdown v\d+ ("(?:[^"\\]|\\.)*")')


def title(markdown: str) -> str | None:
    """The page's title from the ``@markdown v2 "Title" URL …`` header, else a leading ``# `` heading."""
    for line in markdown.splitlines():
        if (header := HEADER.match(line)) is not None:
            try:
                return json.loads(header.group(1)).strip() or None
            except ValueError:
                return None
        if line.startswith("# "):
            return line[2:].strip() or None
        if line.strip():
            return None
    return None


def last_line(text: str) -> str:
    lines = [line for line in text.splitlines() if line.strip()]
    return lines[-1][:500] if lines else ""


def export(run_dir, out, dataset) -> int:
    """Writes one scrubbed line per scored task from the run's ``results.jsonl``:
    what was asked, the harness's verdict and timing, never headers, cookies or bodies. Returns
    the number of lines."""

    from lexbench_webfetch.metrics import task_passed

    from pageon_bench.webstone import scrub

    tracks = {c["id"]: c.get("track") for c in json.loads(Path(dataset).read_text(encoding="utf-8"))["cases"]}
    # The run's merged results (each worker keeps a copy below it); one line per engine and
    # task, the last attempt counting.
    rows = {}
    for raw in (Path(run_dir) / "results.jsonl").read_text(encoding="utf-8").splitlines():
        if raw.strip():
            r = json.loads(raw)
            passed = task_passed(bool(r.get("ok")), r.get("metrics") or {})
            rows[(r.get("provider"), r["case_id"])] = scrub(r, passed, tracks.get(r["case_id"]))
    with open(out, "w", encoding="utf-8") as f:
        for row in rows.values():
            f.write(json.dumps(row, ensure_ascii=False) + "\n")
    lines = len(rows)
    return lines


def register() -> None:
    from lexbench_webfetch import stable_tasks

    from pageon_bench.webstone import LinearRe

    stable_tasks.re = LinearRe()
    if TYPE not in PROVIDERS:
        PROVIDERS.register(TYPE, ("pageon_bench.webstone_provider", "PageonProvider"))


def unrunnable(dataset: str) -> dict:
    """Tasks the harness's own preflight refuses for every engine, with its reason: the run leaves
    them out instead of stopping at the first."""
    from harness.web_fetch.reference_lifecycle import ReferenceLifecycleError, validate_resource_source_evidence

    out = {}
    for case in json.loads(Path(dataset).read_text(encoding="utf-8"))["cases"]:
        try:
            validate_resource_source_evidence(case, Path(dataset), execution=True)
        except ReferenceLifecycleError as e:
            out[case["id"]] = str(e).removeprefix(f"{case['id']}: ")
    return out


def main(argv=None) -> None:
    """``export RUN OUT DATASET`` writes the scrubbed per-task file, ``unrunnable DATASET`` lists the
    tasks the harness refuses; anything else runs the harness."""
    import sys

    args = sys.argv[1:] if argv is None else list(argv)
    if args[:1] == ["export"] and len(args) == 4:
        print(export(args[1], args[2], args[3]))
        return
    if args[:1] == ["unrunnable"] and len(args) == 2:
        print(json.dumps(unrunnable(args[1])))
        return
    register()
    from harness.web_fetch.benchmark_runner import main as run

    run(args)


if __name__ == "__main__":
    main()
