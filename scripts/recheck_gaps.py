#!/usr/bin/env python3
"""Re-run the stored gap probes and stamp the gaps that have not moved.

usage: recheck_gaps.py --binary <glyph> [--gaps G1,G2 | --stale] [--write]

Every open gap in docs/dogfooding-gaps.md carries a "*Reproduced against
0.1.N ...*" stamp, and `check_gaps.py` fails a release when the newest one is
more than five releases old. A probe under `tests/gap-probes/GNNN/` is that
reproduction written down as a program and the facts its output has to show
(the format is in `tests/gap-probes/README.md`). This script runs the probes
and sorts each one into:

  STILL    every expectation held, so the gap reproduces as it did.
  CHANGED  at least one expectation failed. The gap may be fixed or may have
           moved; a person reads the listed differences and decides.
  ERROR    the probe could not run (no `tsc`, an npm install failed, a
           command timed out, the probe file is malformed).

Each probe runs in a fresh copy under the system temp directory, never in the
repository tree. With `--write`, every STILL gap gets its probe's stamp line
appended to its ledger entry, in the same place and form the hand-written
stamps take. A CHANGED or ERROR gap is never stamped, and either one makes the
exit status 1.

`--stale` picks the probes for gaps `check_gaps.py` would flag within the next
`--horizon` releases (default 2), so a release refreshes the ones about to go
stale. With neither `--gaps` nor `--stale`, every probe runs.

A command that runs the `tsc` pass (a `check`, `build` or `run` without
`--no-tsc`, or a fuzz command) needs `tsc` on PATH. Without it the probe is an
ERROR, never a skip, the same as `check_docs_compile.py` and
`fuzz_inference.py`.
"""

from __future__ import annotations

import argparse
import concurrent.futures
import dataclasses
import hashlib
import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time

ROOT = pathlib.Path(__file__).resolve().parent.parent
PROBES = ROOT / "tests" / "gap-probes"
GAPS = ROOT / "docs" / "dogfooding-gaps.md"
FUZZER = ROOT / "scripts" / "fuzz_inference.py"

sys.path.insert(0, str(ROOT / "scripts"))
import check_gaps  # noqa: E402

PROBE_DIR = re.compile(r"^G\d+$")
ANSI = re.compile(r"\x1b\[[0-9;]*[A-Za-z]")
VERSION = re.compile(r"(\d+\.\d+\.\d+)")
PLACEHOLDER = re.compile(r"\{[A-Za-z_]+\}")
DEFAULT_TIMEOUT = 180
KINDS = ("glyph", "fuzz", "script")
TSC_VERBS = ("check", "build", "run")


@dataclasses.dataclass
class Result:
    gap: str
    status: str  # STILL, CHANGED, ERROR
    notes: list[str]
    seconds: float
    stamp: str = ""


# Loading and validating a probe. The gate (check_gap_probes.py) calls this too,
# so the two never disagree on what a well-formed probe is.


def load_probe(folder: pathlib.Path) -> tuple[dict | None, list[str]]:
    """Parse and validate `folder/probe.json`. -> (probe, problems)."""
    problems: list[str] = []
    pj = folder / "probe.json"
    if not pj.exists():
        return None, [f"{folder.name}: no probe.json"]
    try:
        probe = json.loads(pj.read_text())
    except json.JSONDecodeError as e:
        return None, [f"{folder.name}: probe.json does not parse: {e}"]
    if not isinstance(probe, dict):
        return None, [f"{folder.name}: probe.json is not an object"]

    if probe.get("gap") != folder.name:
        problems.append(f"{folder.name}: `gap` is {probe.get('gap')!r}, expected {folder.name!r}")

    stamp = probe.get("stamp")
    if not isinstance(stamp, str) or not stamp.startswith("Reproduced against {version}"):
        problems.append(f"{folder.name}: `stamp` must be a string starting \"Reproduced against {{version}}\"")
    else:
        if PLACEHOLDER.search(stamp.replace("{version}", "")):
            problems.append(f"{folder.name}: `stamp` may hold no placeholder but {{version}}")
        if stamp.endswith("*") or "\n" in stamp:
            problems.append(f"{folder.name}: `stamp` is one line with no `*` around it; the runner adds the emphasis")

    npm = probe.get("npm", {})
    if not isinstance(npm, dict) or not all(
        isinstance(where, str) and isinstance(deps, dict) and deps
        and all(isinstance(k, str) and isinstance(v, str) for k, v in deps.items())
        for where, deps in npm.items()
    ):
        problems.append(f"{folder.name}: `npm` maps a probe folder to {{package: exact version}}")
    else:
        for where in npm:
            if not (folder / where).is_dir() or ".." in pathlib.PurePosixPath(where).parts:
                problems.append(f"{folder.name}: `npm` names {where!r}, which is not a folder of the probe")

    commands = probe.get("commands")
    if not isinstance(commands, list) or not commands:
        problems.append(f"{folder.name}: `commands` must be a non-empty list")
        commands = []
    manifests: set[str] = set()
    for i, c in enumerate(commands):
        where = f"{folder.name}: command {i + 1}"
        if not isinstance(c, dict):
            problems.append(f"{where} is not an object")
            continue
        kind = c.get("kind", "glyph")
        if kind not in KINDS:
            problems.append(f"{where}: unknown kind {kind!r} (allowed: {', '.join(KINDS)})")
        args = c.get("args")
        if not isinstance(args, list) or not args or not all(isinstance(a, str) for a in args):
            problems.append(f"{where}: `args` must be a non-empty list of strings")
        cwd = c.get("cwd", ".")
        if not isinstance(cwd, str) or pathlib.PurePosixPath(cwd).is_absolute() or ".." in pathlib.PurePosixPath(cwd).parts:
            problems.append(f"{where}: `cwd` must be a relative path inside the probe")
        elif not (folder / cwd).is_dir():
            problems.append(f"{where}: `cwd` {cwd!r} is not a folder of the probe")
        elif kind == "glyph":
            manifests.add(cwd)
        if kind == "script" and isinstance(args, list) and args and isinstance(args[0], str):
            script = pathlib.PurePosixPath(args[0])
            if script.is_absolute() or ".." in script.parts or script.suffix != ".py" or not (folder / script).is_file():
                problems.append(f"{where}: a script command's first arg is a .py file of the probe")
        if "stdin" in c and not isinstance(c["stdin"], str):
            problems.append(f"{where}: `stdin` must be a string")
        if "timeout" in c and not isinstance(c["timeout"], int):
            problems.append(f"{where}: `timeout` must be an integer number of seconds")
        exp = c.get("expect")
        if not isinstance(exp, dict):
            problems.append(f"{where}: no `expect` object")
            continue
        unknown = set(exp) - {"exit", "contains", "absent", "matches", "not_matches"}
        if unknown:
            problems.append(f"{where}: unknown expect keys {sorted(unknown)}")
        # A fuzz command's exit status follows the fuzzer's own table of known
        # findings, which is repository data, not compiler behaviour; it may
        # leave `exit` out. Every glyph command states one.
        if not isinstance(exp.get("exit"), int) and not (kind == "fuzz" and "exit" not in exp):
            problems.append(f"{where}: `expect.exit` must be an integer")
        for key in ("contains", "absent", "matches", "not_matches"):
            v = exp.get(key, [])
            if not isinstance(v, list) or not all(isinstance(s, str) and s for s in v):
                problems.append(f"{where}: `expect.{key}` must be a list of non-empty strings")
                continue
            if key in ("matches", "not_matches"):
                for pat in v:
                    try:
                        re.compile(pat)
                    except re.error as e:
                        problems.append(f"{where}: regex {pat!r} does not compile: {e}")
        if not exp.get("contains") and not exp.get("matches"):
            problems.append(f"{where}: expects nothing in the output; name at least one stable fact")

    # Every folder a glyph command runs in is a project: it holds a
    # package.json with a `glyph` key, so the probe never resolves its root from
    # whatever happens to sit above the temp copy.
    for cwd in sorted(manifests):
        pkg = folder / cwd / "package.json"
        name = f"{cwd}/package.json" if cwd != "." else "package.json"
        if not pkg.exists():
            problems.append(f"{folder.name}: no {name}")
            continue
        try:
            if "glyph" not in json.loads(pkg.read_text()):
                problems.append(f"{folder.name}: {name} has no `glyph` key")
        except json.JSONDecodeError:
            # A probe may hold a malformed manifest on purpose (G551).
            if not probe.get("malformed_manifest"):
                problems.append(f"{folder.name}: {name} does not parse (set `malformed_manifest` if that is the point)")
    return (probe if not problems else None), problems


def needs_tsx(probe: dict) -> bool:
    """`glyph run` hands the emitted program to `tsx`."""
    return any(c.get("kind", "glyph") == "glyph" and c["args"][0] == "run" for c in probe.get("commands", []))


def needs_tsc(probe: dict) -> bool:
    for c in probe.get("commands", []):
        if c.get("kind", "glyph") == "fuzz":
            if "--print" not in c["args"]:
                return True
            continue
        args = c["args"]
        if args and args[0] in TSC_VERBS and "--no-tsc" not in args:
            return True
    return False


def all_probe_dirs() -> list[pathlib.Path]:
    if not PROBES.exists():
        return []
    return sorted((p for p in PROBES.iterdir() if p.is_dir() and PROBE_DIR.match(p.name)),
                  key=lambda p: int(p.name[1:]))


# npm dependencies: installed once per distinct set into a cache outside the
# repository, then linked into each probe copy. Probes run in parallel and two
# of them can share a set, so one lock keeps them from installing into the same
# folder at once.
NPM_LOCK = threading.Lock()


def npm_modules(deps: dict[str, str], cache: pathlib.Path) -> pathlib.Path:
    with NPM_LOCK:
        return _npm_modules(deps, cache)


def _npm_modules(deps: dict[str, str], cache: pathlib.Path) -> pathlib.Path:
    key = hashlib.sha256(json.dumps(deps, sort_keys=True).encode()).hexdigest()[:16]
    home = cache / key
    nm = home / "node_modules"
    if (home / ".complete").exists():
        return nm
    home.mkdir(parents=True, exist_ok=True)
    (home / "package.json").write_text(json.dumps(
        {"name": "gap-probe-deps", "private": True, "dependencies": deps}, indent=1))
    r = subprocess.run(["npm", "install", "--no-audit", "--no-fund", "--loglevel=error"],
                       cwd=home, capture_output=True, text=True, timeout=600)
    if r.returncode != 0:
        raise RuntimeError(f"npm install {deps} failed:\n{r.stdout}{r.stderr}")
    (home / ".complete").write_text("")
    return nm


# Running one probe.


def check_expect(out: str, code: int, exp: dict) -> list[str]:
    diffs = []
    if "exit" in exp and code != exp["exit"]:
        diffs.append(f"exit code: expected {exp['exit']}, got {code}")
    for s in exp.get("contains", []):
        if s not in out:
            diffs.append(f"missing from output: {s!r}")
    for s in exp.get("absent", []):
        if s in out:
            diffs.append(f"now present in output: {s!r}")
    for pat in exp.get("matches", []):
        if not re.search(pat, out, re.M):
            diffs.append(f"no line matches /{pat}/")
    for pat in exp.get("not_matches", []):
        if re.search(pat, out, re.M):
            diffs.append(f"a line now matches /{pat}/")
    return diffs


def excerpt(out: str, limit: int = 30) -> str:
    lines = out.rstrip("\n").split("\n")
    if len(lines) > limit:
        lines = lines[:limit] + [f"... ({len(lines) - limit} more lines)"]
    return "\n".join("      | " + line for line in lines)


def run_probe(folder: pathlib.Path, binary: pathlib.Path, version: str,
              npm_cache: pathlib.Path, keep: bool) -> Result:
    started = time.time()
    gap = folder.name
    probe, problems = load_probe(folder)
    if probe is None:
        return Result(gap, "ERROR", problems, 0.0)
    if needs_tsc(probe) and shutil.which("tsc") is None:
        return Result(gap, "ERROR", ["tsc is not on PATH, and this probe runs the tsc pass"], 0.0)
    if needs_tsx(probe) and shutil.which("tsx") is None:
        return Result(gap, "ERROR", ["tsx is not on PATH, and this probe runs `glyph run`"], 0.0)

    work = pathlib.Path(tempfile.mkdtemp(prefix=f"gap-probe-{gap}-"))
    tree = work / gap
    try:
        shutil.copytree(folder, tree, ignore=shutil.ignore_patterns("probe.json", "node_modules", ".types"))
        for where, deps in probe.get("npm", {}).items():
            try:
                nm = npm_modules(deps, npm_cache)
            except (RuntimeError, subprocess.TimeoutExpired) as e:
                return Result(gap, "ERROR", [str(e)], time.time() - started)
            (tree / where / "node_modules").symlink_to(nm, target_is_directory=True)

        env = dict(os.environ)
        env["NO_COLOR"] = "1"
        env["GLYPH_BIN"] = str(binary)
        env["TMPDIR"] = str(work)
        notes: list[str] = []
        changed = False
        for i, c in enumerate(probe["commands"]):
            kind = c.get("kind", "glyph")
            if kind == "fuzz":
                argv = [sys.executable, str(FUZZER), *c["args"]]
            elif kind == "script":
                argv = [sys.executable, "-I", str(tree / c["args"][0]), *c["args"][1:]]
                env["GLYPH_REPO"] = str(ROOT)
            else:
                argv = [str(binary), *c["args"]]
            label = {"fuzz": "fuzz_inference.py ", "script": "python3 "}.get(kind, "glyph ") + " ".join(c["args"])
            try:
                r = subprocess.run(argv, cwd=tree / c.get("cwd", "."), input=c.get("stdin"),
                                   capture_output=True, text=True, env=env,
                                   timeout=c.get("timeout", DEFAULT_TIMEOUT))
            except subprocess.TimeoutExpired:
                return Result(gap, "ERROR", [f"command {i + 1} timed out: {label}"], time.time() - started)
            except OSError as e:
                return Result(gap, "ERROR", [f"command {i + 1} could not start: {e}"], time.time() - started)
            out = ANSI.sub("", r.stdout + r.stderr).replace(str(tree), "<probe>").replace(str(work), "<tmp>")
            diffs = check_expect(out, r.returncode, c["expect"])
            if diffs:
                changed = True
                notes.append(f"command {i + 1}: {label}")
                notes.extend("    " + d for d in diffs)
                notes.append("    output:\n" + excerpt(out))
        stamp = "*" + probe["stamp"].replace("{version}", version) + "*"
        return Result(gap, "CHANGED" if changed else "STILL", notes, time.time() - started, stamp)
    finally:
        if keep:
            print(f"  kept {tree}", file=sys.stderr)
        else:
            shutil.rmtree(work, ignore_errors=True)


# Selecting probes.


def newest_stamps(text: str) -> dict[int, tuple[int, int, int] | None]:
    blocks = check_gaps.entry_blocks(text)
    out = {}
    for n, block in blocks.items():
        stamps = [tuple(int(g) for g in m.groups()) for m in check_gaps.REPRODUCED.finditer(block)]
        out[n] = max(stamps) if stamps else None
    return out


def open_gaps(text: str) -> set[int]:
    status: dict[int, str] = {}
    for num, marker in check_gaps.ENTRY.findall(text):
        status.setdefault(int(num), check_gaps.marker_word(marker or ""))
    return {n for n, w in status.items() if not w}


def stale_soon(text: str, horizon: int) -> list[int]:
    """Open gaps check_gaps.py would flag at any release up to `horizon` ahead."""
    cur = check_gaps.current_version()
    floor = (cur[0], cur[1], max(0, cur[2] + horizon - check_gaps.STALE_AFTER))
    stamps = newest_stamps(text)
    return sorted(n for n in open_gaps(text) if stamps.get(n) is None or stamps[n] < floor)


# Writing stamps, in the place and form the hand-written ones take: an indented
# paragraph of its own at the end of the entry `- **GNNN.`.


def insert_stamps(stamps: dict[str, str]) -> list[str]:
    lines = GAPS.read_text().split("\n")
    problems = []
    for gap, stamp in stamps.items():
        start = next((i for i, l in enumerate(lines) if l.startswith(f"- **{gap}.")), None)
        if start is None:
            problems.append(f"{gap}: no `- **{gap}.` entry to stamp")
            continue
        end = next((i for i in range(start + 1, len(lines))
                    if lines[i].startswith("- **G") or lines[i].startswith("#")), len(lines))
        if any(lines[i].strip() == stamp for i in range(start, end)):
            continue
        j = end
        while lines[j - 1].strip() == "":
            j -= 1
        lines[j:j] = ["", "  " + stamp]
    GAPS.write_text("\n".join(lines))
    return problems


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--binary", required=True, type=pathlib.Path, help="the glyph compiler to probe")
    sel = ap.add_mutually_exclusive_group()
    sel.add_argument("--gaps", help="comma-separated gap numbers, e.g. G328,G344")
    sel.add_argument("--stale", action="store_true",
                     help="the gaps check_gaps.py would flag within --horizon releases")
    ap.add_argument("--horizon", type=int, default=2)
    ap.add_argument("--write", action="store_true", help="stamp every STILL gap in the ledger")
    ap.add_argument("--jobs", type=int, default=min(4, os.cpu_count() or 1))
    ap.add_argument("--keep", action="store_true", help="keep each probe's temp copy and print its path")
    ap.add_argument("--npm-cache", type=pathlib.Path,
                    default=pathlib.Path(tempfile.gettempdir()) / "glyph-gap-probe-npm",
                    help="where npm dependency sets are installed (outside the repository)")
    args = ap.parse_args()

    binary = args.binary.absolute() if args.binary.exists() else None
    if binary is None:
        print(f"no compiler at {args.binary}")
        return 1
    v = subprocess.run([str(binary), "--version"], capture_output=True, text=True)
    m = VERSION.search(v.stdout + v.stderr)
    if v.returncode != 0 or not m:
        print(f"{binary} --version did not print a version:\n{v.stdout}{v.stderr}")
        return 1
    version = m.group(1)

    dirs = {p.name: p for p in all_probe_dirs()}
    text = GAPS.read_text()
    if args.gaps:
        wanted = [g.strip().upper() for g in args.gaps.split(",") if g.strip()]
        missing = [g for g in wanted if g not in dirs]
        if missing:
            print(f"no probe for {', '.join(missing)} under {PROBES.relative_to(ROOT)}")
            return 1
        chosen = [dirs[g] for g in wanted]
    elif args.stale:
        soon = stale_soon(text, args.horizon)
        chosen = [dirs[f"G{n}"] for n in soon if f"G{n}" in dirs]
        without = [f"G{n}" for n in soon if f"G{n}" not in dirs]
        print(f"{len(soon)} open gap(s) go stale within {args.horizon} release(s); "
              f"{len(chosen)} have probes.")
        if without:
            print(f"  without a probe (re-check by hand): {', '.join(without)}")
    else:
        chosen = list(dirs.values())

    print(f"probing {len(chosen)} gap(s) with {binary} ({version})\n")
    started = time.time()
    with concurrent.futures.ThreadPoolExecutor(max_workers=max(1, args.jobs)) as pool:
        results = list(pool.map(lambda d: run_probe(d, binary, version, args.npm_cache, args.keep), chosen))
    elapsed = time.time() - started

    for r in results:
        print(f"{r.status:8} {r.gap:6} ({r.seconds:.1f}s)")
        for n in r.notes:
            print(f"    {n}")
    still = [r for r in results if r.status == "STILL"]
    bad = [r for r in results if r.status != "STILL"]
    print(f"\n{len(still)} still, {sum(r.status == 'CHANGED' for r in results)} changed, "
          f"{sum(r.status == 'ERROR' for r in results)} error, in {elapsed:.0f}s")

    if args.write and still:
        problems = insert_stamps({r.gap: r.stamp for r in still})
        for p in problems:
            print(f"  {p}")
        print(f"stamped {len(still) - len(problems)} gap(s) in {GAPS.relative_to(ROOT)}; "
              f"run scripts/check_gaps.py next.")
        if problems:
            return 1
    if bad:
        print("CHANGED and ERROR gaps were not stamped. Read each one: a gap that moved needs a "
              "note in its entry and a new probe, not a fresh stamp.")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
