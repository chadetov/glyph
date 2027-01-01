#!/usr/bin/env python3
"""Suite 3: the commands a user types, run on scratch projects.

The workspace suite tests the compiler's parts. This runs the `glyph` binary
the way a user does, on small projects in temporary directories, and checks
what the user would see: the exit status, what is written and where, and what
is left running afterwards. Each check comes from a defect that shipped:

| Check | What it holds | From |
|---|---|---|
| `init-*` | each template scaffolds a project that checks clean; a second `init` keeps edited files | |
| `run-status-*` | `glyph run` exits with the program's own status: a returned code, `process.exit`, a recorded `set_exit_code`, 1 for an uncaught error, 0 for 0 | #414 |
| `run-refuses-*` | a build error or a failing example stops the run with a non-zero status, and the program does not start | |
| `run-broken-neighbour` | a module the program does not import may fail to compile; the program runs and `glyph run` names the examples it could not run | #426 |
| `http-status-zero` | a handler that answers status 0 gives the client a 500 and the server keeps serving | #414 |
| `build-*` | `build` and `build --json` agree, and `ok` is false on any error: a Glyph error, a failing example, a nested project's `tsc` error, a `tsc` that fails silently | #419 |
| `out-*` | hand-written files in the output folder are kept, a deleted module's output goes, and a file Glyph did not write is never overwritten | #413 |
| `out-link-*`, `init-link`, `cache-link`, `fmt-link` | nothing is written through a symbolic link planted where a file or folder would go | #425 |
| `cache-*` | the run cache is per user, mode 0700, and an edited program runs its new code | #425 |
| `fmt-*` | `fmt --check` reports and writes nothing, `fmt` rewrites, a second `fmt` changes nothing, and the examples corpus is a fixed point | |
| `signal-*` | SIGTERM and SIGINT reach the program, and no process of the run is left behind | #424, #434 |

A check that fails today is a known failure: `KNOWN` names it with its finding.
A known failure must still fail, and the list only shrinks (`LANDED_KNOWN`).
The bar is every check passing on Linux and macOS, with an empty known list.

Usage:
    python3 scripts/check_tooling_smoke.py
    python3 scripts/check_tooling_smoke.py --only signal-term --only out-kept
    GLYPH_BIN=path/to/glyph python3 scripts/check_tooling_smoke.py
"""

from __future__ import annotations

import argparse
import json
import os
import pathlib
import re
import shutil
import signal
import socket
import stat
import subprocess
import sys
import tempfile
import time
from typing import Callable

import glyph_bin

ROOT = pathlib.Path(__file__).resolve().parent.parent
EXAMPLES = ROOT / "examples"

# Checks that fail on main today, each with its finding. Never add to this.
KNOWN = {
    "out-link-runtime": "glyph build writes the runtime through a symbolic link planted at <out>/.glyph-runtime (G961)",
    "out-link-map": "glyph build writes a source map through a symbolic link planted at <out>/<module>.ts.map (G962)",
    "init-link": "glyph init creates a file through a dangling symbolic link planted at a scaffold path (G963)",
}
LANDED_KNOWN = frozenset(KNOWN)

GLYPH: pathlib.Path
SCRATCH: pathlib.Path

HELLO = """module main

import std/io

fn main(argv: Array<string>) -> number {
  io.println("hello from the smoke test")
  return 0
}
"""

STATUS = """module main

import std/process

fn main(argv: Array<string>) -> number {
  match argv {
    ["return", ..._] => { return 3 },
    ["exit", ..._] => process.exit(4),
    ["throw", ..._] => {
      let xs: Array<number> = []
      let n = xs[3]
      return n
    },
    else => {},
  }
  return 0
}
"""

VOID_STATUS = """module main

import std/process

fn main(argv: Array<string>) -> void {
  process.set_exit_code(5)
}
"""

SERVER = """module main

import std/http
import std/io
import std/net
import std/result { Ok, Err }

async fn main(argv: Array<string>) -> number {
  return match await http.listen("127.0.0.1", 0, fn(req) { return Ok(http.text(200, "up")) }) {
    Ok(server) => {
      io.println("listening on ${number.to_string(net.port(server))}")
      0
    },
    Err(e) => {
      io.println("cannot listen: ${e.message}")
      1
    },
  }
}
"""

HTTP_ZERO = """module main

import std/http
import std/io
import std/net
import std/process
import std/result { Ok, Err }

async fn main(argv: Array<string>) -> number {
  let handler = fn(req: http.Request) -> Result<http.Response, string> {
    return match http.path(req) {
      "/zero" => Ok(http.json(0, { error: "unreachable upstream" })),
      "/teapot" => Ok(http.text(418, "short and stout")),
      else => Ok(http.text(200, "fine")),
    }
  }
  return match await http.listen("127.0.0.1", 0, handler) {
    Err(e) => {
      io.println("cannot listen: ${e.message}")
      1
    },
    Ok(server) => {
      let base = "http://127.0.0.1:${number.to_string(net.port(server))}"
      for p in ["/zero", "/teapot", "/", "/zero", "/"] {
        match await http.get("${base}${p}") {
          Ok(r) => io.println("${p} ${number.to_string(r.status)}"),
          Err(e) => io.println("${p} ${number.to_string(e.status)}"),
        }
      }
      process.exit(0)
    },
  }
}
"""

UNFORMATTED = "module x\n\npub fn one()->number{\n  return 1\n}\n"
LIB = "module main\n\npub fn one() -> number {\n  return 1\n}\n"


def write(path: pathlib.Path, text: str) -> pathlib.Path:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text)
    return path


def scratch(name: str) -> pathlib.Path:
    return pathlib.Path(tempfile.mkdtemp(prefix=f"{name}-", dir=SCRATCH))


def env(**extra: str) -> dict[str, str]:
    e = dict(os.environ)
    e["NO_COLOR"] = "1"
    e["TMPDIR"] = str(SCRATCH / "tmpdir")
    e.update(extra)
    return e


def glyph(args: list[str], cwd: pathlib.Path, timeout: int = 300, **kw) -> subprocess.CompletedProcess:
    return subprocess.run(
        [str(GLYPH), *args],
        cwd=cwd,
        capture_output=True,
        text=True,
        timeout=timeout,
        env=kw.pop("env", None) or env(),
        stdin=subprocess.DEVNULL,
        **kw,
    )


def shown(r: subprocess.CompletedProcess) -> str:
    tail = (r.stdout + r.stderr).strip().splitlines()[-12:]
    return f"exit {r.returncode}; output ends:\n      " + "\n      ".join(tail)


def project(name: str, files: dict[str, str]) -> pathlib.Path:
    d = scratch(name)
    write(d / "package.json", json.dumps({"name": name, "private": True, "glyph": {}}) + "\n")
    for rel, text in files.items():
        write(d / rel, text)
    return d


# ---------------------------------------------------------------------------
# init
# ---------------------------------------------------------------------------


def check_init_template(template: str) -> list[str]:
    d = scratch(f"init-{template}")
    r = glyph(["init", "proj", "--template", template], d)
    if r.returncode != 0:
        return [f"`glyph init --template {template}` failed: {shown(r)}"]
    proj = d / "proj"
    problems = []
    entry = "src/lib.glyph" if template == "lib" else "src/main.glyph"
    for rel in (entry, "package.json", ".gitignore", "AGENTS.md", ".mcp.json"):
        if not (proj / rel).is_file():
            problems.append(f"`glyph init --template {template}` wrote no {rel}")
    r = glyph(["check"], proj)
    if r.returncode != 0:
        problems.append(f"the {template} template does not check clean: {shown(r)}")
    if template == "cli":
        r = glyph(["run"], proj)
        if r.returncode != 0 or not r.stdout.strip():
            problems.append(f"the cli template does not run and print: {shown(r)}")
    return problems


def check_init_keeps_edits() -> list[str]:
    d = scratch("init-again")
    glyph(["init", "proj"], d)
    main = d / "proj" / "src" / "main.glyph"
    main.write_text(main.read_text() + "// edited by hand\n")
    before = main.read_text()
    r = glyph(["init", "proj"], d)
    if main.read_text() != before:
        return [f"a second `glyph init` rewrote an edited src/main.glyph ({shown(r)})"]
    return []


def check_init_link() -> list[str]:
    d = scratch("init-link")
    outside = d / "outside"
    outside.mkdir()
    proj = d / "proj"
    proj.mkdir()
    (proj / "package.json").symlink_to(outside / "planted.json")
    glyph(["init", "proj"], d)
    if (outside / "planted.json").exists():
        return ["`glyph init` created package.json through a dangling link planted in the project folder"]
    return []


# ---------------------------------------------------------------------------
# run: exit statuses
# ---------------------------------------------------------------------------


def check_run_status() -> list[str]:
    problems = []
    d = project("status", {"main.glyph": STATUS, "void/main.glyph": VOID_STATUS})
    for mode in ([], ["--no-tsc"]):
        for arg, want in (("", 0), ("return", 3), ("exit", 4), ("throw", 1)):
            r = glyph(["run", *mode, "main.glyph", *(["--", arg] if arg else [])], d)
            if r.returncode != want:
                problems.append(f"`glyph run {' '.join(mode)}` with `{arg or 'nothing'}` exited {r.returncode}, want {want}: {shown(r)}")
    r = glyph(["run", "void/main.glyph"], d)
    if r.returncode != 5:
        problems.append(f"a `-> void` main that recorded set_exit_code(5) exited {r.returncode}: {shown(r)}")
    return problems


def check_run_refuses() -> list[str]:
    problems = []
    bad = project(
        "run-error",
        {"main.glyph": 'module main\n\nimport std/io\n\nfn main(argv: Array<string>) -> number {\n  io.println("started")\n  return "zero"\n}\n'},
    )
    r = glyph(["run", "."], bad)
    if r.returncode == 0 or "started" in r.stdout:
        problems.append(f"a program with a type error ran or exited 0: {shown(r)}")
    ex = project(
        "run-example",
        {
            "main.glyph": 'module main\n\nimport std/io\n\n@example two() == 3\npub fn two() -> number {\n  return 2\n}\n\nfn main(argv: Array<string>) -> number {\n  io.println("started")\n  return 0\n}\n'
        },
    )
    r = glyph(["run", "."], ex)
    if r.returncode == 0 or "started" in r.stdout:
        problems.append(f"a program with a failing example ran or exited 0: {shown(r)}")
    return problems


def check_run_broken_neighbour() -> list[str]:
    d = project(
        "neighbour",
        {
            "main.glyph": 'module main\n\nimport std/io\nimport good\n\nfn main(argv: Array<string>) -> number {\n  io.println("value ${good.one()}")\n  return 0\n}\n',
            "good.glyph": "module good\n\n@example one() == 1\npub fn one() -> number {\n  return 1\n}\n",
            "broken.glyph": 'module broken\n\n@example two() == 2\npub fn two() -> number {\n  return "two"\n}\n',
        },
    )
    r = glyph(["run", "."], d)
    problems = []
    if r.returncode != 0 or "value 1" not in r.stdout:
        problems.append(f"a broken module the program does not import stopped the run: {shown(r)}")
    if "broken.glyph" not in r.stderr or "not run" not in r.stderr:
        problems.append(f"`glyph run` did not name the examples in broken.glyph it could not run: {shown(r)}")
    if "1 example(s) passed" not in r.stderr:
        problems.append(f"`glyph run` did not report the example it ran: {shown(r)}")
    return problems


def check_http_status_zero() -> list[str]:
    d = project("http-zero", {"main.glyph": HTTP_ZERO})
    r = glyph(["run", "."], d, timeout=120)
    want = ["/zero 500", "/teapot 418", "/ 200", "/zero 500", "/ 200"]
    got = r.stdout.strip().splitlines()
    if r.returncode != 0 or got != want:
        return [f"status 0 from a handler: want {want}, got {got}: {shown(r)}"]
    return []


# ---------------------------------------------------------------------------
# build and build --json
# ---------------------------------------------------------------------------


def build_both(src: pathlib.Path, cwd: pathlib.Path, extra: list[str] = (), **kw) -> tuple[subprocess.CompletedProcess, subprocess.CompletedProcess, dict | None]:
    text = glyph(["build", str(src), "--out", str(scratch("out")), *extra], cwd, **kw)
    js = glyph(["build", str(src), "--out", str(scratch("out")), "--json", *extra], cwd, **kw)
    try:
        report = json.loads(js.stdout)
    except json.JSONDecodeError:
        report = None
    return text, js, report


def expect_failed_build(label: str, src: pathlib.Path, cwd: pathlib.Path, extra: list[str] = (), **kw) -> list[str]:
    text, js, report = build_both(src, cwd, extra, **kw)
    problems = []
    if text.returncode == 0:
        problems.append(f"{label}: `glyph build` exited 0: {shown(text)}")
    if js.returncode == 0:
        problems.append(f"{label}: `glyph build --json` exited 0: {shown(js)}")
    if report is None:
        problems.append(f"{label}: `glyph build --json` printed no JSON: {shown(js)}")
    elif report.get("ok") is not False:
        problems.append(f"{label}: `glyph build --json` said ok {report.get('ok')!r}")
    return problems


def check_build_clean() -> list[str]:
    d = project("build-ok", {"main.glyph": LIB})
    text, js, report = build_both(d, d)
    problems = []
    if text.returncode != 0:
        problems.append(f"a clean build failed: {shown(text)}")
    if js.returncode != 0 or not report or report.get("ok") is not True:
        problems.append(f"a clean `build --json` did not say ok: {shown(js)}")
    return problems


def check_build_errors() -> list[str]:
    problems = []
    d = project("build-type", {"main.glyph": 'module main\n\npub fn one() -> number {\n  return "one"\n}\n'})
    problems += expect_failed_build("a Glyph type error", d, d)
    d = project("build-example", {"main.glyph": "module main\n\n@example one() == 2\npub fn one() -> number {\n  return 1\n}\n"})
    problems += expect_failed_build("a failing example", d, d)
    return problems


def nested_tsc_tree() -> pathlib.Path:
    root = scratch("nested")
    write(root / "outer.glyph", "module outer\n\npub fn v() -> int {\n  return 1\n}\n")
    inner = root / "inner"
    write(inner / "package.json", '{ "name": "inner", "private": true, "glyph": {} }\n')
    write(inner / ".types" / "widget.d.ts", 'declare module "widget" {\n  export function spin(turns: number): string;\n}\n')
    write(inner / "main.glyph", 'module main\n\nimport widget { spin }\n\npub fn go() -> string {\n  return spin("two")\n}\n')
    return root


def check_build_nested_tsc() -> list[str]:
    root = nested_tsc_tree()
    problems = expect_failed_build("a nested project's tsc error", root, root, ["--no-test"])
    _, _, report = build_both(root, root, ["--no-test"])
    if report and report.get("tsc") != "failed":
        problems.append(f"a nested project's tsc error: `build --json` said tsc {report.get('tsc')!r}")
    return problems


def check_build_silent_tsc() -> list[str]:
    d = project("silent-tsc", {"main.glyph": LIB})
    bindir = d / "fakebin"
    fake = write(bindir / "tsc", "#!/bin/sh\nexit 1\n")
    fake.chmod(0o755)
    e = env(PATH=f"{bindir}{os.pathsep}{os.environ.get('PATH', '')}")
    return expect_failed_build("a tsc that fails and prints nothing", d, d, ["--no-test"], env=e)


# ---------------------------------------------------------------------------
# the output folder
# ---------------------------------------------------------------------------


def out_project() -> tuple[pathlib.Path, pathlib.Path]:
    d = scratch("outdir")
    write(d / "src" / "main.glyph", LIB)
    (d / "dist").mkdir()
    return d, d / "dist"


def check_out_kept() -> list[str]:
    d, dist = out_project()
    write(dist / "hand.ts", "export const mine = 1\n")
    write(dist / "README.md", "notes\n")
    write(dist / "tsconfig.json", '{ "compilerOptions": {} }\n')
    write(d / "src" / "helper.glyph", "module helper\n\npub fn two() -> number {\n  return 2\n}\n")
    problems = []
    r = glyph(["build", "src", "--out", "dist"], d)
    if r.returncode != 0:
        return [f"a build into a folder with hand-written files failed: {shown(r)}"]
    if not (dist / "helper.ts").exists():
        problems.append("the build did not write helper.ts")
    (d / "src" / "helper.glyph").unlink()
    r = glyph(["build", "src", "--out", "dist"], d)
    if r.returncode != 0:
        problems.append(f"the second build failed: {shown(r)}")
    if (dist / "helper.ts").exists():
        problems.append("the output of a deleted module was left in dist")
    for rel, text in (("hand.ts", "export const mine = 1\n"), ("README.md", "notes\n"), ("tsconfig.json", '{ "compilerOptions": {} }\n')):
        if not (dist / rel).exists() or (dist / rel).read_text() != text:
            problems.append(f"a hand-written dist/{rel} was removed or changed")
    return problems


def check_out_no_overwrite() -> list[str]:
    d, dist = out_project()
    write(dist / "main.ts", "export const mine = 1\n")
    r = glyph(["build", "src", "--out", "dist"], d)
    problems = []
    if r.returncode == 0:
        problems.append(f"a build over a hand-written dist/main.ts exited 0: {shown(r)}")
    if (dist / "main.ts").read_text() != "export const mine = 1\n":
        problems.append("a build overwrote a hand-written dist/main.ts")
    return problems


def link_check(label: str, rel: str, target_is_dir: bool) -> list[str]:
    d, dist = out_project()
    outside = d / "outside"
    outside.mkdir()
    target = outside if target_is_dir else write(outside / "victim", "victim\n")
    (dist / rel).symlink_to(target, target_is_directory=target_is_dir)
    glyph(["build", "src", "--out", "dist"], d)
    if target_is_dir:
        written = sorted(p.name for p in outside.iterdir())
        if written:
            return [f"{label}: the build wrote {written[:4]} into the folder a planted link at dist/{rel} points to"]
    elif target.read_text() != "victim\n":
        return [f"{label}: the build wrote through a link planted at dist/{rel}"]
    return []


def check_out_link_module() -> list[str]:
    return link_check("module output", "main.ts", False)


def check_out_link_map() -> list[str]:
    return link_check("source map", "main.ts.map", False)


def check_out_link_runtime() -> list[str]:
    return link_check("runtime folder", ".glyph-runtime", True)


def check_out_link_tsconfig() -> list[str]:
    return link_check("tsconfig", "tsconfig.json", False)


# ---------------------------------------------------------------------------
# the run cache
# ---------------------------------------------------------------------------


def cache_name() -> str:
    return f"glyph-run-cache-{os.geteuid()}"


def check_cache_private() -> list[str]:
    tmp = scratch("cache-tmp")
    d = project("cache", {"main.glyph": HELLO})
    e = env(TMPDIR=str(tmp))
    problems = []
    r = glyph(["run", "."], d, env=e)
    if r.returncode != 0:
        return [f"`glyph run` failed: {shown(r)}"]
    cache = tmp / cache_name()
    if not cache.is_dir() or cache.is_symlink():
        problems.append(f"no per-user cache folder {cache.name} in TMPDIR")
    elif stat.S_IMODE(cache.stat().st_mode) != 0o700:
        problems.append(f"the cache folder has mode {oct(stat.S_IMODE(cache.stat().st_mode))}, want 0o700")
    write(d / "main.glyph", HELLO.replace("hello from the smoke test", "edited"))
    r = glyph(["run", "."], d, env=e)
    if "edited" not in r.stdout:
        problems.append(f"an edited program ran its old code from the cache: {shown(r)}")
    # A folder of that name that others can write to is closed before use.
    tmp2 = scratch("cache-open")
    open_dir = tmp2 / cache_name()
    open_dir.mkdir()
    open_dir.chmod(0o777)
    glyph(["run", "."], d, env=env(TMPDIR=str(tmp2)))
    if stat.S_IMODE(open_dir.stat().st_mode) != 0o700:
        problems.append(f"a planted cache folder with mode 0o777 was used as it was ({oct(stat.S_IMODE(open_dir.stat().st_mode))})")
    return problems


def check_cache_link() -> list[str]:
    tmp = scratch("cache-link")
    victim = scratch("victim")
    (tmp / cache_name()).symlink_to(victim, target_is_directory=True)
    d = project("cache-link", {"main.glyph": HELLO})
    r = glyph(["run", "."], d, env=env(TMPDIR=str(tmp)))
    problems = []
    if r.returncode != 0 or "hello from the smoke test" not in r.stdout:
        problems.append(f"`glyph run` failed with a link planted at the cache path: {shown(r)}")
    if any(victim.iterdir()):
        problems.append("`glyph run` wrote through a link planted at the cache path")
    return problems


# ---------------------------------------------------------------------------
# fmt
# ---------------------------------------------------------------------------


def check_fmt_file() -> list[str]:
    d = project("fmt", {"x.glyph": UNFORMATTED})
    f = d / "x.glyph"
    problems = []
    r = glyph(["fmt", "--check", "."], d)
    if r.returncode == 0:
        problems.append(f"`fmt --check` passed an unformatted file: {shown(r)}")
    if f.read_text() != UNFORMATTED:
        problems.append("`fmt --check` wrote to the file")
    r = glyph(["fmt", "."], d)
    once = f.read_text()
    if r.returncode != 0 or once == UNFORMATTED:
        problems.append(f"`fmt` did not rewrite an unformatted file: {shown(r)}")
    r = glyph(["fmt", "--check", "."], d)
    if r.returncode != 0:
        problems.append(f"`fmt --check` failed right after `fmt`: {shown(r)}")
    glyph(["fmt", "."], d)
    if f.read_text() != once:
        problems.append("a second `fmt` changed the file again")
    r = glyph(["check", "--no-tsc", "."], d)
    if r.returncode != 0:
        problems.append(f"the formatted file no longer checks: {shown(r)}")
    return problems


def check_fmt_corpus() -> list[str]:
    """`fmt` over a copy of examples/ changes no byte, twice."""
    d = scratch("fmt-corpus")
    copy = d / "examples"
    shutil.copytree(EXAMPLES, copy, ignore=shutil.ignore_patterns("node_modules"))
    files = sorted(copy.rglob("*.glyph"))
    before = {p: p.read_bytes() for p in files}
    problems = []
    for round_ in (1, 2):
        r = glyph(["fmt", "examples"], d, timeout=600)
        if r.returncode != 0:
            problems.append(f"`fmt` over the examples failed in round {round_}: {shown(r)}")
        changed = [str(p.relative_to(d)) for p in files if p.read_bytes() != before[p]]
        if changed:
            problems.append(f"`fmt` round {round_} changed {len(changed)} corpus file(s): {changed[:5]}")
            break
    if len(files) < 100:
        problems.append(f"only {len(files)} .glyph files in the corpus copy; the round trip proves little")
    return problems


def check_fmt_link() -> list[str]:
    d = project("fmt-link", {})
    outside = write(scratch("fmt-outside") / "x.glyph", UNFORMATTED)
    (d / "x.glyph").symlink_to(outside)
    glyph(["fmt", "."], d)
    if outside.read_text() != UNFORMATTED:
        return ["`fmt` rewrote a file outside the tree through a planted link"]
    return []


# ---------------------------------------------------------------------------
# signals
# ---------------------------------------------------------------------------


def group_members(pgid: int) -> list[str]:
    out = subprocess.run(["ps", "-axo", "pid=,pgid=,stat=,command="], capture_output=True, text=True).stdout
    alive = []
    for line in out.splitlines():
        parts = line.split(None, 3)
        if len(parts) >= 3 and parts[1] == str(pgid) and not parts[2].startswith("Z"):
            alive.append(line.strip())
    return alive


def port_open(port: int) -> bool:
    with socket.socket() as s:
        s.settimeout(1)
        return s.connect_ex(("127.0.0.1", port)) == 0


def signal_check(how: str) -> list[str]:
    d = project(f"signal-{how}", {"main.glyph": SERVER})
    # Its own session, so the group is exactly this run: the program and
    # whatever `glyph run` started for it, and nothing of this script.
    proc = subprocess.Popen(
        [str(GLYPH), "run", "."],
        cwd=d,
        env=env(),
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        start_new_session=True,
    )
    pgid = proc.pid
    problems = []
    try:
        deadline = time.monotonic() + 240
        line = ""
        while time.monotonic() < deadline and proc.poll() is None:
            line = proc.stdout.readline()
            if line.startswith("listening on "):
                break
        if not line.startswith("listening on "):
            return [f"the server did not start: exit {proc.poll()}, {proc.stderr.read()[-1500:]}"]
        port = int(line.split()[-1])
        if not port_open(port):
            problems.append("the server's port did not accept a connection")
        if how == "term":
            os.kill(proc.pid, signal.SIGTERM)
        elif how == "int":
            os.kill(proc.pid, signal.SIGINT)
        else:  # Ctrl-C: the terminal signals the whole foreground group
            os.killpg(pgid, signal.SIGINT)
        try:
            code = proc.wait(20)
        except subprocess.TimeoutExpired:
            return [f"SIGNAL {how}: `glyph run` was still running 20s after the signal"]
        want = {"term": 128 + signal.SIGTERM, "int": 128 + signal.SIGINT, "int-group": 128 + signal.SIGINT}[how]
        if code != want:
            problems.append(f"SIG{how}: `glyph run` exited {code}, want the program's {want}")
        time.sleep(1)
        left = group_members(pgid)
        if left:
            problems.append(f"SIG{how}: processes of the run are left behind: {left}")
        if port_open(port):
            problems.append(f"SIG{how}: the program's port {port} still accepts connections")
    finally:
        # The exact group id, never a negative number a `kill` could misread (#434).
        try:
            os.killpg(pgid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        proc.stdout.close()
        proc.stderr.close()
    return problems


# ---------------------------------------------------------------------------


CHECKS: dict[str, Callable[[], list[str]]] = {
    "init-cli": lambda: check_init_template("cli"),
    "init-web": lambda: check_init_template("web"),
    "init-lib": lambda: check_init_template("lib"),
    "init-keeps-edits": check_init_keeps_edits,
    "init-link": check_init_link,
    "run-status": check_run_status,
    "run-refuses": check_run_refuses,
    "run-broken-neighbour": check_run_broken_neighbour,
    "http-status-zero": check_http_status_zero,
    "build-clean": check_build_clean,
    "build-errors": check_build_errors,
    "build-nested-tsc": check_build_nested_tsc,
    "build-silent-tsc": check_build_silent_tsc,
    "out-kept": check_out_kept,
    "out-no-overwrite": check_out_no_overwrite,
    "out-link-module": check_out_link_module,
    "out-link-map": check_out_link_map,
    "out-link-runtime": check_out_link_runtime,
    "out-link-tsconfig": check_out_link_tsconfig,
    "cache-private": check_cache_private,
    "cache-link": check_cache_link,
    "fmt-file": check_fmt_file,
    "fmt-corpus": check_fmt_corpus,
    "fmt-link": check_fmt_link,
    "signal-term": lambda: signal_check("term"),
    "signal-int": lambda: signal_check("int"),
    "signal-int-group": lambda: signal_check("int-group"),
}


def main() -> int:
    global GLYPH, SCRATCH
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--only", action="append", default=[], help="run only this check (repeatable)")
    args = ap.parse_args()
    if os.name != "posix":
        print("the tooling smoke matrix runs on Linux and macOS")
        return 1
    missing = [t for t in ("node", "tsx", "tsc") if shutil.which(t) is None]
    if missing:
        print(f"not on PATH: {', '.join(missing)}. This is a failure, not a skip.")
        return 1
    GLYPH = glyph_bin.resolve().resolve()
    problems: list[str] = []
    for name in sorted(set(KNOWN) - set(CHECKS)):
        problems.append(f"KNOWN names {name}, which is not a check: delete it")
    for name in sorted(set(KNOWN) - LANDED_KNOWN):
        problems.append(f"KNOWN gained {name}: the list only shrinks")
    for name, finding in sorted(KNOWN.items()):
        if not re.search(r"\(G\d+\)$", finding):
            problems.append(f"KNOWN {name} names no gap: end its finding with (GNNN)")
    selected = [n for n in CHECKS if not args.only or n in args.only]
    start = time.monotonic()
    passed = known_failing = 0
    # A short base under /tmp: tsx opens an IPC pipe inside the TMPDIR a check
    # sets, and a Unix socket path is limited to 104 bytes on macOS. The
    # runner's default temp folder plus two nested scratch folders passed it.
    SCRATCH = pathlib.Path(tempfile.mkdtemp(prefix="gts-", dir="/tmp" if os.path.isdir("/tmp") else None))
    (SCRATCH / "tmpdir").mkdir()
    try:
        for name in selected:
            t = time.monotonic()
            try:
                found = CHECKS[name]()
            except Exception as e:  # a crash in a check is a failure of it
                found = [f"the check raised {type(e).__name__}: {e}"]
            took = time.monotonic() - t
            if name in KNOWN:
                if found:
                    known_failing += 1
                    print(f"KNOWN {name:<22} {took:5.1f}s  {KNOWN[name]}")
                else:
                    problems.append(f"{name} passes now: delete it from KNOWN")
                    print(f"FIXED {name:<22} {took:5.1f}s")
                continue
            if found:
                print(f"FAIL  {name:<22} {took:5.1f}s")
                problems += [f"{name}: {p}" for p in found]
            else:
                passed += 1
                print(f"ok    {name:<22} {took:5.1f}s")
    finally:
        shutil.rmtree(SCRATCH, ignore_errors=True)
    print(
        f"\ntooling smoke: {passed} of {len(selected)} checks pass, {known_failing} known failures "
        f"(bar: all pass, {len(KNOWN)} on the known list) ({time.monotonic() - start:.0f}s)"
    )
    if problems:
        print()
        for p in problems:
            print(f"FAIL {p}")
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
