//! G576 (record 210, Option B): an emitted index read accepts exactly the
//! keys `tsc` accepts in the direct read `c[k]`, and has `c[k]`'s type.
//!
//! The read used to be emitted as `__glyph_index(c, k)`, declared
//! `<C, K extends keyof C>(c: C, k: K): C[K]`. `keyof Record<string, V>` is
//! `string`, and `keyof E[]` and `keyof Record<number, V>` hold no numeric
//! strings, so `rs[1]`, `v["0"]` and `rn["1"]` were TS2345 under full `check`
//! while `tsc` accepts each as a direct read, and the same write, which is
//! emitted bare, passed. The read is now `c[__glyph_key(c, k)]`.
//!
//! The gate: a container by key table goes through the real pipeline
//! (parse, resolve, typecheck, emit) and the emitted read of every cell is
//! taken out of the emitted module. Each cell is then compiled by `tsc
//! --strict` twice, once as that emitted read and once as the direct `c[k]`,
//! against the shipped `glyph-prelude.d.ts`, and the two must agree on the
//! verdict (the same `tsc` error codes, or none) and on the declared type.
//! Overloads were the other candidate record 210 named; an implicit index
//! signature overload accepts `"exec"` on a `Record<Mode, V>` and a
//! `${number}` one accepts `"01"` on an array, both of which the direct read
//! refuses, so the table rules them out.
//!
//! Glyph's own checker refuses some of these cells (D79, E0204). They are
//! emitted anyway, because the property under test is the emitted read, and
//! a key Glyph judges must still get `tsc`'s verdict there.

use glyph_cli::test_support::tsc_available;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The containers, each named by a plain parameter (emitted
/// `c[__glyph_key(c, k)]`) and reached through a field (emitted with the
/// container held, `(__glyph$held = box.c)[...]`).
const CONTAINERS: &[(&str, &str)] = &[
    ("v", "Array<string>"),
    ("rs", "Record<string, number>"),
    ("rn", "Record<number, number>"),
    ("rm", "Record<Mode, number>"),
    ("row", "Row"),
    ("t", "Pair"),
    ("ra", "Names"),
];

/// A tuple and a `ReadonlyArray` come in through `extern_ts` (record 216):
/// `t[0]` is a `number` and `t[1]` a `string` only if the key keeps its
/// literal type through the check, which is what a React hook pair
/// (`useState(0)[0]`) depends on, and `t[2]` is TS2493 both ways.
///
/// Every key record 210 lists, the numeric-name table from D79, the key
/// that must stay refused (`"exec"` on a `Record<Mode, V>`), and keys held
/// in names of type `Mode`, `string` and `number`. Written the same in
/// Glyph and TypeScript.
const KEYS: &[&str] = &[
    "0",
    "1",
    "2",
    "1.5",
    "-1",
    "\"0\"",
    "\"1\"",
    "\"-1\"",
    "\"1.5\"",
    "\"Infinity\"",
    "\"NaN\"",
    "\"-Infinity\"",
    "\"1e+21\"",
    "\"01\"",
    "\"1e3\"",
    "\"1.0\"",
    "\"+1\"",
    "\"-0\"",
    "\"1.\"",
    "\"1e21\"",
    "\"a\"",
    "\"length\"",
    "\"read\"",
    "\"write\"",
    "\"exec\"",
    "\"name\"",
    "\"age\"",
    "true",
    "k",
    "s",
    "n",
];

struct Cell {
    container: String,
    key: &'static str,
}

fn cells() -> Vec<Cell> {
    let mut out = Vec::new();
    for (c, _) in CONTAINERS {
        for path in [c.to_string(), format!("bx.{c}")] {
            for key in KEYS {
                out.push(Cell {
                    container: path.clone(),
                    key,
                });
            }
        }
    }
    out
}

fn glyph_source(cells: &[Cell]) -> String {
    let fields: Vec<String> = CONTAINERS
        .iter()
        .map(|(c, t)| format!("{c}: {t}"))
        .collect();
    let params: Vec<String> = CONTAINERS
        .iter()
        .map(|(c, t)| format!("{c}: {t}"))
        .collect();
    let mut src = format!(
        "module t\n\ntype Mode = \"read\" | \"write\"\n\ntype Row = {{ name: string, age: number }}\n\n\
         type Pair = extern_ts(\"[number, string]\")\n\n\
         type Names = extern_ts(\"ReadonlyArray<string>\")\n\n\
         type Box = {{ {} }}\n\n\
         pub fn cells({}, bx: Box, k: Mode, s: string, n: number) -> number {{\n",
        fields.join(", "),
        params.join(", ")
    );
    for (i, c) in cells.iter().enumerate() {
        src.push_str(&format!("  let c{i} = {}[{}]\n", c.container, c.key));
    }
    src.push_str("  return 0\n}\n");
    src
}

/// Parse, resolve, typecheck and emit, the pipeline `glyph build` runs,
/// keeping the checker's errors out of the way: the emitted read is the
/// thing under test.
fn emit(src: &str) -> String {
    let m = glyph_parser::parse(src).expect("table program parses");
    let syms = glyph_resolver::collect_module_symbols(&m).expect("collect symbols");
    let prelude = glyph_resolver::build_prelude();
    let (resolved, _re) = glyph_resolver::resolve_module(&m, syms, &prelude);
    let (tm, _te) = glyph_typechecker::assign_types(&m, &resolved, &prelude);
    glyph_emit::emit_module(
        &m,
        &resolved,
        &tm,
        &prelude,
        glyph_emit::EmitContext::single(),
    )
    .expect("table program emits")
}

/// The emitted right-hand side of `let cN = ...;`, by cell.
fn emitted_reads(ts: &str, n: usize) -> Vec<String> {
    let mut by_cell: BTreeMap<usize, String> = BTreeMap::new();
    for line in ts.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("let c") else {
            continue;
        };
        let Some((idx, rhs)) = rest.split_once(" = ") else {
            continue;
        };
        let Ok(idx) = idx.parse::<usize>() else {
            continue;
        };
        let rhs = rhs.strip_suffix(';').unwrap_or(rhs);
        by_cell.insert(idx, rhs.to_string());
    }
    assert_eq!(by_cell.len(), n, "every cell's read was emitted:\n{ts}");
    by_cell.into_values().collect()
}

const HEADER: &str = "type Mode = \"read\" | \"write\";\n\
                      type Row = { name: string; age: number };\n\
                      declare const v: Array<string>;\n\
                      declare const rs: Record<string, number>;\n\
                      declare const rn: Record<number, number>;\n\
                      declare const rm: Record<Mode, number>;\n\
                      type Pair = [number, string];\n\
                      type Names = ReadonlyArray<string>;\n\
                      declare const row: Row;\n\
                      declare const t: Pair;\n\
                      declare const ra: Names;\n\
                      declare const bx: { v: Array<string>; rs: Record<string, number>; \
                      rn: Record<number, number>; rm: Record<Mode, number>; row: Row; \
                      t: Pair; ra: Names };\n\
                      declare const k: Mode;\n\
                      declare const s: string;\n\
                      declare const n: number;\n";

/// One cell per line, after the header, so a `tsc` error's line names its
/// cell.
fn harness(reads: &[String]) -> String {
    let mut ts = String::from(HEADER);
    for (i, r) in reads.iter().enumerate() {
        ts.push_str(&format!("export const c{i} = {r};\n"));
    }
    ts
}

struct Verdicts {
    /// The `tsc` error codes at each cell, sorted.
    errors: Vec<Vec<String>>,
    /// The declared type of each cell, from the emitted declarations.
    types: Vec<String>,
}

fn tsc_verdicts(dir: &Path, name: &str, ts: &str, n: usize) -> Verdicts {
    let file = dir.join(format!("{name}.ts"));
    std::fs::write(&file, ts).expect("write harness");
    let out_dir = dir.join(format!("out-{name}"));
    // The generated project's options (`runtime.rs`), with declarations
    // emitted so each cell's type can be read back.
    let config = dir.join(format!("tsconfig-{name}.json"));
    std::fs::write(
        &config,
        format!(
            "{{\n  \"compilerOptions\": {{\n    \"strict\": true,\n    \"target\": \"es2022\",\n    \
             \"lib\": [\"es2022\", \"dom\"],\n    \"module\": \"esnext\",\n    \
             \"moduleResolution\": \"bundler\",\n    \"skipLibCheck\": true,\n    \"types\": [],\n    \
             \"declaration\": true,\n    \"emitDeclarationOnly\": true,\n    \"rootDir\": \".\",\n    \
             \"outDir\": \"out-{name}\"\n  }},\n  \"files\": [\"glyph-prelude.d.ts\", \"{name}.ts\"]\n}}\n"
        ),
    )
    .expect("write tsconfig");
    let out = Command::new("tsc")
        .arg("-p")
        .arg(&config)
        .output()
        .expect("run tsc");
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let header_lines = HEADER.lines().count();
    let mut errors = vec![Vec::new(); n];
    let prefix = format!("{name}.ts(");
    for line in text.lines() {
        let Some(at) = line.find(&prefix) else {
            assert!(
                line.starts_with(' ') || line.is_empty(),
                "a `tsc` error outside the harness:\n{text}"
            );
            continue;
        };
        let rest = &line[at + prefix.len()..];
        let ln: usize = rest.split(',').next().unwrap().parse().unwrap();
        assert!(ln > header_lines, "a `tsc` error in the header:\n{text}");
        let code = rest
            .split("error ")
            .nth(1)
            .and_then(|r| r.split(':').next())
            .unwrap()
            .to_string();
        errors[ln - header_lines - 1].push(code);
    }
    for e in &mut errors {
        e.sort();
    }
    let dts = std::fs::read_to_string(out_dir.join(format!("{name}.d.ts")))
        .unwrap_or_else(|e| panic!("declarations for {name}: {e}\n{text}"));
    // A declaration may span lines (an object type), so each runs to the
    // next one rather than to the end of its line.
    let mut types = vec![String::new(); n];
    for decl in dts.split("export declare const c").skip(1) {
        let (idx, ty) = decl.split_once(": ").unwrap();
        let ty = ty.split("\nexport ").next().unwrap();
        types[idx.parse::<usize>().unwrap()] = ty.trim().trim_end_matches(';').to_string();
    }
    Verdicts { errors, types }
}

fn scratch_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("glyph_index_read_table_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("std")).expect("mkdir");
    let runtime: PathBuf = [env!("CARGO_MANIFEST_DIR"), "..", "..", "runtime"]
        .iter()
        .collect();
    std::fs::copy(
        runtime.join("glyph-prelude.d.ts"),
        dir.join("glyph-prelude.d.ts"),
    )
    .expect("copy prelude");
    std::fs::copy(
        runtime.join("std").join("result.ts"),
        dir.join("std").join("result.ts"),
    )
    .expect("copy std/result");
    dir
}

#[test]
fn the_emitted_read_gets_the_direct_reads_verdict_and_type() {
    if !tsc_available() {
        eprintln!("skipping: tsc is not on the PATH");
        return;
    }
    let table = cells();
    let n = table.len();
    let emitted = emitted_reads(&emit(&glyph_source(&table)), n);
    for (cell, read) in table.iter().zip(&emitted) {
        assert!(
            read.contains("__glyph_key("),
            "`{}[{}]` is emitted through the key check: {read}",
            cell.container,
            cell.key
        );
    }
    let direct: Vec<String> = table
        .iter()
        .map(|c| format!("{}[{}]", c.container, c.key))
        .collect();

    let dir = scratch_dir();
    let through = tsc_verdicts(&dir, "emitted", &harness(&emitted), n);
    let bare = tsc_verdicts(&dir, "direct", &harness(&direct), n);

    let mut differ = Vec::new();
    for i in 0..n {
        if through.errors[i] != bare.errors[i] || through.types[i] != bare.types[i] {
            differ.push(format!(
                "{}: direct {:?} `{}`, emitted {:?} `{}` ({})",
                direct[i],
                bare.errors[i],
                bare.types[i],
                through.errors[i],
                through.types[i],
                emitted[i]
            ));
        }
    }
    assert!(
        differ.is_empty(),
        "the emitted read and the direct read disagree:\n{}",
        differ.join("\n")
    );

    // The table decides something: the reads G576 was filed for are
    // accepted, and the key `Record<Mode, V>` does not hold stays refused.
    let verdict = |container: &str, key: &str| {
        let i = direct
            .iter()
            .position(|d| *d == format!("{container}[{key}]"))
            .unwrap();
        (through.errors[i].clone(), through.types[i].clone())
    };
    for c in ["", "bx."] {
        assert_eq!(
            verdict(&format!("{c}rs"), "1"),
            (vec![], "number".to_string())
        );
        assert_eq!(
            verdict(&format!("{c}v"), "\"0\""),
            (vec![], "string".to_string())
        );
        assert_eq!(
            verdict(&format!("{c}rn"), "\"1\""),
            (vec![], "number".to_string())
        );
        assert_eq!(
            verdict(&format!("{c}rm"), "\"read\""),
            (vec![], "number".to_string())
        );
        assert_eq!(
            verdict(&format!("{c}rm"), "k"),
            (vec![], "number".to_string())
        );
        assert_eq!(
            verdict(&format!("{c}row"), "\"age\""),
            (vec![], "number".to_string())
        );
        assert_eq!(
            verdict(&format!("{c}rm"), "\"exec\"").0,
            vec!["TS7053".to_string()]
        );
        assert_eq!(
            verdict(&format!("{c}v"), "\"01\"").0,
            vec!["TS7015".to_string()]
        );
        assert_eq!(
            verdict(&format!("{c}v"), "true").0,
            vec!["TS2538".to_string()]
        );
        assert_eq!(
            verdict(&format!("{c}t"), "0"),
            (vec![], "number".to_string())
        );
        assert_eq!(
            verdict(&format!("{c}t"), "1"),
            (vec![], "string".to_string())
        );
        assert_eq!(verdict(&format!("{c}t"), "2").0, vec!["TS2493".to_string()]);
        assert_eq!(
            verdict(&format!("{c}ra"), "0"),
            (vec![], "string".to_string())
        );
        assert_eq!(
            verdict(&format!("{c}ra"), "\"0\""),
            (vec![], "string".to_string())
        );
    }
    let refused = through.errors.iter().filter(|e| !e.is_empty()).count();
    assert!(refused > 20 && refused < n - 20, "{refused} of {n} refused");
    let _ = std::fs::remove_dir_all(&dir);
}

const ORDER: &str = "module main\n\
\n\
fn rows() -> Array<Array<number>> {\n\
\x20 print(\"container\")\n\
\x20 return [[1, 2], [3]]\n\
}\n\
\n\
fn key() -> number {\n\
\x20 print(\"key\")\n\
\x20 return 1\n\
}\n\
\n\
pub fn main() -> void {\n\
\x20 let x = rows()[key()][0]\n\
\x20 print(number.to_string(x))\n\
\x20 let y = rows()[rows()[0][0]][0]\n\
\x20 print(number.to_string(y))\n\
\x20 let xs = [10, 20, 30]\n\
\x20 print(number.to_string(xs[xs.length - 1]))\n\
\x20 print(number.to_string(xs[3]))\n\
}\n";

/// Record 210's conditions 2 and 3, run: a container that is not a plain
/// name is evaluated once and before its key, a read nested in the key does
/// not disturb the outer one, and an index past the end of an array still
/// throws the G30 `RangeError`.
#[test]
fn a_read_evaluates_its_container_once_and_keeps_the_bounds_check() {
    if !glyph_cli::test_support::js_toolchain_available() {
        return;
    }
    let root = std::env::temp_dir().join(format!("glyph_index_read_order_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src")).expect("mkdir");
    std::fs::write(
        root.join("package.json"),
        "{ \"name\": \"order\", \"version\": \"0.0.0\", \"glyph\": {} }\n",
    )
    .expect("write package.json");
    std::fs::write(root.join("src").join("main.glyph"), ORDER).expect("write module");
    let out = Command::new(env!("CARGO_BIN_EXE_glyph"))
        .args(["run", "."])
        .current_dir(&root)
        .output()
        .expect("run glyph run");
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(
        !out.status.success(),
        "the last read is out of range:\n{stdout}{stderr}"
    );
    assert_eq!(
        stdout, "container\nkey\n3\ncontainer\ncontainer\n3\n30\n",
        "stderr:\n{stderr}"
    );
    assert!(
        stderr.contains("RangeError: index 3 is out of range for an array of length 3"),
        "{stderr}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

const HELD2: &str = "module main\n\
\n\
import std/io\n\
import std/json\n\
\n\
type Box = {\n\
\x20 xs: Array<number>,\n\
}\n\
\n\
fn main(argv: Array<string>) -> number {\n\
\x20 let __glyph_held: unknown = 7\n\
\x20 let b: Box = { xs: [1, 2], }\n\
\x20 let a = b.xs[1]\n\
\x20 let s = json.stringify(__glyph_held)\n\
\x20 io.println(\"${a} ${s}\")\n\
\x20 return 0\n\
}\n";

/// Record 217's `held2`: the holder a held read writes is a name Glyph
/// cannot spell (`$` is E0002). With the holder named `__glyph_held` the
/// emitted read wrote into the user's own local and this printed `2 [1,2]`
/// with both checks green. Since D95 (G643) a user cannot bind a name that
/// begins with `__` at all, so the program is E0110 at the user's local and
/// never reaches the emitter.
#[test]
fn a_user_cannot_bind_the_name_the_held_read_once_used() {
    if !glyph_cli::test_support::js_toolchain_available() {
        return;
    }
    let root = std::env::temp_dir().join(format!("glyph_index_read_held2_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src")).expect("mkdir");
    std::fs::write(
        root.join("package.json"),
        "{ \"name\": \"held2\", \"version\": \"0.0.0\", \"glyph\": {} }\n",
    )
    .expect("write package.json");
    std::fs::write(root.join("src").join("main.glyph"), HELD2).expect("write module");
    let out = Command::new(env!("CARGO_BIN_EXE_glyph"))
        .args(["run", "."])
        .current_dir(&root)
        .output()
        .expect("run glyph run");
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(!out.status.success(), "{stdout}{stderr}");
    assert!(
        stderr.contains("[E0110]")
            && stderr.contains("`__glyph_held`: names beginning with `__` are the compiler's own"),
        "{stderr}"
    );
    assert_eq!(stdout, "", "stderr:\n{stderr}");
    let _ = std::fs::remove_dir_all(&root);
}
