//! A run-time property test of the core semantics.
//!
//! Five generators write Glyph programs from a fixed seed, one per category:
//!
//! 1. `try_order`: effects run in source order across `?` chains, and an `Err`
//!    stops every effect written after it;
//! 2. `short_circuit`: `&&`, `||` and `??` skip their right operand;
//! 3. `nested_match`: nested `match`es, with block arms that bind and shadow,
//!    give the value of the arm a source-order reading picks;
//! 4. `loops`: nested `for` loops over arrays, `array.range` and
//!    `array.range_from` run as many times as the arrays hold, with `break`
//!    and `continue`;
//! 5. `captures`: lambdas see the bindings they capture, including loop
//!    bindings and bindings written after the lambda was made.
//!
//! Every program is a `pub fn fN(fx: fn(number) -> number)` whose only effect
//! is calling `fx`. A reference evaluator in this file runs the same program
//! and records the trace of `fx` calls and the result. Each program is type
//! checked by the same passes `glyph check --no-tsc` runs, all of a category's
//! programs are emitted as one module, and a driver runs them under `tsx`,
//! printing each trace and result. The test compares the two.
//!
//! The bar is 2000 programs per category with zero mismatches. `cargo test`
//! runs a fixed sample of each category (`DEFAULT_PROGRAMS`), and
//! `scripts/check_runtime_semantics.py` runs the full count by setting
//! `GLYPH_RUNTIME_SEMANTICS_PROGRAMS`. The README next to this file says the
//! same.
//!
//! A mismatch that an open pull request fixes is listed in `KNOWN`, by the
//! predicate that recognises the program shape and the pull request that
//! fixes it. A mismatch outside the list fails the test, and a test refuses
//! the list growing past `KNOWN_CEILING`.

use std::cell::RefCell;
use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;

/// Programs per category in `cargo test`. The release script runs 2000.
const DEFAULT_PROGRAMS: usize = 300;

/// The bar the release script holds every category to.
const BAR: usize = 2000;

// ---------------------------------------------------------------------------
// The program model
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Ty {
    Num,
    Bool,
    Str,
    /// `Result<number, string>`
    Res,
    /// `Nullable<number>`
    Nul,
    /// `Sh = A(number) | B({ n: number, s: string }) | C`
    Sh,
    /// The payload of `B`: `{ n: number, s: string }`
    BRec,
    /// `R = { a: number, b: number }`
    Rec,
    /// `fn(number) -> number`
    Fun,
    /// `Array<number>`
    ArrN,
    /// `Array<fn(number) -> number>`
    ArrF,
}

#[derive(Clone, Debug)]
enum Ex {
    Num(i64),
    Bool(bool),
    Str(&'static str),
    Var(String),
    /// `fx(e)`: records the value, returns it.
    Fx(Box<Ex>),
    /// `fb(fx, k, b)`: records `k`, returns `b`.
    Fb(i64, bool),
    /// `fr(fx, k, ok)`: records `k`, returns `Ok(k)` or `Err("e<k>")`.
    Fr(i64, bool),
    /// `frb(fx, k, ok, b)`: records `k`, returns `Ok(b)` or `Err("e<k>")`.
    Frb(i64, bool, bool),
    /// `fnl(fx, k, present)`: records `k`, returns `k` or null.
    Fnl(i64, bool),
    /// `fs(fx, k, w)`: records `k`; `w` 0 is `A(k)`, 1 `B({ n: k, s: "x" })`,
    /// 2 `B({ n: k, s: "y" })`, 3 `C`.
    Fs(i64, u8),
    /// `+ - *` on numbers, `< ==` giving a bool.
    Bin(&'static str, Box<Ex>, Box<Ex>),
    And(Box<Ex>, Box<Ex>),
    Or(Box<Ex>, Box<Ex>),
    Not(Box<Ex>),
    Coal(Box<Ex>, Box<Ex>),
    Try(Box<Ex>),
    ArrLit(Vec<Ex>),
    Len(String),
    Field(String, &'static str),
    CtorA(Box<Ex>),
    CtorB(Box<Ex>, &'static str),
    CtorC,
    Match(Box<Ex>, Vec<Arm>),
    Lambda(String, Vec<St>, Box<Ex>),
    Call(String, Box<Ex>),
    Sum3(Box<Ex>, Box<Ex>, Box<Ex>),
    Range(Box<Ex>),
    RangeFrom(Box<Ex>, Box<Ex>),
    RecLit(Box<Ex>, Box<Ex>),
}

#[derive(Clone, Debug)]
enum Pat {
    True,
    False,
    Num(i64),
    Str(&'static str),
    Else,
    Wild,
    Bind(String),
    /// `A(sub)`, the sub-pattern a binding, a number or `_`.
    A(Box<Pat>),
    /// `B(r)` or `B(_)`.
    B(Option<String>),
    C,
}

#[derive(Clone, Debug)]
struct Arm {
    pat: Pat,
    block: bool,
    body: Vec<St>,
    tail: Ex,
}

#[derive(Clone, Debug)]
enum St {
    /// `let name = e`, or `let name: T = e`.
    Let(String, Option<&'static str>, Ex),
    /// `mut name = e`
    Assign(String, Ex),
    /// `let _ = e`
    Discard(Ex),
    For(String, Ex, Vec<St>),
    /// `mut name.push(e)`
    Push(String, Ex),
    /// `match c { true => { break }, false => {} }`
    BreakIf(Ex),
    /// `match c { true => { continue }, false => {} }`
    ContinueIf(Ex),
}

#[derive(Clone, Debug)]
struct Prog {
    ret: Ty,
    body: Vec<St>,
    tail: Ex,
}

// ---------------------------------------------------------------------------
// Rendering to Glyph
// ---------------------------------------------------------------------------

const PRELUDE: &str = r#"module main

import std/result { Result, Ok, Err }
import std/array
import std/nullable { Nullable }
import std/nullable

type Sh = A(number) | B({ n: number, s: string }) | C
type R = { a: number, b: number }

fn fb(fx: fn(number) -> number, k: number, b: bool) -> bool {
  let _ = fx(k)
  return b
}

fn fr(fx: fn(number) -> number, k: number, ok: bool) -> Result<number, string> {
  let _ = fx(k)
  return match ok {
    true => Ok(k),
    false => Err("e${number.to_string(k)}"),
  }
}

fn frb(fx: fn(number) -> number, k: number, ok: bool, b: bool) -> Result<bool, string> {
  let _ = fx(k)
  return match ok {
    true => Ok(b),
    false => Err("e${number.to_string(k)}"),
  }
}

fn fnl(fx: fn(number) -> number, k: number, present: bool) -> Nullable<number> {
  let _ = fx(k)
  return match present {
    true => nullable.of(k),
    false => nullable.none(),
  }
}

fn fs(fx: fn(number) -> number, k: number, w: number) -> Sh {
  let _ = fx(k)
  return match w {
    0 => A(k),
    1 => B({ n: k, s: "x" }),
    2 => B({ n: k, s: "y" }),
    else => C,
  }
}

fn sum3(p: number, q: number, r: number) -> number {
  return p + q * 10 + r * 100
}

"#;

fn ty_name(t: Ty) -> &'static str {
    match t {
        Ty::Num => "number",
        Ty::Bool => "bool",
        Ty::Str => "string",
        Ty::Res => "Result<number, string>",
        Ty::Nul => "Nullable<number>",
        Ty::Sh => "Sh",
        Ty::BRec => "{ n: number, s: string }",
        Ty::Rec => "R",
        Ty::Fun => "fn(number) -> number",
        Ty::ArrN => "Array<number>",
        Ty::ArrF => "Array<fn(number) -> number>",
    }
}

fn ind(out: &mut String, n: usize) {
    for _ in 0..n {
        out.push_str("  ");
    }
}

/// `top` is false where the expression is an operand, so a `match` there is
/// parenthesized.
fn render_ex(e: &Ex, lvl: usize, top: bool) -> String {
    match e {
        Ex::Num(n) => n.to_string(),
        Ex::Bool(b) => b.to_string(),
        Ex::Str(s) => format!("\"{s}\""),
        Ex::Var(v) => v.clone(),
        Ex::Fx(a) => format!("fx({})", render_ex(a, lvl, true)),
        Ex::Fb(k, b) => format!("fb(fx, {k}, {b})"),
        Ex::Fr(k, ok) => format!("fr(fx, {k}, {ok})"),
        Ex::Frb(k, ok, b) => format!("frb(fx, {k}, {ok}, {b})"),
        Ex::Fnl(k, p) => format!("fnl(fx, {k}, {p})"),
        Ex::Fs(k, w) => format!("fs(fx, {k}, {w})"),
        Ex::Bin(op, a, b) => format!("({} {op} {})", render_ex(a, lvl, false), render_ex(b, lvl, false)),
        Ex::And(a, b) => format!("({} && {})", render_ex(a, lvl, false), render_ex(b, lvl, false)),
        Ex::Or(a, b) => format!("({} || {})", render_ex(a, lvl, false), render_ex(b, lvl, false)),
        Ex::Not(a) => format!("!({})", render_ex(a, lvl, true)),
        Ex::Coal(a, b) => format!("({} ?? {})", render_ex(a, lvl, false), render_ex(b, lvl, false)),
        Ex::Try(a) => format!("{}?", render_ex(a, lvl, true)),
        Ex::ArrLit(xs) => {
            let items: Vec<String> = xs.iter().map(|x| render_ex(x, lvl, true)).collect();
            format!("[{}]", items.join(", "))
        }
        Ex::Len(v) => format!("{v}.length"),
        Ex::Field(v, f) => format!("{v}.{f}"),
        Ex::CtorA(a) => format!("A({})", render_ex(a, lvl, true)),
        Ex::CtorB(a, s) => format!("B({{ n: {}, s: \"{s}\" }})", render_ex(a, lvl, true)),
        Ex::CtorC => "C".into(),
        Ex::Sum3(a, b, c) => format!(
            "sum3({}, {}, {})",
            render_ex(a, lvl, true),
            render_ex(b, lvl, true),
            render_ex(c, lvl, true)
        ),
        Ex::Range(a) => format!("array.range({})", render_ex(a, lvl, true)),
        Ex::RangeFrom(a, b) => format!("array.range_from({}, {})", render_ex(a, lvl, true), render_ex(b, lvl, true)),
        Ex::RecLit(a, b) => format!("{{ a: {}, b: {} }}", render_ex(a, lvl, true), render_ex(b, lvl, true)),
        Ex::Call(f, a) => format!("{f}({})", render_ex(a, lvl, true)),
        Ex::Lambda(p, body, tail) => {
            let mut s = format!("fn({p}: number) -> number {{\n");
            for st in body {
                render_st(&mut s, st, lvl + 1);
            }
            ind(&mut s, lvl + 1);
            let _ = writeln!(s, "return {}", render_ex(tail, lvl + 1, true));
            ind(&mut s, lvl);
            s.push('}');
            s
        }
        Ex::Match(scr, arms) => {
            let mut s = format!("match {} {{\n", render_ex(scr, lvl, true));
            for a in arms {
                ind(&mut s, lvl + 1);
                s.push_str(&render_pat(&a.pat));
                s.push_str(" => ");
                if a.block {
                    s.push_str("{\n");
                    for st in &a.body {
                        render_st(&mut s, st, lvl + 2);
                    }
                    ind(&mut s, lvl + 2);
                    s.push_str(&render_ex(&a.tail, lvl + 2, true));
                    s.push('\n');
                    ind(&mut s, lvl + 1);
                    s.push_str("},\n");
                } else {
                    s.push_str(&render_ex(&a.tail, lvl + 1, true));
                    s.push_str(",\n");
                }
            }
            ind(&mut s, lvl);
            s.push('}');
            if top {
                s
            } else {
                format!("({s})")
            }
        }
    }
}

fn render_pat(p: &Pat) -> String {
    match p {
        Pat::True => "true".into(),
        Pat::False => "false".into(),
        Pat::Num(n) => n.to_string(),
        Pat::Str(s) => format!("\"{s}\""),
        Pat::Else => "else".into(),
        Pat::Wild => "_".into(),
        Pat::Bind(b) => b.clone(),
        Pat::A(sub) => format!("A({})", render_pat(sub)),
        Pat::B(Some(r)) => format!("B({r})"),
        Pat::B(None) => "B(_)".into(),
        Pat::C => "C".into(),
    }
}

fn render_st(out: &mut String, st: &St, lvl: usize) {
    ind(out, lvl);
    match st {
        St::Let(n, None, e) => {
            let _ = writeln!(out, "let {n} = {}", render_ex(e, lvl, true));
        }
        St::Let(n, Some(t), e) => {
            let _ = writeln!(out, "let {n}: {t} = {}", render_ex(e, lvl, true));
        }
        St::Assign(n, e) => {
            let _ = writeln!(out, "mut {n} = {}", render_ex(e, lvl, true));
        }
        St::Discard(e) => {
            let _ = writeln!(out, "let _ = {}", render_ex(e, lvl, true));
        }
        St::Push(n, e) => {
            let _ = writeln!(out, "mut {n}.push({})", render_ex(e, lvl, true));
        }
        St::For(v, it, body) => {
            let _ = writeln!(out, "for {v} in {} {{", render_ex(it, lvl, true));
            for b in body {
                render_st(out, b, lvl + 1);
            }
            ind(out, lvl);
            out.push_str("}\n");
        }
        St::BreakIf(c) | St::ContinueIf(c) => {
            let word = if matches!(st, St::BreakIf(_)) { "break" } else { "continue" };
            let _ = writeln!(out, "match {} {{", render_ex(c, lvl, true));
            ind(out, lvl + 1);
            out.push_str("true => {\n");
            ind(out, lvl + 2);
            out.push_str(word);
            out.push('\n');
            ind(out, lvl + 1);
            out.push_str("},\n");
            ind(out, lvl + 1);
            out.push_str("false => {},\n");
            ind(out, lvl);
            out.push_str("}\n");
        }
    }
}

fn render_fn(name: &str, p: &Prog) -> String {
    let mut s = format!("pub fn {name}(fx: fn(number) -> number) -> {} {{\n", ty_name(p.ret));
    for st in &p.body {
        render_st(&mut s, st, 1);
    }
    let tail = render_ex(&p.tail, 1, true);
    if p.ret == Ty::Res {
        let _ = writeln!(s, "  return Ok({tail})");
    } else {
        let _ = writeln!(s, "  return {tail}");
    }
    s.push_str("}\n\n");
    s
}

// ---------------------------------------------------------------------------
// The reference evaluator
// ---------------------------------------------------------------------------

#[derive(Clone)]
enum Val {
    Num(f64),
    Bool(bool),
    Str(String),
    Res(Result<f64, String>),
    ResB(Result<bool, String>),
    Nul(Option<f64>),
    /// 0 `A`, 1 `B`, 2 `C`.
    Tag(u8, Option<Box<Val>>),
    BRec(f64, String),
    Rec(f64, f64),
    Arr(Rc<RefCell<Vec<Val>>>),
    Fun(Rc<Closure>),
}

struct Closure {
    param: String,
    body: Vec<St>,
    tail: Ex,
    env: Env,
}

/// One block's bindings. A closure keeps its scope chain, so it reads a
/// captured binding as it is when the closure runs, as JavaScript does.
struct Scope {
    vars: RefCell<Vec<(String, Rc<RefCell<Val>>)>>,
    parent: Option<Env>,
}
type Env = Rc<Scope>;

fn child(env: &Env) -> Env {
    Rc::new(Scope { vars: RefCell::new(Vec::new()), parent: Some(env.clone()) })
}

fn bind(env: &Env, name: &str, v: Val) {
    env.vars.borrow_mut().push((name.to_string(), Rc::new(RefCell::new(v))));
}

fn cell(env: &Env, name: &str) -> Rc<RefCell<Val>> {
    let mut cur = Some(env.clone());
    while let Some(s) = cur {
        if let Some((_, c)) = s.vars.borrow().iter().rev().find(|(n, _)| n == name) {
            return c.clone();
        }
        cur = s.parent.clone();
    }
    panic!("the reference evaluator has no binding `{name}`")
}

enum Ctl {
    /// A `?` met an `Err`: the function returns it.
    Prop(String),
    Break,
    Continue,
}

struct Machine {
    trace: Vec<f64>,
    steps: usize,
}

fn num(v: Val) -> f64 {
    match v {
        Val::Num(n) => n,
        _ => panic!("expected a number"),
    }
}
fn boolean(v: Val) -> bool {
    match v {
        Val::Bool(b) => b,
        _ => panic!("expected a bool"),
    }
}

impl Machine {
    fn effect(&mut self, k: f64) {
        self.trace.push(k);
    }

    fn ex(&mut self, e: &Ex, env: &Env) -> Result<Val, Ctl> {
        self.steps += 1;
        assert!(self.steps < 5_000_000, "the reference evaluator ran away");
        Ok(match e {
            Ex::Num(n) => Val::Num(*n as f64),
            Ex::Bool(b) => Val::Bool(*b),
            Ex::Str(s) => Val::Str((*s).to_string()),
            Ex::Var(v) => cell(env, v).borrow().clone(),
            Ex::Fx(a) => {
                let n = num(self.ex(a, env)?);
                self.effect(n);
                Val::Num(n)
            }
            Ex::Fb(k, b) => {
                self.effect(*k as f64);
                Val::Bool(*b)
            }
            Ex::Fr(k, ok) => {
                self.effect(*k as f64);
                Val::Res(if *ok { Ok(*k as f64) } else { Err(format!("e{k}")) })
            }
            Ex::Frb(k, ok, b) => {
                self.effect(*k as f64);
                Val::ResB(if *ok { Ok(*b) } else { Err(format!("e{k}")) })
            }
            Ex::Fnl(k, p) => {
                self.effect(*k as f64);
                Val::Nul(if *p { Some(*k as f64) } else { None })
            }
            Ex::Fs(k, w) => {
                self.effect(*k as f64);
                let k = *k as f64;
                match w {
                    0 => Val::Tag(0, Some(Box::new(Val::Num(k)))),
                    1 => Val::Tag(1, Some(Box::new(Val::BRec(k, "x".into())))),
                    2 => Val::Tag(1, Some(Box::new(Val::BRec(k, "y".into())))),
                    _ => Val::Tag(2, None),
                }
            }
            Ex::Bin(op, a, b) => {
                let x = num(self.ex(a, env)?);
                let y = num(self.ex(b, env)?);
                match *op {
                    "+" => Val::Num(x + y),
                    "-" => Val::Num(x - y),
                    "*" => Val::Num(x * y),
                    "/" => Val::Num(x / y),
                    "<" => Val::Bool(x < y),
                    "==" => Val::Bool(x == y),
                    _ => unreachable!(),
                }
            }
            Ex::And(a, b) => {
                if boolean(self.ex(a, env)?) {
                    Val::Bool(boolean(self.ex(b, env)?))
                } else {
                    Val::Bool(false)
                }
            }
            Ex::Or(a, b) => {
                if boolean(self.ex(a, env)?) {
                    Val::Bool(true)
                } else {
                    Val::Bool(boolean(self.ex(b, env)?))
                }
            }
            Ex::Not(a) => Val::Bool(!boolean(self.ex(a, env)?)),
            Ex::Coal(a, b) => match self.ex(a, env)? {
                Val::Nul(Some(n)) => Val::Num(n),
                Val::Nul(None) => self.ex(b, env)?,
                _ => panic!("`??` over a value that is not Nullable"),
            },
            Ex::Try(a) => match self.ex(a, env)? {
                Val::Res(Ok(n)) => Val::Num(n),
                Val::ResB(Ok(b)) => Val::Bool(b),
                Val::Res(Err(s)) | Val::ResB(Err(s)) => return Err(Ctl::Prop(s)),
                _ => panic!("`?` over a value that is not a Result"),
            },
            Ex::ArrLit(xs) => {
                let mut out = Vec::new();
                for x in xs {
                    out.push(self.ex(x, env)?);
                }
                Val::Arr(Rc::new(RefCell::new(out)))
            }
            Ex::Len(v) => match &*cell(env, v).borrow() {
                Val::Arr(a) => Val::Num(a.borrow().len() as f64),
                _ => panic!("`.length` on a value that is not an array"),
            },
            Ex::Field(v, f) => match (&*cell(env, v).borrow(), *f) {
                (Val::Rec(a, _), "a") => Val::Num(*a),
                (Val::Rec(_, b), "b") => Val::Num(*b),
                (Val::BRec(n, _), "n") => Val::Num(*n),
                (Val::BRec(_, s), "s") => Val::Str(s.clone()),
                _ => panic!("a field read the model does not have"),
            },
            Ex::CtorA(a) => Val::Tag(0, Some(Box::new(self.ex(a, env)?))),
            Ex::CtorB(a, s) => {
                let n = num(self.ex(a, env)?);
                Val::Tag(1, Some(Box::new(Val::BRec(n, (*s).to_string()))))
            }
            Ex::CtorC => Val::Tag(2, None),
            Ex::Sum3(a, b, c) => {
                let x = num(self.ex(a, env)?);
                let y = num(self.ex(b, env)?);
                let z = num(self.ex(c, env)?);
                Val::Num(x + y * 10.0 + z * 100.0)
            }
            Ex::Range(a) => {
                let n = num(self.ex(a, env)?).trunc().max(0.0) as i64;
                assert!(n < 10_000, "a generated range of {n}: the generator should keep bounds small");
                Val::Arr(Rc::new(RefCell::new((0..n).map(|i| Val::Num(i as f64)).collect())))
            }
            Ex::RangeFrom(a, b) => {
                let lo = num(self.ex(a, env)?).trunc() as i64;
                let hi = num(self.ex(b, env)?).trunc() as i64;
                assert!(hi - lo < 10_000, "a generated range of {}: the generator should keep bounds small", hi - lo);
                Val::Arr(Rc::new(RefCell::new((lo..hi).map(|i| Val::Num(i as f64)).collect())))
            }
            Ex::RecLit(a, b) => {
                let x = num(self.ex(a, env)?);
                let y = num(self.ex(b, env)?);
                Val::Rec(x, y)
            }
            Ex::Lambda(p, body, tail) => Val::Fun(Rc::new(Closure {
                param: p.clone(),
                body: body.clone(),
                tail: (**tail).clone(),
                env: env.clone(),
            })),
            Ex::Call(f, a) => {
                let fv = cell(env, f).borrow().clone();
                let arg = self.ex(a, env)?;
                let Val::Fun(c) = fv else { panic!("a call of a value that is not a function") };
                self.call(&c, arg)?
            }
            Ex::Match(scr, arms) => {
                let v = self.ex(scr, env)?;
                for a in arms {
                    let scope = child(env);
                    if pat_matches(&a.pat, &v, &scope) {
                        let scope = self.block(&a.body, &scope)?;
                        return self.ex(&a.tail, &scope);
                    }
                }
                panic!("no arm matched in the reference evaluator")
            }
        })
    }

    fn call(&mut self, c: &Closure, arg: Val) -> Result<Val, Ctl> {
        let scope = child(&c.env);
        bind(&scope, &c.param, arg);
        let scope = self.block(&c.body, &scope)?;
        self.ex(&c.tail, &scope)
    }

    /// Runs `sts` and returns the scope after them. Each `let` opens a new
    /// scope, so a closure made before it never sees it: a name means the
    /// binding in view where it is written.
    fn block(&mut self, sts: &[St], env: &Env) -> Result<Env, Ctl> {
        let mut env = env.clone();
        for st in sts {
            if let St::Let(n, _, e) = st {
                let v = self.ex(e, &env)?;
                env = child(&env);
                bind(&env, n, v);
            } else {
                self.st(st, &env)?;
            }
        }
        Ok(env)
    }

    fn st(&mut self, st: &St, env: &Env) -> Result<(), Ctl> {
        match st {
            St::Let(..) => unreachable!("`block` binds a `let`"),
            St::Assign(n, e) => {
                let v = self.ex(e, env)?;
                *cell(env, n).borrow_mut() = v;
            }
            St::Discard(e) => {
                self.ex(e, env)?;
            }
            St::Push(n, e) => {
                let v = self.ex(e, env)?;
                match &*cell(env, n).borrow() {
                    Val::Arr(a) => a.borrow_mut().push(v),
                    _ => panic!("push on a value that is not an array"),
                }
            }
            St::For(var, it, body) => {
                let Val::Arr(a) = self.ex(it, env)? else { panic!("a loop over a value that is not an array") };
                // `for of` walks the array as it is at each step.
                let mut i = 0;
                loop {
                    let item = {
                        let b = a.borrow();
                        if i >= b.len() {
                            break;
                        }
                        b[i].clone()
                    };
                    i += 1;
                    let scope = child(env);
                    bind(&scope, var, item);
                    match self.block(body, &scope) {
                        Ok(_) | Err(Ctl::Continue) => {}
                        Err(Ctl::Break) => break,
                        Err(p) => return Err(p),
                    }
                }
            }
            St::BreakIf(c) => {
                if boolean(self.ex(c, env)?) {
                    return Err(Ctl::Break);
                }
            }
            St::ContinueIf(c) => {
                if boolean(self.ex(c, env)?) {
                    return Err(Ctl::Continue);
                }
            }
        }
        Ok(())
    }
}

fn pat_matches(p: &Pat, v: &Val, scope: &Env) -> bool {
    match (p, v) {
        (Pat::Else | Pat::Wild, _) => true,
        (Pat::Bind(b), _) => {
            bind(scope, b, v.clone());
            true
        }
        (Pat::True, Val::Bool(b)) => *b,
        (Pat::False, Val::Bool(b)) => !*b,
        (Pat::Num(n), Val::Num(x)) => *n as f64 == *x,
        (Pat::Str(s), Val::Str(x)) => s == x,
        (Pat::A(sub), Val::Tag(0, Some(pl))) => pat_matches(sub, pl, scope),
        (Pat::B(r), Val::Tag(1, Some(pl))) => {
            if let Some(r) = r {
                bind(scope, r, (**pl).clone());
            }
            true
        }
        (Pat::C, Val::Tag(2, None)) => true,
        _ => false,
    }
}

/// What a program does, as the driver prints it: the trace and the result.
#[derive(PartialEq, Debug, Clone)]
struct Outcome {
    trace: Vec<f64>,
    result: String,
}

fn show_num(n: f64) -> String {
    if n == n.trunc() && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

fn evaluate(p: &Prog) -> Outcome {
    let mut m = Machine { trace: Vec::new(), steps: 0 };
    let root: Env = Rc::new(Scope { vars: RefCell::new(Vec::new()), parent: None });
    let env = child(&root);
    let r = m.block(&p.body, &env).and_then(|env| m.ex(&p.tail, &env));
    let result = match (r, p.ret) {
        (Ok(Val::Num(n)), Ty::Num) => format!("N:{}", show_num(n)),
        (Ok(Val::Bool(b)), Ty::Bool) => format!("B:{b}"),
        (Ok(Val::Num(n)), Ty::Res) => format!("OK:N:{}", show_num(n)),
        (Err(Ctl::Prop(s)), Ty::Res) => format!("ERR:{s}"),
        (Err(Ctl::Break | Ctl::Continue), _) => panic!("a break outside a loop"),
        _ => panic!("the reference evaluator returned a value of the wrong type"),
    };
    Outcome { trace: m.trace, result }
}

// ---------------------------------------------------------------------------
// The generators
// ---------------------------------------------------------------------------

/// A fixed-seed generator, so a failure reproduces exactly.
struct Lcg(u64);
impl Lcg {
    fn next(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.0 >> 33) % n as u64) as usize
    }
    fn chance(&mut self, pct: usize) -> bool {
        self.next(100) < pct
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Cat {
    TryOrder,
    ShortCircuit,
    NestedMatch,
    Loops,
    Captures,
}

const CATS: [Cat; 5] = [Cat::TryOrder, Cat::ShortCircuit, Cat::NestedMatch, Cat::Loops, Cat::Captures];

fn cat_name(c: Cat) -> &'static str {
    match c {
        Cat::TryOrder => "try_order",
        Cat::ShortCircuit => "short_circuit",
        Cat::NestedMatch => "nested_match",
        Cat::Loops => "loops",
        Cat::Captures => "captures",
    }
}

#[derive(Clone)]
struct VarInfo {
    name: String,
    ty: Ty,
    /// A `let` the code may write with `mut`.
    assignable: bool,
    /// The lambda nesting depth the binding was made at.
    depth: usize,
    /// A number known to stay below about 20: a loop binding or a small
    /// literal. Only these go into a range bound.
    small: bool,
}

const NAMES: [&str; 12] = ["a", "b", "c", "d", "x", "y", "z", "v", "w", "i", "j", "k"];

struct Gen {
    rng: Lcg,
    cat: Cat,
    vars: Vec<VarInfo>,
    scopes: Vec<usize>,
    /// Inside a function returning a `Result`, outside every lambda.
    can_try: bool,
    lambda: usize,
    /// The next effect id; each call site records its own.
    k: i64,
    /// Loops the code is inside, so `break` and `continue` have a target.
    loops: usize,
    /// The next expression is the whole value of a `let`, `mut`, `return`
    /// or arm. Only a `match` there may have block arms: one nested inside a
    /// larger expression is E0300.
    top: bool,
}

impl Gen {
    fn new(seed: u64, cat: Cat) -> Self {
        Gen { rng: Lcg(seed), cat, vars: Vec::new(), scopes: vec![0], can_try: false, lambda: 0, k: 1, loops: 0, top: false }
    }

    fn eff(&mut self) -> i64 {
        let k = self.k;
        self.k += 1;
        k
    }

    fn push_scope(&mut self) {
        self.scopes.push(self.vars.len());
    }
    fn pop_scope(&mut self) {
        let n = self.scopes.pop().unwrap();
        self.vars.truncate(n);
    }

    /// The bindings in view, the innermost of each name.
    fn visible(&self) -> Vec<VarInfo> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for v in self.vars.iter().rev() {
            if seen.insert(v.name.clone()) {
                out.push(v.clone());
            }
        }
        out
    }

    fn of_ty(&self, t: Ty) -> Vec<VarInfo> {
        self.visible().into_iter().filter(|v| v.ty == t).collect()
    }

    fn pick_var(&mut self, t: Ty) -> Option<String> {
        let vs = self.of_ty(t);
        if vs.is_empty() {
            None
        } else {
            Some(vs[self.rng.next(vs.len())].name.clone())
        }
    }

    /// A writable binding of type `t`: a `let` made at the current lambda
    /// depth.
    fn pick_assignable(&mut self, t: Ty) -> Option<String> {
        let vs: Vec<VarInfo> = self
            .of_ty(t)
            .into_iter()
            .filter(|v| v.assignable && v.depth == self.lambda)
            .collect();
        if vs.is_empty() {
            None
        } else {
            Some(vs[self.rng.next(vs.len())].name.clone())
        }
    }

    /// A name for a new binding: never one the current scope already holds,
    /// often one an outer scope holds, so the binding shadows it.
    fn fresh(&mut self) -> String {
        let start = *self.scopes.last().unwrap();
        let here: HashSet<String> = self.vars[start..].iter().map(|v| v.name.clone()).collect();
        let free: Vec<&str> = NAMES.iter().copied().filter(|n| !here.contains(*n)).collect();
        if free.is_empty() {
            let mut i = 0;
            loop {
                let n = format!("t{i}");
                if !here.contains(&n) {
                    return n;
                }
                i += 1;
            }
        }
        free[self.rng.next(free.len())].to_string()
    }

    fn declare(&mut self, name: &str, ty: Ty, assignable: bool) {
        self.vars.push(VarInfo { name: name.to_string(), ty, assignable, depth: self.lambda, small: false });
    }

    fn declare_small(&mut self, name: &str) {
        self.declare(name, Ty::Num, false);
        self.vars.last_mut().unwrap().small = true;
    }

    fn small_leaf(&mut self) -> Ex {
        let vs: Vec<String> = self.visible().into_iter().filter(|v| v.small).map(|v| v.name).collect();
        if !vs.is_empty() && self.rng.chance(80) {
            Ex::Var(vs[self.rng.next(vs.len())].clone())
        } else {
            self.lit()
        }
    }

    fn lit(&mut self) -> Ex {
        Ex::Num(self.rng.next(10) as i64)
    }

    // -- numbers -----------------------------------------------------------

    fn num(&mut self, d: usize) -> Ex {
        let top = std::mem::replace(&mut self.top, false);
        if d == 0 {
            return self.num_leaf();
        }
        let w = self.num_weights();
        match pick(&mut self.rng, &w) {
            0 => self.num_leaf(),
            1 => {
                let op = ["+", "-", "*"][self.rng.next(3)];
                Ex::Bin(op, Box::new(self.num(d - 1)), Box::new(self.num(d - 1)))
            }
            2 => Ex::Fx(Box::new(self.num(d - 1))),
            3 if self.can_try => self.try_num(d, top),
            4 => Ex::Coal(Box::new(self.nul()), Box::new(self.num(d - 1))),
            5 => Ex::Sum3(Box::new(self.num(d - 1)), Box::new(self.num(d - 1)), Box::new(self.num(d - 1))),
            6 => self.match_ex(Ty::Num, d - 1, top),
            7 => match self.pick_var(Ty::Fun) {
                Some(f) => Ex::Call(f, Box::new(self.num(d - 1))),
                None => self.num_leaf(),
            },
            8 => match self.pick_var(Ty::Rec) {
                Some(r) => Ex::Field(r, ["a", "b"][self.rng.next(2)]),
                None => self.num_leaf(),
            },
            9 => match self.pick_var(Ty::ArrN) {
                Some(xs) => Ex::Len(xs),
                None => self.num_leaf(),
            },
            10 => match self.pick_var(Ty::BRec) {
                Some(r) => Ex::Field(r, "n"),
                None => self.num_leaf(),
            },
            _ => self.num_leaf(),
        }
    }

    fn num_leaf(&mut self) -> Ex {
        match self.rng.next(3) {
            0 => self.lit(),
            1 => match self.pick_var(Ty::Num) {
                Some(v) => Ex::Var(v),
                None => self.lit(),
            },
            _ => {
                let k = self.eff();
                Ex::Fx(Box::new(Ex::Num(k)))
            }
        }
    }

    /// `[leaf, bin, fx, try, ??, sum3, match, call, rec field, length, B field]`
    fn num_weights(&self) -> Vec<usize> {
        match self.cat {
            Cat::TryOrder => vec![3, 4, 2, 6, 1, 3, 1, 1, 1, 1, 1],
            Cat::ShortCircuit => vec![4, 3, 1, 2, 4, 1, 1, 0, 0, 0, 0],
            Cat::NestedMatch => vec![4, 3, 1, 1, 1, 1, 6, 0, 1, 0, 2],
            Cat::Loops => vec![5, 3, 1, 0, 0, 0, 1, 0, 0, 1, 0],
            Cat::Captures => vec![4, 3, 1, 0, 0, 1, 1, 6, 0, 1, 0],
        }
    }

    fn try_num(&mut self, d: usize, top: bool) -> Ex {
        if d > 1 && self.rng.chance(20) {
            // `?` straight after a `match` whose arms are `Result`s.
            return Ex::Try(Box::new(self.match_ex(Ty::Res, d - 1, top)));
        }
        let k = self.eff();
        let ok = !self.rng.chance(15);
        Ex::Try(Box::new(Ex::Fr(k, ok)))
    }

    fn res(&mut self, d: usize) -> Ex {
        let top = std::mem::replace(&mut self.top, false);
        if d > 0 && self.rng.chance(25) {
            return self.match_ex(Ty::Res, d - 1, top);
        }
        let k = self.eff();
        let ok = !self.rng.chance(20);
        Ex::Fr(k, ok)
    }

    fn nul(&mut self) -> Ex {
        if let Some(v) = self.pick_var(Ty::Nul) {
            if self.rng.chance(30) {
                return Ex::Var(v);
            }
        }
        let k = self.eff();
        let p = self.rng.chance(50);
        Ex::Fnl(k, p)
    }

    // -- bools -------------------------------------------------------------

    fn boolean(&mut self, d: usize) -> Ex {
        let top = std::mem::replace(&mut self.top, false);
        if d == 0 {
            return self.bool_leaf();
        }
        let w = match self.cat {
            // leaf, &&, ||, !, compare, try, match
            Cat::ShortCircuit => vec![2, 4, 4, 1, 2, 2, 1],
            Cat::TryOrder => vec![2, 3, 3, 1, 1, 4, 0],
            _ => vec![4, 2, 2, 1, 3, 1, 1],
        };
        match pick(&mut self.rng, &w) {
            0 => self.bool_leaf(),
            1 => Ex::And(Box::new(self.boolean(d - 1)), Box::new(self.boolean(d - 1))),
            2 => Ex::Or(Box::new(self.boolean(d - 1)), Box::new(self.boolean(d - 1))),
            3 => Ex::Not(Box::new(self.boolean(d - 1))),
            4 => {
                let op = ["<", "=="][self.rng.next(2)];
                Ex::Bin(op, Box::new(self.num(d - 1)), Box::new(self.num(d - 1)))
            }
            5 if self.can_try => {
                let k = self.eff();
                let ok = !self.rng.chance(15);
                let b = self.rng.chance(50);
                Ex::Try(Box::new(Ex::Frb(k, ok, b)))
            }
            6 => self.match_ex(Ty::Bool, d - 1, top),
            _ => self.bool_leaf(),
        }
    }

    fn bool_leaf(&mut self) -> Ex {
        match self.rng.next(4) {
            0 => Ex::Bool(self.rng.chance(50)),
            1 => match self.pick_var(Ty::Bool) {
                Some(v) => Ex::Var(v),
                None => Ex::Bool(self.rng.chance(50)),
            },
            _ => {
                let k = self.eff();
                let b = self.rng.chance(50);
                Ex::Fb(k, b)
            }
        }
    }

    // -- unions ------------------------------------------------------------

    fn sh(&mut self, d: usize) -> Ex {
        self.top = false;
        match self.rng.next(4) {
            0 => {
                let k = self.eff();
                let w = self.rng.next(4) as u8;
                Ex::Fs(k, w)
            }
            1 => match self.pick_var(Ty::Sh) {
                Some(v) => Ex::Var(v),
                None => Ex::CtorC,
            },
            2 => Ex::CtorA(Box::new(self.num(d.min(1)))),
            _ => {
                if self.rng.chance(25) {
                    Ex::CtorC
                } else {
                    Ex::CtorB(Box::new(self.num(d.min(1))), ["x", "y"][self.rng.next(2)])
                }
            }
        }
    }

    fn of(&mut self, t: Ty, d: usize) -> Ex {
        match t {
            Ty::Num => self.num(d),
            Ty::Bool => self.boolean(d),
            Ty::Res => self.res(d),
            Ty::Sh => self.sh(d),
            Ty::Str => {
                self.top = false;
                match self.pick_var(Ty::BRec) {
                    Some(r) if self.rng.chance(60) => Ex::Field(r, "s"),
                    _ => Ex::Str(["x", "y", "z"][self.rng.next(3)]),
                }
            }
            _ => unreachable!("no generator for {t:?}"),
        }
    }

    // -- match -------------------------------------------------------------

    /// A `match` whose arms give a `t`.
    fn match_ex(&mut self, t: Ty, d: usize, top: bool) -> Ex {
        self.top = false;
        let kind = self.rng.next(if self.of_ty(Ty::Str).is_empty() && self.of_ty(Ty::BRec).is_empty() { 3 } else { 4 });
        let mut pats: Vec<(Pat, Option<(String, Ty)>)> = Vec::new();
        let scr = match kind {
            0 => {
                let scr = self.boolean(d.min(2));
                if self.rng.chance(50) {
                    pats.push((Pat::True, None));
                    pats.push((Pat::False, None));
                } else {
                    pats.push((Pat::False, None));
                    pats.push((Pat::True, None));
                }
                scr
            }
            1 => {
                let scr = self.num(d.min(2));
                let mut lits: Vec<i64> = Vec::new();
                for _ in 0..1 + self.rng.next(3) {
                    let n = self.rng.next(6) as i64;
                    if !lits.contains(&n) {
                        lits.push(n);
                    }
                }
                for n in lits {
                    pats.push((Pat::Num(n), None));
                }
                pats.push(self.catch_all(Ty::Num));
                scr
            }
            2 => {
                let scr = self.sh(d.min(1));
                let mut order: Vec<usize> = vec![0, 1, 2];
                let mut covered = [false; 3];
                for _ in 0..3 {
                    let i = self.rng.next(order.len());
                    let which = order.remove(i);
                    if self.rng.chance(20) {
                        continue;
                    }
                    match which {
                        0 => {
                            if self.rng.chance(35) {
                                let n = self.rng.next(5) as i64;
                                pats.push((Pat::A(Box::new(Pat::Num(n))), None));
                            } else if self.rng.chance(20) {
                                pats.push((Pat::A(Box::new(Pat::Wild)), None));
                                covered[0] = true;
                            } else {
                                let b = self.fresh_pat_name();
                                pats.push((Pat::A(Box::new(Pat::Bind(b.clone()))), Some((b, Ty::Num))));
                                covered[0] = true;
                            }
                        }
                        1 => {
                            if self.rng.chance(20) {
                                pats.push((Pat::B(None), None));
                            } else {
                                let b = self.fresh_pat_name();
                                pats.push((Pat::B(Some(b.clone())), Some((b, Ty::BRec))));
                            }
                            covered[1] = true;
                        }
                        _ => {
                            pats.push((Pat::C, None));
                            covered[2] = true;
                        }
                    }
                }
                if !covered.iter().all(|c| *c) {
                    pats.push(self.catch_all(Ty::Sh));
                }
                scr
            }
            _ => {
                let scr = match (self.pick_var(Ty::Str), self.pick_var(Ty::BRec)) {
                    (Some(v), Some(r)) => match self.rng.chance(50) {
                        true => Ex::Var(v),
                        false => Ex::Field(r, "s"),
                    },
                    (Some(v), None) => Ex::Var(v),
                    (None, Some(r)) => Ex::Field(r, "s"),
                    (None, None) => unreachable!(),
                };
                let mut lits: Vec<&'static str> = Vec::new();
                for _ in 0..1 + self.rng.next(2) {
                    let s = ["x", "y", "z"][self.rng.next(3)];
                    if !lits.contains(&s) {
                        lits.push(s);
                    }
                }
                for s in lits {
                    pats.push((Pat::Str(s), None));
                }
                pats.push(self.catch_all(Ty::Str));
                scr
            }
        };
        let mut arms = Vec::new();
        for (p, b) in pats {
            self.push_scope();
            if let Some((n, ty)) = b {
                self.declare(&n, ty, false);
            }
            arms.push(self.arm(p, t, d, top));
            self.pop_scope();
        }
        Ex::Match(Box::new(scr), arms)
    }

    fn fresh_pat_name(&mut self) -> String {
        NAMES[self.rng.next(NAMES.len())].to_string()
    }

    fn catch_all(&mut self, t: Ty) -> (Pat, Option<(String, Ty)>) {
        match self.rng.next(3) {
            0 => (Pat::Else, None),
            1 => (Pat::Wild, None),
            _ => {
                let b = self.fresh_pat_name();
                (Pat::Bind(b.clone()), Some((b, t)))
            }
        }
    }

    fn arm(&mut self, pat: Pat, t: Ty, d: usize, top: bool) -> Arm {
        let block_pct = if self.cat == Cat::NestedMatch { 60 } else { 30 };
        if !top || !self.rng.chance(block_pct) {
            let tail = self.arm_tail(t, d, top);
            return Arm { pat, block: false, body: Vec::new(), tail };
        }
        let mut body = Vec::new();
        for _ in 0..self.rng.next(3) {
            // A `let` in a block arm, often shadowing an outer name.
            let ty = [Ty::Num, Ty::Num, Ty::Bool, Ty::Str][self.rng.next(4)];
            self.top = true;
            let e = self.of(ty, d.min(2));
            let n = self.fresh();
            self.declare(&n, ty, true);
            // A written string literal has its literal type, so a `match` on
            // it over other literals is refused (E0220): annotate it.
            let annot = if ty == Ty::Str { Some("string") } else { None };
            body.push(St::Let(n, annot, e));
        }
        if self.rng.chance(20) {
            if let Some(n) = self.pick_assignable(Ty::Num) {
                self.top = true;
                let e = self.num(d.min(2));
                body.push(St::Assign(n, e));
            }
        }
        let tail = self.arm_tail(t, d, top);
        Arm { pat, block: true, body, tail }
    }

    /// An arm's value: often a nested `match` (the #417 shape).
    fn arm_tail(&mut self, t: Ty, d: usize, top: bool) -> Ex {
        let nest = if self.cat == Cat::NestedMatch { 45 } else { 15 };
        if d > 0 && self.rng.chance(nest) {
            return self.match_ex(t, d - 1, top);
        }
        match t {
            Ty::Num => {
                // Prefer a binding the arm made, so the value read from the
                // wrong scope is a wrong answer.
                let local = self.vars[*self.scopes.last().unwrap()..]
                    .iter()
                    .filter(|v| v.ty == Ty::Num)
                    .map(|v| v.name.clone())
                    .collect::<Vec<_>>();
                if !local.is_empty() && self.rng.chance(60) {
                    let n = local[self.rng.next(local.len())].clone();
                    let k = self.rng.next(1000) as i64;
                    return Ex::Bin("+", Box::new(Ex::Var(n)), Box::new(Ex::Num(k)));
                }
                self.top = top;
                self.num(d.min(2))
            }
            _ => {
                self.top = top;
                self.of(t, d.min(2))
            }
        }
    }

    // -- statements --------------------------------------------------------

    fn let_of(&mut self, ty: Ty, d: usize) -> St {
        let e = match ty {
            Ty::ArrN => Ex::ArrLit((0..self.rng.next(4)).map(|_| self.num(d.min(1))).collect()),
            Ty::Rec => Ex::RecLit(Box::new(self.num(d)), Box::new(self.num(d))),
            Ty::Nul => self.nul(),
            _ => {
                self.top = true;
                self.of(ty, d)
            }
        };
        let n = self.fresh();
        let annot = match ty {
            Ty::Rec => Some("R"),
            Ty::Sh => Some("Sh"),
            Ty::ArrN => Some("Array<number>"),
            _ => None,
        };
        self.declare(&n, ty, true);
        St::Let(n, annot, e)
    }

    fn assign_num(&mut self, d: usize) -> Option<St> {
        let n = self.pick_assignable(Ty::Num)?;
        let e = if self.rng.chance(40) {
            let b = self.num(d);
            Ex::Bin("+", Box::new(Ex::Var(n.clone())), Box::new(b))
        } else {
            self.top = true;
            self.num(d)
        };
        Some(St::Assign(n, e))
    }

    fn prog(&mut self) -> Prog {
        match self.cat {
            Cat::TryOrder => self.prog_try(),
            Cat::ShortCircuit => self.prog_short(),
            Cat::NestedMatch => self.prog_match(),
            Cat::Loops => self.prog_loops(),
            Cat::Captures => self.prog_captures(),
        }
    }

    fn prog_try(&mut self) -> Prog {
        self.can_try = true;
        let mut body = Vec::new();
        for _ in 0..1 + self.rng.next(4) {
            let st = match self.rng.next(8) {
                0..=2 => self.let_of(Ty::Num, 3),
                3 => self.let_of(Ty::ArrN, 2),
                4 => self.let_of(Ty::Rec, 2),
                5 => self.let_of(Ty::Bool, 3),
                6 => {
                    self.top = true;
                    let e = self.num(3);
                    St::Discard(e)
                }
                _ => self.assign_num(3).unwrap_or_else(|| self.let_of(Ty::Num, 3)),
            };
            body.push(st);
        }
        if self.rng.chance(20) {
            body.push(self.small_loop(2));
        }
        self.top = true;
        let tail = self.num(2);
        Prog { ret: Ty::Res, body, tail }
    }

    fn prog_short(&mut self) -> Prog {
        self.can_try = self.rng.chance(30);
        let mut body = Vec::new();
        for _ in 0..self.rng.next(4) {
            let st = match self.rng.next(5) {
                0 | 1 => self.let_of(Ty::Bool, 3),
                2 => self.let_of(Ty::Nul, 1),
                3 => self.let_of(Ty::Num, 2),
                _ => {
                    self.top = true;
                    let e = self.boolean(3);
                    St::Discard(e)
                }
            };
            body.push(st);
        }
        self.top = true;
        let (ret, tail) = if self.can_try {
            (Ty::Res, self.num(2))
        } else if self.rng.chance(60) {
            (Ty::Bool, self.boolean(3))
        } else {
            (Ty::Num, self.num(2))
        };
        Prog { ret, body, tail }
    }

    fn prog_match(&mut self) -> Prog {
        self.can_try = self.rng.chance(25);
        let mut body = Vec::new();
        for _ in 0..1 + self.rng.next(2) {
            body.push(self.let_of(Ty::Sh, 1));
        }
        if self.rng.chance(50) {
            body.push(self.let_of(Ty::Num, 1));
        }
        for _ in 0..self.rng.next(3) {
            let st = match self.rng.next(3) {
                0 => {
                    let e = self.match_ex(Ty::Num, 3, true);
                    let n = self.fresh();
                    self.declare(&n, Ty::Num, true);
                    St::Let(n, None, e)
                }
                1 => match self.pick_assignable(Ty::Num) {
                    // `mut v = match ...`, the #417 shape.
                    Some(n) => St::Assign(n, self.match_ex(Ty::Num, 3, true)),
                    None => self.let_of(Ty::Num, 2),
                },
                _ => self.let_of(Ty::Num, 3),
            };
            body.push(st);
        }
        let tail = if self.rng.chance(50) { self.match_ex(Ty::Num, 3, true) } else { self.num(2) };
        let ret = if self.can_try { Ty::Res } else { Ty::Num };
        Prog { ret, body, tail }
    }

    /// A loop body statement.
    fn loop_body(&mut self, d: usize, acc: &str, cnt: &str) -> Vec<St> {
        let mut out = Vec::new();
        for _ in 0..1 + self.rng.next(3) {
            let st = match self.rng.next(9) {
                0 | 1 => {
                    let e = self.loop_val();
                    St::Assign(acc.to_string(), Ex::Bin("+", Box::new(Ex::Var(acc.to_string())), Box::new(Ex::Fx(Box::new(e)))))
                }
                2 => St::Assign(cnt.to_string(), Ex::Bin("+", Box::new(Ex::Var(cnt.to_string())), Box::new(Ex::Num(1)))),
                3 | 4 if d > 0 => self.loop_st(d - 1, acc, cnt),
                5 => {
                    let c = self.loop_cond();
                    St::BreakIf(c)
                }
                6 => {
                    let c = self.loop_cond();
                    St::ContinueIf(c)
                }
                7 => {
                    let e = self.loop_val();
                    let n = self.fresh();
                    self.declare(&n, Ty::Num, true);
                    St::Let(n, None, e)
                }
                _ => {
                    let e = self.loop_val();
                    St::Discard(Ex::Fx(Box::new(e)))
                }
            };
            out.push(st);
        }
        out
    }

    /// A value from the loop bindings in view.
    fn loop_val(&mut self) -> Ex {
        let a = self.num_leaf_novar_effect();
        if self.rng.chance(50) {
            let b = self.num_leaf_novar_effect();
            Ex::Bin(["+", "*"][self.rng.next(2)], Box::new(Ex::Bin("*", Box::new(a), Box::new(Ex::Num(10)))), Box::new(b))
        } else {
            a
        }
    }

    fn num_leaf_novar_effect(&mut self) -> Ex {
        match self.pick_var(Ty::Num) {
            Some(v) if self.rng.chance(80) => Ex::Var(v),
            _ => self.lit(),
        }
    }

    fn loop_cond(&mut self) -> Ex {
        let a = self.num_leaf_novar_effect();
        let b = self.lit();
        Ex::Bin(["==", "<"][self.rng.next(2)], Box::new(b), Box::new(a))
    }

    /// What a loop walks.
    fn iterable(&mut self) -> Ex {
        match self.rng.next(6) {
            0 => Ex::ArrLit((0..self.rng.next(4)).map(|_| self.lit()).collect()),
            1 => match self.pick_var(Ty::ArrN) {
                Some(v) => Ex::Var(v),
                None => Ex::Range(Box::new(self.lit())),
            },
            2 | 3 => Ex::Range(Box::new(self.bound())),
            _ => Ex::RangeFrom(Box::new(self.bound()), Box::new(self.bound())),
        }
    }

    /// A range bound: a literal, a loop binding plus or times a literal, or a
    /// quotient that is not whole.
    fn bound(&mut self) -> Ex {
        match self.rng.next(5) {
            0 => self.lit(),
            1 | 2 => {
                let v = self.small_leaf();
                let l = Ex::Num(self.rng.next(3) as i64);
                Ex::Bin(["+", "-"][self.rng.next(2)], Box::new(v), Box::new(l))
            }
            3 => {
                let v = self.small_leaf();
                Ex::Bin("/", Box::new(v), Box::new(Ex::Num(2)))
            }
            _ => Ex::Bin("/", Box::new(Ex::Num(self.rng.next(9) as i64)), Box::new(Ex::Num(2))),
        }
    }

    fn loop_st(&mut self, d: usize, acc: &str, cnt: &str) -> St {
        let it = self.iterable();
        // Often reuse an outer loop binding's name, so the inner loop shadows
        // it. Never `acc` or `cnt`: the body writes those, and a write to a
        // loop binding is outside this suite (see the README).
        let small: Vec<String> = self
            .visible()
            .into_iter()
            .filter(|v| v.small && v.name != "acc" && v.name != "cnt")
            .map(|v| v.name)
            .collect();
        let v = if !small.is_empty() && self.rng.chance(35) {
            small[self.rng.next(small.len())].clone()
        } else {
            ["i", "j", "k", "x"][self.rng.next(4)].to_string()
        };
        self.push_scope();
        self.declare_small(&v);
        self.loops += 1;
        let body = self.loop_body(d, acc, cnt);
        self.loops -= 1;
        self.pop_scope();
        St::For(v, it, body)
    }

    fn small_loop(&mut self, d: usize) -> St {
        let it = self.iterable();
        let v = ["i", "j"][self.rng.next(2)].to_string();
        self.push_scope();
        self.declare_small(&v);
        let mut body = Vec::new();
        for _ in 0..1 + self.rng.next(2) {
            match self.assign_num(d) {
                Some(s) => body.push(s),
                None => {
                    let e = self.num(d);
                    body.push(St::Discard(e));
                }
            }
        }
        self.pop_scope();
        St::For(v, it, body)
    }

    fn prog_loops(&mut self) -> Prog {
        let mut body = vec![St::Let("acc".into(), None, Ex::Num(0)), St::Let("cnt".into(), None, Ex::Num(0))];
        self.declare("acc", Ty::Num, true);
        self.declare("cnt", Ty::Num, true);
        if self.rng.chance(40) {
            body.push(self.let_of(Ty::ArrN, 0));
        }
        if self.rng.chance(40) {
            let n = self.fresh();
            body.push(St::Let(n.clone(), None, self.lit()));
            self.declare_small(&n);
        }
        for _ in 0..1 + self.rng.next(2) {
            body.push(self.loop_st(2, "acc", "cnt"));
        }
        let tail = Ex::Bin(
            "+",
            Box::new(Ex::Var("acc".into())),
            Box::new(Ex::Bin("*", Box::new(Ex::Var("cnt".into())), Box::new(Ex::Num(100000)))),
        );
        Prog { ret: Ty::Num, body, tail }
    }

    fn lambda(&mut self, d: usize) -> Ex {
        let p = ["p", "q", "x", "y", "c"][self.rng.next(5)].to_string();
        self.push_scope();
        self.lambda += 1;
        let saved_try = self.can_try;
        self.can_try = false;
        self.declare(&p, Ty::Num, false);
        let mut body = Vec::new();
        for _ in 0..self.rng.next(3) {
            match self.rng.next(4) {
                0 if d > 0 => {
                    let e = self.lambda(d - 1);
                    let n = self.fresh();
                    self.declare(&n, Ty::Fun, false);
                    body.push(St::Let(n, None, e));
                }
                1 => {
                    if let Some(s) = self.assign_num(1) {
                        body.push(s);
                    }
                }
                _ => body.push(self.let_of(Ty::Num, 1)),
            }
        }
        self.top = true;
        let tail = self.num(2);
        self.can_try = saved_try;
        self.lambda -= 1;
        self.pop_scope();
        Ex::Lambda(p, body, Box::new(tail))
    }

    fn prog_captures(&mut self) -> Prog {
        let mut body = Vec::new();
        for _ in 0..1 + self.rng.next(2) {
            body.push(self.let_of(Ty::Num, 1));
        }
        for _ in 0..2 + self.rng.next(4) {
            let st = match self.rng.next(7) {
                0 | 1 => {
                    let e = self.lambda(2);
                    let n = self.fresh();
                    self.declare(&n, Ty::Fun, false);
                    St::Let(n, None, e)
                }
                // Write a binding a lambda may have captured.
                2 => self.assign_num(1).unwrap_or_else(|| self.let_of(Ty::Num, 1)),
                3 => self.let_of(Ty::Num, 2),
                4 => {
                    // Collect lambdas made in a loop, then call each.
                    // Its own name, so no binding in the loop shadows it.
                    let gs = format!("gs{}", self.eff());
                    let st0 = St::Let(gs.clone(), Some("Array<fn(number) -> number>"), Ex::ArrLit(Vec::new()));
                    self.declare(&gs, Ty::ArrF, false);
                    let it = self.iterable();
                    let v = ["i", "j", "k"][self.rng.next(3)].to_string();
                    self.push_scope();
                    self.declare_small(&v);
                    let mut lb = Vec::new();
                    if self.rng.chance(50) {
                        lb.push(self.let_of(Ty::Num, 1));
                    }
                    lb.push(St::Push(gs.clone(), self.lambda(1)));
                    self.pop_scope();
                    body.push(st0);
                    body.push(St::For(v, it, lb));
                    let acc = self.fresh();
                    body.push(St::Let(acc.clone(), None, Ex::Num(0)));
                    self.declare(&acc, Ty::Num, true);
                    self.push_scope();
                    let h = ["h", "g"][self.rng.next(2)].to_string();
                    self.declare(&h, Ty::Fun, false);
                    let arg = self.lit();
                    let call = Ex::Call(h.clone(), Box::new(arg));
                    let st = St::For(
                        h,
                        Ex::Var(gs),
                        vec![St::Assign(acc.clone(), Ex::Bin("+", Box::new(Ex::Var(acc.clone())), Box::new(Ex::Fx(Box::new(call)))))],
                    );
                    self.pop_scope();
                    st
                }
                _ => {
                    let e = match self.pick_var(Ty::Fun) {
                        Some(f) => Ex::Fx(Box::new(Ex::Call(f, Box::new(self.num(1))))),
                        None => self.num(1),
                    };
                    St::Discard(e)
                }
            };
            body.push(st);
        }
        self.top = true;
        let tail = self.num(2);
        Prog { ret: Ty::Num, body, tail }
    }
}

fn pick(rng: &mut Lcg, weights: &[usize]) -> usize {
    let total: usize = weights.iter().sum();
    let mut r = rng.next(total);
    for (i, w) in weights.iter().enumerate() {
        if r < *w {
            return i;
        }
        r -= w;
    }
    unreachable!()
}

// ---------------------------------------------------------------------------
// Known failures
// ---------------------------------------------------------------------------

/// A shape of program that mismatches on `main` today. Each entry names the
/// shape, a predicate that recognises it, and what fixes it: an open pull
/// request (`#412`) or a finding not yet fixed (`finding N`, in the findings
/// for this suite). A mismatch is excused only when its program has a known
/// shape. The list may only shrink: `known_failure_list_only_shrinks` holds
/// it to `KNOWN_CEILING`.
struct Known {
    shape: &'static str,
    fixed_by: &'static str,
    matches: fn(&Prog) -> bool,
}

const KNOWN: &[Known] = &[
    Known {
        shape: "a `?` inside a larger expression runs before what is written to its left",
        fixed_by: "#412",
        matches: has_nested_try,
    },
    Known {
        shape: "a `let` or `mut` of a `match` whose nested arms bind the same name",
        fixed_by: "#417",
        matches: has_match_binding_its_target,
    },
    Known {
        shape: "a range bound that is not whole, or that reads the name the loop binds",
        fixed_by: "#418",
        matches: has_odd_range,
    },
    Known {
        shape: "a `match` whose only arm is a catch-all and binds a name",
        fixed_by: "finding 1",
        matches: has_lone_catch_all_binding,
    },
    Known {
        shape: "an inner scope reads an outer name and then binds the same name",
        fixed_by: "finding 2",
        matches: has_read_then_shadow,
    },
    Known {
        shape: "two `let _ = match ..` in one scope",
        fixed_by: "finding 3",
        matches: has_two_discarded_matches,
    },
];

/// The most entries `KNOWN` may hold. Lower it when an entry goes; never raise
/// it.
const KNOWN_CEILING: usize = 6;

/// Calls `f` on every statement and expression of `p`. `f` gets each
/// expression with whether it is the whole value of its statement or arm.
fn walk(p: &Prog, f: &mut dyn FnMut(Node<'_>)) {
    walk_sts(&p.body, f);
    walk_ex(&p.tail, true, f);
}

#[derive(Clone, Copy)]
enum Node<'a> {
    St(&'a St),
    Ex(&'a Ex, bool),
}

fn walk_sts(sts: &[St], f: &mut dyn FnMut(Node<'_>)) {
    for st in sts {
        f(Node::St(st));
        match st {
            St::Let(_, _, e) | St::Assign(_, e) | St::Discard(e) | St::Push(_, e) | St::BreakIf(e) | St::ContinueIf(e) => {
                walk_ex(e, true, f)
            }
            St::For(_, it, body) => {
                walk_ex(it, true, f);
                walk_sts(body, f);
            }
        }
    }
}

fn walk_ex(e: &Ex, whole: bool, f: &mut dyn FnMut(Node<'_>)) {
    f(Node::Ex(e, whole));
    match e {
        Ex::Fx(a) | Ex::Not(a) | Ex::Try(a) | Ex::CtorA(a) | Ex::CtorB(a, _) | Ex::Range(a) | Ex::Call(_, a) => {
            walk_ex(a, false, f)
        }
        Ex::Bin(_, a, b) | Ex::And(a, b) | Ex::Or(a, b) | Ex::Coal(a, b) | Ex::RangeFrom(a, b) | Ex::RecLit(a, b) => {
            walk_ex(a, false, f);
            walk_ex(b, false, f);
        }
        Ex::Sum3(a, b, c) => {
            walk_ex(a, false, f);
            walk_ex(b, false, f);
            walk_ex(c, false, f);
        }
        Ex::ArrLit(xs) => xs.iter().for_each(|x| walk_ex(x, false, f)),
        Ex::Lambda(_, body, tail) => {
            walk_sts(body, f);
            walk_ex(tail, true, f);
        }
        Ex::Match(scr, arms) => {
            walk_ex(scr, false, f);
            for a in arms {
                walk_sts(&a.body, f);
                // An arm's value is whole when the `match` is.
                walk_ex(&a.tail, whole, f);
            }
        }
        _ => {}
    }
}

fn any(p: &Prog, pred: &mut dyn FnMut(Node<'_>) -> bool) -> bool {
    let mut found = false;
    walk(p, &mut |n| found = found || pred(n));
    found
}

/// Whether `e` reads the binding `name`, outside a lambda that rebinds it.
fn reads(e: &Ex, name: &str) -> bool {
    let mut hit = false;
    walk_ex(e, true, &mut |n| {
        if let Node::Ex(x, _) = n {
            hit = hit
                || match x {
                    Ex::Var(v) | Ex::Len(v) | Ex::Field(v, _) | Ex::Call(v, _) => v == name,
                    _ => false,
                };
        }
    });
    hit
}

fn has_nested_try(p: &Prog) -> bool {
    any(p, &mut |n| {
        matches!(n, Node::Ex(Ex::Try(_), false))
            // `match .. {}?` as the whole value of a `let` is hoisted whole.
            || matches!(n, Node::Ex(Ex::Try(inner), true) if contains_try(inner))
    })
}

fn contains_try(e: &Ex) -> bool {
    let mut hit = false;
    walk_ex(e, true, &mut |n| hit = hit || matches!(n, Node::Ex(Ex::Try(_), _)));
    hit
}

/// `let x = match ..` or `mut x = match ..` where an arm inside binds `x`
/// again, with a `let` or a pattern.
fn has_match_binding_its_target(p: &Prog) -> bool {
    any(p, &mut |n| match n {
        Node::St(St::Let(name, _, e @ Ex::Match(..)) | St::Assign(name, e @ Ex::Match(..))) => {
            let mut hit = false;
            walk_ex(e, true, &mut |m| {
                hit = hit
                    || match m {
                        Node::St(St::Let(n2, ..)) => n2 == name,
                        Node::Ex(Ex::Match(_, arms), _) => arms.iter().any(|a| pat_binds(&a.pat, name)),
                        _ => false,
                    }
            });
            hit
        }
        _ => false,
    })
}

fn pat_binds(p: &Pat, name: &str) -> bool {
    match p {
        Pat::Bind(b) | Pat::B(Some(b)) => b == name,
        Pat::A(sub) => pat_binds(sub, name),
        _ => false,
    }
}

fn has_odd_range(p: &Prog) -> bool {
    let odd = |b: &Ex| {
        let mut hit = false;
        walk_ex(b, true, &mut |n| hit = hit || matches!(n, Node::Ex(Ex::Bin("/", ..), _)));
        hit
    };
    any(p, &mut |n| match n {
        Node::St(St::For(v, it, _)) => match it {
            Ex::Range(b) => odd(b) || reads(b, v),
            Ex::RangeFrom(a, b) => odd(a) || odd(b) || reads(a, v) || reads(b, v),
            _ => false,
        },
        _ => false,
    })
}

fn has_lone_catch_all_binding(p: &Prog) -> bool {
    any(p, &mut |n| match n {
        Node::Ex(Ex::Match(_, arms), _) => {
            arms.len() == 1
                && match &arms[0].pat {
                    Pat::Bind(_) => true,
                    Pat::Else | Pat::Wild => arms[0].body.iter().any(|st| matches!(st, St::Let(..))),
                    _ => false,
                }
        }
        _ => false,
    })
}

/// A block with two `let _ = match ..`: each is lowered to a `let _`.
fn has_two_discarded_matches(p: &Prog) -> bool {
    let twice = |sts: &[St]| sts.iter().filter(|st| matches!(st, St::Discard(Ex::Match(..)))).count() >= 2;
    let mut hit = twice(&p.body);
    walk(p, &mut |n| {
        hit = hit
            || match n {
                Node::St(St::For(_, _, body)) => twice(body),
                Node::Ex(Ex::Lambda(_, body, _), _) => twice(body),
                Node::Ex(Ex::Match(_, arms), _) => arms.iter().any(|a| twice(&a.body)),
                _ => false,
            }
    });
    hit
}

/// An inner block (a loop body, a block arm, a lambda body) where a name is
/// read, by a statement before a `let` of the same name or by that `let`'s
/// own value, and a `for` whose iterable reads the name it binds.
fn has_read_then_shadow(p: &Prog) -> bool {
    fn st_reads(st: &St, name: &str) -> bool {
        match st {
            St::Let(_, _, e) | St::Assign(_, e) | St::Discard(e) | St::Push(_, e) | St::BreakIf(e) | St::ContinueIf(e) => {
                reads(e, name)
            }
            St::For(_, it, body) => reads(it, name) || body.iter().any(|b| st_reads(b, name)),
        }
    }
    fn block(sts: &[St], inner: bool) -> bool {
        for (i, st) in sts.iter().enumerate() {
            if let St::Let(n, _, e) = st {
                if inner && (reads(e, n) || sts[..i].iter().any(|b| st_reads(b, n))) {
                    return true;
                }
            }
            if let St::For(v, it, _) = st {
                if reads(it, v) {
                    return true;
                }
            }
        }
        false
    }
    let mut lists: Vec<(Vec<St>, bool)> = vec![(p.body.clone(), false)];
    walk(p, &mut |n| match n {
        Node::St(St::For(_, _, body)) => lists.push((body.clone(), true)),
        Node::Ex(Ex::Lambda(_, body, _), _) => lists.push((body.clone(), true)),
        Node::Ex(Ex::Match(_, arms), _) => {
            for a in arms {
                lists.push((a.body.clone(), true));
            }
        }
        _ => {}
    });
    lists.iter().any(|(l, inner)| block(l, *inner))
}

// ---------------------------------------------------------------------------
// The pipeline
// ---------------------------------------------------------------------------

fn check(src: &str) -> Result<(), String> {
    let m = glyph_parser::parse(src).map_err(|e| format!("parse: {e:?}"))?;
    let syms = glyph_resolver::collect_module_symbols(&m).map_err(|e| format!("symbols: {e:?}"))?;
    let prelude = glyph_resolver::build_prelude();
    let (resolved, re) = glyph_resolver::resolve_module(&m, syms, &prelude);
    if !re.is_empty() {
        return Err(format!("resolve: {re:?}"));
    }
    let (_tm, te) = glyph_typechecker::assign_types(&m, &resolved, &prelude);
    let errs: Vec<String> = te
        .iter()
        .filter(|e| e.severity() == glyph_typechecker::Severity::Error)
        .map(|e| format!("{} {e}", e.code()))
        .collect();
    if errs.is_empty() {
        Ok(())
    } else {
        Err(errs.join("\n"))
    }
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

const DRIVER_HEAD: &str = r#"import * as m from "./main";
function enc(v: any): string {
  if (typeof v === "number") return "N:" + String(v);
  if (typeof v === "boolean") return "B:" + String(v);
  if (v !== null && typeof v === "object" && v.tag === "Ok") return "OK:" + enc(v.value);
  if (v !== null && typeof v === "object" && v.tag === "Err") return "ERR:" + String(v.value);
  return "?:" + JSON.stringify(v);
}
function go(i: number, f: (fx: (n: number) => number) => unknown): void {
  const t: number[] = [];
  const fx = (n: number): number => {
    t.push(n);
    if (t.length > 100000) throw new Error("runaway");
    return n;
  };
  let r: string;
  try {
    r = enc(f(fx));
  } catch (e) {
    r = "THROW:" + String(e).replace(/\s+/g, " ");
  }
  console.log(String(i) + "|" + t.map((x) => String(x)).join(",") + "|" + r);
}
"#;

fn parse_outcome(line: &str) -> (usize, Outcome) {
    let mut parts = line.splitn(3, '|');
    let i: usize = parts.next().unwrap().parse().expect("a program index");
    let t = parts.next().expect("a trace");
    let r = parts.next().expect("a result").to_string();
    let trace = if t.is_empty() {
        Vec::new()
    } else {
        // A value that is not a number (`undefined`, read from the wrong
        // place) is NaN, which equals nothing the reference records.
        t.split(',').map(|n| n.parse::<f64>().unwrap_or(f64::NAN)).collect()
    };
    // Normalise a number result through f64, as the reference prints it.
    let result = normalise(&r);
    (i, Outcome { trace, result })
}

fn normalise(r: &str) -> String {
    for prefix in ["OK:N:", "N:"] {
        if let Some(n) = r.strip_prefix(prefix) {
            if let Ok(x) = n.parse::<f64>() {
                return format!("{prefix}{}", show_num(x));
            }
        }
    }
    r.to_string()
}

struct Generated {
    progs: Vec<Prog>,
    /// Programs the checker refused: a generator bug or a false refusal.
    refused: Vec<(String, String)>,
    /// Programs `glyph check` refuses with one of the emitter's documented
    /// limits (E0300, E0302, E0303). They are left out and counted.
    limits: usize,
}

fn generate(cat: Cat, count: usize) -> Generated {
    let seed = 0x5eed_0000 + cat as u64 * 7919;
    let mut rng = Lcg(seed);
    let mut progs = Vec::new();
    let mut refused = Vec::new();
    let mut limits = 0;
    let mut seen = HashSet::new();
    let mut attempts = 0;
    while progs.len() < count {
        attempts += 1;
        assert!(attempts < count * 20, "{}: the generator keeps repeating itself", cat_name(cat));
        let mut g = Gen::new(rng.0.wrapping_add(rng.next(1 << 30) as u64), cat);
        let p = g.prog();
        let src = render_fn("f", &p);
        if !seen.insert(src.clone()) {
            continue;
        }
        let whole = format!("{PRELUDE}{src}");
        if check(&whole).is_ok() {
            if let Err(e) = emit(&whole) {
                if ["Unsupported", "TryInNestedExpressionMatch", "TryInUnhoistablePosition"]
                    .iter()
                    .any(|k| e.starts_with(k))
                {
                    limits += 1;
                    continue;
                }
                refused.push((src, format!("emit: {e}")));
                continue;
            }
        }
        match check(&whole) {
            Ok(()) => progs.push(p),
            Err(e) => {
                refused.push((src, e));
                // Keep the count: a refusal is reported, not replaced silently.
                if refused.len() > count {
                    break;
                }
            }
        }
    }
    Generated { progs, refused, limits }
}

struct CatReport {
    cat: Cat,
    run: usize,
    mismatches: Vec<(usize, Prog, Outcome, Outcome)>,
    known: Vec<(usize, &'static str)>,
    refused: Vec<(String, String)>,
    limits: usize,
}

/// Emit `progs` as one module, run each under `tsx` and return what each
/// printed. `None` when the batch does not build or run, with the reason.
///
/// With `GLYPH_RUNTIME_SEMANTICS_GLYPH` set to a `glyph` binary, the module
/// is built by that binary's `glyph build --no-tsc` instead of the in-process
/// emitter, and runs against the runtime it writes. That is how a pull
/// request's binary is measured against the same programs.
fn run_batch(progs: &[Prog], dir: &Path) -> Result<Vec<Outcome>, String> {
    let mut src = String::from(PRELUDE);
    for (i, p) in progs.iter().enumerate() {
        src.push_str(&render_fn(&format!("f{i}"), p));
    }
    std::fs::create_dir_all(dir).unwrap();
    match std::env::var("GLYPH_RUNTIME_SEMANTICS_GLYPH") {
        Ok(bin) => {
            let srcdir = dir.join("src");
            std::fs::create_dir_all(&srcdir).unwrap();
            std::fs::write(srcdir.join("main.glyph"), &src).unwrap();
            let out = Command::new(&bin)
                .args(["build", "--no-tsc", "--no-test", "--out"])
                .arg(dir)
                .arg(&srcdir)
                .output()
                .map_err(|e| format!("run {bin}: {e}"))?;
            if !out.status.success() {
                return Err(format!(
                    "{bin} build failed:\n{}{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                ));
            }
        }
        Err(_) => {
            let ts = emit(&src).map_err(|e| format!("the module does not emit: {e}"))?;
            let runtime: PathBuf = [env!("CARGO_MANIFEST_DIR"), "..", "..", "runtime"].iter().collect();
            if !dir.join(".glyph-runtime").exists() {
                copy_dir(&runtime, &dir.join(".glyph-runtime"));
            }
            std::fs::write(dir.join("main.glyph"), &src).unwrap();
            std::fs::write(dir.join("main.ts"), &ts).unwrap();
        }
    }
    std::fs::write(dir.join("tsconfig.json"), TSCONFIG).unwrap();
    let mut driver = String::from(DRIVER_HEAD);
    for i in 0..progs.len() {
        let _ = writeln!(driver, "go({i}, m.f{i});");
    }
    std::fs::write(dir.join("driver.ts"), driver).unwrap();
    // A program that never ends is a failure, not a hang: the batch is
    // killed after a deadline that grows with its size, and `run_split`
    // narrows it down to the program.
    let deadline = std::time::Duration::from_millis(10_000 + 20 * progs.len() as u64);
    let mut child = Command::new("tsx")
        .arg("--tsconfig")
        .arg(dir.join("tsconfig.json"))
        .arg(dir.join("driver.ts"))
        .current_dir(dir)
        .stdout(std::process::Stdio::from(std::fs::File::create(dir.join("stdout.txt")).unwrap()))
        .stderr(std::process::Stdio::from(std::fs::File::create(dir.join("stderr.txt")).unwrap()))
        .spawn()
        .expect("run tsx");
    let started = std::time::Instant::now();
    let status = loop {
        if let Some(st) = child.try_wait().expect("wait for tsx") {
            break st;
        }
        if started.elapsed() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("ERROR: did not finish within {}s", deadline.as_secs()));
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    let stdout = std::fs::read_to_string(dir.join("stdout.txt")).unwrap_or_default();
    if !status.success() {
        let stderr = std::fs::read_to_string(dir.join("stderr.txt")).unwrap_or_default();
        return Err(format!("the driver failed:\n{stdout}{stderr}"));
    }
    let mut observed: Vec<Option<Outcome>> = vec![None; progs.len()];
    for line in stdout.lines().filter(|l| !l.is_empty()) {
        let (i, o) = parse_outcome(line);
        observed[i] = Some(o);
    }
    observed
        .into_iter()
        .enumerate()
        .map(|(i, o)| o.ok_or_else(|| format!("program {i} printed nothing")))
        .collect()
}

/// `run_batch`, but a batch that does not build or run is split in half until
/// the program at fault stands alone. That program's outcome is the failure,
/// so one program the emitter gets wrong costs one mismatch, not a category.
fn run_split(progs: &[Prog], dir: &Path) -> Vec<Outcome> {
    match run_batch(progs, dir) {
        Ok(v) => v,
        Err(e) if progs.len() == 1 => {
            // The line esbuild or the build names, without the temp path.
            let why = e
                .lines()
                .find(|l| l.contains("ERROR:") || l.contains("Error"))
                .unwrap_or("the program did not build or run")
                .rsplit("ERROR:")
                .next()
                .unwrap_or("")
                .trim()
                .to_string();
            vec![Outcome { trace: Vec::new(), result: format!("FAILED:{why}") }]
        }
        Err(_) => {
            let mid = progs.len() / 2;
            let mut out = run_split(&progs[..mid], &dir.join("a"));
            out.extend(run_split(&progs[mid..], &dir.join("b")));
            out
        }
    }
}

fn run_category(cat: Cat, count: usize, dir: &Path) -> CatReport {
    let g = generate(cat, count);
    let cdir = dir.join(cat_name(cat));
    let observed = run_split(&g.progs, &cdir);
    let mut mismatches = Vec::new();
    let mut known = Vec::new();
    for (i, (p, got)) in g.progs.iter().zip(observed).enumerate() {
        let want = evaluate(p);
        if got != want {
            let ignore_known = std::env::var("GLYPH_RUNTIME_SEMANTICS_IGNORE_KNOWN").is_ok();
            // With the pull requests' fixes in the build under test, their
            // entries excuse nothing: what they cover has to pass.
            let prs_in = std::env::var("GLYPH_RUNTIME_SEMANTICS_PRS_APPLIED").is_ok();
            match KNOWN
                .iter()
                .find(|k| !(ignore_known || prs_in && k.fixed_by.starts_with('#')) && (k.matches)(p))
            {
                Some(k) => known.push((i, k.fixed_by)),
                None => mismatches.push((i, p.clone(), want, got)),
            }
        }
    }
    CatReport { cat, run: g.progs.len(), mismatches, known, refused: g.refused, limits: g.limits }
}

// ---------------------------------------------------------------------------
// Shrinking a mismatch
// ---------------------------------------------------------------------------

/// Every program one step simpler than `p`: a statement removed, or an
/// expression replaced by a literal or by one of its own parts. Most are
/// ill-typed; the checker filters them.
fn shrink_candidates(p: &Prog) -> Vec<Prog> {
    let mut out = Vec::new();
    for body in sts_variants(&p.body) {
        out.push(Prog { ret: p.ret, body, tail: p.tail.clone() });
    }
    for tail in ex_variants(&p.tail) {
        out.push(Prog { ret: p.ret, body: p.body.clone(), tail });
    }
    out
}

fn sts_variants(sts: &[St]) -> Vec<Vec<St>> {
    let mut out = Vec::new();
    for i in 0..sts.len() {
        let mut v = sts.to_vec();
        v.remove(i);
        out.push(v);
    }
    for i in 0..sts.len() {
        for st in st_variants(&sts[i]) {
            let mut v = sts.to_vec();
            v[i] = st;
            out.push(v);
        }
    }
    out
}

fn st_variants(st: &St) -> Vec<St> {
    match st {
        St::Let(n, a, e) => ex_variants(e).into_iter().map(|e| St::Let(n.clone(), *a, e)).collect(),
        St::Assign(n, e) => ex_variants(e).into_iter().map(|e| St::Assign(n.clone(), e)).collect(),
        St::Discard(e) => ex_variants(e).into_iter().map(St::Discard).collect(),
        St::Push(n, e) => ex_variants(e).into_iter().map(|e| St::Push(n.clone(), e)).collect(),
        St::BreakIf(e) => ex_variants(e).into_iter().map(St::BreakIf).collect(),
        St::ContinueIf(e) => ex_variants(e).into_iter().map(St::ContinueIf).collect(),
        St::For(v, it, body) => {
            let mut out: Vec<St> = ex_variants(it).into_iter().map(|it| St::For(v.clone(), it, body.clone())).collect();
            out.extend(sts_variants(body).into_iter().map(|b| St::For(v.clone(), it.clone(), b)));
            out
        }
    }
}

fn bx(e: Ex) -> Box<Ex> {
    Box::new(e)
}

fn ex_variants(e: &Ex) -> Vec<Ex> {
    let mut out = Vec::new();
    // A literal of each type the expression may have.
    if !matches!(e, Ex::Num(0) | Ex::Bool(false)) {
        out.push(Ex::Num(0));
        out.push(Ex::Bool(false));
    }
    let un = |out: &mut Vec<Ex>, a: &Ex, f: &dyn Fn(Box<Ex>) -> Ex| {
        out.push(a.clone());
        for v in ex_variants(a) {
            out.push(f(bx(v)));
        }
    };
    match e {
        Ex::Fx(a) => un(&mut out, a, &|a| Ex::Fx(a)),
        Ex::Not(a) => un(&mut out, a, &|a| Ex::Not(a)),
        Ex::Try(a) => {
            for v in ex_variants(a) {
                out.push(Ex::Try(bx(v)));
            }
        }
        Ex::CtorA(a) => {
            out.push(Ex::CtorC);
            for v in ex_variants(a) {
                out.push(Ex::CtorA(bx(v)));
            }
        }
        Ex::CtorB(a, s) => {
            out.push(Ex::CtorC);
            for v in ex_variants(a) {
                out.push(Ex::CtorB(bx(v), s));
            }
        }
        Ex::Range(a) => {
            for v in ex_variants(a) {
                out.push(Ex::Range(bx(v)));
            }
        }
        Ex::Call(f, a) => {
            for v in ex_variants(a) {
                out.push(Ex::Call(f.clone(), bx(v)));
            }
        }
        Ex::Bin(_, a, b) | Ex::And(a, b) | Ex::Or(a, b) | Ex::Coal(a, b) | Ex::RangeFrom(a, b) | Ex::RecLit(a, b) => {
            let make = |x: Box<Ex>, y: Box<Ex>| -> Ex {
                match e {
                    Ex::Bin(..) => Ex::Bin(op_of(e), x, y),
                    Ex::And(..) => Ex::And(x, y),
                    Ex::Or(..) => Ex::Or(x, y),
                    Ex::Coal(..) => Ex::Coal(x, y),
                    Ex::RangeFrom(..) => Ex::RangeFrom(x, y),
                    _ => Ex::RecLit(x, y),
                }
            };
            out.push((**a).clone());
            out.push((**b).clone());
            for v in ex_variants(a) {
                out.push(make(bx(v), b.clone()));
            }
            for v in ex_variants(b) {
                out.push(make(a.clone(), bx(v)));
            }
        }
        Ex::Sum3(a, b, c) => {
            for (i, x) in [a, b, c].iter().enumerate() {
                out.push((***x).clone());
                for v in ex_variants(x) {
                    let mut parts = [a.clone(), b.clone(), c.clone()];
                    parts[i] = bx(v);
                    let [p, q, r] = parts;
                    out.push(Ex::Sum3(p, q, r));
                }
            }
        }
        Ex::ArrLit(xs) => {
            for i in 0..xs.len() {
                let mut v = xs.clone();
                v.remove(i);
                out.push(Ex::ArrLit(v));
                for x in ex_variants(&xs[i]) {
                    let mut v = xs.clone();
                    v[i] = x;
                    out.push(Ex::ArrLit(v));
                }
            }
        }
        Ex::Lambda(p, body, tail) => {
            for b in sts_variants(body) {
                out.push(Ex::Lambda(p.clone(), b, tail.clone()));
            }
            for t in ex_variants(tail) {
                out.push(Ex::Lambda(p.clone(), body.clone(), bx(t)));
            }
        }
        Ex::Match(scr, arms) => {
            for a in arms {
                out.push(a.tail.clone());
            }
            for v in ex_variants(scr) {
                out.push(Ex::Match(bx(v), arms.clone()));
            }
            for i in 0..arms.len() {
                let mut v = arms.clone();
                v.remove(i);
                out.push(Ex::Match(scr.clone(), v));
                let a = &arms[i];
                if a.block && a.body.is_empty() {
                    let mut v = arms.clone();
                    v[i].block = false;
                    out.push(Ex::Match(scr.clone(), v));
                }
                for b in sts_variants(&a.body) {
                    let mut v = arms.clone();
                    v[i].body = b;
                    out.push(Ex::Match(scr.clone(), v));
                }
                for t in ex_variants(&a.tail) {
                    let mut v = arms.clone();
                    v[i].tail = t;
                    out.push(Ex::Match(scr.clone(), v));
                }
                // A catch-all in place of the pattern.
                if !matches!(a.pat, Pat::Else) {
                    let mut v = arms.clone();
                    v[i].pat = Pat::Else;
                    v.truncate(i + 1);
                    out.push(Ex::Match(scr.clone(), v));
                }
            }
        }
        Ex::Num(n) if *n > 1 => out.push(Ex::Num(1)),
        Ex::Fr(k, false) => out.push(Ex::Fr(*k, true)),
        Ex::Frb(k, false, b) => out.push(Ex::Frb(*k, true, *b)),
        _ => {}
    }
    out
}

fn op_of(e: &Ex) -> &'static str {
    match e {
        Ex::Bin(op, ..) => op,
        _ => unreachable!(),
    }
}

/// The smallest program, by its source, that still checks, still mismatches,
/// and still mismatches in the same way the original did: a different
/// result, or the same result with a different trace.
fn shrink(p: &Prog, dir: &Path) -> Prog {
    let mut cur = p.clone();
    let kind = |want: &Outcome, got: &Outcome| want.result != got.result;
    let first_kind = {
        let want = evaluate(p);
        let got = run_split(std::slice::from_ref(p), &dir.join("seed"));
        kind(&want, &got[0])
    };
    for round in 0..300 {
        // Smallest first; only the first 300 that check are run.
        let mut all: Vec<(String, Prog)> = shrink_candidates(&cur).into_iter().map(|c| (render_fn("f", &c), c)).collect();
        all.sort_by(|a, b| (a.0.len(), &a.0).cmp(&(b.0.len(), &b.0)));
        all.dedup_by(|a, b| a.0 == b.0);
        let ignore_known = std::env::var("GLYPH_RUNTIME_SEMANTICS_IGNORE_KNOWN").is_ok();
        let cands: Vec<Prog> = all
            .into_iter()
            // A shrink stays outside the known shapes, so it shows the
            // mismatch the known list does not already explain.
            .filter(|(_, c)| ignore_known || !KNOWN.iter().any(|k| (k.matches)(c)))
            .filter(|(src, _)| {
                let whole = format!("{PRELUDE}{src}");
                check(&whole).is_ok() && emit(&whole).is_ok()
            })
            .take(300)
            .map(|(_, c)| c)
            .collect();
        // A candidate can be well-typed in a way the reference does not
        // model (`==` on two bools, say); it is dropped, not judged.
        let hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        let judged: Vec<(Prog, Outcome)> = cands
            .into_iter()
            .filter_map(|c| {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| evaluate(&c)))
                    .ok()
                    .map(|w| (c, w))
            })
            .collect();
        std::panic::set_hook(hook);
        if judged.is_empty() {
            break;
        }
        let progs: Vec<Prog> = judged.iter().map(|(c, _)| c.clone()).collect();
        let got = run_split(&progs, &dir.join(format!("r{round}")));
        let next = judged
            .iter()
            .zip(got)
            .find(|((_, want), g)| g != want && kind(want, g) == first_kind)
            .map(|((c, _), _)| c.clone());
        match next {
            Some(n) => cur = n,
            None => break,
        }
    }
    eprintln!("  shrunk a mismatch to {} bytes", render_fn("f", &cur).len());
    cur
}

fn programs_per_category() -> usize {
    std::env::var("GLYPH_RUNTIME_SEMANTICS_PROGRAMS")
        .ok()
        .map(|v| v.trim().parse().expect("GLYPH_RUNTIME_SEMANTICS_PROGRAMS is a count"))
        .unwrap_or(DEFAULT_PROGRAMS)
}

fn show(o: &Outcome) -> String {
    let t: Vec<String> = o.trace.iter().map(|n| show_num(*n)).collect();
    format!("trace [{}], result {}", t.join(", "), o.result)
}

#[test]
fn generated_programs_run_as_the_reference_evaluator_says() {
    let count = programs_per_category();
    let only: Option<String> = std::env::var("GLYPH_RUNTIME_SEMANTICS_ONLY").ok();
    if !tool_available("tsx") {
        return;
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("glyph-runtime-semantics-{}-{nanos}", std::process::id()));
    let keep = std::env::var("GLYPH_RUNTIME_SEMANTICS_KEEP").is_ok();
    let mut failures = String::new();
    for cat in CATS {
        if only.as_deref().is_some_and(|o| o != cat_name(cat)) {
            continue;
        }
        let start = std::time::Instant::now();
        let r = run_category(cat, count, &dir);
        eprintln!(
            "{}: {} programs run, {} mismatches, {} known, {} refused by the checker, {} left out at an emitter limit, {:.1}s",
            cat_name(r.cat),
            r.run,
            r.mismatches.len(),
            r.known.len(),
            r.refused.len(),
            r.limits,
            start.elapsed().as_secs_f64()
        );
        for k in KNOWN {
            let n = r.known.iter().filter(|(_, by)| *by == k.fixed_by).count();
            if n > 0 {
                eprintln!("  {n} known, {}: {}", k.fixed_by, k.shape);
            }
        }
        if !r.refused.is_empty() {
            let _ = writeln!(failures, "{}: the checker refused {} generated programs:", cat_name(r.cat), r.refused.len());
            for (src, e) in r.refused.iter().take(5) {
                let _ = writeln!(failures, "{src}{e}\n");
            }
        }
        if r.run < count {
            let _ = writeln!(failures, "{}: only {} of {count} programs run", cat_name(r.cat), r.run);
        }
        if !r.mismatches.is_empty() {
            let _ = writeln!(failures, "{}: {} mismatches", cat_name(r.cat), r.mismatches.len());
            let shrinking = std::env::var("GLYPH_RUNTIME_SEMANTICS_SHRINK").is_ok();
            let shown: usize = std::env::var("GLYPH_RUNTIME_SEMANTICS_SHOW").ok().and_then(|v| v.parse().ok()).unwrap_or(8);
            for (i, p, want, got) in r.mismatches.iter().take(shown) {
                let (p, want, got) = if shrinking {
                    let small = shrink(p, &dir.join(format!("shrink-{}-{i}", cat_name(r.cat))));
                    let w = evaluate(&small);
                    let g = run_split(std::slice::from_ref(&small), &dir.join(format!("shrunk-{}-{i}", cat_name(r.cat))))[0].clone();
                    (small, w, g)
                } else {
                    (p.clone(), want.clone(), got.clone())
                };
                let _ = writeln!(
                    failures,
                    "program {i}:\n{}  expected {}\n  observed {}\n",
                    render_fn("f", &p),
                    show(&want),
                    show(&got)
                );
            }
        }
    }
    if keep {
        eprintln!("kept the generated programs in {}", dir.display());
    } else {
        let _ = std::fs::remove_dir_all(&dir);
    }
    assert!(failures.is_empty(), "{failures}");
}

/// The known-failure list only shrinks, and every entry names an open pull
/// request.
#[test]
fn known_failure_list_only_shrinks() {
    assert!(
        KNOWN.len() <= KNOWN_CEILING,
        "KNOWN has {} entries and the ceiling is {KNOWN_CEILING}: the list of known failures may only shrink",
        KNOWN.len()
    );
    for k in KNOWN {
        assert!(
            k.fixed_by.starts_with('#') || k.fixed_by.starts_with("finding "),
            "`{}` names neither a pull request nor a finding",
            k.shape
        );
    }
    // Every entry names the shape it covers, so the list reads as a ledger.
    let shapes: HashSet<&str> = KNOWN.iter().map(|k| k.shape).collect();
    assert_eq!(shapes.len(), KNOWN.len(), "two KNOWN entries share a shape");
}

/// The release script's count is the bar; the sample in `cargo test` is
/// smaller and fixed.
#[test]
fn the_sample_is_smaller_than_the_bar() {
    const { assert!(DEFAULT_PROGRAMS <= BAR) };
}

/// The reference evaluator agrees with hand-worked answers, so a mismatch is
/// the compiler's and not the oracle's.
#[test]
fn the_reference_evaluator_reads_the_known_repros() {
    // #412: `let r = refundable && refund("a")?` with `refundable` false runs
    // no refund.
    let p = Prog {
        ret: Ty::Res,
        body: vec![St::Let("r".into(), None, Ex::And(Box::new(Ex::Bool(false)), Box::new(Ex::Try(Box::new(Ex::Frb(1, true, true))))))],
        tail: Ex::Num(0),
    };
    assert_eq!(evaluate(&p), Outcome { trace: vec![], result: "OK:N:0".into() });
    // #418: a nested `for i in array.range(i + 1)` over `range(3)` runs 6 times.
    let p = Prog {
        ret: Ty::Num,
        body: vec![
            St::Let("n".into(), None, Ex::Num(0)),
            St::For(
                "i".into(),
                Ex::Range(Box::new(Ex::Num(3))),
                vec![St::For(
                    "i".into(),
                    Ex::Range(Box::new(Ex::Bin("+", Box::new(Ex::Var("i".into())), Box::new(Ex::Num(1))))),
                    vec![St::Assign("n".into(), Ex::Bin("+", Box::new(Ex::Var("n".into())), Box::new(Ex::Num(1))))],
                )],
            ),
        ],
        tail: Ex::Var("n".into()),
    };
    assert_eq!(evaluate(&p).result, "N:6");
    // A lambda reads a captured binding as it is when it runs.
    let p = Prog {
        ret: Ty::Num,
        body: vec![
            St::Let("c".into(), None, Ex::Num(1)),
            St::Let(
                "g".into(),
                None,
                Ex::Lambda("p".into(), vec![], Box::new(Ex::Bin("+", Box::new(Ex::Var("p".into())), Box::new(Ex::Var("c".into()))))),
            ),
            St::Assign("c".into(), Ex::Num(5)),
        ],
        tail: Ex::Call("g".into(), Box::new(Ex::Num(1))),
    };
    assert_eq!(evaluate(&p).result, "N:6");
}
