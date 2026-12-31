"""Shared by the two run-time stdlib suites: the runners and the known-failure list.

`check_stdlib_runtime.py` (suite 2, every documented `std` function run under
node) and `check_stdlib_security.py` (suite 4, the security checklist) run the
same two kinds of test:

- Glyph programs whose `@example` tests run under `glyph build`, and
- TypeScript files under `tsx --test` that import the runtime straight from
  `glyph-compiler/runtime/std/`, for what an example cannot reach (sockets,
  servers, a fake clock, a planted symlink).

A test of a behaviour that does not hold today is a known failure, in one of
two shapes. A Glyph one is its own project under `<suite>/known/<slug>/`, whose
build must fail on an example. A TypeScript one is a `known("<slug>", ...)`
call (see `tests/stdlib-runtime/ts/harness.ts`), which passes while its body
fails. Each suite lists its slugs in `<suite>/known-failures.json`, each with
the finding it reproduces. The list only shrinks: the checker holds it under the
set it landed with, and fails on a slug in the tests the list does not name, on
an entry no test carries, and on a known failure that now passes.
"""

from __future__ import annotations

import json
import pathlib
import re
import shutil
import subprocess
import tempfile

ROOT = pathlib.Path(__file__).resolve().parent.parent
TS_KNOWN = re.compile(r"""\bknown\(\s*["']([a-z0-9-]+)["']""")
EXAMPLES_PASSED = re.compile(r"(\d+) example\(s\) passed")
TS_COUNTS = re.compile(r"^# (pass|fail) (\d+)$", re.M)


def ts_known_slugs(ts_dir: pathlib.Path) -> dict[str, list[str]]:
    """slug -> the TypeScript files that carry a `known(slug, ...)` test."""
    out: dict[str, list[str]] = {}
    for f in sorted(ts_dir.glob("*.test.ts")):
        for slug in TS_KNOWN.findall(f.read_text()):
            out.setdefault(slug, []).append(f.name)
    return out


def glyph_known_slugs(known_dir: pathlib.Path) -> list[str]:
    if not known_dir.is_dir():
        return []
    return sorted(p.name for p in known_dir.iterdir() if (p / "src").is_dir())


def check_known_list(
    suite: pathlib.Path,
    found: set[str],
    landed: frozenset[str],
) -> list[str]:
    """Problems with `<suite>/known-failures.json` against the tests and the ceiling."""
    problems: list[str] = []
    listed = json.loads((suite / "known-failures.json").read_text())
    names = set(listed)
    for slug in sorted(found - names):
        problems.append(f"known failure `{slug}` is in a test but not in known-failures.json")
    for slug in sorted(names - found):
        problems.append(f"known-failures.json lists `{slug}`, which no test carries any more: delete the entry")
    for slug in sorted(names - landed):
        problems.append(
            f"known-failures.json gained `{slug}`: the list only shrinks. File the finding and fix it, "
            "or record the ruling that makes it a non-failure"
        )
    for slug, entry in listed.items():
        if not isinstance(entry, dict) or not entry.get("finding"):
            problems.append(f"known-failures.json entry `{slug}` names no finding")
        elif not re.fullmatch(r"G\d+", str(entry.get("gap", ""))):
            problems.append(f"known-failures.json entry `{slug}` names no gap (`\"gap\": \"GNNN\"`)")
    return problems


def build_examples(binary: pathlib.Path, project: pathlib.Path, timeout: int = 600) -> tuple[int, str]:
    """`glyph build src` in `project`, running every example. (exit code, output)."""
    with tempfile.TemporaryDirectory(prefix="glyph-stdlib-suite-") as out:
        proc = subprocess.run(
            [str(binary), "build", "src", "--out", out],
            cwd=project,
            capture_output=True,
            text=True,
            timeout=timeout,
        )
    return proc.returncode, proc.stdout + proc.stderr


def run_glyph_known(binary: pathlib.Path, project: pathlib.Path) -> str | None:
    """None when the known failure still fails on an example; else what changed."""
    code, out = build_examples(binary, project)
    if code == 0:
        return "passes now: delete the project and its known-failures.json entry, and move the case into the main suite"
    if "example failed" not in out and "example(s) failed" not in out:
        return "no longer fails on an example (a compile error, or a different failure):\n" + out[-2000:]
    return None


def run_ts(files: list[pathlib.Path], timeout_s: int) -> tuple[bool, int, int, str]:
    """`tsx --test` over the files. (ok, passed, failed, output tail)."""
    tsx = shutil.which("tsx")
    if tsx is None:
        return False, 0, 0, "tsx is not on PATH: the TypeScript half cannot run"
    passed = failed = 0
    tails: list[str] = []
    ok = True
    for f in files:
        try:
            proc = subprocess.run(
                [tsx, "--test", "--test-timeout=20000", str(f)],
                cwd=f.parent,
                capture_output=True,
                text=True,
                timeout=timeout_s,
            )
        except subprocess.TimeoutExpired:
            ok = False
            tails.append(f"{f.name}: did not finish in {timeout_s}s (a handle left open, or a hang)")
            continue
        counts = dict((k, int(v)) for k, v in TS_COUNTS.findall(proc.stdout))
        passed += counts.get("pass", 0)
        failed += counts.get("fail", 0)
        if proc.returncode != 0:
            ok = False
            failing = [l for l in proc.stdout.splitlines() if l.startswith("not ok")]
            tails.append(f"{f.name}: exit {proc.returncode}\n" + "\n".join(failing) + "\n" + proc.stdout[-3000:] + proc.stderr[-1500:])
    return ok, passed, failed, "\n".join(tails)
