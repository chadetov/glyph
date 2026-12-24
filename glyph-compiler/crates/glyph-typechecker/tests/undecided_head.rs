//! G833: an application whose head is undecided is undecided at its
//! position.
//!
//! `infer_output<S>` (D28) lowers to an application of a head the checker has
//! no type for; the emitter hands it to `tsc`. A decided value compared
//! against it is neither accepted nor refused there, as against a bare `?`.
//! The positions beside it are still compared.

use glyph_resolver::{build_prelude, collect_module_symbols, resolve_module};
use glyph_typechecker::assign_types;

/// Each error as `(code, line)`, unused-name and unreachable-module warnings
/// left out.
fn codes(src: &str) -> Vec<(&'static str, usize)> {
    let m = glyph_parser::parse(src).expect("parse failed");
    let syms = collect_module_symbols(&m).unwrap();
    let prelude = build_prelude();
    let (resolved, _errs) = resolve_module(&m, syms, &prelude);
    assign_types(&m, &resolved, &prelude)
        .1
        .into_iter()
        .filter(|e| !matches!(e.code(), "E0107" | "E0112"))
        .map(|e| (e.code(), src[..e.span().start as usize].matches('\n').count() + 1))
        .collect()
}

/// The schema combinator shape, with the lambda returning `ok`, whose type is
/// written on the line above.
fn schema_program(ok_ty: &str) -> String {
    format!(
        "module main\n\n\
         type Issue = {{ message: string, }}\n\n\
         type Schema<T> = {{ name: string, parse: fn(input: unknown) -> Result<T, Array<Issue>> }}\n\n\
         pub fn object_schema<Shape: Record<string, Schema<unknown>>>(shape: Shape) -> Schema<infer_output<Shape>> {{\n  \
         let r: Record<string, unknown> = {{}}\n  \
         let ok: {ok_ty} = Ok(r)\n  \
         return {{\n    \
         name: \"object\",\n    \
         parse: fn(input) {{\n      \
         return ok\n    \
         }},\n  \
         }}\n\
         }}\n"
    )
}

#[test]
fn a_decided_value_in_an_infer_output_slot_is_not_refused() {
    // q4 of record 313a: E0204 against `?<Shape>` on 0.1.247, while `tsc`
    // accepts the emitted program.
    let src = schema_program("Result<Record<string, unknown>, Array<Issue>>");
    assert_eq!(codes(&src), vec![]);
}

#[test]
fn a_decided_position_beside_an_undecided_head_is_still_refused() {
    // The error type is decided on both sides, `string` against
    // `Array<Issue>`, so the return is refused there.
    let src = schema_program("Result<Record<string, unknown>, string>");
    assert_eq!(codes(&src), vec![("E0204", 12)]);
}
