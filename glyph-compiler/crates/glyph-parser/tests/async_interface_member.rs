//! `async fn f()` as an interface member is E0002 with the property spelling
//! written back (G802).
//!
//! An async member has one spelling, the property `f: async fn() -> int`
//! (D34, D40), which type-checks, awaits and emits already. The message and
//! the help name that property, built from the member's own name, parameters
//! and return type.

use glyph_parser::{parse, ParseError};

fn refused(src: &str) -> ParseError {
    match parse(src) {
        Ok(_) => panic!("parsed, expected E0002:\n{src}"),
        Err(e) => {
            assert_eq!(e.code(), "E0002", "{e:?}\n{src}");
            e
        }
    }
}

fn accepted(src: &str) {
    if let Err(e) = parse(src) {
        panic!("refused: {e:?}\n{src}");
    }
}

/// The message and the help both carry `rewrite`, and the span covers the
/// member from `async` to the end of its signature.
fn rewrites_to(src: &str, member: &str, rewrite: &str) {
    let e = refused(src);
    assert_eq!(
        e.to_string(),
        format!("an interface member cannot be an `async fn`; an async member is written as a property: `{rewrite}`")
    );
    assert_eq!(
        e.help().expect("help"),
        format!("Write `{rewrite}`. An async member is a property whose type is an `async fn(...)` (D34, D40), so it has one spelling.")
    );
    let span = e.span();
    assert_eq!(&src[span.start as usize..span.end as usize], member, "{e:?}");
}

#[test]
fn an_async_member_is_e0002_with_the_property_spelling() {
    rewrites_to(
        "module m\n\ninterface S {\n  async fn f() -> int\n}\n",
        "async fn f() -> int",
        "f: async fn() -> int",
    );
}

#[test]
fn the_rewrite_keeps_parameters_and_the_interfaces_type_parameters() {
    rewrites_to(
        "module m\n\ninterface S<T> {\n  async fn f(x: T, n: int) -> Array<T>\n}\n",
        "async fn f(x: T, n: int) -> Array<T>",
        "f: async fn(x: T, n: int) -> Array<T>",
    );
}

#[test]
fn a_member_with_no_return_type_rewrites_without_one() {
    rewrites_to(
        "module m\n\ninterface S {\n  fn g() -> int\n  async fn h(s: string)\n}\n",
        "async fn h(s: string)",
        "h: async fn(s: string)",
    );
}

/// The rewrite is the one spelling, so it parses.
#[test]
fn the_rewritten_member_parses() {
    accepted("module m\n\ninterface S<T> {\n  f: async fn(x: T, n: int) -> Array<T>\n  h: async fn(s: string)\n}\n");
}

/// A plain `fn` member and an `async fn` property type are unchanged.
#[test]
fn a_plain_method_and_the_property_form_still_parse() {
    accepted("module m\n\ninterface S {\n  fn g() -> int\n  f: async fn() -> int\n}\n");
}

/// A member that breaks off before its signature ends keeps the error the
/// parser gave before, at the `fn`.
#[test]
fn a_broken_async_member_keeps_the_plain_error() {
    let src = "module m\n\ninterface S {\n  async fn (\n}\n";
    let e = refused(src);
    assert_eq!(e.to_string(), "expected `:` after interface member name, found Fn");
    let span = e.span();
    assert_eq!(&src[span.start as usize..span.end as usize], "fn");
}
