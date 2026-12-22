//! End-to-end tests for `glyph gen dts` against an installed package.
//!
//! Each test stages a project with a fake package under `node_modules`, runs
//! the real `glyph` binary from the project root (package resolution reads
//! `node_modules` from the current directory, so this is the one place a
//! subprocess is needed), and then checks the generated module the way a user
//! would, with `glyph check --no-tsc` and, where `tsc` is available, a full
//! build.
//!
//! `gen dts` shells out to `node` and the `typescript` package. Where either is
//! absent or is the 7.x native port the helper cannot load, the command reports
//! that cleanly and the test is skipped, the same contract the unit tests in
//! `gen.rs` hold.

use glyph_cli::test_support::{tool_missing, tsc_available};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

fn unique_tmp(prefix: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "glyph_gen_dts_test_{prefix}_{}_{}",
        std::process::id(),
        n
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn write_file(dir: &Path, relpath: &str, text: &str) {
    let p = dir.join(relpath);
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).expect("mkdir parent");
    }
    std::fs::write(&p, text).expect("write file");
}

/// A project root with a fake installed package `marky` whose declarations are
/// `dts`. The `glyph` key marks the resolution root, as `glyph init` writes it.
fn project_with_package(prefix: &str, dts: &str) -> PathBuf {
    let root = unique_tmp(prefix);
    write_file(&root, "package.json", r#"{ "name": "proj", "version": "0.0.0", "glyph": {} }"#);
    write_file(
        &root,
        "node_modules/marky/package.json",
        r#"{ "name": "marky", "version": "1.0.0", "types": "index.d.ts", "main": "index.js" }"#,
    );
    write_file(&root, "node_modules/marky/index.d.ts", dts);
    write_file(
        &root,
        "node_modules/marky/index.js",
        "export class Lexer { lex(s) { return s.split(\" \"); } }\n",
    );
    root
}

/// The outcome of `glyph gen dts marky --out src/types` run at `root`.
enum Gen {
    /// The command succeeded; the notes it printed, in order.
    Ok { notes: Vec<String>, summary: String },
    /// `node` or a usable `typescript` is not available here.
    ToolchainMissing,
}

fn gen_dts(root: &Path) -> Gen {
    let out = Command::new(env!("CARGO_BIN_EXE_glyph"))
        .args(["gen", "dts", "marky", "--out", "src/types"])
        .current_dir(root)
        .output()
        .expect("run glyph gen dts");
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    if !out.status.success() {
        if stderr.contains("`node` not found")
            || stderr.contains("`typescript` package is not resolvable")
            || stderr.contains("compiler API could not be loaded")
        {
            tool_missing("node + typescript");
            return Gen::ToolchainMissing;
        }
        panic!("glyph gen dts failed:\n{stderr}");
    }
    let notes = stderr
        .lines()
        .filter_map(|l| l.strip_prefix("glyph gen: note: "))
        .map(String::from)
        .collect();
    let summary = stderr
        .lines()
        .find(|l| l.contains("type(s) written"))
        .unwrap_or("")
        .to_string();
    Gen::Ok { notes, summary }
}

/// G208. `gen dts` used to drop every member of an interface that was not a
/// property, with no note: `Client` below materialized as `{ url: string }`
/// and the run reported `1 type(s) written` and nothing else. A user
/// materializing a method-bearing API lost its whole method surface and was
/// told nothing. Now each dropped member is a note naming the owner, the
/// member and the reason, surfaced the same way an unresolvable reference is.
#[test]
fn gen_dts_notes_each_method_signature_it_drops() {
    let root = project_with_package(
        "methods",
        "export interface Client { url: string; fetch(path: string): Promise<string>; close(): void; }\n",
    );
    let Gen::Ok { notes, summary } = gen_dts(&root) else {
        return;
    };
    let text = std::fs::read_to_string(root.join("src/types/marky.glyph")).expect("generated file");
    assert!(text.contains("type Client = { url: string }"), "got:\n{text}");
    assert!(!text.contains("fetch"), "a method has no wire shape and is not a field:\n{text}");

    let dropped: Vec<&String> = notes.iter().filter(|n| n.contains("no wire shape")).collect();
    assert_eq!(dropped.len(), 2, "one note per dropped member; notes: {notes:?}");
    assert!(
        dropped.iter().any(|n| n.contains("`Client.fetch`") && n.contains("method signature")),
        "notes: {notes:?}"
    );
    assert!(dropped.iter().any(|n| n.contains("`Client.close`")), "notes: {notes:?}");
    assert!(
        summary.contains("1 type(s) written") && summary.contains("note(s)"),
        "the summary line counts the notes so they cannot pass unseen: {summary}"
    );
}

/// `glyph check --no-tsc` on `dir`, as the diagnostic lines it prints (the
/// lines opening with a bracketed code), so a test can count them the way the
/// gap ledger's reproductions do.
fn check_no_tsc(root: &Path, dir: &str) -> Vec<String> {
    let out = Command::new(env!("CARGO_BIN_EXE_glyph"))
        .args(["check", "--no-tsc", dir])
        .current_dir(root)
        .output()
        .expect("run glyph check");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    text.lines()
        .filter(|l| l.starts_with("[E"))
        .map(String::from)
        .collect()
}

/// G108 and D101. The three-group reproduction from the ledger: a class, a
/// utility type and a host type, each referenced from a record. Before, all
/// three were references to names never written and `check --no-tsc` on the
/// result was three `[E0103]`s. The class anchors to the package and the
/// host type to the global, each as an `extern_ts` alias with no
/// descriptor. The utility type's alias body is `unknown` (D101), with a
/// comment and a note, so the file checks clean.
#[test]
fn gen_dts_anchors_a_class_and_a_host_type_and_writes_omit_as_unknown() {
    let root = project_with_package(
        "extern",
        "export interface Options { gfm: boolean; silent: boolean; }\n\
         export type Trimmed = Omit<Options, \"silent\">;\n\
         export declare class Lexer { constructor(options?: Options); lex(src: string): string[]; }\n\
         export interface Doc { lexer: Lexer; opts: Trimmed; pattern: RegExp; title: string; }\n",
    );
    let Gen::Ok { notes, .. } = gen_dts(&root) else {
        return;
    };
    let text = std::fs::read_to_string(root.join("src/types/marky.glyph")).expect("generated file");
    assert!(text.contains("type Lexer = extern_ts(\"import('marky').Lexer\")"), "got:\n{text}");
    assert!(text.contains("type RegExp = extern_ts(\"globalThis.RegExp\")"), "got:\n{text}");
    assert!(text.contains("pub type Trimmed = unknown"), "got:\n{text}");
    assert!(text.contains("// `Trimmed` is `unknown`: the source type is `Omit<"), "got:\n{text}");

    let replaced: Vec<&String> = notes.iter().filter(|n| n.contains("D101")).collect();
    assert_eq!(replaced.len(), 1, "only the utility type is replaced; notes: {notes:?}");
    assert!(replaced[0].contains("`Omit") && replaced[0].contains("`Trimmed`"), "notes: {notes:?}");

    let diags = check_no_tsc(&root, "src");
    assert!(diags.is_empty(), "the generated file checks clean; got: {diags:?}");
}

/// `glyph build <dir> --out <out>` at `root`: the diagnostic lines it prints
/// and its tail summary lines, so a test can assert on what a user sees.
fn build(root: &Path, dir: &str) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_glyph"))
        .args(["build", dir, "--out", "dist"])
        .current_dir(root)
        .output()
        .expect("run glyph build");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (text.contains("tsc --strict passed"), text)
}

/// G209. The declarations `gen dts` writes were not `pub`, so the flow the
/// guide documents (`import types/<pkg> { T }` from another module) was
/// `[E0105] T is not exported` against every generated file, and had been
/// since the generator existed. This is the confirmation the G108 entry had to
/// run on a hand-patched copy, as a test: generate, import the generated module
/// from `main.glyph`, construct the class with `new`, call a method on the
/// field, and pass `glyph build` with `tsc`. The `extern_ts` anchors are `pub`
/// too, so the importing module can name them in an annotation.
#[test]
fn gen_dts_module_imports_and_the_class_field_typechecks_through_new() {
    let root = project_with_package(
        "import",
        "export interface Options { gfm: boolean; silent: boolean; }\n\
         export declare class Lexer { constructor(options?: Options); lex(src: string): string[]; }\n\
         export interface Doc { lexer: Lexer; pattern: RegExp; title: string; }\n",
    );
    let Gen::Ok { .. } = gen_dts(&root) else {
        return;
    };
    let text = std::fs::read_to_string(root.join("src/types/marky.glyph")).expect("generated file");
    assert!(text.contains("pub type Doc ="), "the record is exported; got:\n{text}");
    assert!(text.contains("pub type Options ="), "got:\n{text}");
    assert!(
        text.contains("pub type Lexer = extern_ts(") && text.contains("pub type RegExp = extern_ts("),
        "the anchors are exported too; got:\n{text}"
    );

    write_file(
        &root,
        "src/main.glyph",
        r#"module main

import marky { Lexer }
import types/marky { Doc, RegExp }

fn main(argv: Array<string>) -> number {
  let lx = new Lexer()
  let re: RegExp = extern_ts("/a+/")
  let d: Doc = { lexer: lx, pattern: re, title: "t" }
  let toks = d.lexer.lex("a b")
  print(toks[0])
  return 0
}
"#,
    );
    let diags = check_no_tsc(&root, "src");
    assert!(diags.is_empty(), "the generated module imports as written; got: {diags:?}");

    if !tsc_available() {
        eprintln!("skipping the tsc half: tsc not available");
        return;
    }
    let (passed, out) = build(&root, "src");
    assert!(passed, "new Lexer() into the record and a method call on the field:\n{out}");

    // The class is real to `tsc`: a misspelt method is an error mapped to the
    // Glyph source, not a silent `any`.
    let main = root.join("src/main.glyph");
    let wrong = std::fs::read_to_string(&main).unwrap().replace("d.lexer.lex(", "d.lexer.lexx(");
    std::fs::write(&main, wrong).unwrap();
    let (passed, out) = build(&root, "src");
    assert!(!passed, "a wrong method name must fail tsc:\n{out}");
    assert!(
        out.contains("Property 'lexx' does not exist on type 'Lexer'") && out.contains("main:"),
        "mapped to the Glyph source:\n{out}"
    );
}

/// G776. lib.dom's `WebAssembly` classes are host types. A field typed
/// `WebAssembly.Module` was written as `WebAssemblyModule`, a name nothing
/// declared, and `check --no-tsc` was E0103. Each of the eight classes now
/// anchors to `globalThis.WebAssembly.<Class>` under the flattened name, and
/// `tsc` resolves every anchor under the `es2022` and `dom` libraries the
/// generated tsconfig loads.
#[test]
fn gen_dts_anchors_the_webassembly_classes_to_the_host() {
    let classes = [
        "Module",
        "Memory",
        "Instance",
        "Table",
        "Global",
        "CompileError",
        "LinkError",
        "RuntimeError",
    ];
    let fields: String = classes
        .iter()
        .map(|c| format!("w{c}: WebAssembly.{c}; "))
        .collect();
    let root = project_with_package("wasm", &format!("export interface Wasm {{ {fields}}}\n"));
    let Gen::Ok { notes, .. } = gen_dts(&root) else {
        return;
    };
    let text = std::fs::read_to_string(root.join("src/types/marky.glyph")).expect("generated file");
    for c in classes {
        assert!(
            text.contains(&format!("pub type WebAssembly{c} = extern_ts(\"globalThis.WebAssembly.{c}\")")),
            "{c} anchored; got:\n{text}"
        );
        assert!(text.contains(&format!("w{c}: WebAssembly{c},")), "{c} field; got:\n{text}");
    }
    assert!(
        !notes.iter().any(|n| n.contains("could not be resolved")),
        "every class resolved; notes: {notes:?}"
    );
    let diags = check_no_tsc(&root, "src");
    assert!(diags.is_empty(), "the generated module checks; got: {diags:?}");

    if !tsc_available() {
        eprintln!("skipping the tsc half: tsc not available");
        return;
    }
    write_file(
        &root,
        "src/main.glyph",
        "module main\n\nimport types/marky { Wasm }\n\nfn main(argv: Array<string>) -> number {\n  return 0\n}\n",
    );
    let (passed, out) = build(&root, "src");
    assert!(passed, "every WebAssembly anchor resolves under es2022 and dom:\n{out}");
}

/// G782. A generated file names its source as it was given: the package
/// specifier with the version `node_modules` holds, never the resolved path
/// of the entry file. The same command in two projects at different paths
/// writes the same bytes, and no line holds either project's path.
#[test]
fn gen_dts_names_the_package_and_version_and_writes_the_same_bytes_anywhere() {
    let dts = "export interface Doc { title: string; }\n";
    let a = project_with_package("g782-a", dts);
    let b = project_with_package("g782-b-deeper", dts);
    let Gen::Ok { .. } = gen_dts(&a) else {
        return;
    };
    let Gen::Ok { .. } = gen_dts(&b) else {
        return;
    };
    let ta = std::fs::read_to_string(a.join("src/types/marky.glyph")).expect("generated file");
    let tb = std::fs::read_to_string(b.join("src/types/marky.glyph")).expect("generated file");
    assert_eq!(ta, tb, "two checkouts wrote different bytes");
    assert!(ta.contains("// Generated from marky@1.0.0."), "got:\n{ta}");
    let record = ta.lines().find(|l| l.starts_with("// @generated-from source")).expect("record line");
    assert!(record.ends_with(" marky@1.0.0"), "got: {record}");
    let root = a.display().to_string();
    assert!(!ta.contains(&root) && !ta.contains("node_modules"), "a machine path leaked:\n{ta}");
}

/// G782. `glyph regen` on a file written before 0.1.236, whose header holds
/// the absolute path of the entry file, re-runs the recorded command and
/// rewrites the header once. A second regen changes nothing.
#[test]
fn regen_rewrites_an_absolute_path_header_once() {
    let root = project_with_package("g782-regen", "export interface Doc { title: string; }\n");
    let Gen::Ok { .. } = gen_dts(&root) else {
        return;
    };
    let path = root.join("src/types/marky.glyph");
    let fresh = std::fs::read_to_string(&path).expect("generated file");
    let entry = root.join("node_modules/marky/index.d.ts").display().to_string();
    let old = fresh
        .replace("// Generated from marky@1.0.0.", &format!("// Generated from marky ({entry})."))
        .replace(" marky@1.0.0\n", &format!(" {entry}\n"));
    assert_ne!(old, fresh);
    std::fs::write(&path, &old).expect("write old header");
    let regen = |root: &Path| {
        let out = Command::new(env!("CARGO_BIN_EXE_glyph"))
            .args(["regen", "src/types"])
            .current_dir(root)
            .output()
            .expect("run glyph regen");
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    };
    regen(&root);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), fresh, "regen did not restore the header");
    regen(&root);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), fresh, "a second regen changed the file");
}

/// Run `glyph gen <args>` at `root`, returning the notes it printed, or
/// `None` when the toolchain a generator needs is missing here.
fn gen_notes(root: &Path, args: &[&str]) -> Option<Vec<String>> {
    let out = Command::new(env!("CARGO_BIN_EXE_glyph"))
        .arg("gen")
        .args(args)
        .current_dir(root)
        .output()
        .expect("run glyph gen");
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    if !out.status.success() {
        if stderr.contains("`node` not found")
            || stderr.contains("`typescript` package is not resolvable")
            || stderr.contains("compiler API could not be loaded")
        {
            tool_missing("node + typescript");
            return None;
        }
        panic!("glyph gen {args:?} failed:\n{stderr}");
    }
    Some(
        stderr
            .lines()
            .filter_map(|l| l.strip_prefix("glyph gen: note: "))
            .map(String::from)
            .collect(),
    )
}

/// D101's invariant over every generator source that can dangle: a `.d.ts`
/// package (a `Promise`, a utility type, a host type at another arity, a
/// name no file declares), an OpenAPI document with a client, and a bare
/// JSON Schema document. Each generated module passes `check --no-tsc` with
/// no diagnostic, every replacement is both a comment above its declaration
/// and a note naming D101, and the same run in a second project at another
/// path writes the same bytes.
#[test]
fn every_generated_module_checks_and_each_replacement_is_a_comment_and_a_note() {
    let dts = "import { Ghost } from \"./missing\";\n\
               export type Trimmed = Omit<Doc, \"title\">;\n\
               export interface Doc { title: string; pending: Promise<string>; bytes: Uint8Array<ArrayBuffer>; \
               ghost: Ghost; table: Record<string, Promise<number>>; }\n";
    let openapi = r##"{"openapi": "3.0.0", "info": {"title": "t", "version": "1"},
        "paths": {"/docs": {"get": {"operationId": "listDocs", "responses": {"200": {"description": "ok",
          "content": {"application/json": {"schema": {"$ref": "#/components/schemas/Doc"}}}}}}}},
        "components": {"schemas": {"Doc": {"type": "object", "required": ["id"], "properties": {
          "id": {"type": "string"}, "owner": {"$ref": "#/components/schemas/Ghost"}}}}}}"##;
    let schema = r##"{"definitions": {"Panel": {"type": "object", "required": ["main"],
        "properties": {"main": {"$ref": "#/definitions/Ghost"}, "rows": {"type": "array",
          "items": {"$ref": "#/definitions/Missing"}}}}}}"##;
    let runs: [(&str, Vec<&str>, &str); 3] = [
        ("dts", vec!["dts", "marky", "--out", "src/types"], "src/types/marky.glyph"),
        ("openapi", vec!["openapi", "api.json", "--out", "src/api", "--client"], "src/api/api.glyph"),
        ("schema", vec!["openapi", "schema.json", "--out", "src/schema"], "src/schema/schema.glyph"),
    ];
    let mut texts: Vec<Vec<String>> = Vec::new();
    for copy in ["d101-a", "d101-b-deeper"] {
        let root = project_with_package(copy, dts);
        write_file(&root, "api.json", openapi);
        write_file(&root, "schema.json", schema);
        let mut these = Vec::new();
        for (label, args, file) in &runs {
            let Some(notes) = gen_notes(&root, args) else {
                return;
            };
            let text = std::fs::read_to_string(root.join(file)).expect("generated file");
            let dir = Path::new(file).parent().unwrap().to_str().unwrap();
            let diags = check_no_tsc(&root, dir);
            assert!(diags.is_empty(), "{label}: the generated module checks clean; got: {diags:?}\n{text}");
            let comments: Vec<&str> = text.lines().filter(|l| l.contains("` is `unknown`: the source type is `")).collect();
            let replaced: Vec<&String> = notes.iter().filter(|n| n.contains("is written as `unknown` (D101)")).collect();
            assert!(!replaced.is_empty(), "{label}: the fixture has a replacement; notes: {notes:?}");
            assert_eq!(comments.len(), replaced.len(), "{label}: one comment per note:\n{text}\n{notes:?}");
            for note in &replaced {
                let at = note.split('`').nth(1).unwrap();
                assert!(
                    comments.iter().any(|c| c.starts_with(&format!("// `{at}` is `unknown`"))),
                    "{label}: no comment for `{at}`:\n{text}"
                );
            }
            these.push(text);
        }
        texts.push(these);
    }
    for (i, (label, _, _)) in runs.iter().enumerate() {
        assert_eq!(texts[0][i], texts[1][i], "{label}: two checkouts wrote different bytes");
    }
}

/// D101's anchor (record 274 §3). A class is anchored only through a public
/// entry of its package that exports it, under the name that entry exports
/// it as, found by symbol identity with TypeScript's checker. `Shown` is
/// exported as itself, `Inner` is exported as `Outer`, and `SubOnly` only
/// through the `./sub` subpath. `Hidden` is declared in a chunk no entry
/// exports, while a different class is exported under the same name, and
/// `WildOnly` is reachable only through a wildcard subpath: both are
/// `unknown` with a comment. Through 0.1.235 every class was anchored to the
/// package entry by name, so `Hidden` named the wrong class and full `check`
/// gave TS2694 for the rest.
#[test]
fn gen_dts_anchors_a_class_only_through_the_public_entry_that_exports_it() {
    let root = unique_tmp("d101-anchor");
    write_file(&root, "package.json", r#"{ "name": "proj", "version": "0.0.0", "type": "module", "glyph": {} }"#);
    write_file(
        &root,
        "node_modules/anch/package.json",
        r#"{ "name": "anch", "version": "2.1.0", "type": "module", "types": "./index.d.ts",
             "exports": { ".": { "types": "./index.d.ts" }, "./sub": { "types": "./sub.d.ts" },
                          "./wild/*": { "types": "./wild/*.d.ts" } } }"#,
    );
    write_file(
        &root,
        "node_modules/anch/index.d.ts",
        "import { Hidden } from \"./chunk.js\";\n\
         import { Shown } from \"./shown.js\";\n\
         import { Inner } from \"./inner.js\";\n\
         import { SubOnly } from \"./sub.js\";\n\
         import { WildOnly } from \"./wild/w.js\";\n\
         export { Shown };\n\
         export { Inner as Outer };\n\
         export { Hidden } from \"./other.js\";\n\
         export interface Doc { shown: Shown; outer: Inner; hidden: Hidden; sub: SubOnly; wild: WildOnly; title: string; }\n",
    );
    write_file(&root, "node_modules/anch/chunk.d.ts", "export declare class Hidden { secret(): string; }\n");
    write_file(&root, "node_modules/anch/other.d.ts", "export declare class Hidden { other(): number; }\n");
    write_file(&root, "node_modules/anch/shown.d.ts", "export declare class Shown { show(): string; }\n");
    write_file(&root, "node_modules/anch/inner.d.ts", "export declare class Inner { inner(): string; }\n");
    write_file(&root, "node_modules/anch/sub.d.ts", "export declare class SubOnly { sub(): string; }\n");
    write_file(&root, "node_modules/anch/wild/w.d.ts", "export declare class WildOnly { wild(): string; }\n");
    write_file(
        &root,
        "src/main.glyph",
        "module main\n\nimport types/anch { Doc }\n\npub fn title(d: Doc) -> string {\n  return d.title\n}\n",
    );
    let Some(notes) = gen_notes(&root, &["dts", "anch", "--out", "src/types"]) else {
        return;
    };
    let text = std::fs::read_to_string(root.join("src/types/anch.glyph")).expect("generated file");
    assert!(text.contains("pub type Shown = extern_ts(\"import('anch').Shown\")"), "got:\n{text}");
    assert!(text.contains("pub type Inner = extern_ts(\"import('anch').Outer\")"), "got:\n{text}");
    assert!(text.contains("pub type SubOnly = extern_ts(\"import('anch/sub').SubOnly\")"), "got:\n{text}");
    assert!(!text.contains("import('anch').Hidden"), "the same-named export is a different class:\n{text}");
    assert!(!text.contains("WildOnly = extern_ts"), "a wildcard subpath anchors nothing:\n{text}");
    assert!(text.contains("  hidden: unknown,") && text.contains("  wild: unknown,"), "got:\n{text}");
    assert!(
        text.contains("// `Doc.hidden` is `unknown`: the source type is `Hidden`, and `Hidden` is declared in `chunk.d.ts`, and no entry of `anch` exports it."),
        "got:\n{text}"
    );
    assert!(
        notes.iter().any(|n| n.contains("`Doc.wild`") && n.contains("`wild/w.d.ts`") && n.contains("D101")),
        "notes: {notes:?}"
    );
    assert!(check_no_tsc(&root, "src").is_empty(), "the module checks under --no-tsc");
    if tsc_available() {
        let out = Command::new(env!("CARGO_BIN_EXE_glyph"))
            .args(["check", "src"])
            .current_dir(&root)
            .output()
            .expect("run glyph check");
        let all = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success(), "full check passes, every anchor resolves:\n{all}");
    }
}
