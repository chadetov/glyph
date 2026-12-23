//! Pratt expression parser. Precedence table from `archive/GLYPH.md §2` (D18).
//!
//! Levels (higher number = tighter binding):
//!   1  member/call/index   .  ?.  []  ()         left-assoc
//!   2  postfix try         ?                     postfix
//!   3  prefix              !  -                  right-assoc
//!   4  multiplicative      *  /  %               left-assoc
//!   5  additive            +  -                  left-assoc
//!  5.5 shift               <<  >>  >>>           left-assoc
//!   6  comparison          <  <=  >  >=          left-assoc
//!   7  equality            ==  !=                left-assoc
//!   8  logical and         &&                    left-assoc
//!   9  logical or          ||                    left-assoc
//!  10  nullish coalesce    ??                    right-assoc
//!  11  prefix await        await                 right-assoc
//!  12  assignment (statement-level, not in expressions)

use glyph_ast::{
    ArrayElem, BinOp, Expr, MatchArm, MatchArmBody, ObjectField, PostfixOp, TemplatePart, UnaryOp,
};
use glyph_lexer::{resolve_escaped_dollars, Span, Token, ESCAPED_DOLLAR};

use crate::cursor::Cursor;
use crate::error::ParseError;
use crate::jsx;
use crate::pat;
use crate::stmt;

pub(crate) fn parse_expr(p: &mut Cursor) -> Result<Expr, ParseError> {
    parse_await(p)
}

// Level 11 — `await expr`
fn parse_await(p: &mut Cursor) -> Result<Expr, ParseError> {
    if matches!(p.peek(), Token::Await) {
        let kw_span = p.peek_span();
        p.advance();
        let expr = p.nested_operand("`await` operand", kw_span, parse_await)?; // right-assoc
        // D18 places `await` (level 11) tighter than the postfix `?` (level 2),
        // so `await x?` means `(await x)?` — the `?` unwraps the awaited
        // `Result`. The recursive operand parse, however, binds the `?` to the
        // inner expression first (yielding `await (x?)`). Rotate it back out so
        // the parse tree matches the precedence table: a trailing `?` on the
        // operand becomes a `?` on the whole `await`.
        //
        // Limitation: Glyph parentheses are not represented in the AST, so an
        // explicitly-grouped `await (x?)` is indistinguishable from `await x?`
        // and gets the same rotation. There is no way to express "unwrap, then
        // await" (await of a try). This is unreachable in well-typed code: it
        // would need a `Result<Promise<T>, E>`, but Glyph has no user-visible
        // bare `Promise<T>` (`await` synthesizes the type; async returns a
        // `Result`). Representing parens would fix it but is not worth the
        // parser-wide churn for an unconstructable case.
        if let Expr::Postfix {
            op: PostfixOp::Try,
            operand,
            span: try_span,
        } = expr
        {
            let awaited_end = operand.span().end;
            let awaited = Expr::Await {
                expr: operand,
                span: Span::new(kw_span.start, awaited_end),
            };
            return Ok(Expr::Postfix {
                op: PostfixOp::Try,
                operand: Box::new(awaited),
                span: Span::new(kw_span.start, try_span.end),
            });
        }
        let end = expr.span().end;
        return Ok(Expr::Await {
            expr: Box::new(expr),
            span: Span::new(kw_span.start, end),
        });
    }
    parse_nullish(p)
}

// Level 10 — `??` right-associative
fn parse_nullish(p: &mut Cursor) -> Result<Expr, ParseError> {
    let left = parse_or(p)?;
    if matches!(p.peek(), Token::QQ) {
        let op_span = p.peek_span();
        p.advance();
        let right = p.nested_operand("`??` operand", op_span, parse_nullish)?; // right-assoc
        let span = Span::new(left.span().start, right.span().end);
        return Ok(Expr::Binary {
            op: BinOp::NullishCoalesce,
            left: Box::new(left),
            right: Box::new(right),
            span,
        });
    }
    Ok(left)
}

// Level 9 — `||` left-assoc
fn parse_or(p: &mut Cursor) -> Result<Expr, ParseError> {
    left_assoc(p, parse_and, &[(Token::PipePipe, BinOp::LogicalOr)])
}

// Level 8 — `&&` left-assoc
fn parse_and(p: &mut Cursor) -> Result<Expr, ParseError> {
    left_assoc(p, parse_bit_or, &[(Token::AmpAmp, BinOp::LogicalAnd)])
}

// Bitwise OR `|` — expression position only (a union/pattern `|` never reaches
// here). Binds tighter than `&&`, looser than `^` (JS precedence).
fn parse_bit_or(p: &mut Cursor) -> Result<Expr, ParseError> {
    left_assoc(p, parse_bit_xor, &[(Token::Pipe, BinOp::BitOr)])
}

// Bitwise XOR `^`.
fn parse_bit_xor(p: &mut Cursor) -> Result<Expr, ParseError> {
    left_assoc(p, parse_bit_and, &[(Token::Caret, BinOp::BitXor)])
}

// Bitwise AND `&` (single `&`; `&&` is logical-and above).
fn parse_bit_and(p: &mut Cursor) -> Result<Expr, ParseError> {
    left_assoc(p, parse_eq, &[(Token::Amp, BinOp::BitAnd)])
}

// Level 7 — `==`, `!=`
fn parse_eq(p: &mut Cursor) -> Result<Expr, ParseError> {
    left_assoc(
        p,
        parse_cmp,
        &[(Token::EqEq, BinOp::Eq), (Token::BangEq, BinOp::NotEq)],
    )
}

// Level 6 — `<`, `<=`, `>`, `>=`
fn parse_cmp(p: &mut Cursor) -> Result<Expr, ParseError> {
    left_assoc(
        p,
        parse_shift,
        &[
            (Token::LAngle, BinOp::Lt),
            (Token::RAngle, BinOp::Gt),
            (Token::LtEq, BinOp::LtEq),
            (Token::GtEq, BinOp::GtEq),
        ],
    )
}

// Level 5.5 — shift `<<`, `>>`, `>>>` (left-assoc). The lexer keeps `<` and `>`
// as single angle tokens so nested generics like `Array<Array<T>>` close
// cleanly; a shift is therefore two or three *adjacent* angle tokens recognized
// here. Generic type arguments are consumed on the postfix/type paths before
// the binary chain runs, so an angle run reaching this level is unambiguously a
// shift. Shifts bind tighter than comparison and looser than additive (JS).
fn parse_shift(p: &mut Cursor) -> Result<Expr, ParseError> {
    let mut left = parse_add(p)?;
    while let Some(op) = peek_shift_op(p) {
        let count = match op {
            BinOp::UShr => 3,
            _ => 2,
        };
        for _ in 0..count {
            p.advance();
        }
        let right = parse_add(p)?;
        let span = Span::new(left.span().start, right.span().end);
        left = Expr::Binary {
            op,
            left: Box::new(left),
            right: Box::new(right),
            span,
        };
    }
    Ok(left)
}

// Recognize an adjacent `<<`, `>>>`, or `>>` shift operator at the cursor.
// Adjacency (each angle token abutting the next, no intervening whitespace) is
// required, so `Foo<T> > x` never reads as a shift and `a > > b` is not
// silently accepted. `>>>` is checked before `>>` so the three-token form wins.
fn peek_shift_op(p: &mut Cursor) -> Option<BinOp> {
    let (l0, r0) = match p.peek() {
        Token::LAngle => (true, false),
        Token::RAngle => (false, true),
        _ => return None,
    };
    let l1 = matches!(p.peek_at(1), Some(Token::LAngle));
    let r1 = matches!(p.peek_at(1), Some(Token::RAngle));
    let r2 = matches!(p.peek_at(2), Some(Token::RAngle));
    let adjacent = |p: &mut Cursor, a: usize, b: usize| match (p.peek_span_at(a), p.peek_span_at(b)) {
        (Some(sa), Some(sb)) => sa.end == sb.start,
        _ => false,
    };
    if l0 && l1 && adjacent(p, 0, 1) {
        Some(BinOp::Shl)
    } else if r0 && r1 && r2 && adjacent(p, 0, 1) && adjacent(p, 1, 2) {
        Some(BinOp::UShr)
    } else if r0 && r1 && adjacent(p, 0, 1) {
        Some(BinOp::Shr)
    } else {
        None
    }
}

// Level 5 — `+`, `-`
fn parse_add(p: &mut Cursor) -> Result<Expr, ParseError> {
    left_assoc(p, parse_mul, &[(Token::Plus, BinOp::Add), (Token::Minus, BinOp::Sub)])
}

// Level 4 — `*`, `/`, `%`
fn parse_mul(p: &mut Cursor) -> Result<Expr, ParseError> {
    left_assoc(
        p,
        parse_unary,
        &[
            (Token::Star, BinOp::Mul),
            (Token::Slash, BinOp::Div),
            (Token::Percent, BinOp::Rem),
        ],
    )
}

// Level 3 — prefix `!`, `-` (right-associative).
fn parse_unary(p: &mut Cursor) -> Result<Expr, ParseError> {
    let span = p.peek_span();
    match p.peek() {
        Token::Bang => {
            p.advance();
            let operand = p.nested_operand("unary operand", span, parse_unary)?;
            let end = operand.span().end;
            Ok(Expr::Unary {
                op: UnaryOp::Not,
                operand: Box::new(operand),
                span: Span::new(span.start, end),
            })
        }
        Token::Minus => {
            p.advance();
            let operand = p.nested_operand("unary operand", span, parse_unary)?;
            let end = operand.span().end;
            Ok(Expr::Unary {
                op: UnaryOp::Neg,
                operand: Box::new(operand),
                span: Span::new(span.start, end),
            })
        }
        Token::Tilde => {
            p.advance();
            let operand = p.nested_operand("unary operand", span, parse_unary)?;
            let end = operand.span().end;
            Ok(Expr::Unary {
                op: UnaryOp::BitNot,
                operand: Box::new(operand),
                span: Span::new(span.start, end),
            })
        }
        _ => parse_postfix(p),
    }
}

// Level 2 (postfix `?`) and Level 1 (member/call/index) both attach here.
// We parse the primary, then loop on the tightest binders.
fn parse_postfix(p: &mut Cursor) -> Result<Expr, ParseError> {
    let mut expr = parse_primary(p)?;
    loop {
        // D104: a call's `(` and an index's `[` stand on the line of what they
        // apply to, so one that begins a line starts a new expression instead
        // of calling or indexing the line above. The lexer drops newlines
        // inside braces (D1), so the source is the only record of the break.
        if matches!(p.peek(), Token::LParen | Token::LBracket) && p.line_break_before_current() {
            break;
        }
        match p.peek() {
            // Level 1: member access
            Token::Dot => {
                p.advance();
                let (name, name_span) = p.expect_member_name("identifier after `.`")?;
                let start = expr.span().start;
                expr = Expr::Member {
                    object: Box::new(expr),
                    field: name,
                    optional: false,
                    span: Span::new(start, name_span.end),
                };
            }
            // Level 1: optional chaining (D18)
            Token::QDot => {
                p.advance();
                let (name, name_span) = p.expect_member_name("identifier after `?.`")?;
                let start = expr.span().start;
                expr = Expr::Member {
                    object: Box::new(expr),
                    field: name,
                    optional: true,
                    span: Span::new(start, name_span.end),
                };
            }
            // Level 1: call (with optional generic type args `<T1, T2>` before
            // the call args). Heuristic lookahead disambiguates from `<` as a
            // comparison operator; see `looks_like_generic_call`. Cheap
            // receiver-shape filter runs first so the full scan only fires on
            // callable expressions.
            Token::LAngle => {
                if !is_callable_receiver(&expr) {
                    break;
                }
                let lt = p.peek_span().start;
                let tight = p.slice(expr.span().end, lt).is_empty();
                match looks_like_generic_call(p) {
                    GenericLookahead::Call => {}
                    GenericLookahead::Comparison => break,
                    // Only a `<` written against its callee whose contents
                    // cannot be a value: `id<int>`, `f<Array<T>>`,
                    // `g<fn(int) -> int>`. Anything else between the angle
                    // brackets may be a value (`a<b>`, `id<Open>`), so with
                    // `(c)` below it parses as the comparison it was before
                    // G813, and a user type name keeps E0228 (G813's open
                    // half: telling `Box` from a value needs the resolver).
                    GenericLookahead::ParenOnNextLine { close, open }
                        if tight && type_args_cannot_be_a_value(p, close) =>
                    {
                        return Err(generic_call_on_next_line(p, &expr, close, open));
                    }
                    GenericLookahead::ParenOnNextLine { .. } => break,
                }
                let type_args = parse_generic_call_type_args(p)?;
                let open = p.peek_span();
                p.advance(); // `(` (lookahead already confirmed)
                let args = p.nested("call argument list", open, |p| {
                    p.parse_comma_separated(&Token::RParen, true, parse_expr)
                })?;
                let close = p.expect(&Token::RParen, "`)`")?;
                let start = expr.span().start;
                expr = Expr::Call {
                    callee: Box::new(expr),
                    type_args,
                    args,
                    span: Span::new(start, close.end),
                };
            }
            // Level 1: call
            Token::LParen => {
                let open = p.peek_span();
                p.advance();
                let args = p.nested("call argument list", open, |p| {
                    p.parse_comma_separated(&Token::RParen, true, parse_expr)
                })?;
                let close = p.expect(&Token::RParen, "`)`")?;
                let start = expr.span().start;
                expr = Expr::Call {
                    callee: Box::new(expr),
                    type_args: Vec::new(),
                    args,
                    span: Span::new(start, close.end),
                };
            }
            // Level 1: index
            Token::LBracket => {
                let open = p.peek_span();
                p.advance();
                let index = p.nested_operand("index expression", open, parse_expr)?;
                let close = p.expect(&Token::RBracket, "`]`")?;
                let start = expr.span().start;
                expr = Expr::Index {
                    object: Box::new(expr),
                    index: Box::new(index),
                    span: Span::new(start, close.end),
                };
            }
            // Level 2: postfix `?` (Result-propagation try). Binds tighter than `.`
            // per D18 — but appears at this level because we already consumed
            // member/call/index above and now check for `?` to extend the chain.
            Token::Question => {
                let q_span = p.peek_span();
                p.advance();
                let start = expr.span().start;
                expr = Expr::Postfix {
                    op: PostfixOp::Try,
                    operand: Box::new(expr),
                    span: Span::new(start, q_span.end),
                };
            }
            _ => break,
        }
    }
    Ok(expr)
}

// The constructor reference in a `new` expression: a primary followed by member
// (`a.b.C`) and index (`a[k]`) accesses only. A call is NOT consumed here — the
// `(` starts the constructor's own argument list, which `new` owns. So
// `new a.b.C(args)` constructs `a.b.C`, and a later `.foo()` chains on the
// instance in `parse_postfix`, giving `(new a.b.C(args)).foo()`.
fn parse_new_callee(p: &mut Cursor) -> Result<Expr, ParseError> {
    let mut expr = parse_primary(p)?;
    loop {
        match p.peek() {
            Token::Dot => {
                p.advance();
                let (name, name_span) = p.expect_member_name("identifier after `.`")?;
                let start = expr.span().start;
                expr = Expr::Member {
                    object: Box::new(expr),
                    field: name,
                    optional: false,
                    span: Span::new(start, name_span.end),
                };
            }
            Token::LBracket => {
                let open = p.peek_span();
                p.advance();
                let index = p.nested_operand("index expression", open, parse_expr)?;
                let close = p.expect(&Token::RBracket, "`]`")?;
                let start = expr.span().start;
                expr = Expr::Index {
                    object: Box::new(expr),
                    index: Box::new(index),
                    span: Span::new(start, close.end),
                };
            }
            _ => break,
        }
    }
    Ok(expr)
}

// Primary atoms.
fn parse_primary(p: &mut Cursor) -> Result<Expr, ParseError> {
    let span = p.peek_span();
    match p.peek().clone() {
        // Interop constructor (D37): `new Kafka(args)` / `new pkg.Client<T>(args)`.
        // Glyph has no class *definitions*; `new` only instantiates an imported
        // or external type. The callee is parsed without swallowing a call, then
        // optional generic type args, then the required constructor arguments.
        Token::New => {
            p.advance();
            let callee = parse_new_callee(p)?;
            let type_args = if matches!(p.peek(), Token::LAngle)
                && matches!(looks_like_generic_call(p), GenericLookahead::Call)
            {
                parse_generic_call_type_args(p)?
            } else {
                Vec::new()
            };
            let open = p.expect(&Token::LParen, "`(` for constructor arguments after `new`")?;
            let args = p.nested("constructor argument list", open, |p| {
                p.parse_comma_separated(&Token::RParen, true, parse_expr)
            })?;
            let close = p.expect(&Token::RParen, "`)`")?;
            Ok(Expr::New {
                callee: Box::new(callee),
                type_args,
                args,
                span: Span::new(span.start, close.end),
            })
        }
        Token::Number(raw) => {
            p.advance();
            Ok(Expr::Number { raw, span })
        }
        Token::String(value) => {
            p.advance();
            // D22: split into a TemplateString iff the value contains a `${...}`.
            // `split_template_parts` walks the bytes once; absent any
            // interpolation it returns `None` and we keep the plain String.
            match split_template_parts(p.source(), &value, span)? {
                Some(parts) => Ok(Expr::TemplateString { parts, span }),
                // No interpolation: resolve any escaped-`$` marker to a literal
                // `$` so the AST carries the real value.
                None => Ok(Expr::String {
                    value: resolve_escaped_dollars(&value).into_owned(),
                    span,
                }),
            }
        }
        Token::True => {
            p.advance();
            Ok(Expr::Bool { value: true, span })
        }
        Token::False => {
            p.advance();
            Ok(Expr::Bool { value: false, span })
        }
        Token::Void => {
            p.advance();
            Ok(Expr::Void { span })
        }
        // `extern_ts("<raw ts>")` — the expression-level escape hatch. Recognized
        // only in this exact shape, so a user identifier `extern_ts` used any
        // other way is unaffected.
        Token::Identifier(ref name)
            if name.as_ref() == "extern_ts" && matches!(p.peek_at(1), Some(Token::LParen)) =>
        {
            parse_extern_ts_expr(p, span.start)
        }
        Token::Identifier(name) => {
            p.advance();
            Ok(Expr::Ident { name, span })
        }
        // "Soft" keywords that can act as identifiers in expression position.
        // These are modifiers (owned, resource, mut, async, as) that don't
        // start expressions, plus a few that the corpus uses as variable
        // names. The full contextual-keyword refactor is a day 4 cleanup.
        ref t if is_soft_keyword_in_expr_position(t) => {
            let text = t.as_field_name().expect("soft keyword has text");
            p.advance();
            Ok(Expr::Ident {
                name: std::sync::Arc::from(text),
                span,
            })
        }
        Token::LParen => {
            // Parenthesized expression; no tuples in v0.
            p.advance();
            p.skip_newlines();
            let inner = p.nested("parenthesized expression", span, parse_expr)?;
            p.skip_newlines();
            p.expect(&Token::RParen, "`)`")?;
            Ok(inner)
        }
        Token::LBracket => parse_array_literal(p),
        Token::LBrace => parse_object_literal(p),
        Token::LAngle if is_jsx_lookahead(p) => {
            let elem = jsx::parse_jsx_element(p, jsx::Placement::Outermost)?;
            Ok(Expr::Jsx(elem))
        }
        Token::Match => p.nested("`match` expression", span, |p| parse_match(p, span)),
        Token::Fn | Token::Async => p.nested("lambda", span, |p| parse_lambda(p, span)),
        other => Err(ParseError::Unexpected {
            found: format!("{other:?}"),
            span,
        }),
    }
}

/// Parse `extern_ts("<raw ts>")` in expression position. The argument must be a
/// single plain string literal; its contents become the raw TypeScript.
fn parse_extern_ts_expr(p: &mut Cursor, start: u32) -> Result<Expr, ParseError> {
    p.advance(); // `extern_ts`
    p.expect(&Token::LParen, "`(` after `extern_ts`")?;
    let raw = match p.peek().clone() {
        Token::String(s) => {
            p.advance();
            resolve_escaped_dollars(&s).into_owned()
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
    Ok(Expr::Extern {
        raw,
        span: Span::new(start, close.end),
    })
}

fn parse_array_literal(p: &mut Cursor) -> Result<Expr, ParseError> {
    let open = p.expect(&Token::LBracket, "`[`")?;
    let elements = p.nested("array literal", open, |p| {
        p.parse_comma_separated(&Token::RBracket, true, |p| {
            if matches!(p.peek(), Token::DotDotDot) {
                p.advance();
                Ok(ArrayElem::Spread(parse_expr(p)?))
            } else {
                Ok(ArrayElem::Expr(parse_expr(p)?))
            }
        })
    })?;
    let close = p.expect(&Token::RBracket, "`]`")?;
    Ok(Expr::Array {
        elements,
        span: Span::new(open.start, close.end),
    })
}

/// Real match parser (D2/D3/D9). Arms separated by trailing-comma.
fn parse_match(p: &mut Cursor, start_span: Span) -> Result<Expr, ParseError> {
    p.expect(&Token::Match, "`match`")?;
    let scrutinee = parse_expr(p)?;
    p.skip_newlines();
    p.expect(&Token::LBrace, "`{` after match scrutinee")?;
    p.skip_newlines();

    let mut arms = Vec::new();
    while !matches!(p.peek(), Token::RBrace) {
        let arm = parse_match_arm(p)?;
        arms.push(arm);
        // D2: trailing comma required on every arm, including the last.
        if matches!(p.peek(), Token::Comma) {
            p.advance();
        } else if !matches!(p.peek(), Token::RBrace) {
            return Err(ParseError::Expected {
                expected: "`,` after match arm (D2)",
                found: format!("{:?}", p.peek()),
                span: p.peek_span(),
                line_start: p.opener_at_line_start(),
            });
        }
        p.skip_newlines();
    }
    let close = p.expect(&Token::RBrace, "`}`")?;
    Ok(Expr::Match {
        scrutinee: Box::new(scrutinee),
        arms,
        span: Span::new(start_span.start, close.end),
    })
}

fn parse_match_arm(p: &mut Cursor) -> Result<MatchArm, ParseError> {
    let arm_start = p.peek_span();
    let pattern = pat::parse_arm_pattern(p)?;
    p.expect(&Token::FatArrow, "`=>` in match arm")?;
    let body = if matches!(p.peek(), Token::LBrace) {
        // Disambiguate "block body" from "object-literal expression body":
        //   Ok(value) => Ok(value),               // expression
        //   FileNotReadable({ path }) => "...",   // expression (NOT a block)
        //   Some(_) => { stmt1 ... stmtN },       // real block
        if looks_like_object_literal(p) {
            MatchArmBody::Expr(parse_expr(p)?)
        } else {
            MatchArmBody::Block(stmt::parse_block(p)?)
        }
    } else if is_statement_arm_body_starter(p.peek()) {
        // Allow a single statement as the arm body, e.g.
        //   Ok(_) => return 0,
        //   Ok(value) => mut result[key] = value,
        // Wrap it in a synthetic one-statement block.
        let stmt = stmt::parse_one_stmt(p)?;
        let span = stmt.span();
        match stmt {
            // Expression statements come through as Stmt::Expr — unwrap.
            glyph_ast::Stmt::Expr(e) => MatchArmBody::Expr(e),
            other => MatchArmBody::Block(glyph_ast::Block {
                stmts: vec![other],
                span,
            }),
        }
    } else {
        let e = parse_expr(p)?;
        // `X => x = 1,` is an assignment with no `mut`. Without this the arm
        // body parses as the bare expression `x` and the arm loop reports the
        // unrelated "expected `,` after match arm" against the `=` (D5).
        if matches!(p.peek(), Token::Equals) {
            return Err(ParseError::MissingMutOnAssignment {
                span: Span::new(e.span().start, p.peek_span().end),
            });
        }
        MatchArmBody::Expr(e)
    };
    let end = match &body {
        MatchArmBody::Expr(e) => e.span().end,
        MatchArmBody::Block(b) => b.span.end,
    };
    Ok(MatchArm {
        pattern,
        body,
        span: Span::new(arm_start.start, end),
    })
}

/// Tokens that mark a match-arm body as a single statement rather than an
/// expression. Per D5 (`mut`) and the corpus's use of bare `return`, `let`,
/// `for`, `loop`, `break`, `continue` in arm-body position.
fn is_statement_arm_body_starter(t: &Token) -> bool {
    matches!(
        t,
        Token::Mut
            | Token::Return
            | Token::Let
            | Token::For
            | Token::Loop
            | Token::Break
            | Token::Continue
    )
}

/// Lookahead heuristic: starting at `{`, is the next non-whitespace structure
/// `key :` (object literal)? Used only to disambiguate match-arm bodies. The
/// key may be an identifier, a soft keyword (per `Token::as_field_name`), or a
/// quoted string key (`{ "Content-Type": v }`) — no block can start with a
/// string literal followed by `:`, so the string case is unambiguous.
fn looks_like_object_literal(p: &mut Cursor) -> bool {
    let is_keyish = matches!(p.peek_at(1), Some(Token::Identifier(_)))
        || matches!(p.peek_at(1), Some(Token::String(_)))
        || p.peek_at(1).is_some_and(|t| t.as_field_name().is_some());
    let is_spread = matches!(p.peek_at(1), Some(Token::DotDotDot));
    let next_is_colon = matches!(p.peek_at(2), Some(Token::Colon));
    (is_keyish && next_is_colon) || is_spread
}

fn parse_object_literal(p: &mut Cursor) -> Result<Expr, ParseError> {
    let open = p.expect(&Token::LBrace, "`{`")?;
    let fields = p.nested("object literal", open, |p| {
        p.parse_comma_separated(&Token::RBrace, true, parse_object_field)
    })?;
    let close = p.expect(&Token::RBrace, "`}`")?;
    Ok(Expr::Object {
        fields,
        span: Span::new(open.start, close.end),
    })
}

/// One `key: value` (or `...spread`) entry of an object literal. A named
/// function rather than a closure so the literal's whole field list can be
/// parsed one nesting level deeper in a single `nested` call.
fn parse_object_field(p: &mut Cursor) -> Result<ObjectField, ParseError> {
    if matches!(p.peek(), Token::DotDotDot) {
        let spread_span = p.peek_span();
        p.advance();
        let value = parse_expr(p)?;
        let end = value.span().end;
        return Ok(ObjectField::Spread {
            value,
            span: Span::new(spread_span.start, end),
        });
    }
    let key_span = p.peek_span();
    // A key is an identifier/keyword, or a quoted string for names that
    // are not identifiers (e.g. `"Content-Type"`). Interpolation in a key
    // is not allowed (no computed keys).
    let key: std::sync::Arc<str> = match p.peek().clone() {
        Token::String(value) => {
            if value.contains("${") {
                return Err(ParseError::Expected {
                    expected: "a plain string key (interpolation is not allowed in object keys)",
                    found: "interpolated string".to_string(),
                    span: key_span,
                    line_start: None,
                });
            }
            p.advance();
            // `\${` in a key is a literal `${`; resolve the marker.
            std::sync::Arc::from(resolve_escaped_dollars(&value).as_ref())
        }
        _ => p.expect_field_name("object literal field name or string")?.0,
    };
    // D10 forbids shorthand; the colon is required.
    p.expect(&Token::Colon, "`:` after field name (D10: no shorthand)")?;
    let value = parse_expr(p)?;
    let end = value.span().end;
    Ok(ObjectField::KeyValue {
        key,
        key_span,
        value,
        span: Span::new(key_span.start, end),
    })
}

fn parse_lambda(p: &mut Cursor, start_span: Span) -> Result<Expr, ParseError> {
    // An optional `async` prefix (`async fn(x) { await ... }`) makes the lambda
    // emit an `async` arrow, so a task thunk can await inside a closure.
    let is_async = if matches!(p.peek(), Token::Async) {
        p.advance();
        true
    } else {
        false
    };
    p.expect(&Token::Fn, "`fn` (lambda)")?;
    p.expect(&Token::LParen, "`(` after `fn`")?;
    // Type annotations are optional inside a lambda (corpus has both
    // `fn(input) { ... }` and `fn(post: Post) { ... }`). An omitted one is
    // recorded as `None`, never as a type: "not typed here" and a written
    // `unknown` are different things to the checker, the formatter and the
    // emitter alike.
    let params = p.parse_comma_separated(&Token::RParen, true, |p| {
        let (name, name_span) = p.expect_ident("parameter name")?;
        let ty = if matches!(p.peek(), Token::Colon) {
            p.advance();
            Some(crate::types::parse_type(p)?)
        } else {
            None
        };
        let end = ty.as_ref().map_or(name_span.end, |t| t.span().end);
        // D25: lambda parameters borrow in v1; `owned` consumers are declared
        // `fn`s. A lambda taking ownership is forward-compatible.
        Ok(glyph_ast::LambdaParam {
            name,
            ty,
            span: Span::new(name_span.start, end),
        })
    })?;
    p.expect(&Token::RParen, "`)`")?;
    let return_ty = if matches!(p.peek(), Token::Arrow) {
        p.advance();
        Some(crate::types::parse_type(p)?)
    } else {
        None
    };
    let body = stmt::parse_block(p)?;
    let end = body.span.end;
    Ok(Expr::Lambda {
        params,
        return_ty,
        body,
        is_async,
        span: Span::new(start_span.start, end),
    })
}

/// D22: split a de-escaped string value into template parts.
///
/// Returns `Ok(None)` when the string contains no `${`; the caller keeps it
/// as a plain `Expr::String`. Returns `Ok(Some(parts))` when interpolation is
/// present; parts alternate `Text` and `Expr` and the expression inside each
/// `${...}` is parsed via `crate::parse_expression`.
///
/// Every span inside the template is a byte range of `source`, the text the
/// string literal at `span` was lexed from (G435). The lexer reports which
/// source bytes each character of the value came from
/// ([`glyph_lexer::string_char_spans`]), so text before an interpolation
/// may hold escapes, `\${`, non-ASCII characters or line breaks without
/// moving it. A `Text` part spans its run of text and an `Expr` part spans
/// `${` through `}`. The expression is parsed at the offset its first byte
/// was written at, so its nodes land on their own text.
///
/// Inside the `${}` of a `"..."` string a backslash is refused (D22, G441).
/// Its one use there was `\"x\"`, a way around the rule that a string
/// literal is not nested in a `"..."` interpolation, and an escape is shorter
/// in the value than in the source, so every node after it would sit that
/// many bytes early. With the refusal every span inside a template is exact
/// by construction. A `"""..."""` string decodes no escapes, so a
/// backslash inside its `${}` is the byte as written and stays allowed.
///
/// Brace nesting inside an interpolation is tracked so `${{a: 1}.a}` works
/// (the outer `{` belongs to the interpolation, the inner `{` is an object
/// literal). String literals inside interpolations are also handled.
fn split_template_parts(
    source: &str,
    value: &str,
    span: glyph_lexer::Span,
) -> Result<Option<Vec<TemplatePart>>, ParseError> {
    // Iterate over chars, not bytes: template text may be non-ASCII, and the
    // escaped-`$` marker (`ESCAPED_DOLLAR`) is a multi-byte codepoint.
    let chars: Vec<char> = value.chars().collect();
    let mut parts: Vec<TemplatePart> = Vec::new();
    let mut text_buf = String::new();
    // The char index where the pending text run began.
    let mut text_start = 0;
    let mut saw_interp = false;
    // The source bytes of each char of `value`, read once the string turns
    // out to be a template.
    let mut char_spans: Option<Vec<(u32, u32)>> = None;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        // The marker escapes the character after it: an escaped `\$` (written
        // `\${`) is a literal `$`, never the start of an interpolation, and a
        // doubled marker is the codepoint itself.
        if c == ESCAPED_DOLLAR {
            if let Some(&escaped) = chars.get(i + 1) {
                text_buf.push(escaped);
            }
            i += 2;
            continue;
        }
        if c == '$' && i + 1 < chars.len() && chars[i + 1] == '{' {
            saw_interp = true;
            let at = char_spans
                .get_or_insert_with(|| template_char_spans(source, value, span, chars.len()))
                .as_slice();
            if !text_buf.is_empty() {
                parts.push(TemplatePart::Text {
                    content: std::mem::take(&mut text_buf),
                    span: Span::new(at[text_start].0, at[i - 1].1),
                });
            }
            let dollar = i;
            i += 2;
            let interp_start = i;
            let mut depth: i32 = 1;
            let mut in_str = false;
            while i < chars.len() {
                let b = chars[i];
                if in_str {
                    if b == '\\' && i + 1 < chars.len() {
                        i += 2;
                        continue;
                    }
                    if b == '"' {
                        in_str = false;
                    }
                    i += 1;
                    continue;
                }
                match b {
                    '"' => in_str = true,
                    '{' => depth += 1,
                    '}' => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
                i += 1;
            }
            // A backslash inside the `${}` of a `"..."` string (G441): every
            // character of the value that came from an escape starts at a
            // `\` in the source. A triple-quoted string has no escapes, so a
            // `\` there is a character as written.
            let triple = source.get(span.start as usize..).is_some_and(|r| r.starts_with("\"\"\""));
            if !triple {
                let escape = (interp_start..i)
                    .map(|k| at[k])
                    .find(|&(a, _)| source.as_bytes().get(a as usize) == Some(&b'\\'));
                if let Some((a, b)) = escape {
                    return Err(ParseError::EscapeInInterpolation {
                        escape: source[a as usize..b as usize].to_string(),
                        hoist: hoist_parts(source, span, &chars, at, dollar, interp_start, i),
                        span: Span::new(a, b),
                    });
                }
            }
            if depth != 0 {
                // The usual cause is a string literal nested inside `${...}`
                // (`"...${f("x")}..."`): the lexer ends the outer string at the
                // first inner quote, leaving the `${` unmatched. A v1 limitation
                // (a lexer template-literal mode is the v1.1 fix); the workaround
                // is to hoist the interpolation into a `let`.
                return Err(ParseError::Expected {
                    expected: "matching `}` for `${...}` (a nested string literal inside `${...}` is not supported in v1 — hoist it into a `let`)",
                    found: "end of string literal".to_string(),
                    span,
                    line_start: None,
                });
            }
            let interp_source: String = chars[interp_start..i].iter().collect();
            // Parse the interpolation behind as many spaces as there are bytes
            // before its first character in the source, so every node's span
            // is its byte range in the file. The ranges are also what keeps
            // two interpolations apart: the resolution map is keyed by span,
            // and `${mark} ${name}` parsed from offset 0 would give both idents
            // the key `(0,4)`.
            let base = at[interp_start].0 as usize;
            let padded = format!(
                "{}{}",
                " ".repeat(base),
                resolve_escaped_dollars(&interp_source)
            );
            let inner_expr = crate::parse_expression(&padded).map_err(|e| match e {
                // A string nested in this interpolation broke the same rule.
                // The padding put its span on the file's bytes, so it is
                // reported where it was written.
                ParseError::EscapeInInterpolation { .. } => e,
                e => ParseError::Expected {
                    expected: "valid expression inside `${...}` template interpolation",
                    found: format!("{e}"),
                    span,
                    line_start: None,
                },
            })?;
            parts.push(TemplatePart::Expr {
                value: inner_expr,
                span: Span::new(at[dollar].0, at[i].1),
            });
            i += 1;
            text_start = i;
            continue;
        }
        text_buf.push(c);
        i += 1;
    }
    if !saw_interp {
        return Ok(None);
    }
    if !text_buf.is_empty() {
        let at = char_spans.as_deref().unwrap_or_default();
        parts.push(TemplatePart::Text {
            content: text_buf,
            span: Span::new(at[text_start].0, at[chars.len() - 1].1),
        });
    }
    Ok(Some(parts))
}

/// What the E0002 help for a backslash inside a `${}` writes out (G441,
/// record 174): the interpolation's expression as decoded, and the string's
/// text before and after that `${}` as written. `None` when the expression
/// cannot be shown as one line of plain code (a line break, a nested `${}`,
/// a backtick that would end the help's code span) or the interpolation is
/// not closed, so the help falls back to words.
fn hoist_parts(
    source: &str,
    span: Span,
    chars: &[char],
    at: &[(u32, u32)],
    dollar: usize,
    interp_start: usize,
    close: usize,
) -> Option<crate::error::Hoist> {
    if close >= chars.len() {
        return None;
    }
    let raw: String = chars[interp_start..close].iter().collect();
    let expr = resolve_escaped_dollars(&raw).trim().to_string();
    let before = source.get(span.start as usize + 1..at[dollar].0 as usize)?.to_string();
    let after = source.get(at[close].1 as usize..(span.end as usize).checked_sub(1)?)?.to_string();
    let plain = |t: &str| !t.contains(['\n', '\r', '`']);
    if expr.is_empty() || expr.contains("${") || !plain(&expr) || !plain(&before) || !plain(&after) {
        return None;
    }
    Some(crate::error::Hoist { expr, before, after })
}

/// The source bytes of each of the `len` chars of the string value lexed at
/// `span`. The lexer produced `value` from that same text, so the two agree
/// by construction. Should a caller ever hand in a value and span that do not
/// belong together, every char is placed just inside the opening quote
/// rather than indexing past the end.
fn template_char_spans(source: &str, value: &str, span: Span, len: usize) -> Vec<(u32, u32)> {
    match glyph_lexer::string_char_spans(source, span.start as usize) {
        Some(spans) if spans.len() == len => spans,
        _ => {
            debug_assert!(false, "the string at {span:?} does not lex to {value:?}");
            vec![(span.start + 1, span.start + 1); len]
        }
    }
}

/// Only `Ident`, `Member`, and `Call` expressions can be the receiver of a
/// generic call. Filtering on the receiver shape skips the full
/// `looks_like_generic_call` scan for the common case of `a < b` comparisons.
fn is_callable_receiver(e: &Expr) -> bool {
    matches!(e, Expr::Ident { .. } | Expr::Member { .. } | Expr::Call { .. })
}

/// Conservative lookahead heuristic: from the current `<` token, scan ahead to
/// see if we have a balanced `<...>` followed immediately by `(`. Tokens that
/// can't appear inside a type expression (most binary operators, statement
/// keywords) abort the scan — preferring the comparison interpretation.
///
/// This is the standard "speculate at `<`" heuristic; TypeScript uses a
/// similar approach. False positives are possible for code like `a < b > (c)`
/// where the parens are unrelated — that's an accepted limitation.
fn looks_like_generic_call(p: &mut Cursor) -> GenericLookahead {
    match scan_generic_call(p) {
        Some(found) => found,
        None => GenericLookahead::Comparison,
    }
}

/// What the scan at a `<` after a callable found.
enum GenericLookahead {
    /// `f<T>(x)`: a generic call.
    Call,
    /// `<` is a comparison.
    Comparison,
    /// `f<T>` with its `(` at the start of the next line (G813). D104 keeps a
    /// call's `(` on the line of what it calls, so this is not a call; it
    /// would have been one with the `(` moved up. `close` is the `>`'s
    /// lookahead offset and `open` the `(`'s.
    ParenOnNextLine { close: usize, open: usize },
}

fn scan_generic_call(p: &mut Cursor) -> Option<GenericLookahead> {
    debug_assert!(matches!(p.peek(), Token::LAngle));
    let no = Some(GenericLookahead::Comparison);
    // O(1) first-token filter — a type expression must begin with an
    // identifier, `void`, `fn`, or an inline record `{`. Anything else means
    // the `<` was a comparison.
    match p.peek_at(1) {
        Some(Token::Identifier(_) | Token::Void | Token::Fn | Token::LBrace) => {}
        _ => return no,
    }
    let mut angle: i32 = 0;
    let mut paren: i32 = 0;
    let mut bracket: i32 = 0;
    let mut brace: i32 = 0;
    let mut i: usize = 0;
    loop {
        let tok = match p.peek_at(i) {
            Some(t) => t,
            None => return no,
        };
        match tok {
            Token::Eof | Token::Newline => return no,
            // Tokens that can't appear inside a type expression. Hitting any
            // of these means the `<` was a comparison after all.
            Token::Equals
            | Token::EqEq
            | Token::BangEq
            | Token::AmpAmp
            | Token::PipePipe
            | Token::QQ
            | Token::QDot
            | Token::Plus
            | Token::Star
            | Token::Slash
            | Token::Percent
            | Token::Bang
            | Token::Return
            | Token::Let
            | Token::Const
            | Token::Mut
            | Token::Match
            | Token::For
            | Token::Loop
            | Token::Break
            | Token::Continue
            | Token::If
            | Token::Await
            | Token::FatArrow => return no,
            Token::LParen => paren += 1,
            Token::RParen => {
                paren -= 1;
                if paren < 0 {
                    return no;
                }
            }
            Token::LBracket => bracket += 1,
            Token::RBracket => {
                bracket -= 1;
                if bracket < 0 {
                    return no;
                }
            }
            Token::LBrace => brace += 1,
            Token::RBrace => {
                brace -= 1;
                if brace < 0 {
                    return no;
                }
            }
            Token::LAngle if paren == 0 && bracket == 0 && brace == 0 => angle += 1,
            Token::RAngle if paren == 0 && bracket == 0 && brace == 0 => {
                angle -= 1;
                if angle == 0 {
                    // D104: the call's `(` stands on the line of the `>`. One
                    // that begins the next line starts a new expression, so
                    // the `<` was not a generic call's (G813 names that case).
                    let mut open = i + 1;
                    while matches!(p.peek_at(open), Some(Token::Newline)) {
                        open += 1;
                    }
                    if !matches!(p.peek_at(open), Some(Token::LParen)) {
                        return no;
                    }
                    let same_line = match (p.peek_span_at(i), p.peek_span_at(open)) {
                        (Some(close), Some(paren)) => !p.slice(close.end, paren.start).contains('\n'),
                        _ => false,
                    };
                    return Some(match same_line {
                        true => GenericLookahead::Call,
                        false => GenericLookahead::ParenOnNextLine { close: i, open },
                    });
                }
            }
            _ => {}
        }
        i += 1;
        if i > 200 {
            return no;
        }
    }
}

/// Whether the tokens between the `<` at the cursor and the `>` at lookahead
/// offset `close` can only be a type, judged by syntax alone: one primitive
/// type name, a type application (a nested `<`), or a function type. A bare
/// name, a variant or a record type may also read as a value, so they are not
/// (G813, record 289). `void` is left out: `id<void>` above `(3)` passed
/// `--no-tsc` as a comparison before G813, and still does.
fn type_args_cannot_be_a_value(p: &mut Cursor, close: usize) -> bool {
    const PRIMITIVES: [&str; 7] = ["int", "number", "string", "bool", "bigint", "unknown", "never"];
    if close < 2 {
        return false;
    }
    let first = p.peek_at(1).cloned();
    let second = p.peek_at(2).cloned();
    match (first, second) {
        (Some(Token::Fn), _) | (Some(Token::Async), Some(Token::Fn)) => return true,
        (Some(Token::Identifier(name)), _) if close == 2 && PRIMITIVES.contains(&name.as_ref()) => {
            return true
        }
        _ => {}
    }
    (1..close).any(|k| matches!(p.peek_at(k), Some(Token::LAngle)))
}

/// E0002 for `f<T>` followed by a `(` that begins the next line (G813): the
/// line break makes it something other than the call it would be with the `(`
/// on the line of the `>` (D104). The message names the callee as written and
/// the help writes the call joined up.
fn generic_call_on_next_line(
    p: &mut Cursor,
    callee: &Expr,
    close: usize,
    open: usize,
) -> ParseError {
    let start = callee.span().start;
    let close_span = p.peek_span_at(close).unwrap_or_else(|| p.peek_span());
    let open_span = p.peek_span_at(open).unwrap_or(close_span);
    let written = p.slice(start, close_span.end).to_string();
    // The argument list up to its matching `)`, when the scan finds it.
    let mut depth = 0i32;
    let mut args = None;
    let mut k = open;
    while let Some(tok) = p.peek_at(k) {
        match tok {
            Token::LParen => depth += 1,
            Token::RParen => {
                depth -= 1;
                if depth == 0 {
                    args = p.peek_span_at(k).map(|end| p.slice(open_span.start, end.end).to_string());
                    break;
                }
            }
            Token::Eof => break,
            _ => {}
        }
        k += 1;
        if k > open + 400 {
            break;
        }
    }
    let joined = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let callee = joined(&written);
    let call = format!("{callee}{}", joined(args.as_deref().unwrap_or("(...)")));
    ParseError::GenericCallOnNextLine {
        callee,
        call,
        span: open_span,
    }
}

fn parse_generic_call_type_args(p: &mut Cursor) -> Result<Vec<glyph_ast::TypeExpr>, ParseError> {
    p.expect(&Token::LAngle, "`<` (generic call type args)")?;
    let args = p.parse_comma_separated(&Token::RAngle, false, crate::types::parse_type)?;
    p.expect(&Token::RAngle, "`>` (closing generic call type args)")?;
    Ok(args)
}

/// Disambiguate JSX from less-than at expression-start. JSX is `<` followed
/// by an identifier or a directive keyword (per D6). Anything else (`<` then
/// number, paren, etc.) is a syntax error since `<` cannot start a non-JSX
/// expression in Glyph (D7 reserves `<` for type position outside JSX).
fn is_jsx_lookahead(p: &mut Cursor) -> bool {
    match p.peek_at(1) {
        Some(Token::Identifier(_)) => true,
        // `<>` opens a JSX fragment. `<>=` does too, its text starting with
        // `=`: this is asked only in primary position, where `<` cannot be a
        // comparison, so admitting `>=` takes no reading away (record 93).
        Some(Token::RAngle | Token::GtEq) => true,
        Some(t) if t.as_field_name().is_some() => true,
        _ => false,
    }
}

/// Tokens that are keywords at the lexer level but can also stand in as
/// identifier references inside expression positions. These are *modifiers*
/// and *contextual* keywords — never expression-starters in their own right.
fn is_soft_keyword_in_expr_position(t: &Token) -> bool {
    matches!(
        t,
        Token::Owned
            | Token::Resource
            | Token::Mut
            | Token::As
            | Token::Type
            | Token::Record
            | Token::Component
            | Token::Const
            | Token::Module
            | Token::Import
            | Token::Break
            | Token::Continue
    )
}

/// Generic left-associative binary parser. Used at levels 4–9.
fn left_assoc(
    p: &mut Cursor,
    next: fn(&mut Cursor) -> Result<Expr, ParseError>,
    ops: &[(Token, BinOp)],
) -> Result<Expr, ParseError> {
    let mut left = next(p)?;
    loop {
        let matched_op = ops
            .iter()
            .find(|(t, _)| std::mem::discriminant(p.peek()) == std::mem::discriminant(t))
            .map(|(_, op)| *op);

        let Some(op) = matched_op else { break };
        p.advance();
        let right = next(p)?;
        let span = Span::new(left.span().start, right.span().end);
        left = Expr::Binary {
            op,
            left: Box::new(left),
            right: Box::new(right),
            span,
        };
    }
    Ok(left)
}
