"""Run paired MiniWoB++ trials through BrowserGym.

Each model turn uses one observation. Resolve the requested target or recheck
the displayed coordinates before dispatching input. Every format uses the same seeds.
"""

from __future__ import annotations

import fnmatch
import hashlib
import json
import os
import time
import traceback
from contextlib import nullcontext
from dataclasses import asdict, dataclass, field
from pathlib import Path

from . import __version__, spatial
from .agent import SYSTEM, InvalidAction, Model, parse, to_browsergym
from .capture import capture_page, read_capture, write_capture
from .formats import FORMATS, ActionError, NoBox, live_baselines, make

RUNS = Path(__file__).resolve().parents[2] / "runs"
SMOKE_TASKS = ["click-test", "click-button", "enter-text", "login-user", "click-checkboxes"]


@dataclass(frozen=True)
class RunConfig:
    model: str
    endpoint: str
    formats: tuple[str, ...]
    tasks: tuple[str, ...]
    runs: int
    seed: int
    budget: int
    max_steps: int
    retries: int = 1
    suite: str = "miniwob"
    tool_version: str = __version__
    spatial: bool = False
    full_suite: bool = False

    @property
    def protocol(self) -> str:
        return "spatial-v4" if self.spatial else "single-action-v1"

    def key(self) -> str:
        d = asdict(self)
        d.pop("endpoint")
        d["protocol"] = self.protocol
        return hashlib.sha256(json.dumps(d, sort_keys=True).encode()).hexdigest()[:12]


@dataclass
class EpisodeRecord:
    task: str
    format: str
    run_index: int
    seed: int
    success: bool = False
    reward: float = 0.0
    failure_cause: str | None = None
    steps: list[dict] = field(default_factory=list)
    invalid_actions: int = 0
    wall_ms: int = 0


def all_tasks() -> list[str]:
    import browsergym.miniwob  # noqa: F401 - registers the environments
    import gymnasium as gym

    prefix = "browsergym/miniwob."
    return sorted(k[len(prefix) :] for k in gym.envs.registry if k.startswith(prefix))


def _select(pattern: str) -> list[str]:
    if pattern == "smoke":
        return SMOKE_TASKS
    tasks = all_tasks()
    return tasks if pattern == "all" else [t for t in tasks if fnmatch.fnmatch(t, pattern)]


def _append(path: Path, rec: EpisodeRecord) -> None:
    line = json.dumps(asdict(rec), ensure_ascii=False) + "\n"
    with path.open("a") as f:
        f.write(line)
        f.flush()
        os.fsync(f.fileno())


def play(env_id: str, fmt_name: str, cfg: RunConfig, run_index: int, model: Model, out: Path) -> EpisodeRecord:
    import browsergym.miniwob  # noqa: F401 - registers the environments
    import gymnasium as gym

    seed = cfg.seed * 1000 + run_index
    rec = EpisodeRecord(task=env_id, format=fmt_name, run_index=run_index, seed=seed)
    t0 = time.monotonic()
    from browsergym.core.action.highlevel import HighLevelActionSet

    actions = HighLevelActionSet(subsets=["chat", "infeas", "bid", "nav", "tab", "coord"])
    env = gym.make(f"browsergym/miniwob.{env_id}", headless=True, action_mapping=actions.to_python_code)
    try:
        obs, _info = env.reset(seed=seed)
        page = env.unwrapped.page
        fmt = make(fmt_name, cfg.budget)
        goal = obs.get("goal") or ""
        messages = [{"role": "system", "content": SYSTEM + (spatial.GUIDE if cfg.spatial else "")}]
        nav, url, prefix = 0, page.url, ""
        for step in range(cfg.max_steps):
            if page.url != url:
                nav, url = nav + 1, page.url
            baselines, extras = live_baselines(page, obs.get("axtree_object"))
            if fmt_name == "playwright_mcp" and baselines["playwright_mcp"].startswith("(snapshot failed:"):
                raise RuntimeError("Playwright snapshot unavailable")
            if fmt_name == "browser_use" and "browser_use_visible" not in extras:
                raise RuntimeError("browser-use visibility unavailable")
            cap = capture_page(page, step=step, nav_counter=nav, baselines=baselines, extras=extras)
            cpath = out / "captures" / env_id / fmt_name / str(run_index) / f"step-{step}.capture.json.gz"
            with spatial.Targets(page) if cfg.spatial else nullcontext() as targets:
                if targets:
                    cap["extras"]["spatial"] = targets.prepare(cfg.budget)
                write_capture(cap, cpath)
                observation = fmt.observe(cap, cpath)
                if targets:
                    observation = targets.observe(observation, cfg.budget)
                content = (f"Task: {goal}\n\n" if step == 0 else "") + (prefix + "\n" if prefix else "") + observation
                messages.append({"role": "user", "content": content})
                reply, usage = model.act(messages)
                messages.append({"role": "assistant", "content": reply})
                srec = {
                    "capture": str(cpath.relative_to(out)),
                    "observation_tokens": _count(observation),
                    "reply": reply,
                    **asdict(usage),
                }
                try:
                    action = parse(reply, spatial=cfg.spatial)
                    command = targets.command(action) if targets and action.verb in ("point", "drag", "plot") else None
                except InvalidAction as e:
                    rec.invalid_actions += 1
                    srec["outcome"] = "invalid_action"
                    prefix = fmt.note_action("act", "?", str(e)) or f"err: {e}"
                    rec.steps.append(srec)
                    continue
            srec["actions"] = [asdict(action)]
            rec.steps.append(srec)
            if action.verb == "done":
                srec["outcome"] = "done"
                break
            bid = None
            if command is None and action.verb != "scroll":
                try:
                    bid = fmt.to_bid(action.ident, cap, cpath, page)
                except ActionError as e:
                    rec.invalid_actions += 1
                    srec["outcome"] = "no_box" if isinstance(e, NoBox) else "unknown_ref"
                    srec["resolution"] = e.kind
                    prefix = fmt.note_action(action.verb, action.ident, str(e))
                    continue
            obs, reward, terminated, truncated, _info = env.step(command or to_browsergym(action, bid))
            err = obs.get("last_action_error") or None
            srec["outcome"] = "error" if err else "ok"
            prefix = fmt.note_action(action.verb, action.ident or action.arg, err)
            rec.reward = float(reward)
            if terminated or truncated:
                break
        rec.success = rec.reward > 0
    except Exception as e:
        rec.failure_cause = f"{type(e).__name__}: {e}"
        rec.success = False
        (out / "errors.log").open("a").write(f"{env_id} {fmt_name} {run_index}\n{traceback.format_exc()}\n")
    finally:
        try:
            env.close()
        except Exception:
            pass
    rec.wall_ms = int((time.monotonic() - t0) * 1000)
    return rec


def _count(text: str) -> int:
    import pageon

    return pageon.count_tokens(text)


def main(args) -> int:
    from . import report
    from .cli import check_endpoint, miniwob_url

    formats = tuple(args.formats or FORMATS)
    for f in formats:
        if f not in FORMATS:
            raise SystemExit(f"error: unknown format {f!r}; choose from {', '.join(FORMATS)}")
    if len(set(formats)) != len(formats):
        raise SystemExit("Choose each format only once.")
    versions = report.versions()
    if "browser_use" in formats and versions["browser-use"] == "absent":
        raise SystemExit("browser_use needs its baseline package. Use uv run --extra baselines pageon-bench run.")
    os.environ.setdefault("MINIWOB_URL", miniwob_url())
    check_endpoint(args.endpoint)
    cfg = RunConfig(
        model=args.model,
        endpoint=args.endpoint,
        formats=formats,
        tasks=tuple(_select(args.tasks)),
        full_suite=args.tasks == "all",
        spatial=args.spatial,
        runs=args.runs,
        seed=args.seed,
        budget=args.budget,
        max_steps=args.max_steps,
    )
    if not cfg.tasks or min(cfg.runs, cfg.max_steps, cfg.budget) < 1:
        raise SystemExit("Select at least one task and positive runs, max steps and budget.")
    out = Path(args.run_dir) if args.run_dir else RUNS / f"{'smoke' if args.smoke else 'run'}-{cfg.key()}"
    out.mkdir(parents=True, exist_ok=True)
    model = Model(args.endpoint, args.model, args.seed)
    meta = {**asdict(cfg), "model_hash": model.model_hash(), "started": time.strftime("%Y-%m-%dT%H:%M:%S")}
    meta["versions"] = versions
    meta["protocol"] = cfg.protocol
    episodes = out / "episodes.jsonl"
    config = out / "config.json"
    if config.exists():
        saved = json.loads(config.read_text())
        if any(saved.get(k) != v for k, v in json.loads(json.dumps(meta)).items() if k != "started"):
            raise SystemExit("Run settings changed. Choose a new --run-dir.")
    elif episodes.exists():
        raise SystemExit("Missing config.json for existing episodes. Choose a new --run-dir.")
    else:
        meta["token_sizes"] = [] if cfg.spatial else report.token_sizes()
        config.write_text(json.dumps(meta, indent=2))
    existing, issues = report.read_episodes(out, meta)
    if any(issues[k] for k in ("invalid", "duplicate", "infrastructure")):
        raise SystemExit("Unusable episodes in this run. Inspect the report and choose a new --run-dir.")
    done = {(r["task"], r["format"], r["run_index"]) for r in existing}
    if episodes.exists() and episodes.stat().st_size:
        # Keep a complete final record even if the process stopped before the newline.
        with episodes.open("rb+") as f:
            f.seek(-1, 2)
            if f.read(1) != b"\n":
                f.write(b"\n")
    planned = [(t, f, r) for r in range(cfg.runs) for t in cfg.tasks for f in cfg.formats]
    todo = [p for p in planned if p not in done]
    print(
        f"run {out.name}: {len(planned)} episodes ({len(done)} done, {len(todo)} to go) · "
        f"{len(cfg.tasks)} tasks × {len(formats)} formats × {cfg.runs} runs · model {cfg.model}"
    )
    deadline = time.monotonic() + args.max_hours * 3600
    for i, (task, fmt, run_index) in enumerate(todo, 1):
        if time.monotonic() > deadline:
            print("wall-clock limit reached; the report marks the run incomplete (INCONCLUSIVE)")
            break
        rec = play(task, fmt, cfg, run_index, model, out)
        _append(episodes, rec)
        mark = "✓" if rec.success else ("!" if rec.failure_cause else "✗")
        print(
            f"  [{i}/{len(todo)}] {mark} {task:28} {fmt:15} run {run_index} "
            f"{len(rec.steps)} steps {rec.wall_ms / 1000:.1f}s"
        )
    verdict = report.write(out)["gate"]["verdict"]
    print(f"✓ {out / 'report.md'} · gate {verdict}")
    return 0


__all__ = ["EpisodeRecord", "RunConfig", "main", "play", "read_capture"]
