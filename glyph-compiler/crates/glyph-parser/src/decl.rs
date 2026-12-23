//! Declaration parsing: module, import, fn, type, const.

use std::sync::Arc;

use glyph_ast::{
    Annotation, ComponentDecl, ConstDecl, Decl, FnDecl, GenericParam, ImportDecl, ImportKind,
    InterfaceDecl, InterfaceMember, Module, ModulePath, Param, RecordTypeField, TypeDecl,
};
use glyph_lexer::{Span, Token};

use crate::cursor::Cursor;
use crate::error::ParseError;
use crate::expr;
use crate::stmt;
use crate::types;

pub(crate) fn parse_module(p: &mut Cursor) -> Result<Module, ParseError> {
    let start = p.peek_span().start;
    p.skip_newlines();

    let module_path = if matches!(p.peek(), Token::Module) {
        Some(parse_module_decl(p)?)
    } else {
        None
    };

    let mut items = Vec::new();
    p.skip_newlines();
    while !p.is_at_end() {
        let decl = parse_top_level(p)?;
        // G379: a top-level item does not begin on the line where the one
        // before it ended, so `grep '^pub fn b'` finds every `b` (D1). A
        // token that cannot begin an item keeps the error it had.
        if !starts_line(p) {
            if let Some(item) = item_head(p) {
                return Err(ParseError::ItemOnSameLine {
                    before: decl_head(&decl),
                    item,
                    span: p.peek_span(),
                });
            }
        }
        items.push(decl);
        p.skip_newlines();
    }

    let end = p.peek_span().end;
    Ok(Module {
        module_path,
        items,
        span: Span::new(start, end),
    })
}

fn parse_module_decl(p: &mut Cursor) -> Result<ModulePath, ParseError> {
    let module_span = p.expect(&Token::Module, "`module`")?;
    let path = parse_dotted_path(p, module_span, /* allow_scope */ false)?;
    // Module decl must be terminated by newline or EOF.
    if matches!(p.peek(), Token::Newline) {
        p.advance();
    } else if let Some(item) = item_head(p) {
        // The header is the file's first item, so an item after it on its
        // line is E0013, as after any other (G379, record 247).
        return Err(ParseError::ItemOnSameLine {
            before: format!("module {}", path.segments.join("/")),
            item,
            span: p.peek_span(),
        });
    } else if !p.is_at_end() {
        return Err(ParseError::Expected {
            expected: "newline after module declaration",
            found: format!("{:?}", p.peek()),
            span: p.peek_span(),
            line_start: p.opener_at_line_start(),
        });
    }
    Ok(path)
}

/// Parse `seg1/seg2/seg3` into a `ModulePath`. The slash is the module
/// separator (D15); we lex it as `Slash`, distinct from path-position usage.
///
/// Segments accept hyphens so npm package specifiers (`react-hook-form`) and
/// hyphenated file names round-trip. When `allow_scope` is set (import paths,
/// not `module` declarations) a leading `@` introduces an npm scope, so
/// `@hookform/resolvers/zod` parses as segments `@hookform`, `resolvers`, `zod`.
fn parse_dotted_path(
    p: &mut Cursor,
    start_span: Span,
    allow_scope: bool,
) -> Result<ModulePath, ParseError> {
    // Path segments accept keyword-spelled names (`std/record`, a file named
    // `type.glyph`, ...): a module/file name is not restricted to non-keywords.
    let mut segments = Vec::new();

    // npm scoped-package prefix (`@scope/pkg/...`), imports only.
    let scoped = allow_scope && matches!(p.peek(), Token::At);
    if scoped {
        p.advance();
    }
    let (first, first_span) = p.expect_hyphenated_name("module path segment")?;
    let first = if scoped {
        std::sync::Arc::from(format!("@{first}").as_str())
    } else {
        first
    };
    segments.push(first);
    let mut end_span = first_span;

    while matches!(p.peek(), Token::Slash) {
        p.advance();
        let (seg, span) = p.expect_hyphenated_name("module path segment")?;
        segments.push(seg);
        end_span = span;
    }

    Ok(ModulePath {
        segments,
        span: Span::new(start_span.start, end_span.end),
    })
}

/// Whether the current token is the first on its line: the token before it
/// is a `Newline` (a declaration may consume the one that ends it), or the
/// source between them holds a line break.
fn starts_line(p: &mut Cursor) -> bool {
    matches!(p.previous_token(), Some(Token::Newline)) || p.line_break_before_current()
}

/// The head of the top-level item the current token begins, as E0013 names
/// it (`pub fn b`, `type B`, `import std/io`, `@doc`), or `None` when the
/// token does not begin one.
///
/// A keyword that can also begin an expression counts only with the name a
/// declaration gives it, so `fn(x) => x`, a lambda, is not an item, while
/// `fn f` is: two words side by side are never one expression. That makes
/// the answer safe inside an annotation's arguments too, which are an
/// expression (G379).
fn item_head(p: &mut Cursor) -> Option<String> {
    let at = |p: &mut Cursor, i: usize| p.peek_at(i).cloned();
    let is_name = |t: &Option<Token>| matches!(t, Some(Token::Identifier(_)));
    let mut i = 0;
    let mut words: Vec<Span> = Vec::new();
    match at(p, 0)? {
        Token::At => {
            let name = at(p, 1)?;
            if !matches!(name, Token::Identifier(_)) && name.as_field_name().is_none() {
                return None;
            }
            let start = p.peek_span();
            let end = p.peek_span_at(1)?;
            return (start.end == end.start).then(|| p.slice(start.start, end.end).to_string());
        }
        Token::Import => {
            // `import` and the path, which is written without spaces.
            let first = at(p, 1)?;
            if !matches!(first, Token::Identifier(_) | Token::At) && first.as_field_name().is_none() {
                return None;
            }
            let mut path = p.peek_span_at(1)?;
            let mut j = 2;
            while let Some(next) = p.peek_span_at(j) {
                if next.start != path.end || matches!(at(p, j), Some(Token::Newline | Token::Eof)) {
                    break;
                }
                path = path.join(next);
                j += 1;
            }
            return Some(format!("import {}", p.slice(path.start, path.end)));
        }
        Token::Pub => {
            words.push(p.peek_span());
            i += 1;
        }
        _ => {}
    }
    let shape: &[Token] = match at(p, i) {
        Some(Token::Async) => &[Token::Async, Token::Fn],
        Some(Token::Resource) => &[Token::Resource, Token::Type],
        Some(Token::Fn) => &[Token::Fn],
        Some(Token::Type) => &[Token::Type],
        Some(Token::Const) => &[Token::Const],
        Some(Token::Component) => &[Token::Component],
        Some(Token::Interface) => &[Token::Interface],
        _ => &[],
    };
    let named = !shape.is_empty()
        && shape.iter().enumerate().all(|(k, t)| at(p, i + k).as_ref() == Some(t))
        && is_name(&at(p, i + shape.len()));
    if named {
        for k in 0..=shape.len() {
            words.push(p.peek_span_at(i + k)?);
        }
    } else if words.is_empty() {
        return None;
    }
    // A `pub` begins an item whatever follows it: it is never an expression.
    Some(
        words
            .iter()
            .map(|w| p.slice(w.start, w.end))
            .collect::<Vec<_>>()
            .join(" "),
    )
}

/// The head of a parsed top-level item, as E0013 names it: the words that
/// begin it and its name (`pub async fn a`, `resource type H`, `import
/// std/io`).
fn decl_head(decl: &Decl) -> String {
    let vis = |public: bool| if public { "pub " } else { "" };
    match decl {
        Decl::Fn(f) => format!(
            "{}{}fn {}",
            vis(f.is_public),
            if f.is_async { "async " } else { "" },
            f.name
        ),
        Decl::Type(t) => format!(
            "{}{}type {}",
            vis(t.is_public),
            if t.is_resource { "resource " } else { "" },
            t.name
        ),
        Decl::Const(c) => format!("{}const {}", vis(c.is_public), c.name),
        Decl::Component(c) => format!("{}component {}", vis(c.is_public), c.name),
        Decl::Interface(i) => format!("{}interface {}", vis(i.is_public), i.name),
        Decl::Import(imp) => format!("import {}", imp.path.segments.join("/")),
    }
}

fn parse_top_level(p: &mut Cursor) -> Result<Decl, ParseError> {
    // D27: collect any leading `@<name> <args>` annotations that decorate
    // this declaration. They attach to the next fn/type/component/const.
    let annotations = parse_annotations(p)?;

    // 0.1.16: optional `pub` visibility prefix. Declarations are module-private
    // by default; `pub` exports them. `pub` sits between the annotations and the
    // declaration keyword (`pub fn`, `pub async fn`, `pub type`, `pub const`,
    // `pub component`, `pub interface`, `pub resource type`).
    let is_public = if matches!(p.peek(), Token::Pub) {
        p.advance();
        true
    } else {
        false
    };

    match p.peek() {
        Token::Import => {
            // Imports do not carry annotations or `pub` in v1.
            if !annotations.is_empty() {
                return Err(ParseError::Unexpected {
                    found: "@annotation on `import`".to_string(),
                    span: annotations[0].span,
                });
            }
            if is_public {
                return Err(ParseError::Unexpected {
                    found: "`pub` on `import` (an import re-binds another module's name)".to_string(),
                    span: p.peek_span(),
                });
            }
            parse_import(p).map(Decl::Import)
        }
        Token::Fn => parse_fn(p, /* is_async */ false, annotations, is_public).map(Decl::Fn),
        Token::Async => {
            p.advance();
            if !matches!(p.peek(), Token::Fn) {
                return Err(ParseError::Expected {
                    expected: "`fn` after `async`",
                    found: format!("{:?}", p.peek()),
                    span: p.peek_span(),
                    line_start: p.opener_at_line_start(),
                });
            }
            parse_fn(p, true, annotations, is_public).map(Decl::Fn)
        }
        Token::Type => parse_type_decl(p, annotations, is_public).map(Decl::Type),
        // D25: `resource type X = ...` marks a resource handle type. The
        // `resource` keyword only precedes `type`; anything else is an error.
        Token::Resource => parse_type_decl(p, annotations, is_public).map(Decl::Type),
        Token::Const => parse_const_decl(p, annotations, is_public).map(Decl::Const),
        Token::Component => parse_component(p, annotations, is_public).map(Decl::Component),
        Token::Interface => parse_interface(p, annotations, is_public).map(Decl::Interface),
        // record (top-level `record X { ... }`) — deferred to v1.1 cleanup;
        // for now records are written as `type X = { ... }` per D8 inline.
        other => Err(ParseError::Unexpected {
            found: format!("{other:?}"),
            span: p.peek_span(),
        }),
    }
}

/// 0.1.16: `interface Name<T> { fn method(p: P) -> R  field: T }`. A structural
/// interface: a set of member signatures, usable as a generic bound and as a
/// type. Members are newline-separated; a `fn` member is a method signature, a
/// `name: Type` member is a property.
fn parse_interface(
    p: &mut Cursor,
    annotations: Vec<Annotation>,
    is_public: bool,
) -> Result<InterfaceDecl, ParseError> {
    let kw_span = p.expect(&Token::Interface, "`interface`")?;
    let (name, _) = p.expect_ident("interface name")?;
    let generics = if matches!(p.peek(), Token::LAngle) {
        parse_generic_params(p)?
    } else {
        Vec::new()
    };
    p.expect(&Token::LBrace, "`{` (interface body)")?;
    let mut members = Vec::new();
    p.skip_newlines();
    while !matches!(p.peek(), Token::RBrace) && !p.is_at_end() {
        members.push(parse_interface_member(p)?);
        // Members are separated by a newline or an optional comma.
        if matches!(p.peek(), Token::Comma) {
            p.advance();
        }
        p.skip_newlines();
    }
    let close = p.expect(&Token::RBrace, "`}` (interface body)")?;
    if matches!(p.peek(), Token::Newline) {
        p.advance();
    }
    Ok(InterfaceDecl {
        name,
        annotations,
        is_public,
        generics,
        members,
        span: Span::new(kw_span.start, close.end),
    })
}

fn parse_interface_member(p: &mut Cursor) -> Result<InterfaceMember, ParseError> {
    if matches!(p.peek(), Token::Async) && matches!(p.peek_at(1), Some(Token::Fn)) {
        return Err(async_interface_member(p));
    }
    if matches!(p.peek(), Token::Fn) {
        // `fn name(params) -> ret` — a method signature (no body).
        let fn_span = p.expect(&Token::Fn, "`fn`")?;
        let (name, _) = p.expect_ident("method name")?;
        p.expect(&Token::LParen, "`(`")?;
        let params = p.parse_comma_separated(&Token::RParen, true, parse_param)?;
        let rparen = p.expect(&Token::RParen, "`)`")?;
        let (return_ty, end) = if matches!(p.peek(), Token::Arrow) {
            p.advance();
            let ty = types::parse_type(p)?;
            let end = ty.span().end;
            (Some(ty), end)
        } else {
            (None, rparen.end)
        };
        Ok(InterfaceMember::Method {
            name,
            params,
            return_ty,
            span: Span::new(fn_span.start, end),
        })
    } else {
        // `name: Type` or `name?: Type` — a property signature.
        let (name, name_span) = p.expect_field_name("interface member name")?;
        let optional = if matches!(p.peek(), Token::Question) {
            p.advance();
            true
        } else {
            false
        };
        p.expect(&Token::Colon, "`:` after interface member name")?;
        let ty = types::parse_type(p)?;
        let end = ty.span().end;
        Ok(InterfaceMember::Field(RecordTypeField {
            name,
            ty,
            optional,
            span: Span::new(name_span.start, end),
        }))
    }
}

/// `async fn f(params) -> T` inside an interface (G802). An async member has
/// one spelling, the property `f: async fn(params) -> T` (D34, D40), so this
/// is E0002 with that property written back from the member's own name,
/// parameters and return type. When the member does not parse far enough to
/// write it back, the error is the plain E0002 at the `async`.
fn async_interface_member(p: &mut Cursor) -> ParseError {
    let async_span = p.peek_span();
    // What the parser said before G802, at the `fn` after `async`.
    let plain = ParseError::Expected {
        expected: "`:` after interface member name",
        found: format!("{:?}", Token::Fn),
        span: p.peek_span_at(1).unwrap_or(async_span),
        line_start: None,
    };
    p.advance();
    p.advance();
    let Ok((name, _)) = p.expect_ident("method name") else {
        return plain;
    };
    let Ok(lparen) = p.expect(&Token::LParen, "`(`") else {
        return plain;
    };
    if p.parse_comma_separated(&Token::RParen, true, parse_param).is_err() {
        return plain;
    }
    let Ok(rparen) = p.expect(&Token::RParen, "`)`") else {
        return plain;
    };
    let mut end = rparen.end;
    let mut rewrite = format!("{name}: async fn{}", p.slice(lparen.start, rparen.end));
    if matches!(p.peek(), Token::Arrow) {
        p.advance();
        let Ok(ty) = types::parse_type(p) else {
            return plain;
        };
        end = ty.span().end;
        rewrite.push_str(" -> ");
        rewrite.push_str(p.slice(ty.span().start, end));
    }
    ParseError::AsyncInterfaceMember {
        rewrite,
        span: Span::new(async_span.start, end),
    }
}

/// Whether the newline the cursor is sitting on continues the annotation rather
/// than ending it: true when the next line starts with an operator that can only
/// be the middle of an expression.
///
/// `Minus` and `Bang` are deliberately absent. Both can begin an expression
/// (`-1`, `!flag`), so a line starting with one is genuinely ambiguous, and
/// treating it as a continuation would swallow whatever follows the annotation.
fn continues_after_newline(p: &mut Cursor) -> bool {
    let mut i = 0;
    while matches!(p.peek_at(i), Some(Token::Newline)) {
        i += 1;
    }
    matches!(
        p.peek_at(i),
        Some(
            Token::EqEq
                | Token::BangEq
                | Token::AmpAmp
                | Token::PipePipe
                | Token::LtEq
                | Token::GtEq
                | Token::LAngle
                | Token::RAngle
                | Token::Plus
                | Token::Star
                | Token::Slash
                | Token::Percent
                | Token::Dot
                | Token::QDot
                | Token::QQ
                | Token::Question
                | Token::Amp
                | Token::Pipe
                | Token::Caret
        )
    )
}

/// D27: parse zero or more `@<name> <raw args until newline>` annotations.
/// The raw-args text is captured as a source slice; the typechecker parses
/// it later (per `Annotation.raw_args`).
fn parse_annotations(p: &mut Cursor) -> Result<Vec<Annotation>, ParseError> {
    let mut annotations = Vec::new();
    loop {
        p.skip_newlines();
        if !matches!(p.peek(), Token::At) {
            break;
        }
        let at_span = p.expect(&Token::At, "`@`")?;
        let (name, name_span) = p.expect_field_name("annotation name after `@`")?;
        // Scan to end of line, capturing the raw args source.
        //
        // A newline ends an annotation, except where the next line begins with a
        // binary or postfix operator. An annotation whose argument is a real
        // expression is often long (an `@example` comparing a parsed frame of
        // JSON against a record literal has nowhere sensible to sit on one
        // line), and the alternative was naming a helper function per example
        // purely to get under a line length.
        //
        // Nothing about it is ambiguous: a line starting with `==`, `&&`, `+`,
        // `.` and the rest cannot begin a declaration or another annotation, so
        // it can only be the continuation of this one. A newline *inside*
        // brackets never reaches here at all, because the lexer only emits one
        // at bracket depth zero (D1), so a wrapped argument list already worked.
        let args_start = p.peek_span().start;
        let mut args_end = name_span.end;
        // Each span skipped by a continuation: the newline and the indentation
        // that follows it, which is spliced out when the slice is assembled.
        let mut gaps: Vec<(u32, u32)> = Vec::new();
        // Bracket depth inside the arguments: an item can only begin outside
        // every bracket (G379).
        let mut depth = 0usize;
        loop {
            if depth == 0 {
                // An annotation is a line of its own (D27), so a declaration
                // or another annotation written after it on the same line
                // would be swallowed into its arguments. It is E0013, as any
                // item beginning where another ended (G379, record 246).
                if let Some(item) = item_head(p) {
                    return Err(ParseError::ItemOnSameLine {
                        before: p.slice(at_span.start, name_span.end).to_string(),
                        item,
                        span: p.peek_span(),
                    });
                }
            }
            match p.peek() {
                Token::Eof => break,
                Token::Newline => {
                    if !continues_after_newline(p) {
                        break;
                    }
                    let gap_start = p.peek_span().start;
                    while matches!(p.peek(), Token::Newline) {
                        p.advance();
                    }
                    gaps.push((gap_start, p.peek_span().start));
                }
                t => {
                    match t {
                        Token::LParen | Token::LBracket | Token::LBrace => depth += 1,
                        Token::RParen | Token::RBracket | Token::RBrace => {
                            depth = depth.saturating_sub(1)
                        }
                        _ => {}
                    }
                    args_end = p.peek_span().end;
                    p.advance();
                }
            }
        }
        // A continued annotation's slice spans the line breaks it continued
        // across. Each is replaced by a single space, which leaves the
        // expression identical: those breaks sit *between tokens*, and Glyph has
        // no significant whitespace there.
        //
        // Only the recorded gaps are touched, never the slice as a whole. A
        // blanket replace would also rewrite anything that looked like a line
        // break inside a string literal, which is the author's data.
        //
        // A `//` note at the end of a continued line is the one thing that
        // space destroys. The note runs to the newline, so replacing that
        // newline with a space joins the note to the continuation and the note
        // swallows the rest of the expression on re-lex: `@example f(3) // note`
        // over `== false` captured `f(3)`, and `collect_tests` reads an
        // assertion with no `==` as "assert this is true", so a claim the
        // compiler had disproved was reported as verified. A note in that
        // position is dropped from the slice, and nothing is put in its place.
        // A space there would show up as trailing whitespace in the printed
        // form.
        //
        // Only a note ending *at* a spliced newline is in danger. A note inside
        // a bracketed argument list keeps a real newline after it (the lexer
        // emits none at bracket depth, D1) and that newline still terminates it,
        // so the note is left exactly where its author put it.
        let raw_args = if args_end > args_start {
            // Notes are the comments the lexer skipped between the tokens just
            // consumed, never a scan of the text: `//` inside a string literal
            // is data, and searching the slice for the note's wording would
            // cut it inside the literal and change what the literal says. The
            // argument tokens are consumed one by one above, never parsed, so
            // no JSX text is scanned in them and every `//` here was lexed as
            // a comment.
            let notes: Vec<Span> = if gaps.is_empty() {
                Vec::new()
            } else {
                p.consumed_comments_in(args_start, args_end)
                    .into_iter()
                    .map(|c| c.span)
                    .collect()
            };
            let mut out = String::new();
            let mut at = args_start;
            for (gs, ge) in &gaps {
                if *gs >= args_end {
                    break;
                }
                match notes.iter().find(|n| n.end == *gs && n.start >= at) {
                    Some(note) => out.push_str(p.slice(at, note.start)),
                    None => {
                        out.push_str(p.slice(at, *gs));
                        out.push(' ');
                    }
                }
                at = *ge;
            }
            out.push_str(p.slice(at, args_end));
            out.trim().to_string()
        } else {
            String::new()
        };
        annotations.push(Annotation {
            name,
            raw_args,
            span: Span::new(at_span.start, args_end),
        });
    }
    Ok(annotations)
}

/// D19: `component Name<T>(props: P) -> Component { body }`. Grammatically
/// parallel to `fn`; the return type defaults to `Component` if omitted.
fn parse_component(
    p: &mut Cursor,
    annotations: Vec<Annotation>,
    is_public: bool,
) -> Result<ComponentDecl, ParseError> {
    let kw_span = p.expect(&Token::Component, "`component`")?;
    let (name, _) = p.expect_ident("component name")?;
    let sig = parse_callable_signature(p)?;
    Ok(ComponentDecl {
        name,
        annotations,
        is_public,
        generics: sig.generics,
        params: sig.params,
        return_ty: sig.return_ty,
        body: sig.body,
        span: Span::new(kw_span.start, sig.end),
    })
}

fn parse_type_decl(
    p: &mut Cursor,
    annotations: Vec<Annotation>,
    is_public: bool,
) -> Result<TypeDecl, ParseError> {
    // D25: an optional leading `resource` marks the type as a resource handle.
    // The declaration still starts at `resource` when present so the span
    // covers the whole form.
    let (start, is_resource) = if matches!(p.peek(), Token::Resource) {
        let res_span = p.expect(&Token::Resource, "`resource`")?;
        (res_span.start, true)
    } else {
        (p.peek_span().start, false)
    };
    p.expect(&Token::Type, "`type`")?;
    let (name, _) = p.expect_ident("type name")?;
    let generics = if matches!(p.peek(), Token::LAngle) {
        parse_generic_params(p)?
    } else {
        Vec::new()
    };
    p.expect(&Token::Equals, "`=` after type name")?;
    let body = types::parse_type_decl_body(p)?;
    let mut end = body.span().end;
    // D39: an optional `where <predicate>` refinement. The predicate is a boolean
    // expression over a bound `value`; it is woven into the type's runtime
    // descriptor so `.parse` rejects a value that fails it.
    let refinement = if matches!(p.peek(), Token::Where) {
        p.advance();
        let pred = expr::parse_expr(p)?;
        end = pred.span().end;
        Some(Box::new(pred))
    } else {
        None
    };
    if matches!(p.peek(), Token::Newline) {
        p.advance();
    }
    Ok(TypeDecl {
        name,
        annotations,
        is_public,
        generics,
        is_resource,
        body,
        refinement,
        span: Span::new(start, end),
    })
}

fn parse_const_decl(
    p: &mut Cursor,
    annotations: Vec<Annotation>,
    is_public: bool,
) -> Result<ConstDecl, ParseError> {
    if matches!(p.peek_at(1), Some(Token::LBracket)) {
        return Err(crate::stmt::const_destructure_error(p));
    }
    let const_span = p.expect(&Token::Const, "`const`")?;
    let (name, _) = p.expect_ident("constant name")?;
    let ty = if matches!(p.peek(), Token::Colon) {
        p.advance();
        Some(types::parse_type(p)?)
    } else {
        None
    };
    p.expect(&Token::Equals, "`=` in const declaration")?;
    let value = expr::parse_expr(p)?;
    let end = value.span().end;
    if matches!(p.peek(), Token::Newline) {
        p.advance();
    }
    Ok(ConstDecl {
        name,
        annotations,
        is_public,
        ty,
        value,
        span: Span::new(const_span.start, end),
    })
}

fn parse_import(p: &mut Cursor) -> Result<ImportDecl, ParseError> {
    let import_span = p.expect(&Token::Import, "`import`")?;
    // D15: a path that starts with `./` or `../` is a relative import, and the
    // rule against it is E0101. Caught here because a leading `.` is not a
    // module path segment, so the generic path reported E0002 ("expected module
    // path segment, found Dot") and the E0101 help that names the three true
    // spellings was reached by no program (G223).
    if matches!(p.peek(), Token::Dot | Token::DotDot) {
        return Err(relative_import_error(p));
    }
    let path = parse_dotted_path(p, import_span, /* allow_scope */ true)?;

    let kind = if matches!(p.peek(), Token::LBrace) {
        p.advance();
        // `import path { default as name }`: the module's default export.
        // `default` is not a keyword, so this is recognized as the identifier
        // `default` followed by `as`, and only in that position. Anywhere else
        // `default` is an ordinary name and `as` after an imported name is
        // still an error, so general renaming stays closed.
        if matches!(p.peek(), Token::Identifier(n) if &**n == "default")
            && matches!(p.peek_at(1), Some(Token::As))
        {
            p.advance();
            p.advance();
            let (local, _) = p.expect_ident("name after `default as`")?;
            p.expect(&Token::RBrace, "`}` (a default import binds one name)")?;
            ImportKind::Default(local)
        } else {
            // `import path { Name1, Name2 }`. A keyword is refused here: it
            // would bind a name no expression can use, and renaming is closed.
            // The namespace form reads the same export as `pkg.type`, so the
            // help names it.
            let names = p.parse_comma_separated(&Token::RBrace, true, |p| {
                p.expect_ident_ref("imported name").map(|(name, _)| name).map_err(|err| match err {
                    ParseError::ReservedWordAsName { word, span, .. } => {
                        ParseError::ReservedWordAsImportItem {
                            word,
                            namespace: path.segments.last().cloned().unwrap_or_else(|| Arc::from("pkg")),
                            span,
                        }
                    }
                    other => other,
                })
            })?;
            p.expect(&Token::RBrace, "`}`")?;
            ImportKind::Named(names)
        }
    } else if matches!(p.peek(), Token::As) {
        // `import path as alias`
        p.advance();
        let (alias, _) = p.expect_ident("alias identifier after `as`")?;
        ImportKind::Aliased(alias)
    } else {
        ImportKind::Namespace
    };

    let end_span = p.peek_span();
    if matches!(p.peek(), Token::Newline) {
        p.advance();
    } else if !p.is_at_end() && item_head(p).is_none() {
        // An item after the path is E0013, raised by `parse_module` with
        // both items named (G379, record 246); anything else is E0002.
        return Err(ParseError::Expected {
            expected: "newline after import",
            found: format!("{:?}", p.peek()),
            span: p.peek_span(),
            line_start: p.opener_at_line_start(),
        });
    }

    Ok(ImportDecl {
        path,
        kind,
        span: Span::new(import_span.start, end_span.end),
    })
}

/// The E0101 a leading `./` or `../` in an import path draws, spanning the
/// whole relative prefix the author wrote.
///
/// The cursor is walked rather than peeked because the caller returns this
/// error immediately: the walk is what measures the prefix. `../../` is one
/// prefix and one span, not two errors, so the loop keeps taking `.`/`..`
/// followed by `/` until the path's first real segment.
fn relative_import_error(p: &mut Cursor) -> ParseError {
    let start = p.peek_span();
    let mut end = start;
    let mut prefix = String::new();
    while matches!(p.peek(), Token::Dot | Token::DotDot) {
        prefix.push_str(if matches!(p.peek(), Token::Dot) {
            "."
        } else {
            ".."
        });
        end = p.peek_span();
        p.advance();
        if !matches!(p.peek(), Token::Slash) {
            break;
        }
        prefix.push('/');
        end = p.peek_span();
        p.advance();
    }
    ParseError::RelativeImport {
        prefix,
        span: Span::new(start.start, end.end),
    }
}

fn parse_fn(
    p: &mut Cursor,
    is_async: bool,
    annotations: Vec<Annotation>,
    is_public: bool,
) -> Result<FnDecl, ParseError> {
    let fn_span = p.expect(&Token::Fn, "`fn`")?;
    let (name, _) = p.expect_ident("function name")?;
    let sig = parse_callable_signature(p)?;
    Ok(FnDecl {
        name: Arc::from(name.as_ref()),
        annotations,
        is_public,
        is_async,
        generics: sig.generics,
        params: sig.params,
        return_ty: sig.return_ty,
        body: sig.body,
        span: Span::new(fn_span.start, sig.end),
    })
}

/// Shared signature parse for `fn` and `component` (D4 + D19 — grammatically
/// parallel). Consumes optional generics, the `(params)` list, optional
/// `-> ReturnType`, and the block body. Caller supplies the leading keyword
/// span and wraps in the appropriate decl type.
struct CallableSignature {
    generics: Vec<GenericParam>,
    params: Vec<Param>,
    return_ty: Option<glyph_ast::TypeExpr>,
    body: glyph_ast::Block,
    end: u32,
}

fn parse_callable_signature(p: &mut Cursor) -> Result<CallableSignature, ParseError> {
    let generics = if matches!(p.peek(), Token::LAngle) {
        parse_generic_params(p)?
    } else {
        Vec::new()
    };
    p.expect(&Token::LParen, "`(`")?;
    let params = p.parse_comma_separated(&Token::RParen, true, parse_param)?;
    p.expect(&Token::RParen, "`)`")?;
    let return_ty = if matches!(p.peek(), Token::Arrow) {
        p.advance();
        Some(types::parse_type(p)?)
    } else {
        None
    };
    let body = stmt::parse_block(p)?;
    let end = body.span.end;
    Ok(CallableSignature {
        generics,
        params,
        return_ty,
        body,
        end,
    })
}

fn parse_generic_params(p: &mut Cursor) -> Result<Vec<GenericParam>, ParseError> {
    p.expect(&Token::LAngle, "`<` (generic parameters)")?;
    let params = p.parse_comma_separated(&Token::RAngle, false, |p| {
        let (name, span) = p.expect_ident("generic parameter name")?;
        // Optional bound: `<T: Bound>`. v1 supports a single bound (no `+`).
        let bounds = if matches!(p.peek(), Token::Colon) {
            p.advance();
            vec![types::parse_type(p)?]
        } else {
            Vec::new()
        };
        Ok(GenericParam { name, bounds, span })
    })?;
    p.expect(&Token::RAngle, "`>` (generic parameters)")?;
    Ok(params)
}

fn parse_param(p: &mut Cursor) -> Result<Param, ParseError> {
    // D25: an optional leading `owned` marks the parameter as taking
    // ownership of its argument. The span starts at `owned` when present.
    let (start, owned) = if matches!(p.peek(), Token::Owned) {
        let owned_span = p.expect(&Token::Owned, "`owned`")?;
        (owned_span.start, true)
    } else {
        (p.peek_span().start, false)
    };
    let (name, _) = p.expect_ident("parameter name")?;
    p.expect(&Token::Colon, "`:` after parameter name")?;
    let ty = types::parse_type(p)?;
    let end = ty.span().end;
    Ok(Param {
        name,
        owned,
        ty,
        span: Span::new(start, end),
    })
}


#[cfg(test)]
mod annotation_tests {
    /// An annotation continues onto the next line when that line starts with an
    /// operator, so a long `@example` does not have to sit on one line or be
    /// given a helper function purely to fit.
    #[test]
    fn an_annotation_continues_across_a_leading_operator() {
        let src = "module x\n@example f(1)\n  == 1\nfn f(n: int) -> int { return n }\n";
        let m = crate::parse(src).expect("parse");
        let ann = match &m.items[0] {
            glyph_ast::Decl::Fn(f) => &f.annotations[0],
            other => panic!("expected a fn, got {other:?}"),
        };
        assert_eq!(ann.raw_args, "f(1) == 1");
    }

    /// A next line that begins a declaration ends the annotation.
    #[test]
    fn an_annotation_ends_at_a_line_that_is_not_a_continuation() {
        let src = "module x\n@example f(1) == 1\nfn f(n: int) -> int { return n }\n";
        let m = crate::parse(src).expect("parse");
        let ann = match &m.items[0] {
            glyph_ast::Decl::Fn(f) => &f.annotations[0],
            other => panic!("expected a fn, got {other:?}"),
        };
        assert_eq!(ann.raw_args, "f(1) == 1");
        assert_eq!(m.items.len(), 1);
    }
}

#[cfg(test)]
mod import_tests {
    use glyph_ast::{Decl, ImportKind};

    fn import_kind(src: &str) -> ImportKind {
        let m = crate::parse(src).expect("parse");
        match &m.items[0] {
            Decl::Import(i) => i.kind.clone(),
            other => panic!("expected an import, got {other:?}"),
        }
    }

    /// `default as name` binds a module's default export, which is the only
    /// thing a CommonJS `export =` callable package has to import.
    #[test]
    fn default_as_binds_the_modules_default_export() {
        let kind = import_kind("module x\nimport express { default as app }\n");
        match kind {
            ImportKind::Default(local) => assert_eq!(local.as_ref(), "app"),
            other => panic!("expected a default import, got {other:?}"),
        }
    }

    /// The `as` is legal only after `default`. General named-import renaming
    /// stays closed, because a local name that differs from the source name is
    /// what makes an import ungreppable.
    ///
    /// The emitter relies on it too: `SiblingImport::original` in
    /// `glyph-emit` takes a named import's binding as the name it imports,
    /// to follow a sibling alias's body into the module that declares a
    /// name (G326). Opening renaming would make that follow the wrong name,
    /// so this test fails first.
    #[test]
    fn as_after_an_ordinary_imported_name_is_still_an_error() {
        assert!(crate::parse("module x\nimport pkg { thing as other }\n").is_err());
        assert!(crate::parse("module x\nimport model { User as U }\n").is_err());
        assert!(crate::parse("module x\nimport model { Page, User as U }\n").is_err());
    }

    /// `default` is not a keyword, so it stays usable as an ordinary imported
    /// name. Only `default` immediately followed by `as` is the new form.
    #[test]
    fn default_without_as_is_an_ordinary_imported_name() {
        let kind = import_kind("module x\nimport pkg { default }\n");
        match kind {
            ImportKind::Named(names) => {
                assert_eq!(names.len(), 1);
                assert_eq!(names[0].as_ref(), "default");
            }
            other => panic!("expected a named import, got {other:?}"),
        }
    }

    /// The other three forms are untouched.
    #[test]
    fn the_three_existing_import_forms_still_parse() {
        assert!(matches!(
            import_kind("module x\nimport std/http\n"),
            ImportKind::Namespace
        ));
        assert!(matches!(
            import_kind("module x\nimport std/http as h\n"),
            ImportKind::Aliased(_)
        ));
        assert!(matches!(
            import_kind("module x\nimport std/result { Ok, Err }\n"),
            ImportKind::Named(_)
        ));
    }
}
