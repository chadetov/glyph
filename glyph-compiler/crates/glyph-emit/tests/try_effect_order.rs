//! Evaluation is left to right (D3), and a `?` does not change that: what an
//! expression would have done before the `?` still happens before it, and an
//! operand that `&&`, `||` or `??` skips does not run at all.
//!
//! A `?` inside a larger expression is hoisted in front of its statement. It
//! used to run before everything else in the expression: `refundable &&
//! refund(id)?` refunded with `refundable` false, and `[reserve(id),
//! charge(id)?]` charged before it reserved. This test generates expressions
//! from a fixed seed whose leaves print a number when they run. Some leaves are
//! `Result` calls unwrapped with `?`, and some of those fail. The expressions
//! mix `&&`, `||` and `??`, calls, arrays, records, templates, an index target
//! and lambdas (written before a `?`, run by the call after it), including a
//! lambda whose parameter only its place types, inside a generic call that is
//! held before the `?`. Each one is
//! type-checked, emitted, checked by `tsc --strict` and run under `tsx`. What
//! it prints must be the effects a left-to-right reading predicts, in order,
//! then the value or the error.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

/// An expression of type `int` (N), `bool` (B) or `Nullable<int>` (L). Each
/// leaf carries the number it prints, unique in its program.
#[derive(Clone, Debug)]
enum E {
    // int
    N(u32),
    TryN(u32),
    TryFail(u32),
    TryWith(u32, Box<E>),
    Add(Box<E>, Box<E>),
    Add3(Box<E>, Box<E>, Box<E>),
    Total(Vec<E>),
    Pair(Box<E>, Box<E>),
    Len(Box<E>, Box<E>),
    /// `later(fn() { A }, B)`: `B` runs, then the call runs `A`.
    Later(Box<E>, Box<E>),
    /// `apply(fn(x: int) { x + A }, B)`.
    Apply(Box<E>, Box<E>),
    /// `apply(fn(x) { x + A }, B)`: the parameter is typed by its place.
    ApplyBare(Box<E>, Box<E>),
    /// `apply(same(fn(x: int) { x + A }), B)`: a generic call before the `?`.
    ApplySame(Box<E>, Box<E>),
    /// `apply(same(fn(x) { x + A }), B)`: the generic call is held before the
    /// `?`, and its lambda's parameter is typed only by the place.
    ApplySameBare(Box<E>, Box<E>),
    Cond(Box<E>),
    Default(Box<E>, Box<E>),
    // bool
    T(u32),
    F(u32),
    TryT(u32),
    TryF(u32),
    TryFailB(u32),
    And(Box<E>, Box<E>),
    Or(Box<E>, Box<E>),
    Gt(Box<E>, Box<E>),
    // Nullable<int>
    Some(u32),
    Null(u32),
    TrySome(u32),
    TryNull(u32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Val {
    N(i64),
    B(bool),
    L(Option<i64>),
}

impl Val {
    fn n(self) -> i64 {
        match self {
            Val::N(n) => n,
            other => panic!("not an int: {other:?}"),
        }
    }
    fn b(self) -> bool {
        match self {
            Val::B(b) => b,
            other => panic!("not a bool: {other:?}"),
        }
    }
}

/// The reference: evaluate `e` left to right as D3 states it, appending each
/// printed number to `log`. `Err(k)` is a `?` on the failing leaf `k`, which
/// returns from the function.
fn eval(e: &E, log: &mut Vec<u32>) -> Result<Val, u32> {
    let n = |x: &E, log: &mut Vec<u32>| eval(x, log).map(Val::n);
    Ok(match e {
        E::N(k) | E::TryN(k) => {
            log.push(*k);
            Val::N(i64::from(*k))
        }
        E::TryFail(k) | E::TryFailB(k) => {
            log.push(*k);
            return Err(*k);
        }
        E::TryWith(k, a) => {
            let a = n(a, log)?;
            log.push(*k);
            Val::N(i64::from(*k) + a)
        }
        E::Add(a, b) => Val::N(n(a, log)? + n(b, log)?),
        E::Add3(a, b, c) => {
            let (a, b, c) = (n(a, log)?, n(b, log)?, n(c, log)?);
            Val::N(a + 2 * b + 3 * c)
        }
        E::Total(xs) => {
            let mut s = 0;
            for x in xs {
                s += n(x, log)?;
            }
            Val::N(s)
        }
        E::Pair(a, b) => {
            let (a, b) = (n(a, log)?, n(b, log)?);
            Val::N(a * 2 + b)
        }
        E::Len(a, b) => {
            let (a, b) = (n(a, log)?, n(b, log)?);
            Val::N(format!("{a}:{b}").len() as i64)
        }
        E::Later(body, b) => {
            let b = n(b, log)?;
            Val::N(n(body, log)? + b)
        }
        E::Apply(body, b) | E::ApplyBare(body, b) | E::ApplySame(body, b) | E::ApplySameBare(body, b) => {
            let b = n(b, log)?;
            Val::N(b + n(body, log)?)
        }
        E::Cond(b) => Val::N(i64::from(eval(b, log)?.b())),
        E::Default(l, b) => match eval(l, log)? {
            Val::L(Some(v)) => Val::N(v),
            Val::L(None) => Val::N(n(b, log)?),
            other => panic!("not a Nullable: {other:?}"),
        },
        E::T(k) | E::TryT(k) => {
            log.push(*k);
            Val::B(true)
        }
        E::F(k) | E::TryF(k) => {
            log.push(*k);
            Val::B(false)
        }
        E::And(a, b) => Val::B(eval(a, log)?.b() && eval(b, log)?.b()),
        E::Or(a, b) => Val::B(eval(a, log)?.b() || eval(b, log)?.b()),
        E::Gt(a, b) => {
            let (a, b) = (n(a, log)?, n(b, log)?);
            Val::B(a > b)
        }
        E::Some(k) | E::TrySome(k) => {
            log.push(*k);
            Val::L(Some(i64::from(*k)))
        }
        E::Null(k) | E::TryNull(k) => {
            log.push(*k);
            Val::L(None)
        }
    })
}

fn render(e: &E) -> String {
    let r = |x: &E| render(x);
    match e {
        E::N(k) => format!("n({k})"),
        E::TryN(k) => format!("ok_n({k})?"),
        E::TryFail(k) => format!("fail_n({k})?"),
        E::TryWith(k, a) => format!("ok_with({k}, {})?", r(a)),
        E::Add(a, b) => format!("({} + {})", r(a), r(b)),
        E::Add3(a, b, c) => format!("add3({}, {}, {})", r(a), r(b), r(c)),
        E::Total(xs) => format!("total([{}])", xs.iter().map(render).collect::<Vec<_>>().join(", ")),
        E::Pair(a, b) => format!("pair({{ a: {}, b: {} }})", r(a), r(b)),
        E::Len(a, b) => format!("len(\"${{{}}}:${{{}}}\")", r(a), r(b)),
        E::Later(body, b) => format!("later(fn() {{ {} }}, {})", r(body), r(b)),
        E::Apply(body, b) => format!("apply(fn(x: int) {{ x + {} }}, {})", r(body), r(b)),
        E::ApplyBare(body, b) => format!("apply(fn(x) {{ x + {} }}, {})", r(body), r(b)),
        E::ApplySame(body, b) => format!("apply(same(fn(x: int) {{ x + {} }}), {})", r(body), r(b)),
        E::ApplySameBare(body, b) => format!("apply(same(fn(x) {{ x + {} }}), {})", r(body), r(b)),
        E::Cond(b) => format!("cond({})", r(b)),
        E::Default(l, b) => format!("({} ?? {})", r(l), r(b)),
        E::T(k) => format!("yes({k})"),
        E::F(k) => format!("no({k})"),
        E::TryT(k) => format!("ok_yes({k})?"),
        E::TryF(k) => format!("ok_no({k})?"),
        E::TryFailB(k) => format!("fail_b({k})?"),
        E::And(a, b) => format!("({} && {})", r(a), r(b)),
        E::Or(a, b) => format!("({} || {})", r(a), r(b)),
        E::Gt(a, b) => format!("({} > {})", r(a), r(b)),
        E::Some(k) => format!("some({k})"),
        E::Null(k) => format!("null_of({k})"),
        E::TrySome(k) => format!("ok_some({k})?"),
        E::TryNull(k) => format!("ok_null({k})?"),
    }
}

fn has_try(e: &E) -> bool {
    match e {
        E::TryN(_)
        | E::TryFail(_)
        | E::TryWith(..)
        | E::TryT(_)
        | E::TryF(_)
        | E::TryFailB(_)
        | E::TrySome(_)
        | E::TryNull(_) => true,
        E::N(_) | E::T(_) | E::F(_) | E::Some(_) | E::Null(_) => false,
        E::Add(a, b)
        | E::Pair(a, b)
        | E::Len(a, b)
        | E::Later(a, b)
        | E::Apply(a, b)
        | E::ApplyBare(a, b)
        | E::ApplySame(a, b)
        | E::ApplySameBare(a, b)
        | E::Default(a, b)
        | E::And(a, b)
        | E::Or(a, b)
        | E::Gt(a, b) => has_try(a) || has_try(b),
        E::Add3(a, b, c) => has_try(a) || has_try(b) || has_try(c),
        E::Total(xs) => xs.iter().any(has_try),
        E::Cond(b) => has_try(b),
    }
}

fn template_in_template(e: &E, inside: bool) -> bool {
    match e {
        E::Len(a, b) => inside || template_in_template(a, true) || template_in_template(b, true),
        E::Add(a, b)
        | E::Pair(a, b)
        | E::Later(a, b)
        | E::Apply(a, b)
        | E::ApplyBare(a, b)
        | E::ApplySame(a, b)
        | E::ApplySameBare(a, b)
        | E::Default(a, b)
        | E::And(a, b)
        | E::Or(a, b)
        | E::Gt(a, b) => template_in_template(a, inside) || template_in_template(b, inside),
        E::Add3(a, b, c) => [a, b, c].iter().any(|x| template_in_template(x, inside)),
        E::Total(xs) => xs.iter().any(|x| template_in_template(x, inside)),
        E::TryWith(_, a) | E::Cond(a) => template_in_template(a, inside),
        _ => false,
    }
}

/// Counts of the shapes the test exists for, so a generator change that stops
/// producing them fails instead of passing on easy cases.
#[derive(Default)]
struct Shapes {
    /// `&&`, `||` or `??` with a `?` on its right side.
    short_circuit: usize,
    /// A lambda, or a generic call holding one, written before a `?`.
    lambda_before_try: usize,
    /// An effect written before a `?` in the same call, array, record or
    /// template.
    effect_before_try: usize,
    /// A `?` that fails.
    fails: usize,
    /// A held generic call whose lambda's parameter only its place types.
    bare_in_generic: usize,
}

fn shapes(e: &E, s: &mut Shapes) {
    match e {
        E::And(a, b) | E::Or(a, b) | E::Default(a, b) => {
            if has_try(b) {
                s.short_circuit += 1;
            }
            shapes(a, s);
            shapes(b, s);
        }
        E::Later(a, b) | E::Apply(a, b) | E::ApplyBare(a, b) | E::ApplySame(a, b) | E::ApplySameBare(a, b) => {
            if has_try(b) {
                s.lambda_before_try += 1;
                if matches!(e, E::ApplySameBare(..)) {
                    s.bare_in_generic += 1;
                }
            }
            shapes(a, s);
            shapes(b, s);
        }
        E::Add(a, b) | E::Pair(a, b) | E::Len(a, b) | E::Gt(a, b) => {
            if has_try(b) {
                s.effect_before_try += 1;
            }
            shapes(a, s);
            shapes(b, s);
        }
        E::Add3(a, b, c) => {
            if has_try(b) || has_try(c) {
                s.effect_before_try += 1;
            }
            shapes(a, s);
            shapes(b, s);
            shapes(c, s);
        }
        E::Total(xs) => {
            if xs.iter().skip(1).any(has_try) {
                s.effect_before_try += 1;
            }
            xs.iter().for_each(|x| shapes(x, s));
        }
        E::TryWith(_, a) | E::Cond(a) => shapes(a, s),
        E::TryFail(_) | E::TryFailB(_) => s.fails += 1,
        _ => {}
    }
}

/// A fixed-seed generator, so a failure reproduces exactly.
struct Lcg(u64);
impl Lcg {
    fn next(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.0 >> 33) % n as u64) as usize
    }
}

struct Gen {
    rng: Lcg,
    next_key: u32,
}

impl Gen {
    fn key(&mut self) -> u32 {
        self.next_key += 1;
        self.next_key
    }

    /// An `int` expression. `tries` says whether a `?` may appear: not inside
    /// a lambda, whose own return type is `int`.
    fn n(&mut self, depth: u32, tries: bool) -> E {
        let leaf = depth == 0 || self.rng.next(4) == 0;
        if leaf {
            let k = self.key();
            return match (tries, self.rng.next(8)) {
                (true, 0..=2) => E::TryN(k),
                (true, 3) => E::TryFail(k),
                _ => E::N(k),
            };
        }
        let d = depth - 1;
        match self.rng.next(if tries { 16 } else { 10 }) {
            0 => E::Add(Box::new(self.n(d, tries)), Box::new(self.n(d, tries))),
            1 => E::Add3(Box::new(self.n(d, tries)), Box::new(self.n(d, tries)), Box::new(self.n(d, tries))),
            2 => {
                let len = 2 + self.rng.next(3);
                E::Total((0..len).map(|_| self.n(d, tries)).collect())
            }
            3 => E::Pair(Box::new(self.n(d, tries)), Box::new(self.n(d, tries))),
            4 => E::Len(Box::new(self.n(d, tries)), Box::new(self.n(d, tries))),
            5 => E::Cond(Box::new(self.b(d, tries))),
            6 | 7 => E::Default(Box::new(self.l(tries)), Box::new(self.n(d, tries))),
            8 => E::Later(Box::new(self.n(d, false)), Box::new(self.n(d, tries))),
            9 => E::Apply(Box::new(self.n(d, false)), Box::new(self.n(d, tries))),
            10 => E::ApplyBare(Box::new(self.n(d, false)), Box::new(self.n(d, tries))),
            11 => E::ApplySame(Box::new(self.n(d, false)), Box::new(self.n(d, tries))),
            12 => {
                let a = self.n(d, tries);
                E::TryWith(self.key(), Box::new(a))
            }
            13 => E::ApplySameBare(Box::new(self.n(d, false)), Box::new(self.n(d, tries))),
            _ => E::Cond(Box::new(self.b(d, tries))),
        }
    }

    fn b(&mut self, depth: u32, tries: bool) -> E {
        let leaf = depth == 0 || self.rng.next(4) == 0;
        if leaf {
            let k = self.key();
            return match (tries, self.rng.next(9)) {
                (true, 0 | 1) => E::TryT(k),
                (true, 2 | 3) => E::TryF(k),
                (true, 4) => E::TryFailB(k),
                (_, 5..=6) => E::F(k),
                _ => E::T(k),
            };
        }
        let d = depth - 1;
        match self.rng.next(5) {
            0 | 1 => E::And(Box::new(self.b(d, tries)), Box::new(self.b(d, tries))),
            2 | 3 => E::Or(Box::new(self.b(d, tries)), Box::new(self.b(d, tries))),
            _ => E::Gt(Box::new(self.n(d, tries)), Box::new(self.n(d, tries))),
        }
    }

    fn l(&mut self, tries: bool) -> E {
        let k = self.key();
        match (tries, self.rng.next(6)) {
            (true, 0) => E::TrySome(k),
            (true, 1) => E::TryNull(k),
            (_, 2 | 3) => E::Some(k),
            _ => E::Null(k),
        }
    }
}

/// How a case's expression is used.
#[derive(Clone, Copy)]
enum Stmt {
    /// `let x = E` then `return Ok(x)`.
    Let,
    /// `return Ok(E)`.
    Return,
    /// `mut m[key(k)] = E`, whose target's key runs before `E`.
    IndexTarget(u32),
}

struct Case {
    stmt: Stmt,
    expr: E,
    /// What the program prints: each effect, then `ok V` or `err K`.
    expected: Vec<String>,
}

const PRELUDE: &str = r#"module main

import std/io
import std/nullable
import std/record
import std/result { Result, Ok, Err }

type Two = { a: int, b: int }

fn say(k: int) {
  io.println("${k}")
}

fn n(k: int) -> int {
  say(k)
  return k
}

fn yes(k: int) -> bool {
  say(k)
  return true
}

fn no(k: int) -> bool {
  say(k)
  return false
}

fn some(k: int) -> Nullable<int> {
  say(k)
  return k
}

fn null_of(k: int) -> Nullable<int> {
  say(k)
  return nullable.none()
}

fn key(k: int) -> string {
  say(k)
  return "k${k}"
}

fn ok_n(k: int) -> Result<int, string> {
  say(k)
  return Ok(k)
}

fn fail_n(k: int) -> Result<int, string> {
  say(k)
  return Err("${k}")
}

fn ok_with(k: int, v: int) -> Result<int, string> {
  say(k)
  return Ok(k + v)
}

fn ok_yes(k: int) -> Result<bool, string> {
  say(k)
  return Ok(true)
}

fn ok_no(k: int) -> Result<bool, string> {
  say(k)
  return Ok(false)
}

fn fail_b(k: int) -> Result<bool, string> {
  say(k)
  return Err("${k}")
}

fn ok_some(k: int) -> Result<Nullable<int>, string> {
  say(k)
  return Ok(k)
}

fn ok_null(k: int) -> Result<Nullable<int>, string> {
  say(k)
  return Ok(nullable.none())
}

fn add3(a: int, b: int, c: int) -> int {
  return a + 2 * b + 3 * c
}

fn total(xs: Array<int>) -> int {
  let s = 0
  for x in xs {
    mut s = s + x
  }
  return s
}

fn pair(p: Two) -> int {
  return p.a * 2 + p.b
}

fn len(s: string) -> int {
  return s.length
}

fn cond(b: bool) -> int {
  return match b {
    true => 1,
    false => 0,
  }
}

fn later(f: fn() -> int, b: int) -> int {
  return f() + b
}

fn apply(f: fn(int) -> int, b: int) -> int {
  return f(b)
}

fn same<T>(x: T) -> T {
  return x
}

"#;

fn case_src(i: usize, c: &Case) -> String {
    let e = render(&c.expr);
    let body = match c.stmt {
        Stmt::Let => format!("  let x = {e}\n  return Ok(x)\n"),
        Stmt::Return => format!("  return Ok({e})\n"),
        Stmt::IndexTarget(k) => format!(
            "  let m: Record<string, int> = {{}}\n  mut m[key({k})] = {e}\n  return Ok(record.keys(m).length)\n"
        ),
    };
    format!(
        "pub fn case{i}() -> Result<int, string> {{\n{body}}}\n\npub fn show{i}() -> string {{\n  return match case{i}() {{\n    Ok(v) => \"ok ${{v}}\",\n    Err(e) => \"err ${{e}}\",\n  }}\n}}\n\n"
    )
}

/// The diagnostics of `src` at error severity, from the parser, the resolver
/// and the checker.
fn refusals(src: &str) -> Vec<String> {
    let m = match glyph_parser::parse(src) {
        Ok(m) => m,
        Err(e) => return vec![format!("parse: {e:?}")],
    };
    let syms = match glyph_resolver::collect_module_symbols(&m) {
        Ok(s) => s,
        Err(e) => return vec![format!("symbols: {e:?}")],
    };
    let prelude = glyph_resolver::build_prelude();
    let (resolved, re) = glyph_resolver::resolve_module(&m, syms, &prelude);
    let mut out: Vec<String> = re.iter().map(|e| format!("resolve: {e:?}")).collect();
    let (_tm, te) = glyph_typechecker::assign_types(&m, &resolved, &prelude);
    out.extend(
        te.iter()
            .filter(|e| e.severity() == glyph_typechecker::Severity::Error)
            .map(|e| format!("{}: {e:?}", e.code())),
    );
    out
}

fn emit(src: &str) -> Result<String, String> {
    let m = glyph_parser::parse(src).map_err(|e| format!("{e:?}"))?;
    let syms = glyph_resolver::collect_module_symbols(&m).map_err(|e| format!("{e:?}"))?;
    let prelude = glyph_resolver::build_prelude();
    let (resolved, _) = glyph_resolver::resolve_module(&m, syms, &prelude);
    let (tm, _) = glyph_typechecker::assign_types(&m, &resolved, &prelude);
    glyph_emit::emit_module(&m, &resolved, &tm, &prelude, glyph_emit::EmitContext::single())
        .map_err(|e| format!("{e:?}"))
}

fn in_ci() -> bool {
    match std::env::var("CI") {
        Ok(v) => {
            let v = v.trim();
            !(v.is_empty() || v == "0" || v.eq_ignore_ascii_case("false"))
        }
        Err(_) => false,
    }
}

fn tool_available(tool: &str) -> bool {
    let ok = Command::new(tool)
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if !ok {
        assert!(
            !in_ci(),
            "`{tool}` is not available and CI is set: this test would have skipped and been reported as passed"
        );
        eprintln!("skipping: `{tool}` is not available (this is a failure when CI is set)");
    }
    ok
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let p = e.path();
        let dest = to.join(e.file_name());
        if p.is_dir() {
            copy_dir(&p, &dest);
        } else {
            std::fs::copy(&p, &dest).unwrap();
        }
    }
}

/// The options `glyph build` writes for the emitted code.
const TSCONFIG: &str = r#"{
  "compilerOptions": {
    "strict": true,
    "noEmit": true,
    "target": "es2022",
    "lib": ["es2022", "dom"],
    "module": "esnext",
    "moduleResolution": "bundler",
    "skipLibCheck": true,
    "types": [],
    "paths": { "std/*": ["./.glyph-runtime/std/*"] }
  },
  "include": ["main.ts", "driver.ts", ".glyph-runtime/**/*.d.ts"]
}
"#;

const CASES: usize = 400;

#[test]
fn effects_around_try_run_in_source_order() {
    let mut g = Gen {
        rng: Lcg(412),
        next_key: 0,
    };
    let mut cases = Vec::with_capacity(CASES);
    let mut s = Shapes::default();
    while cases.len() < CASES {
        g.next_key = 0;
        let stmt = match g.rng.next(5) {
            0 => Stmt::IndexTarget(g.key()),
            1 => Stmt::Return,
            _ => Stmt::Let,
        };
        let depth = 1 + g.rng.next(3) as u32;
        let expr = g.n(depth, true);
        // A string literal inside `${}` is not lexed (D22), so a template
        // holds no other template.
        if !has_try(&expr) || template_in_template(&expr, false) {
            continue;
        }
        shapes(&expr, &mut s);
        let mut log = Vec::new();
        if let Stmt::IndexTarget(k) = stmt {
            log.push(k);
        }
        let result = eval(&expr, &mut log);
        let mut expected: Vec<String> = log.iter().map(u32::to_string).collect();
        expected.push(match (result, stmt) {
            (Ok(_), Stmt::IndexTarget(_)) => "ok 1".to_string(),
            (Ok(v), _) => format!("ok {}", v.n()),
            (Err(k), _) => format!("err {k}"),
        });
        cases.push(Case { stmt, expr, expected });
    }
    eprintln!(
        "{CASES} cases: {} short circuits over a `?`, {} lambdas before a `?` ({} untyped in a held generic call), {} effects before a `?`, {} failing `?`",
        s.short_circuit, s.lambda_before_try, s.bare_in_generic, s.effect_before_try, s.fails
    );
    assert!(s.bare_in_generic >= 20, "only {} untyped lambdas in a held generic call", s.bare_in_generic);
    assert!(s.short_circuit >= 80, "only {} short circuits over a `?`", s.short_circuit);
    assert!(s.lambda_before_try >= 50, "only {} lambdas before a `?`", s.lambda_before_try);
    assert!(s.effect_before_try >= 100, "only {} effects before a `?`", s.effect_before_try);
    assert!(s.fails >= 50, "only {} failing `?`", s.fails);

    let mut src = String::from(PRELUDE);
    for (i, c) in cases.iter().enumerate() {
        src.push_str(&case_src(i, c));
    }
    // Every program here is well typed, so each must pass the checker and
    // emit: a refusal is a finding, not a case to leave out.
    let refused = refusals(&src);
    assert!(refused.is_empty(), "the checker refused the generated module:\n{}", refused.join("\n"));
    let ts = emit(&src).unwrap_or_else(|e| panic!("the generated module does not emit: {e}"));

    if !tool_available("tsx") || !tool_available("tsc") {
        return;
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("glyph-try-effect-order-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let runtime: PathBuf = [env!("CARGO_MANIFEST_DIR"), "..", "..", "runtime"].iter().collect();
    copy_dir(&runtime, &dir.join(".glyph-runtime"));
    std::fs::write(dir.join("main.ts"), &ts).unwrap();
    let mut driver = String::from("import * as m from \"./main\";\nconst cases: Array<() => string> = [\n");
    for i in 0..cases.len() {
        let _ = writeln!(driver, "  m.show{i},");
    }
    driver.push_str("];\nfor (let i = 0; i < cases.length; i++) {\n  console.log(`== ${i}`);\n  console.log(cases[i]());\n}\n");
    std::fs::write(dir.join("driver.ts"), driver).unwrap();
    std::fs::write(dir.join("tsconfig.json"), TSCONFIG).unwrap();
    let tsc = Command::new("tsc")
        .arg("-p")
        .arg(dir.join("tsconfig.json"))
        .output()
        .expect("run tsc");
    assert!(
        tsc.status.success(),
        "the emitted module fails tsc --strict in {}:\n{}",
        dir.display(),
        String::from_utf8_lossy(&tsc.stdout)
    );
    let out = Command::new("tsx").arg(dir.join("driver.ts")).output().expect("run tsx");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(out.status.success(), "{stdout}{}", String::from_utf8_lossy(&out.stderr));

    let mut got: Vec<Vec<String>> = Vec::new();
    for line in stdout.lines() {
        if line.starts_with("== ") {
            got.push(Vec::new());
        } else if let Some(last) = got.last_mut() {
            last.push(line.to_string());
        }
    }
    assert_eq!(got.len(), cases.len(), "the driver printed {} cases, expected {}", got.len(), cases.len());
    let mut failures = Vec::new();
    for (i, (c, g)) in cases.iter().zip(&got).enumerate() {
        if &c.expected != g {
            failures.push(format!(
                "case{i}: {}\n  expected {}\n  got      {}",
                render(&c.expr),
                c.expected.join(" "),
                g.join(" ")
            ));
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        failures.is_empty(),
        "{} of {} cases ran their effects out of source order:\n{}",
        failures.len(),
        cases.len(),
        failures.join("\n")
    );
}
