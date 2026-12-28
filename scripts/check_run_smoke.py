#!/usr/bin/env python3
"""A scaffolded project with two modules and examples runs the way a user runs it.

The release measurement runs `glyph check` over the apps and never starts a
program the way a new user does. So it missed G884: from 0.1.108 to 0.1.274, a
bare `glyph run` (and `npm start`, which is `glyph run --`) failed with E0104
in any project whose `main` imported a module carrying an `@example`. `glyph
run src`, `glyph check` and `glyph build` all passed on the same project.

This runs `glyph init`, adds a module `a` with an `@example`, gives `main` an
`@example` that reaches `a`, then runs bare `glyph run` and `npm start` in the
project folder. Both must exit 0, pass both examples and print the program's
line.

The line also carries a `match` whose value falls past a nested pattern to
`else`. From 0.1.34 to 0.1.277 that program built clean and threw
"non-exhaustive match" when it ran (G890), so the run itself has to reach it. `npm start` finds the binary under test first on `PATH`, since the
project has no `npm install`.

It fails rather than skips when `tsx`, `tsc` or `npm` is missing, because a
skipped run reads like a passing one in a CI log.

    python3 scripts/check_run_smoke.py
    GLYPH_BIN=path/to/glyph python3 scripts/check_run_smoke.py
"""

from __future__ import annotations

import os
import pathlib
import shutil
import subprocess
import sys
import tempfile

import glyph_bin

MODULE_A = """module a

@example one() == 1
pub fn one() -> number {
  return 1
}
"""

MAIN = """module main

import std/io
import a

@example two() == 2
pub fn two() -> number {
  return a.one() + 1
}

fn pick(o: Option<string>) -> string {
  return match o {
    Some("a") => "first",
    else => "other",
  }
}

fn main(argv: Array<string>) -> number {
  let picked = pick(Some("b"))
  io.println("one is ${a.one()}, two is ${two()}, b is ${picked}")
  return 0
}
"""

PRINTED = "one is 1, two is 2, b is other"
PASSED = "2 example(s) passed."


def run(label: str, cmd: list[str], cwd: pathlib.Path, env: dict[str, str]) -> list[str]:
    """Run one spelling and return what is wrong with its result."""
    try:
        r = subprocess.run(cmd, capture_output=True, text=True, cwd=cwd, env=env, timeout=300)
    except subprocess.TimeoutExpired:
        return [f"{label} did not finish in 300s"]
    problems = []
    if r.returncode != 0:
        problems.append(f"{label} exited {r.returncode}")
    if PRINTED not in r.stdout:
        problems.append(f"{label} did not print {PRINTED!r}")
    if PASSED not in r.stderr:
        problems.append(f"{label} did not report {PASSED!r}")
    if problems:
        problems.append("    stdout: " + r.stdout.strip().replace("\n", "\n            "))
        problems.append("    stderr: " + r.stderr.strip().replace("\n", "\n            "))
    return problems


def main() -> int:
    glyph = glyph_bin.resolve().resolve()
    missing = [tool for tool in ("tsx", "tsc", "npm") if shutil.which(tool) is None]
    if missing:
        print(f"not on PATH: {', '.join(missing)}. `glyph run` needs tsx and tsc, and")
        print("`npm start` needs npm. This is a failure, not a skip.")
        return 1

    with tempfile.TemporaryDirectory() as tmp:
        root = pathlib.Path(tmp)
        r = subprocess.run(
            [str(glyph), "init", "smoke"], capture_output=True, text=True, cwd=root
        )
        if r.returncode != 0:
            print("`glyph init` failed:")
            print(r.stdout + r.stderr)
            return 1
        proj = root / "smoke"
        (proj / "src" / "a.glyph").write_text(MODULE_A)
        (proj / "src" / "main.glyph").write_text(MAIN)

        # `npm start` runs `glyph run --` and finds `glyph` on PATH.
        bindir = root / "bin"
        bindir.mkdir()
        (bindir / "glyph").symlink_to(glyph)
        env = dict(os.environ)
        env["PATH"] = f"{bindir}{os.pathsep}{env.get('PATH', '')}"

        problems = run("bare `glyph run`", [str(glyph), "run"], proj, env)
        problems += run("`npm start`", ["npm", "start", "--silent"], proj, env)

    if problems:
        print("a scaffolded project with two modules and examples does not run:")
        for p in problems:
            print(f"  {p}")
        return 1
    print(
        f"run smoke OK: in a scaffolded project with two modules, bare `glyph run` "
        f"and `npm start` each passed 2 examples and printed {PRINTED!r}."
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
