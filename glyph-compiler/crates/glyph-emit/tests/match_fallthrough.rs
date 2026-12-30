//! A `match` takes the first arm in source order whose pattern matches (D9),
//! and the emitted code has to agree on every value the checker lets through.
//!
//! `Some("a") => 0, else => 1` used to throw "non-exhaustive match" for
//! `Some("b")`: the emitter grouped the arms by outer tag, and the inner
//! dispatch threw where control belonged to `else` (G890). This test
//! generates arm lists over small scrutinee types from a fixed seed, keeps the
//! ones the checker accepts, emits them, type-checks the result with `tsc
//! --strict`, runs each on every value of its type under `tsx`, and requires
//! that nothing throws and that every value lands on the arm a source-order
//! reading picks. Every value lands on some arm: a match the checker accepts
//! covers every value at every depth (G891), so the emitted throw is never
//! reached.
//!
//! The paths it covers: a literal under a variant payload, a variant head
//! under a payload, record field patterns at the top and under a payload,
//! array patterns with literals or variant heads inside, array patterns
//! under a variant payload and inside an array pattern, and each of these
//! with `else`, `_` or a binding as the last arm, or with no catch-all.
//!
//! The same arm lists check E0275, the warning for an arm that can never
//! run: no value lands on an arm it names, and over `Option<Mode>`, whose
//! values are listed in full, every arm no value lands on is named.
//!
//! An arm list with an array pattern below the top must emit whenever the
//! checker accepts it: `Some([]) => .., Some([x, ...rest]) => ..` was E0300
//! until both shapes took the chain.
//!
//! An arm also reads what it binds. Over `Pay`, whose `Paid` carries the named
//! record `Receipt` and whose `Card` writes the same fields inline, and over
//! `Option<Receipt>`, record patterns bind the number field `n` (shorthand and
//! renamed), and the arm returns its index plus 100 times what it bound, so a
//! field read from the wrong place is a wrong answer and not a pass. A named
//! record payload is stored under `value` and an inline one is spread flat
//! into the tag object; `Paid({ n })` read the tag object and bound
//! `undefined` (G915).

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Debug)]
enum V {
    S(&'static str),
    N(i64),
    Tag(&'static str, Option<Box<V>>),
    Rec(Vec<(&'static str, V)>),
    Arr(Vec<V>),
}

#[derive(Clone, Debug)]
enum P {
    Wild,
    Bind(&'static str),
    /// A binding the arm adds into its answer: the field it binds is a number
    /// in every value it matches. Under a record field whose key is the same
    /// name it renders as the shorthand (`{ n }`).
    NBind(&'static str),
    Else,
    S(&'static str),
    N(i64),
    Tag(&'static str, Option<Box<P>>),
    Rec(Vec<(&'static str, P)>),
    Arr(Vec<P>, Option<&'static str>),
}

fn tag(n: &'static str, v: V) -> V {
    V::Tag(n, Some(Box::new(v)))
}
fn unit(n: &'static str) -> V {
    V::Tag(n, None)
}
fn ptag(n: &'static str, p: P) -> P {
    P::Tag(n, Some(Box::new(p)))
}
fn punit(n: &'static str) -> P {
    P::Tag(n, None)
}

fn render_v(v: &V) -> String {
    match v {
        V::S(s) => format!("\"{s}\""),
        V::N(n) => n.to_string(),
        V::Tag(n, None) => n.to_string(),
        V::Tag(n, Some(p)) => format!("{n}({})", render_v(p)),
        V::Rec(fs) => {
            let inner: Vec<String> = fs.iter().map(|(k, v)| format!("{k}: {}", render_v(v))).collect();
            format!("{{ {} }}", inner.join(", "))
        }
        V::Arr(xs) => {
            let inner: Vec<String> = xs.iter().map(render_v).collect();
            format!("[{}]", inner.join(", "))
        }
    }
}

fn render_p(p: &P) -> String {
    match p {
        P::Wild => "_".into(),
        P::Bind(b) | P::NBind(b) => b.to_string(),
        P::Else => "else".into(),
        P::S(s) => format!("\"{s}\""),
        P::N(n) => n.to_string(),
        P::Tag(n, None) => n.to_string(),
        P::Tag(n, Some(sub)) => format!("{n}({})", render_p(sub)),
        P::Rec(fs) => {
            let inner: Vec<String> = fs
                .iter()
                .map(|(k, p)| match p {
                    P::NBind(b) if b == k => k.to_string(),
                    _ => format!("{k}: {}", render_p(p)),
                })
                .collect();
            format!("{{ {} }}", inner.join(", "))
        }
        P::Arr(els, rest) => {
            let mut inner: Vec<String> = els.iter().map(render_p).collect();
            if let Some(r) = rest {
                inner.push(format!("...{r}"));
            }
            format!("[{}]", inner.join(", "))
        }
    }
}

/// The reference: does `p` match `v`, read the way D9 states it.
fn matches(p: &P, v: &V) -> bool {
    match (p, v) {
        (P::Wild | P::Bind(_) | P::NBind(_) | P::Else, _) => true,
        (P::S(a), V::S(b)) => a == b,
        (P::N(a), V::N(b)) => a == b,
        (P::Tag(a, sub), V::Tag(b, payload)) => {
            a == b
                && match (sub, payload) {
                    (None, _) => true,
                    (Some(sp), Some(pv)) => matches(sp, pv),
                    (Some(_), None) => false,
                }
        }
        (P::Rec(fs), V::Rec(vs)) => fs.iter().all(|(k, sp)| {
            vs.iter()
                .find(|(vk, _)| vk == k)
                .is_some_and(|(_, fv)| matches(sp, fv))
        }),
        (P::Arr(els, rest), V::Arr(xs)) => {
            let len_ok = if rest.is_some() {
                xs.len() >= els.len()
            } else {
                xs.len() == els.len()
            };
            len_ok && els.iter().zip(xs).all(|(ep, ev)| matches(ep, ev))
        }
        _ => false,
    }
}

/// The sum of the numbers `p`'s `NBind`s take from `v`, which `p` matches.
fn bound_sum(p: &P, v: &V) -> i64 {
    match (p, v) {
        (P::NBind(_), V::N(n)) => *n,
        (P::NBind(_), _) => panic!("an NBind over a value that is not a number"),
        (P::Tag(_, Some(sp)), V::Tag(_, Some(pv))) => bound_sum(sp, pv),
        (P::Rec(fs), V::Rec(vs)) => fs
            .iter()
            .map(|(k, sp)| vs.iter().find(|(vk, _)| vk == k).map_or(0, |(_, fv)| bound_sum(sp, fv)))
            .sum(),
        (P::Arr(els, _), V::Arr(xs)) => els.iter().zip(xs).map(|(ep, ev)| bound_sum(ep, ev)).sum(),
        _ => 0,
    }
}

/// The names `p`'s `NBind`s introduce, in source order.
fn nbinds(p: &P, out: &mut Vec<&'static str>) {
    match p {
        P::NBind(b) => out.push(b),
        P::Tag(_, Some(sp)) => nbinds(sp, out),
        P::Rec(fs) => fs.iter().for_each(|(_, sp)| nbinds(sp, out)),
        P::Arr(els, _) => els.iter().for_each(|e| nbinds(e, out)),
        _ => {}
    }
}

/// The answer an arm gives on a value it takes: its index, plus 100 times the
/// numbers it bound.
fn answer(arm: usize, p: &P, v: &V) -> i64 {
    arm as i64 + 100 * bound_sum(p, v)
}

struct Family {
    ty: &'static str,
    values: Vec<V>,
    patterns: Vec<P>,
}

fn shape_values() -> Vec<V> {
    vec![
        tag("Circle", V::N(1)),
        tag("Circle", V::N(2)),
        tag("Square", V::N(1)),
        unit("Empty"),
    ]
}

fn receipt(n: i64, s: &'static str) -> V {
    V::Rec(vec![("n", V::N(n)), ("s", V::S(s))])
}

fn boxes() -> Vec<V> {
    let mut out = Vec::new();
    for k in shape_values() {
        for s in ["a", "b"] {
            out.push(V::Rec(vec![("k", k.clone()), ("s", V::S(s))]));
        }
    }
    out
}

fn families() -> Vec<Family> {
    let mode = |s| V::S(s);
    vec![
        Family {
            ty: "Option<Mode>",
            values: vec![unit("None"), tag("Some", mode("r")), tag("Some", mode("w")), tag("Some", mode("x"))],
            patterns: vec![
                punit("None"),
                ptag("Some", P::Wild),
                ptag("Some", P::Bind("m")),
                ptag("Some", P::S("r")),
                ptag("Some", P::S("w")),
                ptag("Some", P::S("x")),
            ],
        },
        Family {
            ty: "Option<Option<Mode>>",
            values: vec![
                unit("None"),
                tag("Some", unit("None")),
                tag("Some", tag("Some", mode("r"))),
                tag("Some", tag("Some", mode("w"))),
            ],
            patterns: vec![
                punit("None"),
                ptag("Some", punit("None")),
                ptag("Some", ptag("Some", P::S("r"))),
                ptag("Some", ptag("Some", P::Wild)),
                ptag("Some", ptag("Some", P::Bind("m"))),
                ptag("Some", P::Bind("o")),
                ptag("Some", P::Wild),
            ],
        },
        Family {
            ty: "Result<Shape, string>",
            values: {
                let mut v: Vec<V> = shape_values().into_iter().map(|s| tag("Ok", s)).collect();
                v.push(tag("Err", V::S("a")));
                v.push(tag("Err", V::S("b")));
                v
            },
            patterns: vec![
                ptag("Ok", P::Wild),
                ptag("Ok", P::Bind("s")),
                ptag("Ok", ptag("Circle", P::Wild)),
                ptag("Ok", ptag("Circle", P::N(1))),
                ptag("Ok", ptag("Circle", P::Bind("c"))),
                ptag("Ok", ptag("Square", P::Wild)),
                ptag("Ok", punit("Empty")),
                ptag("Err", P::Wild),
                ptag("Err", P::S("a")),
                ptag("Err", P::Bind("e")),
            ],
        },
        Family {
            ty: "Box",
            values: boxes(),
            patterns: vec![
                P::Rec(vec![("k", ptag("Circle", P::Wild)), ("s", P::Wild)]),
                P::Rec(vec![("k", ptag("Circle", P::N(1))), ("s", P::Bind("x"))]),
                P::Rec(vec![("k", punit("Empty")), ("s", P::S("a"))]),
                P::Rec(vec![("k", ptag("Square", P::Bind("n"))), ("s", P::S("b"))]),
                P::Rec(vec![("k", P::Bind("q")), ("s", P::S("a"))]),
                P::Rec(vec![("k", ptag("Circle", P::N(1))), ("s", P::S("b"))]),
            ],
        },
        Family {
            ty: "Option<Box>",
            values: {
                let mut v = vec![unit("None")];
                v.extend(boxes().into_iter().map(|b| tag("Some", b)));
                v
            },
            patterns: vec![
                punit("None"),
                ptag("Some", P::Wild),
                ptag("Some", P::Rec(vec![("k", ptag("Circle", P::Wild)), ("s", P::S("a"))])),
                ptag("Some", P::Rec(vec![("k", punit("Empty")), ("s", P::Bind("x"))])),
                ptag("Some", P::Rec(vec![("k", P::Bind("c")), ("s", P::S("b"))])),
                ptag("Some", P::Rec(vec![("k", ptag("Circle", P::N(2))), ("s", P::Wild)])),
            ],
        },
        Family {
            ty: "Array<Mode>",
            values: vec![
                V::Arr(vec![]),
                V::Arr(vec![mode("r")]),
                V::Arr(vec![mode("w")]),
                V::Arr(vec![mode("r"), mode("w")]),
                V::Arr(vec![mode("w"), mode("r")]),
                V::Arr(vec![mode("x"), mode("x")]),
            ],
            patterns: vec![
                P::Arr(vec![], None),
                P::Arr(vec![P::S("r")], None),
                P::Arr(vec![P::Bind("a")], None),
                P::Arr(vec![P::Wild, P::S("w")], None),
                P::Arr(vec![P::S("r")], Some("rest")),
                P::Arr(vec![P::Bind("a")], Some("rest")),
                P::Arr(vec![P::Bind("a"), P::Bind("b")], None),
            ],
        },
        Family {
            ty: "Array<Shape>",
            values: vec![
                V::Arr(vec![]),
                V::Arr(vec![unit("Empty")]),
                V::Arr(vec![tag("Circle", V::N(1))]),
                V::Arr(vec![unit("Empty"), tag("Circle", V::N(2))]),
                V::Arr(vec![tag("Circle", V::N(1)), unit("Empty")]),
            ],
            patterns: vec![
                P::Arr(vec![], None),
                P::Arr(vec![punit("Empty")], None),
                P::Arr(vec![P::Bind("a")], None),
                P::Arr(vec![punit("Empty")], Some("rest")),
                P::Arr(vec![P::Bind("a")], Some("rest")),
                P::Arr(vec![ptag("Circle", P::Wild)], None),
                P::Arr(vec![ptag("Circle", P::N(1)), P::Bind("b")], None),
            ],
        },
        Family {
            ty: "Option<Array<Mode>>",
            values: vec![
                unit("None"),
                tag("Some", V::Arr(vec![])),
                tag("Some", V::Arr(vec![mode("r")])),
                tag("Some", V::Arr(vec![mode("w")])),
                tag("Some", V::Arr(vec![mode("r"), mode("w")])),
            ],
            patterns: vec![
                punit("None"),
                ptag("Some", P::Arr(vec![], None)),
                ptag("Some", P::Arr(vec![P::Bind("a")], Some("rest"))),
                ptag("Some", P::Arr(vec![P::S("r")], None)),
                ptag("Some", P::Arr(vec![P::S("r")], Some("rest"))),
                ptag("Some", P::Arr(vec![P::Bind("a"), P::Bind("b")], None)),
                ptag("Some", P::Wild),
                ptag("Some", P::Bind("m")),
            ],
        },
        Family {
            ty: "Pay",
            values: vec![
                unit("Pending"),
                tag("Paid", receipt(1, "a")),
                tag("Paid", receipt(2, "b")),
                tag("Card", receipt(1, "a")),
                tag("Card", receipt(3, "b")),
            ],
            patterns: vec![
                punit("Pending"),
                ptag("Paid", P::Rec(vec![("n", P::NBind("n"))])),
                ptag("Paid", P::Rec(vec![("n", P::NBind("x")), ("s", P::Wild)])),
                ptag("Paid", P::Rec(vec![("s", P::S("b")), ("n", P::NBind("n"))])),
                ptag("Paid", P::Bind("r")),
                ptag("Paid", P::Wild),
                ptag("Card", P::Rec(vec![("n", P::NBind("n"))])),
                ptag("Card", P::Rec(vec![("n", P::NBind("k")), ("s", P::S("a"))])),
                ptag("Card", P::Bind("c")),
            ],
        },
        Family {
            ty: "Option<Receipt>",
            values: vec![unit("None"), tag("Some", receipt(1, "a")), tag("Some", receipt(2, "b"))],
            patterns: vec![
                punit("None"),
                ptag("Some", P::Rec(vec![("n", P::NBind("n"))])),
                ptag("Some", P::Rec(vec![("n", P::NBind("x")), ("s", P::S("b"))])),
                ptag("Some", P::Rec(vec![("s", P::Wild), ("n", P::NBind("y"))])),
                ptag("Some", P::Bind("r")),
                ptag("Some", P::Wild),
            ],
        },
        Family {
            ty: "Array<Array<Mode>>",
            values: vec![
                V::Arr(vec![]),
                V::Arr(vec![V::Arr(vec![])]),
                V::Arr(vec![V::Arr(vec![mode("r")])]),
                V::Arr(vec![V::Arr(vec![]), V::Arr(vec![mode("w")])]),
                V::Arr(vec![V::Arr(vec![mode("r"), mode("w")])]),
            ],
            patterns: vec![
                P::Arr(vec![], None),
                P::Arr(vec![P::Arr(vec![], None)], Some("rest")),
                P::Arr(vec![P::Arr(vec![P::Bind("a")], Some("tail"))], Some("rest")),
                P::Arr(vec![P::Arr(vec![P::S("r")], None)], None),
                P::Arr(vec![P::Bind("x")], None),
                P::Arr(vec![P::Wild, P::Arr(vec![P::S("w")], None)], None),
                P::Arr(vec![P::Bind("x")], Some("rest")),
            ],
        },
    ]
}

/// Families whose values are every value of their type, so an arm none of
/// them reaches can never run.
const COMPLETE: [&str; 1] = ["Option<Mode>"];

/// Whether `p` holds an array pattern under a variant payload or inside
/// another array pattern. Every checker-accepted arm list with one must emit.
fn array_below_top(p: &P, below: bool) -> bool {
    match p {
        P::Arr(els, _) => below || els.iter().any(|e| array_below_top(e, true)),
        P::Tag(_, Some(sub)) => array_below_top(sub, true),
        P::Rec(fs) => fs.iter().any(|(_, f)| array_below_top(f, true)),
        _ => false,
    }
}

const PRELUDE: &str = "module main\n\ntype Mode = \"r\" | \"w\" | \"x\"\ntype Shape = Circle(number) | Square(number) | Empty\ntype Box = { k: Shape, s: string }\ntype Receipt = { n: number, s: string }\ntype Pay = Pending | Paid(Receipt) | Card({ n: number, s: string })\n\n";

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

/// A fixed-seed generator, so a failure reproduces exactly.
struct Lcg(u64);
impl Lcg {
    fn next(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.0 >> 33) % n as u64) as usize
    }
}

fn function_src(name: &str, ty: &str, arms: &[P]) -> String {
    let mut s = format!("pub fn {name}(v: {ty}) -> number {{\n  return match v {{\n");
    for (i, a) in arms.iter().enumerate() {
        let mut names = Vec::new();
        nbinds(a, &mut names);
        if names.is_empty() {
            let _ = writeln!(s, "    {} => {i},", render_p(a));
        } else {
            let _ = writeln!(s, "    {} => {i} + 100 * ({}),", render_p(a), names.join(" + "));
        }
    }
    s.push_str("  }\n}\n\n");
    s
}

/// Parse, resolve and type-check `src`, a prelude and one function. `None`
/// when an error is reported; otherwise the arms E0275 calls unreachable, by
/// index, read off the line each arm's pattern starts on.
fn accepted(src: &str) -> Option<Vec<usize>> {
    let m = glyph_parser::parse(src).ok()?;
    let syms = glyph_resolver::collect_module_symbols(&m).ok()?;
    let prelude = glyph_resolver::build_prelude();
    let (resolved, re) = glyph_resolver::resolve_module(&m, syms, &prelude);
    if !re.is_empty() {
        return None;
    }
    let (_tm, te) = glyph_typechecker::assign_types(&m, &resolved, &prelude);
    if te.iter().any(|e| e.severity() == glyph_typechecker::Severity::Error) {
        return None;
    }
    // `function_src` puts the signature and `return match v {` on the two
    // lines after the prelude, then one arm per line.
    let first_arm_line = PRELUDE.lines().count() + 2;
    Some(
        te.iter()
            .filter(|e| e.code() == "E0275")
            .map(|e| src[..e.span().start as usize].lines().count() - 1 - first_arm_line)
            .collect(),
    )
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

struct Case {
    family: usize,
    arms: Vec<P>,
    /// The source-order arm per value.
    expected: Vec<usize>,
    /// What that arm answers on the value: its index plus 100 times what it
    /// bound.
    answers: Vec<i64>,
}

#[test]
fn every_accepted_match_takes_the_source_order_arm_at_run_time() {
    let fams = families();
    let mut rng = Lcg(890);
    let mut cases: Vec<Case> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut stats: Vec<(usize, usize, usize, usize)> = vec![(0, 0, 0, 0); fams.len()];
    let catch_alls = [P::Else, P::Wild, P::Bind("z")];
    let mut missed: Vec<String> = Vec::new();
    let mut refusals: Vec<String> = Vec::new();
    let mut dead_but_reached: Vec<String> = Vec::new();
    let mut dead_unnamed: Vec<String> = Vec::new();
    let mut warned_total = 0;
    for (fi, fam) in fams.iter().enumerate() {
        for _ in 0..220 {
            let len = 1 + rng.next(4.min(fam.patterns.len()));
            let mut pool: Vec<usize> = (0..fam.patterns.len()).collect();
            let mut arms: Vec<P> = Vec::new();
            for _ in 0..len {
                let k = rng.next(pool.len());
                arms.push(fam.patterns[pool.remove(k)].clone());
            }
            if rng.next(3) != 0 {
                arms.push(catch_alls[rng.next(catch_alls.len())].clone());
            }
            let key = format!("{fi}:{}", arms.iter().map(render_p).collect::<Vec<_>>().join("|"));
            if !seen.insert(key) {
                continue;
            }
            stats[fi].0 += 1;
            let src = format!("{PRELUDE}{}", function_src("f", fam.ty, &arms));
            let Some(warned) = accepted(&src) else {
                continue;
            };
            // E0275 names an arm no value can reach, so no value of the
            // family lands on it. Over a family whose values are every value
            // of its type, an arm no value lands on is named.
            let lands: Vec<Option<usize>> = fam.values.iter().map(|v| arms.iter().position(|a| matches(a, v))).collect();
            for &w in &warned {
                if lands.contains(&Some(w)) {
                    dead_but_reached.push(format!(
                        "match v {{ {} }}: arm {w} is called unreachable",
                        arms.iter().map(render_p).collect::<Vec<_>>().join(", ")
                    ));
                }
            }
            if COMPLETE.contains(&fam.ty) {
                for i in 0..arms.len() {
                    if !lands.contains(&Some(i)) && !warned.contains(&i) {
                        dead_unnamed.push(format!(
                            "match v {{ {} }}: arm {i} takes no value and is not named",
                            arms.iter().map(render_p).collect::<Vec<_>>().join(", ")
                        ));
                    }
                }
            }
            warned_total += warned.len();
            stats[fi].1 += 1;
            if let Err(e) = emit(&src) {
                // A compile-time refusal (E0300) is not a wrong answer at run
                // time; it is counted and left out.
                stats[fi].2 += 1;
                if arms.iter().any(|a| array_below_top(a, false)) {
                    refusals.push(format!(
                        "match v {{ {} }}: {e}",
                        arms.iter().map(render_p).collect::<Vec<_>>().join(", ")
                    ));
                }
                continue;
            }
            let mut expected = Vec::new();
            let mut answers = Vec::new();
            for v in &fam.values {
                match arms.iter().position(|a| matches(a, v)) {
                    Some(arm) => {
                        expected.push(arm);
                        answers.push(answer(arm, &arms[arm], v));
                    }
                    None => missed.push(format!(
                        "match v {{ {} }} misses {}",
                        arms.iter().map(render_p).collect::<Vec<_>>().join(", "),
                        render_v(v)
                    )),
                }
            }
            stats[fi].3 += 1;
            cases.push(Case { family: fi, arms, expected, answers });
        }
    }
    for (fi, (gen, acc, refused, run)) in stats.iter().enumerate() {
        eprintln!(
            "{}: {gen} generated, {acc} accepted by the checker, {refused} refused by the emitter, {run} run",
            fams[fi].ty
        );
        assert!(*run >= 10, "too few runnable cases for {}: {run}", fams[fi].ty);
        let _ = refused;
    }
    assert!(
        refusals.is_empty(),
        "the emitter refused {} arm lists with an array pattern below the top:\n{}",
        refusals.len(),
        refusals.join("\n")
    );
    assert!(
        dead_but_reached.is_empty(),
        "E0275 on {} arms a value reaches:\n{}",
        dead_but_reached.len(),
        dead_but_reached.join("\n")
    );
    assert!(
        dead_unnamed.is_empty(),
        "{} arms no value reaches without E0275:\n{}",
        dead_unnamed.len(),
        dead_unnamed.join("\n")
    );
    eprintln!("{warned_total} arms named by E0275");
    assert!(warned_total >= 50, "only {warned_total} arms named by E0275");
    // G891: the checker accepts no match that leaves a value without an arm.
    assert!(
        missed.is_empty(),
        "{} values no accepted arm takes:\n{}",
        missed.len(),
        missed.join("\n")
    );
    // At least some cases must need a fall-through, or the test proves nothing.
    let falls = cases
        .iter()
        .filter(|c| {
            c.expected
                .iter()
                .any(|&a| matches!(c.arms[a], P::Else | P::Wild | P::Bind(_) | P::NBind(_)))
                && c.arms.iter().any(|a| matches!(a, P::Tag(_, Some(_)) | P::Rec(_) | P::Arr(..)))
        })
        .count();
    assert!(falls >= 50, "only {falls} cases reach a catch-all past a nested pattern");

    if !tool_available("tsx") || !tool_available("tsc") {
        return;
    }

    let mut src = String::from(PRELUDE);
    for (i, c) in cases.iter().enumerate() {
        src.push_str(&function_src(&format!("f{i}"), fams[c.family].ty, &c.arms));
    }
    for (fi, fam) in fams.iter().enumerate() {
        let vals: Vec<String> = fam.values.iter().map(render_v).collect();
        let _ = write!(
            src,
            "pub fn values{fi}() -> Array<{}> {{\n  return [{}]\n}}\n\n",
            fam.ty,
            vals.join(", ")
        );
    }
    let ts = emit(&src).unwrap_or_else(|e| panic!("the assembled module does not emit: {e}"));

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("glyph-match-fallthrough-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let runtime: PathBuf = [env!("CARGO_MANIFEST_DIR"), "..", "..", "runtime"].iter().collect();
    copy_dir(&runtime, &dir.join(".glyph-runtime"));
    std::fs::write(dir.join("main.ts"), &ts).unwrap();
    let mut driver = String::from("import * as m from \"./main\";\nconst out: number[][] = [];\n");
    // A throw is -1; an answer that is not a number (a binding that read
    // `undefined`) is -3.
    driver.push_str("function run(f: (v: any) => number, vs: any[]): number[] {\n  return vs.map((v) => { try { const r = f(v); return Number.isFinite(r) ? r : -3; } catch { return -1; } });\n}\n");
    for (i, c) in cases.iter().enumerate() {
        let _ = writeln!(driver, "out.push(run(m.f{i}, m.values{}()));", c.family);
    }
    driver.push_str("console.log(JSON.stringify(out));\n");
    std::fs::write(dir.join("driver.ts"), driver).unwrap();
    // `glyph check` type-checks the emitted code, so the lowering has to pass
    // `tsc --strict` as well as run.
    std::fs::write(dir.join("tsconfig.json"), TSCONFIG).unwrap();
    let tsc = Command::new("tsc")
        .arg("-p")
        .arg(dir.join("tsconfig.json"))
        .output()
        .expect("run tsc");
    assert!(
        tsc.status.success(),
        "the emitted matches fail tsc --strict:\n{}",
        String::from_utf8_lossy(&tsc.stdout)
    );
    let out = Command::new("tsx").arg(dir.join("driver.ts")).output().expect("run tsx");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        out.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let rows: Vec<Vec<i64>> = parse_rows(stdout.trim());
    assert_eq!(rows.len(), cases.len());
    let mut failures = Vec::new();
    for (c, row) in cases.iter().zip(&rows) {
        for ((v, want), got) in fams[c.family].values.iter().zip(&c.answers).zip(row) {
            if got != want {
                failures.push(format!(
                    "match v {{ {} }} on {}: expected {want}, got {}",
                    c.arms.iter().map(render_p).collect::<Vec<_>>().join(", "),
                    render_v(v),
                    match got {
                        -1 => "a throw".to_string(),
                        -3 => "a value that is not a number (a binding read `undefined`)".to_string(),
                        _ => got.to_string(),
                    }
                ));
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(failures.is_empty(), "{} wrong answers:\n{}", failures.len(), failures.join("\n"));
}

/// `[[0,1],[2]]` into rows, without a JSON dependency.
fn parse_rows(s: &str) -> Vec<Vec<i64>> {
    let s = s.strip_prefix('[').and_then(|s| s.strip_suffix(']')).expect("a JSON array");
    let mut rows = Vec::new();
    for part in s.split("],") {
        let part = part.trim_start_matches('[').trim_end_matches(']');
        if part.is_empty() {
            rows.push(Vec::new());
            continue;
        }
        rows.push(part.split(',').map(|n| n.trim().parse().unwrap()).collect());
    }
    rows
}
