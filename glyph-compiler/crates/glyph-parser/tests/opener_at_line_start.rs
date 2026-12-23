//! D104 (G806, record 284): a call's `(` and an index's `[` stand on the line
//! of what they apply to. A `(` or `[` that begins a line starts a new
//! expression, and such a line whose value nothing uses is E0269.
//!
//! The lexer drops newlines inside braces (D1), so before D104 `let v = xs`
//! followed by `[0]` indexed `xs`, and a block could not end in `(d + 1) * 2`
//! after a `let`: it called the value on the line above.

use glyph_ast::{Decl, Expr, Stmt};
use glyph_parser::parse;

fn body(src: &str) -> Vec<Stmt> {
    let m = parse(src).unwrap_or_else(|e| panic!("refused: {e:?}\n{src}"));
    m.items
        .into_iter()
        .find_map(|d| match d {
            Decl::Fn(f) => Some(f.body.stmts),
            _ => None,
        })
        .expect("a fn")
}

fn refused(src: &str, covered: &str) {
    match parse(src) {
        Ok(_) => panic!("parsed, expected E0269:\n{src}"),
        Err(e) => {
            assert_eq!(e.code(), "E0269", "{e:?}\n{src}");
            let span = e.span();
            assert_eq!(&src[span.start as usize..span.end as usize], covered, "{e:?}");
            assert_eq!(
                e.help().expect("help"),
                "To call or index the line above, put the `(` or `[` on that line. To keep it a separate expression, use its value."
            );
        }
    }
}

#[test]
fn a_block_can_end_in_a_parenthesized_or_bracketed_value() {
    let stmts = body("module m\n\nfn f(a: int, b: int) -> int {\n  let d = a - b\n  (d + 1) * 2\n}\n");
    assert_eq!(stmts.len(), 2);
    assert!(matches!(&stmts[1], Stmt::Expr(Expr::Binary { .. })), "{:?}", stmts[1]);
    let stmts = body("module m\n\nfn f(a: int) -> Array<int> {\n  let d = a\n  [d, 1]\n}\n");
    assert_eq!(stmts.len(), 2);
    assert!(matches!(&stmts[1], Stmt::Expr(Expr::Array { .. })), "{:?}", stmts[1]);
}

#[test]
fn a_discarded_value_on_such_a_line_is_e0269() {
    refused("module m\n\nfn f(xs: Array<int>) -> int {\n  let v = xs\n  [0]\n  return 1\n}\n", "[0]");
    refused("module m\n\nfn f(g: fn(n: int) -> int) -> int {\n  let v = g\n  (4)\n  return 1\n}\n", "(4)");
    // A `//` comment line between them is still a line break.
    refused("module m\n\nfn f(xs: Array<int>) -> int {\n  let v = xs\n  // first\n  [0]\n  return 1\n}\n", "[0]");
    // With no line above to continue, the value is still dropped.
    refused("module m\n\nfn f(a: int, b: int) -> int {\n  [a, b]\n  return a\n}\n", "[a, b]");
}

#[test]
fn a_call_or_an_await_on_such_a_line_runs_for_its_effect() {
    let stmts = body("module m\n\nfn f(s: string) -> void {\n  let a = s\n  (fn() -> void { return })()\n  [1, 2].map(fn(n: int) -> int { return n })\n  return\n}\n");
    assert_eq!(stmts.len(), 4);
    assert!(matches!(&stmts[1], Stmt::Expr(Expr::Call { .. })));
    assert!(matches!(&stmts[2], Stmt::Expr(Expr::Call { .. })));
}

#[test]
fn an_opener_on_the_same_line_and_a_chain_on_a_dot_are_unchanged() {
    let stmts = body("module m\n\nfn f(xs: Array<int>) -> int {\n  let a = xs[0]\n  let b = g(\n    1,\n  )\n  let c = xs\n    .map(fn(n: int) -> int { return n })\n  return a\n}\n");
    assert_eq!(stmts.len(), 4);
    assert!(matches!(&stmts[0], Stmt::Let(l) if matches!(l.value, Expr::Index { .. })));
    assert!(matches!(&stmts[1], Stmt::Let(l) if matches!(l.value, Expr::Call { .. })));
    assert!(matches!(&stmts[2], Stmt::Let(l) if matches!(l.value, Expr::Call { .. })));
}

/// `id<int>` with its `(` on the next line is not a call (D104), and the
/// parser says so at the `(` rather than reading a comparison the checker
/// then refuses as "`int` is a type, not a value" (G813).
#[test]
fn a_generic_call_whose_parenthesis_begins_the_next_line_is_not_a_call() {
    let src = "module m\n\nfn f(x: int) -> int {\n  let v = id<int>\n  (x)\n  return v\n}\n";
    let e = parse(src).expect_err("a split generic call is refused");
    assert_eq!(e.code(), "E0002");
    assert_eq!(e.to_string(), "this `(` begins a new line, so it does not call `id<int>` (D104)");
    assert_eq!(e.help().expect("help"), "Put the `(` on the line of the `>`: `id<int>(x)`.");
    assert_eq!(&src[e.span().start as usize..e.span().end as usize], "(");
    let stmts = body("module m\n\nfn f(x: int) -> int {\n  let v = id<int>(x)\n  return v\n}\n");
    assert!(matches!(&stmts[0], Stmt::Let(l) if matches!(l.value, Expr::Call { .. })));
}

/// Only contents that cannot be a value take the new E0002: a primitive type
/// name, a type application or a function type (record 289). A tight `<`
/// around anything that may be a value (a name, a variant, a constant, a user
/// type, a record type, `void`) parses as the comparison it was before G813;
/// a user type name is then E0228 in the checker, G813's open half.
#[test]
fn only_contents_that_cannot_be_a_value_name_the_line_break() {
    let at = |x: &str| format!("module m\n\nfn f(b: int) -> bool {{\n  let r = id<{x}>\n  (3)\n  return r\n}}\n");
    for x in ["int", "string", "number", "bool", "bigint", "unknown", "never", "Array<int>", "fn(int) -> int"] {
        let src = at(x);
        let e = parse(&src).expect_err(x);
        assert_eq!(e.to_string(), format!("this `(` begins a new line, so it does not call `id<{x}>` (D104)"), "{x}");
    }
    for x in ["b", "B", "Open", "Box", "void", "{ v: int }"] {
        let stmts = body(&at(x));
        assert!(matches!(&stmts[0], Stmt::Let(l) if matches!(l.value, Expr::Binary { .. })), "{x}: {:?}", stmts[0]);
    }
    let stmts = body("module m\n\nfn f(a: int, b: int, c: int) -> bool {\n  let v = a<b>\n    (c)\n  return v\n}\n");
    assert!(matches!(&stmts[0], Stmt::Let(l) if matches!(l.value, Expr::Binary { .. })), "{:?}", stmts[0]);
}

/// The two controls, and the comparisons a `<` can still be: a spaced
/// `a < b >` with `(c)` below parses as it did before G813, and type
/// arguments spread over lines are still a call.
#[test]
fn a_comparison_and_a_one_line_generic_call_are_unchanged() {
    let stmts = body("module m\n\nfn f(id: int, limit: int) -> bool {\n  let v = id < limit\n  return v\n}\n");
    assert!(matches!(&stmts[0], Stmt::Let(l) if matches!(l.value, Expr::Binary { .. })));
    let stmts = body("module m\n\nfn f(a: int, b: int, c: int) -> bool {\n  let v = a < b >\n    (c)\n  return v\n}\n");
    assert!(matches!(&stmts[0], Stmt::Let(l) if matches!(l.value, Expr::Binary { .. })), "{:?}", stmts[0]);
    let stmts = body("module m\n\nfn f(a: int, b: int, c: int) -> bool {\n  let v = a < b\n    > (c)\n  return v\n}\n");
    assert_eq!(stmts.len(), 2);
    let stmts = body("module m\n\nfn f(x: int) -> int {\n  let v = id<\n    int>(x)\n  return v\n}\n");
    assert!(matches!(&stmts[0], Stmt::Let(l) if matches!(l.value, Expr::Call { .. })));
}

/// A `(` or `[` that begins a line where the parser expected something else
/// keeps its message, and its help says why it is not a call or an index
/// (G813, D104).
#[test]
fn an_expected_token_refused_at_a_line_start_opener_names_d104() {
    let face = "This `{}` begins a new line, so it does not call or index the line above (D104); put it on that line.";
    for (src, opener, message) in [
        (
            "module m\n\nfn twice(n: int) -> int {\n  return n * 2\n}\n\npub fn f(xs: Array<int>) -> int {\n  return twice(xs\n    [0])\n}\n",
            '[',
            "expected `)`, found LBracket",
        ),
        (
            "module m\n\ntype Props = { f: fn(n: int) -> string }\n\npub component B(props: Props) {\n  return <p title={props.f\n    (1)}>hi</p>\n}\n",
            '(',
            "expected `}` (closing JSX attribute expression), found LParen",
        ),
    ] {
        let e = parse(src).expect_err("refused");
        assert_eq!(e.code(), "E0002");
        assert_eq!(e.to_string(), message);
        let help = e.help().expect("help");
        assert!(help.starts_with("Add the expected token."), "{help}");
        assert!(help.ends_with(&face.replace("{}", &opener.to_string())), "{help}");
    }
    // The same token on the line it applies to gets the plain help.
    let e = parse("module m\n\npub fn f(a: int) -> int {\n  let r = { (a): 1, }\n  return a\n}\n").expect_err("refused");
    assert!(e.to_string().ends_with("found LParen"), "{e}");
    assert!(!e.help().expect("help").contains("D104"));
}
