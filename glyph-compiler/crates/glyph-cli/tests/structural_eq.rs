//! `==` on values that refer back to themselves (G815, D42).
//!
//! `__glyph_eq` compared by structure with no end on a cycle, so two
//! self-referencing records overflowed the stack. It now treats a pair that
//! is already being compared on the current path as equal, kept only past a
//! depth of 64, so every acyclic comparison gets the answer it got before.
//! Past that depth it walks with a stack of its own, so a value deeper than
//! the call stack (G378) or a host handle with a long internal chain (G272)
//! compares without overflowing.
//!
//! Rows: the probe rows of record 286 run as Glyph programs, then the guard
//! against the 0.1.239 helper over a generated acyclic corpus, and the cost
//! on a large acyclic pair.

mod support;

use std::path::{Path, PathBuf};
use std::process::Command;

use glyph_cli::test_support::{js_toolchain_available, tool_missing};

fn project(prefix: &str, src: &str) -> support::Scratch {
    let dir = support::Scratch::new(&format!("glyph_eq_{prefix}"));
    std::fs::create_dir_all(dir.join("src")).expect("create project");
    std::fs::write(
        dir.join("package.json"),
        "{\"name\":\"p\",\"private\":true,\"type\":\"module\",\"glyph\":{}}\n",
    )
    .expect("write package.json");
    std::fs::write(dir.join("src/main.glyph"), src).expect("write main.glyph");
    dir
}

/// `glyph run src/main.glyph`: exit code and stdout.
fn run(dir: &Path) -> (Option<i32>, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_glyph"))
        .current_dir(dir)
        .args(["run", "src/main.glyph"])
        .output()
        .expect("run glyph");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.code(), text)
}

const NODE: &str = "type Node = { name: string, next: Nullable<Node>, }\n";

/// A program over two `Node`s built by `setup`, printing `a == b`.
fn nodes(setup: &str) -> String {
    format!(
        "module main\n\nimport std/io\nimport std/nullable\n\n{NODE}\n\
         fn chain(n: int, tail: Node) -> Node {{\n  return match n == 0 {{\n    true => tail,\n    \
         false => {{ name: \"x\", next: chain(n - 1, tail), }},\n  }}\n}}\n\n\
         fn main(argv: Array<string>) -> number {{\n{setup}  \
         io.println(match a == b {{ true => \"true\", false => \"false\", }})\n  return 0\n}}\n"
    )
}

fn node(name: &str, var: &str) -> String {
    format!("  let {var}: Node = {{ name: \"{name}\", next: nullable.none(), }}\n")
}

#[test]
fn cyclic_values_compare_by_structure() {
    if !js_toolchain_available() {
        tool_missing("tsx");
        return;
    }
    let rows: Vec<(&str, String, &str)> = vec![
        (
            "two self-loops of the same shape",
            format!("{}{}  mut a.next = a\n  mut b.next = b\n", node("x", "a"), node("x", "b")),
            "true",
        ),
        (
            "cycles of different lengths, one shape",
            format!(
                "{}{}{}  mut x.next = y\n  mut y.next = x\n  mut c.next = c\n  let a = x\n  let b = c\n",
                node("x", "x"),
                node("x", "y"),
                node("x", "c")
            ),
            "true",
        ),
        (
            "two self-loops with different names",
            format!("{}{}  mut a.next = a\n  mut b.next = b\n", node("x", "a"), node("y", "b")),
            "false",
        ),
        (
            "a cycle that first appears deeper than 64",
            format!(
                "{}{}  mut ta.next = ta\n  mut tb.next = tb\n  let a = chain(100, ta)\n  let b = chain(100, tb)\n",
                node("x", "ta"),
                node("x", "tb")
            ),
            "true",
        ),
        (
            "a cycle reached past a different name",
            format!(
                "{}{}  mut ta.next = ta\n  mut tb.next = tb\n  let a = chain(80, ta)\n  let b: Node = {{ name: \"y\", next: chain(79, tb), }}\n",
                node("x", "ta"),
                node("x", "tb")
            ),
            "false",
        ),
    ];
    for (label, setup, want) in rows {
        let (code, out) = run(&project("node", &nodes(&setup)));
        assert_eq!(code, Some(0), "{label}:\n{out}");
        assert_eq!(out.trim(), want, "{label}");
    }

    // Two cyclic values that differ after the cycle point.
    let diverge = "module main\n\nimport std/io\nimport std/nullable\n\n\
        type Node = { name: string, next: Nullable<Node>, extra: string, }\n\n\
        fn main(argv: Array<string>) -> number {\n\
        \x20 let a: Node = { name: \"x\", next: nullable.none(), extra: \"same\", }\n\
        \x20 let b: Node = { name: \"x\", next: nullable.none(), extra: \"other\", }\n\
        \x20 mut a.next = a\n  mut b.next = b\n\
        \x20 io.println(match a == b { true => \"true\", false => \"false\", })\n  return 0\n}\n";
    let (code, out) = run(&project("diverge", diverge));
    assert_eq!((code, out.trim()), (Some(0), "false"), "{out}");

    // A cycle through an array element.
    let arr = "module main\n\nimport std/io\n\n\
        type Box = { items: Array<Box>, tag: string, }\n\n\
        fn main(argv: Array<string>) -> number {\n\
        \x20 let a: Box = { items: [], tag: \"t\", }\n\
        \x20 let b: Box = { items: [], tag: \"t\", }\n\
        \x20 mut a.items.push(a)\n  mut b.items.push(b)\n\
        \x20 io.println(match a == b { true => \"true\", false => \"false\", })\n  return 0\n}\n";
    let (code, out) = run(&project("arr", arr));
    assert_eq!((code, out.trim()), (Some(0), "true"), "{out}");

    // Two timers are two handles, unequal as before (G272).
    let timers = "module main\n\nimport std/io\nimport std/timers\n\n\
        fn main(argv: Array<string>) -> number {\n\
        \x20 let a = timers.after(1000, fn() {})\n  let b = timers.after(1000, fn() {})\n\
        \x20 io.println(match a == b { true => \"true\", false => \"false\", })\n\
        \x20 timers.cancel(a)\n  timers.cancel(b)\n  return 0\n}\n";
    let (code, out) = run(&project("timers", timers));
    assert_eq!((code, out.trim()), (Some(0), "false"), "{out}");
}

/// `==` on values deeper than the call stack (G378) and on host handles whose
/// internals form a long chain (G272). Below 64 levels the comparison walks
/// with a stack of its own, so neither overflows.
#[test]
fn deep_values_and_long_handle_chains_compare_without_overflow() {
    if !js_toolchain_available() {
        tool_missing("tsx");
        return;
    }
    // G378: two equal trees one level per call, then the same pair with the
    // deepest leaf changed.
    let tree = "module main\n\nimport std/io\n\n\
        type Tree = { n: int, kids: Array<Tree>, }\n\n\
        fn build(d: int, leaf: int) -> Tree {\n\
        \x20 return match d <= 0 {\n    true => { n: leaf, kids: [], },\n    false => { n: d, kids: [build(d - 1, leaf)], },\n  }\n}\n\n\
        fn main(argv: Array<string>) -> number {\n\
        \x20 let same = build(3000, 0) == build(3000, 0)\n\
        \x20 let differ = build(3000, 0) == build(3000, 1)\n\
        \x20 io.println(\"${same} ${differ}\")\n  return 0\n}\n";
    let (code, out) = run(&project("deep", tree));
    assert_eq!((code, out.trim()), (Some(0), "true false"), "{out}");

    // G272: two timers created first, then 20,000 more for the same delay.
    // Node links them in one list, so a structural walk from either handle
    // runs the length of it before it finds a difference.
    let timers = "module main\n\nimport std/array\nimport std/io\nimport std/timers\n\n\
        fn main(argv: Array<string>) -> number {\n\
        \x20 let a = timers.after(1000, fn() {})\n  let b = timers.after(1000, fn() {})\n\
        \x20 let hs = array.map(array.range(20000), fn(i: number) -> timers.Timer { return timers.after(1000, fn() {}) })\n\
        \x20 io.println(match a == b { true => \"true\", false => \"false\", })\n\
        \x20 for h in hs {\n    timers.cancel(h)\n  }\n\
        \x20 timers.cancel(a)\n  timers.cancel(b)\n  return 0\n}\n";
    let (code, out) = run(&project("handles", timers));
    assert_eq!((code, out.trim()), (Some(0), "false"), "{out}");
}

/// Past the guard's 64 levels the comparison runs on its own stack. Over
/// 3,000 generated acyclic pairs with chains 100 to 900 levels deep, holes,
/// function-valued fields and shared parts included, it gives 0.1.239's
/// answer on every one.
#[test]
fn the_deep_walk_changes_no_acyclic_answer() {
    let body = r#"
// mulberry32: a float LCG loses its low bits to rounding, so `% n` of one
// settles on a single value.
let seed = 378;
function rnd(n: number): number {
  seed = (seed + 0x6d2b79f5) | 0;
  let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return (((t ^ (t >>> 14)) >>> 0) % n);
}
function leaf(depth: number, shared: unknown[]): unknown {
  const k = rnd(depth > 4 ? 5 : 9);
  if (k === 0) return rnd(3);
  if (k === 1) return ["a", "b"][rnd(2)];
  if (k === 2) return null;
  if (k === 3 && shared.length > 0) return shared[rnd(shared.length)];
  if (k === 4) return undefined;
  if (k === 5) {
    const xs: unknown[] = [];
    for (let i = rnd(3); i > 0; i--) xs.push(leaf(depth + 1, shared));
    if (rnd(5) === 0) xs.length += 1;
    shared.push(xs);
    return xs;
  }
  const o: Record<string, unknown> = {};
  for (let i = rnd(3); i > 0; i--) o["f" + rnd(4)] = leaf(depth + 1, shared);
  if (rnd(4) === 0) o.m = () => rnd(2);
  shared.push(o);
  return o;
}
function chain(shared: unknown[]): unknown {
  let v: unknown = leaf(0, shared);
  for (let i = 100 + rnd(800); i > 0; i--) {
    v = rnd(3) === 0 ? [v, leaf(3, shared)] : { tag: "Some", value: v, side: leaf(3, shared) };
  }
  return v;
}
function clone(v: unknown): unknown {
  if (Array.isArray(v)) {
    const out: unknown[] = new Array(v.length);
    v.forEach((x, i) => { out[i] = clone(x); });
    return out;
  }
  if (v !== null && typeof v === "object") {
    const o: Record<string, unknown> = {};
    for (const [k, x] of Object.entries(v)) o[k] = typeof x === "function" ? x : clone(x);
    return o;
  }
  return v;
}
function perturb(v: unknown): unknown {
  // A copy with one change on the way down, at a random depth.
  let stop = rnd(900);
  function go(x: unknown): unknown {
    if (stop-- === 0) return "changed";
    if (Array.isArray(x)) return x.map((e, i) => (i === 0 ? go(e) : clone(e)));
    if (x !== null && typeof x === "object") {
      const o: Record<string, unknown> = {};
      let first = true;
      for (const [k, y] of Object.entries(x)) {
        o[k] = typeof y === "function" ? y : first ? go(y) : clone(y);
        if (typeof y !== "function") first = false;
      }
      return o;
    }
    return x;
  }
  return go(v);
}
let differ = 0, equal = 0, total = 0;
for (let i = 0; i < 3000; i++) {
  const shared: unknown[] = [];
  const a = chain(shared);
  const r = rnd(4);
  const b = r === 0 ? clone(a) : r === 1 ? perturb(a) : r === 2 ? chain(shared) : a;
  total++;
  const o = oldEq(a, b), n = newEq(a, b);
  if (o !== n) differ++;
  if (n) equal++;
}
console.log(`${total} ${differ} ${equal}`);
"#;
    let Some(out) = harness("deepdiff", body) else { return };
    let nums: Vec<usize> = out.split_whitespace().map(|n| n.parse().unwrap()).collect();
    let [total, differ, equal] = nums[..] else { panic!("{out}") };
    eprintln!("{total} pairs, {differ} differ, {equal} equal");
    assert_eq!(total, 3000);
    assert_eq!(differ, 0, "{differ} acyclic pairs answered differently");
    assert!(equal > 300 && equal < total, "the corpus has both answers: {equal} equal");
}

/// The runtime's own `glyph-bootstrap.ts`, which installs `__glyph_eq`.
fn bootstrap() -> PathBuf {
    [env!("CARGO_MANIFEST_DIR"), "..", "..", "runtime", "glyph-bootstrap.ts"]
        .iter()
        .collect::<PathBuf>()
        .canonicalize()
        .expect("the runtime bootstrap exists")
}

/// `__glyph_eq` exactly as 0.1.239 shipped it, the reference the guard is
/// held to on acyclic values.
const OLD_EQ: &str = r#"
function oldEq(a: unknown, b: unknown): boolean {
  if (a === b) return true;
  if (typeof a !== "object" || typeof b !== "object" || a === null || b === null) {
    return false;
  }
  if (Array.isArray(a) || Array.isArray(b)) {
    if (!Array.isArray(a) || !Array.isArray(b) || a.length !== b.length) return false;
    return a.every((x, i) => oldEq(x, b[i]));
  }
  const ao = a as Record<string, unknown>;
  const bo = b as Record<string, unknown>;
  const ak = Object.keys(ao).filter((k) => typeof ao[k] !== "function");
  const bk = Object.keys(bo).filter((k) => typeof bo[k] !== "function");
  if (ak.length !== bk.length) return false;
  return ak.every((k) => Object.prototype.hasOwnProperty.call(bo, k) && oldEq(ao[k], bo[k]));
}
"#;

/// Run a TypeScript harness that imports the bootstrap, and return stdout.
fn harness(name: &str, body: &str) -> Option<String> {
    if !js_toolchain_available() {
        tool_missing("tsx");
        return None;
    }
    let dir = project(name, "module main\n");
    let file = dir.join("harness.ts");
    std::fs::write(
        &file,
        format!(
            "import {:?};\n{OLD_EQ}\nconst newEq = (globalThis as any).__glyph_eq as (a: unknown, b: unknown) => boolean;\n{body}\n",
            bootstrap().to_string_lossy()
        ),
    )
    .unwrap();
    let out = Command::new("tsx").arg(&file).output().expect("run tsx");
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// 12,000 generated acyclic pairs, shared parts and chains deeper than the
/// guard's 64 included: the new helper and 0.1.239's give the same answer on
/// every one.
#[test]
fn the_guard_changes_no_acyclic_answer() {
    let body = r#"
let seed = 239;
function rnd(n: number): number {
  seed = (seed * 1103515245 + 12345) % 2147483648;
  return seed % n;
}
function value(depth: number, shared: unknown[]): unknown {
  const k = rnd(depth > 6 ? 4 : 9);
  if (k === 0) return rnd(3);
  if (k === 1) return ["a", "b", "c"][rnd(3)];
  if (k === 2) return rnd(2) === 0;
  if (k === 3) return null;
  if (k === 4 && shared.length > 0) return shared[rnd(shared.length)];
  if (k === 5) {
    const xs: unknown[] = [];
    for (let i = rnd(4); i > 0; i--) xs.push(value(depth + 1, shared));
    shared.push(xs);
    return xs;
  }
  if (k === 6) {
    // A chain deeper than the guard.
    let v: unknown = rnd(2);
    for (let i = 60 + rnd(30); i > 0; i--) v = { tag: "Some", value: v };
    return v;
  }
  const o: Record<string, unknown> = {};
  for (let i = rnd(4); i > 0; i--) o["f" + rnd(5)] = value(depth + 1, shared);
  if (rnd(4) === 0) o.m = () => 1;
  shared.push(o);
  return o;
}
function clone(v: unknown): unknown {
  if (Array.isArray(v)) return v.map(clone);
  if (v !== null && typeof v === "object") {
    const o: Record<string, unknown> = {};
    for (const [k, x] of Object.entries(v)) o[k] = typeof x === "function" ? x : clone(x);
    return o;
  }
  return v;
}
let differ = 0, equal = 0, total = 0;
for (let i = 0; i < 12000; i++) {
  const shared: unknown[] = [];
  const a = value(0, shared);
  const r = rnd(3);
  const b = r === 0 ? clone(a) : r === 1 ? value(0, shared) : a;
  total++;
  const o = oldEq(a, b), n = newEq(a, b);
  if (o !== n) differ++;
  if (n) equal++;
}
console.log(`${total} ${differ} ${equal}`);
"#;
    let Some(out) = harness("diff", body) else { return };
    let nums: Vec<usize> = out.split_whitespace().map(|n| n.parse().unwrap()).collect();
    let [total, differ, equal] = nums[..] else { panic!("{out}") };
    eprintln!("{total} pairs, {differ} differ, {equal} equal");
    assert_eq!(total, 12000);
    assert_eq!(differ, 0, "{differ} acyclic pairs answered differently");
    assert!(equal > 1000 && equal < total, "the corpus has both answers: {equal} equal");
}

/// The program both cost tests run: a 10,000-element array of records and a
/// record holding it. It checks both helpers give the same answers, then times
/// 40 rounds of five calls each. The order alternates every round (ABBA), so
/// an order effect such as GC pressure from the previous batch lands on both
/// helpers. It prints the best batch and the median of the best five batches
/// for each helper.
const COST_BODY: &str = r#"
function make(): unknown {
  const xs: unknown[] = [];
  for (let i = 0; i < 10000; i++) xs.push({ id: i, name: "n" + i, tags: [i % 3, i % 5], ok: i % 2 === 0 });
  return { rows: xs, total: 10000 };
}
const a = make(), b = make();
if (oldEq(a, b) !== true || newEq(a, b) !== true) throw new Error("not equal");
(b as any).rows[9999].tags[1] = 7;
if (oldEq(a, b) !== false || newEq(a, b) !== false) throw new Error("not unequal");
(b as any).rows[9999].tags[1] = 9999 % 5;
function time(f: (a: unknown, b: unknown) => boolean): number {
  const t = process.hrtime.bigint();
  for (let i = 0; i < 5; i++) f(a, b);
  return Number(process.hrtime.bigint() - t);
}
const olds: number[] = [], news: number[] = [];
for (let r = 0; r < 40; r++) {
  if (r % 4 === 0 || r % 4 === 3) { olds.push(time(oldEq)); news.push(time(newEq)); }
  else { news.push(time(newEq)); olds.push(time(oldEq)); }
}
function stats(xs: number[]): string {
  const s = [...xs].sort((x, y) => x - y);
  return `${s[0]} ${s[2]}`;
}
console.log(`${stats(olds)} ${stats(news)}`);
"#;

/// Runs the cost program and returns (0.1.239 best, 0.1.239 median of best
/// five, now best, now median of best five), in nanoseconds.
fn cost_ratios(tag: &str) -> Option<[f64; 4]> {
    let out = harness(tag, COST_BODY)?;
    let nums: Vec<f64> = out.split_whitespace().map(|n| n.parse().unwrap()).collect();
    let [old_min, old_med, new_min, new_med] = nums[..] else { panic!("{out}") };
    eprintln!(
        "0.1.239 best {old_min} ns, median of best five {old_med} ns; now best {new_min} ns, median of best five {new_med} ns; ratio {:.3}x best, {:.3}x median (node {})",
        new_min / old_min,
        new_med / old_med,
        node_version(),
    );
    Some([old_min, old_med, new_min, new_med])
}

fn node_version() -> String {
    std::process::Command::new("node")
        .arg("--version")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|_| "unknown".into())
}

/// On CI: the same answers as 0.1.239's helper, and no gross slowdown. A shared
/// runner does not reproduce a 10% wall-clock ratio (G842), so this guard is
/// 1.5x on the median of the best five batches, which still catches a change in
/// complexity or allocation. The ratio is always printed.
#[test]
fn a_large_acyclic_pair_costs_what_it_did() {
    let Some([_, old_med, _, new_med]) = cost_ratios("cost") else { return };
    assert!(
        new_med <= old_med * 1.5,
        "0.1.239 {old_med} ns, now {new_med} ns ({:.2}x)",
        new_med / old_med
    );
}

/// The release ceremony runs this on the release machine:
/// `cargo test -p glyph-cli --test structural_eq -- --ignored`. It holds the
/// helper to no more than 10% over 0.1.239's cost, on the median of the best
/// five batches. A failure stops the release.
#[test]
#[ignore = "release-machine performance check; the ceremony runs it with --ignored"]
fn a_large_acyclic_pair_costs_within_ten_percent_on_the_release_machine() {
    let Some([_, old_med, _, new_med]) = cost_ratios("cost-local") else { return };
    assert!(
        new_med <= old_med * 1.10,
        "0.1.239 {old_med} ns, now {new_med} ns ({:.2}x)",
        new_med / old_med
    );
}
