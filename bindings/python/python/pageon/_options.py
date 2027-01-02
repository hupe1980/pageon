"""What a browser is started with."""

from __future__ import annotations

import os
import shutil
import sysconfig
from collections.abc import Iterable, Mapping
from dataclasses import dataclass, field
from ipaddress import ip_address
from pathlib import Path
from typing import Literal, TypeAlias
from urllib.parse import urlsplit

from ._native import PageonError

StrPath: TypeAlias = str | os.PathLike[str]


@dataclass(frozen=True)
class Secret:
    """A secret the agent types as ``secret://name`` and never sees, only into pages of ``origin``.

    Without ``value`` it is read from ``PAGEON_SECRET_<NAME>``. With ``totp`` the value is the seed
    of one-time codes. A value given here reaches the browser through its environment, never its
    arguments.
    """

    name: str
    origin: str
    value: str | None = field(default=None, repr=False)
    totp: bool = False


@dataclass(frozen=True)
class File:
    """A file the agent may upload as ``name``, only to pages of ``origins``. It never sees a path."""

    name: str
    path: StrPath
    origins: str | Iterable[str]


def binary(given: StrPath | None) -> str:
    """The pageon program: ``given``, ``PAGEON_BIN``, this environment's scripts, then ``PATH``."""
    found = given if given is not None else os.environ.get("PAGEON_BIN")
    if found is None:
        installed = Path(sysconfig.get_path("scripts")) / "pageon"
        found = installed if installed.is_file() else shutil.which("pageon")
    if not found:
        raise PageonError(
            "the pageon binary was not found\n"
            "build it (https://hupe1980.github.io/pageon/docs/quick-start/), "
            "or set PAGEON_BIN to its path"
        )
    if not os.path.isfile(found):
        raise PageonError(f"the pageon binary was not found at {os.fspath(found)}")
    # A bare relative filename must not trigger a second PATH search in Popen.
    if not os.access(found, os.X_OK):
        raise PageonError(f"the pageon binary is not executable at {os.fspath(found)}")
    return os.path.abspath(found)


def _local(target: str) -> str:
    """The origin of an app on this machine: ``localhost:3000`` or its URL."""
    url = urlsplit(target if "://" in target else f"http://{target}")
    host = url.hostname or ""
    try:
        here = host == "localhost" or host.endswith(".localhost") or ip_address(host).is_loopback
    except ValueError:
        here = False
    if url.scheme not in ("http", "https") or not here or "@" in url.netloc:
        raise ValueError('local must name an app on this machine, such as "localhost:3000"')
    return f"{url.scheme}://{url.netloc}"


def _path(path: StrPath) -> str:
    return os.path.expanduser(path)


def _many(paths: StrPath | Iterable[StrPath]) -> list[str]:
    return [_path(p) for p in ((paths,) if isinstance(paths, (str, os.PathLike)) else paths)]


def held(secrets: Iterable[Secret], files: Iterable[File]) -> tuple[list[str], dict[str, str]]:
    """The arguments that name secrets and files, and the environment with the secrets' values."""
    args: list[str] = []
    env: dict[str, str] = {}
    secrets, files = list(secrets), list(files)
    if not all(isinstance(s, Secret) for s in secrets):
        raise TypeError('secrets are values: secrets=[Secret("shop", "https://shop.example")]')
    if not all(isinstance(f, File) for f in files):
        raise TypeError('files are values: files=[File("cv", "./cv.pdf", "https://jobs.example")]')
    for f in files:
        origins = f.origins if isinstance(f.origins, str) else ",".join(f.origins)
        args.append(f"--file={f.name}@{origins}={_path(f.path)}")
    for s in secrets:
        args.append(f"--secret={s.name}{':totp' if s.totp else ''}@{s.origin}")
        if s.value is not None:
            env["PAGEON_SECRET_" + s.name.upper().replace("-", "_").replace(".", "_")] = s.value
    return args, env


def arguments(
    *,
    sandbox: bool,
    dialogs: Literal["dismiss", "accept"],
    viewport: tuple[int, int] | None,
    local: str | None,
    private_network: bool | Literal["loopback"],
    allow_files: bool,
    origins: Iterable[str] | None,
    read_origins: Iterable[str] | None,
    allow_writes: str | Iterable[str],
    secrets: Iterable[Secret],
    files: Iterable[File],
    state: StrPath | None,
    save_state: StrPath | None,
    remember: str | None,
    replay: StrPath | None,
    record: StrPath | None,
    budget: int,
    detail: Literal["full", "compact"],
    timeout_s: int,
    max_bytes: int | None,
    block: StrPath | Iterable[StrPath],
    plugins: StrPath | Iterable[StrPath],
    live_url: str | None,
    live_port: int | None,
    live_embed: str | Iterable[str],
    max_requests: int | None,
    max_payload_bytes: int | None,
    profile: Literal["agent", "chrome"],
    platform: str | None,
    signature_tag: str | None,
    proxy: str | None,
    state_dir: StrPath | None,
    cross_site_writes: Literal["allow", "refuse"],
    identity: StrPath | None,
    passkeys: StrPath | None,
    robots: Literal["respect", "ignore"] | None,
    guard: str | None,
    convert: Mapping[str, str] | None,
    allow_javascript_exec: bool,
    sign_ins: StrPath | Iterable[StrPath],
    ui: bool,
    approve: bool,
    downloads: StrPath | None,
    crawl_dir: StrPath | None,
    crawl_identity: StrPath | None,
) -> tuple[list[str], dict[str, str]]:
    """The arguments and the environment of ``pageon mcp``."""
    # Python calls every tool; --tools only trims what model clients see.
    args = ["mcp", "--tools", "all", "--budget", str(budget), "--profile", profile]
    if not sandbox and (max_requests is not None or max_payload_bytes is not None):
        raise ValueError("max_requests and max_payload_bytes need the sandbox")
    if replay is not None and (proxy is not None or state_dir is not None):
        raise ValueError("proxy and state_dir have no effect on a replayed session")
    if not isinstance(private_network, bool) and private_network != "loopback":
        raise ValueError('private_network must be False, True or "loopback"')
    if local is not None:
        if private_network:
            raise ValueError("local already opens this machine's app: leave out private_network")
        origins, private_network = [_local(local), *(origins or ())], "loopback"

    for flag, on in (
        ("--no-sandbox", not sandbox),
        ("--allow-files", allow_files),
        ("--allow-javascript-exec", allow_javascript_exec),
        ("--ui", ui),
        ("--approve", approve),
    ):
        if on:
            args.append(flag)
    origins = None if origins is None else list(origins)
    read_origins = None if read_origins is None else list(read_origins)
    allow_writes = [allow_writes] if isinstance(allow_writes, str) else list(allow_writes)
    if not origins and not read_origins and not allow_writes and (origins is not None or read_origins is not None):
        args.append("--deny-network")
    values: list[tuple[str, object]] = [
        ("--dialogs", dialogs),
        ("--viewport", None if viewport is None else f"{viewport[0]}x{viewport[1]}"),
        ("--detail", detail),
        ("--timeout", f"{timeout_s}s"),
        ("--max-bytes", max_bytes),
        ("--private-network", "allow" if private_network is True else private_network or None),
        ("--max-requests", max_requests),
        ("--max-payload-bytes", max_payload_bytes),
        ("--platform", platform),
        ("--signature-tag", signature_tag),
        ("--proxy", proxy),
        ("--cross-site-writes", cross_site_writes),
        ("--robots", robots),
        ("--remember", remember),
        ("--guard", guard),
        ("--live-url", live_url),
        ("--live-port", live_port),
    ]
    paths = {
        "--state": state,
        "--save-state": save_state,
        "--replay": replay,
        "--record": record,
        "--state-dir": state_dir,
        "--identity": identity,
        "--passkeys": passkeys,
        "--downloads": downloads,
        "--crawl-dir": crawl_dir,
        "--crawl-identity": crawl_identity,
    }
    values += [(flag, None if path is None else _path(path)) for flag, path in paths.items()]
    values += [("--convert", f"{kind}={command}") for kind, command in (convert or {}).items()]
    values += [("--block", path) for path in _many(block)]
    values += [("--plugin", path) for path in _many(plugins)]
    values += [("--sign-in", path) for path in _many(sign_ins)]
    values += [("--origin", origin) for origin in origins or ()]
    values += [("--read-origin", origin) for origin in read_origins or ()]
    values += [("--allow-writes", origin) for origin in allow_writes]
    values += [("--live-embed", o) for o in ([live_embed] if isinstance(live_embed, str) else live_embed)]
    # As one argument, so that a value that begins with a dash stays a value.
    args += [f"{flag}={value}" for flag, value in values if value is not None]
    held_args, held_env = held(secrets, files)
    return args + held_args, {**os.environ, **held_env}
