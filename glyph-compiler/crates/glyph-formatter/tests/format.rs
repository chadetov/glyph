//! Formatter correctness against the real example + corpus programs.
//!
//! Two properties per file:
//! - **Stable:** the formatted output re-parses, and formatting it again is a
//!   fixed point (idempotent).
//! - **Semantics-preserving:** the emitter (which is span-insensitive) produces
//!   identical TypeScript from the original and the formatted source — so the
//!   reformat changed layout, not meaning.
//!
//! Plus focused unit checks on the layout rules.

use std::fs;
use std::path::{Path, PathBuf};

use glyph_formatter::format_module;

#[path = "common/ast_shape.rs"]
mod ast_shape;

fn examples_dir() -> PathBuf {
    [env!("CARGO_MANIFEST_DIR"), "..", "..", "..", "examples"]
        .iter()
        .collect()
}

fn glyph_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap_or_else(|e| panic!("read_dir {dir:?}: {e}")) {
        let path = entry.unwrap().path();
        if path.is_dir() {
            glyph_files(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("glyph") {
            out.push(path);
        }
    }
}

/// Parse → resolve → assign-types → emit, tolerating resolve/type errors (the
/// emitter consults types only where known). `None` if parse or emit fails.
fn emit_ts(src: &str) -> Option<String> {
    let m = glyph_parser::parse(src).ok()?;
    let syms = glyph_resolver::collect_module_symbols(&m).ok()?;
    let prelude = glyph_resolver::build_prelude();
    let (resolved, _re) = glyph_resolver::resolve_module(&m, syms, &prelude);
    let (tm, _te) = glyph_typechecker::assign_types(&m, &resolved, &prelude);
    glyph_emit::emit_module(&m, &resolved, &tm, &prelude, glyph_emit::EmitContext::single()).ok()
}

/// Parse → resolve → assign-types, returning the type-error codes. `None` if the
/// source does not parse. This is the "does it still build" oracle: G60 was a
/// formatter bug that left the emitted shape *parseable* but not *checkable*
/// (`X => ({})` reprinted as `X => {}` is an empty block, E0223), so emit
/// equality alone is not the whole property.
fn type_error_codes(src: &str) -> Option<Vec<String>> {
    let m = glyph_parser::parse(src).ok()?;
    let syms = glyph_resolver::collect_module_symbols(&m).ok()?;
    let prelude = glyph_resolver::build_prelude();
    let (resolved, _re) = glyph_resolver::resolve_module(&m, syms, &prelude);
    let (_tm, te) = glyph_typechecker::assign_types(&m, &resolved, &prelude);
    let mut codes: Vec<String> = te.iter().map(|e| e.code().to_string()).collect();
    codes.sort();
    Some(codes)
}

fn fmt(src: &str) -> String {
    let (m, comments) = glyph_parser::parse_with_comments(src);
    format_module(&m.expect("parse"), &comments, src)
        .unwrap_or_else(|r| panic!("glyph fmt refused it: {r}\n--- source ---\n{src}"))
}

/// The comments the parser consumed, which is the list `glyph fmt` hands the
/// formatter. A source that does not parse has none to give.
fn comments(src: &str) -> Vec<glyph_lexer::Comment> {
    glyph_parser::parse_with_comments(src).1
}

#[test]
fn examples_format_is_stable_and_semantics_preserving() {
    let mut files = Vec::new();
    glyph_files(&examples_dir(), &mut files);
    files.sort();
    assert!(!files.is_empty(), "no example .glyph files found");

    let mut oracle_ran = 0;
    for f in &files {
        let label = f.strip_prefix(examples_dir()).unwrap_or(f).display();
        let src = fs::read_to_string(f).unwrap();

        // Stable: format → reparse → format is a fixed point.
        let m = glyph_parser::parse(&src).unwrap_or_else(|e| panic!("{label}: parse: {e:?}"));
        let once = format_module(&m, &comments(&src), &src).unwrap_or_else(|r| panic!("glyph fmt refused it: {r}"));
        let m2 = glyph_parser::parse(&once).unwrap_or_else(|e| {
            panic!("{label}: formatted output did not re-parse: {e:?}\n--- output ---\n{once}")
        });
        let twice = format_module(&m2, &comments(&once), &once).unwrap_or_else(|r| panic!("glyph fmt refused it: {r}"));
        assert_eq!(once, twice, "{label}: formatting is not idempotent");

        // Comments are preserved: every comment's text survives.
        for c in comments(&src) {
            assert!(
                once.contains(&c.text),
                "{label}: dropped comment {:?}\n--- output ---\n{once}",
                c.text
            );
        }

        // Still builds: a file that type-checks clean must type-check clean after
        // formatting. G60 slipped past every other property here — `X => ({})`
        // reprinted as `X => {}` re-parses fine and is a different program, and a
        // formatter that turns a building program into E0223 is the one bug a
        // formatter must never have.
        let before_codes = type_error_codes(&src)
            .unwrap_or_else(|| panic!("{label}: source did not parse"));
        let after_codes = type_error_codes(&once)
            .unwrap_or_else(|| panic!("{label}: formatted source did not parse"));
        assert_eq!(
            before_codes, after_codes,
            "{label}: formatting changed the type errors\n--- output ---\n{once}"
        );

        // Semantics-preserving via the emit oracle.
        if let Some(before) = emit_ts(&src) {
            let after = emit_ts(&once)
                .unwrap_or_else(|| panic!("{label}: formatted source failed to emit"));
            assert_eq!(before, after, "{label}: formatting changed the emitted TypeScript");
            oracle_ran += 1;
        }
    }
    assert!(
        oracle_ran >= 4,
        "expected the emit oracle to run on at least the four hard-case examples, ran on {oracle_ran}"
    );
}

#[test]
fn a_two_element_list_is_width_checked_like_any_other() {
    // G54/G29: the old rule exempted lists of one or two elements from the width
    // and intrinsic-newline tests outright, so a two-argument call carrying a
    // multi-line lambda printed as one very long "inline" line. Both halves of
    // the test now run at every element count.
    let src = "module x\nfn f(xs: Array<int>) -> Array<int> {\n  return array.map(xs, fn(v) {\n    let doubled = v * 2\n    return doubled\n  })\n}\n";
    let out = fmt(src);
    assert!(
        out.contains("array.map(\n"),
        "a two-argument call with a multi-line lambda must break:\n{out}"
    );
    assert_eq!(fmt(&out), out, "not idempotent:\n{out}");

    // A short two-argument call still stays inline — the change is a width rule,
    // not a blanket explosion.
    let short = fmt("module x\nfn f() -> int {\n  return add(1, 2)\n}\n");
    assert!(short.contains("return add(1, 2)"), "{short}");

    // And a two-argument call that is merely long breaks too.
    let wide = fmt(
        "module x\nfn f() -> int {\n  return combine(alpha_beta_gamma_delta_epsilon_zeta_value, eta_theta_iota_kappa_lambda_mu_nu_xi_value)\n}\n",
    );
    assert!(wide.contains("combine(\n"), "a 100+ column two-argument call must break:\n{wide}");
    assert_eq!(fmt(&wide), wide, "not idempotent:\n{wide}");
}

#[test]
fn a_nested_list_is_measured_from_its_real_column() {
    // The inline candidate is rendered into a detached buffer. Before `col_base`
    // the detached buffer started at column zero, so a list nested inside a
    // candidate measured its own width from zero and stayed inline however far
    // right it actually sat.
    let src = "module x\nfn f() -> int {\n  return outer(inner(aaaaaaaaaaaaaaaa, bbbbbbbbbbbbbbbb, cccccccccccccccc, dddddddddddddddd))\n}\n";
    let out = fmt(src);
    for line in out.lines() {
        assert!(
            line.chars().count() <= 100,
            "nested list measured from the wrong column:\n{out}"
        );
    }
    assert_eq!(fmt(&out), out, "not idempotent:\n{out}");
}

#[test]
fn repeated_annotations_of_one_kind_keep_source_order() {
    // G54: D27 fixes the order of annotation *kinds*, not of repeated
    // annotations of one kind. A tiebreaker on argument text sorted `@example
    // f(12)` above `@example f(7)`, silently reordering documentation the author
    // wrote in a deliberate order.
    let src = "module x\n@pure\n@example pad(7) == \"07\"\n@example pad(12) == \"12\"\npub fn pad(n: int) -> string {\n  return \"x\"\n}\n";
    let out = fmt(src);
    let seven = out.find("pad(7)").expect("first example kept");
    let twelve = out.find("pad(12)").expect("second example kept");
    assert!(seven < twelve, "source order of repeated @example lost:\n{out}");
    // Kinds still sort: `@example` precedes `@pure`.
    assert!(
        out.find("@example").unwrap() < out.find("@pure").unwrap(),
        "annotation kinds must still sort (D27):\n{out}"
    );
    assert_eq!(fmt(&out), out, "annotation order is not idempotent:\n{out}");
}

#[test]
fn a_one_statement_match_arm_body_stays_on_one_line() {
    // G29: the parser wraps a bare `break`/`return`/`mut` arm body in a
    // synthetic one-statement block, and the printer exploded every one of them
    // to three lines.
    let src = "module x\nfn f(xs: Array<int>) -> int {\n  loop {\n    match true {\n      true => break,\n      false => return 1,\n    }\n  }\n  return 0\n}\n";
    let out = fmt(src);
    assert!(out.contains("true => { break },"), "one-line arm body:\n{out}");
    assert!(out.contains("false => { return 1 },"), "one-line arm body:\n{out}");
    assert_eq!(fmt(&out), out, "arm-body layout is not idempotent:\n{out}");
    assert_eq!(
        emit_ts(src),
        emit_ts(&out),
        "arm-body layout changed the emitted TypeScript"
    );

    // A genuinely multi-statement arm body still uses the block form.
    let multi = fmt("module x\nfn f() -> int {\n  match true {\n    else => {\n      let a = 1\n      return a\n    },\n  }\n}\n");
    assert!(multi.contains("else => {\n      let a = 1"), "{multi}");
}

#[test]
fn an_empty_object_match_arm_body_keeps_its_parentheses() {
    // G60: `X => ({})` is an empty *object literal* arm body. The parser
    // disambiguates a leading `{` in arm position by requiring `key :` or `...`
    // right after it, which `{}` has neither of — so reprinting the arm as
    // `X => {}` turned it into an empty block and the program stopped building
    // (E0223). A formatter that breaks a building program is the worst kind of
    // formatter bug.
    let src = "module x\ntype Opts = { }\nfn f(flag: bool) -> Opts {\n  return match flag {\n    true => ({}),\n    false => ({}),\n  }\n}\n";
    let out = fmt(src);
    assert!(out.contains("true => ({})"), "empty object arm body kept its parens:\n{out}");
    assert!(!out.contains("true => {}"), "arm body became an empty block:\n{out}");
    assert_eq!(fmt(&out), out, "parenthesized arm body is not idempotent:\n{out}");
    assert_eq!(
        emit_ts(src),
        emit_ts(&out),
        "the reprinted arm changed the emitted TypeScript"
    );
    // The parens are added only where the grammar needs them: a non-empty object
    // arm body satisfies the parser's lookahead and stays bare.
    let nonempty = fmt("module x\nfn f(flag: bool) -> unknown {\n  return match flag {\n    else => { a: 1 },\n  }\n}\n");
    assert!(nonempty.contains("else => { a: 1 }"), "{nonempty}");
    assert!(!nonempty.contains("({ a: 1 })"), "no gratuitous parens:\n{nonempty}");
    // The ambiguity is about the leftmost printed token, not the top node: an
    // empty object under a member access prints bare too, so `({}).a` reprinted
    // as `{}.a` and the file stopped parsing (E0002). The predicate walks the
    // left spine.
    let spine = "module x\nfn f(flag: bool) -> unknown {\n  return match flag {\n    else => ({}).a,\n  }\n}\n";
    let spine_out = fmt(spine);
    assert!(
        spine_out.contains("else => ({}.a)") || spine_out.contains("else => (({}).a)"),
        "member on an empty object arm body stayed parenthesized:\n{spine_out}"
    );
    assert_eq!(fmt(&spine_out), spine_out, "left-spine arm body is not idempotent:\n{spine_out}");
    assert_eq!(
        emit_ts(spine),
        emit_ts(&spine_out),
        "the reprinted left-spine arm changed the emitted TypeScript"
    );
}

#[test]
fn an_empty_object_arm_body_holding_a_comment_still_reparses() {
    // Same shape, comment variant: the empty-list branch prints the multi-line
    // form to hold the comment, which is just as ambiguous in arm position.
    let src = "module x\nfn f(flag: bool) -> unknown {\n  return match flag {\n    else => ({\n      // no options yet\n    }),\n  }\n}\n";
    let out = fmt(src);
    assert!(out.contains("// no options yet"), "comment kept:\n{out}");
    assert!(out.contains("else => ({"), "parens kept around the commented object:\n{out}");
    assert_eq!(fmt(&out), out, "not idempotent:\n{out}");
    assert_eq!(emit_ts(src), emit_ts(&out), "emitted TypeScript changed");
}

#[test]
fn where_refinement_round_trips() {
    // D39: the `where <predicate>` refinement must survive formatting (it was
    // silently dropped in a first cut). Preserved on the same line, idempotent.
    let src = "module x\npub type Amount = int where value >= 0\n";
    let out = fmt(src);
    assert!(
        out.contains("type Amount = int where value >= 0"),
        "where clause preserved:\n{out}"
    );
    assert_eq!(fmt(&out), out, "where format is not stable");
}

#[test]
fn async_closure_round_trips() {
    // F11: an `async fn(x) { ... }` closure must keep its `async` prefix through
    // formatting (dropping it would change the emitted TypeScript).
    let src = "module x\npub fn run() -> void {\n  let f = async fn(n: number) -> number {\n    n\n  }\n}\n";
    let out = fmt(src);
    assert!(out.contains("async fn(n: number)"), "async prefix preserved:\n{out}");
    assert_eq!(fmt(&out), out, "async closure format is not stable");
}

/// Record 130: the formatter prints a lambda parameter as written. A written
/// `: unknown` survives byte for byte; it used to be read as "omitted" and
/// deleted, after which the emitter dropped it and `tsc` inferred `number`
/// for a parameter the program had declared `unknown`. An omitted annotation
/// stays omitted.
#[test]
fn lambda_parameter_annotation_is_printed_as_written() {
    let written = "module m\n\nimport std/array\n\npub fn f(xs: Array<number>) -> Array<number> {\n  return array.map(xs, fn(p: unknown) -> number { return p + 1 })\n}\n";
    assert_eq!(fmt(written), written, "a written `: unknown` must survive fmt");
    let omitted = "module m\n\nimport std/array\n\npub fn f(xs: Array<number>) -> Array<number> {\n  return array.map(xs, fn(p) -> number { return p + 1 })\n}\n";
    assert_eq!(fmt(omitted), omitted, "an omitted annotation must stay omitted");
}

#[test]
fn jsx_fragment_round_trips() {
    let src = "module x\ncomponent P(props: { name: string }) -> Component {\n  return <>\n    <h1>{props.name}</h1>\n    <p>{props.name}</p>\n  </>\n}\n";
    let out = fmt(src);
    assert!(out.contains("return <>"), "opening fragment preserved:\n{out}");
    assert!(out.contains("</>"), "closing fragment preserved:\n{out}");
    // Idempotent: format is a fixed point.
    assert_eq!(fmt(&out), out, "fragment format is not stable");
}

#[test]
fn extern_ts_expression_round_trips() {
    let src = "module x\nfn f() -> unknown {\n  return extern_ts(\"Date.now()\")\n}\n";
    let out = fmt(src);
    assert!(out.contains("extern_ts(\"Date.now()\")"), "expr escape preserved:\n{out}");
    assert_eq!(fmt(&out), out, "extern_ts expr format is not stable");
}

#[test]
fn string_literal_union_round_trips() {
    let src = "module x\ntype Tier = \"free\" | \"pro\"\n";
    let out = fmt(src);
    assert!(out.contains("\"free\" | \"pro\""), "literal union preserved:\n{out}");
    assert_eq!(fmt(&out), out, "string-literal-union format is not stable");
}

#[test]
fn value_derived_typeof_round_trips() {
    let src = "module x\nimport zod { z }\ntype User = z.infer<typeof user_schema>\n";
    let out = fmt(src);
    assert!(out.contains("z.infer<typeof user_schema>"), "typeof query preserved:\n{out}");
    assert_eq!(fmt(&out), out, "typeof format is not stable");
}

#[test]
fn extern_ts_type_round_trips() {
    let src = "module x\ntype User = extern_ts(\"z.infer<typeof user_schema>\")\n";
    let out = fmt(src);
    assert!(
        out.contains("extern_ts(\"z.infer<typeof user_schema>\")"),
        "escape hatch preserved:\n{out}"
    );
    assert_eq!(fmt(&out), out, "extern_ts format is not stable");
}

#[test]
fn jsx_prop_spread_round_trips() {
    let src = "module x\ncomponent F() -> Component {\n  return <input {...register(\"email\")} class=\"f\" />\n}\n";
    let out = fmt(src);
    assert!(out.contains("{...register(\"email\")}"), "prop spread preserved:\n{out}");
    assert_eq!(fmt(&out), out, "prop-spread format is not stable");
}

#[test]
fn member_expression_jsx_name_round_trips() {
    let src = "module x\ncomponent T(props: { v: string }) -> Component {\n  return <Ctx.Provider value={props.v}>\n    <span>{props.v}</span>\n  </Ctx.Provider>\n}\n";
    let out = fmt(src);
    assert!(out.contains("<Ctx.Provider value={props.v}>"), "dotted name preserved:\n{out}");
    assert!(out.contains("</Ctx.Provider>"), "dotted close preserved:\n{out}");
    assert_eq!(fmt(&out), out, "member-JSX format is not stable");
}

#[test]
fn binary_precedence_uses_minimal_parens() {
    let plain = fmt("module x\nfn f() -> number {\n  return 1 + 2 * 3\n}\n");
    assert!(plain.contains("1 + 2 * 3"), "{plain}");
    let grouped = fmt("module x\nfn f() -> number {\n  return (1 + 2) * 3\n}\n");
    assert!(grouped.contains("(1 + 2) * 3"), "{grouped}");
    // Left-associative: a right-side same-precedence child is parenthesized.
    let right = fmt("module x\nfn f() -> number {\n  return 1 - (2 - 3)\n}\n");
    assert!(right.contains("1 - (2 - 3)"), "{right}");
}

#[test]
fn record_layout_is_width_aware() {
    // F6: a small record stays inline even past two fields when it fits the print
    // width; a record whose inline form exceeds the width goes one-per-line with a
    // trailing comma. Both layouts are idempotent.
    let small = fmt("module x\ntype P = { a: number, b: number, c: number }\n");
    assert!(
        small.contains("{ a: number, b: number, c: number }"),
        "a short three-field record stays inline:\n{small}"
    );
    assert_eq!(fmt(&small), small, "small record layout is not idempotent");

    let wide = fmt(
        "module x\ntype Big = { alpha: number, bravo: number, charlie: number, delta: number, echo: number, foxtrot: number }\n",
    );
    assert!(wide.contains("alpha: number,\n"), "a wide record is one-per-line:\n{wide}");
    assert!(wide.contains("foxtrot: number,\n}"), "wide record keeps a trailing comma:\n{wide}");
    assert_eq!(fmt(&wide), wide, "wide record layout is not idempotent");
}

#[test]
fn union_renders_in_multiline_bar_form() {
    let u = fmt("module x\ntype Feed = Loading | Loaded | Failed\n");
    assert!(u.contains("type Feed =\n  | Loading\n  | Loaded\n  | Failed\n"), "{u}");
}

#[test]
fn string_escapes_are_preserved_not_corrupted() {
    // G11: a no-op format must not rewrite string contents. A single-line
    // literal with `\n`/`\t` escapes stays single-line and keeps its escapes
    // (it must not be split into raw control bytes).
    let src = "module x\nfn f() -> string {\n  return \"a\\tb\\nc\"\n}\n";
    let once = fmt(src);
    assert!(
        once.contains("\"a\\tb\\nc\""),
        "escapes must round-trip verbatim; got:\n{once}"
    );
    assert!(
        !once.contains("a\tb"),
        "must not emit a raw TAB into the source; got:\n{once:?}"
    );
    assert_eq!(fmt(&once), once, "string formatting is not idempotent");
}

#[test]
fn multiline_d12_string_is_kept_verbatim() {
    // A D12 multi-line string (raw newlines in source) must survive verbatim,
    // not collapse onto one line.
    let src = "module x\nfn f() -> string {\n  return \"line1\nline2\"\n}\n";
    let once = fmt(src);
    assert!(
        once.contains("\"line1\nline2\""),
        "multi-line string must stay multi-line; got:\n{once:?}"
    );
    assert_eq!(fmt(&once), once, "multi-line string formatting is not idempotent");
}

#[test]
fn multiline_string_that_interpolates_is_kept_verbatim() {
    // G62: the interpolating path rebuilt the literal through `escape_string`,
    // which turns a raw newline into `\n` and collapsed the whole D12 string
    // onto one line. That changes what the program prints, so the formatter is
    // not allowed to do it.
    let src = "module x\nfn f(name: string) -> string {\n  return \"line1\n${name}\nline3\"\n}\n";
    let once = fmt(src);
    assert!(
        once.contains("\"line1\n${name}\nline3\""),
        "interpolating multi-line string must stay multi-line; got:\n{once:?}"
    );
    assert!(
        !once.contains("\\n"),
        "no raw newline may be re-escaped; got:\n{once:?}"
    );
    assert_eq!(fmt(&once), once, "not idempotent:\n{once:?}");
}

#[test]
fn single_line_template_still_normalizes_its_interpolation() {
    // The verbatim path is gated on a raw newline, so a single-line template
    // keeps the spacing normalization the formatter has always done inside
    // `${...}`.
    let src = "module x\nfn f(a: number, b: number) -> string {\n  return \"sum ${ a+b }\"\n}\n";
    let once = fmt(src);
    assert!(once.contains("\"sum ${a + b}\""), "{once:?}");
    assert_eq!(fmt(&once), once, "not idempotent:\n{once:?}");
}

#[test]
fn a_single_line_triple_quoted_template_keeps_its_spelling() {
    // G441: a `"..."` string refuses a backslash inside `${}`, and it cannot
    // nest a string literal there. A single-line `"""` template may hold
    // both, so reprinting it in the `"..."` spelling (as the formatter did
    // before 0.1.169) wrote `"x${f(\"a\\tb\")}"`, which no longer parses. It
    // keeps `"""`, its raw text stays raw, and its interiors still normalize.
    let src = "module x\nfn f(s: string) -> string {\n  return s\n}\nfn g(n: number) -> string {\n  let a = \"\"\"x\\n${f(\"a\\tb\")} \"q\" ${ n+1 }\"\"\"\n  return a\n}\n";
    let once = fmt(src);
    assert!(
        once.contains("\"\"\"x\\n${f(\"a\\tb\")} \"q\" ${n + 1}\"\"\""),
        "{once}"
    );
    assert!(glyph_parser::parse(&once).is_ok(), "{once}");
    assert_eq!(fmt(&once), once, "not idempotent:\n{once}");
    assert_eq!(emit_ts(&once), emit_ts(src), "the meaning is unchanged");
}

#[test]
fn format_is_idempotent_on_a_reformatted_snippet() {
    // A deliberately badly-spaced source normalizes, then is stable.
    let src = "module x\nfn   f(a:number,b:number,c:number)->number{return a+b+c}\n";
    let once = fmt(src);
    let twice = fmt(&once);
    assert_eq!(once, twice, "not idempotent:\n{once}");
    assert!(
        glyph_parser::parse(&once).is_ok(),
        "normalized output must parse:\n{once}"
    );
}

#[test]
fn pub_interface_and_defer_round_trip() {
    // 0.1.16 constructs must survive the formatter unchanged: dropping `pub`
    // would change what the module exports, and dropping `defer` would drop the
    // cleanup (the class of bug the 0.1.10 bound-drop regression was).
    let src = "module x\n\
        pub interface Named {\n  fn name() -> string\n  id: number\n}\n\n\
        pub fn label<T: Named>(x: T) -> string {\n  return x.name()\n}\n\n\
        fn read() -> string {\n  defer close()\n  return \"r\"\n}\n\n\
        fn close() -> void {\n  return void\n}\n";
    let once = fmt(src);
    assert!(once.contains("pub interface Named {"), "{once}");
    assert!(once.contains("fn name() -> string"), "{once}");
    assert!(once.contains("id: number"), "{once}");
    assert!(once.contains("pub fn label<T: Named>(x: T) -> string"), "{once}");
    assert!(once.contains("defer close()"), "{once}");
    // A private fn keeps no `pub`.
    assert!(once.contains("\nfn read() -> string"), "{once}");
    assert_eq!(fmt(&once), once, "not idempotent:\n{once}");
}

/// Assert that `needle` appears in `out` — used for interior-comment tests,
/// where the needle always carries the comment *and* the line that follows it,
/// so a comment merely surviving somewhere in the file is not enough to pass.
fn assert_neighbors(out: &str, needle: &str, what: &str) {
    assert!(
        out.contains(needle),
        "{what}: expected {needle:?} (comment kept next to what it documents)\n--- output ---\n{out}"
    );
}

#[test]
fn interior_comment_stays_above_the_record_field_it_documents() {
    // D14 makes `//` the only way to document a record field, and the formatter
    // used to flush the comment at the next declaration instead — the source
    // ended up asserting something false about itself (verifiability).
    let src = "module x\ntype Last = {\n  a: int,\n  // b is the tuned one\n  b: int,\n}\n\ntype After = int\n";
    let out = fmt(src);
    assert_neighbors(&out, "// b is the tuned one\n  b: int,", "record field");
    // And it did not escape upward to become documentation for `type After`.
    assert!(
        !out.contains("// b is the tuned one\n\ntype After"),
        "comment escaped its declaration:\n{out}"
    );
    assert_eq!(fmt(&out), out, "record-comment format is not idempotent:\n{out}");
}

#[test]
fn interior_comment_stays_above_the_union_variant_it_documents() {
    let src = "module x\ntype Verb =\n  // the default action\n  | Reveal\n  | Flag\n";
    let out = fmt(src);
    assert_neighbors(&out, "// the default action\n  | Reveal", "union variant");
    assert_eq!(fmt(&out), out, "union-comment format is not idempotent:\n{out}");
}

#[test]
fn interior_comment_stays_above_the_array_element_it_documents() {
    // The reported worst case: the comment escaped the `const` entirely and
    // landed above the next `type`, reading as that type's documentation.
    let src = "module x\nconst LIMITS: Array<int> = [\n  1,\n  // 2 is the tuned default\n  2,\n  3,\n]\n\ntype Last = int\n";
    let out = fmt(src);
    assert_neighbors(&out, "// 2 is the tuned default\n  2,", "array element");
    assert!(
        !out.contains("// 2 is the tuned default\n\ntype Last"),
        "comment escaped its declaration and now documents `type Last`:\n{out}"
    );
    assert_eq!(fmt(&out), out, "array-comment format is not idempotent:\n{out}");
}

#[test]
fn interior_comment_stays_above_the_object_field_it_documents() {
    let src = "module x\nfn f() -> unknown {\n  return {\n    a: 1,\n    // b is derived\n    b: 2,\n  }\n}\n";
    let out = fmt(src);
    assert_neighbors(&out, "// b is derived\n    b: 2,", "object field");
    assert_eq!(fmt(&out), out, "object-comment format is not idempotent:\n{out}");
}

#[test]
fn interior_comment_stays_above_the_match_arm_it_documents() {
    // The arm comment used to move *past* the code it documented, to the end of
    // the enclosing function body.
    let src = "module x\nfn classify(n: int) -> string {\n  return match n > 0 {\n    // positive numbers take the fast path\n    true => \"pos\",\n    false => \"nonpos\",\n  }\n}\n";
    let out = fmt(src);
    assert_neighbors(
        &out,
        "// positive numbers take the fast path\n    true => \"pos\",",
        "match arm",
    );
    assert!(
        !out.contains("}\n  // positive numbers take the fast path"),
        "comment moved past the arm it documents:\n{out}"
    );
    assert_eq!(fmt(&out), out, "match-comment format is not idempotent:\n{out}");
}

#[test]
fn interior_comment_stays_inside_call_args_and_params() {
    let src = "module x\nfn f(\n  a: int,\n  // b carries the width\n  b: int,\n) -> int {\n  return f(\n    a,\n    // the second one\n    b,\n  )\n}\n";
    let out = fmt(src);
    assert_neighbors(&out, "// b carries the width\n  b: int,", "parameter");
    assert_neighbors(&out, "// the second one\n    b,", "call argument");
    assert_eq!(fmt(&out), out, "arg-comment format is not idempotent:\n{out}");
}

#[test]
fn trailing_interior_comment_stays_inside_its_construct() {
    // A comment after the last item, before the closing delimiter, must not fall
    // out of the construct. Covers array, record, match, and interface.
    let src = "module x\nconst XS: Array<int> = [\n  1,\n  // more later\n]\n\ntype R = {\n  a: int,\n  // more fields later\n}\n\ninterface N {\n  fn name() -> string\n  // more members later\n}\n\nfn g() -> string {\n  return match 1 {\n    else => \"other\",\n    // no other cases yet\n  }\n}\n";
    let out = fmt(src);
    assert_neighbors(&out, "// more later\n]", "array tail");
    assert_neighbors(&out, "// more fields later\n}", "record tail");
    assert_neighbors(&out, "// more members later\n}", "interface tail");
    assert_neighbors(&out, "// no other cases yet\n  }", "match tail");
    assert_eq!(fmt(&out), out, "trailing-comment format is not idempotent:\n{out}");
}

#[test]
fn empty_construct_with_only_a_comment_keeps_it() {
    // The zero-item early return used to emit `[]`/`{}` and leave the comment
    // pending, relocating it to the next declaration.
    let src = "module x\nconst EMPTY: Array<int> = [\n  // nothing yet\n]\n\ntype Nil = {\n  // no fields yet\n}\n";
    let out = fmt(src);
    assert_neighbors(&out, "[\n  // nothing yet\n]", "empty array");
    assert_neighbors(&out, "{\n  // no fields yet\n}", "empty record");
    assert_eq!(fmt(&out), out, "empty-construct comment format is not idempotent:\n{out}");
}

#[test]
fn an_interior_comment_forces_the_multiline_form() {
    // A record that would collapse to `{ a: int, b: int }` stays expanded when it
    // holds an interior comment: the inline form has nowhere to put a `//`, and
    // dropping the comment there is what relocated it. Same rule `lambda_block`
    // already applies to a body.
    let with_comment = fmt("module x\ntype P = {\n  a: int,\n  // why b exists\n  b: int,\n}\n");
    assert!(
        !with_comment.contains("{ a: int, b: int }"),
        "an interior comment must veto the inline form:\n{with_comment}"
    );
    // Without the comment, the same record still collapses — the veto is not a
    // blanket layout change.
    let without = fmt("module x\ntype P = {\n  a: int,\n  b: int,\n}\n");
    assert!(without.contains("{ a: int, b: int }"), "{without}");
}

#[test]
fn comments_are_never_deleted_by_the_inline_capture() {
    // `capture` renders a throwaway inline candidate into a discarded buffer
    // while `cidx` stays shared, so a flush performed inside it would delete the
    // comment outright. Every comment in a wide, deeply nested construct must
    // still appear exactly once.
    let src = "module x\nfn f() -> unknown {\n  return g(\n    // one\n    alpha_value,\n    // two\n    [\n      1,\n      // three\n      2,\n    ],\n    \"a ${1 + 2} b\",\n  )\n}\n\nfn g(a: unknown, b: unknown, c: unknown) -> unknown {\n  return a\n}\n";
    let out = fmt(src);
    for text in ["// one", "// two", "// three"] {
        assert_eq!(
            out.matches(text).count(),
            1,
            "{text} must appear exactly once:\n{out}"
        );
    }
    assert_eq!(fmt(&out), out, "not idempotent:\n{out}");
}

#[test]
fn blank_lines_are_preserved_collapsed_to_one() {
    // A source blank line between declarations, between a section comment and
    // its declaration, and between statements survives a format (collapsed to a
    // single blank); idempotent.
    let src = "module x\n\n// section\n// header\n\ntype A = number\n\nfn f() -> number {\n  let a = 1\n\n  let b = 2\n  return a\n}\n";
    let once = fmt(src);
    assert!(once.contains("// header\n\ntype A"), "comment->decl blank:\n{once}");
    assert!(once.contains("type A = number\n\nfn f"), "decl->decl blank:\n{once}");
    assert!(once.contains("let a = 1\n\n  let b = 2"), "stmt->stmt blank:\n{once}");
    assert_eq!(fmt(&once), once, "blank-line formatting is not idempotent:\n{once}");
}

#[test]
fn an_overlong_operator_chain_breaks_with_the_operator_leading() {
    // G18, operator half. Before this, the only breakable point in a long
    // condition was an argument list and the printer took the innermost one, so
    // a `||` chain came back with one call's arguments exploded across three
    // lines in the middle of it. The chain itself is what breaks now: one
    // operand per line, operator first, indented one level.
    let src = "module x\n\nimport std/string\n\nfn item_matches(item_id: string, item_name: string, noun: string) -> bool {\n  return item_id == noun || item_name == noun || string.contains(item_name, noun) || string.contains(item_id, noun)\n}\n";
    let once = fmt(src);
    assert!(
        once.contains("  return item_id == noun\n    || item_name == noun\n    || string.contains(item_name, noun)\n    || string.contains(item_id, noun)\n"),
        "chain did not break with leading operators:\n{once}"
    );
    assert!(
        !once.contains("string.contains(\n"),
        "an argument list broke instead of the chain:\n{once}"
    );
    assert_eq!(fmt(&once), once, "chain break is not idempotent:\n{once}");
}

#[test]
fn a_chain_that_fits_stays_on_one_line() {
    let src = "module x\n\nfn f(a: bool, b: bool, c: bool) -> bool {\n  return a || b && c\n}\n";
    let once = fmt(src);
    assert!(once.contains("  return a || b && c\n"), "short chain broke:\n{once}");
    assert_eq!(fmt(&once), once, "not idempotent:\n{once}");
}

#[test]
fn a_mixed_chain_breaks_only_its_top_operator() {
    // `a && x || b && y || c` breaks at `||` and keeps each `&&` group whole, so
    // the printed shape shows the precedence rather than the line width.
    let src = "module x\n\nimport std/string\n\nfn f(a: bool, b: bool, c: bool, name: string) -> bool {\n  return a && string.starts_with(name, \"aaaaaaaaaaaaaaaaaaaaaaa\") || b && string.starts_with(name, \"bbbbbbbbbbbbbbbbbb\") || c\n}\n";
    let once = fmt(src);
    assert!(
        once.contains("    || b && string.starts_with(name, \"bbbbbbbbbbbbbbbbbb\")\n    || c\n"),
        "the `&&` groups did not stay whole:\n{once}"
    );
    assert_eq!(fmt(&once), once, "not idempotent:\n{once}");
}

#[test]
fn a_module_level_chain_never_breaks() {
    // D1: a newline is a statement terminator at bracket depth zero, so a
    // module-level `const` initializer stays on one line whatever it measures.
    // Breaking it would produce a different program, not a different layout.
    let src = "module x\n\npub const WIDE = \"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\" == \"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\" || \"cccccccccccccccccccccccc\" == \"dddddddddddddd\"\n";
    let once = fmt(src);
    assert!(!once.contains("\n  ||"), "a depth-zero chain broke:\n{once}");
    assert_eq!(fmt(&once), once, "not idempotent:\n{once}");
    assert_eq!(
        type_error_codes(&once),
        type_error_codes(src),
        "formatting changed the program:\n{once}"
    );
}

#[test]
fn a_chain_inside_an_interpolation_never_breaks() {
    // Inside `${...}` a line break comes back as a literal `\n` in the string.
    let src = "module x\n\nfn f(alpha: bool, beta: bool, gamma: bool, delta: bool) -> string {\n  return \"v ${alpha || beta || gamma || delta || alpha || beta || gamma || delta || alpha || beta}\"\n}\n";
    let once = fmt(src);
    assert!(!once.contains("\n    ||"), "a chain inside `${{...}}` broke:\n{once}");
    assert_eq!(fmt(&once), once, "not idempotent:\n{once}");
}

#[test]
fn an_async_fn_type_round_trips() {
    // D40. The formatter prints the `async` back, so `glyph fmt` is a fixed
    // point on a signature that returns an async thunk.
    let src = "module x\n\ntype Fetched = { url: string }\n\nfn task_for(url: string) -> async fn() -> Fetched {\n  return async fn() -> Fetched { return { url: url } }\n}\n";
    let once = fmt(src);
    assert!(once.contains("-> async fn() -> Fetched"), "{once}");
    assert_eq!(fmt(&once), once, "not idempotent:\n{once}");
}

/// The empty map keeps its parentheses.
///
/// `X => {}` is an empty *block* arm, which is a legal no-op where the `match`
/// is a statement, so `{}` cannot be reread as a record. `({})` is how the empty
/// map is spelled, and the formatter used to take the parentheses back off:
/// the file then reproduced the error it had just been formatted out of, which
/// is the worst thing a formatter can do to a workaround.
#[test]
fn the_empty_map_keeps_its_parentheses() {
    let src = "module x\n\
               \n\
               pub fn f(n: int) -> Record<string, int> {\n\
               \x20 return match n {\n\
               \x20   0 => ({}),\n\
               \x20   else => { a: 1 },\n\
               \x20 }\n\
               }\n";
    let once = fmt(src);
    assert!(
        once.contains("({})"),
        "the empty map must survive formatting, got:\n{once}"
    );
    assert_eq!(once, fmt(&once), "and formatting must be idempotent");
}

/// G150: formatting must not add a copy of a comment on every run.
///
/// `raw_args` is verbatim source, so an annotation argument that does not close
/// cleanly makes the parser's capture run past it and take the following
/// comment with it. The annotation emitted that text and the comment machinery
/// emitted the same comment again, so each pass added one more copy: the file
/// grew by two lines every time `glyph fmt` ran, format-on-save grew it for as
/// long as the editor was open, and `--check` could never pass because there
/// was no fixed point to reach.
///
/// Found by the `format_idempotent` fuzz target, minimized from 76 bytes.
#[test]
fn formatting_does_not_duplicate_a_comment_it_already_emitted() {
    let src = "@x ([5)\n// c\n}\n\nfn f() -> U {\n  return 0\n}\n";

    let mut current = src.to_string();
    let mut seen = Vec::new();
    for _ in 0..5 {
        let module = glyph_parser::parse(&current).expect("reproduction must parse");
        let comments = comments(&current);
        current = format_module(&module, &comments, &current).unwrap_or_else(|r| panic!("glyph fmt refused it: {r}"));
        seen.push(current.matches("// c").count());
    }

    assert_eq!(
        seen,
        vec![1, 1, 1, 1, 1],
        "the comment count must not grow with the number of passes; got {seen:?}\n\
         final output:\n{current}"
    );
}

/// G241: `glyph fmt` must not write a nesting its own parser refuses.
///
/// `-x` and `-(x)` are the same expression, but the parser charged a depth
/// level for the operand slot and a second one for the parentheses around it,
/// so the two spellings counted differently. The formatter parenthesizes every
/// unary operand, so a run of minuses came back twice as deep as it went in: a
/// 40-minus run parsed, `glyph fmt` rewrote it as `-(-(-(...`, and the next
/// pass reported `[E0011] this parenthesized expression nests deeper than the
/// parser's limit of 64 levels` and `0 formatted, 0 already formatted, 1
/// failed` on a file the formatter had just written.
///
/// Built from `MAX_NESTING_DEPTH` so it stays on the boundary if the limit
/// moves. The fuzz input that found it is in `fuzz/seeds` and runs through
/// `fuzz_seeds_are_format_fixed_points` like every other seed.
#[test]
fn a_unary_run_at_the_depth_limit_formats_to_something_that_parses() {
    let max = glyph_parser::MAX_NESTING_DEPTH as usize;
    let src = format!("const n = {}1\n", "-".repeat(max));
    glyph_parser::parse(&src).expect("a run at the limit parses as written");

    let once = fmt(&src);
    assert!(
        once.contains("-(-("),
        "the operands are still parenthesized:\n{once}"
    );
    glyph_parser::parse(&once).unwrap_or_else(|e| {
        panic!("glyph fmt wrote a file the parser refuses: {e:?}\n--- output ---\n{once}")
    });
    assert_eq!(fmt(&once), once, "and a second pass changes nothing");
}

/// The same doubling reached `??` and the postfix `?`, which the formatter also
/// reparenthesizes: `a ?? b ?? c` comes back as `a ?? (b ?? c)` and `-b?` as
/// `-(b?)`. Both are fixed points now that a parenthesized operand costs one
/// level rather than two.
#[test]
fn a_nullish_chain_at_the_depth_limit_formats_to_something_that_parses() {
    let max = glyph_parser::MAX_NESTING_DEPTH as usize;
    let src = format!("const n = 1\nconst m = {}\n", vec!["n"; max + 1].join(" ?? "));
    glyph_parser::parse(&src).expect("a chain at the limit parses as written");

    let once = fmt(&src);
    assert!(once.contains("n ?? (n ?? "), "{once}");
    glyph_parser::parse(&once).unwrap_or_else(|e| {
        panic!("glyph fmt wrote a file the parser refuses: {e:?}\n--- output ---\n{once}")
    });
    assert_eq!(fmt(&once), once, "and a second pass changes nothing");
}

// These two guard the formatter against rewriting a string literal, which two
// separate attempts at G151 both did: one searched `raw_args` for the comment's
// text and split at the first textual match, the other spliced comments out in
// the parser and relocated them. A formatter that changes what is inside a
// string changes the program, so this holds whether or not G151 is ever fixed.
// They deliberately assert nothing about WHERE the comment ends up or how many
// passes it takes; that is G151's business and is still open.
#[test]
fn formatting_never_rewrites_a_comment_marker_inside_a_string_literal() {
    let src = "module a\n\n\
               @example f(\"// x\") // x\n\
               \x20 == 1\n\
               pub fn f(s: string) -> int {\n\
               \x20 return 1\n\
               }\n";

    let once = fmt(src);
    assert!(
        once.contains("f(\"// x\")"),
        "the string literal must survive byte for byte; got:\n{once}"
    );
    assert!(
        !once.contains("\"\n"),
        "no line break may be introduced inside the literal; got:\n{once}"
    );
}

#[test]
fn a_string_in_a_type_keeps_the_escapes_it_was_written_with() {
    // The type printer reprinted the decoded value, so `\$b` came back as `$b`
    // and `\u{41}` as `A`. Expression strings were already copied verbatim.
    let src = "module a\n\npub type T = \"a\\$b\" | \"e\\u{41}\" | \"q\\\"\"\n\n\
               pub type U = extern_ts(\"import('m').\\u{41}\")\n";
    let once = fmt(src);
    assert!(once.contains("\"a\\$b\" | \"e\\u{41}\" | \"q\\\"\""), "{once}");
    assert!(once.contains("extern_ts(\"import('m').\\u{41}\")"), "{once}");
    assert_eq!(fmt(&once), once);
}

#[test]
fn the_escape_marker_codepoint_in_a_type_survives_formatting() {
    // Found by the format_idempotent fuzz target: a raw U+E000 in a
    // string-literal type came back from `glyph fmt` as `$`, because the lexer
    // used that codepoint alone to mean an escaped `\$`.
    let src = "module a\n\npub type T = \"t\u{E000}ext\" | \"b\"\n";
    let once = fmt(src);
    assert!(once.contains("\"t\u{E000}ext\""), "{once}");
    assert!(!once.contains("t$ext"), "{once}");
}

#[test]
fn formatting_never_rewrites_a_url_inside_a_string_literal() {
    let src = "module a\n\n\
               @example f(\"see http://e.com\") // http://e.com\n\
               \x20 == 1\n\
               pub fn f(s: string) -> int {\n\
               \x20 return 1\n\
               }\n";

    let once = fmt(src);
    assert!(
        once.contains("f(\"see http://e.com\")"),
        "the URL inside the literal must survive byte for byte; got:\n{once}"
    );
    assert!(
        !once.contains("\"see http:\n"),
        "no line break may be introduced inside the literal; got:\n{once}"
    );
}

/// `glyph fmt` must never leave trailing whitespace on a line. This is a
/// property, not a case: it holds for every input and is cheap to check.
///
/// It exists because the second attempt at G151 spliced comments out of an
/// annotation's argument text in the parser, replacing each with a single
/// space. Inside a bracketed argument list the gap ended before the newline, so
/// the space landed at end of line and `fmt` emitted `  1, ` where the author
/// had written `  1, // the first`. 95 of 200 generated files with comments in
/// bracketed annotation arguments came out with trailing whitespace, and the
/// existing tests all missed it because they put the comment at the end of the
/// annotation's own line, where the following newline absorbed the space.
#[test]
fn formatting_never_leaves_trailing_whitespace() {
    let cases = [
        "module a\n\n\
         @example add(\n\
         \x20 1, // the first\n\
         \x20 2,\n\
         ) == 3\n\
         pub fn add(a: int, b: int) -> int {\n\
         \x20 return a + b\n\
         }\n",
        "module a\n\n\
         @example add(\n\
         \x20 // a\n\
         \x20 1,\n\
         \x20 // b\n\
         \x20 2,\n\
         ) == 3\n\
         pub fn add(a: int, b: int) -> int {\n\
         \x20 return a + b\n\
         }\n",
        "module a\n\n\
         @example f(1) // note\n\
         \x20 == 1\n\
         pub fn f(a: int) -> int {\n\
         \x20 return 1\n\
         }\n",
    ];
    for (i, src) in cases.iter().enumerate() {
        let out = fmt(src);
        for (n, line) in out.lines().enumerate() {
            assert!(
                line.len() == line.trim_end().len(),
                "case {i}, line {}: fmt left trailing whitespace ({:?}) in:\n{out}",
                n + 1,
                line
            );
        }
    }
}


// ---------------------------------------------------------------------------
// The literal-and-comment stream property.
// ---------------------------------------------------------------------------

/// One entry in the projection `format` must preserve: the value of a literal
/// token, or the text of a `//` comment.
#[derive(Debug, Clone, PartialEq, Eq)]
enum StreamItem {
    Number(String),
    Str(String),
    Bool(bool),
    Comment(String),
}

/// Project a source file down to the ordered sequence of literal values and
/// comment texts it holds. Lexes the file, merges the comment list back in by
/// span, and drops everything else.
///
/// Identifiers and punctuation are deliberately out of the projection: the
/// formatter is allowed to add parentheses (G60 had to) and it reshuffles
/// delimiters on every layout decision. What it is never allowed to do is change
/// what a literal says, drop a comment, duplicate one, or move one past a
/// literal.
///
/// JSX text is in the projection as the text it renders
/// (`glyph_ast::jsx_texts`), the same item as a string child that renders it,
/// since the two emit the same quoted string (G316). The tokens are the ones
/// the parser lexed: the source is lexed with every JSX text run blanked out,
/// because the parser scans text raw and normal lexing of a contraction or a
/// lone `"` there would fail or read a string across tags (record 85). The
/// comments are the ones the parse consumed, the list `glyph fmt` uses.
fn literal_and_comment_stream(src: &str) -> Vec<StreamItem> {
    let trace = glyph_parser::parse_traced(src);
    let module = trace.result.unwrap_or_else(|e| panic!("parse: {e:?}"));
    let tokens = glyph_lexer::tokenize(&blank_spans(src, &trace.jsx_text_spans))
        .unwrap_or_else(|e| panic!("lex outside JSX text: {e:?}"));
    let texts = glyph_ast::jsx_texts(&module);

    let mut items: Vec<(u32, StreamItem)> = texts
        .iter()
        .map(|(span, value)| (span.start, StreamItem::Str(blank_interpolations(value))))
        .collect();
    for t in &tokens {
        let item = match &t.token {
            glyph_lexer::Token::Number(raw) => StreamItem::Number(raw.clone()),
            glyph_lexer::Token::String(value) => StreamItem::Str(blank_interpolations(value)),
            glyph_lexer::Token::True => StreamItem::Bool(true),
            glyph_lexer::Token::False => StreamItem::Bool(false),
            _ => continue,
        };
        items.push((t.span.start, item));
    }
    for c in &trace.comments {
        items.push((c.span.start, StreamItem::Comment(c.text.clone())));
    }
    items.sort_by_key(|(start, _)| *start);
    items.into_iter().map(|(_, item)| item).collect()
}

/// `src` with every byte inside `spans` replaced by a space, newlines kept,
/// so offsets are unchanged and what is left lexes as the parser lexed it.
fn blank_spans(src: &str, spans: &[glyph_lexer::Span]) -> String {
    let mut bytes = src.as_bytes().to_vec();
    for span in spans {
        for b in &mut bytes[span.start as usize..span.end as usize] {
            if *b != b'\n' {
                *b = b' ';
            }
        }
    }
    String::from_utf8(bytes).expect("only whole runs of text are blanked")
}

/// The one exemption in the projection, and it is deliberately narrow. Inside a
/// `${...}` interpolation the formatter re-renders the expression from the AST,
/// so `"sum ${ a+b }"` legitimately comes back as `"sum ${a + b}"` — pinned by
/// `single_line_template_still_normalizes_its_interpolation`, and confirmed to
/// be needed by running this property with the exemption removed. Interpolated
/// spans therefore compare as a bare `${}`. Everything else in the literal is
/// compared byte for byte, so the text around an interpolation is still held to
/// the property and a template still cannot vanish, duplicate, or reorder.
///
/// A `\$` the author escaped is not an interpolation: the lexer has already
/// put the private-use `ESCAPED_DOLLAR` marker before it, so the pair is
/// skipped here and stays part of the compared text.
fn blank_interpolations(value: &str) -> String {
    let marker = glyph_lexer::ESCAPED_DOLLAR;
    let mut out = String::new();
    let mut chars = value.chars().peekable();
    while let Some(c) = chars.next() {
        if c == marker {
            // A marker pair is one escaped character, compared as written.
            out.push(c);
            out.extend(chars.next());
        } else if c == '$' && chars.peek() == Some(&'{') {
            out.push_str("${}");
            // Skip to the closing brace; unterminated means nothing is left
            // that could be re-rendered.
            if !chars.by_ref().any(|c| c == '}') {
                return out;
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// `format` must preserve, in order, the sequence of literal token values and
/// comment texts in the file.
///
/// Strictly stronger than the per-comment `output.contains(text)` check in
/// `examples_format_is_stable_and_semantics_preserving`, which is blind to
/// order, to duplication, and to a literal being rewritten. One sequence
/// comparison covers a comment merged into the text beside it (a literal leaves
/// the sequence and the comment's text grows, G151/G160), a comment deleted (it
/// leaves the sequence), a comment emitted twice (G150, the multiset changes), a
/// string literal split at a textual match inside it (the value changes), and a
/// comment moved across a literal, which is what a relocation out of a bracketed
/// argument list does.
///
/// What it does not catch: a comment moved somewhere that crosses no literal.
/// Catching that needs an assertion about which construct a comment attaches
/// to, which this projection deliberately does not model; the annotation cases
/// are pinned directly by the G161 tests at the end of this file.
///
/// It also does not hold across a D27 annotation sort, and never did. Sorting a
/// declaration's annotations by kind permutes the whole block, so `@zz "since
/// 2.0"` written above `@example f(1) == 1` comes back below it and the string
/// changes places with the numbers. That is true of the literals on their own,
/// with no comment anywhere; a comment now moves with its own annotation for the
/// same reason. Every `.glyph` in the corpus and the seeds writes its
/// annotations in canonical order already, so the property runs over them
/// unchanged, and the focused cases below stay in canonical order too.
fn assert_stream_preserved(label: &str, src: &str, out: &str) {
    let before = literal_and_comment_stream(src);
    let after = literal_and_comment_stream(out);
    assert_eq!(
        before, after,
        "{label}: formatting changed the literal/comment stream\n--- output ---\n{out}"
    );
}

#[test]
fn formatting_preserves_the_literal_and_comment_stream_on_the_corpus() {
    let mut files = Vec::new();
    glyph_files(&examples_dir(), &mut files);
    files.sort();
    assert!(!files.is_empty(), "no example .glyph files found");

    for f in &files {
        let label = f
            .strip_prefix(examples_dir())
            .unwrap_or(f)
            .display()
            .to_string();
        let src = fs::read_to_string(f).unwrap();
        assert_stream_preserved(&label, &src, &fmt(&src));
    }
}

#[test]
fn formatting_preserves_the_literal_and_comment_stream_on_focused_cases() {
    let cases = [
        // G160's shape: a `//` comment on an annotation's first line, with the
        // assertion on a continuation line. The comment used to swallow `== 1`,
        // which took a number out of the stream and grew the comment's text; a
        // later state of the same fix deleted the comment instead, which takes
        // it out of the stream. Both are this one assertion.
        "module a\n\n\
         @example f(\"// x\") // x\n\
         \x20 == 1\n\
         pub fn f(s: string) -> int {\n\
         \x20 return 1\n\
         }\n",
        // The bracketed form of the same thing, which was always safe: inside
        // brackets the lexer emits no newline (D1), so the comment terminates
        // on a real one.
        "module a\n\n\
         @example add(\n\
         \x20 1, // the first\n\
         \x20 2,\n\
         ) == 3\n\
         pub fn add(a: int, b: int) -> int {\n\
         \x20 return a + b\n\
         }\n",
        // Interior comments in an array literal: the shape a relocation bug
        // moves a comment out of.
        "module a\n\n\
         pub fn f(xs: Array<int>) -> int {\n\
         \x20 let ys = [\n\
         \x20   // first\n\
         \x20   1,\n\
         \x20   // second\n\
         \x20   2,\n\
         \x20 ]\n\
         \x20 return 3\n\
         }\n",
        // Two annotations of different kinds, one carrying a comment, written
        // in canonical order so the sort does not permute the block. The
        // comment has to come back on its own annotation and nothing may cross
        // a literal. Which annotation it lands on is asserted by
        // `a_comment_beside_an_annotation_travels_with_it_through_the_sort`,
        // for the out-of-order spelling this projection cannot judge.
        "module a\n\n\
         @example f(1) == 1\n\
         @pure // this fn is pure\n\
         pub fn f(a: int) -> int {\n\
         \x20 return 1\n\
         }\n",
        // Booleans, a comment above and a comment beside.
        "module a\n\n\
         pub fn f(name: string) -> string {\n\
         \x20 // greet\n\
         \x20 let ok = true\n\
         \x20 let no = false\n\
         \x20 return \"hi ${name}\" // done\n\
         }\n",
        // A template whose interpolation is re-rendered, and a literal holding a
        // `//` that must not be read as a comment.
        "module a\n\n\
         pub fn f(a: number, b: number) -> string {\n\
         \x20 // sum\n\
         \x20 let u = \"see http://e.com\"\n\
         \x20 return \"sum ${ a+b }\"\n\
         }\n",
        // A multi-line D12 string with a comment on either side.
        "module a\n\n\
         pub fn f() -> string {\n\
         \x20 // before\n\
         \x20 return \"line1\nline2\"\n\
         }\n",
    ];
    for (i, src) in cases.iter().enumerate() {
        assert_stream_preserved(&format!("case {i}"), src, &fmt(src));
    }
}

// ---------------------------------------------------------------------------
// Fuzz-seed regression, run per-PR in the unit suite.
// ---------------------------------------------------------------------------

fn seeds_dir() -> PathBuf {
    [env!("CARGO_MANIFEST_DIR"), "..", "..", "fuzz", "seeds"]
        .iter()
        .collect()
}

fn seed_files() -> Vec<PathBuf> {
    let mut out = Vec::new();
    glyph_files(&seeds_dir(), &mut out);
    out.sort();
    assert!(!out.is_empty(), "no fuzz seeds found");
    out
}

/// Every fuzz seed formats to a fixed point in one pass, and keeps its
/// literal/comment stream while doing it.
///
/// The seeds are deterministic inputs, so they belong in the suite and not in
/// the fuzzer: here they run per-PR in about a second, and a seed that is known
/// to fail is an ordinary `#[ignore]`d test named for its gap rather than an
/// allowlist inside the fuzz job. Every seed passes as of this commit, so there
/// is no such test and no list to keep honest; add one for the specific seed if
/// a new finding lands before its fix does.
#[test]
fn fuzz_seeds_are_format_fixed_points() {
    // A seed for a filed, still-open finding is skipped by name rather than
    // deleted. The seed is the durable artifact of the bug; removing it to make
    // a suite green is how the same thing gets refiled six weeks later.
    //
    // G162 (a bare literal statement followed by a parenthesized one reparsing
    // as a call) is fixed and its seed runs like every other one below; no
    // entries remain open as of this commit.
    const OPEN: &[&str] = &[];
    for f in seed_files() {
        let name = f.file_name().unwrap().to_string_lossy().to_string();
        if OPEN.contains(&name.as_str()) {
            continue;
        }
        let src = fs::read_to_string(&f).unwrap();
        // The fuzz target only formats input that parses; so does this.
        let Ok(m) = glyph_parser::parse(&src) else {
            continue;
        };
        let once = format_module(&m, &comments(&src), &src).unwrap_or_else(|r| panic!("glyph fmt refused it: {r}"));
        let m2 = glyph_parser::parse(&once).unwrap_or_else(|e| {
            panic!("{name}: formatted output did not re-parse: {e:?}\n--- output ---\n{once}")
        });
        let twice = format_module(&m2, &comments(&once), &once).unwrap_or_else(|r| panic!("glyph fmt refused it: {r}"));
        assert_eq!(once, twice, "{name}: formatting is not idempotent");
    }
}

#[test]
fn formatting_preserves_the_literal_and_comment_stream_on_the_seeds() {
    for f in seed_files() {
        let name = f.file_name().unwrap().to_string_lossy().to_string();
        let src = fs::read_to_string(&f).unwrap();
        let Ok(m) = glyph_parser::parse(&src) else {
            continue;
        };
        let once = format_module(&m, &comments(&src), &src).unwrap_or_else(|r| panic!("glyph fmt refused it: {r}"));
        assert_stream_preserved(&name, &src, &once);
    }
}

/// Trailing whitespace, on every seed and every corpus file. The unit cases in
/// `formatting_never_leaves_trailing_whitespace` pin the shapes that produced it
/// before; this runs the same check over every `.glyph` the repo has.
#[test]
fn no_seed_or_corpus_file_formats_with_trailing_whitespace() {
    let mut files = seed_files();
    glyph_files(&examples_dir(), &mut files);
    for f in &files {
        let src = fs::read_to_string(f).unwrap();
        let Ok(m) = glyph_parser::parse(&src) else {
            continue;
        };
        let out = format_module(&m, &comments(&src), &src).unwrap_or_else(|r| panic!("glyph fmt refused it: {r}"));
        for (n, line) in out.lines().enumerate() {
            assert!(
                line.len() == line.trim_end().len(),
                "{}: line {} has trailing whitespace ({:?})",
                f.display(),
                n + 1,
                line
            );
        }
    }
}

/// An open finding, not a fixed property: `glyph fmt` keeps trailing whitespace
/// that sits on an interior line of text it copies verbatim from the source.
///
/// Both shapes below reproduce it. An annotation whose arguments run onto a
/// continuation line is reprinted from its own source (so a `//` note is not
/// lost), and a bracketed argument list is reprinted from `raw_args`, which is
/// also a source slice. Either way the interior line's trailing spaces are
/// carried through inside one `push`, so they are not whitespace `end_line`
/// closes and no newline-time trim can reach them.
///
/// Fixing it means trimming line ends inside a verbatim slice, and that slice
/// can hold a D12 multi-line string literal whose interior line legitimately
/// ends in spaces. That is a design call, not a cleanup, so this records the
/// reproduction and leaves the call to whoever takes it.
#[test]
#[ignore = "open finding: trailing whitespace inside verbatim annotation text"]
fn formatting_still_keeps_trailing_whitespace_inside_verbatim_annotation_text() {
    let cases = [
        // A note at the end of an annotation's first line, with a continuation.
        "module a\n\n\
         @example f(1) // note   \n\
         \x20 == 1\n\
         pub fn f(a: int) -> int {\n\
         \x20 return 1\n\
         }\n",
        // A note inside a bracketed argument list.
        "module a\n\n\
         @example add(\n\
         \x20 1, // one   \n\
         \x20 2,\n\
         ) == 3\n\
         pub fn add(a: int, b: int) -> int {\n\
         \x20 return a + b\n\
         }\n",
    ];
    for (i, src) in cases.iter().enumerate() {
        let out = fmt(src);
        for (n, line) in out.lines().enumerate() {
            assert!(
                line.len() == line.trim_end().len(),
                "case {i}, line {}: fmt left trailing whitespace ({:?}) in:\n{out}",
                n + 1,
                line
            );
        }
    }
}

// ---------------------------------------------------------------------------
// G161: a comment stays on the annotation its author attached it to.
// ---------------------------------------------------------------------------

/// D27 sorts a declaration's annotations by kind, so a comment written between
/// two of them has to travel with the one it documents.
///
/// The old flush walked a monotone cursor over source offsets while the
/// annotations were visited in sorted order, so every comment inside the block
/// was emitted above whichever annotation sorted first. Here both notes landed
/// above `@example`, and `@pure` came out bare.
#[test]
fn a_comment_between_two_annotations_travels_with_the_one_it_documents() {
    let src = "module a\n\n\
               @zz \"s\"\n\
               // about pure\n\
               @pure\n\
               // about example\n\
               @example f(1) == 1\n\
               pub fn f(a: int) -> int {\n\
               \x20 return 1\n\
               }\n";

    let out = fmt(src);
    assert_eq!(
        out,
        "module a\n\n\
         // about example\n\
         @example f(1) == 1\n\
         // about pure\n\
         @pure\n\
         @zz \"s\"\n\
         pub fn f(a: int) -> int {\n\
         \x20 return 1\n\
         }\n",
        "each note must stay above the annotation it documents"
    );
    assert_eq!(fmt(&out), out, "and the pairing must be a fixed point");
}

/// The reproduction from the gap entry. The note sits *after* `@pure` on the
/// same line, so its source offset falls between `@pure` and `@example`;
/// binding a comment only to the annotation that follows it would hand this one
/// to `@example` and reproduce the bug exactly. A comment at the end of an
/// annotation's line belongs to that annotation.
#[test]
fn a_comment_beside_an_annotation_travels_with_it_through_the_sort() {
    let src = "module a\n\n\
               @pure // this fn is pure\n\
               @example f(1) == 1\n\
               pub fn f(a: int) -> int {\n\
               \x20 return 1\n\
               }\n";

    let out = fmt(src);
    assert_eq!(
        out,
        "module a\n\n\
         @example f(1) == 1\n\
         @pure // this fn is pure\n\
         pub fn f(a: int) -> int {\n\
         \x20 return 1\n\
         }\n",
        "the note must stay on the `@pure` line the author wrote it on"
    );
    assert_eq!(fmt(&out), out, "and the pairing must be a fixed point");
}

/// A note beside the last annotation is the same case with a different
/// neighbour: it used to fall through to the flush that runs at the declaration
/// keyword and came out documenting the function.
#[test]
fn a_comment_beside_the_last_annotation_does_not_slide_onto_the_declaration() {
    let src = "module a\n\n\
               @pure\n\
               @example f(1) == 1 // worth keeping\n\
               pub fn f(a: int) -> int {\n\
               \x20 return 1\n\
               }\n";

    let out = fmt(src);
    assert_eq!(
        out,
        "module a\n\n\
         @example f(1) == 1 // worth keeping\n\
         @pure\n\
         pub fn f(a: int) -> int {\n\
         \x20 return 1\n\
         }\n",
        "the note must stay on its `@example` line"
    );
    assert_eq!(fmt(&out), out, "and the pairing must be a fixed point");
}

/// Three annotations, each with its own note, written in the reverse of the
/// canonical order so every one of them moves. Every pairing has to survive the
/// full permutation, not just the two-annotation swap.
#[test]
fn every_annotation_keeps_its_own_note_when_all_three_move() {
    let src = "module a\n\n\
               @zz \"s\" // zz note\n\
               @pure // pure note\n\
               @example f(1) == 1 // example note\n\
               pub fn f(a: int) -> int {\n\
               \x20 return 1\n\
               }\n";

    let out = fmt(src);
    assert_eq!(
        out,
        "module a\n\n\
         @example f(1) == 1 // example note\n\
         @pure // pure note\n\
         @zz \"s\" // zz note\n\
         pub fn f(a: int) -> int {\n\
         \x20 return 1\n\
         }\n",
        "every note must stay on its own annotation"
    );
    assert_eq!(fmt(&out), out, "and the pairing must be a fixed point");
}

/// The same thing with the notes written above rather than beside, and the
/// annotations in a different starting permutation.
#[test]
fn every_annotation_keeps_a_note_written_above_it() {
    let src = "module a\n\n\
               @pure\n\
               // about zz\n\
               @zz \"s\"\n\
               // about example\n\
               @example f(1) == 1\n\
               pub fn f(a: int) -> int {\n\
               \x20 return 1\n\
               }\n";

    let out = fmt(src);
    assert_eq!(
        out,
        "module a\n\n\
         // about example\n\
         @example f(1) == 1\n\
         @pure\n\
         // about zz\n\
         @zz \"s\"\n\
         pub fn f(a: int) -> int {\n\
         \x20 return 1\n\
         }\n",
        "each note must stay above its own annotation"
    );
    assert_eq!(fmt(&out), out, "and the pairing must be a fixed point");
}

/// The one attachment the source cannot disambiguate, pinned deliberately.
///
/// A comment above the *first* annotation is the declaration's leading comment,
/// not the first annotation's: that is what `decl_start` has always meant, it is
/// why the module walk preserves a blank line after such a block, and it is how
/// every `.glyph` in this repo uses the position (23 blocks, all of them the
/// declaration's documentation). It stays at the top of the block while the
/// annotations sort underneath it. Attaching it to the first annotation instead
/// would sink a function's doc comment into the middle of its metadata whenever
/// that annotation is not the canonical-first kind.
#[test]
fn the_comment_above_the_first_annotation_documents_the_declaration() {
    let src = "module a\n\n\
               // Answers 1 and reads nothing.\n\
               @zz \"s\"\n\
               @example f(1) == 1\n\
               pub fn f(a: int) -> int {\n\
               \x20 return 1\n\
               }\n";

    let out = fmt(src);
    assert_eq!(
        out,
        "module a\n\n\
         // Answers 1 and reads nothing.\n\
         @example f(1) == 1\n\
         @zz \"s\"\n\
         pub fn f(a: int) -> int {\n\
         \x20 return 1\n\
         }\n",
        "the declaration's leading comment stays at the top of the block"
    );
    assert_eq!(fmt(&out), out, "and that is a fixed point");
}

/// The two neighbours the fix must not disturb. A comment on its own line
/// between the last annotation and the keyword documents the declaration and
/// stays there, and a comment inside a bracketed annotation argument list stays
/// inside the brackets, on the argument line it was written on. The second is
/// the shape a rejected attempt at this fix relocated out of the parentheses,
/// leaving `  1, ` with trailing whitespace behind it.
#[test]
fn fixing_the_pairing_leaves_the_declaration_and_bracket_comments_alone() {
    let before_keyword = "module a\n\n\
                          @pure\n\
                          @example f(1) == 1\n\
                          // about the function\n\
                          pub fn f(a: int) -> int {\n\
                          \x20 return 1\n\
                          }\n";
    assert_eq!(
        fmt(before_keyword),
        "module a\n\n\
         @example f(1) == 1\n\
         @pure\n\
         // about the function\n\
         pub fn f(a: int) -> int {\n\
         \x20 return 1\n\
         }\n",
        "a comment above the keyword documents the declaration"
    );

    let in_brackets = "module a\n\n\
                       @example add(\n\
                       \x20 1, // the first\n\
                       \x20 2,\n\
                       ) == 3\n\
                       @pure\n\
                       pub fn add(a: int, b: int) -> int {\n\
                       \x20 return a + b\n\
                       }\n";
    let out = fmt(in_brackets);
    assert_eq!(
        out, in_brackets,
        "a comment inside a bracketed argument list must not move"
    );
    for (n, line) in out.lines().enumerate() {
        assert!(
            line.len() == line.trim_end().len(),
            "line {} has trailing whitespace ({:?}) in:\n{out}",
            n + 1,
            line
        );
    }
}

#[test]
fn a_destructuring_let_round_trips() {
    // D48: the pattern is printed as written, `_`, nesting and a rest included,
    // and the layout is a fixed point that emits the same TypeScript.
    let src = "module x\n\npub fn main() {\n  let [count, set_count] = use_state(0)\n  let [_, [a, b], ...tail] = f()\n  let [h, ..._] = g()\n}\n";
    let out = fmt(src);
    assert_eq!(out, src, "a canonical destructuring `let` changed:\n{out}");
    let messy = "module x\npub fn main() {\n  let [ count ,set_count ] = use_state(0)\n  let [_,[a,b],...tail]=f()\n  let [h, ..._] = g()\n}\n";
    assert_eq!(fmt(messy), src, "spacing inside the pattern is not normalised");
    assert_eq!(emit_ts(messy), emit_ts(src));
}

/// A space JSX keeps is a space the formatter keeps. `{n} left` renders
/// "2 left", and the formatter used to trim every text child, so it reprinted
/// the source as `{n}left` and the page read "2left". Each shape here is
/// checked by the emitted TypeScript: formatting must not change it, and the
/// formatted source must be a fixed point.
#[test]
fn a_space_jsx_renders_survives_formatting() {
    let bodies = [
        // Inline: text beside an expression, at both ends, and padded.
        "<p class=\"left\">{n} left</p>",
        "<p>left {n}</p>",
        "<p> {n} </p>",
        // Laid out one child per line: a space at a text child's edge.
        "<p>{n} and <b>x</b></p>",
        "<p><b>x</b> and {n}</p>",
        // A lone space between two elements on one line.
        "<p><b>x</b> <i>y</i></p>",
        // A run spanning lines collapses to one space, and indentation is not text.
        "<p>\n    one\n    two <b>x</b>\n  </p>",
        // A run of several edge spaces is kept as written, not cut to one.
        // The nightly fuzzer found the first: `"(    "` came back as `"(", " "`.
        "<div>\n      <p>x</p>\n (    </div>",
        "<p><b>x</b>   <i>y</i></p>",
        "<p>{n}  and  <b>x</b></p>",
        // A text written as a string child keeps its quotes and dollar signs
        // as text.
        "<p>{n} say \"hi\" for $5 <b>x</b></p>",
    ];
    for body in bodies {
        let src = format!(
            "module x\n\npub component C(props: {{ n: number }}) {{\n  let n = props.n\n  return {body}\n}}\n"
        );
        // Byte for byte, child count included: `" ", "and"` and `" and"` read
        // the same on the page, but not to `React.Children.count`.
        let before = emit_ts(&src).unwrap_or_else(|| panic!("emits: {src}"));
        let out = fmt(&src);
        let after = emit_ts(&out).unwrap_or_else(|| panic!("formatted source emits:\n{out}"));
        assert_eq!(before, after, "formatting changed what `{body}` emits:\n{out}");
        assert_eq!(fmt(&out), out, "format of `{body}` is not stable");
    }
}

/// A text with an edge space, laid out on a line of its own, is written whole
/// as one string child. A `{" "}` the source already wrote is a child of its
/// own and stays one, so a file the earlier formatter left alone is still a
/// fixed point.
#[test]
fn an_edge_spaced_text_child_is_written_as_one_string() {
    let src = "module x\n\npub component C(props: { n: number }) {\n  let n = props.n\n  return <p>{n} and <b>x</b>  (    </p>\n}\n";
    let out = fmt(src);
    assert!(out.contains("    {\" and \"}\n"), "one string child:\n{out}");
    assert!(out.contains("    {\"  (    \"}\n"), "a run kept whole:\n{out}");

    let earlier = "module x\n\npub component C(props: { n: number }) {\n  let n = props.n\n  return <p>\n    {n}\n    {\" \"}\n    and\n    <b>x</b>\n  </p>\n}\n";
    assert_eq!(fmt(earlier), earlier, "the earlier formatter's output is still a fixed point");
}

/// A keyword may be a type path segment after a dot (`kinds.type`), as it may
/// be a member after a dot. The formatter writes the segments back as they
/// were parsed, and the result is a fixed point.
#[test]
fn a_keyword_type_path_segment_round_trips() {
    let src = "module m\n\nimport kinds\n\ntype A = kinds.type\n\ntype B = kinds.match.where<number>\n\nfn f(k: kinds.type) -> Array<kinds.if> {\n  return []\n}\n";
    let out = fmt(src);
    assert_eq!(out, src, "a keyword segment is written back as written");
    assert_eq!(fmt(&out), out, "format is stable");
}

/// A comment written between the operands of a multi-line expression stays
/// above the operand that followed it, for any operator (D14). The formatter
/// used to print the expression on one line and put the comment below the
/// statement, past the operands, and the result was a fixed point (G323,
/// found by the nightly fuzzer).
#[test]
fn a_comment_inside_a_binary_expression_stays_above_its_operand() {
    let cases = [
        (
            "module m\n\npub fn f(a: number) -> number {\n  return a\n    // half it\n    / 2\n}\n",
            "module m\n\npub fn f(a: number) -> number {\n  return a\n    // half it\n    / 2\n}\n",
        ),
        (
            "module m\n\npub fn f(a: number) -> number {\n  return a /\n    // half it\n    2\n}\n",
            "module m\n\npub fn f(a: number) -> number {\n  return a\n    // half it\n    / 2\n}\n",
        ),
        (
            "module m\n\npub fn f(a: number) -> number {\n  return a +\n    // add one\n    1 +\n    // and two\n    2\n}\n",
            "module m\n\npub fn f(a: number) -> number {\n  return a\n    // add one\n    + 1\n    // and two\n    + 2\n}\n",
        ),
        // Mixed precedence: the comment is inside `3 * b`, the right operand
        // of `+`, so both break, and the `*` line is indented under its own
        // operand. A flat `a + 3` above `* b` would read as `(a + 3) * b`.
        (
            "module m\n\npub fn f(a: number, b: number) -> number {\n  let x = a + 3 *\n    // scaled\n    b\n  return x\n}\n",
            "module m\n\npub fn f(a: number, b: number) -> number {\n  let x = a\n    + 3\n      // scaled\n      * b\n  return x\n}\n",
        ),
    ];
    for (src, want) in cases {
        let out = fmt(src);
        assert_eq!(out, want, "layout of:\n{src}");
        assert_stream_preserved("binary comment", src, &out);
        assert_eq!(emit_ts(src), emit_ts(&out), "emitted TypeScript changed for:\n{src}");
        assert_eq!(fmt(&out), out, "not a fixed point:\n{out}");
    }
}

/// A comment inside an operand belongs to that operand: an argument list or a
/// lambda body places it, and the operator expression around it stays on one
/// line. Breaking the chain for it reformatted files 0.1.132 left alone, so
/// `glyph fmt --check` went red on upgrade (record 86).
#[test]
fn a_comment_nested_in_an_operand_does_not_break_the_operator_expression() {
    // Each is `glyph fmt` output from the published 0.1.132, which
    // `glyph fmt --check` 0.1.132 accepts.
    let fixed_points = [
        "module m\n\nfn g(x: number) -> number {\n  return x\n}\n\npub fn f() -> number {\n  return 1 + g(\n    // c\n    2,\n  )\n}\n",
        "module m\n\nimport std/array\n\npub fn f(xs: Array<number>) -> bool {\n  return xs.length == 0\n    || xs.length == array.count(\n      xs,\n      fn(x) {\n        // keep the positives\n        return x > 0\n      },\n    )\n}\n",
        "module m\n\nfn g(x: number) -> number {\n  return x\n}\n\npub fn f(a: bool) -> bool {\n  return a\n    && g(\n      // c\n      2,\n    ) == 2\n}\n",
        "module m\n\npub fn f(a: number) -> number {\n  return a * [\n    // one\n    1,\n    2,\n  ].length\n}\n",
    ];
    for src in fixed_points {
        assert_eq!(fmt(src), src, "an 0.1.132 fixed point is still one");
    }
}

/// JSX text is scanned as text (record 85), so what it holds survives
/// formatting byte for byte in the emitted TypeScript, whichever form the
/// formatter writes it in: bare text, or a string child for an edge space.
#[test]
fn text_tsx_reads_as_text_survives_formatting() {
    let bodies = [
        "<p>don't stop</p>",
        "<p>a \\ b \"c /* d ( e [ f ; g</p>",
        "<p>{n} don't \"x\" \\ ${n} <b>y</b></p>",
        "<div>\n    <p>a \"b</p>\n    <p>c\" d</p>\n  </div>",
        "<p>=x <b>y</b>= z</p>",
        "<div>\n    <p>x</p>\n    it's\n    two lines\n  </div>",
    ];
    for body in bodies {
        let src = format!(
            "module x\n\npub component C(props: {{ n: number }}) {{\n  let n = props.n\n  return {body}\n}}\n"
        );
        let before = emit_ts(&src).unwrap_or_else(|| panic!("emits: {src}"));
        let out = fmt(&src);
        let after = emit_ts(&out).unwrap_or_else(|| panic!("formatted source emits:\n{out}"));
        assert_eq!(before, after, "formatting changed what `{body}` emits:\n{out}");
        assert_eq!(fmt(&out), out, "format of `{body}` is not stable");
        assert_stream_preserved(body, &src, &out);
    }
}

/// G321: top-level text across lines is one child, and stays one through
/// formatting.
#[test]
fn top_level_multi_line_text_formats_to_one_child() {
    let src = "module x\n\npub const X: Component = <div>a\nb</div>\n";
    let out = fmt(src);
    assert_eq!(emit_ts(src), emit_ts(&out), "{out}");
    assert_eq!(fmt(&out), out);
}

/// Q2 rule 4: a comment among JSX children is a comment-only child. Its
/// canonical form is `{`, the comment, `}`, one per line; it emits nothing,
/// and formatting keeps it where it was written, above the child after it.
#[test]
fn a_comment_only_child_round_trips() {
    let canonical = "module x\n\npub component C(props: { n: number }) {\n  return <div>\n    {\n      // note\n    }\n    <p>x</p>\n    {\n      // trailing\n    }\n  </div>\n}\n";
    assert_eq!(fmt(canonical), canonical);
    assert_stream_preserved("comment child", canonical, canonical);

    let cases = [
        (
            "module x\n\npub component C(props: { n: number }) {\n  return <div>{ // note\n  }<p>x</p></div>\n}\n",
            "module x\n\npub component C(props: { n: number }) {\n  return <div>\n    {\n      // note\n    }\n    <p>x</p>\n  </div>\n}\n",
        ),
        // No element child: the comment still needs lines of its own.
        (
            "module x\n\npub component C(props: { n: number }) {\n  return <p>a{ // note\n  }b</p>\n}\n",
            "module x\n\npub component C(props: { n: number }) {\n  return <p>\n    a\n    {\n      // note\n    }\n    b\n  </p>\n}\n",
        ),
        // Two comments in one child stay together, in order.
        (
            "module x\n\npub component C(props: { n: number }) {\n  return <div>\n    {\n    // one\n    // two\n    }\n    <p>x</p>\n  </div>\n}\n",
            "module x\n\npub component C(props: { n: number }) {\n  return <div>\n    {\n      // one\n      // two\n    }\n    <p>x</p>\n  </div>\n}\n",
        ),
    ];
    for (src, want) in cases {
        let out = fmt(src);
        assert_eq!(out, want, "layout of:\n{src}");
        assert_stream_preserved("comment child", src, &out);
        assert_eq!(emit_ts(src), emit_ts(&out), "emitted TypeScript changed for:\n{src}");
        assert_eq!(fmt(&out), out, "not a fixed point:\n{out}");
    }
}

/// Every G324 member-chain case below goes through the same four checks: the
/// layout is the one written down, the literal/comment stream is unchanged,
/// the emitted TypeScript is byte-identical, and the output is a fixed point.
fn assert_chain_layout(src: &str, want: &str) {
    let out = fmt(src);
    assert_eq!(out, want, "layout of:\n{src}");
    assert_stream_preserved("member chain", src, &out);
    let before = emit_ts(src).unwrap_or_else(|| panic!("source emits:\n{src}"));
    let after = emit_ts(&out).unwrap_or_else(|| panic!("formatted source emits:\n{out}"));
    assert_eq!(before, after, "emitted TypeScript changed for:\n{src}");
    assert_eq!(fmt(&out), out, "not a fixed point:\n{out}");
}

/// A comment in a gap of a member/call chain breaks the chain one segment per
/// line, the dot leading and indented one level, with the comment above the
/// line of the segment it falls in (G324, record 86). The formatter used to
/// print the chain on one line and put the comment below the statement, or
/// inside the next argument list, and either result was a fixed point.
#[test]
fn a_comment_in_a_member_chain_stays_above_its_segment() {
    let canonical = "module m\n\npub fn f(s: string) -> number {\n  return s\n    .trim()\n    // then count\n    .length\n}\n";
    // Already canonical: a fixed point.
    assert_chain_layout(canonical, canonical);
    // The comment at the end of a line moves above the segment that follows.
    assert_chain_layout(
        "module m\n\npub fn f(s: string) -> number {\n  return s.trim() // then count\n    .length\n}\n",
        canonical,
    );
    // Between the head and the first segment: above `.trim()`, never inside
    // its empty argument list.
    let head = "module m\n\npub fn f(s: string) -> string {\n  return s\n    // trim it\n    .trim()\n}\n";
    assert_chain_layout(head, head);
    // Between `.` and the name: above that segment.
    assert_chain_layout(
        "module m\n\npub fn f(s: string) -> string {\n  return s.\n    // trim it\n    trim()\n}\n",
        head,
    );
    // A call with type arguments: the gap before `<` is the segment's.
    assert_chain_layout(
        "module m\n\npub fn f(s: string) -> Result<number, string> {\n  return json.parse // read it\n    <number>(s)\n}\n",
        "module m\n\npub fn f(s: string) -> Result<number, string> {\n  return json\n    // read it\n    .parse<number>(s)\n}\n",
    );
    // When the chain breaks, every segment takes a line, not only the one
    // with the comment.
    assert_chain_layout(
        "module m\n\npub fn f(s: string) -> number {\n  let n = s.trim().toUpperCase() // count it\n    .length\n  return n\n}\n",
        "module m\n\npub fn f(s: string) -> number {\n  let n = s\n    .trim()\n    .toUpperCase()\n    // count it\n    .length\n  return n\n}\n",
    );
}

/// `?.` leads its segment as `.` does, and a `?` stays on the line of the
/// segment it follows. A comment before the `?` goes above that segment.
#[test]
fn a_commented_chain_keeps_optional_and_try_segments() {
    let optional = "module m\n\npub fn f(o: { a: { b: string } }) -> number {\n  return o\n    ?.a\n    // then b\n    ?.b\n    .length\n}\n";
    assert_chain_layout(optional, optional);
    assert_chain_layout(
        "module m\n\npub fn f(o: { a: { b: string } }) -> number {\n  return o?.a // then b\n    ?.b.length\n}\n",
        optional,
    );

    let tried = "module m\n\nfn g(s: string) -> Result<string, string> {\n  return Ok(s)\n}\n\npub fn f(s: { v: string }) -> Result<number, string> {\n  let n = s\n    .v\n    // checked\n    .trim()?\n    .length\n  return Ok(n)\n}\n";
    assert_chain_layout(tried, tried);
    // A comment before a `?` that comes before the segment's first call goes
    // above that segment.
    assert_chain_layout(
        "module m\n\npub fn f(s: { v: Result<string, string> }) -> Result<number, string> {\n  let n = s.v // checked\n    ?\n    .trim().length\n  return Ok(n)\n}\n",
        "module m\n\npub fn f(s: { v: Result<string, string> }) -> Result<number, string> {\n  let n = s\n    // checked\n    .v?\n    .trim()\n    .length\n  return Ok(n)\n}\n",
    );
}

/// A comment inside an argument list or a lambda body belongs to that list or
/// body, which places it already; the chain around it stays on one line. Each
/// source below is a fixed point of the 0.1.135 formatter and stays one.
#[test]
fn a_comment_inside_a_chain_argument_does_not_break_the_chain() {
    let fixed_points = [
        "module m\n\npub fn f(s: string) -> number {\n  return s.split(\n    // on commas\n    \",\",\n  ).length\n}\n",
        "module m\n\npub fn f(xs: Array<string>) -> number {\n  return xs.filter(\n    fn(x) {\n      // keep the long ones\n      return x.length > 2\n    },\n  ).length\n}\n",
        "module m\n\npub fn f(s: string) -> string {\n  return s.slice(\n    0,\n    // up to here\n    2,\n  ).trim()\n}\n",
    ];
    for src in fixed_points {
        assert_eq!(fmt(src), src, "a 0.1.135 fixed point is still one");
    }
}

/// A chain inside an argument breaks on its own; the chain whose argument list
/// holds it does not.
#[test]
fn a_commented_chain_nested_in_an_argument_breaks_alone() {
    assert_chain_layout(
        "module m\n\nfn g(n: number) -> number {\n  return n\n}\n\npub fn f(s: string) -> number {\n  return g(s.trim() // then count\n    .length).toFixed(1).length\n}\n",
        "module m\n\nfn g(n: number) -> number {\n  return n\n}\n\npub fn f(s: string) -> number {\n  return g(\n    s\n      .trim()\n      // then count\n      .length,\n  ).toFixed(1).length\n}\n",
    );
    // Inside a lambda body that is itself an argument of a chain.
    assert_chain_layout(
        "module m\n\npub fn f(xs: Array<string>) -> number {\n  return xs.map(fn(x) {\n    return x.trim() // count it\n      .length\n  }).length\n}\n",
        "module m\n\npub fn f(xs: Array<string>) -> number {\n  return xs.map(\n    fn(x) {\n      return x\n        .trim()\n        // count it\n        .length\n    },\n  ).length\n}\n",
    );
}

/// What `format_module` refuses `src` with. Panics when it formats.
fn refusal(src: &str) -> glyph_formatter::Refusal {
    let (m, comments) = glyph_parser::parse_with_comments(src);
    match format_module(&m.expect("parse"), &comments, src) {
        Ok(out) => panic!("glyph fmt formatted it instead of refusing:\n{src}\n--- output ---\n{out}"),
        Err(r) => r,
    }
}

/// `src` with every comment blanked to spaces, newlines kept.
fn without_comments(src: &str) -> String {
    let spans: Vec<glyph_lexer::Span> = comments(src).iter().map(|c| c.span).collect();
    blank_spans(src, &spans)
}

/// `src` is refused for the comment on `line` with `message`, and formats
/// once its comments are removed: the refusal is about a comment's place and
/// nothing else (record 86).
fn assert_refused(src: &str, line: u32, message: &str) {
    let r = refusal(src);
    assert_eq!(r.message, message, "message for:\n{src}");
    assert_eq!(r.line, line, "line for:\n{src}");
    assert_eq!(r.to_string(), format!("line {line}: {message}"));
    let bare = without_comments(src);
    let (m, cs) = glyph_parser::parse_with_comments(&bare);
    assert!(cs.is_empty());
    if let Err(r) = format_module(&m.expect("parse without comments"), &cs, &bare) {
        panic!("refused with no comment in it: {r}\n{bare}");
    }
}

/// A comment where the canonical layout has no place is refused, not moved
/// (D14, G324, records 86 and 95). Each shape here was moved by 0.1.136:
/// below the statement, or into the next argument list, after a literal it
/// was written before. The refusal comes from one rule, checked where
/// comments are flushed: a pending comment that starts before the gap a flush
/// owns escaped an inner construct, and one still pending when its statement,
/// arm, item or declaration ends had no gap at all.
#[test]
fn a_comment_with_no_canonical_place_is_refused() {
    let cases: &[(&str, u32, &str)] = &[
        // p09: after a segment's first argument list, before a later `?`.
        // The comment on line 8 is before a segment, which the layout
        // places; the one on line 10 is refused.
        (
            "module m\n\nfn g(s: string) -> Result<string, string> {\n  return Ok(s)\n}\n\npub fn f(s: { v: string }) -> Result<number, string> {\n  let n = g(s.v)? // then try\n    .length\n  let m = s.v.trim() // then try\n    ?\n    .length\n  return Ok(n + m)\n}\n",
            10,
            "comment after the arguments of `.trim` in a member chain has no canonical place; move it above the line of `.trim`",
        ),
        // p08: inside an index.
        (
            "module m\n\npub fn f(xs: Array<number>) -> number {\n  return xs[\n    // first\n    0\n  ].toFixed(1).length\n}\n",
            5,
            "comment inside an index expression has no canonical place; move it above the statement",
        ),
        // head_idx_mixed (record 96): inside an index, mixed with a
        // placeable comment.
        (
            "module m\n\npub fn f(xs: Array<string>) -> number {\n  return xs[\n    // first\n    0\n  ]\n    // then\n    .length\n}\n",
            5,
            "comment inside an index expression has no canonical place; move it above the statement",
        ),
        // Inside a unary operand.
        (
            "module m\n\npub fn f(b: bool) -> bool {\n  return ! // negate\n    b\n}\n",
            4,
            "comment between `!` and its operand has no canonical place; move it above the statement",
        ),
        // head_paren_unary (record 96): a unary operand in a chain's head.
        (
            "module m\n\npub fn f(b: bool) -> string {\n  return (! // negate\n    b)\n    // then\n    .toString()\n}\n",
            4,
            "comment between `!` and its operand has no canonical place; move it above the statement",
        ),
        // Inside an `await` operand.
        (
            "module m\n\nasync fn load() -> number {\n  return 1\n}\n\npub async fn f() -> number {\n  let n = await // the load\n    load()\n  return n\n}\n",
            8,
            "comment between `await` and its operand has no canonical place; move it above the statement",
        ),
        // In a type annotation.
        (
            "module m\n\npub fn f() -> number {\n  let n: // a count\n    number = 1\n  return n\n}\n",
            4,
            "comment in the type annotation of `let n` has no canonical place; move it above the statement",
        ),
        // In a parameter's type annotation.
        (
            "module m\n\npub fn f(\n  n: // a count\n    number,\n) -> number {\n  return n\n}\n",
            4,
            "comment inside the type of parameter `n` has no canonical place; move it above the parameter `n`",
        ),
        // In a generic type argument.
        (
            "module m\n\npub fn f() -> number {\n  let xs: Array<\n    // of counts\n    number\n  > = []\n  return xs.length\n}\n",
            5,
            "comment inside the type arguments of `Array` has no canonical place; move it above the statement",
        ),
        // In a qualified pattern path.
        (
            "module m\n\npub fn f(c: number) -> number {\n  return match c {\n    C.\n      // c\n      Red => 1,\n    else => 2,\n  }\n}\n",
            6,
            "comment inside the pattern `C.Red` has no canonical place; move it above the match arm",
        ),
        // A placeable gap outside a block, where D1 allows no line break.
        (
            "module m\n\nfn g(s: string) -> string {\n  return s\n}\n\nconst n = g(\n  \"a\"\n    // trim it\n    .trim(),\n)\n",
            9,
            "comment before `.trim` in a member chain that cannot break outside a block, where a line break would end the statement (D1) has no canonical place; move it above the declaration of `n`",
        ),
    ];
    for &(src, line, message) in cases {
        assert_refused(src, line, message);
    }
}

/// The refusal replaces 0.1.136's fallback, which printed these chains on
/// one line and moved their comments (records 95 and 96). Each is refused
/// now, and what 0.1.136 printed for it is a fixed point still: a comment it
/// placed somewhere legal stays where it is, so no 0.1.136 fixed point is
/// refused.
#[test]
fn what_the_earlier_fallback_printed_is_still_a_fixed_point() {
    let cases = [
        // head_idx_mixed (record 96).
        (
            "module m\n\npub fn f(xs: Array<string>) -> number {\n  return xs[\n    // first\n    0\n  ]\n    // then\n    .length\n}\n",
            "module m\n\npub fn f(xs: Array<string>) -> number {\n  return xs[0].length\n  // first\n  // then\n}\n",
        ),
        // idx_mixed (record 96).
        (
            "module m\n\npub fn f(s: string) -> string {\n  return s\n    // a\n    .split(\",\")[\n      // inside index\n      0\n    ]\n    .trim()\n}\n",
            "module m\n\npub fn f(s: string) -> string {\n  return s.split(\n    // a\n    \",\",\n  )[0].trim(\n    // inside index\n  )\n}\n",
        ),
        // head_paren_unary (record 96).
        (
            "module m\n\npub fn f(b: boolean) -> string {\n  return (! // negate\n    b)\n    // then\n    .toString()\n}\n",
            "module m\n\npub fn f(b: boolean) -> string {\n  return (!b).toString(\n    // negate\n    // then\n  )\n}\n",
        ),
    ];
    for (src, earlier) in cases {
        refusal(src);
        assert_eq!(fmt(earlier), earlier, "0.1.136's output is no longer a fixed point");
    }
}

/// What a source that 0.1.238 read as one member chain is under D104.
enum UnderD104 {
    /// The parse fails with this code.
    Refused(&'static str),
    /// It parses, and the checker reports exactly these codes.
    Parses(&'static [&'static str]),
}

/// D104 (G806, record 284a): a `(` or `[` that begins a line starts a new
/// expression, so it is never a link of the chain on the line above. Each row
/// was a chain with a comment the layout had no place for, and the formatter
/// refused it (records 86, 95 and 96). Now each is another program: an E0269
/// discarded value, a parse error, or two expressions the formatter lays out
/// with every literal and comment kept. None is a formatter refusal any more.
/// The 0.1.136 outputs of p04, p05 and p13 have no opener at a line start and
/// stay fixed points.
#[test]
fn a_line_that_begins_with_an_opener_is_not_a_chain_link() {
    use UnderD104::{Parses, Refused};
    let rows: &[(&str, &str, UnderD104)] = &[
        (
            "p01",
            "module m\n\npub fn f(s: string) -> string {\n  let a = s\n    .split(\",\")\n    // first field\n    [0]\n  return a\n}\n",
            Refused("E0269"),
        ),
        (
            "p02",
            "module m\n\npub fn f(s: string) -> string {\n  let a = s.split(\",\") // first field\n    [0]\n  return a\n}\n",
            Refused("E0269"),
        ),
        (
            "p04",
            "module m\n\npub fn f(s: string) -> number {\n  let a = s\n    .split(\",\")\n    // first field\n    [0]\n    // then count\n    .length\n  return a\n}\n",
            Refused("E0269"),
        ),
        (
            "p04, the placeable comment first",
            "module m\n\npub fn f(s: string) -> number {\n  let a = s\n    // split it\n    .split(\",\")\n    // first field\n    [0]\n  return a.length\n}\n",
            Refused("E0269"),
        ),
        (
            "p03",
            "module m\n\nfn g(x: string) -> string {\n  return x\n}\n\npub fn f(s: string) -> number {\n  let a = g // call it\n    (\"x\").length\n  return a\n}\n",
            Refused("E0269"),
        ),
        (
            "p05",
            "module m\n\nfn g(x: string) -> string {\n  return x\n}\n\npub fn f(s: string) -> number {\n  let a = g // call it\n    (\"x\")\n    // then count\n    .length\n  return a\n}\n",
            Refused("E0269"),
        ),
        (
            "a call after a segment's arguments",
            "module m\n\npub fn f(s: { g: fn() -> fn(n: number) -> number }) -> number {\n  return s\n    .g() // then call\n    (1)\n}\n",
            Parses(&["E0204"]),
        ),
        (
            "an index after a segment's index",
            "module m\n\npub fn f(t: { rows: Array<Array<number>> }) -> number {\n  return t\n    .rows[0] // the first row\n    [1]\n}\n",
            Parses(&["E0204", "E0204"]),
        ),
        // A generic call's `(` on the next line is refused at the `(`
        // (G813), where it used to parse as a comparison the checker then
        // refused with E0228.
        (
            "p13",
            "module m\n\npub fn f(s: string) -> Result<number, string> {\n  return json.parse<number> // read it\n    (s)\n}\n",
            Refused("E0002"),
        ),
        (
            "an argument list after a name",
            "module m\n\npub fn f(s: string) -> string {\n  return s.trim\n    // trim it\n    ()\n}\n",
            Refused("E0003"),
        ),
    ];
    for (label, src, want) in rows {
        let (m, cs) = glyph_parser::parse_with_comments(src);
        match (want, m) {
            (Refused(code), Err(e)) => assert_eq!(e.code(), *code, "{label}: {e:?}"),
            (Refused(code), Ok(_)) => panic!("{label}: parses, expected {code}"),
            (Parses(_), Err(e)) => panic!("{label}: does not parse: {e:?}"),
            (Parses(codes), Ok(m)) => {
                let got = type_error_codes(src).expect("parses");
                assert_eq!(got, *codes, "{label}: checker codes");
                let out = match format_module(&m, &cs, src) {
                    Ok(out) => out,
                    Err(r) => panic!("{label}: the formatter refused it: {r}"),
                };
                assert_eq!(fmt(&out), out, "{label}: not a fixed point");
                assert_stream_preserved(label, src, &out);
            }
        }
    }
    for earlier in [
        "module m\n\npub fn f(s: string) -> number {\n  let a = s.split(\",\")[0].length\n  // first field\n\n  // then count\n\n  return a\n}\n",
        "module m\n\nfn g(x: string) -> string {\n  return x\n}\n\npub fn f(s: string) -> number {\n  let a = g(\n    // call it\n    \"x\",\n  ).length\n  // then count\n\n  return a\n}\n",
        "module m\n\npub fn f(s: string) -> Result<number, string> {\n  return json.parse<number>(\n    // read it\n    s,\n  )\n}\n",
    ] {
        assert_eq!(fmt(earlier), earlier, "0.1.136's output is no longer a fixed point");
    }
}

/// `examples/`, `catches/` and the fuzz seeds never refuse (record 86 Q1,
/// rule 3). They are the files a reader copies a style from, so a refusal in
/// one of them is either a comment the layout should place or a refusal that
/// is wrong, and either is a finding.
#[test]
fn no_example_catch_or_seed_is_refused() {
    let catches: PathBuf = [env!("CARGO_MANIFEST_DIR"), "..", "..", "..", "catches"]
        .iter()
        .collect();
    let mut files = seed_files();
    glyph_files(&examples_dir(), &mut files);
    glyph_files(&catches, &mut files);
    let mut checked = 0;
    for f in &files {
        let src = fs::read_to_string(f).unwrap();
        let (m, cs) = glyph_parser::parse_with_comments(&src);
        let Ok(m) = m else {
            continue;
        };
        if let Err(r) = format_module(&m, &cs, &src) {
            panic!("{}: glyph fmt refuses it: {r}", f.display());
        }
        checked += 1;
    }
    assert!(checked > 200, "only {checked} files were checked");
}

/// `parse(fmt(src))` is `parse(src)` on every seed, example and catch: the
/// formatter changes layout, never the program (record 96 (b)). Text
/// idempotence is blind to a first pass that changes the program into one
/// that is itself a fixed point; G335 and G338 were both that.
#[test]
fn formatting_never_changes_the_ast_of_the_corpus() {
    let catches: PathBuf = [env!("CARGO_MANIFEST_DIR"), "..", "..", "..", "catches"]
        .iter()
        .collect();
    let mut files = seed_files();
    glyph_files(&examples_dir(), &mut files);
    glyph_files(&catches, &mut files);
    let mut checked = 0;
    for f in &files {
        let src = fs::read_to_string(f).unwrap();
        let Ok(m) = glyph_parser::parse(&src) else {
            continue;
        };
        assert_same_program(&f.display().to_string(), &m, &src);
        checked += 1;
    }
    assert!(checked > 200, "only {checked} files were checked");
}

/// The formatted `src` parses to the module `m` does, spans and the layout
/// choices in `ast_shape` aside.
fn assert_same_program(label: &str, m: &glyph_ast::Module, src: &str) {
    let once = format_module(m, &comments(src), src)
        .unwrap_or_else(|r| panic!("{label}: glyph fmt refused it: {r}"));
    let reparsed = glyph_parser::parse(&once)
        .unwrap_or_else(|e| panic!("{label}: formatted output does not parse: {e:?}\n{once}"));
    assert_eq!(
        ast_shape::shape(m),
        ast_shape::shape(&reparsed),
        "{label}: glyph fmt changed the program\n--- source ---\n{src}\n--- output ---\n{once}"
    );
}

/// The declarations the `?` cases below share: a `Result` of a record with a
/// method, of an array, of a function and of another `Result`.
const TRY_PRELUDE: &str = "module m\n\ntype Job = { run: fn() -> number }\n\nfn load() -> Result<Job, string> {\n  return Ok({ run: fn() { return 1 } })\n}\n\nfn g() -> Result<Array<number>, string> {\n  return Ok([1])\n}\n\nfn h() -> Result<fn(n: number) -> number, string> {\n  return Ok(fn(n) { return n })\n}\n\nfn k() -> Result<Result<string, string>, string> {\n  return Ok(Ok(\"a\"))\n}\n\n";

/// `pub fn f` around `body`, after the shared declarations.
fn try_program(body: &str) -> String {
    format!("{TRY_PRELUDE}pub fn f() -> Result<number, string> {{\n{body}}}\n")
}

/// `src` formats to `want`, which is a fixed point, parses to the same
/// program, emits the same TypeScript and keeps the literal/comment stream.
fn assert_formats_to(src: &str, want: &str) {
    let out = fmt(src);
    assert_eq!(out, want, "layout of:\n{src}");
    let m = glyph_parser::parse(src).expect("source parses");
    assert_same_program("case", &m, src);
    assert_stream_preserved("case", src, &out);
    // A source the emitter refuses stays refused, for the same reason.
    assert_eq!(emit_ts(src), emit_ts(&out), "emitted TypeScript changed for:\n{src}");
    assert_eq!(emit_code(src), emit_code(&out), "emit error changed for:\n{src}");
    assert_eq!(fmt(&out), out, "not a fixed point:\n{out}");
}

/// The emitter's error code for `src`, `None` when it emits.
fn emit_code(src: &str) -> Option<String> {
    let m = glyph_parser::parse(src).ok()?;
    let syms = glyph_resolver::collect_module_symbols(&m).ok()?;
    let prelude = glyph_resolver::build_prelude();
    let (resolved, _re) = glyph_resolver::resolve_module(&m, syms, &prelude);
    let (tm, _te) = glyph_typechecker::assign_types(&m, &resolved, &prelude);
    glyph_emit::emit_module(&m, &resolved, &tm, &prelude, glyph_emit::EmitContext::single())
        .err()
        .map(|e| e.code().to_string())
}

/// `glyph fmt` never writes a `(` around `e?` that the source did not need
/// (G335, record 96). Inside braces a line opening with `(` continues the one
/// above, so `let a = 1` then `(load()?).run()` reads as `1(load()?).run()`.
#[test]
fn a_try_at_the_start_of_a_statement_keeps_its_chain_layout() {
    let canonical = try_program("  let a = 1\n  load()?\n    .run()\n  return Ok(a)\n");
    assert_formats_to(&canonical, &canonical);
    // `?.` leads its line the same way.
    let optional = try_program("  let a = 1\n  load()?\n    ?.run()\n  return Ok(a)\n");
    assert_formats_to(&optional, &optional);
    // Every segment takes a line once the chain breaks, as G324's layout does.
    let longer = try_program("  let a = 1\n  load()?\n    .run()\n    .toFixed(1)\n  return Ok(a)\n");
    assert_formats_to(&longer, &longer);
    // A source that spelled the parentheses, first in its block, gets the
    // chain layout too: the parenthesized spelling is what moves meaning
    // when a line is added above it.
    assert_formats_to(
        &try_program("  (load()?).run()\n  return Ok(1)\n"),
        &try_program("  load()?\n    .run()\n  return Ok(1)\n"),
    );
    // A `?` deeper in the chain: the whole chain breaks.
    assert_formats_to(
        &format!("{TRY_PRELUDE}pub fn f(o: {{ load: fn() -> Result<Job, string> }}) -> Result<number, string> {{\n  (o.load()?).run()\n  return Ok(1)\n}}\n"),
        &format!("{TRY_PRELUDE}pub fn f(o: {{ load: fn() -> Result<Job, string> }}) -> Result<number, string> {{\n  o\n    .load()?\n    .run()\n  return Ok(1)\n}}\n"),
    );
}

/// Before `(`, `[` or `?` the `?` needs no parentheses at all: `e?(x)`,
/// `e?[0]`, and `e? ?`, two postfix `?` a space apart, since `??` always
/// takes a right operand (record 96). Before `.` away from the start of a
/// statement the parentheses stay: `e?.f` is optional chaining.
#[test]
fn a_try_before_a_call_an_index_or_a_try_is_written_bare() {
    assert_formats_to(
        &try_program("  let b = (g()?)[0]\n  let c = (h()?)(2)\n  let d = (k()?)?\n  return Ok(b + c + d.length)\n"),
        &try_program("  let b = g()?[0]\n  let c = h()?(2)\n  let d = k()? ?\n  return Ok(b + c + d.length)\n"),
    );
    let kept = try_program("  let x = (load()?).run()\n  let y = (k()? ?).length\n  return Ok(x + y)\n");
    assert_formats_to(&kept, &kept);
    // The bare spellings are fixed points, statement start included.
    let bare = try_program("  let a = 1\n  let b = g()?[0]\n  h()?(2)\n  return Ok(a + b)\n");
    assert_formats_to(&bare, &bare);
}

/// A tagged union's `where` refinement is printed on its own line after the
/// last variant, at the variants' indent, and still draws E0300 (G338,
/// record 97). The printer used to return before the refinement, so `fmt`
/// turned a refused program into one that checked clean.
#[test]
fn a_union_keeps_its_where_refinement() {
    let canonical = "module m\n\npub type Salary =\n  | A\n  | B\n  where value >= 1\n";
    assert_formats_to("module m\n\npub type Salary = A | B where value >= 1\n", canonical);
    assert_formats_to(canonical, canonical);
    assert_eq!(emit_code(canonical).as_deref(), Some("E0300"));
    // Generic, with a payload, and with a comment above a variant.
    let generic = "module m\n\npub type Box<T> =\n  // the empty one\n  | Empty\n  | Full(T)\n  where value != null\n";
    assert_formats_to(generic, generic);
}

/// The AST oracle on G338's first input. 0.1.137 printed the union without
/// its refinement, a fixed point that checked clean where the source drew
/// E0300; only comparing the parses could see it (record 97).
#[test]
fn the_ast_oracle_sees_g338_change_the_program() {
    let src = "module m\n\npub type Salary = A | B where value >= 1\n";
    let m = glyph_parser::parse(src).expect("parses");
    assert_same_program("G338", &m, src);
}

/// The AST oracle on G335's first input. 0.1.137 printed `(load()?).run()`
/// after `let a = 1`, a fixed point that reads as `1(load()?).run()`
/// (record 96).
#[test]
fn the_ast_oracle_sees_g335_change_the_program() {
    let src = try_program("  let a = 1\n  load()?\n    .run()\n  return Ok(a)\n");
    let m = glyph_parser::parse(&src).expect("parses");
    assert_same_program("G335", &m, &src);
}

/// A chain with two `?` in a row places its comments with the segment
/// layout, now that `? ?` is spellable (record 97 Q4). 0.1.137 refused both
/// shapes, and 0.1.136 moved each comment into an argument list or below it.
/// What 0.1.136 printed, a fixed point of 0.1.137 too, is reprinted with
/// `? ?` in place of `((e?)?)`; its comment stays where 0.1.136 put it.
#[test]
fn a_chain_with_two_tries_in_a_row_places_its_comments() {
    let boxed = "module m\n\ntype Box = { f: fn() -> Result<Result<string, string>, string> }\n\n";
    let returning = "module m\n\nfn g() -> Result<Result<string, string>, string> {\n  return Ok(Ok(\"a\"))\n}\n\n";
    // qq_seg (record 96): the comment above the segment holding `? ?`.
    assert_formats_to(
        &format!("{boxed}pub fn f(b: Box) -> Result<number, string> {{\n  return Ok(b\n    // c\n    .f()?\n    ?\n    .length)\n}}\n"),
        &format!("{boxed}pub fn f(b: Box) -> Result<number, string> {{\n  return Ok(\n    b\n      // c\n      .f()? ?\n      .length,\n  )\n}}\n"),
    );
    // qq_head (record 96): `? ?` in the head's links, the comment above the
    // segment after it.
    assert_formats_to(
        &format!("{returning}pub fn f() -> Result<number, string> {{\n  return Ok(g()?\n    ?\n    // c\n    .length)\n}}\n"),
        &format!("{returning}pub fn f() -> Result<number, string> {{\n  return Ok(\n    g()? ?\n      // c\n      .length,\n  )\n}}\n"),
    );
    // What 0.1.136 printed for each.
    assert_formats_to(
        &format!("{boxed}pub fn f(b: Box) -> Result<number, string> {{\n  return Ok(\n    ((b.f(\n      // c\n    )?)?).length,\n  )\n}}\n"),
        &format!("{boxed}pub fn f(b: Box) -> Result<number, string> {{\n  return Ok(\n    (b.f(\n      // c\n    )? ?).length,\n  )\n}}\n"),
    );
    assert_formats_to(
        &format!("{returning}pub fn f() -> Result<number, string> {{\n  return Ok(\n    ((g()?)?).length,\n    // c\n  )\n}}\n"),
        &format!("{returning}pub fn f() -> Result<number, string> {{\n  return Ok(\n    (g()? ?).length,\n    // c\n  )\n}}\n"),
    );
}

/// `glyph fmt` never writes two top-level items on one line (G379, record
/// 246), which the parser refuses as E0013. Every item kind, with a trailing
/// comment after several of them, is formatted, re-parsed and formatted
/// again, and each item's first line in the output is one the parser starts
/// a new item on.
#[test]
fn fmt_never_puts_two_top_level_items_on_one_line() {
    let src = "module m\n\nimport std/io\nimport std/json as j\n\n@doc \"a\"\n@example a() == 1\npub fn a() -> int { return 1 } // after a\nfn b() -> int {\n  return 2\n}\npub async fn c() -> void {\n}\ntype A = int where value > 0 // after A\npub type B = { k: int }\nresource type H = { fd: int }\nconst X: int = 1 // after X\npub const Y: int = 2\npub interface I { n: int }\ncomponent C() -> Component { return <div></div> }\npub fn d() -> void {\n  io.print(j.stringify(X))\n}\n";
    let once = fmt(src);
    if let Err(e) = glyph_parser::parse(&once) {
        panic!("fmt wrote a form the parser refuses: {e:?}\n{once}");
    }
    assert_eq!(fmt(&once), once, "not a fixed point");
    let heads = [
        "import ", "@", "pub fn ", "fn ", "pub async fn ", "type ", "pub type ",
        "resource type ", "const ", "pub const ", "pub interface ", "component ",
    ];
    for line in once.lines() {
        // A line holds one item: no second head after the first word.
        if heads.iter().any(|h| line.starts_with(h)) {
            for h in ["} pub ", "} fn ", "} type ", "} const ", "} component ", "} interface ", "} import ", "} @"] {
                assert!(!line.contains(h), "two items on one line: {line}\n{once}");
            }
        }
    }
    for name in ["pub fn a", "fn b", "pub async fn c", "type A", "pub type B", "resource type H", "const X", "pub const Y", "pub interface I", "component C", "pub fn d", "import std/io", "import std/json", "@doc", "@example"] {
        assert!(
            once.lines().any(|l| l.starts_with(name)),
            "`{name}` does not start a line:\n{once}"
        );
    }
}
