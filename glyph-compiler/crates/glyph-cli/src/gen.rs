//! `glyph gen openapi` — turn an OpenAPI 3 / Swagger 2 / JSON Schema document
//! into real, committed Glyph `type` declarations.
//!
//! The point (0.1.3 Track B, Q40): we do not *infer* or *alias* an external
//! schema, we **generate** a first-class Glyph type for it. Every generated
//! `type X = { ... }` is greppable, lives in one place, and — because it is an
//! ordinary Glyph record — carries a D8 runtime descriptor, so a request or
//! response body validates through `X.parse(...)` for free. A record or
//! tagged union validates that way when each of its fields has a runtime
//! check; an `extern_ts` declaration has none, and the file header says so. That is the whole
//! answer to "every API needs a hand-written DTO."
//!
//! ## Scope (MVP, the wire-correct 80%)
//!
//! Mapped faithfully: objects (`properties` + `required`) → records, primitives
//! (`string`/`integer`/`number`/`boolean`), `array` → `Array<T>`, `$ref` →
//! the referenced named type, `nullable` → `Nullable<T>` (D45), non-required →
//! `field?: T`, `additionalProperties` → `Record<string, T>`, and object
//! `allOf` merged into one record.
//!
//! A `string` `enum` materializes faithfully as a Glyph string-literal union
//! (`"free" | "pro"`, D30), so the descriptor checks membership and `tsc`
//! enforces the narrowed type. Deliberately *narrowed* (with a reported note,
//! never silently): `oneOf`/`anyOf` without a discriminator, and any construct we
//! cannot represent faithfully, become `unknown` with a note. We would rather
//! emit an honest `unknown` you can grep for than a validator that lies about the
//! wire.
//!
//! Output is assembled as Glyph source, then parsed and run through the
//! canonical formatter — so the file is always `glyph fmt`-clean, regeneration
//! is idempotent, and a mapping bug that produced unparseable source is caught
//! here rather than shipped.

use std::path::{Path, PathBuf};

use serde_json::Value;

use glyph_lsp::generated::{content_hash, PackageEntry, Record};

#[derive(Debug, thiserror::Error)]
pub enum GenError {
    #[error("cannot read {path}: {source}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{path} is not valid JSON or YAML: {msg}")]
    Parse { path: PathBuf, msg: String },
    #[error("{path} has no schemas: expected `components.schemas` (OpenAPI 3), `definitions` (Swagger 2), or a top-level object schema")]
    NoSchemas { path: PathBuf },
    #[error("cannot write {path}: {source}")]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// Two distinct source types flatten onto one Glyph type name.
    ///
    /// `sanitize_type` drops every non-alphanumeric character, so it is
    /// many-to-one: `Tokens.List`, `tokens_list` and `TokensList` all become
    /// `TokensList`. Glyph modules are flat and every top-level name must be
    /// unique (E0100), so one of them has to be named something else, and
    /// picking automatically would invent a name that appears in no source
    /// (ungreppable) and could renumber when the source gains a type
    /// (diff-unstable). So the generator stops and the developer names it.
    #[error("`{flat}` is produced by {} different types in {source_label}:\n{}\n\nNothing was written. Give one of them a Glyph name:\n  {suggestion}", sources.len(), sources.iter().map(|s| format!("             `{s}`")).collect::<Vec<_>>().join("\n"))]
    NameCollision {
        flat: String,
        sources: Vec<String>,
        source_label: String,
        suggestion: String,
    },

    /// A generated snippet failed to parse. This is a generator bug, not user
    /// error; we surface the offending source so it is diagnosable.
    #[error("internal: generated Glyph did not parse ({reason}).\n--- generated ---\n{source_text}")]
    GeneratedInvalid { reason: String, source_text: String },
    #[error("`node` not found on PATH. `glyph gen dts` needs Node.js to read TypeScript declarations; install it from https://nodejs.org.")]
    NodeMissing,
    #[error("the `typescript` package is not resolvable. Install it with `npm install -g typescript`, then re-run `glyph gen dts`.")]
    TypescriptMissing,
    #[error("TypeScript is installed but its compiler API could not be loaded (neither the classic `createSourceFile` API nor the 7.x native `typescript/unstable` API). Reinstall it with a normal `npm install typescript` (5, 6, and 7 are all supported), then re-run.")]
    TypescriptUnsupported,
    #[error("`tsx` not found on PATH. `glyph gen zod` needs it to execute the schema module; install it with `npm install -g tsx`.")]
    TsxMissing,
    #[error("the `zod` package is not resolvable from the schema file's project. Install it with `npm install zod`, then re-run `glyph gen zod`.")]
    ZodMissing,
    #[error("converting these zod schemas needs zod 4 (with `z.toJSONSchema`) or the `zod-to-json-schema` package. Install one, then re-run `glyph gen zod`.")]
    ZodUnsupported,
    #[error("running the schema helper failed: {msg}")]
    Helper { msg: String },
    #[error("cannot resolve package `{pkg}`: {reason}")]
    PackageNotResolved { pkg: String, reason: String },
}

/// Summary of one `glyph gen openapi` run.
#[derive(Debug)]
pub struct GenReport {
    pub out_file: PathBuf,
    pub type_count: usize,
    /// Constructs that could not be mapped faithfully and how they were
    /// narrowed. Reported to the user; never silent.
    pub notes: Vec<String>,
}

/// Generate Glyph types from an OpenAPI / JSON-Schema document at `spec_path`,
/// writing one `.glyph` file into `out_dir`. With `client`, also emit a typed
/// client function per operation over `std/fetch`, which loads in a browser
/// page as well as under node.
pub fn openapi(
    spec_path: &Path,
    out_dir: &Path,
    client: bool,
    handlers: bool,
    renames: &Renames,
) -> Result<GenReport, GenError> {
    let raw = std::fs::read_to_string(spec_path).map_err(|e| GenError::Read {
        path: spec_path.to_path_buf(),
        source: e,
    })?;
    let doc = parse_doc(&raw).map_err(|msg| GenError::Parse {
        path: spec_path.to_path_buf(),
        msg,
    })?;

    let schemas = locate_schemas(&doc).ok_or_else(|| GenError::NoSchemas {
        path: spec_path.to_path_buf(),
    })?;

    let module_name = sanitize_module(stem_of(spec_path));
    let source_label = as_given(spec_path);
    // The full, re-runnable invocation. `glyph regen` parses this back out of the
    // header, so it must carry `--out` and every flag, not just the spec path.
    let mut regen = format!("glyph gen openapi {source_label} --out {}", as_given(out_dir));
    if client {
        regen.push_str(" --client");
    }
    if handlers {
        regen.push_str(" --handlers");
    }
    regen.push_str(&rename_flags(renames));

    let mut gen = Generator::default();
    // The client and handlers name the same types, so they are held to the
    // same D101 set as the declarations.
    gen.set_written(&apply_renames(schemas.clone(), renames));
    let (imports, trailer) = if client || handlers {
        let ops = gen.collect_operations(doc.get("paths"));
        let mut parts = Vec::new();
        if client {
            parts.push(gen.emit_client(&ops));
        }
        if handlers {
            // Prefix handler stubs when the client is also emitted, so their
            // names don't collide with the client functions.
            parts.push(gen.emit_handlers(&ops, client));
        }
        assemble_extras(&parts)
    } else {
        (String::new(), String::new())
    };
    let source = SourceArtifact::of("openapi", &source_label, raw.as_bytes());
    render_and_write(
        gen, schemas, module_name, source_label, regen, imports, trailer, out_dir, renames,
        &source,
    )
}

/// Explicit `source type name -> Glyph type name` overrides, from `--rename`.
///
/// Keyed on the source's own identity (`Tokens.List`), which is what the
/// collision error prints and what stays stable as the package changes.
pub type Renames = std::collections::BTreeMap<String, String>;

/// Rewrite the schema keys the developer named, so the rest of the pipeline
/// (and the collision check) sees the chosen name.
fn apply_renames(schemas: Vec<(String, Value)>, renames: &Renames) -> Vec<(String, Value)> {
    if renames.is_empty() {
        return schemas;
    }
    schemas
        .into_iter()
        .map(|(name, schema)| match renames.get(&name) {
            Some(chosen) => (chosen.clone(), schema),
            None => (name, schema),
        })
        .collect()
}

/// Fail if two source types would be written under one Glyph name.
///
/// Grouped by the *emitted* name, and every colliding source is listed rather
/// than just the pair, so one run resolves the whole file instead of surfacing
/// the next collision after each fix.
fn check_name_collisions(
    schemas: &[(String, Value)],
    source_label: &str,
    regen_cmd: &str,
) -> Result<(), GenError> {
    let mut by_flat: std::collections::BTreeMap<String, Vec<String>> =
        std::collections::BTreeMap::new();
    for (raw, _) in schemas {
        by_flat.entry(sanitize_type(raw)).or_default().push(raw.clone());
    }
    for (flat, sources) in by_flat {
        if sources.len() > 1 {
            // Suggest renaming a source whose own spelling is not already the
            // emitted name: that one is the surprise, and leaving the
            // straightforwardly-named type alone keeps the diff small.
            let target = sources
                .iter()
                .find(|s| *s != &flat)
                .unwrap_or(&sources[0]);
            let suggestion = format!("{regen_cmd} --rename {target}=<GlyphName>");
            return Err(GenError::NameCollision {
                flat,
                sources,
                source_label: source_label.to_string(),
                suggestion,
            });
        }
    }
    Ok(())
}

/// Format `--rename` pairs back into the recorded command, so `glyph regen`
/// replays the developer's choice instead of failing on the collision again.
fn rename_flags(renames: &Renames) -> String {
    renames
        .iter()
        .map(|(k, v)| format!(" --rename {k}={v}"))
        .collect()
}

/// The artifact one `gen` run read, and which generator read it.
///
/// This is what the `GENERATED_FROM` edge points at (R5), so it is the file
/// whose bytes were actually hashed rather than the argument the user typed:
/// `glyph gen dts stripe` reads a declaration file out of `node_modules`, and a
/// record naming `stripe` would name something no later run could re-read and
/// compare.
///
/// **What the hash covers is the artifact named here and nothing else.** For
/// `openapi` that is the whole input. For `dts` and `zod` the helper follows
/// references out of the entry file, and those files are not covered, so a
/// caller reading "unchanged" learns that this artifact is unchanged and never
/// that the generated Glyph is still what a fresh run would write.
struct SourceArtifact {
    /// `openapi`, `dts` or `zod`.
    target: &'static str,
    /// The artifact's path, as the record will spell it.
    path: String,
    /// [`content_hash`] of its bytes at generation time.
    hash: String,
}

impl SourceArtifact {
    /// For a generator that already holds the bytes it read. `spelled` is
    /// the source as the record names it: a package specifier with its
    /// installed version, or a path as given, relative to the project root
    /// (G782).
    fn of(target: &'static str, spelled: &str, bytes: &[u8]) -> SourceArtifact {
        SourceArtifact {
            target,
            path: spelled.to_string(),
            hash: content_hash(bytes),
        }
    }

    /// For a generator whose helper read the file, so the bytes have to be read
    /// again here. A failure is reported rather than recorded as an absent
    /// hash: a record with no hash cannot answer the question it exists for,
    /// and writing one would put a file on disk that claims a provenance edge
    /// nobody can check.
    fn read(target: &'static str, path: &Path, spelled: &str) -> Result<SourceArtifact, GenError> {
        let bytes = std::fs::read(path).map_err(|e| GenError::Read {
            path: path.to_path_buf(),
            source: e,
        })?;
        Ok(SourceArtifact::of(target, spelled, &bytes))
    }
}

/// Turn a schema map into a formatted, self-validated `.glyph` file on disk.
/// Shared by `glyph gen openapi` and `glyph gen dts` — both reduce to a JSON
/// Schema `definitions` map, so both flow through the one mapper. `imports` and
/// `trailer` carry optional client/handler code emitted alongside the types.
#[allow(clippy::too_many_arguments)]
fn render_and_write(
    mut gen: Generator,
    schemas: Vec<(String, Value)>,
    module_name: String,
    source_label: String,
    regen_cmd: String,
    imports: String,
    trailer: String,
    out_dir: &Path,
    renames: &Renames,
    source: &SourceArtifact,
) -> Result<GenReport, GenError> {
    let module_name = &module_name;
    // The uniqueness check belongs *here*, on the names about to be written.
    // The `.d.ts` reader has its own check, but it runs on the dotted source
    // identity (`Tokens.List`), where distinct types are still distinct; the
    // flattening that can merge them happens after, in this process. Checking
    // upstream of the only step that creates duplicates is how `gen` came to
    // report success for a file that could not compile.
    let schemas = apply_renames(schemas, renames);
    check_name_collisions(&schemas, &source_label, &regen_cmd)?;
    let body = gen.emit_module(module_name, &source_label, &regen_cmd, schemas, &imports, &trailer);

    // Canonicalize + self-validate: parse the generated source and reprint it.
    let module = glyph_parser::parse(&body).map_err(|e| GenError::GeneratedInvalid {
        reason: format!("{e:?}"),
        source_text: body.clone(),
    })?;

    // R5. Record what generated each declaration, now that there is a parse to
    // read the declarations off. Taking the list from the emitted tree rather
    // than from `schemas` is what keeps it exact: `--client` and `--handlers`
    // add functions this map never held, and a record listing the types alone
    // would report absence for a declaration this very run wrote.
    let record = Record {
        target: source.target.to_string(),
        source: source.path.clone(),
        source_hash: source.hash.clone(),
        entities: generated_entities(&module, module_name),
    };
    let body = with_record(&body, &record.render())?;
    let (parsed, comments) = glyph_parser::parse_with_comments(&body);
    let module = parsed.map_err(|e| GenError::GeneratedInvalid {
        reason: format!("the generation record did not parse back ({e:?})"),
        source_text: body.clone(),
    })?;
    // The generator writes its comments where the layout places them, so a
    // refusal here is the generator's bug, reported with the text it wrote.
    let formatted = glyph_formatter::format_module(&module, &comments, &body).map_err(|r| {
        GenError::GeneratedInvalid {
            reason: format!("glyph fmt refuses the generated module ({r})"),
            source_text: body.clone(),
        }
    })?;

    std::fs::create_dir_all(out_dir).map_err(|e| GenError::Write {
        path: out_dir.to_path_buf(),
        source: e,
    })?;
    let out_file = out_dir.join(format!("{module_name}.glyph"));
    std::fs::write(&out_file, &formatted).map_err(|e| GenError::Write {
        path: out_file.clone(),
        source: e,
    })?;

    Ok(GenReport {
        out_file,
        type_count: gen.type_count,
        notes: gen.notes,
    })
}

/// Every entity one `gen` run wrote, as `module::name`.
///
/// Top-level declarations and the variants of the tagged unions among them.
/// A variant is separately addressable (`glyph_references` answers for
/// `kinds::Open`), and the next run overwrites it exactly as it overwrites the
/// declaration around it, so leaving variants out would answer "nothing
/// generated this" about something this run generated.
///
/// `import` declarations are not entities: an import binds a name another
/// module declares, and the declaration it points at is a different node.
fn generated_entities(module: &glyph_ast::Module, module_name: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut push = |name: &str| out.push(format!("{module_name}::{name}"));
    for decl in &module.items {
        match decl {
            glyph_ast::Decl::Fn(d) => push(&d.name),
            glyph_ast::Decl::Const(d) => push(&d.name),
            glyph_ast::Decl::Component(d) => push(&d.name),
            glyph_ast::Decl::Interface(d) => push(&d.name),
            glyph_ast::Decl::Type(d) => {
                push(&d.name);
                if let glyph_ast::TypeExpr::Union { variants, .. } = &d.body {
                    for variant in variants {
                        push(&variant.name);
                    }
                }
            }
            glyph_ast::Decl::Import(_) => {}
        }
    }
    out
}

/// Splice the generation record into the file's header, immediately below the
/// prose that already names the source.
///
/// The two belong together: one sentence for a person, the same fact in a form
/// a program can read. The insertion point is the end of the contiguous `//`
/// run that the prose opens, so it stays correct when the prose is reworded.
/// A body with no prose header is a generator bug rather than a file to write
/// without a record, because a generated file that carries no record is
/// indistinguishable from a hand-written one.
fn with_record(body: &str, record: &str) -> Result<String, GenError> {
    const ANCHOR: &str = "// Generated from ";
    let start = body.find(ANCHOR).ok_or_else(|| GenError::GeneratedInvalid {
        reason: "internal: the generated body carries no `// Generated from` header, so there is \
                 nowhere to record what generated it"
            .to_string(),
        source_text: body.to_string(),
    })?;
    let mut at = start;
    for line in body[start..].split_inclusive('\n') {
        if !line.starts_with("//") {
            break;
        }
        at += line.len();
    }
    Ok(format!("{}{record}{}", &body[..at], &body[at..]))
}

/// A path as a generated file spells it (G782): as given when it is relative,
/// and relative to the directory `gen` runs from, the project root, when it is
/// an absolute path below it. A generated file is committed and compared
/// byte for byte by `glyph regen`, so it holds no path that names the machine
/// it was written on. An absolute path outside the project stays as given:
/// there is no relative spelling of it that a later run could resolve.
fn as_given(path: &Path) -> String {
    if path.is_absolute() {
        if let Ok(cwd) = std::env::current_dir() {
            let canonical = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
            if let Ok(rel) = canonical(path).strip_prefix(canonical(&cwd)) {
                let rel = rel.display().to_string();
                return if rel.is_empty() { ".".to_string() } else { rel };
            }
        }
    }
    path.display().to_string()
}

/// An installed package as a generated file names its source (G782): the
/// specifier with the version `node_modules` holds, `@electric-sql/pglite@0.6.4`.
/// The resolved path of its entry file names a directory on one machine, and
/// the version is what says which declarations were read. A package whose
/// manifest has no version is named by its specifier alone.
fn package_spelled(pkg: &str) -> String {
    let version = std::env::current_dir()
        .ok()
        .and_then(|cwd| crate::runtime::find_project_node_modules(&cwd))
        .and_then(|nm| std::fs::read_to_string(nm.join(pkg).join("package.json")).ok())
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|m| m.get("version").and_then(Value::as_str).map(str::to_string));
    match version {
        Some(v) => glyph_lsp::generated::package_spec(pkg, &v),
        None => pkg.to_string(),
    }
}

fn stem_of(path: &Path) -> &str {
    // Strip a compound extension like `.d.ts` down to the base name.
    let mut stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("generated");
    if let Some(inner) = Path::new(stem).file_stem().and_then(|s| s.to_str()) {
        // `user.d` -> `user`
        stem = inner;
    }
    stem
}

/// The node helper that reads a `.d.ts` and prints a JSON Schema `definitions`
/// map. Bundled into the binary; written to a temp file at run time.
const TS_TO_SCHEMA: &str = include_str!("../../../runtime/tools/ts-to-schema.mjs");

/// Generate Glyph types from a TypeScript `.d.ts`, given either a declaration
/// **file** or an installed **package name**.
///
/// If `target` is an existing file it is read directly. Otherwise it is treated
/// as an installed npm package name (`stripe`, `@scope/pkg`): the package's own
/// `.d.ts` entry is resolved out of the project's `node_modules` (Phase 2 of the
/// interop work, the committed opt-in materialization). Either way the resolved
/// declarations flow through the same node helper and mapper as `gen openapi`.
/// `node` must be on PATH and the `typescript` package resolvable.
pub fn dts(target: &Path, out_dir: &Path, renames: &Renames) -> Result<GenReport, GenError> {
    // A path that exists as a file is a literal `.d.ts`; anything else is read
    // as a package name and resolved from `node_modules`. This keeps the
    // original file-path behavior byte-identical and adds package resolution
    // only for arguments that are not files.
    if target.is_file() {
        let module_name = sanitize_module(stem_of(target));
        let source_label = as_given(target);
        let regen = format!(
            "glyph gen dts {source_label} --out {}{}",
            as_given(out_dir),
            rename_flags(renames)
        );
        // A file inside `node_modules/<package>/` still has a package to anchor
        // a class to; a file anywhere else does not, and a class in it is noted.
        let package = package_of_dts_path(target);
        return dts_from_file(target, module_name, source_label, regen, package, out_dir, renames);
    }

    let pkg = target.to_string_lossy().into_owned();
    let resolved = resolve_package_dts(&pkg)?;
    let module_name = sanitize_module(package_module_name(&pkg));
    let source_label = package_spelled(&pkg);
    let regen = format!(
        "glyph gen dts {pkg} --out {}{}",
        as_given(out_dir),
        rename_flags(renames)
    );
    dts_from_file(&resolved, module_name, source_label, regen, Some(pkg), out_dir, renames)
}

/// The package a `.d.ts` path belongs to, read off its `node_modules/<name>`
/// (or `node_modules/@scope/<name>`) segment; `None` for a file outside any
/// package. This is the specifier a class declared in the file is anchored
/// with (`extern_ts("import('<name>').X")`), so it has to be the name `tsc`
/// resolves, which is the directory under `node_modules`, not the file.
fn package_of_dts_path(path: &Path) -> Option<String> {
    let parts: Vec<&str> = path
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => s.to_str(),
            _ => None,
        })
        .collect();
    let at = parts.iter().rposition(|p| *p == "node_modules")?;
    let name = parts.get(at + 1)?;
    if name.starts_with('@') {
        let inner = parts.get(at + 2)?;
        return Some(format!("{name}/{inner}"));
    }
    Some((*name).to_string())
}

/// The shared core: run the TypeScript-to-JSON-Schema helper on a resolved
/// `.d.ts` and render the committed Glyph types. `package` is the specifier a
/// class the file declares is anchored to; `None` when the file was read from
/// outside any package.
#[allow(clippy::too_many_arguments)]
fn dts_from_file(
    dts_path: &Path,
    module_name: String,
    source_label: String,
    regen: String,
    package: Option<String>,
    out_dir: &Path,
    renames: &Renames,
) -> Result<GenReport, GenError> {
    let extra: Vec<&str> = package.iter().map(String::as_str).collect();
    let doc = match run_helper(TS_TO_SCHEMA, "glyph-ts-to-schema", "node", dts_path, &extra) {
        HelperOutcome::Ok(v) => v,
        HelperOutcome::RunnerMissing => return Err(GenError::NodeMissing),
        HelperOutcome::Exit(stderr) => {
            if stderr.contains("GLYPH_GEN_NO_TYPESCRIPT") {
                return Err(GenError::TypescriptMissing);
            }
            if stderr.contains("GLYPH_GEN_TS_UNSUPPORTED") {
                return Err(GenError::TypescriptUnsupported);
            }
            return Err(GenError::Helper { msg: stderr });
        }
        HelperOutcome::Io(msg) => return Err(GenError::Helper { msg }),
    };
    let schemas = locate_schemas(&doc).ok_or_else(|| GenError::NoSchemas {
        path: dts_path.to_path_buf(),
    })?;

    let mut warnings = helper_warnings(&doc);
    let source = SourceArtifact::read("dts", dts_path, &source_label)?;
    let unanchored = helper_unanchored_classes(&doc);
    if package.is_none() {
        for name in unanchored.keys() {
            warnings.push(format!(
                "`{name}` is a class declared by this `.d.ts`, and a class is anchored through the package entry that exports it (`extern_ts(\"import('<package>').{name}\")`); this file was read by path, outside any package, so there is no specifier to write and a reference to it is written as `unknown` (D101). Run `glyph gen dts <package>` on the installed package to anchor it, or reference the class through the package directly."
            ));
        }
    }
    if unanchored.values().any(|u| matches!(u, Unanchored::NoChecker)) {
        warnings.push(
            "the TypeScript in use is the native API, which has no checker, so every class is written as `unknown` (D101); install the `typescript` package (5.x or 6.x) where `gen` can resolve it to anchor them".to_string(),
        );
    }
    let generator = Generator {
        extern_package: package,
        host_arity: helper_host_arity(&doc),
        unanchored_classes: unanchored,
        ..Generator::default()
    };
    let mut report = render_and_write(
        generator,
        schemas,
        module_name,
        source_label,
        regen,
        String::new(),
        String::new(),
        out_dir,
        renames,
        &source,
    )?;
    // Surface the reader's warnings (e.g. a same-named type in two files, which
    // first-wins would silently bind to the wrong shape) as gen notes.
    report.notes.splice(0..0, warnings);
    Ok(report)
}

/// The reader's `host_arity`: each host type the source referenced at an
/// arity the reader's host list does not carry, with the arity it does. The
/// generator writes those references as `unknown` (D101) and says why.
fn helper_host_arity(doc: &Value) -> std::collections::BTreeMap<String, usize> {
    doc.get("host_arity")
        .and_then(|v| v.as_object())
        .map(|m| {
            m.iter()
                .filter_map(|(k, v)| Some((k.clone(), usize::try_from(v.as_u64()?).ok()?)))
                .collect()
        })
        .unwrap_or_default()
}

/// Why a class the `.d.ts` declares was not anchored (D101).
#[derive(Debug, Clone)]
enum Unanchored {
    /// No public entry of the package exports it; `file` is where it is
    /// declared, relative to the package directory.
    Unexported { file: Option<String> },
    /// The file was read by path, outside any package.
    NoPackage,
    /// The TypeScript in use offers no checker to find the export with.
    NoChecker,
}

/// The reader's `unanchored_classes`, keyed by Glyph name.
fn helper_unanchored_classes(doc: &Value) -> std::collections::BTreeMap<String, Unanchored> {
    let Some(m) = doc.get("unanchored_classes").and_then(|v| v.as_object()) else {
        return Default::default();
    };
    m.iter()
        .map(|(name, why)| {
            let file = why.get("file").and_then(Value::as_str).map(str::to_string);
            let kind = match why.get("kind").and_then(Value::as_str) {
                Some("no-package") => Unanchored::NoPackage,
                Some("no-checker") => Unanchored::NoChecker,
                _ => Unanchored::Unexported { file },
            };
            (sanitize_type(name), kind)
        })
        .collect()
}

/// The reader's `warnings` (name collisions across reachable files, etc.),
/// surfaced to the user as `glyph gen` notes.
fn helper_warnings(doc: &Value) -> Vec<String> {
    doc.get("warnings")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|w| w.as_str().map(String::from)).collect())
        .unwrap_or_default()
}

/// The module name a package materializes into: the last path segment, so
/// `@scope/pkg` becomes `pkg` and `stripe` stays `stripe`.
fn package_module_name(pkg: &str) -> &str {
    pkg.rsplit('/').next().unwrap_or(pkg)
}

/// Resolve an installed package's TypeScript declaration entry from the
/// project's `node_modules`. Reads the package's `package.json` for its `types`
/// / `typings` entry (or the `types` condition under `exports["."]`), falling
/// back to a top-level `index.d.ts`. Returns a helpful error at each step so a
/// missing package, a missing `node_modules`, or a package that ships no types
/// is diagnosable rather than a bare "no such file".
fn resolve_package_dts(pkg: &str) -> Result<PathBuf, GenError> {
    resolve_package_entry(pkg, PackageEntry::Types, "a path to a `.d.ts` file")
}

/// Resolve an installed package's runtime module entry (for `gen zod`, which
/// executes the module to read its exported schema values).
fn resolve_package_zod_module(pkg: &str) -> Result<PathBuf, GenError> {
    resolve_package_entry(pkg, PackageEntry::Runtime, "a path to a `.ts` schema file")
}

/// Find the project's `node_modules` from the current directory and resolve the
/// requested entry of `pkg` within it. `alt` names the file-path alternative for
/// the "no node_modules" hint, so each caller points at the right form.
fn resolve_package_entry(pkg: &str, kind: PackageEntry, alt: &str) -> Result<PathBuf, GenError> {
    let cwd = std::env::current_dir().map_err(|e| GenError::PackageNotResolved {
        pkg: pkg.to_string(),
        reason: format!("cannot read the current directory: {e}"),
    })?;
    let node_modules =
        crate::runtime::find_project_node_modules(&cwd).ok_or_else(|| GenError::PackageNotResolved {
            pkg: pkg.to_string(),
            reason: format!(
                "no `node_modules` found in this project. Install the package first \
                 (`npm install`), or pass {alt} instead of a package name."
            ),
        })?;
    resolve_package_entry_in(pkg, &node_modules, kind)
}

/// A specific, actionable message for a package that declares no entry of
/// this kind and has no conventional fallback file.
fn no_entry_reason(kind: PackageEntry) -> &'static str {
    match kind {
        PackageEntry::Types => {
            "the package declares no types (`types`/`typings` in package.json) and has no \
             top-level `index.d.ts`. It may ship no TypeScript types, or need its \
             `@types/...` companion installed and passed instead."
        }
        PackageEntry::Runtime => {
            "the package declares no runtime entry (`main`/`module` in package.json) and has \
             no top-level `index.js`, so there is no module to execute for its zod schemas."
        }
    }
}

/// Read a package.json's declaration-file entry. Kept as a named helper for the
/// unit tests that pin the common package.json shapes.
#[cfg(test)]
fn package_types_entry(manifest: &Value) -> Option<String> {
    PackageEntry::Types.entry_of(manifest)
}

/// Resolve one entry of an installed package within a specific `node_modules`.
/// Split from the cwd-based wrappers so the manifest reading is testable without
/// touching the process working directory.
fn resolve_package_entry_in(
    pkg: &str,
    node_modules: &Path,
    kind: PackageEntry,
) -> Result<PathBuf, GenError> {
    // `join` on a scoped name (`@scope/pkg`) descends the two segments correctly.
    let pkg_dir = node_modules.join(pkg);
    let manifest_path = pkg_dir.join("package.json");
    let manifest_text =
        std::fs::read_to_string(&manifest_path).map_err(|_| GenError::PackageNotResolved {
            pkg: pkg.to_string(),
            reason: format!(
                "not installed: {} does not exist. Run `npm install {pkg}` first.",
                manifest_path.display()
            ),
        })?;
    let manifest: Value =
        serde_json::from_str(&manifest_text).map_err(|e| GenError::PackageNotResolved {
            pkg: pkg.to_string(),
            reason: format!("{} is not valid JSON: {e}", manifest_path.display()),
        })?;

    let rel = kind.entry_of(&manifest).or_else(|| {
        let fallback = kind.fallback();
        pkg_dir.join(fallback).is_file().then(|| fallback.to_string())
    });
    let Some(rel) = rel else {
        return Err(GenError::PackageNotResolved {
            pkg: pkg.to_string(),
            reason: no_entry_reason(kind).to_string(),
        });
    };

    let entry = pkg_dir.join(&rel);
    if !entry.is_file() {
        return Err(GenError::PackageNotResolved {
            pkg: pkg.to_string(),
            reason: format!(
                "package.json points its entry at `{rel}`, but {} does not exist.",
                entry.display()
            ),
        });
    }
    Ok(entry)
}

/// Test-facing alias kept stable for the dts resolution unit tests.
#[cfg(test)]
fn resolve_package_dts_in(pkg: &str, node_modules: &Path) -> Result<PathBuf, GenError> {
    resolve_package_entry_in(pkg, node_modules, PackageEntry::Types)
}

/// The `tsx` helper that executes a module of zod schemas and prints a JSON
/// Schema `definitions` map. Bundled into the binary.
const ZOD_TO_SCHEMA: &str = include_str!("../../../runtime/tools/zod-to-schema.mjs");

/// Generate Glyph types from a module of zod schemas, given either a TypeScript
/// **file** or an installed **package name** that exports zod schemas.
///
/// A path that exists as a file is executed directly; anything else is resolved
/// as an installed package (its runtime entry from `node_modules`). Runs a
/// bundled `tsx` helper that imports the module (a zod schema is a runtime value,
/// so the module is executed), converts each exported schema to JSON Schema, and
/// feeds the same mapper as `gen openapi`/`dts`. `tsx` must be on PATH and `zod`
/// resolvable from the module's project.
pub fn zod(target: &Path, out_dir: &Path, renames: &Renames) -> Result<GenReport, GenError> {
    if target.is_file() {
        let module_name = sanitize_module(stem_of(target));
        let source_label = as_given(target);
        let regen = format!(
            "glyph gen zod {source_label} --out {}{}",
            as_given(out_dir),
            rename_flags(renames)
        );
        return zod_from_module(target, module_name, source_label, regen, out_dir, renames);
    }

    let pkg = target.to_string_lossy().into_owned();
    let resolved = resolve_package_zod_module(&pkg)?;
    let module_name = sanitize_module(package_module_name(&pkg));
    let source_label = package_spelled(&pkg);
    let regen = format!(
        "glyph gen zod {pkg} --out {}{}",
        as_given(out_dir),
        rename_flags(renames)
    );
    zod_from_module(&resolved, module_name, source_label, regen, out_dir, renames)
}

/// The shared core: run the zod-to-JSON-Schema helper on a resolved module and
/// render the committed Glyph types.
fn zod_from_module(
    file: &Path,
    module_name: String,
    source_label: String,
    regen: String,
    out_dir: &Path,
    renames: &Renames,
) -> Result<GenReport, GenError> {
    let doc = match run_helper(ZOD_TO_SCHEMA, "glyph-zod-to-schema", "tsx", file, &[]) {
        HelperOutcome::Ok(v) => v,
        HelperOutcome::RunnerMissing => return Err(GenError::TsxMissing),
        HelperOutcome::Exit(stderr) => {
            if stderr.contains("GLYPH_GEN_NO_ZOD") {
                return Err(GenError::ZodMissing);
            }
            if stderr.contains("GLYPH_GEN_ZOD_UNSUPPORTED") {
                return Err(GenError::ZodUnsupported);
            }
            return Err(GenError::Helper { msg: stderr });
        }
        HelperOutcome::Io(msg) => return Err(GenError::Helper { msg }),
    };
    let schemas = locate_schemas(&doc).ok_or_else(|| GenError::NoSchemas {
        path: file.to_path_buf(),
    })?;

    let source = SourceArtifact::read("zod", file, &source_label)?;
    render_and_write(
        Generator::default(),
        schemas,
        module_name,
        source_label,
        regen,
        String::new(),
        String::new(),
        out_dir,
        renames,
        &source,
    )
}

/// The result of running a bundled node/tsx helper that prints JSON to stdout.
enum HelperOutcome {
    Ok(Value),
    /// The runner (`node`/`tsx`) was not found on PATH.
    RunnerMissing,
    /// The helper exited non-zero; carries its trimmed stderr (which may hold a
    /// `GLYPH_GEN_*` sentinel the caller maps to a specific diagnostic).
    Exit(String),
    /// A local failure: could not write the helper, spawn it, or parse its JSON.
    Io(String),
}

/// Write `script` to a temp file, run it with `runner <script> <arg>`, and parse
/// its stdout as JSON. NODE_PATH is set to the global module root so a global
/// install of the helper's dependency is resolvable.
/// A unique path for one helper invocation.
///
/// The NODE_PATH a helper runs with: the caller's own entries first, then the
/// global npm root. `None` when there is neither, so the variable stays unset.
fn helper_node_path(
    inherited: Option<std::ffi::OsString>,
    global_root: Option<String>,
) -> Option<std::ffi::OsString> {
    let mut dirs: Vec<std::path::PathBuf> =
        inherited.iter().flat_map(std::env::split_paths).collect();
    if let Some(root) = global_root {
        dirs.push(root.into());
    }
    dirs.retain(|d| !d.as_os_str().is_empty());
    if dirs.is_empty() {
        return None;
    }
    std::env::join_paths(dirs).ok()
}

/// Keyed on the process id *and* a counter. The process id alone is not enough:
/// Rust runs tests as threads in one process, so concurrent calls shared a file
/// and the first to finish deleted it out from under the next.
fn helper_temp_path(name: &str) -> std::path::PathBuf {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    std::env::temp_dir().join(format!("{name}-{}-{seq}.mjs", std::process::id()))
}

fn run_helper(script: &str, name: &str, runner: &str, arg: &Path, extra: &[&str]) -> HelperOutcome {
    // The process id alone is not unique enough. Rust runs tests as threads in
    // one process, so two concurrent `gen` calls named the same file, and the
    // first to finish deleted it while the second was still starting node:
    // `Cannot find module '/tmp/glyph-ts-to-schema-4630.mjs'`. A counter makes
    // the name unique per call, which is what the path always needed to be.
    let helper = helper_temp_path(name);
    if let Err(e) = std::fs::write(&helper, script) {
        return HelperOutcome::Io(format!("cannot write helper: {e}"));
    }

    let global_root = std::process::Command::new("npm")
        .args(["root", "-g"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());

    // The global root is added after any NODE_PATH the caller already set,
    // never in place of it. Replacing it hid a TypeScript the caller had
    // pointed node at, and the helper reported none installed (G290).
    let mut cmd = std::process::Command::new(runner);
    cmd.arg(&helper).arg(arg).args(extra);
    if let Some(node_path) = helper_node_path(std::env::var_os("NODE_PATH"), global_root) {
        cmd.env("NODE_PATH", node_path);
    }
    let output = cmd.output();
    let _ = std::fs::remove_file(&helper);

    match output {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => HelperOutcome::RunnerMissing,
        Err(e) => HelperOutcome::Io(format!("failed to run {runner}: {e}")),
        Ok(o) if !o.status.success() => {
            HelperOutcome::Exit(String::from_utf8_lossy(&o.stderr).trim().to_string())
        }
        // Empty stdout is never a valid result. Route it through `Exit` so the
        // caller's marker checks (GLYPH_GEN_NO_TYPESCRIPT and friends) still run:
        // a helper that reports a missing toolchain and then exits 0 would
        // otherwise surface as "did not emit valid JSON", which names the symptom
        // and hides the cause. CI hit exactly that.
        Ok(o) if o.stdout.iter().all(u8::is_ascii_whitespace) => {
            HelperOutcome::Exit(String::from_utf8_lossy(&o.stderr).trim().to_string())
        }
        Ok(o) => match serde_json::from_slice(&o.stdout) {
            Ok(v) => HelperOutcome::Ok(v),
            Err(e) => HelperOutcome::Io(format!("helper did not emit valid JSON: {e}")),
        },
    }
}

/// Parse a spec as JSON first, then YAML. OpenAPI ships as both.
fn parse_doc(raw: &str) -> Result<Value, String> {
    if let Ok(v) = serde_json::from_str::<Value>(raw) {
        return Ok(v);
    }
    serde_yaml::from_str::<Value>(raw).map_err(|e| e.to_string())
}

/// Find the schema map: OpenAPI 3 `components.schemas`, Swagger 2 `definitions`,
/// JSON Schema `$defs`/`definitions`, or a single top-level object schema.
fn locate_schemas(doc: &Value) -> Option<Vec<(String, Value)>> {
    let candidates = [
        doc.get("components").and_then(|c| c.get("schemas")),
        doc.get("definitions"),
        doc.get("$defs"),
    ];
    for c in candidates.into_iter().flatten() {
        if let Some(obj) = c.as_object() {
            if !obj.is_empty() {
                return Some(obj.iter().map(|(k, v)| (k.clone(), v.clone())).collect());
            }
        }
    }
    // A bare JSON Schema document: `{ "title": "Pet", "type": "object", ... }`.
    if doc.get("type").and_then(|t| t.as_str()) == Some("object") && doc.get("properties").is_some()
    {
        let name = doc
            .get("title")
            .and_then(|t| t.as_str())
            .unwrap_or("Root")
            .to_string();
        return Some(vec![(name, doc.clone())]);
    }
    None
}

#[derive(Default)]
struct Generator {
    type_count: usize,
    notes: Vec<String>,
    /// Set when a discriminated union generated a `parse_*` dispatcher, so the
    /// module gets the `discriminant`/`Option`/`Result` imports it needs.
    needs_discriminated_imports: bool,
    /// The npm specifier a class declared by the `.d.ts` is anchored to
    /// (`extern_ts("import('<package>').X")`). `None` for `gen openapi`, and
    /// for a `.d.ts` read by a path outside any package, where a class cannot
    /// be anchored and is noted instead.
    extern_package: Option<String>,
    /// The Glyph names this module writes a declaration for, set before the
    /// first type is rendered. A `$ref` to any other name is replaced by
    /// `unknown` (D101), so no generated file names what it never declares.
    /// `None` only for a renderer called outside a module (unit tests).
    written: Option<std::collections::HashSet<String>>,
    /// The D101 replacements made since the last declaration was finished:
    /// where, the source type, and why. Each becomes a comment above its
    /// declaration and a note.
    replaced: Vec<Replacement>,
    /// Host types the `.d.ts` reader knows, keyed by source name, for each one
    /// the source referenced at another arity: the arity the reader knows.
    host_arity: std::collections::BTreeMap<String, usize>,
    /// Classes the `.d.ts` declares that no public entry anchors, by Glyph
    /// name, with why. A reference to one is `unknown` (D101) for that reason.
    unanchored_classes: std::collections::BTreeMap<String, Unanchored>,
}

/// One D101 replacement: the field or alias `at`, written `unknown` in place
/// of the source type `source`, for `reason`.
struct Replacement {
    at: String,
    source: String,
    reason: String,
}

/// TypeScript's built-in utility types. The generator does not evaluate them,
/// so a reference to one is replaced by `unknown` with this reason.
const TS_UTILITY_TYPES: &[&str] = &[
    "Awaited",
    "Capitalize",
    "ConstructorParameters",
    "Exclude",
    "Extract",
    "InstanceType",
    "Lowercase",
    "NonNullable",
    "Omit",
    "OmitThisParameter",
    "Parameters",
    "Partial",
    "Pick",
    "Readonly",
    "Required",
    "ReturnType",
    "ThisParameterType",
    "Uncapitalize",
    "Uppercase",
];

impl Generator {
    fn note(&mut self, msg: impl Into<String>) {
        self.notes.push(msg.into());
    }

    /// Record the names this module writes a declaration for, so a `$ref` to
    /// any other name is replaced by `unknown` (D101). A class with no package
    /// to anchor to is not written, so it is not among them. Idempotent: the
    /// `openapi` path sets it before it renders a client, and `emit_module`
    /// keeps that set.
    fn set_written(&mut self, schemas: &[(String, Value)]) {
        if self.written.is_some() {
            return;
        }
        self.written = Some(schemas.iter().map(|(n, _)| sanitize_type(n)).collect());
    }

    /// True when `$ref` target `name` (sanitized) has no declaration in this
    /// module, so writing it would leave a name nothing declares.
    fn dangles(&self, name: &str) -> bool {
        self.written.as_ref().is_some_and(|w| !w.contains(name))
    }

    /// Why the source type named `raw` cannot be written, for a D101
    /// replacement. `argc` is the number of type arguments the source passes.
    fn dangling_reason(&self, raw: &str, argc: usize) -> String {
        if raw == "Promise" {
            return "`Promise` has no Glyph type: an awaited value is the result of an `async fn` (D40)".to_string();
        }
        if let Some(why) = self.unanchored_classes.get(&sanitize_type(raw)) {
            let pkg = self.extern_package.as_deref().unwrap_or("the package");
            return match why {
                Unanchored::NoPackage => format!(
                    "`{raw}` is a class this `.d.ts` declares, and the file was read outside any package, so there is no specifier to anchor it to"
                ),
                Unanchored::NoChecker => format!(
                    "`{raw}` is a class, and the TypeScript in use offers no checker to find the entry of `{pkg}` that exports it; install the `typescript` package (5.x or 6.x) where `gen` can resolve it"
                ),
                Unanchored::Unexported { file: Some(file) } => {
                    format!("`{raw}` is declared in `{file}`, and no entry of `{pkg}` exports it")
                }
                Unanchored::Unexported { file: None } => format!("no entry of `{pkg}` exports the class `{raw}`"),
            };
        }
        if let Some(known) = self.host_arity.get(raw) {
            return format!(
                "`{raw}` is a host type known here with {known} type argument(s), and the source passes {argc}"
            );
        }
        if TS_UTILITY_TYPES.contains(&raw) {
            return format!("`{raw}` is a TypeScript utility type, and the generator does not evaluate it");
        }
        format!("no file the source reaches declares `{raw}`")
    }

    /// Replace the source type in `schema` at `at` by `unknown` (D101),
    /// recording why, and answer the Glyph type to write: `unknown`.
    fn replace_with_unknown(&mut self, at: &str, schema: &Value, reason: String) -> String {
        self.replaced.push(Replacement {
            at: at.to_string(),
            source: source_type_text(schema),
            reason,
        });
        "unknown".to_string()
    }

    /// The comment lines for every replacement since the last call, one per
    /// replacement, each also pushed as a note. Empty when there were none.
    fn take_replacement_comments(&mut self) -> String {
        let mut out = String::new();
        for r in std::mem::take(&mut self.replaced) {
            out.push_str(&format!(
                "// `{}` is `unknown`: the source type is `{}`, and {}.\n",
                r.at, r.source, r.reason
            ));
            self.notes.push(format!(
                "`{}`: `{}` is written as `unknown` (D101), because {}.",
                r.at, r.source, r.reason
            ));
        }
        out
    }

    /// A `oneOf`/`anyOf` (or a discriminator `mapping`) naming a `$ref` this
    /// module does not declare, as the first such member. A union holding a
    /// member that cannot be written becomes `unknown` as a whole (D101).
    fn dangling_union_member<'v>(&self, schema: &'v Value) -> Option<&'v Value> {
        // Only a discriminated union is written as a union of its `$ref`s;
        // any other `oneOf`/`anyOf` is already `unknown` with a note.
        schema.get("discriminator")?;
        let members = schema
            .get("oneOf")
            .or_else(|| schema.get("anyOf"))
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten();
        let mapped = schema
            .get("discriminator")
            .and_then(|d| d.get("mapping"))
            .and_then(|m| m.as_object())
            .into_iter()
            .flat_map(|m| m.values());
        members.chain(mapped).find(|m| {
            let r = m.as_str().or_else(|| m.get("$ref").and_then(|v| v.as_str()));
            r.is_some_and(|r| self.dangles(&sanitize_type(&ref_name(r))))
        })
    }

    fn emit_module(
        &mut self,
        module_name: &str,
        source_label: &str,
        regen_cmd: &str,
        schemas: Vec<(String, Value)>,
        imports: &str,
        trailer: &str,
    ) -> String {
        // D101: a `$ref` whose target is not among the declarations written
        // here (an aliased or `export * as` re-export the `.d.ts` reader does
        // not follow, `Promise`, a utility type) is written as `unknown`, with
        // a comment above its declaration and a note.
        self.set_written(&schemas);
        // Replacements made while rendering a client or handlers sit above
        // that code, which follows the types.
        let trailer_comments = self.take_replacement_comments();

        // Emit the types into a buffer first: a discriminated union may request
        // extra imports (`discriminant`/`Option`/`Result`) that must appear in
        // the header, which is only known after the types are emitted.
        let mut types_buf = String::new();
        for (raw_name, schema) in &schemas {
            let name = sanitize_type(raw_name);
            let decl = self.emit_type(&name, schema);
            let comments = self.take_replacement_comments();
            if decl.is_empty() {
                // A class with no package to anchor to: noted, not written.
                continue;
            }
            types_buf.push_str(&comments);
            types_buf.push_str(&decl);
            types_buf.push('\n');
            self.type_count += 1;
        }

        let discriminated_imports = if self.needs_discriminated_imports {
            "import std/json { discriminant }\nimport std/option { Some, None }\nimport std/result { Result, Ok, Err }\n"
        } else {
            ""
        };
        let import_block = merge_import_blocks(&[imports, discriminated_imports]);

        let mut out = String::new();
        out.push_str(&format!("module {module_name}\n\n"));
        if !import_block.is_empty() {
            out.push_str(&import_block);
            out.push('\n');
        }
        out.push_str(&format!(
            "// Generated from {source_label}. A record or tagged union below validates\n\
             // through `T.parse(value)` when each of its fields has a runtime check.\n\
             // An `extern_ts` declaration has none. Regenerate with `{regen_cmd}`.\n\n",
        ));
        out.push_str(&types_buf);
        if !trailer.is_empty() {
            out.push_str(&trailer_comments);
            out.push_str(trailer);
        }
        out
    }

    /// Collect every operation in `paths` into a flat, deterministic list, with
    /// deduped function names. Shared by client and handler codegen.
    fn collect_operations(&mut self, paths: Option<&Value>) -> Vec<Op> {
        let Some(obj) = paths.and_then(|p| p.as_object()) else {
            self.note("client/handlers requested but the spec has no `paths`; emitted types only.");
            return Vec::new();
        };

        let mut ops = Vec::new();
        let mut seen_ids: Vec<String> = Vec::new();
        // Deterministic order: paths come from a sorted map already.
        for (path_str, item) in obj {
            let Some(item_obj) = item.as_object() else { continue };
            let shared_params = item_obj.get("parameters");
            for method in ["get", "post", "put", "patch", "delete"] {
                let Some(op) = item_obj.get(method).and_then(|m| m.as_object()) else {
                    continue;
                };
                let verb = if method == "delete" { "del" } else { method };

                let base_id = op
                    .get("operationId")
                    .and_then(|v| v.as_str())
                    .map(sanitize_fn)
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| synth_op_id(method, path_str));
                let mut op_id = base_id.clone();
                let mut n = 2;
                while seen_ids.contains(&op_id) {
                    op_id = format!("{base_id}{n}");
                    n += 1;
                }
                seen_ids.push(op_id.clone());

                let param_defs = self.collect_op_params(op, shared_params);
                let path_params: Vec<(String, String)> = path_param_names(path_str)
                    .into_iter()
                    .filter(|name| is_ident(name))
                    .map(|name| {
                        let ty = param_defs
                            .iter()
                            .find(|(n, _)| n == &name)
                            .map(|(_, t)| t.clone())
                            .unwrap_or_else(|| "string".to_string());
                        (name, ty)
                    })
                    .collect();

                let body_type = if matches!(verb, "post" | "put" | "patch") {
                    self.request_body_type(op)
                } else {
                    None
                };

                ops.push(Op {
                    method: method.to_uppercase(),
                    verb: verb.to_string(),
                    op_id,
                    path: path_str.clone(),
                    path_params,
                    body_type,
                });
            }
            for other in ["head", "options", "trace"] {
                if item_obj.contains_key(other) {
                    self.note(format!("{path_str}: `{other}` operation skipped."));
                }
            }
        }
        ops
    }

    /// Emit a typed client function per operation. Each takes a `base` URL, its
    /// typed path params, and (for post/put/patch) a typed body, and returns
    /// `Result<Response, HttpError>`. The response body is `unknown` by design —
    /// validate it with the matching DTO's `.parse`.
    fn emit_client(&mut self, ops: &[Op]) -> Emitted {
        let mut e = Emitted::default();
        if ops.is_empty() {
            return e;
        }
        for op in ops {
            e.fetch(&op.verb);
            let mut sig = vec!["base: string".to_string()];
            for (name, ty) in &op.path_params {
                sig.push(format!("{name}: {ty}"));
            }
            if let Some(bt) = &op.body_type {
                sig.push(format!("body: {bt}"));
            }
            let names: Vec<String> = op.path_params.iter().map(|(n, _)| n.clone()).collect();
            let url = url_template(&op.path, &names);
            let call_args = match &op.body_type {
                Some(_) => format!("{url}, body"),
                None => url,
            };
            e.body.push_str(&format!(
                "pub async fn {id}({params}) -> Result<Response, HttpError> {{\n  \
                   return await {verb}({call_args})\n}}\n\n",
                id = op.op_id,
                params = sig.join(", "),
                verb = op.verb,
            ));
        }
        e.fetch("Response");
        e.fetch("HttpError");
        e.result("Result");
        e.banner = "// Typed client, one function per operation. Each returns the HTTP\n\
             // Response; validate its `unknown` body with the matching type's\n\
             // `.parse`. `base` is the server origin, e.g. \"http://localhost:8137\"."
            .to_string();
        e
    }

    /// Emit a handler stub per operation plus a `route` dispatcher that matches
    /// method + path (via array patterns over `segments(req)`, so `/tasks/{id}`
    /// binds `id`). Stubs return 501; the user fills them in. When `prefix` is
    /// set (client is also generated into the same module), stubs are named
    /// `handle_<op>` to avoid colliding with the client functions.
    fn emit_handlers(&mut self, ops: &[Op], prefix: bool) -> Emitted {
        let mut e = Emitted::default();
        if ops.is_empty() {
            return e;
        }
        let name_of = |op: &Op| {
            if prefix {
                format!("handle_{}", op.op_id)
            } else {
                op.op_id.clone()
            }
        };

        // One handler stub per operation.
        for op in ops {
            let mut sig = vec!["req: Request".to_string()];
            for (name, _) in &op.path_params {
                // Path segments arrive as strings from the router.
                sig.push(format!("{name}: string"));
            }
            let hint = match &op.body_type {
                Some(bt) => format!(
                    "  // Validate the body: match {bt}.parse(req.body) {{ Ok(input) => ..., Err(issues) => ... }}\n"
                ),
                None => String::new(),
            };
            e.body.push_str(&format!(
                "// TODO: implement ({method} {path}).\nfn {name}({params}) -> Result<Response, string> {{\n{hint}  \
                   return Ok(json(501, {{ error: \"not implemented\" }}))\n}}\n\n",
                method = op.method,
                path = op.path,
                name = name_of(op),
                params = sig.join(", "),
            ));
        }

        // The router: match method, then path segments.
        let mut methods: Vec<String> = Vec::new();
        for op in ops {
            if !methods.contains(&op.method) {
                methods.push(op.method.clone());
            }
        }
        let mut router = String::from("pub fn route(req: Request) -> Result<Response, string> {\n  return match req.method {\n");
        for m in &methods {
            router.push_str(&format!("    \"{m}\" => match segments(req) {{\n"));
            for op in ops.iter().filter(|o| &o.method == m) {
                let pat = segment_pattern(&op.path, &op.path_params);
                let args: Vec<String> = std::iter::once("req".to_string())
                    .chain(op.path_params.iter().map(|(n, _)| n.clone()))
                    .collect();
                router.push_str(&format!(
                    "      {pat} => {name}({args}),\n",
                    name = name_of(op),
                    args = args.join(", "),
                ));
            }
            router.push_str("      else => Ok(json(404, { error: \"not found\" })),\n    },\n");
        }
        router.push_str("    else => Ok(json(405, { error: \"method not allowed\" })),\n  }\n}\n");
        e.body.push_str(&router);

        e.http("Request");
        e.http("Response");
        e.http("json");
        e.http("segments");
        e.result("Result");
        e.result("Ok");
        e.banner =
            "// Server handlers. Each stub returns 501 — fill it in. `route` dispatches\n\
             // by method and path; wire it up with `await serve(PORT, route)` in main."
                .to_string();
        e
    }

    /// Collect `(name, glyph_type)` for an operation's path parameters, merging
    /// path-item-level and operation-level `parameters` (only `in: path`).
    fn collect_op_params(
        &mut self,
        op: &serde_json::Map<String, Value>,
        shared: Option<&Value>,
    ) -> Vec<(String, String)> {
        let mut out = Vec::new();
        let lists = [shared, op.get("parameters")];
        for list in lists.into_iter().flatten() {
            let Some(arr) = list.as_array() else { continue };
            for p in arr {
                if p.get("in").and_then(|v| v.as_str()) != Some("path") {
                    continue;
                }
                let Some(name) = p.get("name").and_then(|v| v.as_str()) else {
                    continue;
                };
                let ty = match p.get("schema") {
                    Some(s) => self.type_ref(&format!("param {name}"), s),
                    None => "string".to_string(),
                };
                out.push((name.to_string(), ty));
            }
        }
        out
    }

    /// The Glyph type of an operation's JSON request body, if any.
    fn request_body_type(&mut self, op: &serde_json::Map<String, Value>) -> Option<String> {
        let schema = op
            .get("requestBody")?
            .get("content")?
            .get("application/json")?
            .get("schema")?;
        Some(self.type_ref("request body", schema))
    }

    /// A discriminated `oneOf`/`anyOf` (an OpenAPI `discriminator`) → a Glyph
    /// tagged union of the `$ref` variants plus a generated `parse_<Name>`
    /// dispatcher that reads the discriminator property and validates into the
    /// right variant. Glyph has no native discriminated-union type (its unions
    /// tag by constructor name, not an arbitrary property), so the generated
    /// parser bridges the wire object (`{ "kind": "cat", ... }`) to the tagged
    /// union. Returns `None` when the schema is not a discriminated union of
    /// `$ref`s, so the caller falls back.
    fn try_discriminated_union(&mut self, name: &str, schema: &Value) -> Option<String> {
        let disc = schema.get("discriminator")?;
        let prop = disc.get("propertyName").and_then(|v| v.as_str())?;
        let members = schema
            .get("oneOf")
            .or_else(|| schema.get("anyOf"))
            .and_then(|v| v.as_array())?;

        // (discriminator value, variant record type name), from the explicit
        // `mapping` or, absent one, each member `$ref`'s name as the value.
        let mut variants: Vec<(String, String)> = Vec::new();
        if let Some(mapping) = disc.get("mapping").and_then(|m| m.as_object()) {
            for (value, ref_val) in mapping {
                if let Some(r) = ref_val.as_str() {
                    variants.push((value.clone(), sanitize_type(&ref_name(r))));
                }
            }
        } else {
            for m in members {
                let r = m.get("$ref").and_then(|v| v.as_str())?;
                let rn = sanitize_type(&ref_name(r));
                variants.push((rn.clone(), rn));
            }
        }
        if variants.is_empty() {
            return None;
        }

        self.needs_discriminated_imports = true;

        // Union arms (one per distinct variant type). The constructor is
        // `<Name><Variant>` so it never collides with the record type.
        let mut seen_ctor: Vec<String> = Vec::new();
        let mut union_arms = String::new();
        for (_, rn) in &variants {
            let ctor = format!("{name}{rn}");
            if seen_ctor.contains(&ctor) {
                continue;
            }
            seen_ctor.push(ctor.clone());
            union_arms.push_str(&format!("  | {ctor}({rn})\n"));
        }

        // Dispatcher arms, one per discriminator value.
        let mut arms = String::new();
        let mut seen_val: Vec<String> = Vec::new();
        for (value, rn) in &variants {
            if seen_val.contains(value) {
                continue;
            }
            seen_val.push(value.clone());
            let ctor = format!("{name}{rn}");
            arms.push_str(&format!(
                "      \"{value}\" => match {rn}.parse(v) {{\n        Ok(x) => Ok({ctor}(x)),\n        Err(_) => Err(\"invalid {name}\"),\n      }},\n"
            ));
        }

        let parse_fn = format!(
            "pub fn parse_{name}(v: unknown) -> Result<{name}, string> {{\n  \
               return match discriminant(v, \"{prop}\") {{\n    \
                 Some(kind) => match kind {{\n{arms}      \
                   else => Err(\"unknown {name} discriminator\"),\n    \
                 }},\n    \
                 None => Err(\"missing {name} discriminator\"),\n  \
               }}\n}}\n"
        );

        self.note(format!(
            "{name}: discriminated union on `{prop}` — generated a `parse_{name}` dispatcher (Glyph has no native discriminated-union type)."
        ));
        Some(format!("pub type {name} =\n{union_arms}\n{parse_fn}"))
    }

    /// A bare `oneOf`/`anyOf` of inline object variants that share a
    /// single-string-literal tag property — a *TypeScript* discriminated union,
    /// which carries no OpenAPI `discriminator` keyword and no `$ref`s. Detect the
    /// tag (a property present in every variant whose type is a distinct
    /// one-element string enum), then generate a record per variant plus the same
    /// tagged-union + `parse_<Name>` dispatcher the explicit-discriminator path
    /// produces. Returns `None` when no such tag exists, so the caller falls back
    /// to `unknown`.
    fn try_inline_discriminated_union(&mut self, name: &str, schema: &Value) -> Option<String> {
        if schema.get("discriminator").is_some() {
            return None; // the explicit-discriminator path handles this
        }
        let members = schema
            .get("oneOf")
            .or_else(|| schema.get("anyOf"))
            .and_then(|v| v.as_array())?;
        if members.len() < 2 {
            return None;
        }
        // Every variant must be an inline object with properties (a `$ref` member
        // means the explicit-discriminator path, handled above).
        let objs: Vec<&serde_json::Map<String, Value>> = members
            .iter()
            .map(|m| m.get("properties").and_then(|p| p.as_object()))
            .collect::<Option<Vec<_>>>()?;

        // Find the discriminant: a property present in every variant whose schema
        // is a single string literal, with a value distinct across variants.
        let mut prop_and_values: Option<(String, Vec<String>)> = None;
        for key in objs[0].keys() {
            let values: Option<Vec<String>> = objs
                .iter()
                .map(|props| props.get(key).and_then(single_string_literal))
                .collect();
            let Some(values) = values else { continue };
            let mut distinct = values.clone();
            distinct.sort();
            distinct.dedup();
            if distinct.len() == values.len() {
                prop_and_values = Some((key.clone(), values));
                break;
            }
        }
        let (prop, values) = prop_and_values?;

        // Variant names must be legal Glyph identifiers, or we cannot generate a
        // record for them; fall back to `unknown` in that case.
        let variant_names: Vec<String> = values.iter().map(|v| pascal_case(v)).collect();
        if variant_names.iter().any(|n| !is_ident(n)) {
            return None;
        }

        self.needs_discriminated_imports = true;

        let mut records = String::new();
        let mut union_arms = String::new();
        let mut arms = String::new();
        let mut seen_ctor: Vec<String> = Vec::new();
        for ((member, value), rn) in members.iter().zip(values.iter()).zip(variant_names.iter()) {
            let ctor = format!("{name}{rn}");
            if seen_ctor.contains(&ctor) {
                continue;
            }
            seen_ctor.push(ctor.clone());
            let fields = self.object_fields(rn, member);
            records.push_str(&self.render_record(rn, &fields, !schema_is_closed(member)));
            records.push('\n');
            union_arms.push_str(&format!("  | {ctor}({rn})\n"));
            arms.push_str(&format!(
                "      \"{value}\" => match {rn}.parse(v) {{\n        Ok(x) => Ok({ctor}(x)),\n        Err(_) => Err(\"invalid {name}\"),\n      }},\n"
            ));
        }

        let parse_fn = format!(
            "pub fn parse_{name}(v: unknown) -> Result<{name}, string> {{\n  \
               return match discriminant(v, \"{prop}\") {{\n    \
                 Some(kind) => match kind {{\n{arms}      \
                   else => Err(\"unknown {name} discriminator\"),\n    \
                 }},\n    \
                 None => Err(\"missing {name} discriminator\"),\n  \
               }}\n}}\n"
        );

        self.note(format!(
            "{name}: TypeScript discriminated union on `{prop}` — generated variant records and a `parse_{name}` dispatcher."
        ));
        Some(format!("{records}pub type {name} =\n{union_arms}\n{parse_fn}"))
    }

    /// Emit one top-level `pub type Name = ...` declaration.
    ///
    /// Everything `gen` writes is `pub`. A generated module exists to be
    /// imported (`import types/<pkg> { T }` then `T.parse(...)` in the module
    /// that owns the boundary), and a named import of a non-`pub` type is
    /// E0105, so a file written without `pub` could be built but never used
    /// from a second module (G209). Handler stubs are the one exception: the
    /// router in the same file calls them, and the user fills them in there.
    fn emit_type(&mut self, name: &str, schema: &Value) -> String {
        // A class the `.d.ts` declares, or a host type with no Glyph spelling,
        // is anchored rather than shaped: an `extern_ts` alias (D29) resolves
        // the name and hands every member access to `tsc`, and carries no
        // descriptor, so a record holding one is still refused `parse` (E0304).
        // A presence-only descriptor was considered and refused: it would turn
        // that refusal into an `Ok` on a value nobody validated.
        if let Some(raw) = schema.get("x-extern-host").and_then(|v| v.as_str()) {
            return format!("pub type {name}{} = extern_ts(\"{raw}\")\n", type_param_suffix(schema));
        }
        // A class, through the public entry of its package that exports it
        // (D101): the reader resolved `import('<specifier>').<Name>` with the
        // TypeScript checker.
        if let Some(anchor) = schema.get("x-extern-anchor").and_then(|v| v.as_str()) {
            let params = type_param_suffix(schema);
            return format!("pub type {name}{params} = extern_ts(\"{anchor}{params}\")\n");
        }

        // A union with a member this module cannot write is `unknown` as a
        // whole (D101): a union with that member dropped would claim less than
        // the source allows, and the dropped member's values would fail it.
        if let Some(member) = self.dangling_union_member(schema) {
            let raw = member
                .as_str()
                .or_else(|| member.get("$ref").and_then(|v| v.as_str()))
                .map(ref_name)
                .unwrap_or_default();
            let reason = format!(
                "it is a union with a member that cannot be written: {}",
                self.dangling_reason(&raw, 0)
            );
            let ty = self.replace_with_unknown(name, schema, reason);
            return format!("pub type {name}{} = {ty}\n", type_param_suffix(schema));
        }

        // A discriminated `oneOf`/`anyOf` → a tagged union of the variants plus
        // a `parse_*` dispatcher on the discriminator property.
        if let Some(decl) = self.try_discriminated_union(name, schema) {
            return decl;
        }

        // A TypeScript discriminated union (a bare `oneOf` of inline object
        // variants sharing a string-literal tag) → the same tagged union +
        // dispatcher, with variant records generated from the inline shapes.
        if let Some(decl) = self.try_inline_discriminated_union(name, schema) {
            return decl;
        }

        // allOf of objects → one merged record.
        if let Some(all) = schema.get("allOf").and_then(|v| v.as_array()) {
            if let Some(fields) = self.merge_all_of(name, all) {
                return self.render_record(name, &fields, !schema_is_closed(schema));
            }
            self.note(format!(
                "{name}: `allOf` mixes non-object members; emitted as `unknown`."
            ));
            return format!("pub type {name} = unknown\n");
        }

        // A string enum materializes as a Glyph string-literal union, so the
        // descriptor checks membership (not just `string`) and `tsc` enforces
        // the narrowed type.
        if let Some(union) = string_enum_union(schema) {
            return format!("pub type {name}{} = {union}\n", type_param_suffix(schema));
        }

        // Object with properties → record. A generic declaration keeps its
        // parameters, so `interface Page<T>` becomes `type Page<T> = { ... }`
        // (a first-class generic that gets a checker-threaded descriptor).
        if is_object(schema) {
            let fields = self.object_fields(name, schema);
            let head = format!("{name}{}", type_param_suffix(schema));
            return self.render_record(&head, &fields, !schema_is_closed(schema));
        }

        // Everything else at the top level: emit an alias to the mapped type.
        let ty = self.type_ref(name, schema);
        format!("pub type {name}{} = {ty}\n", type_param_suffix(schema))
    }

    /// Collect `(field_name, type, optional)` for an object schema.
    fn object_fields(&mut self, owner: &str, schema: &Value) -> Vec<(String, String, bool)> {
        let required: Vec<&str> = schema
            .get("required")
            .and_then(|r| r.as_array())
            .map(|a| a.iter().filter_map(|v| v.as_str()).collect())
            .unwrap_or_default();

        let mut fields = Vec::new();
        if let Some(props) = schema.get("properties").and_then(|p| p.as_object()) {
            for (fname, fschema) in props {
                if !is_ident(fname) {
                    self.note(format!(
                        "{owner}.{fname}: field name is not a legal Glyph identifier; skipped."
                    ));
                    continue;
                }
                // A `nullable` field is `Nullable<T>` (D45): on the wire the
                // value is the bare value or JSON `null`, and that is exactly what
                // the type's descriptor accepts, so no note is owed. Whether the
                // key may be absent is the schema's `required` list, a separate
                // fact, and it stays `?`. Before Glyph had a null-tolerant type
                // this collapsed to an optional field of the base type, which
                // accepted an absent key the schema required.
                let nullable = fschema
                    .get("nullable")
                    .and_then(|n| n.as_bool())
                    .unwrap_or(false);
                let optional = !required.contains(&fname.as_str());
                let before = self.replaced.len();
                let base = self.type_ref(&format!("{owner}.{fname}"), fschema);
                // `Nullable<unknown>` is `unknown` (D45); a replaced base keeps
                // the one `unknown` D101 writes rather than a wrapper of it.
                let replaced_whole = self.replaced.len() > before && base == "unknown";
                let ty = if nullable && !replaced_whole { format!("Nullable<{base}>") } else { base };
                fields.push((fname.clone(), ty, optional));
            }
        } else if let Some(ap) = schema.get("additionalProperties") {
            // A free-form object: `Record<string, T>`.
            let v = if ap.is_object() {
                self.type_ref(owner, ap)
            } else {
                "unknown".to_string()
            };
            fields.push(("__record__".to_string(), format!("Record<string, {v}>"), false));
        }
        fields
    }

    /// Render a record `type`, or a `Record<K,V>` alias when the object was
    /// free-form (single synthetic `__record__` field).
    ///
    /// `open` prepends `@open` (D27) so the generated descriptor tolerates extra
    /// keys. Generated types model external/wire data, which in JSON Schema and a
    /// `.d.ts` allows extra properties by default, so a forward-compatible API
    /// response that adds a field must not fail `T.parse`. A schema that
    /// explicitly closes the world (`additionalProperties: false`) keeps the
    /// strict-by-default descriptor (no `@open`). The record keeps strict
    /// semantics everywhere else in the language; only generated wire types opt
    /// into tolerance, and they do it with the same greppable declaration-site
    /// marker a hand-written record would use.
    fn render_record(&self, name: &str, fields: &[(String, String, bool)], open: bool) -> String {
        if let [(k, ty, _)] = fields {
            if k == "__record__" {
                // A free-form `Record<K,V>` alias, not a strict record: `@open`
                // is meaningless here (it already accepts arbitrary keys).
                return format!("pub type {name} = {ty}\n");
            }
        }
        let prefix = if open { "@open\n" } else { "" };
        if fields.is_empty() {
            return format!("{prefix}pub type {name} = {{}}\n");
        }
        let mut out = format!("{prefix}pub type {name} = {{\n");
        for (fname, ty, optional) in fields {
            let q = if *optional { "?" } else { "" };
            out.push_str(&format!("  {fname}{q}: {ty},\n"));
        }
        out.push_str("}\n");
        out
    }

    /// Merge `allOf` members into one field list, following `$ref`s to other
    /// object schemas is out of scope for the MVP: only inline object members
    /// and their properties are merged. Returns `None` if any member is not an
    /// inline object (so the caller can fall back to `unknown`).
    fn merge_all_of(&mut self, owner: &str, members: &[Value]) -> Option<Vec<(String, String, bool)>> {
        let mut fields = Vec::new();
        for m in members {
            if m.get("$ref").is_some() {
                // Referenced object: inline its fields by name via a spread is
                // not expressible; we note and keep going with what we can.
                self.note(format!(
                    "{owner}: `allOf` `$ref` member not inlined (MVP); its fields are omitted."
                ));
                continue;
            }
            if is_object(m) {
                fields.extend(self.object_fields(owner, m));
            } else {
                return None;
            }
        }
        Some(fields)
    }

    /// Map a schema to a Glyph *type expression* string (used in field / alias
    /// position). `ctx` is a dotted path for diagnostics.
    fn type_ref(&mut self, ctx: &str, schema: &Value) -> String {
        // A reference to the enclosing declaration's own generic parameter
        // (`items: T[]` inside `interface Page<T>`) maps to that parameter, so
        // the generated `type Page<T>` keeps it first-class.
        if let Some(tp) = schema.get("x-type-param").and_then(|v| v.as_str()) {
            return sanitize_type(tp);
        }
        if let Some(r) = schema.get("$ref").and_then(|v| v.as_str()) {
            let raw = ref_name(r);
            let base = sanitize_type(&raw);
            // D101: a name this module does not declare is written `unknown`
            // at this position, the smallest one holding it.
            if self.dangles(&base) {
                let argc = schema
                    .get("x-type-args")
                    .and_then(|v| v.as_array())
                    .map_or(0, |a| a.len());
                let reason = self.dangling_reason(&raw, argc);
                return self.replace_with_unknown(ctx, schema, reason);
            }
            // A generic instantiation (`Page<User>`) carries its arguments.
            if let Some(args) = schema.get("x-type-args").and_then(|v| v.as_array()) {
                let rendered: Vec<String> = args.iter().map(|a| self.type_ref(ctx, a)).collect();
                if !rendered.is_empty() {
                    return format!("{base}<{}>", rendered.join(", "));
                }
            }
            return base;
        }
        // `nullable` is handled at the field level, where it wraps the base type
        // in `Nullable<T>`; the type itself is always the base type.
        self.type_ref_inner(ctx, schema)
    }

    fn type_ref_inner(&mut self, ctx: &str, schema: &Value) -> String {
        // Inline string enum in field position → a string-literal union, so the
        // field's descriptor checks membership rather than just `string`.
        if let Some(union) = string_enum_union(schema) {
            return union;
        }

        match type_of(schema) {
            Some("string") => "string".to_string(),
            // `integer` materializes as Glyph `int` (a runtime `Number.isInteger`
            // check at the boundary); a plain `number` stays `number`.
            Some("integer") => "int".to_string(),
            Some("number") => "number".to_string(),
            Some("boolean") => "bool".to_string(),
            Some("array") => {
                let item = schema.get("items");
                match item {
                    Some(it) => format!("Array<{}>", self.type_ref(ctx, it)),
                    None => {
                        self.note(format!("{ctx}: array without `items`; emitted `Array<unknown>`."));
                        "Array<unknown>".to_string()
                    }
                }
            }
            Some("object") | None if is_object(schema) => {
                // Inline nested object → inline record literal.
                let fields = self.object_fields(ctx, schema);
                if let [(k, ty, _)] = fields.as_slice() {
                    if k == "__record__" {
                        return ty.clone();
                    }
                }
                if fields.is_empty() {
                    return "unknown".to_string();
                }
                let parts: Vec<String> = fields
                    .iter()
                    .map(|(f, ty, opt)| format!("{f}{}: {ty}", if *opt { "?" } else { "" }))
                    .collect();
                format!("{{ {} }}", parts.join(", "))
            }
            _ => {
                if schema.get("oneOf").is_some() || schema.get("anyOf").is_some() {
                    self.note(format!(
                        "{ctx}: `oneOf`/`anyOf` has no faithful representation without a discriminator; emitted `unknown`."
                    ));
                } else {
                    self.note(format!("{ctx}: unrecognized schema; emitted `unknown`."));
                }
                "unknown".to_string()
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Small schema helpers
// ---------------------------------------------------------------------------

/// The `type` field as a string, if present and scalar.
fn type_of(schema: &Value) -> Option<&str> {
    schema.get("type").and_then(|t| t.as_str())
}

fn is_object(schema: &Value) -> bool {
    type_of(schema) == Some("object")
        || (schema.get("properties").is_some() && schema.get("type").is_none())
        || (schema.get("additionalProperties").is_some() && schema.get("type").is_none())
}

/// Whether a schema explicitly closes the world to extra properties
/// (`additionalProperties: false`). Absent, `true`, or a sub-schema all leave it
/// open, which is the default in both JSON Schema and a `.d.ts` interface.
fn schema_is_closed(schema: &Value) -> bool {
    matches!(schema.get("additionalProperties"), Some(Value::Bool(false)))
}

/// The source type a schema stands for, as a reader of the source would write
/// it, for a D101 comment: a reference by its source name with its type
/// arguments (`Promise<string>`, `Emscripten.FileSystemType`), a primitive by
/// its JSON Schema name, an array as `Array<T>`, a union as its members.
fn source_type_text(schema: &Value) -> String {
    if schema.get("nullable").and_then(|n| n.as_bool()) == Some(true) {
        let mut inner = schema.clone();
        if let Some(m) = inner.as_object_mut() {
            m.remove("nullable");
        }
        return format!("{} | null", source_type_text(&inner));
    }
    if let Some(r) = schema.get("$ref").and_then(|v| v.as_str()) {
        let name = ref_name(r);
        return match schema.get("x-type-args").and_then(|v| v.as_array()) {
            Some(args) if !args.is_empty() => {
                let args: Vec<String> = args.iter().map(source_type_text).collect();
                format!("{name}<{}>", args.join(", "))
            }
            _ => name,
        };
    }
    if let Some(tp) = schema.get("x-type-param").and_then(|v| v.as_str()) {
        return tp.to_string();
    }
    if let Some(members) = schema.get("oneOf").or_else(|| schema.get("anyOf")).and_then(|v| v.as_array()) {
        let parts: Vec<String> = members.iter().map(source_type_text).collect();
        return parts.join(" | ");
    }
    // A literal type is written as the literal, so `Omit<Doc, "title">` is
    // not reported as `Omit<Doc, string>`.
    if let Some(c) = schema.get("const") {
        return c.to_string();
    }
    if let Some(values) = schema.get("enum").and_then(|v| v.as_array()) {
        return values.iter().map(|v| v.to_string()).collect::<Vec<_>>().join(" | ");
    }
    match type_of(schema) {
        Some("array") => match schema.get("items") {
            Some(it) => format!("Array<{}>", source_type_text(it)),
            None => "Array".to_string(),
        },
        Some("object") => match schema.get("additionalProperties") {
            Some(ap) if ap.is_object() => format!("Record<string, {}>", source_type_text(ap)),
            _ => "object".to_string(),
        },
        Some(t) => t.to_string(),
        None => "unknown".to_string(),
    }
}

/// Render a `type: string` schema with an `enum` as a Glyph string-literal union
/// (`"free" | "pro"`), or `None` when it is not a string enum. Values are
/// escaped so a literal containing a quote or backslash stays valid Glyph source.
fn string_enum_union(schema: &Value) -> Option<String> {
    if type_of(schema) != Some("string") {
        return None;
    }
    let arr = schema.get("enum")?.as_array()?;
    let parts: Vec<String> = arr
        .iter()
        .filter_map(|v| v.as_str())
        .map(|s| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"")))
        .collect();
    (!parts.is_empty()).then(|| parts.join(" | "))
}

/// The single string value of a one-element string enum (`{type:"string",
/// enum:["cat"]}`) or a `const` (`{const:"cat"}`), else `None`. This is the
/// shape a TypeScript literal-typed property (`petType: "cat"`) takes in the
/// generated JSON Schema; it is what marks a discriminant.
fn single_string_literal(schema: &Value) -> Option<String> {
    if let Some(c) = schema.get("const").and_then(|v| v.as_str()) {
        return Some(c.to_string());
    }
    let arr = schema.get("enum").and_then(|e| e.as_array())?;
    match arr.as_slice() {
        [only] => only.as_str().map(|s| s.to_string()),
        _ => None,
    }
}

/// PascalCase a discriminant value into a variant type name: split on any
/// non-alphanumeric boundary and capitalize each part (`"in-progress"` →
/// `"InProgress"`, `"cat"` → `"Cat"`). The caller checks the result is a legal
/// identifier before using it.
fn pascal_case(s: &str) -> String {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|p| !p.is_empty())
        .map(|p| {
            let mut ch = p.chars();
            match ch.next() {
                Some(f) => f.to_uppercase().collect::<String>() + ch.as_str(),
                None => String::new(),
            }
        })
        .collect()
}

/// The Glyph generic-parameter suffix for a declaration that carries
/// `x-type-params` (`interface Page<T, U>` → `<T, U>`), or empty. The names are
/// sanitized so they are legal Glyph type-parameter identifiers, matching how a
/// reference to a parameter is rendered.
fn type_param_suffix(schema: &Value) -> String {
    match schema.get("x-type-params").and_then(|v| v.as_array()) {
        Some(ps) if !ps.is_empty() => {
            let names: Vec<String> = ps.iter().filter_map(|p| p.as_str()).map(sanitize_type).collect();
            format!("<{}>", names.join(", "))
        }
        _ => String::new(),
    }
}

/// The final path segment of a `$ref` (`#/components/schemas/Pet` → `Pet`).
fn ref_name(r: &str) -> String {
    r.rsplit('/').next().unwrap_or(r).to_string()
}

/// Is `s` a legal Glyph identifier? (Keywords are allowed as record field
/// names via `expect_field_name`, so only the shape matters here.)
fn is_ident(s: &str) -> bool {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c == '_' || c.is_ascii_alphabetic() => {}
        _ => return false,
    }
    chars.all(|c| c == '_' || c.is_ascii_alphanumeric())
}

/// Sanitize a schema key into a PascalCase Glyph type name. Non-ident chars
/// become word boundaries; a leading digit is prefixed with `T`.
fn sanitize_type(raw: &str) -> String {
    let mut out = String::new();
    let mut upper_next = true;
    for c in raw.chars() {
        if c.is_ascii_alphanumeric() {
            if upper_next {
                out.extend(c.to_uppercase());
                upper_next = false;
            } else {
                out.push(c);
            }
        } else {
            upper_next = true;
        }
    }
    if out.is_empty() {
        return "Generated".to_string();
    }
    if out.chars().next().unwrap().is_ascii_digit() {
        out.insert(0, 'T');
    }
    out
}

/// Merge several `import M { names }` blocks into one, deduping names per module
/// and preserving first-seen module order, so combining the client/handler
/// imports with the discriminated-union imports can't produce a duplicate name.
fn merge_import_blocks(blocks: &[&str]) -> String {
    use std::collections::BTreeMap;
    let mut names: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut order: Vec<String> = Vec::new();
    for block in blocks {
        for line in block.lines() {
            let line = line.trim();
            let Some(rest) = line.strip_prefix("import ") else {
                continue;
            };
            let Some((module, names_part)) = rest.split_once('{') else {
                continue;
            };
            let module = module.trim().to_string();
            let entry = names.entry(module.clone()).or_insert_with(|| {
                order.push(module.clone());
                Vec::new()
            });
            for n in names_part.trim_end_matches('}').split(',') {
                let n = n.trim();
                if !n.is_empty() && !entry.iter().any(|e| e == n) {
                    entry.push(n.to_string());
                }
            }
        }
    }
    let mut out = String::new();
    for module in &order {
        out.push_str(&format!("import {module} {{ {} }}\n", names[module].join(", ")));
    }
    out
}

/// One HTTP operation, flattened from the spec's `paths`.
struct Op {
    /// Upper-case HTTP method, e.g. `GET`.
    method: String,
    /// The `std/fetch` client verb: get/post/put/patch/del.
    verb: String,
    /// The generated function name (deduped).
    op_id: String,
    /// The path template, e.g. `/tasks/{id}`.
    path: String,
    /// Path parameters as `(name, glyph_type)`, in path order.
    path_params: Vec<(String, String)>,
    /// The request body's Glyph type (post/put/patch), if any.
    body_type: Option<String>,
}

/// Accumulated output of a codegen pass: the imports it needs and its function
/// text, kept separate so client and handler passes can be merged.
#[derive(Default)]
struct Emitted {
    /// `std/fetch` names to import, in first-seen order. The client imports
    /// from here, so a generated client bundles for a page (G646).
    fetch: Vec<String>,
    /// `std/http` names to import, in first-seen order. The handlers import
    /// from here.
    http: Vec<String>,
    /// `std/result` names to import, in first-seen order.
    result: Vec<String>,
    /// A comment banner printed before the functions.
    banner: String,
    /// The generated function declarations.
    body: String,
}

impl Emitted {
    fn http(&mut self, name: &str) {
        if !self.http.iter().any(|n| n == name) {
            self.http.push(name.to_string());
        }
    }
    fn fetch(&mut self, name: &str) {
        if !self.fetch.iter().any(|n| n == name) {
            self.fetch.push(name.to_string());
        }
    }
    fn result(&mut self, name: &str) {
        if !self.result.iter().any(|n| n == name) {
            self.result.push(name.to_string());
        }
    }
}

/// Merge one or more codegen passes into `(imports, trailer)` for the module:
/// union the imports, concatenate each pass's banner + body.
///
/// A name both modules export is imported once, from `std/fetch`. With
/// `--client --handlers` both passes need `Response`, and `std/http`'s
/// `Response` is a second name for `std/fetch`'s (D96), so one import serves
/// the client and the handlers alike; importing it from both is E0100.
fn assemble_extras(parts: &[Emitted]) -> (String, String) {
    let mut fetch: Vec<String> = Vec::new();
    let mut http: Vec<String> = Vec::new();
    let mut result: Vec<String> = Vec::new();
    for p in parts {
        if p.body.is_empty() {
            continue;
        }
        for n in &p.fetch {
            if !fetch.contains(n) {
                fetch.push(n.clone());
            }
        }
    }
    for p in parts {
        if p.body.is_empty() {
            continue;
        }
        for n in &p.http {
            if !http.contains(n) && !fetch.contains(n) {
                http.push(n.clone());
            }
        }
        for n in &p.result {
            if !result.contains(n) {
                result.push(n.clone());
            }
        }
    }
    let mut imports = String::new();
    if !fetch.is_empty() {
        imports.push_str(&format!("import std/fetch {{ {} }}\n", fetch.join(", ")));
    }
    if !http.is_empty() {
        imports.push_str(&format!("import std/http {{ {} }}\n", http.join(", ")));
    }
    if !result.is_empty() {
        imports.push_str(&format!("import std/result {{ {} }}\n", result.join(", ")));
    }

    let mut trailer = String::new();
    for p in parts {
        if p.body.is_empty() {
            continue;
        }
        trailer.push_str(&p.banner);
        trailer.push_str("\n\n");
        trailer.push_str(&p.body);
    }
    let trailer = if trailer.is_empty() {
        String::new()
    } else {
        trailer.trim_end().to_string() + "\n"
    };
    (imports, trailer)
}

/// Build a Glyph array pattern for a path's segments: `/tasks/{id}` with a
/// declared `id` param → `["tasks", id]` (literal segment + capture binding). A
/// path with no segments (`/`) yields `[]`.
fn segment_pattern(path: &str, params: &[(String, String)]) -> String {
    let parts: Vec<String> = path
        .split('/')
        .filter(|s| !s.is_empty())
        .map(|seg| {
            if seg.starts_with('{') && seg.ends_with('}') {
                let name = &seg[1..seg.len() - 1];
                if is_ident(name) && params.iter().any(|(n, _)| n == name) {
                    return name.to_string();
                }
            }
            format!("\"{seg}\"")
        })
        .collect();
    format!("[{}]", parts.join(", "))
}

/// Sanitize an operationId into a legal Glyph function name: keep alphanumerics
/// and underscores, drop other characters, and prefix a leading digit.
fn sanitize_fn(raw: &str) -> String {
    let mut out = String::new();
    for c in raw.chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            out.push(c);
        }
    }
    if out.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        out.insert(0, 'f');
    }
    out
}

/// Synthesize a function name from a method and path, e.g. GET `/tasks/{id}` →
/// `get_tasks_id`.
fn synth_op_id(method: &str, path: &str) -> String {
    let mut parts = vec![method.to_string()];
    for seg in path.split('/') {
        let seg = seg.trim_matches(|c| c == '{' || c == '}');
        if seg.is_empty() {
            continue;
        }
        let cleaned: String = seg
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        if !cleaned.is_empty() {
            parts.push(cleaned);
        }
    }
    sanitize_fn(&parts.join("_"))
}

/// The `{name}` placeholders in a path template, in order.
fn path_param_names(path: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut rest = path;
    while let Some(open) = rest.find('{') {
        let after = &rest[open + 1..];
        if let Some(close) = after.find('}') {
            names.push(after[..close].to_string());
            rest = &after[close + 1..];
        } else {
            break;
        }
    }
    names
}

/// Build a Glyph template string for a request URL: `/tasks/{id}` with a
/// declared `id` param → `"${base}/tasks/${id}"`. Placeholders whose name is not
/// a legal identifier are left as literal text (they won't be interpolated).
fn url_template(path: &str, params: &[String]) -> String {
    let mut body = String::from("${base}");
    let mut rest = path;
    while let Some(open) = rest.find('{') {
        body.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        if let Some(close) = after.find('}') {
            let name = &after[..close];
            if params.iter().any(|p| p == name) && is_ident(name) {
                body.push_str(&format!("${{{name}}}"));
            } else {
                body.push_str(&format!("{{{name}}}"));
            }
            rest = &after[close + 1..];
        } else {
            body.push_str(&rest[open..]);
            rest = "";
            break;
        }
    }
    body.push_str(rest);
    format!("\"{body}\"")
}

/// Sanitize a file stem into a lowercase Glyph module name.
fn sanitize_module(raw: &str) -> String {
    let mut out = String::new();
    for c in raw.chars() {
        if c.is_ascii_alphanumeric() {
            out.extend(c.to_lowercase());
        } else if c == '_' {
            out.push('_');
        }
        // other chars dropped
    }
    if out.is_empty() || out.chars().next().unwrap().is_ascii_digit() {
        out.insert(0, 'm');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_helper_keeps_a_node_path_the_caller_set() {
        let joined = helper_node_path(
            Some(std::env::join_paths(["/ci/tools/node_modules", "/b"]).unwrap()),
            Some("/global/lib/node_modules".to_string()),
        )
        .unwrap();
        let dirs: Vec<_> = std::env::split_paths(&joined).collect();
        assert_eq!(
            dirs,
            [
                PathBuf::from("/ci/tools/node_modules"),
                PathBuf::from("/b"),
                PathBuf::from("/global/lib/node_modules"),
            ]
        );
        assert_eq!(
            helper_node_path(None, Some("/g".to_string())),
            Some(std::ffi::OsString::from("/g"))
        );
        assert_eq!(helper_node_path(Some("".into()), None), None);
    }

    #[test]
    fn package_module_name_takes_the_last_segment() {
        assert_eq!(package_module_name("stripe"), "stripe");
        assert_eq!(package_module_name("@scope/pkg"), "pkg");
        assert_eq!(package_module_name("@scope/deep/sub"), "sub");
    }

    #[test]
    fn package_types_entry_reads_the_common_shapes() {
        let types = serde_json::json!({ "types": "./dist/index.d.ts" });
        assert_eq!(package_types_entry(&types).as_deref(), Some("dist/index.d.ts"));

        let typings = serde_json::json!({ "typings": "lib/main.d.ts" });
        assert_eq!(package_types_entry(&typings).as_deref(), Some("lib/main.d.ts"));

        let exports = serde_json::json!({
            "exports": { ".": { "types": "./types/index.d.ts", "import": "./index.js" } }
        });
        assert_eq!(package_types_entry(&exports).as_deref(), Some("types/index.d.ts"));

        // `types` wins over an `exports` types condition when both are present.
        let both = serde_json::json!({
            "types": "top.d.ts",
            "exports": { ".": { "types": "./nested.d.ts" } }
        });
        assert_eq!(package_types_entry(&both).as_deref(), Some("top.d.ts"));

        // A package that declares no types entry.
        let none = serde_json::json!({ "name": "x", "main": "index.js" });
        assert_eq!(package_types_entry(&none), None);
    }

    fn tmp_nm(prefix: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir()
            .join(format!("glyph_gen_nm_{prefix}_{}_{n}", std::process::id()))
            .join("node_modules");
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn install_fake(nm: &Path, pkg: &str, manifest: &str, dts_rel: &str) {
        let dir = nm.join(pkg);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("package.json"), manifest).unwrap();
        let dts = dir.join(dts_rel);
        std::fs::create_dir_all(dts.parent().unwrap()).unwrap();
        std::fs::write(dts, "export interface X { a: string }\n").unwrap();
    }

    #[test]
    fn resolve_package_dts_finds_the_declared_types_entry() {
        let nm = tmp_nm("ok");
        install_fake(
            &nm,
            "mysdk",
            r#"{ "name": "mysdk", "version": "1.0.0", "types": "types/index.d.ts" }"#,
            "types/index.d.ts",
        );
        let resolved = resolve_package_dts_in("mysdk", &nm).expect("resolves");
        assert!(resolved.ends_with("mysdk/types/index.d.ts"), "got {resolved:?}");
    }

    #[test]
    fn resolve_package_dts_falls_back_to_index_dts() {
        let nm = tmp_nm("fallback");
        // No `types` field; a top-level index.d.ts should be used.
        install_fake(&nm, "bare", r#"{ "name": "bare", "version": "1.0.0" }"#, "index.d.ts");
        let resolved = resolve_package_dts_in("bare", &nm).expect("resolves via index.d.ts");
        assert!(resolved.ends_with("bare/index.d.ts"), "got {resolved:?}");
    }

    #[test]
    fn resolve_package_dts_errors_when_not_installed() {
        let nm = tmp_nm("missing");
        let err = resolve_package_dts_in("ghost", &nm).unwrap_err();
        match err {
            GenError::PackageNotResolved { pkg, reason } => {
                assert_eq!(pkg, "ghost");
                assert!(reason.contains("not installed"), "reason: {reason}");
            }
            other => panic!("expected PackageNotResolved, got {other:?}"),
        }
    }

    #[test]
    fn package_runtime_entry_reads_main_module_and_exports() {
        let main = serde_json::json!({ "main": "./dist/index.js" });
        assert_eq!(
            PackageEntry::Runtime.entry_of(&main).as_deref(),
            Some("dist/index.js")
        );

        // `module` (ESM) is preferred over `main` when both are present.
        let both = serde_json::json!({ "main": "cjs/index.js", "module": "esm/index.js" });
        assert_eq!(
            PackageEntry::Runtime.entry_of(&both).as_deref(),
            Some("esm/index.js")
        );

        let exports = serde_json::json!({
            "exports": { ".": { "import": "./index.mjs", "require": "./index.cjs" } }
        });
        assert_eq!(
            PackageEntry::Runtime.entry_of(&exports).as_deref(),
            Some("index.mjs")
        );

        // A bare-string `exports["."]` is its own entry.
        let bare = serde_json::json!({ "exports": { ".": "./main.js" } });
        assert_eq!(PackageEntry::Runtime.entry_of(&bare).as_deref(), Some("main.js"));
    }

    #[test]
    fn resolve_package_runtime_finds_the_module_entry() {
        let nm = tmp_nm("runtime");
        let dir = nm.join("schemas");
        std::fs::create_dir_all(dir.join("dist")).unwrap();
        std::fs::write(
            dir.join("package.json"),
            r#"{ "name": "schemas", "version": "1.0.0", "main": "dist/index.js" }"#,
        )
        .unwrap();
        std::fs::write(dir.join("dist/index.js"), "export const s = 1;\n").unwrap();
        let resolved =
            resolve_package_entry_in("schemas", &nm, PackageEntry::Runtime).expect("resolves");
        assert!(resolved.ends_with("schemas/dist/index.js"), "got {resolved:?}");
    }

    #[test]
    fn resolve_package_runtime_errors_with_a_zod_specific_message() {
        let nm = tmp_nm("noruntime");
        let dir = nm.join("empty");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("package.json"), r#"{ "name": "empty", "version": "1.0.0" }"#).unwrap();
        let err = resolve_package_entry_in("empty", &nm, PackageEntry::Runtime).unwrap_err();
        match err {
            GenError::PackageNotResolved { reason, .. } => {
                assert!(reason.contains("runtime entry"), "reason: {reason}");
            }
            other => panic!("expected PackageNotResolved, got {other:?}"),
        }
    }

    #[test]
    fn package_of_dts_path_reads_the_node_modules_segment() {
        let p = |s: &str| package_of_dts_path(Path::new(s));
        assert_eq!(p("/proj/node_modules/marky/lib/marky.d.ts"), Some("marky".to_string()));
        assert_eq!(p("/proj/node_modules/@scope/pkg/index.d.ts"), Some("@scope/pkg".to_string()));
        // Nested installs: the innermost package is the one the file belongs to.
        assert_eq!(
            p("/proj/node_modules/a/node_modules/b/index.d.ts"),
            Some("b".to_string())
        );
        assert_eq!(p("/proj/types/lexer.d.ts"), None);
        assert_eq!(p("node_modules"), None);
    }

    #[test]
    fn resolve_package_dts_errors_when_no_types() {
        let nm = tmp_nm("notyped");
        let dir = nm.join("notyped");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("package.json"), r#"{ "name": "notyped", "version": "1.0.0" }"#).unwrap();
        let err = resolve_package_dts_in("notyped", &nm).unwrap_err();
        match err {
            GenError::PackageNotResolved { reason, .. } => {
                assert!(reason.contains("no types"), "reason: {reason}");
            }
            other => panic!("expected PackageNotResolved, got {other:?}"),
        }
    }

    fn gen_from(json: &str) -> (String, Vec<String>) {
        let doc: Value = serde_json::from_str(json).unwrap();
        let schemas = locate_schemas(&doc).expect("schemas");
        let mut g = Generator::default();
        let body = g.emit_module("t", "spec.json", "glyph gen openapi spec.json", schemas, "", "");
        // Prove the generated source parses and formats.
        let (parsed, comments) = glyph_parser::parse_with_comments(&body);
        let module = parsed.expect("generated source parses");
        let formatted = glyph_formatter::format_module(&module, &comments, &body)
            .expect("generated source formats");
        (formatted, g.notes)
    }

    /// Full pipeline including client and/or handler emission, returning the
    /// formatted module.
    fn gen_ops(json: &str, client: bool, handlers: bool) -> (String, Vec<String>) {
        let doc: Value = serde_json::from_str(json).unwrap();
        let schemas = locate_schemas(&doc).unwrap_or_default();
        let mut g = Generator::default();
        let ops = g.collect_operations(doc.get("paths"));
        let mut parts = Vec::new();
        if client {
            parts.push(g.emit_client(&ops));
        }
        if handlers {
            parts.push(g.emit_handlers(&ops, client));
        }
        let (imports, trailer) = assemble_extras(&parts);
        let body = g.emit_module("t", "spec.json", "glyph gen openapi spec.json", schemas, &imports, &trailer);
        let (parsed, comments) = glyph_parser::parse_with_comments(&body);
        let module = parsed.expect("generated source parses");
        let formatted = glyph_formatter::format_module(&module, &comments, &body)
            .expect("generated source formats");
        (formatted, g.notes)
    }

    #[test]
    fn client_emits_typed_functions_per_operation() {
        let (out, _) = gen_ops(
            r##"{
              "paths": {
                "/tasks": {
                  "get": { "operationId": "listTasks", "responses": {} },
                  "post": { "operationId": "createTask", "requestBody": { "content":
                    { "application/json": { "schema": { "$ref": "#/components/schemas/NewTask" } } } },
                    "responses": {} }
                },
                "/tasks/{id}": {
                  "get": { "operationId": "getTask",
                    "parameters": [{ "name": "id", "in": "path", "schema": { "type": "integer" } }],
                    "responses": {} },
                  "delete": {
                    "parameters": [{ "name": "id", "in": "path", "schema": { "type": "integer" } }],
                    "responses": {} }
                }
              },
              "components": { "schemas": {
                "NewTask": { "type": "object", "required": ["title"],
                  "properties": { "title": { "type": "string" } } } } }
            }"##,
            true,
            false,
        );
        // Imports only the verbs actually used, from `std/fetch`, so the client
        // bundles for a page (G646). Nothing comes from `std/http`, which
        // loads `node:http`.
        assert!(out.contains("import std/fetch { get, post, del, Response, HttpError }"), "got:\n{out}");
        assert!(!out.contains("std/http"), "got:\n{out}");
        // Named operation with a typed body.
        assert!(out.contains("async fn createTask(base: string, body: NewTask) -> Result<Response, HttpError>"), "got:\n{out}");
        // Typed path param (an `integer` schema → `int`) and interpolated URL.
        assert!(out.contains("async fn getTask(base: string, id: int)"), "got:\n{out}");
        assert!(out.contains("return await get(\"${base}/tasks/${id}\")"), "got:\n{out}");
        // Synthesized name for the op with no operationId.
        assert!(out.contains("async fn delete_tasks_id(base: string, id: int)"), "got:\n{out}");
        assert!(out.contains("return await del(\"${base}/tasks/${id}\")"), "got:\n{out}");
    }

    #[test]
    fn client_without_paths_notes_and_emits_nothing() {
        let (out, notes) = gen_ops(r#"{ "components": { "schemas": {} } }"#, true, false);
        assert!(!out.contains("async fn"), "got:\n{out}");
        assert!(notes.iter().any(|n| n.contains("no `paths`")), "notes: {notes:?}");
    }

    #[test]
    fn handlers_emit_stubs_and_a_router() {
        let (out, _) = gen_ops(
            r##"{
              "paths": {
                "/tasks": {
                  "get": { "operationId": "listTasks", "responses": {} },
                  "post": { "operationId": "createTask", "requestBody": { "content":
                    { "application/json": { "schema": { "$ref": "#/components/schemas/NewTask" } } } },
                    "responses": {} }
                },
                "/tasks/{id}": {
                  "get": { "operationId": "getTask",
                    "parameters": [{ "name": "id", "in": "path", "schema": { "type": "integer" } }],
                    "responses": {} }
                }
              },
              "components": { "schemas": {
                "NewTask": { "type": "object", "required": ["title"],
                  "properties": { "title": { "type": "string" } } } } }
            }"##,
            false,
            true,
        );
        // A typed stub per operation; path params arrive as strings.
        assert!(out.contains("fn listTasks(req: Request) -> Result<Response, string>"), "got:\n{out}");
        assert!(out.contains("fn getTask(req: Request, id: string) -> Result<Response, string>"), "got:\n{out}");
        // A router matching method then path segments (array patterns).
        assert!(out.contains("fn route(req: Request) -> Result<Response, string>"), "got:\n{out}");
        assert!(out.contains("match req.method"), "got:\n{out}");
        assert!(out.contains("[\"tasks\"] => listTasks(req)"), "got:\n{out}");
        assert!(out.contains("[\"tasks\", id] => getTask(req, id)"), "got:\n{out}");
        // The body-parse hint for the POST stub.
        assert!(out.contains("NewTask.parse(req.body)"), "got:\n{out}");
        // The handlers stay on the server module, and import nothing from
        // `std/fetch` when no client is generated.
        assert!(out.contains("import std/http { Request, Response, json, segments }"), "got:\n{out}");
        assert!(!out.contains("std/fetch"), "got:\n{out}");
    }

    #[test]
    fn client_and_handlers_together_do_not_collide() {
        // With both, handler stubs are prefixed so names stay unique.
        let (out, _) = gen_ops(
            r#"{ "paths": { "/ping": { "get": { "operationId": "ping", "responses": {} } } } }"#,
            true,
            true,
        );
        assert!(out.contains("async fn ping(base: string)"), "client; got:\n{out}");
        assert!(out.contains("fn handle_ping(req: Request)"), "prefixed handler; got:\n{out}");
        assert!(out.contains("=> handle_ping(req)"), "router calls prefixed; got:\n{out}");
        // Both passes need `Response`. It is imported once, from `std/fetch`
        // (a second import from `std/http` would be E0100); `std/http`'s
        // `Response` is the same type (D96), so the handlers use it as is.
        assert!(out.contains("import std/fetch { get, Response, HttpError }"), "got:\n{out}");
        assert!(out.contains("import std/http { Request, json, segments }"), "got:\n{out}");
        let imports_response =
            out.lines().filter(|l| l.starts_with("import ") && l.contains("Response")).count();
        assert_eq!(imports_response, 1, "got:\n{out}");
    }

    #[test]
    fn object_with_required_and_optional() {
        let (out, _) = gen_from(
            r#"{"components":{"schemas":{"Task":{"type":"object",
               "required":["id","title"],
               "properties":{"id":{"type":"integer"},"title":{"type":"string"},
                             "done":{"type":"boolean"}}}}}}"#,
        );
        // A short record formats inline (width-aware); `integer` materializes as
        // `int` (a boundary Number.isInteger check) and a non-required property is
        // optional (`done?`).
        assert!(
            out.contains("type Task = { done?: bool, id: int, title: string }"),
            "got:\n{out}"
        );
    }

    #[test]
    fn ref_array_and_nullable() {
        let (out, _) = gen_from(
            r##"{"components":{"schemas":{
               "Bag":{"type":"object","required":["items","owner"],
                 "properties":{
                   "items":{"type":"array","items":{"$ref":"#/components/schemas/Task"}},
                   "owner":{"type":"string","nullable":true}}},
               "Task":{"type":"object","properties":{"id":{"type":"integer"}}}}}}"##,
        );
        assert!(out.contains("items: Array<Task>"), "got:\n{out}");
        // `nullable` maps to `Nullable<T>` (D45): the wire value is the bare
        // value or JSON `null`, which is exactly what that type's descriptor
        // accepts. `owner` is required, so the key itself must be present.
        assert!(out.contains("owner: Nullable<string>"), "got:\n{out}");
    }

    #[test]
    fn a_nullable_field_the_schema_does_not_require_is_optional_and_nullable() {
        // Not required and nullable are two different facts about the wire and
        // both survive: the key may be absent, and when present may be null.
        let (out, notes) = gen_from(
            r##"{"components":{"schemas":{
               "Bag":{"type":"object",
                 "properties":{"owner":{"type":"string","nullable":true}}}}}}"##,
        );
        assert!(out.contains("owner?: Nullable<string>"), "got:\n{out}");
        assert!(
            !notes.iter().any(|n| n.contains("nullable")),
            "a faithful mapping owes no note: {notes:?}"
        );
    }

    #[test]
    fn generated_records_are_open_unless_the_schema_closes_them() {
        // Wire data tolerates additive fields by default, so a generated record
        // is `@open`; a schema that closes the world (`additionalProperties:
        // false`) keeps the strict-by-default descriptor.
        let (out, _) = gen_from(
            r##"{"components":{"schemas":{
               "Open":{"type":"object","required":["id"],"properties":{"id":{"type":"string"}}},
               "Closed":{"type":"object","additionalProperties":false,
                 "required":["id"],"properties":{"id":{"type":"string"}}}}}}"##,
        );
        // The open record carries `@open` immediately above its `pub type`.
        assert!(out.contains("@open\npub type Open"), "open record needs @open; got:\n{out}");
        // The closed record does not.
        assert!(out.contains("pub type Closed"), "got:\n{out}");
        assert!(!out.contains("@open\npub type Closed"), "closed record must stay strict; got:\n{out}");
    }

    #[test]
    fn string_enum_becomes_a_string_literal_union() {
        // A string enum materializes faithfully as a string-literal union (no
        // longer narrowed to `string`), so the descriptor checks membership.
        let (out, notes) = gen_from(
            r#"{"definitions":{"Color":{"type":"string","enum":["red","green"]}}}"#,
        );
        assert!(out.contains(r#"type Color = "red" | "green""#), "got:\n{out}");
        assert!(
            !notes.iter().any(|n| n.contains("narrowed")),
            "no narrowing note now: {notes:?}"
        );
    }

    /// D101. A `$ref` to a type that was not materialized (an aliased or
    /// `export * as` re-export the reader can't follow) is written as
    /// `unknown` at the field, with a comment above the declaration and a
    /// note, so the file never names what it does not declare.
    #[test]
    fn dangling_ref_is_written_as_unknown_with_a_comment_and_a_note() {
        let (out, notes) = gen_from(
            r##"{"definitions":{"Panel":{"type":"object","required":["main"],
               "properties":{"main":{"$ref":"#/definitions/Ghost"}}}}}"##,
        );
        assert!(out.contains("main: unknown"), "got:\n{out}");
        assert!(!out.contains("Ghost,") && !out.contains(": Ghost"), "a dangling name was written:\n{out}");
        assert!(
            out.contains("// `Panel.main` is `unknown`: the source type is `Ghost`"),
            "the comment names the field and the source type:\n{out}"
        );
        assert!(
            notes.iter().any(|n| n.contains("`Panel.main`") && n.contains("`Ghost`") && n.contains("D101")),
            "notes: {notes:?}"
        );
    }

    /// The D101 note says where the replacement is, and for `Promise` it says
    /// why there is no Glyph type to resolve to (D40).
    #[test]
    fn dangling_ref_note_names_the_fields_and_says_d40_for_promise() {
        let (_, notes) = gen_from(
            r##"{"definitions": {
              "Client": {"type": "object", "required": ["url", "pending"], "properties": {
                "url": {"type": "string"},
                "pending": {"$ref": "#/definitions/Promise", "x-type-args": [{"type": "string"}]}
              }},
              "Trimmed": {"$ref": "#/definitions/Omit"}
            }}"##,
        );
        let promise = notes
            .iter()
            .find(|n| n.contains("`Promise`"))
            .unwrap_or_else(|| panic!("no Promise note in {notes:?}"));
        assert!(promise.contains("`Client.pending`"), "{promise}");
        assert!(promise.contains("D40"), "{promise}");
        let omit = notes
            .iter()
            .find(|n| n.contains("`Omit`"))
            .unwrap_or_else(|| panic!("no Omit note in {notes:?}"));
        assert!(omit.contains("`Trimmed`"), "{omit}");
        assert!(!omit.contains("D40"), "D40 is about Promise, not every dangling name: {omit}");
    }

    #[test]
    fn integer_schema_becomes_int() {
        let (out, _) = gen_from(
            r#"{"definitions":{"Item":{"type":"object","required":["qty"],
               "properties":{"qty":{"type":"integer"},"price":{"type":"number"}}}}}"#,
        );
        // `integer` → `int` (boundary isInteger check); `number` stays `number`.
        assert!(out.contains("qty: int"), "got:\n{out}");
        assert!(out.contains("price?: number"), "got:\n{out}");
    }

    #[test]
    fn inline_string_enum_field_becomes_a_literal_union() {
        let (out, _) = gen_from(
            r#"{"definitions":{"Acct":{"type":"object","required":["tier"],
               "properties":{"tier":{"type":"string","enum":["free","pro"]}}}}}"#,
        );
        assert!(out.contains(r#"tier: "free" | "pro""#), "got:\n{out}");
    }

    #[test]
    fn additional_properties_becomes_record() {
        let (out, _) = gen_from(
            r#"{"definitions":{"Meta":{"type":"object",
               "additionalProperties":{"type":"string"}}}}"#,
        );
        assert!(out.contains("type Meta = Record<string, string>"), "got:\n{out}");
    }

    #[test]
    fn oneof_without_discriminator_is_unknown_with_note() {
        // A oneOf of PRIMITIVES (no shared object tag) stays unknown: the inline
        // discriminated-union detector needs object variants with a literal tag.
        let (out, notes) = gen_from(
            r#"{"definitions":{"Weird":{"oneOf":[{"type":"string"},{"type":"integer"}]}}}"#,
        );
        assert!(out.contains("type Weird = unknown"), "got:\n{out}");
        assert!(notes.iter().any(|n| n.contains("oneOf")), "notes: {notes:?}");
    }

    #[test]
    fn inline_ts_discriminated_union_generates_a_dispatcher() {
        // A TypeScript discriminated union: a bare `oneOf` of inline object
        // variants sharing a one-element string-enum tag, with no OpenAPI
        // `discriminator`. It should generate a record per variant plus the tagged
        // union and a `parse_<Name>` dispatcher on the detected tag.
        let (out, notes) = gen_from(
            r#"{"definitions":{"Pet":{"oneOf":[
               {"type":"object","required":["petType","meow"],"properties":{"petType":{"type":"string","enum":["cat"]},"meow":{"type":"string"}}},
               {"type":"object","required":["petType","bark"],"properties":{"petType":{"type":"string","enum":["dog"]},"bark":{"type":"string"}}}
            ]}}}"#,
        );
        assert!(out.contains("type Cat = {"), "variant record Cat:\n{out}");
        assert!(out.contains("type Dog = {"), "variant record Dog:\n{out}");
        assert!(
            out.contains("| PetCat(Cat)") && out.contains("| PetDog(Dog)"),
            "union arms:\n{out}"
        );
        assert!(out.contains("fn parse_Pet(v: unknown)"), "dispatcher:\n{out}");
        assert!(out.contains(r#"discriminant(v, "petType")"#), "reads the tag:\n{out}");
        assert!(out.contains(r#""cat" => match Cat.parse(v)"#), "cat arm:\n{out}");
        assert!(
            notes.iter().any(|n| n.contains("discriminated union on `petType`")),
            "note: {notes:?}"
        );
    }

    #[test]
    fn discriminated_union_generates_a_dispatcher() {
        let (out, notes) = gen_from(
            r##"{"components":{"schemas":{
               "Pet":{"oneOf":[{"$ref":"#/components/schemas/Cat"},{"$ref":"#/components/schemas/Dog"}],
                      "discriminator":{"propertyName":"petType","mapping":{"cat":"#/components/schemas/Cat","dog":"#/components/schemas/Dog"}}},
               "Cat":{"type":"object","required":["petType"],"properties":{"petType":{"type":"string"},"meow":{"type":"boolean"}}},
               "Dog":{"type":"object","required":["petType"],"properties":{"petType":{"type":"string"},"bark":{"type":"boolean"}}}
            }}}"##,
        );
        // A tagged union of the variants, constructors prefixed to avoid clashing
        // with the record types.
        assert!(out.contains("type Pet ="), "got:\n{out}");
        assert!(out.contains("| PetCat(Cat)") && out.contains("| PetDog(Dog)"), "got:\n{out}");
        // A dispatcher reading the discriminator property.
        assert!(out.contains("fn parse_Pet(v: unknown) -> Result<Pet, string>"), "got:\n{out}");
        assert!(out.contains("discriminant(v, \"petType\")"), "got:\n{out}");
        assert!(out.contains("\"cat\" => match Cat.parse(v)"), "got:\n{out}");
        // The imports the dispatcher needs, merged (no duplicate names).
        assert!(out.contains("import std/json { discriminant }"), "got:\n{out}");
        assert!(notes.iter().any(|n| n.contains("discriminated union")), "notes: {notes:?}");
    }

    #[test]
    fn merge_import_blocks_dedupes_per_module() {
        let merged = merge_import_blocks(&[
            "import std/http { get, Response }\nimport std/result { Result }\n",
            "import std/result { Result, Ok, Err }\nimport std/option { Some, None }\n",
        ]);
        assert!(merged.contains("import std/http { get, Response }"), "{merged}");
        // std/result names unioned into one line, no duplicate `Result`.
        assert!(merged.contains("import std/result { Result, Ok, Err }"), "{merged}");
        assert_eq!(merged.matches("import std/result").count(), 1, "{merged}");
    }

    #[test]
    fn sanitizes_type_names() {
        assert_eq!(sanitize_type("pet-store.Category"), "PetStoreCategory");
        assert_eq!(sanitize_type("123abc"), "T123abc");
        assert_eq!(sanitize_type("user"), "User");
    }

    #[test]
    fn end_to_end_writes_a_parseable_file() {
        // Exercise the public entry point: spec on disk → a `.glyph` file whose
        // module name is the spec stem, containing the generated types.
        let dir = std::env::temp_dir().join(format!("glyph-gen-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let spec = dir.join("orders.json");
        std::fs::write(
            &spec,
            r#"{"definitions":{"Order":{"type":"object","required":["id"],
               "properties":{"id":{"type":"integer"},"note":{"type":"string"}}}}}"#,
        )
        .unwrap();

        let report = openapi(&spec, &dir.join("out"), false, false, &Renames::new()).expect("gen succeeds");
        assert_eq!(report.type_count, 1);
        assert!(report.out_file.ends_with("orders.glyph"));
        let text = std::fs::read_to_string(&report.out_file).unwrap();
        assert!(text.starts_with("module orders"), "got:\n{text}");
        assert!(text.contains("type Order = {"), "got:\n{text}");
        // The written file must itself parse (the self-validation guarantee).
        assert!(glyph_parser::parse(&text).is_ok());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dts_generates_when_typescript_is_available() {
        // `glyph gen dts` shells out to node + the `typescript` package. Where
        // either is absent (some CI/sandboxes), the command returns a clean
        // Missing error rather than a failure — assert that contract, and the
        // full mapping only when the toolchain is present.
        let dir = std::env::temp_dir().join(format!("glyph-dts-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("acct.d.ts");
        std::fs::write(
            &src,
            "export interface Account { id: number; name: string; nickname?: string; \
             tags: string[]; kind: \"free\" | \"paid\"; }",
        )
        .unwrap();

        match dts(&src, &dir.join("out"), &Renames::new()) {
            Ok(report) => {
                let text = std::fs::read_to_string(&report.out_file).unwrap();
                assert!(text.starts_with("module acct"), "got:\n{text}");
                assert!(text.contains("id: number,"), "got:\n{text}");
                assert!(text.contains("nickname?: string,"), "got:\n{text}");
                assert!(text.contains("tags: Array<string>,"), "got:\n{text}");
                assert!(
                    text.contains("kind: \"free\" | \"paid\","),
                    "string-literal union; got:\n{text}"
                );
                assert!(glyph_parser::parse(&text).is_ok());
            }
            Err(GenError::NodeMissing)
            | Err(GenError::TypescriptMissing)
            | Err(GenError::TypescriptUnsupported) => {
                // Toolchain absent or incompatible: the command's clean
                // Missing error holds, and the test skips (fails under CI).
                crate::test_support::tool_missing("node + a supported typescript");
            }
            Err(e) => panic!("unexpected gen dts error: {e}"),
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// G208. A member that is not a property (a method, a call or construct
    /// signature, an index signature) has no wire shape, so the reader drops
    /// it. Dropping it silently turned a method-bearing API into a record with
    /// one field and a report of `1 type(s) written` with no note, so a user
    /// lost the whole method surface and was told nothing. Every dropped member
    /// now gets a note naming the owner, the member and the reason.
    #[test]
    fn dts_notes_every_dropped_method_signature() {
        let dir = std::env::temp_dir().join(format!("glyph-dts-methods-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("client.d.ts");
        std::fs::write(
            &src,
            "export interface Client { url: string; fetch(path: string): Promise<string>; close(): void; }",
        )
        .unwrap();

        match dts(&src, &dir.join("out"), &Renames::new()) {
            Ok(report) => {
                let text = std::fs::read_to_string(&report.out_file).unwrap();
                assert!(text.contains("type Client = { url: string }"), "got:\n{text}");
                let dropped: Vec<&String> = report
                    .notes
                    .iter()
                    .filter(|n| n.contains("no wire shape"))
                    .collect();
                assert_eq!(dropped.len(), 2, "one note per dropped member; notes: {:?}", report.notes);
                assert!(
                    dropped.iter().any(|n| n.contains("`Client.fetch`") && n.contains("method signature")),
                    "names the method and its owner; notes: {:?}",
                    report.notes
                );
                assert!(
                    dropped.iter().any(|n| n.contains("`Client.close`")),
                    "every dropped member, not the first; notes: {:?}",
                    report.notes
                );
                // The reason tells the user what to do instead of the record.
                assert!(
                    dropped.iter().all(|n| n.contains("call it on a value obtained from the package")),
                    "notes: {:?}",
                    report.notes
                );
            }
            Err(GenError::NodeMissing)
            | Err(GenError::TypescriptMissing)
            | Err(GenError::TypescriptUnsupported) => crate::test_support::tool_missing("node + a supported typescript"),
            Err(e) => panic!("unexpected gen dts error: {e}"),
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// G108. A field typed by a class the `.d.ts` declares, or by a host type
    /// with no Glyph spelling, used to be a reference to a name never written,
    /// and `glyph build` reported it as an unresolved name. A class now
    /// materializes as `type X = extern_ts("import('<package>').X")` and a host
    /// type as `type X = extern_ts("globalThis.X")`, once per name, so the
    /// reference resolves and `tsc` checks every method call against the real
    /// declaration, while the type keeps no descriptor. A utility type stays a
    /// note by name, `Promise` stays unmaterializable under D40 with a note
    /// naming the field, and a host type referenced at an arity the table does
    /// not carry is left unresolved with a note rather than declared at a shape
    /// `tsc` would reject.
    #[test]
    fn dts_materializes_a_class_and_a_host_type_as_extern_ts() {
        let dir = std::env::temp_dir().join(format!("glyph-dts-extern-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // Read by path from inside `node_modules/<package>/`, so the package
        // specifier the `import(...)` anchors to is derivable from the path.
        let pkg = dir.join("node_modules").join("marky");
        std::fs::create_dir_all(&pkg).unwrap();
        let src = pkg.join("index.d.ts");
        std::fs::write(
            &src,
            "export interface Options { gfm: boolean; silent: boolean; }\n\
             export type Trimmed = Omit<Options, \"silent\">;\n\
             export declare class Lexer { constructor(options?: Options); lex(src: string): string[]; }\n\
             export declare class Box<T> { value: T; }\n\
             export interface Doc { lexer: Lexer; opts: Trimmed; pattern: RegExp; title: string; when: Date; \
             index: Map<string, number>; boxed: Box<string>; bytes: Uint8Array<ArrayBuffer>; pending: Promise<string>; }\n",
        )
        .unwrap();

        match dts(&src, &dir.join("out"), &Renames::new()) {
            Ok(report) => {
                let text = std::fs::read_to_string(&report.out_file).unwrap();
                // The header claims a descriptor only for what has one.
                assert!(!text.contains("Every type below"), "got:\n{text}");
                assert!(
                    text.contains("A record or tagged union below validates\n// through `T.parse(value)` when each of its fields has a runtime check."),
                    "got:\n{text}"
                );
                // A class anchors to the package that declares it.
                assert!(text.contains("type Lexer = extern_ts(\"import('marky').Lexer\")"), "got:\n{text}");
                assert!(text.contains("type Box<T> = extern_ts(\"import('marky').Box<T>\")"), "got:\n{text}");
                // A host type anchors to the global, qualified so the module-local
                // alias does not shadow it (`type RegExp = RegExp` is TS2456).
                assert!(text.contains("type RegExp = extern_ts(\"globalThis.RegExp\")"), "got:\n{text}");
                assert!(text.contains("type Date = extern_ts(\"globalThis.Date\")"), "got:\n{text}");
                assert!(text.contains("type Map<K, V> = extern_ts(\"globalThis.Map<K, V>\")"), "got:\n{text}");
                // Once per name: the record references them by name.
                assert_eq!(text.matches("type RegExp =").count(), 1, "got:\n{text}");
                assert!(text.contains("lexer: Lexer,"), "got:\n{text}");
                assert!(text.contains("pattern: RegExp,"), "got:\n{text}");
                assert!(text.contains("index: Map<string, number>,"), "got:\n{text}");
                assert!(text.contains("boxed: Box<string>,"), "got:\n{text}");
                // D101: the utility type's alias body, Promise (D40) and a host
                // type at an arity the table does not carry are each `unknown`
                // at the smallest position holding them, with a comment above
                // the declaration. None of them gets a declaration.
                assert!(text.contains("pub type Trimmed = unknown"), "got:\n{text}");
                assert!(text.contains("// `Trimmed` is `unknown`: the source type is `Omit<"), "got:\n{text}");
                assert!(!text.contains("type Promise"), "got:\n{text}");
                assert!(!text.contains("type Uint8Array"), "got:\n{text}");
                assert!(text.contains("bytes: unknown,"), "got:\n{text}");
                assert!(text.contains("pending: unknown,"), "got:\n{text}");
                assert!(text.contains("// `Doc.pending` is `unknown`: the source type is `Promise<string>`"), "got:\n{text}");
                assert!(text.contains("// `Doc.bytes` is `unknown`: the source type is `Uint8Array<ArrayBuffer>`"), "got:\n{text}");
                assert!(glyph_parser::parse(&text).is_ok());

                let replaced: Vec<&String> = report.notes.iter().filter(|n| n.contains("D101")).collect();
                let names = |needle: &str| replaced.iter().filter(|n| n.contains(needle)).count();
                assert_eq!(names("`Omit"), 1, "notes: {:?}", report.notes);
                assert!(
                    replaced.iter().any(|n| n.contains("`Omit") && n.contains("`Trimmed`")),
                    "the note says where the replacement is; notes: {:?}",
                    report.notes
                );
                assert!(
                    replaced
                        .iter()
                        .any(|n| n.contains("`Promise") && n.contains("`Doc.pending`") && n.contains("D40")),
                    "Promise names the field and the decision; notes: {:?}",
                    report.notes
                );
                assert!(
                    replaced.iter().any(|n| n.contains("`Uint8Array") && n.contains("`Doc.bytes`")),
                    "an arity the table does not carry names the field; notes: {:?}",
                    report.notes
                );
                for anchored in ["`Lexer`", "`RegExp`", "`Date`", "`Map`", "`Box`"] {
                    assert_eq!(names(anchored), 0, "{anchored} resolved; notes: {:?}", report.notes);
                }
            }
            Err(GenError::NodeMissing)
            | Err(GenError::TypescriptMissing)
            | Err(GenError::TypescriptUnsupported) => crate::test_support::tool_missing("node + a supported typescript"),
            Err(e) => panic!("unexpected gen dts error: {e}"),
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// G776. A `WebAssembly.Module` or `WebAssembly.Memory` field anchors to
    /// the lib.dom host class under the flattened name the reader writes, so
    /// the reference resolves instead of dangling.
    #[test]
    fn dts_anchors_a_webassembly_class_to_the_host() {
        let dir = std::env::temp_dir().join(format!("glyph-dts-wasm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("wasm.d.ts");
        std::fs::write(
            &src,
            "export interface Mod { module: WebAssembly.Module; memory: WebAssembly.Memory; }\n",
        )
        .unwrap();

        match dts(&src, &dir.join("out"), &Renames::new()) {
            Ok(report) => {
                let text = std::fs::read_to_string(&report.out_file).unwrap();
                assert!(
                    text.contains("type WebAssemblyModule = extern_ts(\"globalThis.WebAssembly.Module\")"),
                    "got:\n{text}"
                );
                assert!(
                    text.contains("type WebAssemblyMemory = extern_ts(\"globalThis.WebAssembly.Memory\")"),
                    "got:\n{text}"
                );
                assert!(text.contains("module: WebAssemblyModule"), "got:\n{text}");
                assert!(
                    !report.notes.iter().any(|n| n.contains("could not be resolved")),
                    "notes: {:?}",
                    report.notes
                );
            }
            Err(GenError::NodeMissing)
            | Err(GenError::TypescriptMissing)
            | Err(GenError::TypescriptUnsupported) => crate::test_support::tool_missing("node + a supported typescript"),
            Err(e) => panic!("unexpected gen dts error: {e}"),
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A class can only be anchored to the module that declares it. When the
    /// `.d.ts` is read by a path that is not inside a package, there is no
    /// specifier to write, so a reference to the class is `unknown` (D101),
    /// with a comment, and a note says how to get the anchor.
    #[test]
    fn dts_leaves_a_class_unanchored_when_read_outside_a_package() {
        let dir = std::env::temp_dir().join(format!("glyph-dts-nopkg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("lexer.d.ts");
        std::fs::write(
            &src,
            "export declare class Lexer { lex(src: string): string[]; }\n\
             export interface Doc { lexer: Lexer; pattern: RegExp; }\n",
        )
        .unwrap();

        match dts(&src, &dir.join("out"), &Renames::new()) {
            Ok(report) => {
                let text = std::fs::read_to_string(&report.out_file).unwrap();
                assert!(!text.contains("import("), "no specifier to anchor to; got:\n{text}");
                assert!(text.contains("lexer: unknown"), "the reference is `unknown`; got:\n{text}");
                assert!(
                    text.contains("// `Doc.lexer` is `unknown`: the source type is `Lexer`, and `Lexer` is a class this `.d.ts` declares"),
                    "got:\n{text}"
                );
                // The host type needs no package and still anchors.
                assert!(text.contains("type RegExp = extern_ts(\"globalThis.RegExp\")"), "got:\n{text}");
                assert!(
                    report
                        .notes
                        .iter()
                        .any(|n| n.contains("`Lexer`") && n.contains("glyph gen dts <package>")),
                    "notes: {:?}",
                    report.notes
                );
            }
            Err(GenError::NodeMissing)
            | Err(GenError::TypescriptMissing)
            | Err(GenError::TypescriptUnsupported) => crate::test_support::tool_missing("node + a supported typescript"),
            Err(e) => panic!("unexpected gen dts error: {e}"),
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Two source types that flatten onto one Glyph name must stop the
    /// generator, not produce a file that cannot compile.
    ///
    /// `sanitize_type` is many-to-one, and it runs *after* the `.d.ts` reader's
    /// own uniqueness check, which sees the still-distinct dotted names. Before
    /// this check existed, `gen` printed `2 type(s) written`, exited 0, emitted
    /// `type TokensList` twice, and the next `glyph build` was E0100. `marked`
    /// ships exactly this shape (`Tokens.List` beside a top-level `TokensList`).
    #[test]
    fn dts_refuses_to_write_two_types_under_one_name() {
        let dir = std::env::temp_dir().join(format!("glyph-dts-collide-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("collide.d.ts");
        std::fs::write(
            &src,
            "export declare namespace Tokens { interface List { ordered: boolean; } }\n\
             export interface TokensList { count: number; }\n",
        )
        .unwrap();
        let out = dir.join("out");

        match dts(&src, &out, &Renames::new()) {
            Err(GenError::NameCollision { flat, sources, .. }) => {
                assert_eq!(flat, "TokensList");
                assert!(
                    sources.contains(&"Tokens.List".to_string())
                        && sources.contains(&"TokensList".to_string()),
                    "both sources must be named so one run resolves it; got {sources:?}"
                );
                // Refusing means refusing: no half-written file left behind.
                assert!(
                    !out.join("collide.glyph").exists(),
                    "nothing may be written when the generator refuses"
                );
            }
            Err(GenError::NodeMissing)
            | Err(GenError::TypescriptMissing)
            | Err(GenError::TypescriptUnsupported) => crate::test_support::tool_missing("node + a supported typescript"),
            other => panic!("expected a name collision, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `--rename` resolves the collision, and the choice is recorded in the
    /// header so `glyph regen` replays it instead of failing all over again.
    #[test]
    fn dts_rename_resolves_a_collision_and_is_recorded_for_regen() {
        let dir = std::env::temp_dir().join(format!("glyph-dts-rename-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("collide.d.ts");
        std::fs::write(
            &src,
            "export declare namespace Tokens { interface List { ordered: boolean; } }\n\
             export interface TokensList { count: number; }\n",
        )
        .unwrap();
        let mut renames = Renames::new();
        renames.insert("Tokens.List".to_string(), "ListToken".to_string());

        match dts(&src, &dir.join("out"), &renames) {
            Ok(report) => {
                let text = std::fs::read_to_string(&report.out_file).unwrap();
                assert!(text.contains("type ListToken"), "got:\n{text}");
                assert!(text.contains("type TokensList"), "got:\n{text}");
                assert!(
                    text.contains("--rename Tokens.List=ListToken"),
                    "the choice must survive regeneration; got:\n{text}"
                );
                assert!(glyph_parser::parse(&text).is_ok(), "must compile: {text}");
            }
            Err(GenError::NodeMissing)
            | Err(GenError::TypescriptMissing)
            | Err(GenError::TypescriptUnsupported) => crate::test_support::tool_missing("node + a supported typescript"),
            Err(e) => panic!("unexpected gen dts error: {e}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A relative specifier carrying a runtime extension must still find the
    /// declaration file its types live in.
    ///
    /// `moduleResolution: nodenext` makes the extension mandatory, so every
    /// ESM-authored package writes `export * from "./x.js"`; TypeScript 5's
    /// `allowImportingTsExtensions` adds `./x.ts`, which is what `date-fns`
    /// uses. Both used to resolve to nothing, so a barrel materialized **zero**
    /// types and failed with a message about OpenAPI keys.
    #[test]
    fn dts_follows_a_reexport_whose_specifier_carries_an_extension() {
        let dir = std::env::temp_dir().join(format!("glyph-dts-ext-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.d.ts"), "export interface Alpha { name: string; }\n").unwrap();
        std::fs::write(dir.join("b.d.mts"), "export interface Beta { flag: boolean; }\n").unwrap();

        // `.js`/`.ts` map to `a.d.ts`; `.mjs` maps to `b.d.mts`, not `b.d.ts`.
        for (spec, wanted) in [("./a.js", "Alpha"), ("./a.ts", "Alpha"), ("./b.mjs", "Beta")] {
            let stem = format!("barrel{}", wanted);
            let entry = dir.join(format!("{stem}.d.ts"));
            std::fs::write(&entry, format!("export * from \"{spec}\";\n")).unwrap();

            match dts(&entry, &dir.join("out"), &Renames::new()) {
                Ok(report) => {
                    let text = std::fs::read_to_string(&report.out_file).unwrap();
                    assert!(
                        text.contains(&format!("type {wanted}")),
                        "`{spec}` must resolve to its declaration file; got:\n{text}"
                    );
                }
                Err(GenError::NodeMissing)
                | Err(GenError::TypescriptMissing)
                | Err(GenError::TypescriptUnsupported) => crate::test_support::tool_missing("node + a supported typescript"),
                Err(e) => panic!("unexpected gen dts error for `{spec}`: {e}"),
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dts_walks_namespaces_and_generics() {
        // The shape real SDKs ship: a `declare namespace` of interfaces, a bare
        // cross-reference resolved through the namespace scope, and a generic
        // whose type parameter has no JSON-Schema form (maps to `unknown`).
        // Regression for Linus review 04: this used to materialize nothing.
        let dir = std::env::temp_dir().join(format!("glyph-dts-ns-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("sdk.d.ts");
        std::fs::write(
            &src,
            "export = SDK;\n\
             declare namespace SDK {\n\
               interface Customer { id: string; address: Address; }\n\
               interface Address { city: string; zip?: string; }\n\
               interface Page<T> { items: T[]; total: number; }\n\
             }\n",
        )
        .unwrap();

        match dts(&src, &dir.join("out"), &Renames::new()) {
            Ok(report) => {
                let text = std::fs::read_to_string(&report.out_file).unwrap();
                // Namespaced types materialize under their qualified (sanitized)
                // names, and the bare `Address` reference resolves to the
                // namespaced type.
                assert!(text.contains("type SDKCustomer"), "got:\n{text}");
                assert!(text.contains("type SDKAddress"), "got:\n{text}");
                assert!(text.contains("address: SDKAddress"), "scope-resolved ref; got:\n{text}");
                assert!(text.contains("zip?: string"), "got:\n{text}");
                // A generic keeps its parameter first-class, not erased.
                assert!(text.contains("type SDKPage<T>"), "generic decl keeps <T>; got:\n{text}");
                assert!(text.contains("items: Array<T>"), "generic field keeps T; got:\n{text}");
                assert!(glyph_parser::parse(&text).is_ok(), "generated must parse:\n{text}");
            }
            Err(GenError::NodeMissing)
            | Err(GenError::TypescriptMissing)
            | Err(GenError::TypescriptUnsupported) => crate::test_support::tool_missing("node + a supported typescript"),
            Err(e) => panic!("unexpected gen dts error: {e}"),
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dts_materializes_generics_first_class() {
        // A generic declaration keeps its parameter, and a generic instantiation
        // used in another type keeps its argument, so the materialized type gets
        // a real generic descriptor rather than erasing to `unknown`.
        let dir = std::env::temp_dir().join(format!("glyph-dts-gen-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("g.d.ts");
        std::fs::write(
            &src,
            "export interface User { id: string; name: string; }\n\
             export interface Page<T> { items: T[]; total: number; }\n\
             export interface UserList { page: Page<User>; }\n",
        )
        .unwrap();

        match dts(&src, &dir.join("out"), &Renames::new()) {
            Ok(report) => {
                let text = std::fs::read_to_string(&report.out_file).unwrap();
                assert!(text.contains("type Page<T>"), "generic decl keeps <T>; got:\n{text}");
                assert!(text.contains("items: Array<T>"), "param in a field; got:\n{text}");
                // A generic instantiation keeps its argument.
                assert!(text.contains("page: Page<User>"), "instantiation kept; got:\n{text}");
                assert!(glyph_parser::parse(&text).is_ok(), "generated must parse:\n{text}");
            }
            Err(GenError::NodeMissing)
            | Err(GenError::TypescriptMissing)
            | Err(GenError::TypescriptUnsupported) => crate::test_support::tool_missing("node + a supported typescript"),
            Err(e) => panic!("unexpected gen dts error: {e}"),
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dts_follows_cross_file_reexports() {
        // A multi-file SDK: an index barrel re-exports from sibling files, one of
        // which imports a type from a third. All three must materialize, and the
        // cross-file reference must resolve. Regression for the Linus-04 cross-file
        // gap.
        let dir = std::env::temp_dir().join(format!("glyph-dts-multi-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let lib = dir.join("lib");
        std::fs::create_dir_all(&lib).unwrap();
        std::fs::write(
            dir.join("index.d.ts"),
            "export { Customer } from \"./lib/customer\";\nexport * from \"./lib/order\";\n",
        )
        .unwrap();
        std::fs::write(
            lib.join("customer.d.ts"),
            "import { Address } from \"./address\";\n\
             export interface Customer { id: string; address: Address; }\n",
        )
        .unwrap();
        std::fs::write(
            lib.join("address.d.ts"),
            "export interface Address { city: string; zip?: string; }\n",
        )
        .unwrap();
        std::fs::write(
            lib.join("order.d.ts"),
            "export interface Order { id: string; amount: number; }\n",
        )
        .unwrap();

        match dts(&dir.join("index.d.ts"), &dir.join("out"), &Renames::new()) {
            Ok(report) => {
                let text = std::fs::read_to_string(&report.out_file).unwrap();
                assert!(text.contains("type Customer"), "re-exported type; got:\n{text}");
                assert!(text.contains("type Order"), "`export *` type; got:\n{text}");
                assert!(text.contains("type Address"), "transitively-imported type; got:\n{text}");
                assert!(text.contains("address: Address"), "cross-file ref resolved; got:\n{text}");
                assert!(glyph_parser::parse(&text).is_ok(), "generated must parse:\n{text}");
            }
            Err(GenError::NodeMissing)
            | Err(GenError::TypescriptMissing)
            | Err(GenError::TypescriptUnsupported) => crate::test_support::tool_missing("node + a supported typescript"),
            Err(e) => panic!("unexpected gen dts error: {e}"),
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn zod_generates_or_skips_cleanly() {
        // `glyph gen zod` needs tsx + a resolvable zod. Where either is absent
        // (most CI/sandboxes), it must return a clean Missing/Unsupported error
        // rather than a crash; assert that contract, and the mapping only when
        // the toolchain is present.
        let dir = std::env::temp_dir().join(format!("glyph-zod-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("schemas.ts");
        std::fs::write(
            &src,
            "import { z } from \"zod\";\n\
             export const Account = z.object({ id: z.number(), name: z.string(), \
             nickname: z.string().optional() });\n",
        )
        .unwrap();

        match zod(&src, &dir.join("out"), &Renames::new()) {
            Ok(report) => {
                let text = std::fs::read_to_string(&report.out_file).unwrap();
                assert!(text.contains("type Account = {"), "got:\n{text}");
                assert!(text.contains("id: number,"), "got:\n{text}");
                assert!(text.contains("nickname?: string,"), "got:\n{text}");
                assert!(glyph_parser::parse(&text).is_ok());
            }
            Err(GenError::TsxMissing)
            | Err(GenError::ZodMissing)
            | Err(GenError::ZodUnsupported) => {
                // Toolchain absent; the clean-skip contract holds.
            }
            Err(e) => panic!("unexpected gen zod error: {e}"),
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// R5. A generated file records what generated it, per declaration.
    ///
    /// The prose header has named the source since `gen` shipped, and it is not
    /// enough. It says one file came from one spec; it does not say which
    /// declarations that run wrote, and it carries nothing an agent can compare
    /// against the spec sitting on disk right now. So an agent editing
    /// `petstore::Order` cannot tell the edit is about to be overwritten, and
    /// nothing can answer "does this spec still generate what is committed".
    ///
    /// The record is one line per generated entity, sorted by entity id, under
    /// a versioned opener and a source line carrying the content hash of the
    /// artifact the generator read.
    #[test]
    fn a_generated_file_records_its_source_hash_and_every_entity_it_wrote() {
        let dir = tmp_nm("record").parent().unwrap().to_path_buf();
        let spec = dir.join("petstore.yaml");
        std::fs::write(&spec, PETSTORE).unwrap();
        let out = dir.join("src");
        let report = openapi(&spec, &out, false, false, &Renames::new()).expect("generates");
        let text = std::fs::read_to_string(&report.out_file).unwrap();

        let block: Vec<&str> = text
            .lines()
            .filter(|l| l.starts_with("// glyph-graph") || l.starts_with("// @generated-from"))
            .collect();
        assert_eq!(
            block.first().copied(),
            Some("// glyph-graph 1"),
            "the record opens with its format version; got:\n{text}"
        );
        let hash = content_hash(PETSTORE.as_bytes());
        assert_eq!(
            block.get(1).copied(),
            Some(format!("// @generated-from source openapi {hash} {}", spec.display()).as_str()),
            "the source line carries the target, the hash and the path; got:\n{text}"
        );
        assert_eq!(
            &block[2..],
            [
                "// @generated-from entity petstore::Order",
                "// @generated-from entity petstore::Pet",
            ],
            "one line per entity, sorted by entity id; got:\n{text}"
        );
        assert!(glyph_parser::parse(&text).is_ok(), "must still parse:\n{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// R7. Two runs over one unchanged spec write the same bytes.
    ///
    /// The record is committed and diffed, so a format that reorders between
    /// runs recreates exactly the churn the formatter exists to prevent. This
    /// is the whole acceptance test for the serialization: serialize twice,
    /// compare bytes.
    #[test]
    fn two_runs_over_one_spec_write_identical_bytes() {
        let dir = tmp_nm("stable").parent().unwrap().to_path_buf();
        let spec = dir.join("petstore.yaml");
        std::fs::write(&spec, PETSTORE).unwrap();
        let out = dir.join("src");

        let first = openapi(&spec, &out, false, false, &Renames::new()).expect("generates");
        let a = std::fs::read_to_string(&first.out_file).unwrap();
        let second = openapi(&spec, &out, false, false, &Renames::new()).expect("regenerates");
        let b = std::fs::read_to_string(&second.out_file).unwrap();
        assert_eq!(a, b, "regenerating unchanged input rewrote different bytes");

        // The other half. An edit to the spec that changes no type still moves
        // the recorded hash, because the question the record answers is whether
        // the artifact is the one this file was generated from, not whether a
        // rerun would emit the same types. Before the record existed these two
        // runs produced identical files, which is the staleness nothing could
        // see.
        std::fs::write(&spec, PETSTORE.replace("title: Petstore", "title: Petstore v2")).unwrap();
        let third = openapi(&spec, &out, false, false, &Renames::new()).expect("regenerates");
        let c = std::fs::read_to_string(&third.out_file).unwrap();
        assert_ne!(
            a, c,
            "a spec edit that changed no type left the file byte-identical, so nothing \
             on disk records that it was generated from different bytes"
        );
        assert_eq!(
            a.lines().filter(|l| !l.contains("@generated-from source")).count(),
            c.lines().filter(|l| !l.contains("@generated-from source")).count(),
            "only the source line moved, so the diff is one line"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Every declaration the run wrote is listed, not only the types.
    ///
    /// `--client` emits a function per operation, and an agent editing one of
    /// those loses the edit on the next `regen` exactly as it would in a type.
    /// A record covering types alone would report absence for a declaration it
    /// generated, which is the one thing this whole file is for.
    #[test]
    fn a_generated_client_function_is_in_the_record_too() {
        let dir = tmp_nm("client").parent().unwrap().to_path_buf();
        let spec = dir.join("petstore.yaml");
        std::fs::write(&spec, PETSTORE_WITH_PATHS).unwrap();
        let out = dir.join("src");
        let report = openapi(&spec, &out, true, false, &Renames::new()).expect("generates");
        let text = std::fs::read_to_string(&report.out_file).unwrap();
        assert!(
            text.contains("// @generated-from entity petstore::listPets"),
            "the client function is a generated declaration; got:\n{text}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    const PETSTORE: &str = "openapi: 3.0.0\ninfo:\n  title: Petstore\n  version: \"1.0\"\n\
                            components:\n  schemas:\n    Order:\n      type: object\n      \
                            required: [id, status]\n      properties:\n        id: { type: string }\n        \
                            status: { type: string, enum: [placed, shipped] }\n    Pet:\n      \
                            type: object\n      required: [name]\n      properties:\n        \
                            name: { type: string }\n";

    const PETSTORE_WITH_PATHS: &str = "openapi: 3.0.0\ninfo:\n  title: Petstore\n  version: \"1.0\"\n\
                            paths:\n  /pets:\n    get:\n      operationId: listPets\n      \
                            responses:\n        \"200\":\n          description: ok\n\
                            components:\n  schemas:\n    Pet:\n      type: object\n      \
                            required: [name]\n      properties:\n        name: { type: string }\n";
}

#[cfg(test)]
mod helper_race_tests {
    use super::*;

    /// The helper's temp path must be unique per call, not per process.
    ///
    /// Rust runs tests as threads in one process, so a path keyed only on the
    /// process id gave every concurrent `gen` the same file: the first to
    /// finish deleted it while the next was still starting node, and four
    /// `dts_*` tests failed together in CI with `Cannot find module
    /// '/tmp/glyph-ts-to-schema-4630.mjs'`. It reproduced roughly never on a
    /// fast local disk, which is why this drives the collision directly instead
    /// of running the real tests and hoping.
    #[test]
    fn concurrent_helper_runs_do_not_share_a_temp_path() {
        use std::collections::HashSet;
        use std::sync::{Arc, Mutex};

        let seen: Arc<Mutex<HashSet<String>>> = Arc::new(Mutex::new(HashSet::new()));
        let mut handles = Vec::new();
        for _ in 0..16 {
            let seen = Arc::clone(&seen);
            handles.push(std::thread::spawn(move || {
                // `run_helper` writes the script, runs it, then removes it. A
                // runner that does not exist returns before any of that matters,
                // so this exercises the naming without needing node installed.
                let path = helper_temp_path("glyph-race-probe");
                seen.lock().unwrap().insert(path.to_string_lossy().into_owned());
            }));
        }
        for h in handles {
            h.join().expect("thread panicked");
        }
        assert_eq!(
            seen.lock().unwrap().len(),
            16,
            "sixteen concurrent calls must produce sixteen distinct paths"
        );
    }
}
