#!/usr/bin/env python3
"""Condition 3: `check --no-tsc` agrees with full `check` on every valid program.

The method is fixed by record 407 section 1 and this script implements it as
written. It was committed before its first run.

Population. Every program the project treats as valid Glyph:
  * the corpus: every unit `measure_corpus.py` reads (the 32 apps among them,
    each checked with its own directory as root);
  * `app-v1.1`, the frozen application, from `--app-v1 PATH`;
  * the documentation snippets `check_docs_compile.py` compiles: every compiled
    fence in docs/, AGENTS.md (whose cuts are the guide's topics), llms.txt,
    the generated site (the diary pages and their markers included) and the
    newest release page, with `glyph @run` fences as they stand in those
    documents. Fences the docs check skips (fragments, `needs-deps`,
    `fragment-of=`) are skipped here too.
The enumeration is the one those two scripts use; this script imports it.

Negative cases are checked on their own: the corpus's `tests/negative/` entries
(code from `expected_error`), the catches whose `kind` is `refused` (code from
`case.toml`), and the docs' `expect-error CODE` fences. Each must be refused by
`check --no-tsc` with its code. One refused only by full check is a finding,
and the line says so.

Both modes run with `@example` tests on: `glyph check --json` (F) and
`glyph check --no-tsc --json` (N), never `--no-test`. Only errors count; a
failed `@example` or `@doc @run` test is an error.

Agreement, per program:
  * every error in F is covered. A Glyph diagnostic is covered when the same
    diagnostic (code, file, line, column, message) is in N. A `tsc` error is
    covered when N has a Glyph error on the same line of the same file, or one
    an S1 pairing (`S1_PAIRINGS`) matches to it;
  * every error in N is explained: it is in F as well, or it matches an entry
    of the class (b) list, scripts/glyph_only_refusals.json.

Allowed exceptions, each printed with its reason:
  * the opaque class (G901, G735 for a `match` scrutinee): a `tsc` error whose
    line rests on a type Glyph does not read, an `extern_ts` body other than
    exactly `any` (D29) or a `typeof` type (D32). See `opaque_reason` for the
    rule, which reads the program's own source;
  * a class (b) entry, for an error in N.
The fuzzer's out-of-scope rows apply only to generated programs; none are in
this population, so that class is not implemented.

Output: one line per program that does not agree, then the allowed exceptions,
then a summary and PASS or FAIL. Inputs are sorted and nothing is timed, so two
runs on the same binary print the same bytes; `--self-check` runs twice and
compares them.

    python3 scripts/check_no_tsc_agreement.py --binary PATH --app-v1 PATH [--out FILE] [--jobs N]
    python3 scripts/check_no_tsc_agreement.py --binary PATH --app-v1 PATH --self-check
    python3 scripts/check_no_tsc_agreement.py --list [--app-v1 PATH]

Exit status: 0 on PASS, 1 on FAIL, 2 when the run could not be made (no `tsc`,
a missing fixture, an unreadable class (b) list).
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


def normalise_path(path: str, roots: list[str], scratch: list[str]) -> str:
    """A diagnostic's file as a path under the staged program, `<unit>/...`
    free, so two runs and two modes spell it alike."""
    if not path:
        return ""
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
    return one_line(text)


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
    for d in data.get("diagnostics") or []:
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
    meta = {"tsc": data.get("tsc"), "roots": roots}
    return sorted(out), meta


# ------------------------------------------------------------ S1 pairings
#
# Ported from the S1 line check (records 399 section 2 and 405 section 1). A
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


@dataclass(frozen=True)
class Pairing:
    id: str
    records: str
    glyph_codes: frozenset
    tsc_code: str
    what: str
    test: Callable[[Diag, Diag, list[str]], bool]


S1_PAIRINGS: tuple[Pairing, ...] = (
    Pairing("S1-TS2678", "399 s2", frozenset(ARM_CODES), "TS2678",
            "an arm diagnostic on an arm line and TS2678 on its match's line, naming the arm's value "
            "(or its base type) and the scrutinee type (bool as boolean, Array<T> as T[], Nullable<T> "
            "with and without null)", _pair_ts2678),
    Pairing("S1-tag", "405 s1", frozenset(ARM_CODES), "TS2339",
            "a variant arm over a type that is not a tagged union and TS2339 on `tag` at the match "
            "line, naming the same scrutinee type", _pair_variant_tag),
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
#   1. an opaque type is a `type` whose body is `extern_ts("X")` with X not
#      `any`, or `typeof ...`;
#   2. an opaque value is a `const`, `let`, function, parameter or record field
#      whose written type mentions an opaque type, an inline `extern_ts("X")`
#      with X not `any`, or `typeof`;
#   3. a `tsc` error is in the class when the source line it was mapped to
#      holds an inline opaque body (`extern_ts("X")`, X not `any`, or
#      `typeof`), or names an opaque type or value (a field by `.name` or
#      `name:`). On a `match` line that is G735, the scrutinee case.
# An error left on the emitted `.ts` (not mapped to Glyph) is never opaque.

EXTERN = re.compile(r'extern_ts\(\s*"((?:[^"\\]|\\.)*)"\s*\)')
TYPEOF = re.compile(r"\btypeof\b")
TYPE_DECL = re.compile(r"^\s*(?:pub\s+)?type\s+([A-Za-z_]\w*)\s*(?:<[^=\n]*>)?\s*=\s*(.*)$", re.M)
VALUE_DECL = re.compile(r"^\s*(?:pub\s+)?(?:const|let)\s+(?:mut\s+)?([A-Za-z_]\w*)\s*:\s*([^=\n]+)", re.M)
FN_DECL = re.compile(r"\bfn\s+([A-Za-z_]\w*)\s*(?:<[^>(]*>)?\s*\((.*?)\)\s*(?:->\s*([^{\n]+))?", re.S)
PARAM = re.compile(r"([A-Za-z_]\w*)\s*:\s*([^,]+)")
FIELD = re.compile(r"([A-Za-z_]\w*)\s*\??\s*:\s*([^,}\n]+)")


def inline_opaque(text: str) -> str | None:
    for m in EXTERN.finditer(text):
        if m.group(1).strip() != "any":
            return f'extern_ts("{m.group(1)}")'
    if TYPEOF.search(text):
        return "typeof"
    return None


@dataclass
class OpaqueFacts:
    types: dict[str, str] = field(default_factory=dict)   # name -> body shown
    values: dict[str, str] = field(default_factory=dict)  # name -> why
    fields: dict[str, str] = field(default_factory=dict)  # name -> why


def _mentions(text: str, names: dict[str, str], qualified: bool = False) -> str | None:
    """The first of `names` written as a whole word in `text`. A value name
    after a `.` is a field read of the same spelling, so it does not count;
    a type name may be qualified by its module (`lib.LooseArr`)."""
    before = r"(?<!\w)" if qualified else r"(?<![\w.])"
    for n in sorted(names):
        if re.search(rf"{before}{re.escape(n)}\b", text):
            return n
    return None


def opaque_facts(sources: dict[str, str]) -> OpaqueFacts:
    facts = OpaqueFacts()
    texts = [sources[k] for k in sorted(sources)]
    for text in texts:
        for m in TYPE_DECL.finditer(text):
            body = m.group(2).strip()
            if body.startswith("extern_ts"):
                b = EXTERN.match(body)
                if b and b.group(1).strip() != "any":
                    facts.types[m.group(1)] = f'extern_ts("{b.group(1)}")'
            elif body.startswith("typeof"):
                facts.types[m.group(1)] = body.split("//")[0].strip()

    def opaque_type_text(t: str) -> str | None:
        inl = inline_opaque(t)
        if inl:
            return inl
        n = _mentions(t, facts.types, qualified=True)
        return f"`{n}` = {facts.types[n]}" if n else None

    for text in texts:
        for m in VALUE_DECL.finditer(text):
            why = opaque_type_text(m.group(2))
            if why:
                facts.values.setdefault(m.group(1), why)
        for m in FN_DECL.finditer(text):
            if m.group(3):
                why = opaque_type_text(m.group(3))
                if why:
                    facts.values.setdefault(m.group(1), why)
            for p in PARAM.finditer(m.group(2) or ""):
                why = opaque_type_text(p.group(2))
                if why:
                    facts.values.setdefault(p.group(1), why)
        for m in TYPE_DECL.finditer(text):
            body = m.group(2)
            if "{" in body:
                start = text.find("{", m.start(2))
                end = text.find("}", start)
                for f in FIELD.finditer(text[start + 1:end if end > 0 else None]):
                    why = opaque_type_text(f.group(2))
                    if why:
                        facts.fields.setdefault(f.group(1), why)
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
    inl = inline_opaque(text)
    if inl:
        rule = "D32" if inl == "typeof" else "D29"
        return f"opaque: {inl} on the line ({rule}; {gap})"
    n = _mentions(text, facts.types, qualified=True)
    if n:
        rule = "D32" if facts.types[n].startswith("typeof") else "D29"
        return f"opaque: type `{n}` = {facts.types[n]} ({rule}; {gap})"
    n = _mentions(text, facts.values)
    if n:
        why = facts.values[n]
        rule = "D32" if "typeof" in why else "D29"
        return f"opaque: `{n}` is typed {why} ({rule}; {gap})"
    for name in sorted(facts.fields):
        if re.search(rf"\.{re.escape(name)}\b|(?<![\w.]){re.escape(name)}\s*:", text):
            why = facts.fields[name]
            rule = "D32" if "typeof" in why else "D29"
            return f"opaque: field `{name}` is typed {why} ({rule}; {gap})"
    return None


# ------------------------------------------------------------ class (b)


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

    def show(self) -> str:
        extra = f", {', '.join(self.also)}" if self.also else ""
        return f"class (b) {self.id} ({self.decision}{extra})"


def load_class_b(path: pathlib.Path = CLASS_B) -> list[Entry]:
    try:
        data = json.loads(path.read_text())
    except (OSError, ValueError) as e:
        raise RunError(f"cannot read the class (b) list {path}: {e}")
    out = []
    seen = set()
    for e in data.get("entries", []):
        eid = e.get("id")
        if not eid or eid in seen:
            raise RunError(f"class (b) list: missing or repeated id {eid!r}")
        seen.add(eid)
        if not re.fullmatch(r"[GD]\d+", str(e.get("decision", ""))):
            raise RunError(f"class (b) {eid}: decision must be a G or D number")
        codes = e.get("codes") or []
        if not codes or not all(re.fullmatch(r"E\d{4}", c) for c in codes):
            raise RunError(f"class (b) {eid}: codes must be Glyph E-codes")
        pat = e.get("pattern")
        try:
            rx = re.compile(pat) if pat is not None else None
        except re.error as err:
            raise RunError(f"class (b) {eid}: bad pattern: {err}")
        out.append(Entry(eid, frozenset(codes), rx, e["decision"], tuple(e.get("also") or ())))
    return out


# ------------------------------------------------------------ judging


@dataclass
class Mode:
    """One run's outcome: errors, or why there are none to read."""

    errors: list[Diag]
    tsc: str | None = None
    unreadable: str | None = None


@dataclass
class Verdict:
    id: str
    agrees: bool
    problems: list[str] = field(default_factory=list)
    allowed: list[str] = field(default_factory=list)
    negative: bool = False


def judge(pid: str, full: Mode, notsc: Mode, sources: dict[str, str],
          class_b: list[Entry], expected: str | None = None) -> Verdict:
    """Agreement for one program (record 407 s1)."""
    if expected is not None:
        return judge_negative(pid, full, notsc, expected)
    v = Verdict(pid, True)
    for name, m in (("F", full), ("N", notsc)):
        if m.unreadable:
            v.agrees = False
            v.problems.append(f"[{name}] no report: {m.unreadable}")
    if not v.agrees:
        return v

    n_counts = collections.Counter(d.key() for d in notsc.errors)
    f_counts = collections.Counter(d.key() for d in full.errors)
    n_glyph = [d for d in notsc.errors if d.origin != "tsc" and d.line]
    facts: OpaqueFacts | None = None

    used = collections.Counter()
    for d in full.errors:
        if d.origin != "tsc":
            if used[d.key()] < n_counts[d.key()]:
                used[d.key()] += 1
                continue
            v.problems.append(f"uncovered [F] {d.show()}")
            continue
        if any(g.file == d.file and g.line == d.line for g in n_glyph):
            continue
        pair = next((p for g in n_glyph if (p := s1_pairing(g, d, sources))), None)
        if pair:
            continue
        if facts is None:
            facts = opaque_facts(sources)
        why = opaque_reason(d, sources, facts)
        if why:
            v.allowed.append(f"[F] {d.show()} -- {why}")
            continue
        v.problems.append(f"uncovered [F] {d.show()}")

    used = collections.Counter()
    for d in notsc.errors:
        if used[d.key()] < f_counts[d.key()]:
            used[d.key()] += 1
            continue
        entry = next((e for e in class_b if e.matches(d)), None)
        if entry:
            v.allowed.append(f"[N] {d.show()} -- {entry.show()}")
            continue
        v.problems.append(f"unexplained [N] {d.show()}")
    v.agrees = not v.problems
    return v


def judge_negative(pid: str, full: Mode, notsc: Mode, expected: str) -> Verdict:
    v = Verdict(pid, True, negative=True)
    if notsc.unreadable:
        v.agrees = False
        v.problems.append(f"[N] no report: {notsc.unreadable}")
        return v
    codes = sorted({d.code for d in notsc.errors})
    if expected in codes:
        return v
    v.agrees = False
    said = f"refuses with {', '.join(codes)}" if codes else "accepts it"
    line = f"expected {expected}; N {said}"
    if not full.unreadable:
        f_codes = sorted({d.code for d in full.errors})
        f_tsc = sorted({d.code for d in full.errors if d.origin == "tsc"})
        if expected in f_codes and expected in f_tsc:
            line += f"; refused only by tsc in F ({', '.join(f_tsc)})"
        elif f_codes:
            line += f"; F refuses with {', '.join(f_codes)}"
        else:
            line += "; F accepts it"
    v.problems.append(line)
    return v


# ------------------------------------------------------------ population


@dataclass
class Program:
    id: str
    kind: str                      # corpus kind, `app-v1.1` or `doc`
    stage: Callable[[pathlib.Path], tuple[pathlib.Path, str]]
    expected: str | None = None    # set for a negative case


def _import(name: str):
    sys.path.insert(0, str(ROOT / "scripts"))
    return __import__(name)


def _copy_dir(src: pathlib.Path, dest: pathlib.Path) -> None:
    shutil.copytree(src, dest, ignore=shutil.ignore_patterns("node_modules", "dist", "gen", ".glyph-runtime"))
    nm = src / "node_modules"
    if nm.is_dir():
        os.symlink(nm, dest / "node_modules")


def corpus_programs() -> list[Program]:
    mc = _import("measure_corpus")
    mc.ROOT = ROOT
    out = []
    for u in mc.units():
        expected = None
        if u["kind"] == "negative":
            expected = (ROOT / u["copy"] / "expected_error").read_text().strip()
        elif u["kind"] == "negative-file":
            expected = (ROOT / u["copy"]).with_suffix(".expected_error").read_text().strip()
        elif u["kind"] == "catch":
            meta = tomllib.loads((ROOT / u["copy"] / "case.toml").read_text())
            if meta.get("kind", "refused") == "refused":
                expected = str(meta.get("code") or "")
        out.append(Program(
            id=f'{u["kind"]} {u["id"]}',
            kind=u["kind"],
            stage=lambda scratch, u=u, mc=mc: mc.stage(u, scratch),
            expected=expected or (None if expected is None else "?"),
        ))
    return out


def app_v1_program(path: pathlib.Path) -> Program:
    def stage(scratch: pathlib.Path) -> tuple[pathlib.Path, str]:
        dest = scratch / "u"
        _copy_dir(path, dest)
        return dest, "."
    return Program(id="app-v1.1", kind="app-v1.1", stage=stage)


def doc_programs(require_fixtures: bool = True) -> list[Program]:
    """The fences `check_docs_compile.py` compiles, staged as it stages them."""
    dc = _import("check_docs_compile")
    react_ready = (dc.REACT_MODULES / "@types" / "react").is_dir() and (dc.REACT_MODULES / "react").is_dir()
    npm_ready = dc.NPM_MODULES.is_dir()
    packages = dc.npm_packages()
    builtins = dc.node_builtins()
    out: list[Program] = []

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

    for path in sorted(dc.sources()):
        rel = str(path.relative_to(ROOT))
        blocks, _unmarked = dc.snippets(path)
        react_siblings: dict[str, str] = {}
        declared = dc.ambient_blocks(path)
        for line, body, mark, arg in blocks:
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
                out.append(Program(pid, "doc", npm(body, used), arg or None))
                continue
            if mark == "needs-react":
                own = dc.MODULE_NAME.match(body)
                siblings = dc.sibling_closure(body, react_siblings)
                if own:
                    react_siblings[own.group(1)] = body
                if not dc.self_contained(body) or not dc.needs_only_react(body, siblings):
                    continue
                need(react_ready, str(dc.REACT_MODULES.relative_to(ROOT)), pid)
                out.append(Program(pid, "doc", react(body, dict(siblings)), arg or None))
                continue
            if mark == "expect-error":
                if not arg:
                    continue
                out.append(Program(pid, "doc", plain(body), arg))
                continue
            out.append(Program(pid, "doc", plain(body), None))
    return out


def population(app_v1: pathlib.Path | None, require_fixtures: bool = True) -> list[Program]:
    progs = corpus_programs()
    if app_v1 is not None:
        progs.append(app_v1_program(app_v1))
    progs += doc_programs(require_fixtures)
    return sorted(progs, key=lambda p: p.id)


# ------------------------------------------------------------ running


def run_mode(binary: str, cwd: pathlib.Path, target: str, no_tsc: bool, scratch: list[str]) -> Mode:
    args = [binary, "check", "--json"] + (["--no-tsc"] if no_tsc else []) + [target]
    try:
        p = subprocess.run(args, cwd=cwd, capture_output=True, text=True, timeout=TIMEOUT)
    except subprocess.TimeoutExpired:
        return Mode([], unreadable=f"timed out after {TIMEOUT}s")
    try:
        errors, meta = parse_report(p.stdout, scratch, str(cwd))
    except (ValueError, json.JSONDecodeError):
        first = scrub((p.stderr or p.stdout or "").strip().split("\n")[0], scratch)
        return Mode([], unreadable=f"exit {p.returncode}: {first}")
    if not no_tsc and meta.get("tsc") == "not-found":
        raise RunError("tsc is not on PATH, so full check cannot run")
    return Mode(errors, tsc=meta.get("tsc"))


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


def evaluate_program(binary: str, prog: Program, class_b: list[Entry]) -> Verdict:
    with tempfile.TemporaryDirectory(prefix="no-tsc-agree-") as tmp:
        scratch_dir = pathlib.Path(tmp)
        cwd, target = prog.stage(scratch_dir)
        unit = cwd.resolve()
        scratch = sorted({str(cwd), str(unit), os.path.realpath(str(cwd))}, key=len, reverse=True)
        full = run_mode(binary, cwd, target, False, scratch)
        notsc = run_mode(binary, cwd, target, True, scratch)
        sources = glyph_sources(unit, scratch)
    return judge(prog.id, full, notsc, sources, class_b, prog.expected)


def render(verdicts: list[Verdict], counts: dict[str, int], binary_label: str) -> str:
    verdicts = sorted(verdicts, key=lambda v: v.id)
    lines = []
    bad = [v for v in verdicts if not v.agrees and not v.negative]
    neg_bad = [v for v in verdicts if not v.agrees and v.negative]
    for v in bad:
        lines.append(f"DISAGREE {v.id}: " + " | ".join(v.problems))
    for v in neg_bad:
        lines.append(f"NEGATIVE {v.id}: " + " | ".join(v.problems))
    allowed = [(v.id, a) for v in verdicts for a in sorted(v.allowed)]
    for pid, a in allowed:
        lines.append(f"ALLOWED {pid}: {a}")
    positives = [v for v in verdicts if not v.negative]
    negatives = [v for v in verdicts if v.negative]
    n_opaque = sum(1 for _, a in allowed if " -- opaque:" in a)
    n_b = sum(1 for _, a in allowed if " -- class (b)" in a)
    kinds = ", ".join(f"{k} {counts[k]}" for k in sorted(counts))
    lines.append("")
    lines.append(f"binary: {binary_label}")
    lines.append(f"programs: {len(verdicts)} ({kinds})")
    lines.append(f"valid programs: {len(positives)}; agree {len(positives) - len(bad)}; do not agree {len(bad)}")
    lines.append(f"negative cases: {len(negatives)}; refused in N with their code {len(negatives) - len(neg_bad)}; "
                 f"not {len(neg_bad)}")
    lines.append(f"allowed exceptions: {len(allowed)} (opaque {n_opaque}, class (b) {n_b})")
    lines.append("condition 3: " + ("PASS" if not bad and not neg_bad else "FAIL"))
    return "\n".join(lines) + "\n"


def run_all(binary: str, progs: list[Program], class_b: list[Entry], jobs: int) -> str:
    counts = collections.Counter(p.kind for p in progs)
    with concurrent.futures.ThreadPoolExecutor(max_workers=max(1, jobs)) as pool:
        verdicts = list(pool.map(lambda p: evaluate_program(binary, p, class_b), progs))
    version = subprocess.run([binary, "--version"], capture_output=True, text=True).stdout.strip()
    return render(verdicts, dict(counts), version or "glyph")


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--binary", help="the glyph binary to judge")
    ap.add_argument("--app-v1", type=pathlib.Path, help="the frozen application app-v1.1 (a directory)")
    ap.add_argument("--out", type=pathlib.Path, help="also write the report to this file")
    ap.add_argument("--jobs", type=int, default=1, help="programs checked at once (default 1)")
    ap.add_argument("--self-check", action="store_true", help="run twice and compare the reports byte for byte")
    ap.add_argument("--list", action="store_true", help="print the population and stop; runs no compiler")
    ap.add_argument("--class-b", type=pathlib.Path, default=CLASS_B, help=argparse.SUPPRESS)
    a = ap.parse_args(argv)

    try:
        class_b = load_class_b(a.class_b)
        if a.list:
            progs = population(a.app_v1, require_fixtures=False)
            for p in progs:
                print(f"{p.id}" + (f"  [negative {p.expected}]" if p.expected else ""))
            print(f"{len(progs)} programs", file=sys.stderr)
            return 0
        if not a.binary:
            ap.error("--binary is required")
        if a.app_v1 is None:
            ap.error("--app-v1 is required: app-v1.1 is part of the population")
        if not a.app_v1.is_dir():
            raise RunError(f"--app-v1 {a.app_v1} is not a directory")
        binary = str(pathlib.Path(a.binary).resolve())
        progs = population(a.app_v1.resolve())
        report = run_all(binary, progs, class_b, a.jobs)
        if a.self_check:
            again = run_all(binary, progs, class_b, a.jobs)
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
