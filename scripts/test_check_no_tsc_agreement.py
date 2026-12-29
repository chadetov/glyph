#!/usr/bin/env python3
"""Tests for check_no_tsc_agreement.py on synthetic pairs of reports.

No compiler runs here: each case is two canned `glyph check --json` reports
(full and `--no-tsc`) and the program source they are about.

    python3 scripts/test_check_no_tsc_agreement.py
"""
import json
import pathlib
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import check_no_tsc_agreement as c  # noqa: E402

CLASS_B = c.load_class_b()
SCRATCH = ["/tmp/agree-x/u"]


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
    return c.Mode(errors, tsc=meta["tsc"])


def judge(full, notsc, src, expected=None):
    return c.judge("p", mode(full), mode(notsc), {"main.glyph": src}, CLASS_B, expected)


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


def case_covered_same_line():
    # A tsc error in F, and a Glyph error on the same line in N. F has no
    # Glyph error because full check stops before tsc on one, so the Glyph
    # error in N is unexplained unless it is in F; here F holds both.
    g = diag("E0204", 11, "type mismatch: expected `string`, found `int`", col=3)
    t = diag("TS2322", 11, "Type 'number' is not assignable to type 'string'.", col=7)
    v = judge(report(g, t), report(g), OPAQUE_SRC)
    assert v.agrees, v.problems


def case_s1_pairing():
    g = diag("E0274", 6, "the arm `1` can never match a value of type `Mode`", col=5)
    t = diag("TS2678", 4, "Type '1' is not comparable to type 'Mode'.", col=10)
    v = judge(report(g, t), report(g), MATCH_SRC)
    assert v.agrees, v.problems
    wrong = diag("TS2678", 4, "Type '2' is not comparable to type 'Mode'.", col=10)
    v = judge(report(g, wrong), report(g), MATCH_SRC)
    assert not v.agrees and "uncovered [F] TS2678" in v.problems[0], v.problems


def case_s1_bool_and_tag():
    src = "\n".join(["module main", "pub fn f(b: bool) -> int {", "  return match b {",
                     "    1 => 0,", "    else => 1,", "  }", "}"])
    g = diag("E0274", 4, "the arm `1` can never match a value of type `bool`")
    t = diag("TS2678", 3, "Type 'number' is not comparable to type 'boolean'.")
    assert judge(report(g, t), report(g), src).agrees
    g2 = diag("E0274", 4, "the arm `Circle(k)` can never match a value of type `Box`, which is not a tagged union")
    t2 = diag("TS2339", 3, "Property 'tag' does not exist on type 'Box'.")
    assert judge(report(g2, t2), report(g2), src).agrees


def case_uncovered_tsc():
    t = diag("TS2322", 11, "Type 'number' is not assignable to type 'string'.")
    v = judge(report(t, tsc="failed"), report(), OPAQUE_SRC)
    assert not v.agrees
    assert v.problems == ["uncovered [F] TS2322 main.glyph:11:1 Type 'number' is not assignable to type 'string'."], v.problems


def case_opaque():
    t = diag("TS2345", 10, "Argument of type 'any[]' is not assignable to parameter of type 'Other'.")
    v = judge(report(t, tsc="failed"), report(), OPAQUE_SRC)
    assert v.agrees, v.problems
    assert len(v.allowed) == 1 and "opaque: `loose_arr` is typed `LooseArr`" in v.allowed[0] and "G901" in v.allowed[0], v.allowed
    seed = "\n".join(["module main", "const SEED: string = \"x\"", "type Seed = typeof SEED",
                      "fn s() -> Seed { return SEED }", "fn take(m: \"a\" | \"c\") -> void { }",
                      "pub fn main() -> void {", "  take(s())", "}"])
    t2 = diag("TS2345", 7, "Argument of type 'string' is not assignable to parameter of type '\"a\" | \"c\"'.")
    v = c.judge("p", mode(report(t2, tsc="failed")), mode(report()), {"main.glyph": seed}, CLASS_B)
    assert v.agrees and "D32" in v.allowed[0], v.allowed
    # extern_ts("any") is read by Glyph, so it is not opaque.
    plain = OPAQUE_SRC.replace('extern_ts("any[]")', 'extern_ts("any")')
    v = judge(report(t, tsc="failed"), report(), plain)
    assert not v.agrees, v.allowed


def case_glyph_only_listed():
    # An error only N makes, matching class (b) b15 (G731).
    g = diag("E0210", 5, "type `Shape` has no field `tag`: a tagged union has no members")
    v = judge(report(), report(g), MATCH_SRC)
    assert v.agrees, v.problems
    assert "class (b) b15 (G731" in v.allowed[0], v.allowed


def case_glyph_only_unlisted():
    g = diag("E0204", 5, "type mismatch: expected `string`, found `int`")
    v = judge(report(), report(g), MATCH_SRC)
    assert not v.agrees
    assert v.problems == ["unexplained [N] E0204 main.glyph:5:1 type mismatch: expected `string`, found `int`"], v.problems


def case_note_matcher():
    g = diag("E0204", 5, "type mismatch: expected `int`, found `2.5`",
             note="`2.5` is not a whole number, and an `int` holds only whole numbers (D31)")
    v = judge(report(), report(g), MATCH_SRC)
    assert v.agrees and "b24 (G752" in v.allowed[0], v.allowed


def case_negative():
    refused = diag("E0211", 3, "argument type mismatch: expected `Mode`, found `string`")
    assert judge(report(refused), report(refused), MATCH_SRC, expected="E0211").agrees
    # Refused only by tsc: a finding.
    t = diag("TS2345", 3, "Argument of type 'string' is not assignable to parameter of type 'Mode'.")
    v = judge(report(t, tsc="failed"), report(), MATCH_SRC, expected="TS2345")
    assert not v.agrees and v.negative
    assert v.problems == ["expected TS2345; N accepts it; refused only by tsc in F (TS2345)"], v.problems
    # Refused in N with another code.
    v = judge(report(refused), report(refused), MATCH_SRC, expected="E0204")
    assert not v.agrees and "N refuses with E0211" in v.problems[0], v.problems


def case_warnings_ignored():
    w = diag("E0275", 5, "an arm that can never run", severity="warning")
    v = judge(report(w), report(), MATCH_SRC)
    assert v.agrees and not v.allowed, (v.problems, v.allowed)
    v = judge(report(), report(w), MATCH_SRC)
    assert v.agrees and not v.allowed


def case_identical_glyph_errors_agree():
    g = diag("E0200", 4, "non-exhaustive match on `Shape`: missing variants `Square`")
    assert judge(report(g), report(g), MATCH_SRC).agrees
    v = judge(report(g, g), report(g), MATCH_SRC)
    assert not v.agrees and v.problems[0].startswith("uncovered [F] E0200"), v.problems


def case_example_failures():
    f = {"code": "E0402", "kind": "example", "entity": "main::f", "nth": 1,
         "detail": "expected 1, got 2", "message": "main::f example 1: expected 1, got 2"}
    assert judge(report(failures=[f]), report(failures=[f]), MATCH_SRC).agrees
    v = judge(report(), report(failures=[f]), MATCH_SRC)
    assert not v.agrees and "unexplained [N] E0402" in v.problems[0], v.problems


def case_unreadable():
    v = c.judge("p", c.Mode([], unreadable="exit 2: boom"), mode(report()), {}, CLASS_B)
    assert not v.agrees and v.problems == ["[F] no report: exit 2: boom"]


def case_paths_normalised():
    d = diag("TS2322", 2, "Type 'x' in /tmp/agree-x/u/src/main.glyph", file="/tmp/agree-x/u/src/main.glyph")
    errors, _ = c.parse_report(report(d), SCRATCH)
    assert errors[0].file == "src/main.glyph" and "<unit>/src/main.glyph" in errors[0].message, errors


def case_render_deterministic():
    ok = c.Verdict("b", True)
    bad = c.Verdict("a", False, ["unexplained [N] E0204 main.glyph:5:1 x"])
    neg = c.Verdict("c", False, ["expected E0211; N accepts it; F accepts it"], negative=True)
    allowed = c.Verdict("d", True, [], ["[F] TS2345 main.glyph:1:1 m -- opaque: x (D29; G901)"])
    one = c.render([ok, bad, neg, allowed], {"doc": 2, "app": 2}, "glyph 0")
    two = c.render([allowed, neg, bad, ok], {"app": 2, "doc": 2}, "glyph 0")
    assert one == two
    assert one.splitlines()[0] == "DISAGREE a: unexplained [N] E0204 main.glyph:5:1 x"
    assert one.splitlines()[1].startswith("NEGATIVE c:")
    assert one.rstrip().endswith("condition 3: FAIL")
    assert c.render([ok], {"app": 1}, "glyph 0").rstrip().endswith("condition 3: PASS")


def case_class_b_list():
    ids = [e.id for e in CLASS_B]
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
        hit = next((e.id for e in CLASS_B if e.matches(d)), None)
        assert hit == eid, (eid, hit)
    # A component spread is refused by tsc too, so b06 does not take it.
    d = c.Diag("main.glyph", 1, 1, "E0211", "the spread into `<Row>` carries `key`: its type")
    assert not any(e.matches(d) for e in CLASS_B)
    # `<a>` writes an HTMLAnchorElement: tsc refuses that ref as well.
    d = c.Diag("main.glyph", 1, 1, "E0211", "`<a>` writes an `HTMLAnchorElement`; this ref holds an `HTMLInputElement`")
    assert not any(e.matches(d) for e in CLASS_B)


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
