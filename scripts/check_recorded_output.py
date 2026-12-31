#!/usr/bin/env python3
"""Suite 5: every program the project runs prints what its record says.

The apps under `examples/apps/` were measured with `glyph check`, which never
starts a program, so a program could build clean and print the wrong thing.
This gate runs them and compares what they print with a record.

There are two kinds of record.

- **Run transcripts**, in `tests/recorded-output/`. `cases.json` lists each run:
  the program, its arguments, its standard input, and any fixture files it
  reads. `expected/<case>.out` is the transcript: the command, its standard
  output, its standard error with the compiler's own lines taken out, and its
  exit status. Each case runs twice, under `glyph run` (which type-checks with
  `tsc`) and under `glyph run --no-tsc`, each in a fresh copy of the program in
  a temporary directory. Both runs must match the record byte for byte.
- **`@example` tests.** An example is a recorded result (`f(x) == y`).
  `examples.json` records how many examples `glyph check` runs in each project:
  the `examples/` tree as a whole and each app. Both `glyph check` and
  `glyph check --no-tsc` must run that many, with none failing, so an example
  that stops running is a difference too.

Every program with a `main` under `examples/` must have at least one run
transcript, or be named in `unrecorded.json` with the reason it has none (a
server that runs until stopped, a browser app). That list only shrinks:
`LANDED_UNRECORDED` is the set it landed with.

A run that differs from its record fails, unless `known-differences.json`
names the case with the finding it reproduces. That list only shrinks too
(`LANDED_KNOWN`), and an entry whose case now matches fails until it is
deleted. The bar is zero differences and an empty known list.

Usage:
    python3 scripts/check_recorded_output.py              # everything
    python3 scripts/check_recorded_output.py --only csvql-explain
    python3 scripts/check_recorded_output.py --no-examples   # run transcripts only
    python3 scripts/check_recorded_output.py --record     # write the records that are missing
    python3 scripts/check_recorded_output.py --show NAME  # print what a case prints now

`--record` writes a transcript only for a case with no record, from the
binary under test. Read the program before committing one: a record says the
output is right.
"""

from __future__ import annotations

import argparse
import json
import os
import pathlib
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time

import glyph_bin

ROOT = pathlib.Path(__file__).resolve().parent.parent
EXAMPLES = ROOT / "examples"
SUITE = ROOT / "tests" / "recorded-output"
CASES = SUITE / "cases.json"
EXPECTED = SUITE / "expected"
FIXTURES = SUITE / "fixtures"
UNRECORDED = SUITE / "unrecorded.json"
KNOWN = SUITE / "known-differences.json"
EXAMPLE_COUNTS = SUITE / "examples.json"

MODES = {"tsc": [], "no-tsc": ["--no-tsc"]}

# The programs with no run transcript as the list landed. Never add to this set.
LANDED_UNRECORDED = frozenset(
    {
        "05_rest_api",
        "apps/shortlink",
        "apps/tasks",
        "apps/todo",
        "apps/watchrun",
        "apps/webhook_ingress",
    }
)

# The cases known to differ from their record as the list landed. Never add to
# this set.
LANDED_KNOWN = frozenset({"intake-sample"})

MAIN_FN = re.compile(r"^(?:pub )?(?:async )?fn main\(", re.M)
EXAMPLES_PASSED = re.compile(r"(\d+) example\(s\) passed")
# The compiler's own lines on standard error: its summary lines, and each
# rendered diagnostic, which starts `[E0106] Warning:` and ends on the
# box-drawing line that closes it.
OWN_LINE = re.compile(r"^glyph (?:run|check|build): ")
DIAG_START = re.compile(r"^\[[EW]\d{4}\] ")
DIAG_END = re.compile(r"^\s*─+╯\s*$")
NODE_NOISE = (
    re.compile(r"^\(node:\d+\) ExperimentalWarning: "),
    re.compile(r"^\(Use `node --trace-warnings \.\.\.` to show where the warning was created\)$"),
)


def runnable_programs() -> list[str]:
    """Every program under examples/ with a `main`, as `apps/<name>` or a file stem."""
    out = []
    for app in sorted((EXAMPLES / "apps").iterdir()):
        main = app / "main.glyph"
        if main.is_file() and MAIN_FN.search(main.read_text()):
            out.append(f"apps/{app.name}")
    for f in sorted(EXAMPLES.glob("*.glyph")):
        if MAIN_FN.search(f.read_text()):
            out.append(f.stem)
    return out


def load_cases() -> list[dict]:
    cases = json.loads(CASES.read_text())
    seen = set()
    for c in cases:
        if c["name"] in seen:
            raise SystemExit(f"cases.json names {c['name']} twice")
        seen.add(c["name"])
    return cases


def program_of(case: dict) -> str:
    return case["program"]


def stage(case: dict, into: pathlib.Path) -> tuple[pathlib.Path, str]:
    """Copy the case's program into `into` laid out as the repo is.

    Returns (the directory to run in, the path `glyph run` is given). The copy
    keeps `examples/apps/<name>` so programs that name their files from the
    repository root (`examples/apps/csvql/catalog.json`) find them.
    """
    program = program_of(case)
    if program.startswith("apps/"):
        name = program.split("/", 1)[1]
        src = EXAMPLES / "apps" / name
        dst = into / "examples" / "apps" / name
        shutil.copytree(src, dst, ignore=shutil.ignore_patterns("node_modules"))
        if (src / "node_modules").is_dir():
            (dst / "node_modules").symlink_to(src / "node_modules", target_is_directory=True)
        project, entry = dst, f"examples/apps/{name}"
    else:
        dst = into / "examples"
        dst.mkdir(parents=True)
        for f in EXAMPLES.glob("*.glyph"):
            shutil.copy2(f, dst / f.name)
        # `.types` holds the React stub the tree's React example builds against.
        for extra in ("corpus", ".types"):
            shutil.copytree(EXAMPLES / extra, dst / extra)
        project, entry = dst, f"examples/{program}.glyph"
    if case.get("fixtures"):
        fix = FIXTURES / case["fixtures"]
        shutil.copytree(fix, project, dirs_exist_ok=True)
    if case.get("cwd") == "project":
        rel = entry if program.startswith("apps/") else f"{program}.glyph"
        return project, ("." if program.startswith("apps/") else rel)
    return into, entry


def filter_stderr(text: str) -> str:
    keep = []
    in_diag = False
    for line in text.splitlines():
        if in_diag:
            if DIAG_END.match(line):
                in_diag = False
            continue
        if DIAG_START.match(line):
            in_diag = True
            continue
        if OWN_LINE.match(line) or any(p.match(line) for p in NODE_NOISE):
            continue
        keep.append(line)
    # Blank lines the diagnostics leave behind carry nothing.
    while keep and not keep[0].strip():
        keep.pop(0)
    while keep and not keep[-1].strip():
        keep.pop()
    return "\n".join(keep)


def normalize(text: str, case: dict, tmp: pathlib.Path) -> str:
    for p in {str(tmp), str(tmp.resolve())}:
        text = text.replace(p, "<ROOT>")
    for pattern, repl in case.get("normalize", []):
        text = re.sub(pattern, repl, text, flags=re.M)
    return text


def run_case(binary: pathlib.Path, case: dict, mode: str, scratch: pathlib.Path) -> str:
    """The transcript the case produces now under `mode`."""
    tmp = pathlib.Path(tempfile.mkdtemp(prefix=f"{case['name']}-{mode}-", dir=scratch))
    cwd, entry = stage(case, tmp)
    env = dict(os.environ)
    env.update(
        {
            "NO_COLOR": "1",
            "TZ": "UTC",
            "LANG": "C",
            "LC_ALL": "C",
            # The run cache goes in the temp directory; keep it out of the
            # machine's own, so the gate leaves nothing behind.
            "TMPDIR": str(scratch / "tmpdir"),
        }
    )
    env.pop("FORCE_COLOR", None)
    (scratch / "tmpdir").mkdir(exist_ok=True)
    parts = []
    for step in case["steps"]:
        args = step.get("args", [])
        cmd = [str(binary), "run", *MODES[mode], entry]
        if args:
            cmd += ["--", *args]
        shown = " ".join(["glyph", "run", entry] + (["--", *args] if args else []))
        proc = subprocess.Popen(
            cmd,
            cwd=cwd,
            env=env,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            start_new_session=True,
        )
        timeout = step.get("timeout", 120)
        try:
            out, err = proc.communicate(step.get("stdin", ""), timeout=timeout)
            status = str(proc.returncode)
        except subprocess.TimeoutExpired:
            os.killpg(proc.pid, signal.SIGKILL)
            out, err = proc.communicate()
            status = f"timeout after {timeout}s"
        block = [f"$ {shown}"]
        if out:
            block.append(out.rstrip("\n"))
        err = filter_stderr(err)
        if err:
            block.append("--- stderr")
            block.append(err)
        block.append(f"--- exit {status}")
        parts.append(normalize("\n".join(block), case, tmp))
    shutil.rmtree(tmp, ignore_errors=True)
    return "\n\n".join(parts) + "\n"


def diff_text(want: str, got: str) -> str:
    import difflib

    lines = list(difflib.unified_diff(want.splitlines(), got.splitlines(), "record", "now", lineterm="", n=2))
    if len(lines) > 60:
        lines = lines[:60] + [f"... {len(lines) - 60} more diff lines"]
    return "\n".join(lines)


def check_lists(cases: list[dict], programs: list[str]) -> list[str]:
    problems = []
    unrecorded = json.loads(UNRECORDED.read_text())
    known = json.loads(KNOWN.read_text())
    covered = {program_of(c) for c in cases}
    for p in programs:
        if p not in covered and p not in unrecorded:
            problems.append(f"{p} has a main and no run transcript: add a case to cases.json")
    for p, reason in unrecorded.items():
        if p not in programs:
            problems.append(f"unrecorded.json names {p}, which is not a program under examples/: delete the entry")
        elif p in covered:
            problems.append(f"unrecorded.json names {p}, which now has a case: delete the entry")
        if p not in LANDED_UNRECORDED:
            problems.append(f"unrecorded.json gained {p}: the list only shrinks")
        if not reason:
            problems.append(f"unrecorded.json names {p} with no reason")
    names = {c["name"] for c in cases}
    for n, entry in known.items():
        if n not in names:
            problems.append(f"known-differences.json names {n}, which is not a case: delete the entry")
        if n not in LANDED_KNOWN:
            problems.append(f"known-differences.json gained {n}: the list only shrinks")
        if not isinstance(entry, dict) or not entry.get("finding"):
            problems.append(f"known-differences.json entry {n} names no finding")
        elif not re.fullmatch(r"G\d+", str(entry.get("gap", ""))):
            problems.append(f"known-differences.json entry {n} names no gap (`\"gap\": \"GNNN\"`)")
    for c in cases:
        if program_of(c) not in programs:
            problems.append(f"case {c['name']} runs {program_of(c)}, which is not a program under examples/")
    return problems


def example_projects() -> list[str]:
    return ["examples"] + [p for p in runnable_programs() if p.startswith("apps/")] + [
        f"apps/{a.name}"
        for a in sorted((EXAMPLES / "apps").iterdir())
        if a.is_dir() and not (a / "main.glyph").is_file()
    ]


def count_examples(binary: pathlib.Path, project: str, mode: str) -> tuple[int | None, list[str]]:
    path = "examples" if project == "examples" else f"examples/{project}"
    proc = subprocess.run(
        [str(binary), "check", "--json", *MODES[mode], path],
        cwd=ROOT,
        capture_output=True,
        text=True,
        timeout=600,
        env={**os.environ, "NO_COLOR": "1"},
    )
    try:
        report = json.loads(proc.stdout)
    except json.JSONDecodeError:
        return None, [f"`glyph check --json {' '.join(MODES[mode])} {path}` printed no JSON:\n{proc.stderr[-2000:]}"]
    problems = []
    ex = report.get("examples", {})
    if not report.get("ok") or proc.returncode != 0:
        problems.append(
            f"`glyph check {' '.join(MODES[mode])} {path}` failed (exit {proc.returncode}, "
            f"{report.get('errors')} error(s))"
        )
    if ex.get("failures"):
        problems.append(f"{path} [{mode}]: {len(ex['failures'])} example(s) failed: {json.dumps(ex['failures'])[:1500]}")
    if not ex.get("ran"):
        problems.append(f"{path} [{mode}]: the examples did not run")
    return ex.get("total"), problems


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--only", action="append", default=[], help="run only this case (repeatable)")
    ap.add_argument("--no-examples", action="store_true", help="skip the @example counts")
    ap.add_argument("--record", action="store_true", help="write the records that are missing")
    ap.add_argument("--show", metavar="NAME", help="print what a case prints now, under tsc")
    args = ap.parse_args()

    binary = glyph_bin.resolve().resolve()
    start = time.monotonic()
    cases = load_cases()
    programs = runnable_programs()
    problems = check_lists(cases, programs)
    known = json.loads(KNOWN.read_text())
    scratch = pathlib.Path(tempfile.mkdtemp(prefix="glyph-recorded-"))
    try:
        if args.show:
            [case] = [c for c in cases if c["name"] == args.show]
            sys.stdout.write(run_case(binary, case, "tsc", scratch))
            return 0

        selected = [c for c in cases if not args.only or c["name"] in args.only]
        matched = differed = 0
        for case in selected:
            record = EXPECTED / f"{case['name']}.out"
            if not record.exists():
                if args.record:
                    record.write_text(run_case(binary, case, "tsc", scratch))
                    print(f"recorded {record.relative_to(ROOT)}: read it against the program before committing")
                else:
                    problems.append(f"case {case['name']} has no record at {record.relative_to(ROOT)}")
                continue
            want = record.read_text()
            results = {mode: run_case(binary, case, mode, scratch) for mode in case.get("modes", list(MODES))}
            bad = {mode: got for mode, got in results.items() if got != want}
            if case["name"] in known:
                if not bad:
                    problems.append(
                        f"case {case['name']} matches its record now: delete its known-differences.json entry"
                    )
                else:
                    differed += 1
                continue
            if bad:
                differed += 1
                for mode, got in bad.items():
                    problems.append(f"case {case['name']} [{mode}] differs from its record:\n{diff_text(want, got)}")
            else:
                matched += 1
        for name in sorted({r.stem for r in EXPECTED.glob("*.out")} - {c["name"] for c in cases}):
            problems.append(f"expected/{name}.out belongs to no case: delete it")

        if not args.no_examples and not args.only:
            recorded = json.loads(EXAMPLE_COUNTS.read_text()) if EXAMPLE_COUNTS.exists() else {}
            projects = example_projects()
            fresh = {}
            for project in projects:
                for mode in MODES:
                    total, why = count_examples(binary, project, mode)
                    problems += why
                    if total is None:
                        continue
                    if mode == "tsc":
                        fresh[project] = total
                    want = recorded.get(project)
                    if want is None:
                        if not args.record:
                            problems.append(f"examples.json has no count for {project}")
                    elif total != want:
                        problems.append(
                            f"{project} [{mode}]: {total} example(s) ran, the record says {want}"
                        )
            for project in sorted(set(recorded) - set(projects)):
                problems.append(f"examples.json counts {project}, which is not a project: delete it")
            if args.record and any(p not in recorded for p in fresh):
                recorded.update({p: n for p, n in fresh.items() if p not in recorded})
                EXAMPLE_COUNTS.write_text(json.dumps(dict(sorted(recorded.items())), indent=2) + "\n")
                print(f"recorded the missing counts in {EXAMPLE_COUNTS.relative_to(ROOT)}")
    finally:
        shutil.rmtree(scratch, ignore_errors=True)

    unrecorded = json.loads(UNRECORDED.read_text())
    print(
        f"recorded output: {matched} of {len(selected)} case(s) match under both modes, "
        f"{differed} differ ({len(known)} known); "
        f"{len(programs) - len(unrecorded)} of {len(programs)} programs have a run transcript, "
        f"{len(unrecorded)} on the unrecorded list (bar 0)"
        + ("" if args.no_examples or args.only else f"; example counts checked over {len(example_projects())} projects")
        + f" ({time.monotonic() - start:.0f}s)"
    )
    if problems:
        print()
        for p in problems:
            print(f"FAIL {p}")
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
