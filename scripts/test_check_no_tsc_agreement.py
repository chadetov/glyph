#!/usr/bin/env python3
"""Tests for check_no_tsc_agreement.py on synthetic pairs of reports.

No compiler runs here: each case is two canned `glyph check --json` reports
(full and `--no-tsc`) and the program source they are about. The gap ledger is
a small one written here, so the cases do not move with docs/.

    python3 scripts/test_check_no_tsc_agreement.py
"""
import json
import os
import pathlib
import sys
import tempfile

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import check_no_tsc_agreement as c  # noqa: E402

CLASS_B = c.load_class_b()
SCRATCH = ["/tmp/agree-x/u"]
LEDGER_TEXT = """# Gaps

- **G901. [DECIDED] An argument of opaque type is not compared with its slot.**
- **G950. A tsc-only refusal, still open.**
  Ruled out of scope in a sentence, which counts for nothing.
- **G951. [FIXED] Closed.**
- **G952. [HALF FIXED] Half of it closed.**
- **G953. [DECIDED] Kept as tsc's.**
- **G954. `[FIXED]` A marker in backticks does not parse.**
- **G955. [IMPROVED] Not one of the markers.**
- **G956. [DECIDED - NOT PLANNED] A note after the marker word.**
- **G957. [HALF] Not a whole marker.**
"""


def ledger_of(text):
    with tempfile.TemporaryDirectory() as tmp:
        path = pathlib.Path(tmp) / "gaps.md"
        path.write_text(text)
        return c.load_ledger(path)


LEDGER = ledger_of(LEDGER_TEXT)


def diag(code, line, message, col=1, file="main.glyph", stage=None, severity="error", note=None):
    d = {
        "code": code, "severity": severity, "message": message, "file": file,
        "range": {"start": {"line": line, "col": col, "offset": 0}, "end": {"line": line, "col": col + 1, "offset": 0}},
        "stage": stage or ("tsc" if code.startswith("TS") else "typecheck"),
    }
    if note:
        d["note"] = note
    return d


def report(*diags, tsc="passed", failures=()):
    return json.dumps({
        "ok": not diags, "errors": len(diags), "warnings": 0, "tsc": tsc,
        "project_root": SCRATCH[0], "project_roots": SCRATCH,
        "diagnostics": list(diags),
        "examples": {"total": 0, "ran": True, "skipped": False, "failures": list(failures)},
    })


def mode(text):
    errors, meta = c.parse_report(text, SCRATCH)
    return c.Mode(errors, tsc=meta["tsc"], warnings=meta["warnings"])


def prog(kind="corpus", expected=None, tsc_fence=None, gap=None, declares=()):
    return c.Program("p", kind, lambda s: (s, "."), expected, tsc_fence, gap, frozenset(declares))


def judge(full, notsc, src, **kw):
    return c.judge(prog(**kw), mode(full), mode(notsc), {"main.glyph": src}, CLASS_B, LEDGER)


MATCH_SRC = "\n".join([
    "module main",
    "type Mode = \"a\" | \"b\"",
    "pub fn f(m: Mode) -> int {",
    "  return match m {",
    "    \"a\" => 0,",
    "    1 => 1,",
    "    else => 2,",
    "  }",
    "}",
])

OPAQUE_SRC = "\n".join([
    "module main",
    "type LooseArr = extern_ts(\"any[]\")",
    "type Other = { n: int }",
    "fn loose_arr() -> LooseArr {",
    "  return extern_ts(\"[1]\")",
    "}",
    "fn g<T>(a: T, b: T) -> T { return a }",
    "pub fn main() -> void {",
    "  let o: Other = { n: 1, }",
    "  g(o, loose_arr())",
    "  let k: string = 5",
    "}",
])

TS_ON_LINE_11 = diag("TS2322", 11, "Type 'number' is not assignable to type 'string'.", col=7)


def case_clean_program_agrees():
    assert judge(report(), report(), MATCH_SRC).agrees


def case_missed_refusal_covered_on_the_same_line():
    # The tsc error is covered by the Glyph error on its line, and that Glyph
    # error is itself a finding: a Glyph refusal on a valid program.
    g = diag("E0204", 11, "type mismatch: expected `string`, found `int`", col=3)
    v = judge(report(TS_ON_LINE_11, tsc="failed"), report(g), OPAQUE_SRC)
    assert not any(p.startswith("missed refusal") for p in v.problems), v.problems
    assert v.problems == ["Glyph refusal [N] E0204 main.glyph:11:3 type mismatch: expected `string`, found `int`"], v.problems


def case_s1_pairing_covers():
    g = diag("E0274", 6, "the arm `1` can never match a value of type `Mode`", col=5)
    t = diag("TS2678", 4, "Type '1' is not comparable to type 'Mode'.", col=10)
    v = judge(report(t, tsc="failed"), report(g), MATCH_SRC)
    assert not any("missed refusal" in p for p in v.problems), v.problems
    wrong = diag("TS2678", 4, "Type '2' is not comparable to type 'Mode'.", col=10)
    v = judge(report(wrong, tsc="failed"), report(g), MATCH_SRC)
    assert v.problems[0].startswith("missed refusal [F] TS2678"), v.problems


def case_s1_bool_and_tag():
    src = "\n".join(["module main", "pub fn f(b: bool) -> int {", "  return match b {",
                     "    1 => 0,", "    else => 1,", "  }", "}"])
    g = diag("E0274", 4, "the arm `1` can never match a value of type `bool`")
    t = diag("TS2678", 3, "Type 'number' is not comparable to type 'boolean'.")
    assert not any("missed" in p for p in judge(report(t), report(g), src).problems)
    g2 = diag("E0274", 4, "the arm `Circle(k)` can never match a value of type `Box`, which is not a tagged union")
    t2 = diag("TS2339", 3, "Property 'tag' does not exist on type 'Box'.")
    assert not any("missed" in p for p in judge(report(t2), report(g2), src).problems)


def case_s1_nullable_read():
    src = "\n".join(["module main", "type Shape = Circle(number) | Empty",
                     "pub fn f(ns: Nullable<Shape>) -> number {", "  return match ns {",
                     "    Circle(k) => k,", "    else => 1,", "  }", "}"])
    g = diag("E0274", 5, "the arm `Circle` matches a value of type `Nullable<Shape>` by variant: a "
             "`Nullable` cannot be matched by variant; use `??` or `nullable.to_option(x)` and match the `Option`")
    t = diag("TS18047", 4, "'__m0' is possibly 'null'.")
    assert not any("missed" in p for p in judge(report(t, tsc="failed"), report(g), src).problems)
    # Another line, or an arm diagnostic of another kind, does not pair.
    elsewhere = diag("TS18047", 3, "'__m0' is possibly 'null'.")
    v = judge(report(elsewhere, tsc="failed"), report(g), src)
    assert v.problems[0].startswith("missed refusal [F] TS18047"), v.problems
    other = diag("E0274", 5, "the arm `Circle` can never match a value of type `Rec`, which is not a tagged union")
    v = judge(report(t, tsc="failed"), report(other), src)
    assert v.problems[0].startswith("missed refusal [F] TS18047"), v.problems


def case_uncovered_tsc_error_fails():
    v = judge(report(TS_ON_LINE_11, tsc="failed"), report(), OPAQUE_SRC)
    assert v.problems == ["missed refusal [F] TS2322 main.glyph:11:7 Type 'number' is not assignable to type 'string'."], v.problems


def case_opaque_needs_the_alias_in_the_message():
    named = diag("TS2345", 10, "Argument of type 'LooseArr' is not assignable to parameter of type 'Other'.")
    v = judge(report(named, tsc="failed"), report(), OPAQUE_SRC)
    assert v.agrees and "opaque: `loose_arr` is `LooseArr` = extern_ts(\"any[]\")" in v.allowed[0] and "G901" in v.allowed[0], v.allowed
    body = diag("TS2345", 10, "Argument of type 'any[]' is not assignable to parameter of type 'Other'.")
    assert judge(report(body, tsc="failed"), report(), OPAQUE_SRC).agrees
    # On the opaque line, but tsc names neither the alias nor its body.
    other = diag("TS2345", 10, "Argument of type 'Other' is not assignable to parameter of type 'string'.")
    v = judge(report(other, tsc="failed"), report(), OPAQUE_SRC)
    assert not v.agrees and v.problems[0].startswith("missed refusal"), v.problems
    # extern_ts("any") is read by Glyph, so it is never opaque.
    plain = OPAQUE_SRC.replace('extern_ts("any[]")', 'extern_ts("any")')
    v = judge(report(named, tsc="failed"), report(), plain)
    assert not v.agrees


def case_opaque_typeof_and_match():
    seed = "\n".join(["module main", "const SEED: string = \"x\"", "type Seed = typeof SEED",
                      "fn s() -> Seed { return SEED }", "pub fn main() -> int {",
                      "  return match s() {", "    \"a\" => 1,", "    else => 0,", "  }", "}"])
    t = diag("TS2678", 6, "Type '\"a\"' is not comparable to type 'Seed'.")
    v = judge(report(t, tsc="failed"), report(), seed)
    assert v.agrees and "D32" in v.allowed[0] and "G735" in v.allowed[0], v.allowed
    t2 = diag("TS2678", 6, "Type '\"a\"' is not comparable to type 'string'.")
    assert not judge(report(t2, tsc="failed"), report(), seed).agrees


def case_glyph_refusal_on_a_valid_program_is_a_finding():
    g = diag("E0204", 5, "type mismatch: expected `string`, found `int`")
    v = judge(report(g), report(g), MATCH_SRC)
    assert v.problems == ["Glyph refusal [N] E0204 main.glyph:5:1 type mismatch: expected `string`, found `int`"], v.problems


def case_listed_refusal_needs_a_declaration():
    g = diag("E0210", 5, "type `Shape` has no field `tag`: a tagged union has no members")
    v = judge(report(g), report(g), MATCH_SRC)
    assert not v.agrees and "matches Glyph-only b15 (G731" in v.problems[0] and "does not declare" in v.problems[0], v.problems
    v = judge(report(g), report(g), MATCH_SRC, declares={"G731"})
    assert v.agrees and "Glyph-only b15 (G731" in v.allowed[0], v.allowed
    v = judge(report(g), report(g), MATCH_SRC, declares={"D49"})
    assert v.agrees  # D49 is one of the numbers b15 traces to


def case_note_matcher():
    g = diag("E0204", 5, "type mismatch: expected `int`, found `2.5`",
             note="`2.5` is not a whole number, and an `int` holds only whole numbers (D31)")
    v = judge(report(g), report(g), MATCH_SRC, declares={"G752"})
    assert v.agrees and "b24 (G752" in v.allowed[0], v.allowed


def case_negative():
    refused = diag("E0211", 3, "argument type mismatch: expected `Mode`, found `string`")
    assert judge(report(refused), report(refused), MATCH_SRC, expected="E0211").agrees
    t = diag("TS2345", 3, "Argument of type 'string' is not assignable to parameter of type 'Mode'.")
    v = judge(report(t, tsc="failed"), report(), MATCH_SRC, expected="E0211")
    assert not v.agrees and v.negative
    assert v.problems == ["expected E0211; N accepts it; refused only by tsc in F (TS2345)"], v.problems
    v = judge(report(refused), report(refused), MATCH_SRC, expected="E0204")
    assert not v.agrees and "N refuses with E0211" in v.problems[0], v.problems


def case_warnings_ignored():
    w = diag("E0275", 5, "an arm that can never run", severity="warning")
    v = judge(report(w), report(w), MATCH_SRC)
    assert v.agrees and not v.allowed, (v.problems, v.allowed)


def case_examples_fold_into_a_missed_refusal():
    f = {"code": "E0400", "kind": "example", "entity": "main::f", "nth": 1,
         "detail": "(f()) != (2)", "message": "main::f example #1: (f()) != (2)"}
    v = judge(report(TS_ON_LINE_11, tsc="failed"), report(failures=[f]), OPAQUE_SRC)
    assert len(v.problems) == 1, v.problems
    assert v.problems[0].startswith("missed refusal [F] TS2322") and "N's example failures" in v.problems[0] \
        and "E0400" in v.problems[0], v.problems
    # With no missed tsc error, an example failure is a finding of its own.
    v = judge(report(failures=[f]), report(failures=[f]), MATCH_SRC)
    assert v.problems and v.problems[0].startswith("Glyph refusal [N] E0400"), v.problems


def case_tsc_fence():
    ts = diag("TS2322", 11, "Type 'number' is not assignable to type 'string'.")
    v = judge(report(ts, tsc="failed"), report(), OPAQUE_SRC, tsc_fence="TS2322")
    assert not v.agrees and v.problems[-1] == "the `expect-error TS2322` marker names no gap", v.problems
    v = judge(report(ts, tsc="failed"), report(), OPAQUE_SRC, tsc_fence="TS2322", gap="G953")
    assert v.agrees and v.allowed[0].endswith("shows G953, decided"), v.allowed
    v = judge(report(ts, tsc="failed"), report(), OPAQUE_SRC, tsc_fence="TS2322", gap="D49")
    assert v.agrees  # a D-rule is a decision
    v = judge(report(ts, tsc="failed"), report(), OPAQUE_SRC, tsc_fence="TS2322", gap="G952")
    assert v.duplicate_of == "G952"  # [HALF FIXED] is open
    v = judge(report(ts, tsc="failed"), report(), OPAQUE_SRC, tsc_fence="TS2322", gap="G954")
    assert not v.agrees and "no readable status marker" in v.problems[-1], v.problems
    v = judge(report(ts, tsc="failed"), report(), OPAQUE_SRC, tsc_fence="TS2322", gap="G950")
    assert not v.agrees and v.duplicate_of == "G950", v
    v = judge(report(ts, tsc="failed"), report(), OPAQUE_SRC, tsc_fence="TS2322", gap="G951")
    assert not v.agrees and v.duplicate_of is None and "marks fixed" in v.problems[-1], v.problems
    v = judge(report(ts, tsc="failed"), report(), OPAQUE_SRC, tsc_fence="TS2322", gap="G9999")
    assert "does not define" in v.problems[-1]
    v = judge(report(ts, tsc="failed"), report(), OPAQUE_SRC, tsc_fence="TS2322", gap="G735")
    assert v.agrees


def case_probe_of_an_open_gap_is_a_duplicate():
    ts = diag("TS2345", 10, "Argument of type 'Other' is not assignable to parameter of type 'string'.")
    v = judge(report(ts, tsc="failed"), report(), OPAQUE_SRC, kind="probe", gap="G950", declares={"G950"})
    assert not v.agrees and v.duplicate_of == "G950" and not v.negative
    assert c.render([v], {"probe": 1}, [], "glyph 0").startswith("DUPLICATE p (duplicates G950, open): missed refusal")
    # A false refusal on an open gap is the same duplicate.
    g = diag("E0204", 9, "type mismatch: expected `Other`, found `int`")
    v = judge(report(g), report(g), OPAQUE_SRC, kind="probe", gap="G950")
    assert v.duplicate_of == "G950" and v.problems[0].startswith("Glyph refusal [N] E0204"), v.problems
    # Agreeing today does not make an open gap's probe pass.
    v = judge(report(), report(), OPAQUE_SRC, kind="probe", gap="G952")
    assert not v.agrees and v.duplicate_of == "G952" and v.problems == ["agrees today"], v.problems


def case_probe_of_a_fixed_gap_is_housekeeping():
    v = judge(report(), report(), OPAQUE_SRC, kind="probe", gap="G951")
    assert not v.agrees and v.duplicate_of is None
    assert v.problems[0].startswith("housekeeping: a probe of G951, which the ledger marks fixed"), v.problems
    line = c.render([v], {"probe": 1}, [], "glyph 0").splitlines()[0]
    assert line.startswith("DISAGREE p: housekeeping"), line


def case_missing_marker_is_a_finding():
    assert LEDGER["G901"] == "decided" and LEDGER["G950"] == "open" and LEDGER["G952"] == "open"
    assert LEDGER["G951"] == "fixed" and LEDGER["G954"].startswith("unreadable")
    assert LEDGER["G955"] == "unreadable: [IMPROVED]"
    assert LEDGER["G956"] == "decided" and LEDGER["G957"] == "unreadable: [HALF]", LEDGER
    v = judge(report(), report(), OPAQUE_SRC, kind="probe", gap="G955")
    assert not v.agrees and "G955's ledger entry has no readable status marker ([IMPROVED]); add one" in v.problems[0], v.problems
    v = judge(report(), report(), OPAQUE_SRC, kind="probe", gap="G9999")
    assert "does not define" in v.problems[0]


def case_nondeterministic_program():
    clean = report()
    flipped = report(diag("E0218", 5, "non-exhaustive match on `Mode`"))
    calls = []

    def runner(binary, cwd, target, no_tsc):
        calls.append(no_tsc)
        n = sum(1 for x in calls if x == no_tsc)
        out = flipped if (no_tsc and n == 2) else clean
        return c.Raw(0, out, "")

    def stage(scratch):
        d = scratch / "u"
        d.mkdir()
        (d / "main.glyph").write_text(MATCH_SRC)
        return d, "."
    p = c.Program("flip", "corpus", stage)
    v = c.evaluate_program("glyph", p, CLASS_B, LEDGER, runner)
    assert calls == [False, True, False, True], calls
    assert v.nondeterministic and not v.agrees and v.problems[0].startswith("[N] two runs differ"), v.problems
    out = c.render([v], {"corpus": 1}, [], "glyph 0")
    assert out.splitlines()[0].startswith("NONDETERMINISTIC flip: [N] two runs differ")
    assert "nondeterministic programs: 1" in out and out.rstrip().endswith("condition 3: FAIL")
    # The same runner with no flip judges the program.
    calls.clear()
    steady = c.evaluate_program("glyph", p, CLASS_B, LEDGER, lambda b, cw, t, nt: c.Raw(0, clean, ""))
    assert steady.agrees and not steady.nondeterministic


def case_unreadable():
    v = c.judge(prog(), c.Mode([], unreadable="exit 2: boom"), mode(report()), {}, CLASS_B, LEDGER)
    assert not v.agrees and v.problems == ["[F] no report: exit 2: boom"]


def case_paths_normalised():
    d = diag("TS2322", 2, "Type 'x' in /tmp/agree-x/u/src/main.glyph", file="/tmp/agree-x/u/src/main.glyph")
    errors, _ = c.parse_report(report(d), SCRATCH)
    assert errors[0].file == "src/main.glyph" and "<unit>/src/main.glyph" in errors[0].message, errors
    rel = json.dumps({"project_root": ".", "diagnostics": [diag("E0204", 1, "m", file="main.glyph")]})
    errors, _ = c.parse_report(rel, SCRATCH, cwd=SCRATCH[0])
    assert errors[0].file == "main.glyph", errors


def case_render_deterministic():
    ok = c.Verdict("b", True)
    bad = c.Verdict("a", False, ["Glyph refusal [N] E0204 main.glyph:5:1 x"])
    neg = c.Verdict("c", False, ["expected E0211; N accepts it; F accepts it"], negative=True)
    allowed = c.Verdict("d", True, [], ["[F] TS2345 main.glyph:1:1 m -- opaque: x (D29; G901)"])
    excl = [("z.glyph", "single file with no declared outcome"), ("a.glyph", "single file with no declared outcome")]
    one = c.render([ok, bad, neg, allowed], {"doc": 2, "app": 2}, excl, "glyph 0")
    two = c.render([allowed, neg, bad, ok], {"app": 2, "doc": 2}, list(reversed(excl)), "glyph 0")
    assert one == two
    lines = one.splitlines()
    assert lines[0] == "DISAGREE a: Glyph refusal [N] E0204 main.glyph:5:1 x"
    assert lines[1].startswith("NEGATIVE c:")
    assert "EXCLUDED a.glyph: single file with no declared outcome" in lines
    assert one.rstrip().endswith("condition 3: FAIL")
    assert c.render([ok], {"app": 1}, [], "glyph 0").rstrip().endswith("condition 3: PASS")


N_PASS = {"args": ["check", "--no-tsc", "--no-test", "."], "expect": {"exit": 0, "contains": ["no diagnostics"]}}
F_TS = {"args": ["check", "--no-test", "."], "expect": {"exit": 1, "contains": ["[TS2345]"]}}
N_E0204 = {"args": ["check", "--no-tsc", "."], "expect": {"exit": 1, "contains": ["[E0204] Error: typecheck"]}}
QUERY = {"args": ["query", "hover", "--path", "main.glyph"], "expect": {"exit": 0, "contains": ["x"]}}


def case_classify_missed_refusal_counts():
    k = c.classify_probe({"gap": "G950", "commands": [N_PASS, F_TS]})
    assert k.kind == "missed-refusal" and k.pairs == [(".", ".")], k


def case_classify_false_refusal_needs_tsc_accepts():
    probe = {"gap": "G950", "commands": [N_E0204]}
    k = c.classify_probe(probe, "- **G950. Refused.** `tsc` binds the same type and accepts.")
    assert k.kind == "false-refusal", k
    k = c.classify_probe({**probe, "stamp": "Reproduced: `tsc --strict` accepts it."})
    assert k.kind == "false-refusal", k
    k = c.classify_probe(probe, "- **G950. Refused.** tsc refuses it too, and Glyph accepts the other form.")
    assert k.kind == "ambiguous" and "says tsc accepts" in k.why, k


def case_classify_query_probe_excluded():
    k = c.classify_probe({"gap": "G950", "commands": [QUERY]})
    assert k.kind == "other" and k.why == "runs query and no `check`", k
    emit = {"args": ["check", "--no-tsc", "."], "expect": {"exit": 1, "matches": ["^\\[E0300\\] Error"]}}
    assert c.classify_probe({"gap": "G950", "commands": [emit]}).kind == "other"


def case_classify_ambiguous_and_kind_field():
    mixed = {"gap": "G950", "commands": [N_PASS, F_TS, QUERY]}
    k = c.classify_probe(mixed)
    assert k.kind == "ambiguous" and k.why == "mixes `check` with query", k
    k = c.classify_probe({**mixed, "kind": "missed-refusal"})
    assert k.kind == "missed-refusal" and k.why == "declared by probe.json" and k.pairs == [(".", ".")], k
    assert c.classify_probe({**mixed, "kind": "other"}).kind == "other"
    k = c.classify_probe({**mixed, "kind": "maybe"})
    assert k.kind == "ambiguous" and "not one of" in k.why, k
    only_n = c.classify_probe({"gap": "G950", "commands": [N_PASS]})
    assert only_n.kind == "ambiguous" and "no full `check` step" in only_n.why, only_n


def case_probe_population():
    with tempfile.TemporaryDirectory() as tmp:
        root = pathlib.Path(tmp)
        probes = {
            "G950": {"gap": "G950", "commands": [N_PASS, F_TS]},
            "G960": {"gap": "G960", "commands": [
                {"args": ["check", "--no-tsc", "."], "cwd": "bad", "expect": {"exit": 1, "matches": ["^\\[E0300\\] Error"]}}]},
            "G961": {"gap": "G961", "commands": [N_PASS, F_TS, QUERY], "kind": "missed-refusal"},
            "G962": {"gap": "G962", "npm": {".": {"react": "18.3.1"}}, "commands": [N_PASS, F_TS]},
            "G963": {"gap": "G963", "commands": [QUERY]},
        }
        for name, data in probes.items():
            (root / name).mkdir()
            (root / name / "probe.json").write_text(json.dumps(data))
        excluded, ambiguous = [], []
        progs = c.probe_programs(excluded, ambiguous, root, entries={})
        got = {(p.id, p.expected, p.gap, p.probe_kind) for p in progs}
        assert got == {("probe G950", None, "G950", "missed-refusal"),
                       ("probe G961", None, "G961", "missed-refusal"),
                       ("probe G962", None, "G962", "missed-refusal")}, got
        assert next(p for p in progs if p.gap == "G962").npm == {".": {"react": "18.3.1"}}
        assert sorted(excluded) == [
            ("tests/gap-probes/G960", "not condition 3's subject: an emit check (E03xx)"),
            ("tests/gap-probes/G963", "not condition 3's subject: runs query and no `check`"),
        ], excluded
        assert ambiguous == []
        # An ambiguous probe with no `kind` stops the run before anything runs.
        (root / "G964").mkdir()
        (root / "G964" / "probe.json").write_text(json.dumps({"gap": "G964", "commands": [N_PASS, QUERY]}))
        ambiguous = []
        c.probe_programs([], ambiguous, root, entries={})
        assert ambiguous == [("tests/gap-probes/G964", "mixes `check` with query")], ambiguous
        saved = c.PROBES, c.corpus_programs, c.doc_programs
        try:
            c.PROBES = root
            c.corpus_programs = lambda excluded: []
            c.doc_programs = lambda require_fixtures=True: []
            try:
                c.population(None)
                raise AssertionError("population ran with an ambiguous probe")
            except c.RunError as e:
                assert "tests/gap-probes/G964: mixes `check` with query" in str(e), e
        finally:
            c.PROBES, c.corpus_programs, c.doc_programs = saved


class FakeNpm:
    """Stands in for npm: `install` writes a lockfile and the packages at the
    versions asked for (or at `drift` instead); `ci` installs from the
    lockfile only when `--offline` is passed and the set was prepared."""

    def __init__(self, drift=None):
        self.calls = []
        self.drift = drift or {}

    def __call__(self, cwd, args):
        self.calls.append((args[0], "--offline" in args))
        deps = json.loads((cwd / "package.json").read_text())["dependencies"]
        if args[0] == "install":
            (cwd / "package-lock.json").write_text(json.dumps({"lockfileVersion": 3, "packages": deps}))
        elif args[0] == "ci":
            if "--offline" not in args or not (cwd / "package-lock.json").exists():
                return 1, "ENOTCACHED"
            deps = json.loads((cwd / "package-lock.json").read_text())["packages"]
        for name, version in deps.items():
            d = cwd / "node_modules" / name
            d.mkdir(parents=True, exist_ok=True)
            (d / "package.json").write_text(json.dumps({"name": name, "version": self.drift.get(name, version)}))
        return 0, ""


def npm_prog(versions):
    def stage(scratch):
        d = scratch / "u"
        (d / "r18").mkdir(parents=True)
        (d / "r18" / "main.glyph").write_text("module main\n")
        return d / "r18", "."
    return c.Program("probe G990/r18", "probe", stage, None, gap="G990", probe_kind="missed-refusal",
                     npm={"r18": versions})


def case_npm_prepare_then_install_offline():
    prog = npm_prog({"react": "18.3.1", "@types/react": "18.3.32"})
    fake = FakeNpm()
    with tempfile.TemporaryDirectory() as tmp:
        cache, run = pathlib.Path(tmp) / "cache", pathlib.Path(tmp) / "run"
        lines = c.prepare_npm_cache(cache, [prog], fake)
        assert len(lines) == 1 and fake.calls == [("install", False)], (lines, fake.calls)
        key = c.npm_key(prog.npm["r18"])
        assert (cache / "sets" / key / "package-lock.json").exists()
        assert not (cache / "sets" / key / "node_modules").exists()
        modules = c.install_npm_sets(cache, [prog], run, fake)
        assert fake.calls[-1] == ("ci", True), fake.calls
        seen = []

        def runner(binary, cwd, target, no_tsc):
            nm = cwd / "node_modules"
            seen.append(nm.is_symlink() and (nm / "react" / "package.json").exists())
            return c.Raw(0, report(), "")
        v = c.evaluate_program("glyph", prog, CLASS_B, LEDGER, runner, modules)
        assert seen == [True, True, True, True] and v.duplicate_of is None, (seen, v)


def case_npm_refuses_what_it_cannot_pin():
    fake = FakeNpm()
    with tempfile.TemporaryDirectory() as tmp:
        cache = pathlib.Path(tmp)
        for bad in ({"react": "^18.3.1"}, {"react": "latest"}, {"react": "18"}):
            try:
                c.prepare_npm_cache(cache, [npm_prog(bad)], fake)
                raise AssertionError(f"prepared {bad}")
            except c.RunError as e:
                assert "cannot be pinned" in str(e) and "probe G990/r18 (r18)" in str(e), e
        assert fake.calls == []
        # An installed version other than the pinned one stops the prepare.
        try:
            c.prepare_npm_cache(cache, [npm_prog({"react": "18.3.1"})], FakeNpm(drift={"react": "18.3.2"}))
            raise AssertionError("accepted a drifted version")
        except c.RunError as e:
            assert "react@18.3.1 installed as 18.3.2" in str(e), e


def case_npm_run_needs_the_cache():
    prog = npm_prog({"react": "18.3.1"})
    with tempfile.TemporaryDirectory() as tmp:
        try:
            c.install_npm_sets(pathlib.Path(tmp) / "empty", [prog], pathlib.Path(tmp) / "run", FakeNpm())
            raise AssertionError("installed without a prepared cache")
        except c.RunError as e:
            assert "run --prepare-npm-cache first" in str(e), e
    try:
        c.run_all("glyph", [prog], [], CLASS_B, LEDGER, 1, None, FakeNpm())
        raise AssertionError("ran npm probes without --npm-cache")
    except c.RunError as e:
        assert "--npm-cache" in str(e), e


def case_class_b_list():
    ids = [e.id for e in CLASS_B.entries]
    assert len(ids) == len(set(ids)) and ids == sorted(ids)
    samples = {
        "b04": ("E0234", "method `push` of `Array<int>` is called by index"),
        "b06": ("E0211", "the spread into `<div>` carries `key`: its type `Row` has a `key` field."),
        "b10": ("E0211", "`ref` ...: `<section>` writes an `HTMLElement`; this ref holds an `HTMLInputElement`"),
        "b12": ("E0270", "`s` is a `Shape` and `Circle(1)` is a `Shape`; no value is both"),
        "b17": ("E0274", "the arm `[a]` can never match a value of type `string`, which is not an array"),
        "b18": ("E0235", "`u[\"nick\"]` may be absent (`nick` is declared `nick?: string`), and it initializes a `let`. A read"),
    }
    for eid, (code, msg) in samples.items():
        d = c.Diag("main.glyph", 1, 1, code, msg)
        hit = next((e.id for e in CLASS_B.entries if e.matches(d)), None)
        assert hit == eid, (eid, hit)
    d = c.Diag("main.glyph", 1, 1, "E0211", "the spread into `<Row>` carries `key`: its type")
    assert not any(e.matches(d) for e in CLASS_B.entries)
    d = c.Diag("main.glyph", 1, 1, "E0211", "`<a>` writes an `HTMLAnchorElement`; this ref holds an `HTMLInputElement`")
    assert not any(e.matches(d) for e in CLASS_B.entries)
    assert "G892" in CLASS_B.noted and "G731" in CLASS_B.noted


# ------------------------------------------------ corrections after the first run


def case_glyph_scratch_path_is_normalised():
    # G914: `glyph check` writes its own scratch directory, with a process id,
    # into tsc's file field and message. Two runs read alike once normalised.
    def raw(pid):
        f = (f"../../../../var/folders/0w/z5/T/glyph-check-scratch-{pid}-0/aliased/"
             ".glyph-runtime/internal/react.ts")
        m = f"Module '\"/var/folders/0w/z5/T/glyph-check-scratch-{pid}-0/ui\"' has no default export."
        return report(diag("TS2307", 33, "Cannot find module 'react'.", file=f),
                      diag("TS1192", 3, m), tsc="failed")
    a, b = raw(78928), raw(78956)
    ea, _ = c.parse_report(a, SCRATCH)
    eb, _ = c.parse_report(b, SCRATCH)
    assert ea == eb, (ea, eb)
    files = sorted(d.file for d in ea)
    assert "<glyph-check-scratch>/aliased/.glyph-runtime/internal/react.ts" in files, files
    msgs = [d.message for d in ea if d.code == "TS1192"]
    assert msgs == ["Module '\"<glyph-check-scratch>/ui\"' has no default export."], msgs
    assert c.first_difference(c.Raw(1, a, ""), c.Raw(1, b, ""), SCRATCH) is None
    # Only that pattern: other paths and near misses are left as they are.
    for keep in ("/var/folders/T/glyph-check-scratchy-1-0/a.ts", "/tmp/my-glyph-check-scratch-1-0/a.ts",
                 "/tmp/glyph-check-scratch-12/a.ts", "/tmp/glyph-check-scratch-1-0x/a.ts"):
        assert c.unscratch(keep) == keep, keep
    other = report(diag("TS2307", 1, "x", file="/tmp/elsewhere-78928-0/a.ts"))
    eo, _ = c.parse_report(other, SCRATCH)
    assert eo[0].file == "/tmp/elsewhere-78928-0/a.ts", eo
    assert c.first_difference(c.Raw(1, raw(1), ""), c.Raw(1, other, ""), SCRATCH) is not None


class FakeCorpus:
    def __init__(self, units):
        self._units = units
        self.ROOT = None

    def units(self):
        return self._units

    def stage(self, unit, scratch):
        return scratch, "."


def with_corpus(units, root):
    saved = c._import, c.ROOT
    fake = FakeCorpus(units)
    c._import = lambda name: fake if name == "measure_corpus" else None
    c.ROOT = root
    return saved


def case_exact_or_absent_fixtures_are_excluded_by_name():
    with tempfile.TemporaryDirectory() as tmp:
        root = pathlib.Path(tmp)
        units = [{"id": "tests/exact-or-absent/refactor-sites", "kind": "exact-or-absent",
                  "copy": "tests/exact-or-absent/refactor-sites", "src": "src"},
                 {"id": "tests/exact-or-absent/boundary", "kind": "exact-or-absent",
                  "copy": "tests/exact-or-absent/boundary", "src": "src"}]
        saved = with_corpus(units, root)
        try:
            excluded = []
            progs = c.corpus_programs(excluded)
        finally:
            c._import, c.ROOT = saved
    assert progs == [], progs
    assert excluded == [("tests/exact-or-absent/refactor-sites", "exact-or-absent fixture: no declared validity"),
                        ("tests/exact-or-absent/boundary", "exact-or-absent fixture: no declared validity")], excluded


def write_app(root, name, deps, lock_packages=None):
    d = root / "examples" / "apps" / name
    d.mkdir(parents=True)
    (d / "main.glyph").write_text("module main\n")
    (d / "package.json").write_text(json.dumps({"name": name, "glyph": {}, "dependencies": deps}))
    if lock_packages is not None:
        packages = {"": {"dependencies": deps}}
        packages.update({f"node_modules/{n}": {"version": v} for n, v in lock_packages.items()})
        (d / "package-lock.json").write_text(json.dumps({"lockfileVersion": 3, "packages": packages}))
    return d


class FakeLockNpm:
    """Stands in for npm on an app's lockfile: `ci` with the network fills the
    cache; `ci --offline` installs only what was cached."""

    def __init__(self):
        self.cached = set()
        self.calls = []

    def __call__(self, cwd, args):
        self.calls.append((args[0], "--offline" in args))
        lock = (cwd / "package-lock.json").read_text()
        if "--offline" in args and lock not in self.cached:
            return 1, "ENOTCACHED"
        self.cached.add(lock)
        for key, meta in json.loads(lock)["packages"].items():
            if not key:
                continue
            d = cwd / key
            d.mkdir(parents=True, exist_ok=True)
            (d / "package.json").write_text(json.dumps({"version": meta["version"]}))
        return 0, ""


def case_app_dependencies_come_from_its_lockfile():
    with tempfile.TemporaryDirectory() as tmp:
        root = pathlib.Path(tmp)
        none = write_app(root, "plain", {})
        assert c.app_lockset(none, "examples/apps/plain") is None
        good = write_app(root, "feeds", {"fast-xml-parser": "^5.12.1"}, {"fast-xml-parser": "5.12.1"})
        ls = c.app_lockset(good, "examples/apps/feeds")
        assert ls.pins == (("fast-xml-parser", "5.12.1"),), ls
        for name, deps, lock, said in (
                ("nolock", {"marked": "^16.4.0"}, None, "has no package-lock.json"),
                ("unpinned", {"marked": "^16.4.0", "gray-matter": "^4.0.3"}, {"marked": "16.4.0"},
                 "does not pin gray-matter (not in the lockfile)")):
            d = write_app(root, name, deps, lock)
            try:
                c.app_lockset(d, f"examples/apps/{name}")
                raise AssertionError(f"pinned {name}")
            except c.Unpinned as e:
                assert said in str(e), e
        # An app the lockfile cannot pin stops the run.
        units = [{"id": f"examples/apps/{n}", "kind": "app", "copy": f"examples/apps/{n}", "src": "."}
                 for n in ("feeds", "nolock", "plain")]
        saved = with_corpus(units, root)
        try:
            c.corpus_programs([])
            raise AssertionError("a run started with an unpinned app")
        except c.RunError as e:
            assert "examples/apps/nolock: declares marked" in str(e), e
        finally:
            c._import, c.ROOT = saved
        # Prepared with the network, installed offline, linked into the copy.
        def stage(scratch):
            d = scratch / "u"
            d.mkdir()
            os.symlink(root, d / "node_modules")  # an in-tree node_modules is replaced
            return d, "."
        prog = c.Program("app examples/apps/feeds", "app", stage, lockset=ls)
        fake = FakeLockNpm()
        cache, run = root / "cache", root / "run"
        try:
            c.install_npm_sets(cache, [prog], run / "a", fake)
            raise AssertionError("installed an app without a prepared cache")
        except c.RunError as e:
            assert "run --prepare-npm-cache first" in str(e), e
        lines = c.prepare_npm_cache(cache, [prog], fake)
        assert lines == [f"lock {ls.key} examples/apps/feeds"] and fake.calls == [("ci", False)], (lines, fake.calls)
        assert not (cache / "locks" / ls.key / "node_modules").exists()
        modules = c.install_npm_sets(cache, [prog], run / "b", fake)
        assert fake.calls[-1] == ("ci", True), fake.calls
        seen = []

        def runner(binary, cwd, target, no_tsc):
            nm = cwd / "node_modules"
            seen.append((nm / "fast-xml-parser" / "package.json").exists())
            return c.Raw(0, report(), "")
        v = c.evaluate_program("glyph", prog, CLASS_B, LEDGER, runner, modules)
        assert seen == [True] * 4 and v.agrees, (seen, v)
        try:
            c.run_all("glyph", [prog], [], CLASS_B, LEDGER, 1, None, fake)
            raise AssertionError("ran an app with npm dependencies without --npm-cache")
        except c.RunError as e:
            assert "--npm-cache" in str(e), e


def case_negative_with_a_warning_code_checks_the_warning():
    assert {"E0500", "E0405", "E0275", "E0217"} <= c.warning_codes(), c.warning_codes()
    assert "E0273" not in c.warning_codes() and "E0211" not in c.warning_codes()
    warned = report(diag("E0500", 6, "a comment has no canonical place", severity="warning"))
    v = judge(report(), warned, MATCH_SRC, expected="E0500")
    assert v.agrees and v.negative, v.problems
    v = judge(report(), report(), MATCH_SRC, expected="E0500")
    assert not v.agrees and v.problems == ["expected the warning E0500; N gives no warning; F accepts it"], v.problems
    other = report(diag("E0107", 2, "unused binding", severity="warning"), diag("E0204", 3, "mismatch"))
    v = judge(report(), other, MATCH_SRC, expected="E0275")
    assert v.problems[0].startswith("expected the warning E0275; N warns E0107 and refuses with E0204"), v.problems
    # An error code is still checked among the errors, never the warnings.
    v = judge(report(), report(diag("E0211", 3, "x", severity="warning")), MATCH_SRC, expected="E0211")
    assert not v.agrees, v.problems


def case_an_examples_file_is_staged_with_its_projects_types_as_the_ci_build_does():
    # Record 417 section 1: CI builds `examples/` as one tree, so a file in the
    # examples root's project gets that root's `.types/` (the React stub), and
    # a file inside an app with its own `package.json` gets the app's, or none.
    with tempfile.TemporaryDirectory() as tmp:
        ex = pathlib.Path(tmp) / "examples"
        (ex / ".types").mkdir(parents=True)
        (ex / ".types" / "stub.d.ts").write_text('declare module "react" {}\n')
        (ex / "corpus").mkdir()
        jsx = ex / "corpus" / "comp.glyph"
        jsx.write_text("module comp\n")
        app = ex / "apps" / "a"
        app.mkdir(parents=True)
        (app / "package.json").write_text('{ "name": "a", "glyph": {} }\n')
        inner = app / "main.glyph"
        inner.write_text("module main\n")
        (ex / "apps" / "b").mkdir()
        (ex / "apps" / "b" / "package.json").write_text('{ "name": "b" }\n')
        loose = ex / "apps" / "b" / "x.glyph"
        loose.write_text("module x\n")
        assert c.ci_examples_types(jsx, ex) == ex / ".types"
        assert c.ci_examples_types(inner, ex) is None
        # A package.json with no "glyph" key is not a project root.
        assert c.ci_examples_types(loose, ex) == ex / ".types"
        (app / ".types").mkdir()
        assert c.ci_examples_types(inner, ex) == app / ".types"
        scratch = pathlib.Path(tmp) / "s"
        scratch.mkdir()
        d, target = c._types_file_stage(jsx, ex / ".types")(scratch)
        assert target == "." and (d / "comp.glyph").is_file(), list(d.iterdir())
        assert (d / ".types" / "stub.d.ts").read_text().startswith("declare module"), list(d.iterdir())
    # The real tree: the corpus file the CI build checks against the stub.
    real = c.ROOT / "examples" / "corpus" / "generic_component.glyph"
    assert c.ci_examples_types(real) == c.ROOT / "examples" / ".types"


def main() -> int:
    cases = [v for k, v in sorted(globals().items()) if k.startswith("case_")]
    failed = 0
    for fn in cases:
        try:
            fn()
        except AssertionError as e:
            failed += 1
            print(f"FAIL {fn.__name__}: {e}")
    if failed:
        return 1
    print(f"check_no_tsc_agreement tests OK: {len(cases)} cases")
    return 0


if __name__ == "__main__":
    sys.exit(main())
