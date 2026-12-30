#!/usr/bin/env python3
"""Condition 3: `check --no-tsc` misses nothing full `check` refuses.

The method below was decided before the first run, and this script was
committed before it ran. Run it on a published binary.

What it measures
----------------
Two things, on every program in the population:

1. Missed refusals. Every error full `check` reports must also be reported by
   `check --no-tsc`: the same Glyph diagnostic, or for a `tsc` error a Glyph
   error on the same line of the same file, or one an S1 pairing matches to it
   (`S1_PAIRINGS`). A `tsc` error in the opaque class is allowed and named.
2. No Glyph refusal on a valid program. Every Glyph error `check --no-tsc`
   reports on a program that is not a negative case is a finding by itself,
   unless it matches an entry of the Glyph-only list
   (scripts/glyph_only_refusals.json) and the program declares the rule it is
   written against: a docs marker or a gap probe naming that entry's D or G
   number.

False refusals in general are not measured here. The inference fuzzer's
false-refusal class and the sweep's S1 check measure them. This run only sees
the Glyph errors that land on programs the project already treats as valid.

Population
----------
  * the corpus units `measure_corpus.py` reads: the 32 apps, the catches,
    `tests/negative/`. Its exact-or-absent projects are excluded (see
    "Corrected after the first run");
  * of its single-file units, only those with a declared outcome: the files
    under examples/ (the CI examples build checks them with `tsc` and their
    examples) and benchmarks/glyph/ (`check_benchmark_fixtures.py`). Gap
    probes are taken from their probe.json instead (below). Every other file is
    excluded and listed by name in the output: parser and emitter fixtures with
    no recorded code, fuzz seeds with no recorded verdict, and the rest;
  * the gap probes under tests/gap-probes/ whose gap is condition 3's subject:
    a missed refusal or a false refusal, read from the probe's own commands by
    `classify_probe` (below). One program per folder that shows the gap. A
    probe is judged by its gap's status, not by the outcome it expects. Every
    other probe (queries, fixes, the formatter, MCP, emit checks, tooling) is
    excluded with its reason. A probe that declares npm packages gets them at
    exactly its pinned versions, from an offline cache (see `--npm-cache`);
  * app-v1.1, the frozen application, from `--app-v1 PATH`;
  * the documentation fences `check_docs_compile.py` would compile, from the
    English sources only: docs/, site/pages/ and AGENTS.md (whose cuts are the
    guide's topics), deduplicated by content. Translated pages are left out.

Negative cases (refused on purpose) are checked on their own: each must be
refused by `check --no-tsc` with its own code. They are the `tests/negative/`
entries, the catches of kind `refused` and the docs' `expect-error E....`
fences. A probe is never a negative case.

Both modes run with `@example` tests on: `glyph check --json` (F) and
`glyph check --no-tsc --json` (N). Only errors count. A failed example is an
error; when the same program already has a missed `tsc` error, N's example
failures are listed inside that finding, because full check skips examples
once `tsc` fails.

Rules decided before the first run
----------------------------------
  * No third run: condition 3 is the two measures above.
  * Each program's two modes run twice. When either mode's output differs
    between its two runs, the program is reported as NONDETERMINISTIC, a
    finding of its own, and is not judged further.
  * A gap's status is the marker in its ledger entry's header: [DECIDED],
    [FIXED], [HALF FIXED], or none for open, with an optional note after a
    dash (`[DECIDED - NOT PLANNED]`). Out of scope means [DECIDED]. Any other
    marker, or one that does not parse, is a finding when a program needs
    that entry. The entry's text is not searched.
  * Example failures are folded into a missed-refusal finding, as above.
  * An `expect-error TS....` fence documents a program Glyph accepts and `tsc`
    refuses. Its marker must name the gap it shows (`expect-error TS2322 G901`);
    a marker naming none is a finding. A marker naming a D-rule, G901, G735,
    a number the Glyph-only list names, or a [DECIDED] gap is allowed. An open
    gap gives a finding marked as a duplicate of that gap, not a new one; a
    [FIXED] gap is a finding.
  * A single file counts only with a declared outcome.
  * A probe counts only when its gap is condition 3's subject. A missed
    refusal: `check --no-tsc` expected to pass and a full `check` of the same
    folder expected to fail with a `tsc` code. A false refusal: a `check`
    expected to fail with a Glyph code, with no full `check` expecting a `tsc`
    code, where the probe's stamp or its ledger entry says `tsc` accepts. A
    probe that mixes `check` with other commands, or fits neither shape, is
    ambiguous: probe.json then says `"kind": "missed-refusal"`,
    `"false-refusal"` or `"other"`, and the run refuses to start while any
    ambiguous probe lacks it (`--list` names them). A declared `kind` always
    wins over the derivation.
  * A probe of an open gap is a finding that duplicates that gap, whatever the
    two modes say; it never passes. A probe of a [FIXED] or [DECIDED] gap is a
    housekeeping finding: the probe should have been removed or updated.
  * The opaque class (G901, and G735 for a `match` scrutinee) is allowed only
    when the line names an opaque type or value and `tsc`'s message names that
    alias, the `typeof` expression, or the alias's body. See `opaque_reason`.
  * Documentation comes from the English sources, deduplicated by content.

Corrected after the first run
-----------------------------
Five corrections to how this script implemented the method above. The method
itself is unchanged.

  * Glyph's scratch directory. `glyph check` writes its per-process scratch
    directory (`.../glyph-check-scratch-<pid>-<n>/...`) into the `file` field
    and the message of `tsc`'s diagnostics, so two runs of one program differ.
    That is a known defect in Glyph, filed as G914. Until it is fixed, a path
    that matches that pattern, and only such a path, reads as
    `<glyph-check-scratch>/...` in files, in messages and in the comparison of
    two runs (`GLYPH_SCRATCH`).
  * The exact-or-absent projects have no declared validity: many are invalid
    on purpose, so that queries can be tested on malformed or ill-typed
    programs. Each is excluded and listed by name.
  * An app that declares npm dependencies gets them from its own lockfile,
    installed offline from the cache `--prepare-npm-cache` fills, as a probe
    gets its packages. An app whose lockfile does not pin its dependencies (no
    lockfile, or a dependency with no exact version in it) stops the run.
  * A negative case whose expected code is a warning (its row in
    docs/error-codes.md says so) is checked for that warning in N.
  * A file under examples/ is staged as the CI examples build checks it. CI
    builds the whole tree, so a file is built in the project it belongs to
    (the nearest directory with a `package.json` holding a `"glyph"` key, else
    examples/) and that project's `.types/` declarations are inputs to it. The
    examples root's hold the React stub, so a file writing JSX without React
    installed is checked against the stub, as CI checks it (`ci_examples_types`).

Output
------
One line per program that does not agree (`NONDETERMINISTIC`, `DISAGREE`,
`DUPLICATE`, `NEGATIVE`), then the allowed exceptions with their reasons, the excluded
files, a summary and PASS or FAIL. Inputs are sorted and nothing is timed;
`--self-check` runs twice and compares the bytes.

    python3 scripts/check_no_tsc_agreement.py --binary PATH --app-v1 PATH [--out FILE] [--jobs N]
    python3 scripts/check_no_tsc_agreement.py --binary PATH --app-v1 PATH --self-check
    python3 scripts/check_no_tsc_agreement.py --list
    python3 scripts/check_no_tsc_agreement.py --prepare-npm-cache DIR      # once, with the network

The npm probes and the apps with npm dependencies need `--npm-cache DIR`.
`--prepare-npm-cache DIR` resolves each probe's pinned set once (with the
network) and keeps its lockfile, and fills the cache from each app's own
lockfile; the run installs each set with `npm ci --offline` from its lockfile
into a scratch folder. A version that is not exact, or a set the cache does
not hold, stops the run before any compiler runs. A probe whose result changes with what the network
returns shows up as nondeterministic, a finding about the probe.

Exit status: 0 on PASS, 1 on FAIL, 2 when the run could not be made (no `tsc`,
a missing fixture, an unreadable Glyph-only list).
"""

from __future__ import annotations

import argparse
import collections
import concurrent.futures
import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
from dataclasses import dataclass, field
from typing import Callable

ROOT = pathlib.Path(__file__).resolve().parent.parent
CLASS_B = ROOT / "scripts" / "glyph_only_refusals.json"
LEDGER = ROOT / "docs" / "dogfooding-gaps.md"
ERROR_CODES = ROOT / "docs" / "error-codes.md"
PROBES = ROOT / "tests" / "gap-probes"
TIMEOUT = 600


class RunError(Exception):
    """The run cannot be made; exit 2."""


# ------------------------------------------------------------ diagnostics


@dataclass(frozen=True, order=True)
class Diag:
    """One error, normalised. `origin` is `glyph`, `tsc` or `example`."""

    file: str
    line: int
    col: int
    code: str
    message: str
    origin: str = "glyph"
    note: str = ""

    def key(self) -> tuple:
        return (self.origin == "tsc", self.code, self.file, self.line, self.col, self.message)

    def show(self) -> str:
        where = f"{self.file}:{self.line}:{self.col}" if self.line else (self.file or "-")
        return f"{self.code} {where} {self.message}"


def one_line(s: str) -> str:
    return " ".join((s or "").split())


def _pos(d: dict) -> tuple[int, int]:
    rng = d.get("range") or {}
    start = rng.get("start") or {}
    return int(start.get("line") or 0), int(start.get("col") or 0)


# `glyph check` writes its own per-process scratch directory into `tsc`'s
# diagnostics, in the `file` field and in the message (G914, a known defect in
# Glyph, filed). A path that matches the pattern, and only such a path, reads
# as `<glyph-check-scratch>/...`, with whatever led to the directory dropped.
GLYPH_SCRATCH = re.compile(r"(?:[^\s'\"`\\]*/|(?<![\w.-]))glyph-check-scratch-\d+-\d+(?![\w-])")


def unscratch(text: str) -> str:
    return GLYPH_SCRATCH.sub("<glyph-check-scratch>", text)


def normalise_path(path: str, roots: list[str], scratch: list[str]) -> str:
    """A diagnostic's file as a path under the staged program, `<unit>/...`
    free, so two runs and two modes spell it alike. A path inside Glyph's own
    scratch directory reads as `<glyph-check-scratch>/...` (G914)."""
    if not path:
        return ""
    if GLYPH_SCRATCH.search(path):
        return unscratch(path)
    p = path
    if not os.path.isabs(p):
        for r in roots:
            cand = os.path.normpath(os.path.join(r, p))
            if os.path.exists(cand) or len(roots) == 1:
                p = cand
                break
    for s in scratch:
        if s and (p == s or p.startswith(s.rstrip("/") + "/")):
            return os.path.relpath(p, s)
    return os.path.normpath(p)


def scrub(text: str, scratch: list[str]) -> str:
    for s in sorted({x for x in scratch if x}, key=len, reverse=True):
        text = text.replace(s, "<unit>")
    return one_line(unscratch(text))


def parse_report(stdout: str, scratch: list[str], cwd: str | None = None) -> tuple[list[Diag], dict]:
    """The errors of one `glyph check --json` run. Raises ValueError when the
    output is not the JSON object `check --json` prints. `cwd` is where the
    run was made: a project root reported as a relative path (`.` for a
    target of `.`) is read from there."""
    data = json.loads(stdout)
    if not isinstance(data, dict) or "diagnostics" not in data:
        raise ValueError("no diagnostics key")
    roots = []
    if data.get("project_root"):
        roots = [data["project_root"]]
    elif data.get("project_roots"):
        roots = list(data["project_roots"])
    if cwd:
        roots = [os.path.normpath(os.path.join(cwd, r)) for r in roots]
    out: list[Diag] = []
    warnings: set[str] = set()
    for d in data.get("diagnostics") or []:
        if isinstance(d, dict) and d.get("severity") == "warning":
            warnings.add(str(d.get("code") or "?"))
        if not isinstance(d, dict) or d.get("severity") != "error":
            continue
        line, col = _pos(d)
        out.append(Diag(
            file=normalise_path(str(d.get("file") or ""), roots, scratch),
            line=line,
            col=col,
            code=str(d.get("code") or "?"),
            message=scrub(str(d.get("message") or ""), scratch),
            origin="tsc" if d.get("stage") == "tsc" or str(d.get("code", "")).startswith("TS") else "glyph",
            note=scrub(str(d.get("note") or ""), scratch),
        ))
    for f in (data.get("examples") or {}).get("failures") or []:
        if not isinstance(f, dict):
            continue
        inner = f.get("diagnostic") or {}
        line, col = _pos(inner) if inner.get("range") else (0, 0)
        file = normalise_path(str(inner.get("file") or ""), roots, scratch) if inner else ""
        label = " ".join(x for x in (str(f.get("kind") or ""), str(f.get("entity") or ""),
                                     str(f.get("nth") or "")) if x)
        msg = scrub(str(inner.get("message") or f.get("message") or ""), scratch)
        out.append(Diag(file=file, line=line, col=col, code=str(f.get("code") or "?"),
                        message=f"[{label}] {msg}" if label else msg, origin="example"))
    meta = {"tsc": data.get("tsc"), "roots": roots, "warnings": sorted(warnings)}
    return sorted(out), meta


# ------------------------------------------------------------ S1 pairings
#
# The pairings the S1 line check uses, decided before the first run. A
# pairing matches a Glyph error in N to a `tsc` error in F that sits on another
# line, because `tsc` reports the emitted code's position there.

ARM_CODES = {"E0274", "E0220", "E0210", "E0265"}


def base_of(lit: str) -> str | None:
    if lit in ("true", "false"):
        return "boolean"
    if lit.startswith('"'):
        return "string"
    if re.fullmatch(r"-?[0-9][0-9_.]*", lit):
        return "number"
    return None


def norm_type(t: str) -> set[str]:
    """Glyph's spelling of a scrutinee type in tsc's spellings: `bool` as
    `boolean`, `Array<T>` as `T[]`, a `Nullable` with and without its null."""
    t = t.strip()
    out = {t}
    m = re.fullmatch(r"Nullable<(.*)>", t)
    if m:
        inner = m.group(1)
        out |= {inner, f"{inner} | null"} | norm_type(inner)
    if t == "bool":
        out.add("boolean")
    m = re.fullmatch(r"Array<(.*)>", t)
    if m:
        for i in norm_type(m.group(1)):
            out |= {f"{i}[]", f"({i})[]"}
    return out


def arm_parts(message: str) -> tuple[str, str] | None:
    """(arm value, scrutinee type) an arm diagnostic names."""
    for pat in (r"the arm `([^`]*)` can never match a value of type `(.*?)`(?:,|$)",
                r"`([^`]*)` is not a value of `([^`]*)`",
                r"arm `([^`]*)`.*type `([^`]*)`"):
        m = re.search(pat, message)
        if m:
            return m.group(1), m.group(2)
    return None


def match_line_of(src_lines: list[str], line: int) -> int | None:
    """1-based line of the innermost `match` whose block holds `line`."""
    for ln in range(line - 1, 0, -1):
        if ln - 1 >= len(src_lines):
            continue
        text = src_lines[ln - 1]
        if re.search(r"\bmatch\b", text) and text.rstrip().endswith("{"):
            depth = 0
            for k in range(ln, line + 1):
                if k - 1 >= len(src_lines):
                    break
                depth += src_lines[k - 1].count("{") - src_lines[k - 1].count("}")
                if depth <= 0 and k < line:
                    break
            else:
                return ln
    return None


def _pair_ts2678(g: Diag, t: Diag, src_lines: list[str]) -> bool:
    parts = arm_parts(g.message)
    if not parts:
        return False
    value, scrut = parts
    if t.line != match_line_of(src_lines, g.line):
        return False
    m = re.search(r"Type '(.*)' is not comparable to type '(.*)'\.", t.message)
    return bool(m and m.group(1) in ({value, base_of(value)} - {None}) and m.group(2) in norm_type(scrut))


def _pair_variant_tag(g: Diag, t: Diag, src_lines: list[str]) -> bool:
    if "which is not a tagged union" not in g.message:
        return False
    parts = arm_parts(g.message)
    if not parts or t.line != match_line_of(src_lines, g.line):
        return False
    m = re.search(r"Property 'tag' does not exist on type '(.*)'\.", t.message)
    return bool(m and m.group(1) in norm_type(parts[1]))


def _pair_nullable_read(g: Diag, t: Diag, src_lines: list[str]) -> bool:
    """G911: a variant head or an array pattern over a `Nullable` (E0274) and
    TS18047 on its match's line, where the emitted `switch` reads the tag, or
    the test reads the length, of a value that may be null."""
    if g.code != "E0274" or "a `Nullable` cannot be matched" not in g.message:
        return False
    return t.line == match_line_of(src_lines, g.line) and "is possibly 'null'" in t.message


@dataclass(frozen=True)
class Pairing:
    id: str
    glyph_codes: frozenset
    tsc_code: str
    what: str
    test: Callable[[Diag, Diag, list[str]], bool]


S1_PAIRINGS: tuple[Pairing, ...] = (
    Pairing("S1-TS2678", frozenset(ARM_CODES), "TS2678",
            "an arm diagnostic on an arm line and TS2678 on its match's line, naming the arm's value "
            "(or its base type) and the scrutinee type (bool as boolean, Array<T> as T[], Nullable<T> "
            "with and without null)", _pair_ts2678),
    Pairing("S1-tag", frozenset(ARM_CODES), "TS2339",
            "a variant arm over a type that is not a tagged union and TS2339 on `tag` at the match "
            "line, naming the same scrutinee type", _pair_variant_tag),
    Pairing("S1-nullable", frozenset({"E0274"}), "TS18047",
            "a variant head or an array pattern over a `Nullable` (E0274, G911) and TS18047 "
            "\"is possibly 'null'\" on its match's line", _pair_nullable_read),
)


def s1_pairing(g: Diag, t: Diag, sources: dict[str, str]) -> str | None:
    if g.file != t.file or g.code not in ARM_CODES:
        return None
    src_lines = sources.get(g.file, "").split("\n")
    for p in S1_PAIRINGS:
        if t.code == p.tsc_code and g.code in p.glyph_codes and p.test(g, t, src_lines):
            return p.id
    return None




# ------------------------------------------------------------ opaque class
#
# G901: Glyph does not read an `extern_ts` body other than exactly `any` (D29),
# nor a `typeof` type (D32), so it has no type to compare there and `tsc` does.
# Recognised from the program's own source, without the compiler:
#   1. an opaque type is a `type` whose body is `extern_ts("B")` with B not
#      `any`, or `typeof X`;
#   2. an opaque value is a `const`, `let`, function, parameter or record field
#      whose written type names an opaque type, or is an inline
#      `extern_ts("B")` (B not `any`) or `typeof X`;
#   3. a `tsc` error is in the class only when its mapped source line names an
#      opaque type or value (a field by `.name` or `name:`), or holds an inline
#      opaque body, AND `tsc`'s message names that alias, the `typeof`
#      expression, or a type equal to the body. On a `match` line it is G735,
#      the scrutinee case; elsewhere G901.
# An error left on the emitted `.ts` (not mapped to Glyph) is never opaque.

EXTERN = re.compile(r'extern_ts\(\s*"((?:[^"\\]|\\.)*)"\s*\)')
TYPEOF = re.compile(r"\btypeof\s+[A-Za-z_][\w.]*")
TYPE_DECL = re.compile(r"^\s*(?:pub\s+)?type\s+([A-Za-z_]\w*)\s*(?:<[^=\n]*>)?\s*=\s*(.*)$", re.M)
VALUE_DECL = re.compile(r"^\s*(?:pub\s+)?(?:const|let)\s+(?:mut\s+)?([A-Za-z_]\w*)\s*:\s*([^=\n]+)", re.M)
FN_DECL = re.compile(r"\bfn\s+([A-Za-z_]\w*)\s*(?:<[^>(]*>)?\s*\((.*?)\)\s*(?:->\s*([^{\n]+))?", re.S)
PARAM = re.compile(r"([A-Za-z_]\w*)\s*:\s*([^,]+)")
FIELD = re.compile(r"([A-Za-z_]\w*)\s*\??\s*:\s*([^,}\n]+)")
QUOTED = re.compile(r"'([^']*)'")


@dataclass(frozen=True)
class Opaque:
    """What makes a name opaque: the alias it is typed by (None for an inline
    body) and the body, `any[]` for `extern_ts("any[]")` or `typeof SEED`."""

    alias: str | None
    body: str

    @property
    def rule(self) -> str:
        return "D32" if self.body.startswith("typeof") else "D29"

    def shown(self) -> str:
        inner = f"typeof {self.body[7:]}" if self.body.startswith("typeof") else f'extern_ts("{self.body}")'
        return f"`{self.alias}` = {inner}" if self.alias else inner

    def named_in(self, message: str) -> bool:
        """Whether `tsc`'s message names the alias, the `typeof` expression,
        or a type equal to the body."""
        if self.alias and re.search(rf"(?<![\w$]){re.escape(self.alias)}(?![\w$])", message):
            return True
        if self.body.startswith("typeof"):
            return self.body in message
        return any(q.strip() == self.body.strip() for q in QUOTED.findall(message))


def inline_bodies(text: str) -> list[Opaque]:
    out = [Opaque(None, m.group(1)) for m in EXTERN.finditer(text) if m.group(1).strip() != "any"]
    out += [Opaque(None, " ".join(m.group(0).split())) for m in TYPEOF.finditer(text)]
    return out


@dataclass
class OpaqueFacts:
    types: dict[str, Opaque] = field(default_factory=dict)
    values: dict[str, list[Opaque]] = field(default_factory=dict)
    fields: dict[str, list[Opaque]] = field(default_factory=dict)


def _word(name: str, text: str, qualified: bool) -> bool:
    before = r"(?<!\w)" if qualified else r"(?<![\w.])"
    return re.search(rf"{before}{re.escape(name)}\b", text) is not None


def opaque_facts(sources: dict[str, str]) -> OpaqueFacts:
    facts = OpaqueFacts()
    texts = [sources[k] for k in sorted(sources)]
    for text in texts:
        for m in TYPE_DECL.finditer(text):
            body = m.group(2).split("//")[0].strip()
            b = EXTERN.match(body)
            if b and b.group(1).strip() != "any":
                facts.types[m.group(1)] = Opaque(m.group(1), b.group(1))
            elif TYPEOF.match(body):
                facts.types[m.group(1)] = Opaque(m.group(1), " ".join(TYPEOF.match(body).group(0).split()))

    def of_type(t: str) -> list[Opaque]:
        found = inline_bodies(t)
        found += [facts.types[n] for n in sorted(facts.types) if _word(n, t, True)]
        return found

    def add(table: dict[str, list[Opaque]], name: str, t: str) -> None:
        for o in of_type(t):
            if o not in table.setdefault(name, []):
                table[name].append(o)
        if not table.get(name):
            table.pop(name, None)

    for text in texts:
        for m in VALUE_DECL.finditer(text):
            add(facts.values, m.group(1), m.group(2))
        for m in FN_DECL.finditer(text):
            if m.group(3):
                add(facts.values, m.group(1), m.group(3))
            for p in PARAM.finditer(m.group(2) or ""):
                add(facts.values, p.group(1), p.group(2))
        for m in TYPE_DECL.finditer(text):
            if "{" in m.group(2):
                start = text.find("{", m.start(2))
                end = text.find("}", start)
                for f in FIELD.finditer(text[start + 1:end if end > 0 else None]):
                    add(facts.fields, f.group(1), f.group(2))
    return facts


def opaque_reason(t: Diag, sources: dict[str, str], facts: OpaqueFacts | None = None) -> str | None:
    """Why the `tsc` error `t` is in the opaque class, or None."""
    if t.file not in sources or not t.line:
        return None
    lines = sources[t.file].split("\n")
    if t.line > len(lines):
        return None
    text = lines[t.line - 1].split("//")[0]
    facts = facts or opaque_facts(sources)
    gap = "G735" if re.search(r"\bmatch\b", text) else "G901"
    candidates: list[tuple[str, Opaque]] = [("on the line", o) for o in inline_bodies(text)]
    candidates += [(f"type `{n}`", facts.types[n]) for n in sorted(facts.types) if _word(n, text, True)]
    candidates += [(f"`{n}`", o) for n in sorted(facts.values) if _word(n, text, False) for o in facts.values[n]]
    candidates += [(f"field `{n}`", o) for n in sorted(facts.fields)
                   if re.search(rf"\.{re.escape(n)}\b|(?<![\w.]){re.escape(n)}\s*:", text)
                   for o in facts.fields[n]]
    for where, o in candidates:
        if o.named_in(t.message):
            return f"opaque: {where} is {o.shown()}, and tsc names it ({o.rule}; {gap})"
    return None


# ------------------------------------------------------------ Glyph-only list


@dataclass(frozen=True)
class Entry:
    id: str
    codes: frozenset
    pattern: re.Pattern | None
    decision: str
    also: tuple

    def matches(self, d: Diag) -> bool:
        if d.code not in self.codes:
            return False
        if self.pattern is None:
            return True
        text = d.message + ("\n" + d.note if d.note else "")
        return bool(self.pattern.search(text))

    def traces(self) -> set[str]:
        return {self.decision, *self.also}

    def show(self) -> str:
        extra = f", {', '.join(self.also)}" if self.also else ""
        return f"Glyph-only {self.id} ({self.decision}{extra})"


@dataclass
class ClassB:
    entries: list[Entry]
    noted: frozenset  # every D and G number the list names, notes included


def load_class_b(path: pathlib.Path = CLASS_B) -> ClassB:
    try:
        data = json.loads(path.read_text())
    except (OSError, ValueError) as e:
        raise RunError(f"cannot read the Glyph-only list {path}: {e}")
    out = []
    seen = set()
    noted: set[str] = set()
    for e in data.get("entries", []):
        eid = e.get("id")
        if not eid or eid in seen:
            raise RunError(f"Glyph-only list: missing or repeated id {eid!r}")
        seen.add(eid)
        if not re.fullmatch(r"[GD]\d+", str(e.get("decision", ""))):
            raise RunError(f"Glyph-only {eid}: decision must be a G or D number")
        codes = e.get("codes") or []
        if not codes or not all(re.fullmatch(r"E\d{4}", c) for c in codes):
            raise RunError(f"Glyph-only {eid}: codes must be Glyph E-codes")
        pat = e.get("pattern")
        try:
            rx = re.compile(pat) if pat is not None else None
        except re.error as err:
            raise RunError(f"Glyph-only {eid}: bad pattern: {err}")
        entry = Entry(eid, frozenset(codes), rx, e["decision"], tuple(e.get("also") or ()))
        out.append(entry)
        noted |= entry.traces()
    for n in data.get("without_matcher", []):
        if n.get("decision"):
            noted.add(n["decision"])
    return ClassB(out, frozenset(noted))


# ------------------------------------------------------------ gap ledger

ENTRY = re.compile(r"^- \*\*G(\d+)\.[ \t]*(\S*)", re.M)
MARKER = re.compile(r"\[([^\]]*)\]")
# The markers an entry's header may carry. No marker means open. Any other
# marker, or one written so it does not parse (inside backticks), is
# unreadable, and a program that needs the entry gets a finding.
READABLE = {"DECIDED": "decided", "FIXED": "fixed", "HALF FIXED": "open", "": "open"}
# A marker may carry a note after a dash: `[DECIDED - NOT PLANNED]` reads as
# [DECIDED]. The note is dropped; the word before it must be one of the three.
LEAD = re.compile(r"^(DECIDED|FIXED|HALF FIXED)\s*[-\u2013\u2014].*$")


def load_ledger(path: pathlib.Path = LEDGER) -> dict[str, str]:
    """G-number -> `decided`, `fixed`, `open`, or `unreadable: <marker>`,
    read from the status marker in the entry's header and nothing else."""
    out: dict[str, str] = {}
    for m in ENTRY.finditer(path.read_text()):
        head = m.group(2)
        if head.startswith("`["):
            state = f"unreadable: {head}"
        elif head.startswith("["):
            mk = MARKER.match(m.string, m.start(2))
            word = " ".join(mk.group(1).split()).upper() if mk else head
            lead = LEAD.match(word)
            state = READABLE.get(lead.group(1) if lead else word, f"unreadable: [{word}]")
        else:
            state = "open"
        out.setdefault(f"G{m.group(1)}", state)
    return out


ALWAYS_ALLOWED = frozenset({"G901", "G735"})


def gap_state(gap: str, ledger: dict[str, str]) -> str:
    """`decided`, `open`, `fixed`, `unknown` or `unreadable: ...` for a gap.
    Out of scope means [DECIDED]."""
    if gap not in ledger:
        return "unknown"
    return ledger[gap]


def fence_state(name: str, ledger: dict[str, str], class_b: ClassB) -> str:
    """The state of what an `expect-error TS....` marker names: a D-rule,
    G901, G735 or a number the Glyph-only list names is decided; any other
    G-number is read from the ledger."""
    if name.startswith("D") or name in ALWAYS_ALLOWED or name in class_b.noted:
        return "decided"
    return gap_state(name, ledger)


# ------------------------------------------------------------ judging


@dataclass
class Mode:
    """One run's outcome: errors, or why there are none to read."""

    errors: list[Diag]
    tsc: str | None = None
    unreadable: str | None = None
    warnings: list[str] = field(default_factory=list)  # the codes of its warnings


@dataclass
class Verdict:
    id: str
    agrees: bool
    problems: list[str] = field(default_factory=list)
    allowed: list[str] = field(default_factory=list)
    negative: bool = False
    duplicate_of: str | None = None
    nondeterministic: bool = False


@dataclass
class Program:
    id: str
    kind: str
    stage: Callable[[pathlib.Path], tuple[pathlib.Path, str]]
    expected: str | None = None        # the Glyph code a negative case must draw
    tsc_fence: str | None = None       # an `expect-error TS....` fence's code
    gap: str | None = None             # the gap a probe or a fence shows
    declares: frozenset = frozenset()  # D and G numbers the program is written against
    copies: int = 1
    probe_kind: str | None = None      # `missed-refusal` or `false-refusal` for a probe
    npm: dict = field(default_factory=dict)  # probe folder -> {package: exact version}
    lockset: "LockSet | None" = None         # an app's npm dependencies, pinned by its lockfile


def findings(full: Mode, notsc: Mode, sources: dict[str, str], class_b: ClassB,
             declares: frozenset) -> tuple[list[str], list[str]]:
    """(problems, allowed) for a program that is not a negative case."""
    problems: list[str] = []
    allowed: list[str] = []
    for name, m in (("F", full), ("N", notsc)):
        if m.unreadable:
            problems.append(f"[{name}] no report: {m.unreadable}")
    if problems:
        return problems, allowed

    n_counts = collections.Counter(d.key() for d in notsc.errors)
    n_glyph = [d for d in notsc.errors if d.origin != "tsc" and d.line]
    facts: OpaqueFacts | None = None
    missed: list[str] = []
    missed_tsc = False
    used: collections.Counter = collections.Counter()
    for d in full.errors:
        if d.origin != "tsc":
            if used[d.key()] < n_counts[d.key()]:
                used[d.key()] += 1
                continue
            missed.append(f"missed refusal [F] {d.show()}")
            continue
        if any(g.file == d.file and g.line == d.line for g in n_glyph):
            continue
        if any(s1_pairing(g, d, sources) for g in n_glyph):
            continue
        if facts is None:
            facts = opaque_facts(sources)
        why = opaque_reason(d, sources, facts)
        if why:
            allowed.append(f"[F] {d.show()} -- {why}")
            continue
        missed.append(f"missed refusal [F] {d.show()}")
        missed_tsc = True

    examples: list[str] = []
    refusals: list[str] = []
    for d in notsc.errors:
        entry = next((e for e in class_b.entries if e.matches(d)), None)
        if entry and entry.traces() & declares:
            allowed.append(f"[N] {d.show()} -- {entry.show()}, declared by the program")
            continue
        if d.origin == "example" and missed_tsc:
            examples.append(d.show())
            continue
        tail = f" (matches {entry.show()}, which the program does not declare)" if entry else ""
        refusals.append(f"Glyph refusal [N] {d.show()}{tail}")
    if examples:
        i = next(i for i, m in enumerate(missed) if "[F] TS" in m)
        missed[i] += f" (N's example failures, skipped by full check: {'; '.join(examples)})"
    return missed + refusals, allowed


# A code whose row in docs/error-codes.md calls it a warning: "(warning)",
# "(warning; D14)", "(warning, D9)", or "A warning rather than an error".
WARNING_ROW = re.compile(r"^\|\s*`(E\d{4})`\s*\|(.*)$", re.M)
WARNING_WORD = re.compile(r"\(warning[;,)]|\bA warning rather than an error\b")


def load_warning_codes(path: pathlib.Path = ERROR_CODES) -> frozenset:
    """The codes docs/error-codes.md describes as warnings. Only a code's
    first row counts: later tables (the fixes) describe something else."""
    seen: dict[str, str] = {}
    for m in WARNING_ROW.finditer(path.read_text()):
        seen.setdefault(m.group(1), m.group(2))
    return frozenset(c for c, row in seen.items() if WARNING_WORD.search(row))


WARNING_CODES: frozenset | None = None


def warning_codes() -> frozenset:
    global WARNING_CODES
    if WARNING_CODES is None:
        WARNING_CODES = load_warning_codes() if ERROR_CODES.exists() else frozenset()
    return WARNING_CODES


def judge_negative(prog: Program, full: Mode, notsc: Mode) -> Verdict:
    """A negative case is refused by N with its expected code. When that code
    is a warning, N must report that warning."""
    v = Verdict(prog.id, True, negative=True)
    expected = prog.expected or "?"
    if notsc.unreadable:
        v.agrees = False
        v.problems.append(f"[N] no report: {notsc.unreadable}")
        return v
    codes = sorted({d.code for d in notsc.errors})
    is_warning = expected in warning_codes()
    if (expected in notsc.warnings) if is_warning else (expected in codes):
        return v
    v.agrees = False
    if is_warning:
        warned = sorted(notsc.warnings)
        said = f"warns {', '.join(warned)}" if warned else "gives no warning"
        line = f"expected the warning {expected}; N {said}"
        if codes:
            line += f" and refuses with {', '.join(codes)}"
    else:
        said = f"refuses with {', '.join(codes)}" if codes else "accepts it"
        line = f"expected {expected}; N {said}"
    if not full.unreadable:
        f_codes = sorted({d.code for d in full.errors})
        f_tsc = sorted({d.code for d in full.errors if d.origin == "tsc"})
        if f_tsc and not (set(f_codes) - set(f_tsc)):
            line += f"; refused only by tsc in F ({', '.join(f_tsc)})"
        elif f_codes:
            line += f"; F refuses with {', '.join(f_codes)}"
        else:
            line += "; F accepts it"
    v.problems.append(line)
    return v


def _ledger_problem(gap: str, state: str) -> str:
    if state == "unknown":
        return f"names {gap}, which the ledger does not define"
    return f"{gap}'s ledger entry has no readable status marker ({state[len('unreadable: '):]}); add one"


def judge(prog: Program, full: Mode, notsc: Mode, sources: dict[str, str], class_b: ClassB,
          ledger: dict[str, str]) -> Verdict:
    """Agreement for one program, with the gap it shows applied."""
    if prog.expected is not None:
        v = judge_negative(prog, full, notsc)
    else:
        problems, allowed = findings(full, notsc, sources, class_b, prog.declares)
        v = Verdict(prog.id, not problems, problems, allowed)

    if prog.kind == "probe":
        # A probe is judged by its gap: an open gap's probe never passes and is
        # that gap again; a closed gap's probe should have been removed.
        state = gap_state(prog.gap or "", ledger)
        detail = v.problems or ["agrees today"]
        v.agrees = False
        if state == "open":
            v.duplicate_of = prog.gap
            v.problems = detail
        elif state in ("fixed", "decided"):
            v.problems = [f"housekeeping: a probe of {prog.gap}, which the ledger marks {state}; "
                          f"remove or update it"] + v.problems
        else:
            v.problems = [_ledger_problem(prog.gap or "?", state)] + v.problems
        return v

    if v.agrees or prog.tsc_fence is None:
        return v
    if not prog.gap:
        v.problems.append(f"the `expect-error {prog.tsc_fence}` marker names no gap")
        return v
    state = fence_state(prog.gap, ledger, class_b)
    if state == "decided":
        v.allowed += [f"{p} -- shows {prog.gap}, decided" for p in v.problems]
        v.problems = []
        v.agrees = True
    elif state == "open":
        v.duplicate_of = prog.gap
    elif state == "fixed":
        v.problems.append(f"names {prog.gap}, which the ledger marks fixed")
    else:
        v.problems.append(_ledger_problem(prog.gap, state))
    return v


# ------------------------------------------------------------ population


def _import(name: str):
    if str(ROOT / "scripts") not in sys.path:
        sys.path.insert(0, str(ROOT / "scripts"))
    return __import__(name)


def _copy_dir(src: pathlib.Path, dest: pathlib.Path) -> None:
    shutil.copytree(src, dest, ignore=shutil.ignore_patterns("node_modules", "dist", "gen", ".glyph-runtime"))
    nm = src / "node_modules"
    if nm.is_dir():
        os.symlink(nm, dest / "node_modules")


# Single files whose outcome a gate declares: the CI examples build checks the
# examples tree with `tsc` and its examples, and check_benchmark_fixtures.py
# checks each benchmark fixture.
DECLARED_FILES = (
    ("examples/", "the CI examples build"),
    ("benchmarks/glyph/", "check_benchmark_fixtures.py"),
)
REACT_IMPORT = re.compile(r"^\s*import\s+react(-dom)?\b", re.M)


def corpus_programs(excluded: list[tuple[str, str]]) -> list[Program]:
    mc = _import("measure_corpus")
    mc.ROOT = ROOT
    dc = _import("check_docs_compile")
    out = []
    unpinned_apps: list[str] = []
    for u in mc.units():
        expected = None
        declares: set[str] = set()
        kind = u["kind"]
        stage = (lambda scratch, u=u, mc=mc: mc.stage(u, scratch))
        lockset = None
        if kind == "exact-or-absent":
            excluded.append((u["id"], "exact-or-absent fixture: no declared validity"))
            continue
        if kind == "app":
            try:
                lockset = app_lockset(ROOT / u["copy"], u["id"])
            except Unpinned as e:
                unpinned_apps.append(str(e))
                continue
        if kind == "negative":
            expected = (ROOT / u["copy"] / "expected_error").read_text().strip()
        elif kind == "negative-file":
            expected = (ROOT / u["copy"]).with_suffix(".expected_error").read_text().strip()
        elif kind == "catch":
            meta = tomllib.loads((ROOT / u["copy"] / "case.toml").read_text())
            if meta.get("kind", "refused") == "refused":
                expected = str(meta.get("code") or "?")
            if meta.get("gap_id"):
                declares.add(str(meta["gap_id"]))
        elif kind == "file":
            rel = u["id"]
            if rel.startswith("tests/gap-probes/"):
                continue  # taken from probe.json below
            gate = next((g for prefix, g in DECLARED_FILES if rel.startswith(prefix)), None)
            if gate is None:
                excluded.append((rel, "single file with no declared outcome"))
                continue
            src = ROOT / rel
            if REACT_IMPORT.search(src.read_text()):
                stage = _react_file_stage(src, dc)
            elif rel.startswith("examples/"):
                types = ci_examples_types(src)
                if types is not None:
                    stage = _types_file_stage(src, types)
        out.append(Program(f'{kind} {u["id"]}', kind, stage, expected, declares=frozenset(declares),
                           lockset=lockset))
    if unpinned_apps:
        raise RunError("these apps' npm dependencies cannot be pinned:\n"
                       + "\n".join(f"  {b}" for b in sorted(unpinned_apps)))
    return out


def glyph_project_root(path: pathlib.Path, top: pathlib.Path) -> pathlib.Path:
    """The project a file under `top` belongs to when `top` is built as one
    tree (D41): the nearest directory from the file's own up to `top` holding a
    `package.json` with a `"glyph"` key, else `top` itself."""
    d = path.parent
    while True:
        manifest = d / "package.json"
        if manifest.is_file():
            try:
                if "glyph" in json.loads(manifest.read_text()):
                    return d
            except (json.JSONDecodeError, ValueError):
                pass
        if d == top or top not in d.parents:
            return top
        d = d.parent


def ci_examples_types(src: pathlib.Path, examples: pathlib.Path | None = None) -> pathlib.Path | None:
    """The `.types/` directory the CI examples build gives `src` (record 417 §1).

    CI runs `glyph build ../examples` over the whole tree, so a file there is
    built in the project it belongs to, and that project's `<root>/.types/`
    ambient declarations are build inputs for it. The examples root's holds
    the React stub, so `examples/corpus/generic_component.glyph`, which writes
    JSX and imports nothing, is checked against it. Returns that directory, or
    None when the file's project has none."""
    examples = examples or ROOT / "examples"
    types = glyph_project_root(src, examples) / ".types"
    return types if types.is_dir() else None


def _types_file_stage(src: pathlib.Path, types: pathlib.Path):
    def stage(scratch: pathlib.Path):
        d = scratch / "u"
        d.mkdir()
        shutil.copytree(types, d / ".types")
        shutil.copy2(src, d / src.name)
        return d, "."
    return stage


def _react_file_stage(src: pathlib.Path, dc):
    def stage(scratch: pathlib.Path):
        d = scratch / "u"
        d.mkdir()
        (d / "package.json").write_text('{ "name": "react-file", "private": true, "type": "module", "glyph": {} }\n')
        (d / "node_modules").symlink_to(dc.REACT_MODULES, target_is_directory=True)
        shutil.copy2(src, d / src.name)
        return d, "."
    return stage


PROBE_KINDS = ("missed-refusal", "false-refusal", "other")
CODE_IN_EXPECT = re.compile(r"\\?\[(E\d{4}|TS\d{4,5})\\?\]")
# "`tsc` accepts", "`tsc --strict` accepts", "`tsc` binds the same type and
# accepts": `tsc` or TypeScript, then "accepts" within the same clause, with no
# "Glyph" between them.
TSC_ACCEPTS = re.compile(r"(`?tsc`?|`tsc --strict`|TypeScript)\s(?:(?!Glyph)[^.;:]){0,40}?\baccepts\b", re.I)


@dataclass
class ProbeKind:
    kind: str                          # one of PROBE_KINDS, or `ambiguous`
    why: str
    pairs: list[tuple[str, str]]       # (cwd, target) of the `check` runs that show the gap


def _command_name(c: dict) -> str:
    args = c.get("args") or []
    if c.get("kind") and c.get("kind") != "glyph":
        return str(c["kind"])
    return args[0] if args else "?"


def _codes(exp: dict) -> list[str]:
    out = []
    for s in list(exp.get("contains", [])) + list(exp.get("matches", [])):
        out += CODE_IN_EXPECT.findall(s)
    return out


def classify_probe(probe: dict, entry_text: str = "") -> ProbeKind:
    """Which kind of gap a probe shows, read from its own commands.

    A missed refusal: a `check --no-tsc` expected to pass and a full `check` of
    the same folder expected to fail with a `tsc` code. A false refusal: a
    `check` expected to fail with a Glyph code, no full `check` of that folder
    expecting a `tsc` code, and the probe's stamp or its ledger entry saying
    `tsc` accepts the program. A probe with no `check` is `other`. A probe
    that mixes `check` with other commands, or fits neither shape, is
    ambiguous unless probe.json says `"kind"`."""
    cmds = probe.get("commands", [])
    checks: dict[tuple[str, str], list[dict]] = {}
    others = []
    for c in cmds:
        args = c.get("args") or []
        if _command_name(c) == "check":
            target = next((a for a in reversed(args[1:]) if not a.startswith("-")), ".")
            checks.setdefault((c.get("cwd") or ".", target), []).append(c)
        else:
            others.append(_command_name(c))
    declared = probe.get("kind")
    if declared is not None:
        if declared not in PROBE_KINDS:
            return ProbeKind("ambiguous", f"`kind` is {declared!r}, not one of {', '.join(PROBE_KINDS)}", [])
        return ProbeKind(declared, "declared by probe.json", sorted(checks) if declared != "other" else [])
    if not checks:
        return ProbeKind("other", f"runs {', '.join(sorted(set(others)))} and no `check`", [])
    if others:
        return ProbeKind("ambiguous", f"mixes `check` with {', '.join(sorted(set(others)))}", [])
    documented = bool(TSC_ACCEPTS.search(str(probe.get("stamp") or "")) or TSC_ACCEPTS.search(entry_text))
    missed, false, emit_only, passing = [], [], [], []
    for pair, group in sorted(checks.items()):
        n = [c for c in group if "--no-tsc" in (c.get("args") or [])]
        f = [c for c in group if "--no-tsc" not in (c.get("args") or [])]
        n_pass = any((c.get("expect") or {}).get("exit") == 0 for c in n)
        f_ts = any((c.get("expect") or {}).get("exit", 0) != 0
                   and any(x.startswith("TS") for x in _codes(c.get("expect") or {})) for c in f)
        e_codes = [x for c in group if (c.get("expect") or {}).get("exit", 0) != 0
                   for x in _codes(c.get("expect") or {}) if x.startswith("E")]
        if n_pass and f_ts:
            missed.append(pair)
        elif e_codes and all(x.startswith("E03") for x in e_codes):
            emit_only.append(pair)
        elif e_codes and not f_ts and documented:
            false.append(pair)
        elif all((c.get("expect") or {}).get("exit") == 0 for c in group) and f:
            passing.append(pair)
    if missed and not false:
        return ProbeKind("missed-refusal", "--no-tsc passes where full check fails with a tsc code", missed)
    if false and not missed:
        return ProbeKind("false-refusal", "a Glyph code where the probe or its entry says tsc accepts", false)
    if missed and false:
        return ProbeKind("ambiguous", "shows both a missed and a false refusal", [])
    if emit_only and len(emit_only) == len(checks):
        return ProbeKind("other", "an emit check (E03xx)", [])
    if passing and len(passing) == len(checks):
        return ProbeKind("other", "every `check`, full included, is expected to pass: it pins output, not a refusal", [])
    whys = []
    for pair, group in sorted(checks.items()):
        n = [c for c in group if "--no-tsc" in (c.get("args") or [])]
        f = [c for c in group if "--no-tsc" not in (c.get("args") or [])]
        e = [x for c in group for x in _codes(c.get("expect") or {}) if x.startswith("E")]
        if e and not documented:
            whys.append("a Glyph code, and nothing in the probe or its entry says tsc accepts")
        elif n and not f:
            whys.append("--no-tsc only, with no full `check` step")
        else:
            whys.append("fits neither shape")
    return ProbeKind("ambiguous", "; ".join(sorted(set(whys))), [])


def load_ledger_text(path: pathlib.Path = LEDGER) -> dict[str, str]:
    """G-number -> the entry's text, for a probe whose entry may say that
    `tsc` accepts its program."""
    text = path.read_text()
    hits = list(ENTRY.finditer(text))
    out: dict[str, str] = {}
    for i, m in enumerate(hits):
        out.setdefault(f"G{m.group(1)}", text[m.start():hits[i + 1].start() if i + 1 < len(hits) else len(text)])
    return out


def probe_programs(excluded: list[tuple[str, str]], ambiguous: list[tuple[str, str]],
                   root: pathlib.Path | None = None, entries: dict[str, str] | None = None) -> list[Program]:
    """The probes whose gap is condition 3's subject: a missed refusal or a
    false refusal, by `classify_probe`. One program per folder that shows the
    gap. Every other probe is excluded with its reason; an ambiguous one with
    no `kind` field goes to `ambiguous`, and the run refuses to start."""
    out = []
    root = root or PROBES
    if not root.is_dir():
        return out
    if entries is None:
        entries = load_ledger_text() if LEDGER.exists() else {}
    for folder in sorted(p for p in root.iterdir() if p.is_dir()):
        name = f"tests/gap-probes/{folder.name}"
        try:
            probe = json.loads((folder / "probe.json").read_text())
        except (OSError, ValueError):
            excluded.append((name, "no readable probe.json"))
            continue
        gap = str(probe.get("gap") or folder.name)
        k = classify_probe(probe, entries.get(gap, ""))
        if k.kind == "ambiguous":
            ambiguous.append((name, k.why))
            continue
        if k.kind == "other":
            excluded.append((name, f"not condition 3's subject: {k.why}"))
            continue
        if probe.get("malformed_manifest"):
            excluded.append((name, f"a {k.kind} probe whose malformed manifest is its point"))
            continue
        for cwd, target in k.pairs:
            pid = f"probe {gap}" + ("" if cwd == "." else f"/{cwd}") + ("" if target == "." else f" {target}")

            def stage(scratch: pathlib.Path, folder=folder, cwd=cwd, target=target):
                dest = scratch / "u"
                _copy_dir(folder, dest)
                return dest / cwd, target
            out.append(Program(pid, "probe", stage, None, gap=gap, declares=frozenset({gap}),
                               probe_kind=k.kind, npm=dict(probe.get("npm") or {})))
    return out


def app_v1_program(path: pathlib.Path) -> Program:
    def stage(scratch: pathlib.Path) -> tuple[pathlib.Path, str]:
        dest = scratch / "u"
        _copy_dir(path, dest)
        return dest, "."
    return Program(id="app-v1.1", kind="app-v1.1", stage=stage)


FENCE_NAME = re.compile(r"\b[GD]\d+\b")
DECISION_NAME = re.compile(r"\b[GD]\d+\b")


def doc_sources() -> list[pathlib.Path]:
    out = sorted((ROOT / "docs").rglob("*.md"))
    out += sorted((ROOT / "site" / "pages").rglob("*.html"))
    out.append(ROOT / "AGENTS.md")
    return [p for p in out if p.exists()]


def fences(path: pathlib.Path, dc) -> list[tuple[int, str, str, str, str]]:
    """[(line, body, marker kind, marker argument, info)] for the fences
    `check_docs_compile.py` reads in one document: its own parsing, with the
    info string kept so a marker can name a gap."""
    text = path.read_text()
    pattern = dc.MD_BLOCK if path.suffix in (".md", ".txt") else dc.HTML_BLOCK
    out = []
    for m in pattern.finditer(text):
        info, raw = m.group(1), m.group(2)
        body = raw if path.suffix in (".md", ".txt") else dc.html_text(raw)
        kind, arg = dc.marker(info)
        if not kind and not dc.self_contained(body):
            continue
        out.append((dc.line_of(text, m.start()), body, kind, arg, info))
    return out


def doc_programs(require_fixtures: bool = True) -> list[Program]:
    """The fences `check_docs_compile.py` would compile, from the English
    sources, staged as it stages them and deduplicated by content."""
    dc = _import("check_docs_compile")
    react_ready = (dc.REACT_MODULES / "@types" / "react").is_dir() and (dc.REACT_MODULES / "react").is_dir()
    npm_ready = dc.NPM_MODULES.is_dir()
    packages = dc.npm_packages()
    builtins = dc.node_builtins()
    found: dict[tuple, Program] = {}

    def body_text(body: str) -> str:
        return body if body.endswith("\n") else body + "\n"

    def plain(body: str):
        def stage(scratch: pathlib.Path):
            d = scratch / "u"
            (d / "src").mkdir(parents=True)
            (d / "package.json").write_text('{"name":"docsnippet","glyph":{}}\n')
            (d / "src" / "snippet.glyph").write_text(body_text(body))
            return d, "src/snippet.glyph"
        return stage

    def react(body: str, siblings: dict[str, str]):
        def stage(scratch: pathlib.Path):
            m = dc.MODULE_NAME.match(body)
            name = m.group(1) if m else "snippet"
            d = scratch / "u"
            d.mkdir()
            (d / "package.json").write_text(
                '{ "name": "docsnippet-react", "private": true, "type": "module", "glyph": {} }\n')
            (d / "node_modules").symlink_to(dc.REACT_MODULES, target_is_directory=True)
            for sib, sib_body in siblings.items():
                (d / f"{sib}.glyph").write_text(body_text(sib_body))
            (d / f"{name}.glyph").write_text(body_text(body))
            return d, "."
        return stage

    def npm(body: str, decls: list[str]):
        def stage(scratch: pathlib.Path):
            m = dc.MODULE_NAME.match(body)
            name = m.group(1).replace("/", "_") if m else "snippet"
            d = scratch / "u"
            d.mkdir()
            (d / "package.json").write_text(
                '{ "name": "docsnippet-npm", "private": true, "type": "module", "glyph": {} }\n')
            (d / "node_modules").symlink_to(dc.NPM_MODULES, target_is_directory=True)
            if decls:
                (d / ".types").mkdir()
                for i, decl in enumerate(decls):
                    (d / ".types" / f"page-{i}.d.ts").write_text(decl)
            (d / f"{name}.glyph").write_text(body_text(body))
            return d, "."
        return stage

    def need(ready: bool, what: str, where: str) -> None:
        if require_fixtures and not ready:
            raise RunError(f"{where} needs {what}, which is not installed (the docs check fails the same way)")

    def add(pid: str, key: tuple, stage, arg: str, info: str) -> None:
        tsc_fence = arg if arg.startswith("TS") else None
        expected = arg if arg.startswith("E") else None
        gaps = FENCE_NAME.findall(info)
        prog = Program(pid, "doc", stage, expected, tsc_fence, gaps[0] if gaps else None,
                       frozenset(DECISION_NAME.findall(info)))
        k = key + (arg, info.strip())
        if k in found:
            found[k].copies += 1
        else:
            found[k] = prog

    for path in doc_sources():
        rel = str(path.relative_to(ROOT))
        react_siblings: dict[str, str] = {}
        declared = dc.ambient_blocks(path)
        for line, body, mark, arg, info in fences(path, dc):
            pid = f"doc {rel}:{line}"
            shown = [(b, names) for at, b, names in declared if at < line]
            ambient = set().union(*(names for _, names in shown)) if shown else set()
            if mark in ("needs-deps", "fragment-of"):
                continue
            if mark == "needs-npm":
                supplied, missing = dc.npm_needs(body, ambient, packages, builtins)
                if (not dc.self_contained(body) or dc.COMPONENT.search(body)
                        or any(dc.REACT_PACKAGES.match(m) for m in missing) or missing or not supplied):
                    continue
                need(npm_ready, str(dc.NPM_MODULES.relative_to(ROOT)), pid)
                used = [b for b, names in shown if names & set(supplied)]
                add(pid, ("npm", body, tuple(used)), npm(body, used), arg, info)
                continue
            if mark == "needs-react":
                own = dc.MODULE_NAME.match(body)
                siblings = dc.sibling_closure(body, react_siblings)
                if own:
                    react_siblings[own.group(1)] = body
                if not dc.self_contained(body) or not dc.needs_only_react(body, siblings):
                    continue
                need(react_ready, str(dc.REACT_MODULES.relative_to(ROOT)), pid)
                add(pid, ("react", body, tuple(sorted(siblings.items()))), react(body, dict(siblings)), arg, info)
                continue
            if mark == "expect-error" and not arg:
                continue
            add(pid, ("plain", body), plain(body), arg if mark == "expect-error" else "", info)
    return list(found.values())


def population(app_v1: pathlib.Path | None, require_fixtures: bool = True,
               ambiguous: list[tuple[str, str]] | None = None) -> tuple[list[Program], list[tuple[str, str]]]:
    excluded: list[tuple[str, str]] = []
    progs = corpus_programs(excluded)
    amb: list[tuple[str, str]] = []
    progs += probe_programs(excluded, amb)
    if ambiguous is not None:
        ambiguous.extend(sorted(amb))
    elif amb:
        raise RunError("these probes are ambiguous and carry no `kind` field "
                       "(\"missed-refusal\", \"false-refusal\" or \"other\"):\n"
                       + "\n".join(f"  {n}: {w}" for n, w in sorted(amb)))
    if app_v1 is not None:
        progs.append(app_v1_program(app_v1))
    progs += doc_programs(require_fixtures)
    return sorted(progs, key=lambda p: p.id), sorted(excluded)


# ------------------------------------------------------------ npm dependencies
#
# A probe may declare npm packages per folder at exact versions. They are
# installed from an offline cache made once, before the run, by
# `--prepare-npm-cache DIR`: for each distinct set it resolves the tree with
# the network, keeps the lockfile, and fills npm's cache. The run then installs
# each set with `npm ci --offline` from that lockfile into a scratch folder and
# links it into the probe's copy, so the whole tree, transitive packages
# included, is the one prepared, and nothing reaches the network. A version that
# is not exact, a set missing from the cache, or an installed version that is
# not the one declared stops the run before any compiler runs.

EXACT = re.compile(r"\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?")
Installer = Callable[[pathlib.Path, list[str]], tuple[int, str]]


def npm_installer(cwd: pathlib.Path, args: list[str]) -> tuple[int, str]:
    if shutil.which("npm") is None:
        raise RunError("npm is not on PATH; the npm probes cannot be installed")
    p = subprocess.run(["npm", *args], cwd=cwd, capture_output=True, text=True, timeout=TIMEOUT)
    return p.returncode, p.stdout + p.stderr


def npm_key(deps: dict[str, str]) -> str:
    import hashlib
    return hashlib.sha256(json.dumps(deps, sort_keys=True).encode()).hexdigest()[:16]


def unpinned(progs: list[Program]) -> list[str]:
    """`probe: package@version` for every declared version that is not exact."""
    out = []
    for p in progs:
        for where, deps in sorted(p.npm.items()):
            for name, version in sorted(deps.items()):
                if not EXACT.fullmatch(str(version)):
                    out.append(f"{p.id} ({where}): {name}@{version} is not an exact version")
    return sorted(set(out))


def npm_sets(progs: list[Program]) -> dict[str, dict[str, str]]:
    return {npm_key(d): d for p in progs for d in p.npm.values()}


def _installed_mismatches(modules: pathlib.Path, deps: dict[str, str]) -> list[str]:
    bad = []
    for name, version in sorted(deps.items()):
        try:
            got = json.loads((modules / name / "package.json").read_text()).get("version")
        except (OSError, ValueError):
            got = None
        if got != version:
            bad.append(f"{name}@{version} installed as {got}")
    return bad


# An app that declares npm dependencies gets them from its own lockfile, the
# same way: `--prepare-npm-cache` runs `npm ci` on a copy of the app's
# package.json and lockfile with the network, which fills the cache, and the
# run installs that copy with `npm ci --offline`. The set is keyed by the two
# files' bytes, so an app whose lockfile changed after the cache was made is
# not in the cache and stops the run.


class Unpinned(Exception):
    """An app's npm dependencies are not pinned by a lockfile."""


@dataclass(frozen=True)
class LockSet:
    """An app's npm dependencies: its package.json and lockfile, and the exact
    version the lockfile gives each dependency it declares."""

    key: str
    app: str
    package_json: str
    lock: str
    pins: tuple  # ((name, version), ...)


def app_lockset(app: pathlib.Path, rel: str) -> LockSet | None:
    """The app's lockset, None when it declares no npm dependency. Raises
    Unpinned when its lockfile is missing or does not pin a dependency to an
    exact version."""
    try:
        pkg_text = (app / "package.json").read_text()
    except OSError:
        return None
    pkg = json.loads(pkg_text)
    declared = sorted({n for sec in ("dependencies", "devDependencies", "optionalDependencies")
                       for n in (pkg.get(sec) or {})})
    if not declared:
        return None
    lock_path = app / "package-lock.json"
    if not lock_path.exists():
        raise Unpinned(f"{rel}: declares {', '.join(declared)} and has no package-lock.json")
    lock_text = lock_path.read_text()
    try:
        packages = json.loads(lock_text).get("packages") or {}
    except ValueError as e:
        raise Unpinned(f"{rel}: package-lock.json does not parse: {e}")
    pins, bad = [], []
    for name in declared:
        version = str((packages.get(f"node_modules/{name}") or {}).get("version") or "")
        if EXACT.fullmatch(version):
            pins.append((name, version))
        else:
            bad.append(f"{name} ({version or 'not in the lockfile'})")
    if bad:
        raise Unpinned(f"{rel}: package-lock.json does not pin {', '.join(bad)}")
    import hashlib
    key = hashlib.sha256((pkg_text + "\0" + lock_text).encode()).hexdigest()[:16]
    return LockSet(key, rel, pkg_text, lock_text, tuple(pins))


def lock_sets(progs: list[Program]) -> dict[str, LockSet]:
    return {p.lockset.key: p.lockset for p in progs if p.lockset}


def _write_lockset(d: pathlib.Path, ls: LockSet) -> None:
    d.mkdir(parents=True)
    (d / "package.json").write_text(ls.package_json)
    (d / "package-lock.json").write_text(ls.lock)


def prepare_npm_cache(cache: pathlib.Path, progs: list[Program], installer: Installer = npm_installer) -> list[str]:
    """Resolve and cache every dependency set the probes declare, and every
    app's lockfile. Returns one line per set; raises RunError when a version
    cannot be pinned."""
    bad = unpinned(progs)
    if bad:
        raise RunError("these npm versions cannot be pinned:\n" + "\n".join(f"  {b}" for b in bad))
    lines = []
    for key, ls in sorted(lock_sets(progs).items()):
        d = cache / "locks" / key
        if d.exists():
            shutil.rmtree(d)
        _write_lockset(d, ls)
        code, out = installer(d, ["ci", "--no-audit", "--no-fund", "--loglevel=error", "--cache", str(cache / "npm")])
        if code != 0:
            raise RunError(f"npm ci of {ls.app}'s lockfile failed:\n{out}")
        wrong = _installed_mismatches(d / "node_modules", dict(ls.pins))
        if wrong:
            raise RunError(f"npm did not install {ls.app}'s locked versions: {', '.join(wrong)}")
        shutil.rmtree(d / "node_modules")
        lines.append(f"lock {key} {ls.app}")
    for key, deps in sorted(npm_sets(progs).items()):
        d = cache / "sets" / key
        if d.exists():
            shutil.rmtree(d)
        d.mkdir(parents=True)
        (d / "package.json").write_text(json.dumps(
            {"name": f"probe-deps-{key}", "private": True, "dependencies": deps}, indent=2, sort_keys=True) + "\n")
        code, out = installer(d, ["install", "--no-audit", "--no-fund", "--loglevel=error",
                                  "--cache", str(cache / "npm")])
        if code != 0 or not (d / "package-lock.json").exists():
            raise RunError(f"npm install of {deps} failed:\n{out}")
        wrong = _installed_mismatches(d / "node_modules", deps)
        if wrong:
            raise RunError(f"npm did not install the pinned versions: {', '.join(wrong)}")
        shutil.rmtree(d / "node_modules")
        lines.append(f"{key} {json.dumps(deps, sort_keys=True)}")
    return lines


def install_npm_sets(cache: pathlib.Path, progs: list[Program], into: pathlib.Path,
                     installer: Installer = npm_installer) -> dict[str, pathlib.Path]:
    """Install every set the population needs, offline, from the prepared
    cache, into `into`. Returns set key -> its node_modules; an app's set is
    keyed `lock-<key>`."""
    bad = unpinned(progs)
    if bad:
        raise RunError("these npm versions cannot be pinned:\n" + "\n".join(f"  {b}" for b in bad))
    out = {}
    for key, deps in sorted(npm_sets(progs).items()):
        src = cache / "sets" / key
        if not (src / "package-lock.json").exists():
            raise RunError(f"npm set {json.dumps(deps, sort_keys=True)} is not in {cache}; "
                           f"run --prepare-npm-cache first")
        d = into / key
        d.mkdir(parents=True)
        shutil.copy2(src / "package.json", d / "package.json")
        shutil.copy2(src / "package-lock.json", d / "package-lock.json")
        code, text = installer(d, ["ci", "--offline", "--no-audit", "--no-fund", "--loglevel=error",
                                   "--cache", str(cache / "npm")])
        if code != 0:
            raise RunError(f"offline npm ci of {deps} failed (the cache is incomplete):\n{text}")
        wrong = _installed_mismatches(d / "node_modules", deps)
        if wrong:
            raise RunError(f"the cached set does not hold the pinned versions: {', '.join(wrong)}")
        out[key] = d / "node_modules"
    for key, ls in sorted(lock_sets(progs).items()):
        src = cache / "locks" / key
        if not (src / "package-lock.json").exists():
            raise RunError(f"{ls.app}'s lockfile is not in {cache} (or changed since); "
                           f"run --prepare-npm-cache first")
        d = into / f"lock-{key}"
        _write_lockset(d, ls)
        code, text = installer(d, ["ci", "--offline", "--no-audit", "--no-fund", "--loglevel=error",
                                   "--cache", str(cache / "npm")])
        if code != 0:
            raise RunError(f"offline npm ci of {ls.app}'s lockfile failed (the cache is incomplete):\n{text}")
        wrong = _installed_mismatches(d / "node_modules", dict(ls.pins))
        if wrong:
            raise RunError(f"the cache does not hold {ls.app}'s locked versions: {', '.join(wrong)}")
        out[f"lock-{key}"] = d / "node_modules"
    return out


# ------------------------------------------------------------ running


@dataclass(frozen=True)
class Raw:
    """One `glyph check` process: exit status (None on a timeout) and output."""

    code: int | None
    stdout: str
    stderr: str


def run_raw(binary: str, cwd: pathlib.Path, target: str, no_tsc: bool) -> Raw:
    args = [binary, "check", "--json"] + (["--no-tsc"] if no_tsc else []) + [target]
    try:
        p = subprocess.run(args, cwd=cwd, capture_output=True, text=True, timeout=TIMEOUT)
    except subprocess.TimeoutExpired:
        return Raw(None, "", "")
    return Raw(p.returncode, p.stdout, p.stderr)


def to_mode(raw: Raw, cwd: pathlib.Path, no_tsc: bool, scratch: list[str]) -> Mode:
    if raw.code is None:
        return Mode([], unreadable=f"timed out after {TIMEOUT}s")
    try:
        errors, meta = parse_report(raw.stdout, scratch, str(cwd))
    except (ValueError, json.JSONDecodeError):
        first = scrub((raw.stderr or raw.stdout or "").strip().split("\n")[0], scratch)
        return Mode([], unreadable=f"exit {raw.code}: {first}")
    if not no_tsc and meta.get("tsc") == "not-found":
        raise RunError("tsc is not on PATH, so full check cannot run")
    return Mode(errors, tsc=meta.get("tsc"), warnings=list(meta.get("warnings") or []))


def first_difference(a: Raw, b: Raw, scratch: list[str]) -> str | None:
    """Where two runs of one mode differ, with scratch paths scrubbed, or None."""
    if a.code != b.code:
        return f"exit {a.code} then {b.code}"
    la = [scrub(x, scratch) for x in a.stdout.splitlines()]
    lb = [scrub(x, scratch) for x in b.stdout.splitlines()]
    for i, (x, y) in enumerate(zip(la, lb)):
        if x != y:
            return f"stdout line {i + 1}: {x!r} then {y!r}"
    if len(la) != len(lb):
        return f"stdout has {len(la)} lines then {len(lb)}"
    return None


def glyph_sources(root: pathlib.Path, scratch: list[str]) -> dict[str, str]:
    out = {}
    for f in sorted(root.rglob("*.glyph")):
        rel = f.relative_to(root)
        if any(part == "node_modules" or part.startswith(".") for part in rel.parts):
            continue
        try:
            out[normalise_path(str(f), [], scratch)] = f.read_text(errors="replace")
        except OSError:
            pass
    return out


def evaluate_program(binary: str, prog: Program, class_b: ClassB, ledger: dict,
                     runner: Callable[[str, pathlib.Path, str, bool], Raw] = run_raw,
                     modules: dict[str, pathlib.Path] | None = None) -> Verdict:
    """Run both modes twice on one staged copy. A mode whose two runs differ
    makes the program nondeterministic, a finding of its own, and it is not
    judged further."""
    with tempfile.TemporaryDirectory(prefix="no-tsc-agree-") as tmp:
        cwd, target = prog.stage(pathlib.Path(tmp))
        for where, deps in sorted(prog.npm.items()):
            nm = (modules or {}).get(npm_key(deps))
            if nm is None:
                raise RunError(f"{prog.id} needs npm packages and none were installed (pass --npm-cache)")
            link = pathlib.Path(tmp) / "u" / where / "node_modules"
            if link.is_symlink() or link.exists():
                link.unlink() if link.is_symlink() else shutil.rmtree(link)
            link.symlink_to(nm, target_is_directory=True)
        if prog.lockset:
            nm = (modules or {}).get(f"lock-{prog.lockset.key}")
            if nm is None:
                raise RunError(f"{prog.id} needs its npm dependencies and none were installed (pass --npm-cache)")
            link = cwd / "node_modules"
            if link.is_symlink() or link.exists():
                link.unlink() if link.is_symlink() else shutil.rmtree(link)
            link.symlink_to(nm, target_is_directory=True)
        unit = cwd.resolve()
        scratch = sorted({str(cwd), str(unit), os.path.realpath(str(cwd))}, key=len, reverse=True)
        runs = {flag: [runner(binary, cwd, target, flag)] for flag in (False, True)}
        for flag in (False, True):
            runs[flag].append(runner(binary, cwd, target, flag))
        diffs = []
        for flag, name in ((False, "F"), (True, "N")):
            d = first_difference(runs[flag][0], runs[flag][1], scratch)
            if d:
                diffs.append(f"[{name}] two runs differ: {d}")
        if diffs:
            return Verdict(prog.id, False, diffs, negative=prog.expected is not None, nondeterministic=True)
        full = to_mode(runs[False][0], cwd, False, scratch)
        notsc = to_mode(runs[True][0], cwd, True, scratch)
        sources = glyph_sources(unit, scratch)
    return judge(prog, full, notsc, sources, class_b, ledger)


def render(verdicts: list[Verdict], counts: dict[str, int], excluded: list[tuple[str, str]],
           binary_label: str) -> str:
    verdicts = sorted(verdicts, key=lambda v: v.id)
    lines = []
    nondet = [v for v in verdicts if v.nondeterministic]
    bad = [v for v in verdicts if not v.agrees and not v.negative and not v.duplicate_of
           and not v.nondeterministic]
    dup = [v for v in verdicts if not v.agrees and v.duplicate_of]
    neg_bad = [v for v in verdicts if not v.agrees and v.negative and not v.duplicate_of]
    for v in nondet:
        lines.append(f"NONDETERMINISTIC {v.id}: " + " | ".join(v.problems))
    for v in bad:
        lines.append(f"DISAGREE {v.id}: " + " | ".join(v.problems))
    for v in dup:
        lines.append(f"DUPLICATE {v.id} (duplicates {v.duplicate_of}, open): " + " | ".join(v.problems))
    for v in neg_bad:
        lines.append(f"NEGATIVE {v.id}: " + " | ".join(v.problems))
    allowed = [(v.id, a) for v in verdicts for a in sorted(v.allowed)]
    for pid, a in allowed:
        lines.append(f"ALLOWED {pid}: {a}")
    for name, why in sorted(excluded):
        lines.append(f"EXCLUDED {name}: {why}")
    positives = [v for v in verdicts if not v.negative]
    negatives = [v for v in verdicts if v.negative]
    n_opaque = sum(1 for _, a in allowed if " -- opaque:" in a)
    n_b = sum(1 for _, a in allowed if " -- Glyph-only" in a)
    n_gap = sum(1 for _, a in allowed if a.endswith(", decided"))
    kinds = ", ".join(f"{k} {counts[k]}" for k in sorted(counts))
    lines.append("")
    lines.append(f"binary: {binary_label}")
    lines.append(f"programs: {len(verdicts)} ({kinds}); excluded files: {len(excluded)}")
    lines.append(f"valid programs: {len(positives)}; agree {sum(1 for v in positives if v.agrees)}; "
                 f"do not agree {sum(1 for v in positives if not v.agrees)}")
    lines.append(f"negative cases: {len(negatives)}; refused in N with their code "
                 f"{sum(1 for v in negatives if v.agrees)}; not {sum(1 for v in negatives if not v.agrees)}")
    lines.append(f"duplicates of open gaps: {len(dup)}")
    lines.append(f"nondeterministic programs: {len(nondet)}")
    lines.append(f"allowed exceptions: {len(allowed)} (opaque {n_opaque}, Glyph-only {n_b}, decided gaps {n_gap})")
    lines.append("condition 3: " + ("PASS" if not bad and not dup and not neg_bad and not nondet else "FAIL"))
    return "\n".join(lines) + "\n"


def run_all(binary: str, progs: list[Program], excluded: list[tuple[str, str]], class_b: ClassB,
            ledger: dict, jobs: int, npm_cache: pathlib.Path | None = None,
            installer: Installer = npm_installer) -> str:
    counts = collections.Counter(p.kind for p in progs)
    with tempfile.TemporaryDirectory(prefix="no-tsc-agree-npm-") as npm_tmp:
        modules: dict[str, pathlib.Path] = {}
        if any(p.npm or p.lockset for p in progs):
            if npm_cache is None:
                raise RunError("some probes or apps declare npm packages; pass --npm-cache DIR "
                               "(made by --prepare-npm-cache DIR)")
            modules = install_npm_sets(npm_cache, progs, pathlib.Path(npm_tmp), installer)
        with concurrent.futures.ThreadPoolExecutor(max_workers=max(1, jobs)) as pool:
            verdicts = list(pool.map(lambda p: evaluate_program(binary, p, class_b, ledger, run_raw, modules), progs))
    version = subprocess.run([binary, "--version"], capture_output=True, text=True).stdout.strip()
    return render(verdicts, dict(counts), excluded, version or "glyph")


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--binary", help="the glyph binary to judge")
    ap.add_argument("--app-v1", type=pathlib.Path, help="the frozen application app-v1.1 (a directory)")
    ap.add_argument("--out", type=pathlib.Path, help="also write the report to this file")
    ap.add_argument("--jobs", type=int, default=1, help="programs checked at once (default 1)")
    ap.add_argument("--self-check", action="store_true", help="run twice and compare the reports byte for byte")
    ap.add_argument("--list", action="store_true", help="print the population and stop; runs no compiler")
    ap.add_argument("--npm-cache", type=pathlib.Path, help="the offline npm cache --prepare-npm-cache made")
    ap.add_argument("--prepare-npm-cache", type=pathlib.Path, metavar="DIR",
                    help="resolve the npm probes' pinned packages into DIR (uses the network) and stop")
    ap.add_argument("--class-b", type=pathlib.Path, default=CLASS_B, help=argparse.SUPPRESS)
    a = ap.parse_args(argv)

    try:
        class_b = load_class_b(a.class_b)
        ledger = load_ledger()
        if a.prepare_npm_cache:
            progs, _ = population(None, require_fixtures=False)
            a.prepare_npm_cache.mkdir(parents=True, exist_ok=True)
            for line in prepare_npm_cache(a.prepare_npm_cache.resolve(), [p for p in progs if p.npm or p.lockset]):
                print(line)
            return 0
        if a.list:
            ambiguous: list[tuple[str, str]] = []
            progs, excluded = population(a.app_v1, require_fixtures=False, ambiguous=ambiguous)
            for p in progs:
                tags = []
                if p.expected:
                    tags.append(f"negative {p.expected}")
                if p.tsc_fence:
                    tags.append(f"tsc fence {p.tsc_fence}" + (f" {p.gap}" if p.gap else ", no gap named"))
                elif p.gap:
                    kind = f"{p.probe_kind}, " if p.probe_kind else ""
                    tags.append(f"{kind}gap {p.gap} ({gap_state(p.gap, ledger)})")
                if p.lockset:
                    tags.append("npm from its lockfile: " + " ".join(f"{n}@{v}" for n, v in p.lockset.pins))
                if p.npm:
                    tags.append("npm " + ", ".join(f"{w}: " + " ".join(f"{n}@{v}" for n, v in sorted(d.items()))
                                                   for w, d in sorted(p.npm.items())))
                if p.copies > 1:
                    tags.append(f"{p.copies} copies")
                print(p.id + (f"  [{'; '.join(tags)}]" if tags else ""))
            for name, why in excluded:
                print(f"EXCLUDED {name}: {why}")
            for name, why in ambiguous:
                print(f"AMBIGUOUS {name}: {why} (needs a `kind` field; a run refuses to start)")
            counts = collections.Counter(p.kind for p in progs)
            print(f"{len(progs)} programs ({', '.join(f'{k} {counts[k]}' for k in sorted(counts))}); "
                  f"{sum(1 for p in progs if p.expected)} negative; {len(excluded)} excluded; "
                  f"{len(ambiguous)} ambiguous probes", file=sys.stderr)
            return 0
        if not a.binary:
            ap.error("--binary is required")
        if a.app_v1 is None:
            ap.error("--app-v1 is required: app-v1.1 is part of the population")
        if not a.app_v1.is_dir():
            raise RunError(f"--app-v1 {a.app_v1} is not a directory")
        binary = str(pathlib.Path(a.binary).resolve())
        progs, excluded = population(a.app_v1.resolve())
        report = run_all(binary, progs, excluded, class_b, ledger, a.jobs, a.npm_cache)
        if a.self_check:
            again = run_all(binary, progs, excluded, class_b, ledger, a.jobs, a.npm_cache)
            if again != report:
                sys.stdout.write(report)
                print("self-check: the two runs differ; the report is not deterministic")
                return 1
            report += "self-check: two runs, identical bytes\n"
    except RunError as e:
        print(f"check_no_tsc_agreement: {e}", file=sys.stderr)
        return 2
    sys.stdout.write(report)
    if a.out:
        a.out.write_text(report)
    return 0 if "\ncondition 3: PASS\n" in report else 1


if __name__ == "__main__":
    sys.exit(main())
