//! WebAssembly bindings for the Glyph compiler.
//!
//! Exposes one function, [`compile`], that turns a Glyph source string into the
//! emitted TypeScript plus diagnostics, entirely in memory: the same front end
//! `glyph build` runs (parse, resolve, typecheck, emit), with no filesystem, so
//! it runs in a browser. This is the engine behind the web playground.
//!
//! The dependency set is deliberately the WASM-safe core only (lexer, ast,
//! parser, resolver, typechecker, emit). It does NOT pull in `glyph-db` (salsa),
//! `glyph-cli` (filesystem), or `glyph-lsp` (tokio), none of which target
//! `wasm32-unknown-unknown`.
//!
//! **The phases are the same; the input is not, and the difference is visible
//! in the output.** `glyph build` compiles a project and hands the emitter a
//! [`ProjectTables`] built from every module in it. This surface has one source
//! string, and six of those tables are read only for an *imported* name, so a
//! module importing a sibling emits a bare specifier here where `glyph build`
//! emits a relative one, and validates a field typed by that sibling with a
//! presence check where `glyph build` writes the check the type declares. No
//! amount of shared code closes that: the sibling's source is not here. What
//! shared code does buy is that a table the emitter grows reaches both surfaces
//! at once, and that this one reports exactly which imports carry the caveat,
//! in `assumed_external_imports`. See G170 in `docs/dogfooding-gaps.md`.

use serde::Serialize;
use wasm_bindgen::prelude::*;

use glyph_emit::{emit_module, CheckedModule, NoDecls, ProjectModule, ProjectTables};
use glyph_lexer::Span;
use glyph_resolver::{
    build_prelude, collect_module_symbols, module_lints, path_key, resolve_module, verify_imports,
    StdlibStubs,
};
use glyph_typechecker::assign_types;

/// Install a panic hook so a Rust panic surfaces in the browser console as a
/// real message instead of an opaque `unreachable`. Called once when the module
/// is instantiated.
#[wasm_bindgen(start)]
pub fn start() {
    #[cfg(feature = "console_error_panic_hook")]
    console_error_panic_hook::set_once();
}

/// One diagnostic, in both byte and line/character (UTF-16) coordinates so a
/// browser editor can place a marker without re-deriving positions.
#[derive(Serialize)]
struct Diagnostic {
    code: String,
    message: String,
    /// `"error"` or `"warning"`, read off the diagnostic itself rather than
    /// assumed. An advisory lint and a `Result` that is never used are
    /// warnings in `glyph check`, and reporting them as errors here would make
    /// the playground disagree with the compiler about whether a program is
    /// broken.
    severity: &'static str,
    start_byte: u32,
    end_byte: u32,
    start_line: u32,
    start_col: u32,
    end_line: u32,
    end_col: u32,
}

/// The result of compiling one Glyph source string.
#[derive(Serialize)]
struct CompileOutput {
    /// The emitted TypeScript, or `null` if a parse/symbol error stopped the
    /// pipeline before emission.
    ts: Option<String>,
    /// Every diagnostic from every phase. Empty means a clean compile.
    diagnostics: Vec<Diagnostic>,
    /// Every import path this compile treated as an external npm package
    /// because it has no project to check it against.
    ///
    /// `glyph build` resolves an import against every `.glyph` file in the
    /// project. This surface has one source string, so for any path that is
    /// not `std/*` or `extern/*` it cannot tell a sibling module from a
    /// package, and it assumes a package. When the assumption is wrong the
    /// emitted TypeScript is not what `glyph build` writes: the specifier
    /// stays bare instead of becoming relative, and a field typed by that
    /// module's type falls back to a presence check instead of the check the
    /// type declares. Naming the paths lets the page say exactly which imports
    /// carry that caveat, and say nothing at all when none do.
    assumed_external_imports: Vec<String>,
}

/// Compile a Glyph source string. Returns a JSON string of `CompileOutput`
/// (`{ ts, diagnostics }`) so the browser side needs no schema knowledge beyond
/// `JSON.parse`.
#[wasm_bindgen]
pub fn compile(source: &str) -> String {
    let out = compile_inner(source);
    serde_json::to_string(&out).unwrap_or_else(|_| {
        String::from(r#"{"ts":null,"diagnostics":[{"code":"E9999","message":"internal serialization error","severity":"error","start_byte":0,"end_byte":0,"start_line":0,"start_col":0,"end_line":0,"end_col":0}]}"#)
    })
}

/// The compiler version this WASM module was built from.
#[wasm_bindgen]
pub fn version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

fn compile_inner(source: &str) -> CompileOutput {
    let index = LineIndex::new(source);

    let module = match glyph_parser::parse(source) {
        Ok(m) => m,
        Err(e) => {
            return CompileOutput {
                ts: None,
                diagnostics: vec![error(&index, source, e.span(), e.code(), &format!("{e}"), e.help().as_deref())],
                assumed_external_imports: Vec::new(),
            };
        }
    };

    // Which imports this compile cannot check against a project. Computed off
    // the AST, so it is available even when a later phase stops the pipeline.
    let assumed_external_imports = assumed_external_imports(&module);

    let mut diagnostics = Vec::new();

    let symbols = match collect_module_symbols(&module) {
        Ok(s) => s,
        Err(errors) => {
            // Symbol collection failed (duplicate decl, D15 barrel file, …);
            // later phases need the table, so report and stop.
            for e in &errors {
                diagnostics.push(resolve_diag(&index, source, e));
            }
            return CompileOutput { ts: None, diagnostics, assumed_external_imports };
        }
    };

    // Import verification against the stdlib stub graph (a single open file has
    // no project graph, so sibling/external imports are permissively skipped).
    let stdlib = StdlibStubs::new();
    for e in verify_imports(&module, &stdlib) {
        diagnostics.push(resolve_diag(&index, source, &e));
    }

    let prelude = build_prelude();
    let (resolved, resolve_errors) = resolve_module(&module, symbols, &prelude);
    for e in &resolve_errors {
        diagnostics.push(resolve_diag(&index, source, e));
    }

    // Every error so far is the front end's (imports, resolution). Those stop
    // the lint tier below; a type error does not.
    let front_failed = diagnostics.iter().any(|d| d.severity == "error");

    let (types, mut type_errors) = assign_types(&module, &resolved, &prelude);
    glyph_typechecker::locate_shadowing_arms(&mut type_errors, source);
    for e in &type_errors {
        let severity = match e.severity() {
            glyph_typechecker::Severity::Error => "error",
            _ => "warning",
        };
        diagnostics.push(diag(&index, source, e.span(), e.code(), &format!("{e}"), e.help().as_deref(), severity));
    }

    // Advisory lints (unused import, unused binding, unreachable code), which
    // `glyph check` and `glyph build` both report. They are computed when the
    // front end produced no error, exactly as `glyph build` computes them: on
    // a module that did not resolve cleanly the resolution map is incomplete,
    // and a binding that is used would be reported as dead. A type error does
    // not stop them, since they read the resolution map and nothing the
    // checker decides (G313, record 88).
    //
    // The one lint deliberately not run here is G124's reachability warning. It
    // asks whether any *other* module in the project imports this one, and this
    // surface has no other module. Answering it either way would be a guess, so
    // it is absent.
    if !front_failed {
        for e in module_lints(&module, &resolved) {
            diagnostics.push(resolve_diag(&index, source, &e));
        }
    }

    // The project scan, run over the modules this surface has, which is one.
    // Sharing `ProjectTables` with `glyph build` is what keeps a table the
    // emitter grows from reaching one surface and not the other; it does not
    // conjure the sibling sources this surface does not hold, which is what
    // `assumed_external_imports` above exists to say out loud.
    let tables = ProjectTables::from_modules(
        [ProjectModule {
            module_path: PLAYGROUND_MODULE_PATH,
            ast: Some(&module),
            checked: Some(CheckedModule {
                resolved: &resolved,
                types: &types,
                decls: &NoDecls,
            }),
        }],
        &prelude,
    );

    // Emit best-effort: the playground shows the TypeScript even when later-phase
    // diagnostics exist (it is what the writer is iterating toward). A genuine
    // emit error is reported and yields no TS.
    let ts = match emit_module(
        &module,
        &resolved,
        &types,
        &prelude,
        // One module, no siblings: every cross-module question the emitter
        // asks is answered "nothing declared", which is the truth here.
        tables.emit_context(PLAYGROUND_MODULE_PATH, &NoDecls),
    ) {
        Ok(ts) => Some(ts),
        Err(e) => {
            diagnostics.push(error(&index, source, e.span(), e.code(), &format!("{e}"), e.help().as_deref()));
            None
        }
    };

    CompileOutput { ts, diagnostics, assumed_external_imports }
}

/// The module path this surface compiles under. Empty, which
/// `runtime_specifier` reads as depth zero, so the emitted `.glyph-runtime/`
/// and sibling specifiers are the ones a module at the project *root* gets.
/// A `module sub/a` header in the source does not change it, because it does
/// not change it in `glyph build` either: there the path comes from where the
/// file sits, and the header is only a diagnostic anchor.
const PLAYGROUND_MODULE_PATH: &str = "";

/// Every import path this surface has to treat as an external npm package
/// because it holds no project to check it against. `std/*` and `extern/*` are
/// excluded: both emit the same specifier here as in `glyph build`, and neither
/// consults a project table. Sorted and deduplicated so the page renders the
/// same list for the same source.
fn assumed_external_imports(module: &glyph_ast::Module) -> Vec<String> {
    let mut paths: std::collections::BTreeSet<String> = Default::default();
    for item in &module.items {
        let glyph_ast::Decl::Import(imp) = item else {
            continue;
        };
        let path = path_key(&imp.path);
        if path.starts_with("std/") || path.starts_with("extern/") {
            continue;
        }
        paths.insert(path);
    }
    paths.into_iter().collect()
}

/// Build a `Diagnostic` from a resolver error, reading its severity off the
/// error rather than assuming one. The resolver is the phase that produces both
/// hard errors and advisory lints, so this is where getting the severity wrong
/// would paint a lint red.
fn resolve_diag(
    index: &LineIndex,
    source: &str,
    e: &glyph_resolver::ResolveError,
) -> Diagnostic {
    let severity = match e.severity() {
        glyph_resolver::Severity::Error => "error",
        _ => "warning",
    };
    diag(index, source, e.span(), e.code(), &format!("{e}"), e.help().as_deref(), severity)
}

/// An error-severity `Diagnostic`, for the phases that only produce errors.
fn error(
    index: &LineIndex,
    source: &str,
    span: Span,
    code: &str,
    message: &str,
    help: Option<&str>,
) -> Diagnostic {
    diag(index, source, span, code, message, help, "error")
}

/// Build a `Diagnostic` from a span, appending the error's `help` to the message
/// (the Elm-quality bar the rest of the toolchain uses).
fn diag(
    index: &LineIndex,
    source: &str,
    span: Span,
    code: &str,
    message: &str,
    help: Option<&str>,
    severity: &'static str,
) -> Diagnostic {
    let message = match help {
        Some(h) => format!("{message}\n{h}"),
        None => message.to_string(),
    };
    let (start_line, start_col) = index.position(source, span.start as usize);
    let (end_line, end_col) = index.position(source, span.end as usize);
    Diagnostic {
        code: code.to_string(),
        message,
        severity,
        start_byte: span.start,
        end_byte: span.end,
        start_line,
        start_col,
        end_line,
        end_col,
    }
}

/// Byte-offset ↔ (line, UTF-16 character) mapping, mirroring the LSP's
/// `LineIndex` so the playground's coordinates match the editor's.
struct LineIndex {
    line_starts: Vec<usize>,
}

impl LineIndex {
    fn new(text: &str) -> Self {
        let mut line_starts = vec![0usize];
        for (i, b) in text.bytes().enumerate() {
            if b == b'\n' {
                line_starts.push(i + 1);
            }
        }
        LineIndex { line_starts }
    }

    /// Zero-based `(line, character)` for a byte `offset`; `character` is a
    /// UTF-16 code-unit count from the line start.
    fn position(&self, text: &str, offset: usize) -> (u32, u32) {
        let line = match self.line_starts.binary_search(&offset) {
            Ok(l) => l,
            Err(l) => l.saturating_sub(1),
        };
        let line_start = self.line_starts[line];
        let character = text
            .get(line_start..offset.min(text.len()))
            .map_or(0, |s| s.encode_utf16().count());
        (line as u32, character as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_program_emits_ts_and_no_diagnostics() {
        let json = compile("fn main() -> number {\n  return 1\n}\n");
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert!(v["ts"].is_string(), "expected emitted TS");
        assert!(v["ts"].as_str().unwrap().contains("function main"));
        assert_eq!(v["diagnostics"].as_array().unwrap().len(), 0);
    }

    #[test]
    fn type_error_is_reported_with_code_and_position() {
        let json = compile("fn main() -> number {\n  return \"oops\"\n}\n");
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        let diags = v["diagnostics"].as_array().unwrap();
        assert!(!diags.is_empty());
        assert!(diags[0]["code"].as_str().unwrap().starts_with("E02"));
        assert_eq!(diags[0]["start_line"], 1);
    }

    /// The playground emits best-effort past a type error, so the emitter sees
    /// programs the checker refused. A `match` with no arms is E0218 to the
    /// checker, and the emitter indexed its first arm and panicked, which in
    /// the browser is a dead module (G322).
    #[test]
    fn a_match_with_no_arms_is_reported_not_a_panic() {
        let json = compile("fn f(x: number) -> number {\n  match x {\n  }\n  return 1\n}\n");
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        let codes: Vec<&str> = v["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|d| d["code"].as_str())
            .collect();
        assert!(codes.contains(&"E0218"), "the checker's refusal: {codes:?}");
        assert!(codes.contains(&"E0300"), "the emitter declines it: {codes:?}");
        assert!(v["ts"].is_null(), "no TypeScript for it");
    }

    #[test]
    fn parse_error_stops_with_no_ts() {
        let json = compile("fn (");
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert!(v["ts"].is_null());
        assert!(!v["diagnostics"].as_array().unwrap().is_empty());
    }

    #[test]
    fn advisory_lints_are_reported_as_warnings_like_glyph_check() {
        // `glyph check` on this module reports E0106 and E0107 as warnings.
        // The playground used to report neither, so the same file answered
        // differently depending on which surface compiled it.
        let json = compile(
            "module main\nimport std/io\n\npub fn main() -> void {\n  let unused = 1\n  return void\n}\n",
        );
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        let diags = v["diagnostics"].as_array().unwrap();
        let codes: Vec<&str> = diags.iter().map(|d| d["code"].as_str().unwrap()).collect();
        assert!(codes.contains(&"E0106"), "unused import: {codes:?}");
        assert!(codes.contains(&"E0107"), "unused binding: {codes:?}");
        for d in diags {
            assert_eq!(
                d["severity"], "warning",
                "a lint is a warning, not an error: {d}"
            );
        }
        // A warning never blocks emission, here as in `glyph build`.
        assert!(v["ts"].is_string(), "warnings still emit TS");
    }

    /// G313 (record 88): the lint tier runs on a module whose only errors are
    /// type errors, as it does in `glyph check`, so the unused binding is
    /// reported beside the E0204 instead of after it is fixed. A resolve
    /// error still stops it.
    #[test]
    fn advisory_lints_run_past_a_type_error_and_stop_at_a_resolve_error() {
        let codes = |src: &str| -> Vec<String> {
            let v: serde_json::Value = serde_json::from_str(&compile(src)).unwrap();
            v["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .map(|d| d["code"].as_str().unwrap().to_string())
                .collect()
        };
        let typed = codes("pub fn main() -> number {\n  let unused = 1\n  return \"oops\"\n}\n");
        assert!(typed.iter().any(|c| c.starts_with("E02")), "the type error: {typed:?}");
        assert!(typed.contains(&"E0107".to_string()), "the lint runs: {typed:?}");

        let unresolved = codes("pub fn main() -> number {\n  let unused = 1\n  return nope\n}\n");
        assert!(!unresolved.contains(&"E0107".to_string()), "no lint past a resolve error: {unresolved:?}");
    }

    #[test]
    fn a_sibling_import_is_named_as_assumed_external() {
        // The playground holds one module, so it cannot know whether `palette`
        // is a module of the writer's project or an npm package. It compiles it
        // as a package and says exactly which imports it made that assumption
        // about, because for a project module `glyph build` emits a different
        // specifier and a stronger runtime check.
        let json = compile(
            "module main\nimport palette { Colour }\n\npub type Row = {\n  kind: Colour,\n  label: string,\n}\n",
        );
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(
            v["assumed_external_imports"],
            serde_json::json!(["palette"]),
            "the divergent import is named: {v}"
        );
    }

    #[test]
    fn a_std_only_module_assumes_nothing() {
        // Absence means there is nothing to warn about, not that the check was
        // skipped: `std/*` resolves the same on both surfaces, and so does
        // `extern/*`.
        let json = compile(
            "module main\nimport std/io\nimport extern/raw { helper }\n\npub fn main() -> void {\n  io.println(helper())\n  return void\n}\n",
        );
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(
            v["assumed_external_imports"],
            serde_json::json!([]),
            "std and extern imports resolve identically on both surfaces: {v}"
        );
    }

    #[test]
    fn the_reachability_lint_is_absent_because_this_surface_cannot_answer_it() {
        // `glyph check` reports E0112 on this module: nothing is `pub`, there is
        // no `main`, and no module in the project imports it. That last clause is
        // a fact about files this surface does not hold, so it is not answered
        // here rather than guessed. The other advisory lints, which read only
        // this module, are reported.
        let json = compile(
            "module pricing\n\ntype Plan =\n  | Free\n  | Pro\n\nfn cost(p: Plan) -> number {\n  return match p {\n    Free => 0,\n    Pro => 12,\n  }\n}\n",
        );
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(
            v["diagnostics"].as_array().unwrap().len(),
            0,
            "a project-wide lint is not guessed at from one module: {v}"
        );
    }

    fn repo_root() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
    }

    fn glyph_files(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
        let mut files: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|x| x == "glyph"))
            .collect();
        files.sort();
        files
    }

    #[test]
    fn every_catch_the_playground_picker_shows_is_refused_here_with_its_code() {
        // `scripts/gen_playground_examples.py` puts a `catches/` case in the
        // playground's picker when it is a refusal (`kind` missing or
        // `refused`), its code is an `E` code, and it is one module. A
        // warning, boundary, run-time or gap case is never in the picker.
        // This applies the same rule and compiles each such case
        // through the `compile` the page calls, so a case the picker offers as
        // a refusal is one this surface refuses, with the code the case names.
        let catches = repo_root().join("catches");
        let mut dirs: Vec<_> = std::fs::read_dir(&catches)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.is_dir())
            .collect();
        dirs.sort();
        let mut shown = 0;
        for d in dirs {
            let meta = std::fs::read_to_string(d.join("case.toml")).unwrap();
            let field = |key: &str| {
                meta.lines().find_map(|l| {
                    let (k, v) = l.split_once('=')?;
                    (k.trim() == key).then(|| v.trim().trim_matches('"').to_string())
                })
            };
            let kind = field("kind").unwrap_or_else(|| "refused".to_string());
            assert!(
                ["refused", "warned", "boundary", "runtime", "gap"].contains(&kind.as_str()),
                "{}: unknown kind `{kind}`",
                d.display()
            );
            let code = field("code").unwrap_or_default();
            if kind != "refused" || !code.starts_with('E') || glyph_files(&d).len() != 1 {
                continue;
            }
            shown += 1;
            let src = std::fs::read_to_string(d.join("glyph.glyph")).unwrap();
            let v: serde_json::Value = serde_json::from_str(&compile(&src)).unwrap();
            let refused = v["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .any(|x| x["code"] == code.as_str() && x["severity"] == "error");
            assert!(
                refused,
                "{} should be {code} in the playground: {v}",
                d.display()
            );
        }
        // The release notes say how many catches are refused in the
        // playground. A case that gained a second module, a `tsc` code or a
        // kind other than `refused` would leave the picker silently, so the
        // count is pinned: adding or dropping a refusal changes it here on
        // purpose. 41 of the 42 refusals: `one-function-many-names` has two
        // modules.
        assert_eq!(shown, 41, "every catch should be in the picker and refused here");
    }

    #[test]
    fn the_playground_example_programs_compile_clean() {
        // The plain programs in the picker are there to show what compiles, so
        // each one must compile here without an error.
        let files = glyph_files(&repo_root().join("playground/examples"));
        assert!(!files.is_empty());
        for f in files {
            let src = std::fs::read_to_string(&f).unwrap();
            let v: serde_json::Value = serde_json::from_str(&compile(&src)).unwrap();
            assert!(v["ts"].is_string(), "{} emits no TS: {v}", f.display());
            let errors: Vec<_> = v["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|x| x["severity"] == "error")
                .collect();
            assert!(errors.is_empty(), "{} has errors: {errors:?}", f.display());
        }
    }

    #[test]
    fn a_match_over_a_sibling_type_says_the_declaration_is_not_visible() {
        // The playground compiles one file, so `catalog` is never in sight and
        // `ColType` could be a literal union these arms cover. Through 0.1.129
        // this was E0218, "a string match can never be exhaustive, add an
        // `else`": a claim about a type nobody had read, whose advice switches
        // the check off (G291). It is E0232 now, naming the type and module.
        let json = compile(
            "module main\nimport catalog { ColType }\n\npub fn width(t: ColType) -> int {\n  return match t {\n    \"text\" => 10,\n    \"int\" => 4,\n    \"real\" => 8,\n  }\n}\n",
        );
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        let diags = v["diagnostics"].as_array().unwrap();
        let codes: Vec<&str> = diags.iter().map(|d| d["code"].as_str().unwrap()).collect();
        assert_eq!(codes, ["E0232"], "one undecided-coverage error, no E0218: {v}");
        let message = diags[0]["message"].as_str().unwrap();
        assert!(
            message.contains("`ColType`") && message.contains("`catalog`"),
            "the message names the type and its module: {message}"
        );
    }

    #[test]
    fn version_is_reported() {
        assert!(!version().is_empty());
    }
}
