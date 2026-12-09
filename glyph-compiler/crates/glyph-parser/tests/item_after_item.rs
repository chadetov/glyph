//! A top-level item that begins on the line where the item before it ended is
//! E0013 (G379, record 246), the code a statement gets for the same thing
//! inside a block (G370).
//!
//! `pub fn a() -> int { return 1 } pub fn b() -> int { return 2 }` parsed,
//! and `grep '^pub fn b'` missed `b`, which D1's greppability rationale says
//! cannot happen. An `import` followed by a declaration on its line was
//! E0002; it is E0013 now, so one code means one item per line.

use glyph_parser::{parse, ParseError};

/// Parse `src` and expect E0013 with its span on `token`, the first token of
/// the item that shares the line.
fn refused(src: &str, token: &str) -> ParseError {
    match parse(src) {
        Ok(_) => panic!("parsed, expected E0013:\n{src}"),
        Err(e) => {
            assert_eq!(e.code(), "E0013", "{e:?}\n{src}");
            let span = e.span();
            assert_eq!(&src[span.start as usize..span.end as usize], token, "{e:?}");
            e
        }
    }
}

fn accepted(src: &str) {
    if let Err(e) = parse(src) {
        panic!("refused: {e:?}\n{src}");
    }
}

fn help(e: &ParseError) -> String {
    e.help().expect("help").into_owned()
}

/// The message names the item before, the help names both.
fn names(e: &ParseError, before: &str, item: &str) {
    assert_eq!(
        e.to_string(),
        format!("a top-level item cannot begin on the line where `{before}` ends")
    );
    assert_eq!(
        help(e),
        format!(
            "`{item}` begins on the line where `{before}` ended; start it on a new line. Glyph has no `;`: every top-level item, the `module` header, an `import` and an annotation included, starts its own line (D1)."
        )
    );
}

// ----- record 246's probes -----

#[test]
fn two_pub_fns_on_one_line_are_refused() {
    let e = refused(
        "pub fn a() -> int { return 1 } pub fn b() -> int { return 2 }\n",
        "pub",
    );
    names(&e, "pub fn a", "pub fn b");
}

#[test]
fn two_types_on_one_line_are_refused() {
    let e = refused("type A = int type B = string\n", "type");
    names(&e, "type A", "type B");
}

#[test]
fn two_consts_on_one_line_are_refused() {
    let e = refused("const X: int = 1 const Y: int = 2\n", "const");
    names(&e, "const X", "const Y");
}

#[test]
fn two_private_fns_on_one_line_are_refused() {
    let e = refused("fn c() -> int { return 1 } fn d() -> int { return 2 }\n", "fn");
    names(&e, "fn c", "fn d");
}

#[test]
fn an_import_then_a_declaration_moves_from_e0002_to_e0013() {
    let e = refused("import std/io pub fn b() -> int { return 2 }\n", "pub");
    names(&e, "import std/io", "pub fn b");
}

#[test]
fn an_annotation_then_its_declaration_is_refused() {
    let e = refused("@doc \"x\" pub fn f() -> int { return 1 }\n", "pub");
    names(&e, "@doc", "pub fn f");
}

#[test]
fn the_same_pairs_on_separate_lines_parse() {
    accepted(
        "import std/io\npub fn a() -> int { return 1 }\npub fn b() -> int { return 2 }\ntype A = int\ntype B = string\nconst X: int = 1\nconst Y: int = 2\nfn c() -> int { return 1 }\nfn d() -> int { return 2 }\n",
    );
}

#[test]
fn a_comment_after_an_item_does_not_count_as_an_item() {
    accepted(
        "pub fn a() -> int {\n  return 1\n} // end of a\npub fn b() -> int { return 2 } // end of b\ntype A = int // a type\nconst X: int = 1 // a const\n",
    );
}

#[test]
fn a_statement_in_a_block_keeps_its_own_message() {
    let e = refused("pub fn g() -> int {\n  let a = 1 let b = 2\n  return a + b\n}\n", "let");
    assert_eq!(
        e.to_string(),
        "a statement cannot begin on the line where `let a = 1` ends"
    );
}

// ----- every item kind, both sides -----

#[test]
fn every_item_kind_is_named_after_a_fn() {
    let head = "fn f() -> int { return 1 } ";
    for (item, token) in [
        ("pub fn g() -> int { return 2 }", "pub fn g"),
        ("async fn g() -> void {\n}", "async fn g"),
        ("pub async fn g() -> void {\n}", "pub async fn g"),
        ("type T = int", "type T"),
        ("pub type T = int", "pub type T"),
        ("resource type H = { fd: int }", "resource type H"),
        ("const K: int = 1", "const K"),
        ("pub const K: int = 1", "pub const K"),
        ("component C() -> Component { return <div></div> }", "component C"),
        ("interface I { n: int }", "interface I"),
        ("pub interface I { n: int }", "pub interface I"),
        ("import std/io", "import std/io"),
        ("@example g() == 1", "@example"),
    ] {
        let src = format!("{head}{item}\n");
        let first = token.split(' ').next().unwrap();
        let first = if first.starts_with('@') { "@" } else { first };
        let e = refused(&src, first);
        names(&e, "fn f", token);
    }
}

#[test]
fn every_item_kind_is_named_before_a_fn() {
    for (item, before) in [
        ("pub async fn a() -> void {\n}", "pub async fn a"),
        ("pub resource type H = { fd: int }", "pub resource type H"),
        ("type T = int where value > 0", "type T"),
        ("pub component C() -> Component { return <div></div> }", "pub component C"),
        ("interface I { n: int }", "interface I"),
        ("import @scope/pkg-name/sub", "import @scope/pkg-name/sub"),
        ("import std/io { print }", "import std/io"),
        ("import std/io as out", "import std/io"),
    ] {
        let src = format!("{item} fn g() -> int {{ return 1 }}\n");
        let e = refused(&src, "fn");
        names(&e, before, "fn g");
    }
}

#[test]
fn an_annotation_after_an_item_is_refused() {
    let e = refused("fn f() -> int { return 1 } @doc \"g\"\nfn g() -> int { return 2 }\n", "@");
    names(&e, "fn f", "@doc");
}

#[test]
fn two_annotations_on_one_line_are_refused() {
    let e = refused("@pure @doc \"x\"\nfn f() -> int { return 1 }\n", "@");
    names(&e, "@pure", "@doc");
}

// ----- what an item is not -----

#[test]
fn a_lambda_in_an_annotation_is_not_an_item() {
    // `fn (` and `async fn (` begin a lambda, an expression, outside any
    // bracket as well as inside one; only `fn name` begins an item.
    accepted("@example fn(x: int) -> int { return x }(1) == 1\nfn g() -> int { return 1 }\n");
    accepted("@example async fn() -> void {\n} != g\nfn g() -> int { return 1 }\n");
}

#[test]
fn item_keywords_inside_annotation_brackets_are_arguments() {
    // Brackets hold an expression, never an item, so nothing in them is
    // judged; a `{ ... }` record or a `[ ... ]` list is read as written.
    accepted("@example f({ type: 1 }) == 1\nfn f(r: { type: int }) -> int { return r.type }\n");
}

#[test]
fn a_token_that_cannot_begin_an_item_keeps_its_error() {
    // Not an item, so not E0013: the error names the token, as before.
    let src = "import std/io extra\n";
    let e = parse(src).expect_err("refused");
    assert_eq!(e.code(), "E0002", "{e:?}");
    assert_eq!(e.to_string(), "expected newline after import, found Identifier(\"extra\")");

    let src = "fn f() -> int { return 1 } g\n";
    let e = parse(src).expect_err("refused");
    assert_eq!(e.code(), "E0003", "{e:?}");
}

#[test]
fn an_item_after_a_multiline_item_is_named_by_its_head() {
    let e = refused(
        "pub fn a() -> int {\n  let x = 1\n  return x\n} pub fn b() -> int {\n  return 2\n}\n",
        "pub",
    );
    names(&e, "pub fn a", "pub fn b");
}

// ----- the module header (record 247) -----

#[test]
fn an_item_after_the_module_header_moves_from_e0002_to_e0013() {
    let e = refused("module main pub fn f() -> int { return 1 }\n", "pub");
    names(&e, "module main", "pub fn f");
    let e = refused("module a/b type T = int\n", "type");
    names(&e, "module a/b", "type T");
}

#[test]
fn a_token_after_the_module_header_that_begins_no_item_keeps_e0002() {
    let e = parse("module main extra\n").expect_err("refused");
    assert_eq!(e.code(), "E0002", "{e:?}");
    assert_eq!(
        e.to_string(),
        "expected newline after module declaration, found Identifier(\"extra\")"
    );
}

#[test]
fn the_module_header_on_its_own_line_parses() {
    accepted("module main\npub fn f() -> int { return 1 }\n");
}
