//! Type expression parsing. Day 3 scope:
//! - `path.with.dots` paths
//! - `Generic<T1, T2>`
//! - `fn(name: T, T) -> U` function types
//! - `{ field: T, optional?: T }` inline record types
//! - Tagged unions `A | B | C` (single line) and `\n  | A | B` (multi-line) per D8

use glyph_ast::{FnTypeParam, RecordTypeField, TypeExpr, UnionVariant};
use glyph_lexer::{Span, Token};

use crate::cursor::Cursor;
use crate::error::{NameRole, ParseError};

/// Public entry. Parses a type expression and, if a `|` follows, treats the
/// result as the first variant of a tagged union (D8 single-line form).
pub(crate) fn parse_type(p: &mut Cursor) -> Result<TypeExpr, ParseError> {
    let first = parse_atom_type(p)?;

    // Single-line string-literal union: `"free" | "pro"`. When the first atom is
    // a string literal, the whole union is a literal set (mixing literals with
    // named types is not supported in v1).
    if matches!(first, TypeExpr::StringLiteralUnion { .. }) {
        if matches!(p.peek(), Token::Pipe) {
            return parse_string_literal_union(p, first);
        }
        return Ok(first);
    }

    // Single-line tagged union: `A | B | C`. The first atom must be a
    // path-shape that can act as a variant name with optional payload.
    if matches!(p.peek(), Token::Pipe) {
        return parse_union_continuation(p, first);
    }
    // `T?` optional-type shorthand is not in v1 (a forward-compatible deferral);
    // point at the explicit form rather than failing with a confusing message.
    // A record field's own optional `?` is consumed before its type is parsed,
    // so this only catches the shorthand in type position.
    if matches!(p.peek(), Token::Question) {
        return Err(ParseError::Expected {
            expected: "`Option<T>` (the `T?` optional-type shorthand is not supported in v1)",
            found: "`?`".to_string(),
            span: p.peek_span(),
            line_start: None,
        });
    }
    Ok(first)
}

/// Continue a single-line string-literal union after the first literal
/// (`"free" | "pro" | ...`). Every `|`-separated member must be a string
/// literal; a named type mixed in is a parse error (v1 supports pure literal
/// unions only).
fn parse_string_literal_union(p: &mut Cursor, first: TypeExpr) -> Result<TypeExpr, ParseError> {
    let TypeExpr::StringLiteralUnion { mut values, span } = first else {
        unreachable!("parse_string_literal_union called with a non-literal first atom");
    };
    let start = span.start;
    let mut end = span.end;
    while matches!(p.peek(), Token::Pipe) {
        p.advance();
        match p.peek().clone() {
            Token::String(s) => {
                end = p.peek_span().end;
                p.advance();
                values.push(glyph_lexer::resolve_escaped_dollars(&s).into_owned());
            }
            other => {
                return Err(ParseError::Expected {
                    expected: "a string literal (a string-literal union mixes only `\"...\"` members)",
                    found: format!("{other:?}"),
                    span: p.peek_span(),
                    line_start: p.opener_at_line_start(),
                })
            }
        }
    }
    Ok(TypeExpr::StringLiteralUnion {
        values,
        span: Span::new(start, end),
    })
}

/// Parse the right-hand side of a `type X = ...` declaration. Recognizes the
/// multi-line tagged union form (`type Y =\n  | A\n  | B`) per D8 in addition
/// to whatever `parse_type` accepts.
pub(crate) fn parse_type_decl_body(p: &mut Cursor) -> Result<TypeExpr, ParseError> {
    p.skip_newlines();
    if matches!(p.peek(), Token::Pipe) {
        return parse_union_multiline(p);
    }
    let first = parse_atom_type(p)?;
    // A string-literal union as a `type` body: `type Tier = "free" | "pro"`.
    if matches!(first, TypeExpr::StringLiteralUnion { .. }) {
        if matches!(p.peek(), Token::Pipe) {
            return parse_string_literal_union(p, first);
        }
        return Ok(first);
    }
    // A leading union variant that carries a payload has no `|` before it, so
    // `parse_type` would stop at the `(` and leave it unconsumed — the
    // `type X = Wrap({ inner: Inner }) | Empty` (or lone `type X = Wrap(P)`)
    // case. Promote the atom to a variant, attach the payload, and continue as
    // a union. Only a single-segment path can head a variant; `type_to_variant`
    // rejects a record/generic/dotted atom here.
    if matches!(p.peek(), Token::LParen) {
        let mut first_variant = type_to_variant(first)?;
        let (payload, rparen) = parse_variant_payload(p, &first_variant.name)?;
        first_variant.span = Span::new(first_variant.span.start, rparen.end);
        first_variant.payload = Some(payload);
        return parse_union_rest(p, first_variant);
    }
    if matches!(p.peek(), Token::Pipe) {
        return parse_union_continuation(p, first);
    }
    // `T?` optional-type shorthand is not in v1; point at the explicit form.
    if matches!(p.peek(), Token::Question) {
        return Err(ParseError::Expected {
            expected: "`Option<T>` (the `T?` optional-type shorthand is not supported in v1)",
            found: "`?`".to_string(),
            span: p.peek_span(),
            line_start: None,
        });
    }
    Ok(first)
}

// ---------------------------------------------------------------------------
// Atom types
// ---------------------------------------------------------------------------

fn parse_atom_type(p: &mut Cursor) -> Result<TypeExpr, ParseError> {
    match p.peek() {
        Token::LBrace => parse_record_type(p),
        Token::Fn | Token::Async => parse_fn_type(p),
        Token::Identifier(_) | Token::Void => parse_path_type(p),
        // A bare string literal in type position is a one-element string-literal
        // union (`type X = "free"`); `parse_type` merges further `| "..."`.
        Token::String(_) => {
            let span = p.peek_span();
            let Token::String(s) = p.peek().clone() else { unreachable!() };
            p.advance();
            Ok(TypeExpr::StringLiteralUnion {
                values: vec![glyph_lexer::resolve_escaped_dollars(&s).into_owned()],
                span,
            })
        }
        // G301: a keyword where a type goes says it is reserved, the way it
        // does where a name goes (G286). A type is a name read, so the help
        // is the reference form's, which does not suggest renaming.
        other => Err(match other.as_field_name() {
            Some(word) => ParseError::ReservedWordAsName {
                word,
                role: NameRole::Refers,
                span: p.peek_span(),
            },
            None => ParseError::Expected {
                expected: "type expression",
                found: format!("{other:?}"),
                span: p.peek_span(),
                line_start: p.opener_at_line_start(),
            },
        }),
    }
}

fn parse_path_type(p: &mut Cursor) -> Result<TypeExpr, ParseError> {
    let start = p.peek_span();

    // `extern_ts("<raw ts type>")` — the type-level escape hatch. Recognized only
    // in this exact `extern_ts(` shape, so it never collides with a user type
    // named `extern_ts` used any other way.
    if matches!(p.peek(), Token::Identifier(n) if n.as_ref() == "extern_ts")
        && matches!(p.peek_at(1), Some(Token::LParen))
    {
        return parse_extern_ts_type(p, start.start);
    }

    // `typeof value` — a type query over a value binding. Recognized only when
    // `typeof` is followed by an identifier (the operand), so a type literally
    // named `typeof` used another way is unaffected.
    if matches!(p.peek(), Token::Identifier(n) if n.as_ref() == "typeof")
        && matches!(p.peek_at(1), Some(Token::Identifier(_)))
    {
        return parse_typeof_type(p, start.start);
    }

    let mut segments = Vec::new();
    let mut end = start.end;

    // `void` is a reserved word; treat it as a one-segment path so the rest
    // of the compiler doesn't need a special case.
    if matches!(p.peek(), Token::Void) {
        p.advance();
        segments.push(std::sync::Arc::from("void"));
    } else {
        let (name, span) = p.expect_ident_ref("type name")?;
        segments.push(name);
        end = span.end;
    }

    // A segment after a dot is a member name, as it is in an expression
    // (G300): any keyword may follow, so `pkg.type` is a type as it is a
    // value. TypeScript's qualified names take a reserved word on the right
    // of a dot too. The head above is not after a dot and stays a name.
    while matches!(p.peek(), Token::Dot) {
        p.advance();
        let (next, span) = p.expect_member_name("type path segment")?;
        segments.push(next);
        end = span.end;
    }

    let base = TypeExpr::Path {
        segments,
        span: Span::new(start.start, end),
    };

    if matches!(p.peek(), Token::LAngle) {
        return parse_generic_args(p, base, start.start);
    }
    Ok(base)
}

/// Parse `extern_ts("<raw ts>")` in type position. The argument must be a single
/// plain string literal; its contents become the raw TypeScript type.
fn parse_extern_ts_type(p: &mut Cursor, start: u32) -> Result<TypeExpr, ParseError> {
    p.advance(); // `extern_ts`
    p.expect(&Token::LParen, "`(` after `extern_ts`")?;
    let raw = match p.peek().clone() {
        Token::String(s) => {
            p.advance();
            glyph_lexer::resolve_escaped_dollars(&s).into_owned()
        }
        other => {
            return Err(ParseError::Expected {
                expected: "a string literal of raw TypeScript inside `extern_ts(\"...\")`",
                found: format!("{other:?}"),
                span: p.peek_span(),
                line_start: p.opener_at_line_start(),
            })
        }
    };
    let close = p.expect(&Token::RParen, "`)` to close `extern_ts(...)`")?;
    Ok(TypeExpr::Extern {
        raw,
        span: Span::new(start, close.end),
    })
}

/// Parse `typeof value.path` in type position: the keyword `typeof` followed by
/// a (possibly dotted) value reference. The operand is a value binding, resolved
/// later as a name reference.
fn parse_typeof_type(p: &mut Cursor, start: u32) -> Result<TypeExpr, ParseError> {
    p.advance(); // `typeof`
    let mut path = Vec::new();
    let (first, first_span) = p.expect_ident_ref("a value reference after `typeof`")?;
    path.push(first);
    let mut end = first_span.end;
    while matches!(p.peek(), Token::Dot) {
        p.advance();
        let (seg, seg_span) = p.expect_member_name("a member name after `.` in `typeof`")?;
        path.push(seg);
        end = seg_span.end;
    }
    Ok(TypeExpr::TypeOf {
        path,
        span: Span::new(start, end),
    })
}

fn parse_generic_args(
    p: &mut Cursor,
    base: TypeExpr,
    start: u32,
) -> Result<TypeExpr, ParseError> {
    let open = p.expect(&Token::LAngle, "`<`")?;
    let args = p.nested("generic type argument list", open, |p| {
        p.parse_comma_separated(&Token::RAngle, false, parse_type)
    })?;
    let end_span = p.expect(&Token::RAngle, "`>`")?;
    Ok(TypeExpr::Generic {
        base: Box::new(base),
        args,
        span: Span::new(start, end_span.end),
    })
}

fn parse_record_type(p: &mut Cursor) -> Result<TypeExpr, ParseError> {
    let open = p.expect(&Token::LBrace, "`{`")?;
    let fields = p.nested("record type", open, |p| {
      p.parse_comma_separated(&Token::RBrace, true, |p| {
        let field_start = p.peek_span();
        let (name, _) = p.expect_field_name("record field name")?;
        let optional = matches!(p.peek(), Token::Question);
        if optional {
            p.advance();
        }
        p.expect(&Token::Colon, "`:` after field name")?;
        let ty = parse_type(p)?;
        let end = ty.span().end;
        Ok(RecordTypeField {
            name,
            ty,
            optional,
            span: Span::new(field_start.start, end),
        })
      })
    })?;
    let close = p.expect(&Token::RBrace, "`}`")?;
    Ok(TypeExpr::Record {
        fields,
        span: Span::new(open.start, close.end),
    })
}

/// `fn(...) -> T` and, per D40, `async fn(...) -> T`. `async` alone is not a
/// type: the `fn` after it is required, so `async` in type position that is not
/// followed by `fn` is a plain "expected `fn`" error rather than a silent
/// reinterpretation.
fn parse_fn_type(p: &mut Cursor) -> Result<TypeExpr, ParseError> {
    let (is_async, start) = if matches!(p.peek(), Token::Async) {
        let a = p.peek_span();
        p.advance();
        (true, a)
    } else {
        (false, p.peek_span())
    };
    let fn_kw = p.expect(&Token::Fn, "`fn`")?;
    let start = if is_async { start } else { fn_kw };
    let lparen = p.expect(&Token::LParen, "`(` after `fn` in type")?;
    // Each param is `name: T` or bare `T`. Decided by lookahead at `peek_at(1)`.
    let params = p.nested("function type", lparen, |p| {
      p.parse_comma_separated(&Token::RParen, false, |p| {
        let param_start = p.peek_span();
        let (name, ty) = if matches!(p.peek_at(1), Some(Token::Colon)) {
            let (n, _) = p.expect_ident("parameter name in fn type")?;
            p.advance();
            (Some(n), parse_type(p)?)
        } else {
            (None, parse_type(p)?)
        };
        let end = ty.span().end;
        Ok(FnTypeParam {
            name,
            ty,
            span: Span::new(param_start.start, end),
        })
      })
    })?;
    let close = p.expect(&Token::RParen, "`)`")?;
    let (return_ty, end) = if matches!(p.peek(), Token::Arrow) {
        let arrow = p.peek_span();
        p.advance();
        let t = p.nested("function type return", arrow, parse_type)?;
        let e = t.span().end;
        (Some(Box::new(t)), e)
    } else {
        (None, close.end)
    };
    Ok(TypeExpr::Fn {
        params,
        return_ty,
        is_async,
        span: Span::new(start.start, end),
    })
}

// ---------------------------------------------------------------------------
// Tagged unions (D8)
// ---------------------------------------------------------------------------

fn parse_union_continuation(p: &mut Cursor, first: TypeExpr) -> Result<TypeExpr, ParseError> {
    let first_variant = type_to_variant(first)?;
    parse_union_rest(p, first_variant)
}

/// Continue a single-line union given its already-parsed first variant, then
/// collect any `| variant` tail. Shared by `parse_union_continuation` (first
/// variant is payload-free) and the leading-payload path in
/// `parse_type_decl_body` (`type X = Wrap(P) | ...`).
fn parse_union_rest(p: &mut Cursor, first: UnionVariant) -> Result<TypeExpr, ParseError> {
    let start = first.span.start;
    let mut variants = vec![first];

    while matches!(p.peek(), Token::Pipe) {
        p.advance();
        p.skip_newlines();
        variants.push(parse_variant(p)?);
    }

    let end = variants.last().unwrap().span.end;
    Ok(TypeExpr::Union {
        variants,
        span: Span::new(start, end),
    })
}

fn parse_union_multiline(p: &mut Cursor) -> Result<TypeExpr, ParseError> {
    let start_span = p.peek_span();
    let mut variants = Vec::new();
    while matches!(p.peek(), Token::Pipe) {
        p.advance();
        p.skip_newlines();
        variants.push(parse_variant(p)?);
        p.skip_newlines();
    }
    let end = variants.last().map(|v| v.span.end).unwrap_or(start_span.start);
    Ok(TypeExpr::Union {
        variants,
        span: Span::new(start_span.start, end),
    })
}

fn parse_variant(p: &mut Cursor) -> Result<UnionVariant, ParseError> {
    let start = p.peek_span();
    let (name, _) = p.expect_ident("variant name")?;
    let payload = if matches!(p.peek(), Token::LParen) {
        let (ty, _) = parse_variant_payload(p, &name)?;
        Some(ty)
    } else {
        None
    };
    let end = payload.as_ref().map(|t| t.span().end).unwrap_or(start.end);
    Ok(UnionVariant {
        name,
        payload,
        span: Span::new(start.start, end),
    })
}

/// Parse a variant's parenthesized payload with the cursor on the `(`, and
/// return it with the span of the closing `)`.
///
/// D8 gives a variant one payload, and a multi-field payload is spelled as a
/// record (`Node({ color: Color, left: Tree<K, V> })`), never as a positional
/// tuple: the manifesto's abstraction pillar reads "named records over
/// positional tuples", and position four of a six-field tuple tells a reader
/// nothing while an argument swap still type-checks. The tuple form was always
/// rejected, but by falling off `expect(")")` at the first comma, which named a
/// missing token instead of the rule. Reading the whole list first is what makes
/// the rejection an arity check: it can say how many fields it found and point
/// at the form that carries them.
fn parse_variant_payload(p: &mut Cursor, name: &str) -> Result<(TypeExpr, Span), ParseError> {
    let open = p.peek_span();
    p.advance(); // `(`
    let first = p.nested("union variant payload", open, parse_type)?;
    // A comma directly before `)` is a stray separator on a one-field payload,
    // not a tuple; leave it to the token-level error below.
    if matches!(p.peek(), Token::Comma) && !matches!(p.peek_at(1), Some(Token::RParen)) {
        // Each field is kept as the author's own source text. The parser cannot
        // invent a good name for a field, but it has every type the author
        // listed, and the help is built from those rather than from a fixed
        // example belonging to some other program.
        let mut fields = vec![p.slice(first.span().start, first.span().end).to_string()];
        let mut end = first.span().end;
        while matches!(p.peek(), Token::Comma) {
            p.advance();
            p.skip_newlines();
            if matches!(p.peek(), Token::RParen) {
                break;
            }
            // A field that does not parse is a syntax error in the tail, and
            // that error is the one sitting at the cursor. Swallowing it and
            // reporting the fields that did read made the compiler say `Node`
            // "lists 1 positional fields" on a typo: a sentence that allows one
            // payload and then rejects a variant carrying one.
            let ty = parse_type(p)?;
            fields.push(p.slice(ty.span().start, ty.span().end).to_string());
            end = ty.span().end;
        }
        return Err(ParseError::MultiFieldVariantPayload {
            name: name.to_string(),
            count: fields.len(),
            fields,
            span: Span::new(first.span().start, end),
        });
    }
    let rparen = p.expect(&Token::RParen, "`)` after variant payload")?;
    Ok((first, rparen))
}

/// Convert an arbitrary `TypeExpr` into a `UnionVariant` if possible (first
/// variant in a single-line union: `A | B | C` — `A` was parsed as a path or
/// generic, and we promote it to a variant).
fn type_to_variant(ty: TypeExpr) -> Result<UnionVariant, ParseError> {
    match ty {
        TypeExpr::Path { ref segments, span } if segments.len() == 1 => Ok(UnionVariant {
            name: segments[0].clone(),
            payload: None,
            span,
        }),
        TypeExpr::Generic { span, .. } => {
            // `Name<T>` is syntactically possible but the corpus uses `Name(T)`
            // for variant payloads. Reject generics in variant-head position.
            Err(ParseError::Unexpected {
                found: "generic head in union variant position".to_string(),
                span,
            })
        }
        TypeExpr::Path { span, .. } => Err(ParseError::Unexpected {
            found: "dotted path in union variant position".to_string(),
            span,
        }),
        other => Err(ParseError::Unexpected {
            found: format!("non-variant type {:?} in union", other),
            span: other.span(),
        }),
    }
}
