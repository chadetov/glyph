//! G810, record 291: what `map` and `map_err` return on a `Result`.
//!
//! The two members are typed as generic calls with the receiver's `T` and
//! `E` put in: `map` is `fn(fn(T) -> U) -> Result<U, E>` and `map_err` is
//! `fn(fn(E) -> F) -> Result<T, F>`. The call binds `U` or `F` the way it
//! binds any generic call. These tests pin the promoted gap probe, the
//! classes of refusal the typing reaches, the shapes the benchmark
//! application writes, and a differential against a generic helper of the
//! same signature, which the checker typed before G810.

use glyph_resolver::{build_prelude, collect_module_symbols, resolve_module};
use glyph_typechecker::{assign_types, display_ty, Ty, TypeError, TypeMap};

fn check(src: &str) -> (TypeMap, Vec<TypeError>) {
    let m = glyph_parser::parse(src).expect("parse failed");
    let syms = collect_module_symbols(&m).unwrap();
    let prelude = build_prelude();
    let (resolved, _errs) = resolve_module(&m, syms, &prelude);
    assign_types(&m, &resolved, &prelude)
}

/// Each error as `(code, line, message)`, unused-name warnings left out.
/// Lines are 1-based.
fn diags(src: &str) -> Vec<(&'static str, usize, String)> {
    check(src)
        .1
        .into_iter()
        .filter(|e| !matches!(e.code(), "E0107" | "E0112"))
        .map(|e| {
            let line = src[..e.span().start as usize].matches('\n').count() + 1;
            (e.code(), line, e.to_string())
        })
        .collect()
}

fn code_lines(src: &str) -> Vec<(&'static str, usize)> {
    diags(src).iter().map(|(c, l, _)| (*c, *l)).collect()
}

/// The type the checker gives the exact text `needle` on its first
/// occurrence, displayed; `?` when it has no entry.
fn ty_at(src: &str, needle: &str) -> String {
    let (tm, _) = check(src);
    let start = src.find(needle).unwrap_or_else(|| panic!("needle `{needle}` in source")) as u32;
    let end = start + needle.len() as u32;
    let found = tm
        .iter()
        .find(|(span, _)| span.start == start && span.end == end)
        .map(|(_, ty)| display_ty(ty));
    found.unwrap_or_else(|| "?".to_string())
}

const ACC: &str = "module main\n\n\
pub type Acc = { id: string, n: int }\n\n\
pub type E1 = { m: string }\n\n\
pub type E2 = { k: string }\n\n\
fn to_e2(e: E1) -> E2 {\n  return { k: e.m }\n}\n\n\
fn to_s(e: E1) -> string {\n  return e.m\n}\n\n\
pub fn make(n: int) -> Result<Acc, E1> {\n  return Ok({ id: \"x\", n: n })\n}\n\n";

fn with(body: &str) -> String {
    format!("{ACC}{body}")
}

/// The stored G810 probe, promoted (`t2b`): after `.map_err(to_e2)?` the
/// binding is an `Acc`, so a mismatched `let` and an unknown field are
/// refused under `--no-tsc`. 0.1.240 passed both and left them to `tsc`
/// (TS2322, TS2339).
#[test]
fn a_value_out_of_map_err_and_try_is_the_payload_type() {
    let src = "module main\n\npub type Acc = { id: string, n: int }\n\npub type E1 = { m: string }\n\n\
               pub type E2 = { k: string }\n\nfn to_e2(e: E1) -> E2 {\n  return { k: e.m }\n}\n\n\
               pub fn make(n: int) -> Result<Acc, E1> {\n  return Ok({ id: \"x\", n: n })\n}\n\n\
               pub fn mapped(n: int) -> Result<int, E2> {\n  let a = make(n).map_err(to_e2)?\n  let z: int = a.id\n  return Ok(z + a.nope)\n}\n";
    let d = diags(src);
    assert_eq!(code_lines(src), vec![("E0204", 19), ("E0210", 20)], "{d:?}");
    assert!(d[0].2.contains("expected `int`, found `string`"), "{d:?}");
    assert!(d[1].2.contains("type `Acc` has no field `nope`"), "{d:?}");
}

#[test]
fn map_and_map_err_have_the_types_the_signatures_give() {
    let src = with(
        "fn len(a: Acc) -> int {\n  return a.n\n}\n\n\
         pub fn f(n: int) -> int {\n  let x = make(n).map_err(to_e2)\n  let y = make(n).map(len)\n  return 1\n}\n",
    );
    assert_eq!(ty_at(&src, "make(n).map_err(to_e2)"), "Result<Acc, E2>");
    assert_eq!(ty_at(&src, "make(n).map(len)"), "Result<int, E1>");
}

/// `cls` row `interp`: a record out of `.map_err(to_s)?` in `${}` is E0237,
/// a refusal `tsc` does not make (class c).
#[test]
fn a_record_out_of_map_err_in_a_template_is_e0237() {
    let src = with("pub fn interp(n: int) -> Result<string, string> {\n  let a = make(n).map_err(to_s)?\n  return Ok(\"${a}\")\n}\n");
    assert_eq!(code_lines(&src), vec![("E0237", 23)], "{:?}", diags(&src));
}

/// `cls` row `wrong_err`: the error type after `map_err` is the one `?`
/// propagates (class b).
#[test]
fn the_error_type_after_map_err_is_what_try_propagates() {
    let src = with("pub fn wrong_err(n: int) -> Result<int, int> {\n  let a = make(n).map_err(to_s)?\n  return Ok(a.n)\n}\n");
    let d = diags(&src);
    assert_eq!(code_lines(&src), vec![("E0203", 22)], "{d:?}");
    assert!(
        d[0].2.contains("propagates error type `string`, but the enclosing function returns `Result<_, int>`"),
        "{d:?}"
    );
}

/// `cls` row `untyped_lambda`: an untyped lambda's parameter is the slot's
/// `E` (D55), so a typo on it is E0210 with the near miss (class a).
#[test]
fn an_untyped_lambda_parameter_is_typed_from_the_slot() {
    let src = with("pub fn untyped_lambda(n: int) -> Result<int, string> {\n  let a = make(n).map_err(fn(e) { e.mm })?\n  return Ok(a.n)\n}\n");
    let d = diags(&src);
    assert_eq!(code_lines(&src), vec![("E0210", 22)], "{d:?}");
    assert!(d[0].2.contains("type `E1` has no field `mm`; did you mean `m`?"), "{d:?}");
    let ok = with("pub fn g(n: int) -> Result<int, string> {\n  let a = make(n).map_err(fn(e) { e.m })?\n  let b = make(n).map(fn(v) { v.n })\n  let z: string = b\n  return Ok(a.n)\n}\n");
    // `b` is a `Result<int, E1>`: the lambda's `v` is the slot's `Acc`.
    let d = diags(&ok);
    assert_eq!(code_lines(&ok), vec![("E0204", 24)], "{d:?}");
    assert!(d[0].2.contains("found `Result<int, E1>`"), "{d:?}");
}

/// `cls` row `async_cb`: an `async` function passed to `map` is the D40 kind
/// rule, E0211, a refusal `tsc` does not make (class d).
#[test]
fn an_async_callback_to_map_is_e0211() {
    let src = with(
        "pub async fn later(a: Acc) -> int {\n  return a.n\n}\n\n\
         pub fn async_cb(n: int) -> Result<int, E1> {\n  let _p = make(n).map(later)\n  return Ok(1)\n}\n",
    );
    let d = diags(&src);
    assert_eq!(code_lines(&src), vec![("E0211", 26)], "{d:?}");
    assert!(d[0].2.contains("expected `fn(Acc) -> int`, found `async fn(Acc) -> int`"), "{d:?}");
}

/// `cls` row `ret`: the mapped `Result` is compared where it is returned
/// (class b).
#[test]
fn a_returned_mapped_result_is_compared_with_the_declared_return() {
    let src = with("pub fn ret(n: int) -> Result<Acc, int> {\n  return make(n).map_err(to_s)\n}\n");
    let d = diags(&src);
    assert_eq!(code_lines(&src), vec![("E0204", 22)], "{d:?}");
    assert!(d[0].2.contains("expected `Result<Acc, int>`, found `Result<Acc, string>`"), "{d:?}");
}

/// Adversarial 1: `await f().map_err(g)` maps the awaited `Result`, the rule
/// the emitter's `place_awaits` follows, so it types as the parenthesized
/// form does.
#[test]
fn an_awaited_receiver_types_as_the_parenthesized_form() {
    let src = with(
        "async fn load(n: int) -> Result<Acc, E1> {\n  return make(n)\n}\n\n\
         pub async fn f(n: int) -> Result<int, string> {\n  let a = await load(n).map_err(to_s)?\n  let b = (await load(n)).map_err(to_s)?\n  let z: string = a.n\n  let y: string = b.n\n  return Ok(1)\n}\n",
    );
    assert_eq!(ty_at(&src, "load(n).map_err(to_s)"), "Result<Acc, string>");
    assert_eq!(ty_at(&src, "await load(n)).map_err(to_s)"), "Result<Acc, string>");
    assert_eq!(code_lines(&src), vec![("E0204", 28), ("E0204", 29)], "{:?}", diags(&src));
}

/// Adversarial 2 and 5: a `.map_err` on the next line of a chain, and `map`
/// and `map_err` chained in both orders.
#[test]
fn chains_read_whole_in_either_order() {
    let src = with(
        "fn len(a: Acc) -> int {\n  return a.n\n}\n\n\
         pub fn f(n: int) -> int {\n  let a = make(n)\n    .map_err(to_s)\n  let b = make(n).map(len).map_err(to_e2)\n  let c = make(n).map_err(to_e2).map(len)\n  return 1\n}\n",
    );
    assert_eq!(ty_at(&src, "make(n)\n    .map_err(to_s)"), "Result<Acc, string>");
    assert_eq!(ty_at(&src, "make(n).map(len).map_err(to_e2)"), "Result<int, E2>");
    assert_eq!(ty_at(&src, "make(n).map_err(to_e2).map(len)"), "Result<int, E2>");
}

/// Adversarial 3: the receiver is a generic stdlib call or a descriptor's
/// `parse`.
#[test]
fn generic_and_descriptor_receivers_are_read_whole() {
    let src = "module main\n\nimport std/json\n\npub type Note = { id: string }\n\n\
               pub fn a(s: string) -> Result<Note, string> {\n  return json.parse<Note>(s).map_err(fn(i: Array<Issue>) -> string { return \"bad\" })\n}\n\n\
               pub fn b(v: unknown) -> Result<Note, string> {\n  return Note.parse(v).map_err(fn(i: Array<Issue>) -> string { return \"bad\" })\n}\n\n\
               pub fn c(v: unknown) -> Result<Note, int> {\n  return Note.parse(v).map_err(fn(i: Array<Issue>) -> string { return \"bad\" })\n}\n";
    assert_eq!(
        ty_at(src, "json.parse<Note>(s).map_err(fn(i: Array<Issue>) -> string { return \"bad\" })"),
        "Result<Note, string>"
    );
    assert_eq!(code_lines(src), vec![("E0204", 16)], "{:?}", diags(src));
}

/// Adversarial 4: a receiver through a generic alias and through a second
/// name. `T` and `E` are read through either.
#[test]
fn a_receiver_through_an_alias_or_a_second_name() {
    let src = with(
        "type Res<T> = Result<T, string>\n\ntype Made = Result<Acc, E1>\n\n\
         pub fn a(r: Res<Acc>) -> Result<Acc, int> {\n  let n = r.map_err(fn(e: string) -> string { return e })?\n  let z: int = n.id\n  return Ok(n)\n}\n\n\
         pub fn b(r: Made) -> Result<Acc, E2> {\n  return r.map_err(to_e2)\n}\n\n\
         fn len(a: Acc) -> int {\n  return a.n\n}\n\n\
         pub fn c(r: Made) -> int {\n  let x = r.map(len)\n  return 1\n}\n",
    );
    // `T` and `E` are read through the second name and the alias. The
    // differential fixture below leaves these receivers out: a generic helper
    // of the same signature binds nothing from an argument whose type is an
    // alias of `Result` (`zz_map(r, len)` is `Result<int, ?>` on 0.1.240
    // for `r: Made` and for `r: Res<Acc>`), so there the helper is the one
    // that is wrong.
    assert_eq!(ty_at(&src, "r.map(len)"), "Result<int, E1>");
    let d = diags(&src);
    // `?` propagates a `string` into `Result<_, int>`, and `n` is an `Acc`.
    assert_eq!(code_lines(&src), vec![("E0203", 26), ("E0204", 27)], "{d:?}");
}

/// Adversarial 6: a generic named callback is instantiated against the slot
/// (G814); one whose own parameter appears only in its return leaves the
/// result undecided, with no leaked parameter (G816).
#[test]
fn a_generic_named_callback_binds_its_instantiation() {
    let src = with(
        "fn ident<T>(x: T) -> T {\n  return x\n}\n\n\
         fn conjure<A, B>(a: A) -> B {\n  return extern_ts(\"a\")\n}\n\n\
         pub fn f(n: int) -> int {\n  let a = make(n).map(ident)\n  let b = make(n).map_err(conjure)\n  return 1\n}\n",
    );
    assert_eq!(ty_at(&src, "make(n).map(ident)"), "Result<Acc, E1>");
    let b = ty_at(&src, "make(n).map_err(conjure)");
    assert!(!b.contains('B') && !b.contains('F'), "no parameter leaks: {b}");
    assert_eq!(b, "Result<Acc, ?>");
    let refused = with(
        "fn ident<T>(x: T) -> T {\n  return x\n}\n\n\
         pub fn f(n: int) -> Result<int, E1> {\n  let a = make(n).map(ident)?\n  let z: string = a.n\n  return Ok(1)\n}\n",
    );
    assert_eq!(code_lines(&refused), vec![("E0204", 27)], "{:?}", diags(&refused));
}

/// Adversarial 8: inside a generic body the receiver's `T` is the body's own
/// rigid parameter (D58); the call keeps it, and binds `U` from the callback.
#[test]
fn a_rigid_parameter_in_a_generic_body_is_kept() {
    let src = "module main\n\n\
               pub fn wrap<T>(r: Result<T, string>, f: fn(x: T) -> int) -> Result<int, string> {\n  return r.map(f)\n}\n\n\
               pub fn keep<T>(r: Result<T, string>) -> Result<T, int> {\n  return r.map_err(fn(e: string) -> int { return 1 })\n}\n\n\
               pub fn bad<T>(r: Result<T, string>) -> Result<string, string> {\n  return r.map(fn(x: T) -> T { return x })\n}\n";
    assert_eq!(ty_at(src, "r.map(f)"), "Result<int, string>");
    assert_eq!(ty_at(src, "r.map_err(fn(e: string) -> int { return 1 })"), "Result<T, int>");
    assert_eq!(code_lines(src), vec![("E0204", 12)], "{:?}", diags(src));
}

/// Adversarial 10: a callback that returns a `Result` nests, as the runtime
/// builds it; nothing is flattened.
#[test]
fn a_callback_returning_a_result_nests() {
    let src = with(
        "fn check(a: Acc) -> Result<int, E2> {\n  return Ok(a.n)\n}\n\n\
         pub fn f(n: int) -> int {\n  let r = make(n).map(check)\n  return 1\n}\n",
    );
    assert_eq!(ty_at(&src, "make(n).map(check)"), "Result<Result<int, E2>, E1>");
}

/// Adversarial 11 and 12: an `Option` receiver keeps G804's E0210, and a
/// receiver nothing types stays undecided, so nothing after it is judged.
#[test]
fn an_option_or_an_undecided_receiver_is_not_typed() {
    let opt = "module main\n\npub fn f(o: Option<int>) -> int {\n  let x = o.map(fn(v: int) -> int { return v })\n  return 1\n}\n";
    let d = diags(opt);
    assert_eq!(code_lines(opt), vec![("E0210", 4)], "{d:?}");
    let undecided = "module main\n\npub fn f(v: number) -> int {\n  let r = extern_ts(\"v\")\n  let a = r.map_err(fn(e: string) -> string { return e })\n  let z: string = a.anything\n  return 1\n}\n";
    assert_eq!(ty_at(undecided, "r.map_err(fn(e: string) -> string { return e })"), "?");
    assert_eq!(diags(undecided), vec![]);
}

/// A read of `map` that is not called keeps no type, as before.
#[test]
fn an_uncalled_member_read_is_not_typed() {
    let src = with("pub fn f(n: int) -> int {\n  let r = make(n)\n  let m = r.map\n  return 1\n}\n");
    assert_eq!(ty_at(&src, "r.map"), "?");
}

// --- The differential (record 291, section 2.4) -----------------------------
//
// Every `map` and `map_err` call the checker types on a `Result` is
// rewritten as a call of a generic helper with exactly the member's
// signature, the receiver as the first argument and any `await` in front of
// the receiver kept on it. The rewritten module is typed by the same
// checker, whose typing of a generic user function G810 did not touch. The
// member call and the helper call must have the same type at every site.

const HELPERS: &str = "\n\
fn zz_map_err<T, E, F>(r: Result<T, E>, f: fn(e: E) -> F) -> Result<T, F> {\n  return match r {\n    Ok(v) => Ok(v),\n    Err(e) => Err(f(e)),\n  }\n}\n\n\
fn zz_map<T, E, U>(r: Result<T, E>, f: fn(v: T) -> U) -> Result<U, E> {\n  return match r {\n    Ok(v) => Ok(f(v)),\n    Err(e) => Err(e),\n  }\n}\n";

/// One site: the member call's byte range, its receiver's and its
/// arguments', the method, and whether an `await` stands before the receiver.
#[derive(Debug, Clone)]
struct Site {
    /// Where the checker's span for the call starts.
    call_start: usize,
    /// Where the rewrite starts: the same, or the `(` of a parenthesized
    /// receiver, which the parser drops from the span.
    start: usize,
    end: usize,
    recv_end: usize,
    args: (usize, usize),
    method: &'static str,
    awaited: bool,
}

/// Every `.map(` and `.map_err(` whose member the checker typed as the
/// `Result` method: a function with the one type parameter of its own.
fn sites(src: &str, tm: &TypeMap) -> Vec<Site> {
    let mut out = Vec::new();
    let bytes = src.as_bytes();
    for (method, own) in [("map_err", "F"), ("map", "U")] {
        let pat = format!(".{method}(");
        let mut from = 0;
        while let Some(i) = src[from..].find(&pat) {
            let dot = from + i;
            from = dot + 1;
            let member_end = (dot + 1 + method.len()) as u32;
            let member = tm.iter().filter(|(s, _)| s.end == member_end).min_by_key(|(s, _)| s.start);
            let Some((span, ty)) = member else { continue };
            let Ty::Fn { type_params: Some(tp), .. } = ty else { continue };
            if tp.len() != 1 || tp[0].as_ref() != own {
                continue;
            }
            let lp = dot + pat.len() - 1;
            let mut depth = 0;
            let mut close = lp;
            let mut in_str = false;
            for (k, b) in bytes.iter().enumerate().skip(lp) {
                match (*b, in_str) {
                    (b'"', _) if k == 0 || bytes[k - 1] != b'\\' => in_str = !in_str,
                    (b'(', false) => depth += 1,
                    (b')', false) => {
                        depth -= 1;
                        if depth == 0 {
                            close = k;
                            break;
                        }
                    }
                    _ => {}
                }
            }
            let call_start = span.start as usize;
            let unbalanced = src[call_start..dot].matches(')').count() > src[call_start..dot].matches('(').count();
            let start = match unbalanced && src[..call_start].ends_with('(') {
                true => call_start - 1,
                false => call_start,
            };
            let awaited = src[..start].ends_with("await ");
            out.push(Site {
                call_start,
                start,
                end: close + 1,
                recv_end: dot,
                args: (lp + 1, close),
                method,
                awaited,
            });
        }
    }
    out.sort_by_key(|s| (s.start, std::cmp::Reverse(s.end)));
    out
}

/// Writes `src[lo..hi]` with every site inside it rewritten, recording each
/// helper call's range in the output against the site's index.
fn render(src: &str, sites: &[Site], lo: usize, hi: usize, awaited: bool, out: &mut String, at: &mut Vec<(usize, usize, usize)>) {
    let mut pos = lo;
    let mut first = true;
    let mut i = 0;
    while i < sites.len() {
        let s = &sites[i];
        if s.start < pos || s.end > hi {
            i += 1;
            continue;
        }
        let from = if s.awaited && !awaited { s.start - "await ".len() } else { s.start };
        if from < pos {
            i += 1;
            continue;
        }
        if awaited && first && s.start != lo {
            out.push_str("await ");
        }
        first = false;
        out.push_str(&src[pos..from]);
        let begin = out.len();
        out.push_str(&format!("zz_{}(", s.method));
        let recv_awaited = s.awaited || (awaited && s.start == lo);
        render(src, sites, s.start, s.recv_end, recv_awaited, out, at);
        // The receiver may end in the whitespace before a `.map_err` on the
        // next line; the helper call does not need it.
        while out.ends_with(char::is_whitespace) {
            out.pop();
        }
        out.push_str(", ");
        render(src, sites, s.args.0, s.args.1, false, out, at);
        out.push(')');
        at.push((i, begin, out.len()));
        pos = s.end;
        i += 1;
    }
    if awaited && first {
        out.push_str("await ");
    }
    out.push_str(&src[pos..hi]);
}

fn type_of_range(tm: &TypeMap, start: usize, end: usize) -> String {
    tm.iter()
        .find(|(s, _)| s.start as usize == start && s.end as usize == end)
        .map(|(_, t)| display_ty(t))
        .unwrap_or_else(|| "<no entry>".to_string())
}

/// The member call's type and the helper call's type at every site of
/// `src`, as `(site text, member, helper)`. Each `(written, expanded)` pair
/// is replaced in the rewritten module only: a parameter typed by an alias of `Result` is
/// written with the alias expanded on the helper's side. The expansion
/// stands in for G817: the generic binder the helper goes through binds
/// nothing from an argument typed by such an alias, which is the helper's
/// defect, not the member's.
fn differential_expanding(src: &str, expand: &[(&str, &str)]) -> Vec<(String, String, String)> {
    let (tm, _) = check(src);
    let found = sites(src, &tm);
    let mut out = String::new();
    let mut at = Vec::new();
    render(src, &found, 0, src.len(), false, &mut out, &mut at);
    for (written, expanded) in expand {
        let p = out.find(written).unwrap_or_else(|| panic!("`{written}` in the rewritten module"));
        out.replace_range(p..p + written.len(), expanded);
        let delta = expanded.len() as isize - written.len() as isize;
        for (_, b, e) in at.iter_mut() {
            if *b > p {
                *b = (*b as isize + delta) as usize;
                *e = (*e as isize + delta) as usize;
            }
        }
    }
    out.push_str(HELPERS);
    let (tm2, _) = check(&out);
    let mut rows: Vec<(String, String, String)> = at
        .iter()
        .map(|(i, b, e)| {
            let s = &found[*i];
            (
                src[s.start..s.end].to_string(),
                type_of_range(&tm, s.call_start, s.end),
                type_of_range(&tm2, *b, *e),
            )
        })
        .collect();
    assert_eq!(rows.len(), found.len(), "every site was rewritten once:\n{out}");
    rows.sort();
    rows
}

fn assert_agrees(name: &str, src: &str, count: usize) {
    assert_agrees_expanding(name, src, count, &[]);
}

fn assert_agrees_expanding(name: &str, src: &str, count: usize, expand: &[(&str, &str)]) {
    let rows = differential_expanding(src, expand);
    assert_eq!(rows.len(), count, "{name}: every site is found: {rows:?}");
    for (site, member, helper) in &rows {
        assert_ne!(member, "<no entry>", "{name}: `{site}` has no type");
        assert_eq!(member, helper, "{name}: `{site}` types differently from the helper");
    }
}

fn repo_file(rel: &str) -> String {
    let path: std::path::PathBuf = [env!("CARGO_MANIFEST_DIR"), "..", "..", "..", rel].iter().collect();
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {path:?}: {e}"))
}

/// The tracked single-module units with `Result` sites: 13 sites. The
/// multi-module apps (fridge, bracket, schedule, zipper) are checked against
/// the helper with the published binary outside the suite.
#[test]
fn the_tracked_sites_type_as_the_helper_does() {
    assert_agrees("load_feed", &repo_file("benchmarks/glyph/load_feed.glyph"), 4);
    assert_agrees("04_cli_tool", &repo_file("examples/04_cli_tool.glyph"), 7);
    assert_agrees("02_async_errors", &repo_file("examples/02_async_errors.glyph"), 1);
    assert_agrees(
        "fuzz seed",
        &repo_file("glyph-compiler/fuzz/seeds/examples-02_async_errors.glyph"),
        1,
    );
}

/// The shapes the benchmark application writes, in one module: an `await`
/// receiver, a chain across lines, `T.parse(v)` and `json.parse<T>(s)`, a
/// `Res<T>` alias, a generic callback, an untyped lambda,
/// both chain orders, a nested result, and the G810 probe's own site.
#[test]
fn the_application_shapes_type_as_the_helper_does() {
    let src = r#"module main

import std/json

pub type Note = { id: string, body: string }

pub type Acc = { id: string, n: int }

pub type E1 = { m: string }

pub type E2 = { k: string }

pub type Fault = { code: int }

type Res<T> = Result<T, string>

fn to_e2(e: E1) -> E2 {
  return { k: e.m }
}

fn to_s(e: E1) -> string {
  return e.m
}

fn fault_text(f: Fault) -> string {
  return "fault"
}

fn ident<T>(x: T) -> T {
  return x
}

fn note_id(n: Note) -> string {
  return n.id
}

fn checked(a: Acc) -> Result<int, E2> {
  return Ok(a.n)
}

pub fn make(n: int) -> Result<Acc, E1> {
  return Ok({ id: "x", n: n })
}

async fn load(n: int) -> Result<Acc, E1> {
  return make(n)
}

async fn save(n: int) -> Result<void, Fault> {
  return Ok(void)
}

fn stored<T>(r: Result<T, Fault>) -> Result<T, string> {
  return r.map_err(fault_text)
}

pub async fn awaited(n: int) -> Result<int, string> {
  let a = await load(n).map_err(to_s)?
  let b = (await load(n)).map_err(to_s)?
  await save(n).map_err(fault_text)?
  let c = await load(n).map(fn(x: Acc) -> int { x.n }).map_err(to_s)?
  return Ok(a.n + b.n + c)
}

pub fn chained(n: int) -> Result<string, string> {
  let a = make(n)
    .map_err(to_s)?
  let b = make(n).map(ident).map_err(to_e2)
  let c = make(n).map_err(to_e2).map(fn(x: Acc) -> string { x.id })
  return Ok(a.id)
}

pub fn parsed(text: string) -> Result<string, string> {
  let n = json.parse<Note>(text).map_err(fn(issues: Array<Issue>) -> string { return "bad" })?
  let m = Note.parse(n).map_err(fn(issues: Array<Issue>) -> string { return "bad" })?
  return Note.parse(m).map(note_id).map_err(fn(issues: Array<Issue>) -> string { return "bad" })
}

pub fn aliased(r: Res<Note>) -> Result<Note, string> {
  return r.map_err(fn(e: string) -> string { return e })
}

pub fn untyped(n: int) -> Result<int, string> {
  let a = make(n).map_err(fn(e) { e.m })?
  let b = make(n).map(fn(v) { v.n })
  return Ok(a.n)
}

pub fn mapped(n: int) -> Result<string, E2> {
  let a = make(n).map_err(to_e2)?
  return Ok(a.id)
}
"#;
    assert_agrees("shapes", src, 19);
}

/// The alias rows (record 291a §2). Receivers typed by a second name and by
/// a generic alias of `Result`, against a helper whose argument is written
/// with the alias expanded, which stands in for G817.
#[test]
fn alias_receivers_type_as_the_expanded_helper_does() {
    let src = r#"module main

pub type Note = { id: string, body: string }

pub type Acc = { id: string, n: int }

pub type E1 = { m: string }

pub type E2 = { k: string }

type Res<T> = Result<T, string>

type Made = Result<Acc, E1>

fn to_s(e: E1) -> string {
  return e.m
}

fn checked(a: Acc) -> Result<int, E2> {
  return Ok(a.n)
}

fn len(a: Acc) -> int {
  return a.n
}

pub fn aliased(r: Res<Note>, s: Made) -> int {
  let x = s.map_err(to_s)
  let y = s.map(checked)
  let z = s.map(len)
  let w = r.map(fn(n: Note) -> Result<string, E2> { return Ok(n.id) })
  let v = r.map_err(fn(e: string) -> int { return 1 })
  return 1
}
"#;
    let expand = [("r: Res<Note>, s: Made", "r: Result<Note, string>, s: Result<Acc, E1>")];
    assert_agrees_expanding("aliases", src, 5, &expand);
    assert_eq!(ty_at(src, "s.map(checked)"), "Result<Result<int, E2>, E1>");
    assert_eq!(ty_at(src, "r.map_err(fn(e: string) -> int { return 1 })"), "Result<Note, int>");
}

/// Expected-undecided (record 291a §3): the shape of the frozen ledger
/// application's `src/app/seed.glyph` lines 319 and 368. `saved` is a
/// `match` joining `Err(m)` with a call the checker leaves undecided, so
/// nothing establishes that it is a `Result`, and the call stays undecided
/// (record 291 §2.6 item 12). The helper assumes a `Result` receiver and
/// binds `E` from the lambda alone, which over-binds.
#[test]
fn a_receiver_nothing_types_stays_undecided_where_the_helper_over_binds() {
    let body = r#"module main

pub type Rate = { base: string }

pub type Fault = { code: int }

fn read_rate(n: int) -> Result<Rate, string> {
  return Ok({ base: "EUR" })
}

async fn insert(r: Rate) -> Result<void, Fault> {
  return Ok(void)
}

fn stored<T>(r: Result<T, Fault>) -> Result<T, string> {
  return match r {
    Ok(v) => Ok(v),
    Err(f) => Err("fault"),
  }
}

pub async fn load(n: int) -> Result<int, string> {
  let saved = match read_rate(n) {
    Err(m) => Err(m),
    Ok(rate) => stored(await insert(rate)),
  }
  let _ = CALL?
  return Ok(1)
}
"#;
    let member = "saved.map_err(fn(m: string) -> string { m })";
    let helper = "zz_map_err(saved, fn(m: string) -> string { m })";
    let src = body.replace("CALL", member);
    // A typed receiver would type the call; this one stays undecided.
    assert_eq!(ty_at(&src, member), "?");
    let emulated = format!("{}{HELPERS}", body.replace("CALL", helper));
    assert_eq!(ty_at(&emulated, helper), "Result<?, string>");
}
