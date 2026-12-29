//! Build-output support: the runtime prelude + a generated `tsconfig.json`,
//! written into a build's `--out` directory so the emitted TypeScript can be
//! type-checked with `tsc -p <out>/tsconfig.json` against real types rather
//! than `any`.
//!
//! The runtime (`glyph-compiler/runtime/`) is embedded into the binary at
//! compile time, so a shipped `glyph` carries it. A program's own external
//! dependencies (npm packages, sibling modules) are not the compiler's to
//! provide; as a convention, ambient declarations placed in a `<src>/.types/`
//! directory are copied alongside the output and picked up by the generated
//! `tsconfig.json` (this is how the example programs supply their React and
//! `api/users` stubs).
//!
//! An installed npm package that ships its own types (or has an `@types/*`
//! companion) needs no such stub. The build emits `.ts` into an out directory
//! that is not inside the project, so a bare `import { z } from "zod"` cannot
//! reach the project's `node_modules` by the usual upward walk. To fix that,
//! `write_build_support` locates the project's `node_modules` (walking up from
//! the source directory) and injects a `"*"` `paths` entry pointing at it, so
//! `tsc` resolves installed packages against the project's real dependencies.
//! The emitter emits project-internal imports as *relative* specifiers, so the
//! `"*"` wildcard only ever catches external (bare) package imports.

use std::path::{Path, PathBuf};

/// (out-relative path, contents). The runtime prelude and stdlib type surface,
/// embedded from `glyph-compiler/runtime/`. Written under a dotted directory so
/// it never collides with a module named `std`.
const RUNTIME_FILES: &[(&str, &str)] = &[
    (
        ".glyph-runtime/std/result.ts",
        include_str!("../../../runtime/std/result.ts"),
    ),
    (
        ".glyph-runtime/std/option.ts",
        include_str!("../../../runtime/std/option.ts"),
    ),
    (
        ".glyph-runtime/std/nullable.ts",
        include_str!("../../../runtime/std/nullable.ts"),
    ),
    (
        ".glyph-runtime/std/schema.ts",
        include_str!("../../../runtime/std/schema.ts"),
    ),
    // The depth limit's enforcement (D50). Not a `std` module: the resolver
    // does not seed it, so only emitted code and `std/schema` import it, and
    // it is written into every build like the bootstrap.
    (
        ".glyph-runtime/internal/depth.ts",
        include_str!("../../../runtime/internal/depth.ts"),
    ),
    (
        ".glyph-runtime/std/array.ts",
        include_str!("../../../runtime/std/array.ts"),
    ),
    (
        ".glyph-runtime/std/string.ts",
        include_str!("../../../runtime/std/string.ts"),
    ),
    (
        ".glyph-runtime/std/io.ts",
        include_str!("../../../runtime/std/io.ts"),
    ),
    (
        ".glyph-runtime/std/json.ts",
        include_str!("../../../runtime/std/json.ts"),
    ),
    (
        ".glyph-runtime/std/bytes.ts",
        include_str!("../../../runtime/std/bytes.ts"),
    ),
    (
        ".glyph-runtime/std/net.ts",
        include_str!("../../../runtime/std/net.ts"),
    ),
    (
        ".glyph-runtime/std/url.ts",
        include_str!("../../../runtime/std/url.ts"),
    ),
    (
        ".glyph-runtime/std/dns.ts",
        include_str!("../../../runtime/std/dns.ts"),
    ),
    (
        ".glyph-runtime/std/tls.ts",
        include_str!("../../../runtime/std/tls.ts"),
    ),
    (
        ".glyph-runtime/std/fs.ts",
        include_str!("../../../runtime/std/fs.ts"),
    ),
    (
        ".glyph-runtime/std/process.ts",
        include_str!("../../../runtime/std/process.ts"),
    ),
    (
        ".glyph-runtime/std/stream.ts",
        include_str!("../../../runtime/std/stream.ts"),
    ),
    (
        ".glyph-runtime/std/test.ts",
        include_str!("../../../runtime/std/test.ts"),
    ),
    (
        ".glyph-runtime/std/record.ts",
        include_str!("../../../runtime/std/record.ts"),
    ),
    (
        ".glyph-runtime/std/time.ts",
        include_str!("../../../runtime/std/time.ts"),
    ),
    (
        ".glyph-runtime/std/http.ts",
        include_str!("../../../runtime/std/http.ts"),
    ),
    (
        ".glyph-runtime/std/fetch.ts",
        include_str!("../../../runtime/std/fetch.ts"),
    ),
    (
        ".glyph-runtime/std/store.ts",
        include_str!("../../../runtime/std/store.ts"),
    ),
    (
        ".glyph-runtime/std/task.ts",
        include_str!("../../../runtime/std/task.ts"),
    ),
    (
        ".glyph-runtime/std/regex.ts",
        include_str!("../../../runtime/std/regex.ts"),
    ),
    (
        ".glyph-runtime/std/html.ts",
        include_str!("../../../runtime/std/html.ts"),
    ),
    (
        ".glyph-runtime/std/set.ts",
        include_str!("../../../runtime/std/set.ts"),
    ),
    (
        ".glyph-runtime/std/path.ts",
        include_str!("../../../runtime/std/path.ts"),
    ),
    (
        ".glyph-runtime/std/crypto.ts",
        include_str!("../../../runtime/std/crypto.ts"),
    ),
    (
        ".glyph-runtime/std/math.ts",
        include_str!("../../../runtime/std/math.ts"),
    ),
    (
        ".glyph-runtime/std/random.ts",
        include_str!("../../../runtime/std/random.ts"),
    ),
    (
        ".glyph-runtime/std/encoding.ts",
        include_str!("../../../runtime/std/encoding.ts"),
    ),
    (
        ".glyph-runtime/std/log.ts",
        include_str!("../../../runtime/std/log.ts"),
    ),
    (
        ".glyph-runtime/std/collections.ts",
        include_str!("../../../runtime/std/collections.ts"),
    ),
    (
        ".glyph-runtime/std/sqlite.ts",
        include_str!("../../../runtime/std/sqlite.ts"),
    ),
    (
        ".glyph-runtime/std/decimal.ts",
        include_str!("../../../runtime/std/decimal.ts"),
    ),
    (
        ".glyph-runtime/std/bigint.ts",
        include_str!("../../../runtime/std/bigint.ts"),
    ),
    (
        ".glyph-runtime/std/taint.ts",
        include_str!("../../../runtime/std/taint.ts"),
    ),
    (
        ".glyph-runtime/std/intl.ts",
        include_str!("../../../runtime/std/intl.ts"),
    ),
    (
        ".glyph-runtime/std/timers.ts",
        include_str!("../../../runtime/std/timers.ts"),
    ),
    (
        ".glyph-runtime/std/websocket.ts",
        include_str!("../../../runtime/std/websocket.ts"),
    ),
    (
        ".glyph-runtime/std/dom.ts",
        include_str!("../../../runtime/std/dom.ts"),
    ),
    (
        ".glyph-runtime/std/storage.ts",
        include_str!("../../../runtime/std/storage.ts"),
    ),
    (
        ".glyph-runtime/std/console.ts",
        include_str!("../../../runtime/std/console.ts"),
    ),
    (
        ".glyph-runtime/glyph-bootstrap.ts",
        include_str!("../../../runtime/glyph-bootstrap.ts"),
    ),
    (
        ".glyph-runtime/glyph-prelude.d.ts",
        include_str!("../../../runtime/glyph-prelude.d.ts"),
    ),
    (
        ".glyph-runtime/glyph-stdlib.d.ts",
        include_str!("../../../runtime/glyph-stdlib.d.ts"),
    ),
];

/// The bundled Node builtin shim, written only when the project has no
/// `@types/node` (with `@types/node` installed we prefer it and skip this to
/// avoid a duplicate `declare module "fs"` conflict).
/// `build.rs` also reads the shim's `declare module` names, so a `import fs`
/// is not mistaken for an unresolvable local import.
pub(crate) const NODE_SHIMS: (&str, &str) = (
    ".glyph-runtime/glyph-node-shims.d.ts",
    include_str!("../../../runtime/glyph-node-shims.d.ts"),
);

/// The element constructors JSX lowers to (D86), written only into a build
/// whose emitted output imports them. The file imports `react/jsx-runtime`, so
/// writing it into a build with no React installed would put a module `tsc`
/// cannot resolve inside the generated config's `include`.
pub(crate) const JSX_RUNTIME: (&str, &str) = (
    ".glyph-runtime/internal/react.ts",
    include_str!("../../../runtime/internal/react.ts"),
);

/// The specifier tail every JSX-rendering module imports `JSX_RUNTIME` by.
pub(crate) const JSX_RUNTIME_IMPORT: &str = ".glyph-runtime/internal/react\"";

/// The generated `tsconfig.json`. `paths` resolves `std/*` imports to the
/// bundled runtime; `include` covers the emitted output, the runtime, and any
/// project-supplied ambient declarations copied from `<src>/.types/`. The
/// relative `paths` entry resolves against the tsconfig's own directory (TS
/// 4.1+), so no `baseUrl` is needed — and `baseUrl` is deprecated as of
/// TypeScript 6, which would make `--check` fail on a current toolchain.
///
/// `{excludes}` is filled with the output directories of any projects nested
/// inside this one (D41). `include`'s `**/*.ts` would otherwise reach down into
/// them, and the outer project would type-check a nested project's emitted
/// files under the *outer* project's configuration: without the nested
/// project's `.types/**/*.d.ts`, without its `node_modules`. That check is not
/// the one that project asked for, and it fails on code that is correct, while
/// the nested project's own `tsc` run passes. Excluding them leaves each
/// project checked exactly once, by its own config.
///
/// `{node_modules_paths}` is filled with a `"*"` entry pointing at the
/// project's `node_modules` when one is found, so installed packages resolve;
/// it is empty otherwise (behavior identical to a project with no dependencies).
///
/// `{own}` is what `include` says of the emitted modules: `**/*.ts` when every
/// `.ts` in the output directory is Glyph's, and the files by name when it also
/// holds hand-written TypeScript, which has a type check of its own.
///
/// `{base}` leads from the config to the output directory. It is empty for a
/// config in the output directory, and `../` for one in `.glyph-runtime/`; see
/// `write_tsconfig`.
const TSCONFIG_TEMPLATE: &str = r#"{
  "compilerOptions": {
    "strict": true,
    "noEmit": true,
    "target": "es2022",
    "lib": ["es2022", "dom"],
    "module": "esnext",
    "moduleResolution": "bundler",
    "skipLibCheck": true,
    "types": [{node_types}]{type_roots},
    "paths": {
      "std/*": ["./{base}.glyph-runtime/std/*"]{node_modules_paths}
    }
  },
  "include": [
{own}
    "{base}.glyph-runtime/**/*.ts",
    "{base}.glyph-runtime/**/*.d.ts",
    "{base}.types/**/*.d.ts"
  ]{excludes}
}
"#;

/// Build the `tsconfig.json` text, wiring the project's `node_modules` into
/// `paths` when one was found so bare package imports resolve. Absolute path
/// values are used verbatim by TypeScript (no `baseUrl` required); backslashes
/// are escaped so a Windows path stays valid JSON.
///
/// When the project has `@types/node`, its full Node typings are loaded
/// (`types: ["node"]` with an explicit `typeRoots` pointing at the project's
/// `@types`, since the out dir sits outside the project). Otherwise `types: []`
/// keeps the ambient global surface minimal and the bundled Node shim (written
/// separately) covers the common builtins.
fn tsconfig_json(
    node_modules: Option<&Path>,
    has_types_node: bool,
    nested_out_dirs: &[String],
    only: Option<&[String]>,
    base: &str,
) -> String {
    let own = match only {
        None => format!("    \"{base}**/*.ts\","),
        Some(files) => files
            .iter()
            .filter(|f| f.ends_with(".ts") && !f.ends_with(".d.ts"))
            .map(String::as_str)
            .chain(["**/*.d.ts"])
            .map(|f| format!("    \"{base}{f}\","))
            .collect::<Vec<_>>()
            .join("\n"),
    };
    // Both the directory itself and everything under it: TypeScript's `exclude`
    // does not imply the subtree, and the emitted modules sit inside it.
    let excludes = if nested_out_dirs.is_empty() {
        String::new()
    } else {
        let entries: Vec<String> = nested_out_dirs
            .iter()
            .flat_map(|d| {
                let d = d.trim_end_matches('/').replace('\\', "/");
                [format!("    \"{base}{d}\""), format!("    \"{base}{d}/**/*\"")]
            })
            .collect();
        format!(",\n  \"exclude\": [\n{}\n  ]", entries.join(",\n"))
    };
    let node_modules_paths = match node_modules {
        Some(nm) => {
            let nm = nm.to_string_lossy().replace('\\', "\\\\");
            // `@types/*` is tried BEFORE the bare package. A `paths` entry
            // short-circuits on the first candidate that *resolves to a module*,
            // even one with no type declarations, so listing the package first
            // makes a typeless JS package (`pg`, `react`, `express`, `lodash`,
            // and the rest of the "ships JS, types live in `@types/*`"
            // ecosystem) resolve to its untyped `.js` and report an implicit
            // `any` (TS7016) instead of falling through to its `@types`
            // companion. Trying `@types/<pkg>` first fixes that; a package that
            // ships its own types has no `@types` entry to match, so it falls
            // through to the bare path and uses its bundled declarations.
            format!(",\n      \"*\": [\"{nm}/@types/*\", \"{nm}/*\"]")
        }
        None => String::new(),
    };
    let (node_types, type_roots) = if has_types_node {
        let nm = node_modules
            .expect("has_types_node implies a node_modules")
            .to_string_lossy()
            .replace('\\', "\\\\");
        (
            "\"node\"".to_string(),
            format!(",\n    \"typeRoots\": [\"{nm}/@types\"]"),
        )
    } else {
        (String::new(), String::new())
    };
    TSCONFIG_TEMPLATE
        .replace("{node_modules_paths}", &node_modules_paths)
        .replace("{node_types}", &node_types)
        .replace("{type_roots}", &type_roots)
        .replace("{excludes}", &excludes)
        .replace("{own}", &own)
        .replace("{base}", base)
}

/// Where the config goes when the output directory's `tsconfig.json` is the
/// user's own.
const OWN_TSCONFIG: &str = ".glyph-runtime/tsconfig.json";

/// Write the generated config into `out`, and say so when it could not go in
/// `tsconfig.json`: a build into the project's own folder, or into a folder of
/// hand-written TypeScript, finds the user's config there. That one is left as
/// it is, and Glyph's goes in `.glyph-runtime/`, where `check_with_tsc` looks
/// first, so the type check runs with the settings Glyph needs either way.
fn write_tsconfig(out: &Path, text_at: impl Fn(&str) -> String) -> std::io::Result<Option<String>> {
    let shared = out.join("tsconfig.json");
    let own = out.join(OWN_TSCONFIG);
    let users = match std::fs::read_to_string(&shared) {
        Ok(text) => !text.trim().is_empty() && !is_generated_tsconfig(&text),
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
    };
    if users {
        crate::outfile::write_if_changed(&own, text_at("../"))?;
        return Ok(Some(format!(
            "{} is not a file Glyph generated, so it is left as it is. The type check uses {}.",
            shared.display(),
            own.display()
        )));
    }
    let _ = std::fs::remove_file(&own);
    crate::outfile::write_if_changed(&shared, text_at(""))?;
    Ok(None)
}

/// True when `text` is a `tsconfig.json` some version of `glyph build` wrote:
/// the options `TSCONFIG_TEMPLATE` has and no other, mapping `std/*` onto the
/// runtime beside it. `baseUrl` is one the first versions wrote.
fn is_generated_tsconfig(text: &str) -> bool {
    const OPTIONS: [&str; 11] = [
        "strict", "noEmit", "target", "lib", "module", "moduleResolution", "skipLibCheck",
        "types", "typeRoots", "baseUrl", "paths",
    ];
    let Ok(config) = serde_json::from_str::<serde_json::Value>(text) else {
        return false;
    };
    let only = |value: &serde_json::Value, known: &[&str]| {
        value
            .as_object()
            .is_some_and(|map| map.keys().all(|k| known.contains(&k.as_str())))
    };
    let options = &config["compilerOptions"];
    only(&config, &["compilerOptions", "include", "exclude"])
        && only(options, &OPTIONS)
        && options["paths"]["std/*"] == serde_json::json!(["./.glyph-runtime/std/*"])
}

/// Whether the project has `@types/node` installed (so its full Node typings can
/// be preferred over the bundled shim).
fn has_types_node(node_modules: Option<&Path>) -> bool {
    node_modules
        .map(|nm| nm.join("@types/node").join("package.json").is_file())
        .unwrap_or(false)
}

/// Find the *project's* `node_modules` by walking up from the (canonicalized)
/// source directory, returning the nearest one at or below the project root.
///
/// The walk stops at the project root — the nearest ancestor holding a `.git`
/// directory or a `package.json` — and never climbs above it. Without that
/// boundary the walk could reach an unrelated `node_modules` in a parent (a
/// stray one in `$HOME` is common) and point `tsc` at the wrong dependencies.
/// So: the nearest `node_modules` within the project wins; if the root is
/// reached with none found, the project simply has no installed dependencies in
/// scope and this returns `None` (the tsconfig then omits the wildcard, behaving
/// exactly as it did before installed-package resolution existed).
///
/// Shared with `gen dts <pkg>`, which resolves an installed package's types out
/// of the same project `node_modules`.
pub(crate) fn find_project_node_modules(src: &Path) -> Option<PathBuf> {
    let start = src.canonicalize().ok()?;
    let mut dir: &Path = &start;
    loop {
        // A `node_modules` at this level is the project's dependencies; nearest
        // wins. Checked before the root marker so a root that carries both
        // `package.json` and `node_modules` (the common case) resolves.
        let candidate = dir.join("node_modules");
        if candidate.is_dir() {
            return Some(candidate);
        }
        // Reached the repository root with no `node_modules` at or below it:
        // stop rather than climb into an unrelated ancestor's dependencies (a
        // stray `$HOME/node_modules` is common). The stop is `.git` only, never
        // the first `package.json`: since D41 a nested app carries a marker
        // manifest, and stopping there would lose sight of a monorepo's hoisted
        // `node_modules` and leave every npm import untyped.
        if dir.join(".git").exists() {
            return None;
        }
        dir = dir.parent()?;
    }
}

/// The stem (e.g. `"array"`) of a `RUNTIME_FILES` entry under `.glyph-runtime/std/`,
/// or `None` for an entry outside `std/` (the bootstrap and the two `.d.ts`
/// files, which are not part of the reachability graph and are always written).
fn std_stem(rel: &str) -> Option<&str> {
    rel.strip_prefix(".glyph-runtime/std/")
        .and_then(|f| f.strip_suffix(".ts"))
}

/// Every `.ts`/`.tsx` file under `dir`, recursively, or an empty vector when
/// `dir` is not a directory.
///
/// Symlinks are followed, because a project that shares one shim between two
/// build roots is likely to link it into each `<src>/extern/`, and a shim the
/// walk skips is a shim whose std imports get pruned. `seen` holds the canonical
/// path of each directory already walked so a cycle (`extern/loop -> ..`)
/// terminates. A read that fails is skipped rather than raised: this walk only
/// decides how much of the runtime to keep, and the staging copy right after it
/// reports a genuinely unreadable `<src>/extern/`.
fn extern_shims(dir: &Path) -> Vec<std::path::PathBuf> {
    fn walk(
        dir: &Path,
        seen: &mut indexmap::IndexSet<std::path::PathBuf>,
        out: &mut Vec<std::path::PathBuf>,
    ) {
        let canonical = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        if !seen.insert(canonical) {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            // `metadata` resolves a link, so a link to a file reports as a file
            // and a broken link has no metadata at all and is skipped.
            let Ok(meta) = std::fs::metadata(&path) else {
                continue;
            };
            if meta.is_dir() {
                walk(&path, seen, out);
            } else if meta.is_file()
                && path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.ends_with(".ts") || n.ends_with(".tsx"))
            {
                out.push(path);
            }
        }
    }

    let mut out = Vec::new();
    if dir.is_dir() {
        walk(dir, &mut indexmap::IndexSet::new(), &mut out);
    }
    out
}

/// The `std/*` modules a build must materialize: every module reachable from
/// what the emitted program actually imports, closed over each std module's own
/// sibling imports (`array.ts` imports `option.ts`, for instance), plus `result`
/// and the bootstrap, which every emitted module pulls in unconditionally (see
/// `bootstrap_specifier` in `glyph-emit`) regardless of what the *program*
/// imports.
///
/// This is what keeps a one-import program from materializing all 36 bundled
/// std modules on every build (G115) — seven of which (`dns`, `fs`, `http`,
/// `net`, `process`, `sqlite`, `tls`) are Node-only and unusable, dead weight at
/// best, in a browser bundle. `emitted` is the list of `.ts` rel paths this
/// build just wrote to `out` (`BuildReport::emitted`); their contents are read
/// back off disk rather than threaded through in memory, since `write_build_support`
/// runs after they are written and this keeps the reachability walk decoupled
/// from the emitter's in-memory representation.
///
/// The emitted program is not the only thing the generated tsconfig type-checks.
/// Hand-written TypeScript under `<src>/extern/` is staged into `<out>/extern/`,
/// is covered by the tsconfig `include`, and reaches the stdlib through the
/// deliberate `"std/*"` path mapping (D29). A std module only a shim imports is
/// therefore reachable, and pruning it turns a build that passed into
/// `TS2307: Cannot find module 'std/time'`. The shims are read from `<src>`
/// rather than from the staged copy in `<out>`: this runs before the staging
/// pass below, so `<out>/extern/` is either absent (a first build) or a previous
/// build's copy, and `copy_dir` never deletes, so a shim removed from `<src>`
/// would go on holding its std modules alive forever.
fn reachable_std_modules(
    out: &Path,
    src: &Path,
    emitted: &[String],
) -> indexmap::IndexSet<String> {
    use indexmap::IndexSet;

    // Every std module a bundled runtime file (not the program) imports from a
    // sibling, e.g. `std/array.ts`'s `import { ... } from "./option"`. Built by
    // scanning the embedded runtime sources themselves rather than hand-maintained,
    // so a new cross-module `std/*` import stays correct with no second place to
    // update.
    fn sibling_imports(ts: &str) -> IndexSet<String> {
        let mut out = IndexSet::new();
        let mut rest = ts;
        while let Some(idx) = rest.find("from \"./") {
            let after = &rest[idx + "from \"./".len()..];
            let name: String = after.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
            let len = name.len();
            if !name.is_empty() {
                out.insert(name);
            }
            rest = &after[len..];
        }
        out
    }

    // Same scan, applied to a program's own emitted `.ts`: what it imports is a
    // relative specifier ending in `.glyph-runtime/std/<name>` (see
    // `runtime_specifier` in `glyph-emit`), regardless of how many `../` reach it.
    fn program_std_imports(ts: &str) -> IndexSet<String> {
        let mut out = IndexSet::new();
        let mut rest = ts;
        const MARK: &str = ".glyph-runtime/std/";
        while let Some(idx) = rest.find(MARK) {
            let after = &rest[idx + MARK.len()..];
            let name: String = after.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
            let len = name.len();
            if !name.is_empty() {
                out.insert(name);
            }
            rest = &after[len..];
        }
        out
    }

    // What a hand-written `extern/*.ts` shim imports. A shim may spell a std
    // module either way: bare `std/<name>`, which the generated tsconfig maps
    // onto the bundled runtime, or the relative `../.glyph-runtime/std/<name>`
    // the emitter itself uses. Both are legal, so both count. Requiring the
    // match to sit right after a quote or after `.glyph-runtime/` is what keeps
    // an unrelated path like `./mystd/x` from registering as a std module.
    fn extern_std_imports(ts: &str) -> IndexSet<String> {
        let mut out = IndexSet::new();
        const MARK: &str = "std/";
        let mut from = 0;
        while let Some(idx) = ts[from..].find(MARK) {
            let at = from + idx;
            let after = &ts[at + MARK.len()..];
            let name: String = after.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
            from = at + MARK.len() + name.len();
            if name.is_empty() {
                continue;
            }
            let before = &ts[..at];
            let quoted = before.ends_with('"') || before.ends_with('\'') || before.ends_with('`');
            if quoted || before.ends_with(".glyph-runtime/") {
                out.insert(name);
            }
        }
        out
    }

    let adjacency: Vec<(&str, IndexSet<String>)> = RUNTIME_FILES
        .iter()
        .filter_map(|(rel, contents)| std_stem(rel).map(|stem| (stem, sibling_imports(contents))))
        .collect();

    // `result` is always reachable: the bootstrap (always written) imports it
    // unconditionally, and every emitted module imports the bootstrap.
    let mut reached: IndexSet<String> = IndexSet::new();
    reached.insert("result".to_string());
    for rel in emitted {
        if let Ok(ts) = std::fs::read_to_string(out.join(rel)) {
            reached.extend(program_std_imports(&ts));
        }
    }
    for shim in extern_shims(&src.join("extern")) {
        if let Ok(ts) = std::fs::read_to_string(&shim) {
            reached.extend(extern_std_imports(&ts));
        }
    }

    // Close over sibling imports until nothing new is added.
    loop {
        let mut added = false;
        for (stem, deps) in &adjacency {
            if reached.contains(*stem) {
                for dep in deps {
                    if reached.insert(dep.clone()) {
                        added = true;
                    }
                }
            }
        }
        if !added {
            break;
        }
    }
    reached
}

/// True when any module this build emitted imports the JSX helpers.
pub(crate) fn emits_jsx(out: &Path, emitted: &[String]) -> bool {
    emitted.iter().any(|rel| {
        std::fs::read_to_string(out.join(rel))
            .map(|ts| ts.contains(JSX_RUNTIME_IMPORT))
            .unwrap_or(false)
    })
}

/// Write the bundled runtime, a `tsconfig.json`, and any `<src>/.types/`
/// ambient declarations into `out`, so `tsc -p <out>/tsconfig.json` can type
/// the emitted TypeScript.
///
/// `nested_out_dirs` names the output directories of projects nested inside this
/// one, relative to `out`, so the generated config does not type-check them; see
/// `TSCONFIG_TEMPLATE`. `emitted` is the rel paths of the `.ts` files this build
/// just wrote (`BuildReport::emitted`), used together with the `<src>/extern/`
/// shims staged below to compute which `std/*` modules this build actually
/// reaches (G115) — everything outside `std/` (the bootstrap, the two `.d.ts`
/// files) is always written. Every file goes through
/// `outfile::write_if_changed`, so one whose bytes are already on disk keeps
/// its mtime and a dev server watching `out` sees no change (D87). `resolve_from` is where the project's
/// `node_modules` is looked up from: `src` for a real build, the original
/// source root for the `@example` gate's staged copy.
///
/// What an earlier build left in `out` and this one did not write is removed
/// here (`outputs::settle`), before the config is written, since the config
/// depends on what else is in `out`. Returns what the user should be told about
/// files that were left alone.
pub fn write_build_support(
    out: &Path,
    src: &Path,
    resolve_from: &Path,
    nested_out_dirs: &[String],
    emitted: &[String],
) -> std::io::Result<Vec<String>> {
    let reachable = reachable_std_modules(out, src, emitted);
    for (rel, contents) in RUNTIME_FILES {
        let path = out.join(rel);
        // An `std/*` module not reached from this build's program (directly or
        // through another std module) is skipped, and any file a *previous*
        // build left behind for it is removed, so shrinking a program's imports
        // shrinks its bundled runtime on the next build too.
        if let Some(stem) = std_stem(rel) {
            if !reachable.contains(stem) {
                let _ = std::fs::remove_file(&path);
                continue;
            }
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        crate::outfile::write_if_changed(&path, contents)?;
    }
    // The JSX helpers follow the build's output the way the std modules do: a
    // build that renders no element gets no file, and loses one a previous
    // build wrote.
    let jsx_path = out.join(JSX_RUNTIME.0);
    if emits_jsx(out, emitted) {
        if let Some(parent) = jsx_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&jsx_path, JSX_RUNTIME.1)?;
    } else {
        let _ = std::fs::remove_file(&jsx_path);
    }
    let node_modules = find_project_node_modules(resolve_from);
    let types_node = has_types_node(node_modules.as_deref());

    // The bundled Node shim covers the common builtins out of the box. When the
    // project ships `@types/node`, prefer its full, exact typings and skip the
    // shim so its `declare module "fs"` does not collide with `@types/node`'s.
    // When `@types/node` is present we also remove any shim a previous build
    // wrote while it was absent: a stale shim is still globbed in by the tsconfig
    // `include`, and its `declare module "node:crypto"` then merges with
    // `@types/node`'s, resolving `randomBytes(n).toString("hex")` to a 0-arg
    // `toString` and reddening the whole build (`std/crypto.ts` TS2554).
    let shim_path = out.join(NODE_SHIMS.0);
    if types_node {
        let _ = std::fs::remove_file(&shim_path);
    } else {
        if let Some(parent) = shim_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        crate::outfile::write_if_changed(&shim_path, NODE_SHIMS.1)?;
    }

    // A project may supply ambient declarations for its external dependencies
    // (npm packages, sibling app modules) in `<src>/.types/`; copy them so the
    // generated config picks them up.
    let src_types = src.join(".types");
    if src_types.is_dir() {
        copy_dir(&src_types, &out.join(".types"))?;
    }

    // Hand-written TypeScript a Glyph module reaches through an `import extern/*`
    // lives in `<src>/extern/`. Stage it verbatim into `<out>/extern/` so the
    // emitted relative specifier resolves and the tsconfig type-checks it. A
    // staged copy survives a rebuild and goes when its source does: left behind
    // it would still be type-checked, importing a std module that only it
    // reached and that is now pruned, and every build after that would fail on
    // a path `src` no longer has.
    let mut staged = Vec::new();
    let src_extern = src.join("extern");
    let out_extern = out.join("extern");
    if src_extern.is_dir() {
        copy_dir(&src_extern, &out_extern)?;
        list_files(&src_extern, "extern", &mut staged)?;
    }
    let written = [emitted, &staged].concat();
    // A build into the source folder itself stages nothing: the shims there are
    // the originals, and must never be recorded as Glyph's to remove.
    if let (Ok(from), Ok(to)) = (src_extern.canonicalize(), out_extern.canonicalize()) {
        if from == to {
            staged.clear();
        }
    }

    let mut notices = crate::outputs::settle(out, emitted, &staged, nested_out_dirs)?;
    let only = crate::outputs::holds_other_ts(out, &written, nested_out_dirs)
        .then_some(written.as_slice());
    notices.extend(write_tsconfig(out, |base| {
        tsconfig_json(node_modules.as_deref(), types_node, nested_out_dirs, only, base)
    })?);
    Ok(notices)
}

/// The first shim under `<src>/extern/` whose place in `out` is taken by a file
/// Glyph did not write.
pub fn occupied_shim(out: &Path, src: &Path) -> std::io::Result<Option<PathBuf>> {
    let src_extern = src.join("extern");
    let mut shims = Vec::new();
    if src_extern.is_dir() {
        list_files(&src_extern, "extern", &mut shims)?;
    }
    Ok(crate::outputs::occupied_copy(out, src, &shims))
}

/// Every file under `dir`, each spelled under `prefix` with `/`, by the same
/// walk `copy_dir` makes.
fn list_files(dir: &Path, prefix: &str, out: &mut Vec<String>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let rel = format!("{prefix}/{}", entry.file_name().to_string_lossy());
        if entry.file_type()?.is_dir() {
            list_files(&entry.path(), &rel, out)?;
        } else {
            out.push(rel);
        }
    }
    Ok(())
}

/// Result of running `tsc` over a build's generated `tsconfig.json`.
#[derive(Debug)]
pub enum TscOutcome {
    /// `tsc` ran and reported no errors.
    Passed,
    /// `tsc` ran and reported errors; carries its output.
    Failed(String),
    /// `tsc` was not found on `PATH`.
    NotFound,
}

/// Type-check `<out>` by running `tsc -p` on the config Glyph generated for it,
/// `<out>/tsconfig.json` unless that one is the user's own. Looks up `tsc`
/// on `PATH`; a project that installs TypeScript locally can instead run that
/// command itself against the generated config.
///
/// With `read` given, `tsc` also lists the files it read to answer (the
/// emitted modules, the declarations of every package they reach, and
/// TypeScript's own library) and they are pushed onto it. `glyph run` keeps the
/// answer, and this is what the answer depends on.
pub fn check_with_tsc(
    out: &Path,
    read: Option<&mut Vec<PathBuf>>,
) -> std::io::Result<TscOutcome> {
    let own = out.join(OWN_TSCONFIG);
    let tsconfig = if own.is_file() { own } else { out.join("tsconfig.json") };
    let mut cmd = std::process::Command::new("tsc");
    cmd.arg("-p").arg(&tsconfig);
    if read.is_some() {
        cmd.arg("--listFiles");
    }
    let output = match cmd.output() {
        Ok(output) => output,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(TscOutcome::NotFound),
        Err(e) => return Err(e),
    };
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut msg = String::new();
    match read {
        // The list shares stdout with the diagnostics, one absolute path to a line.
        Some(files) => {
            for line in stdout.lines() {
                let path = Path::new(line);
                if path.is_absolute() && path.is_file() {
                    files.push(path.to_path_buf());
                } else {
                    msg.push_str(line);
                    msg.push('\n');
                }
            }
        }
        None => msg.push_str(&stdout),
    }
    if output.status.success() {
        return Ok(TscOutcome::Passed);
    }
    msg.push_str(&String::from_utf8_lossy(&output.stderr));
    Ok(TscOutcome::Failed(msg))
}

/// Type-check every project of a tree build (D41). Each project's `--out`
/// subtree carries its own staged runtime and `tsconfig.json` (that is what
/// `build_project_inner` writes), so `tsc` runs once per project.
///
/// A missing `tsc` ends the walk and is reported as `NotFound`: "the
/// type-checker is not installed" and "your code has type errors" are different
/// answers, and the first must never be reported as the second.
pub fn check_tree_with_tsc(
    tree: &crate::build::TreeReport,
    out: &Path,
) -> std::io::Result<TscOutcome> {
    // Not told by its output: a `tsc` that was killed failed and said nothing.
    let mut failures = None;
    for p in &tree.projects {
        if p.report.emitted.is_empty() {
            continue;
        }
        match check_with_tsc(&out.join(&p.project.out_rel), None)? {
            TscOutcome::Passed => {}
            TscOutcome::NotFound => return Ok(TscOutcome::NotFound),
            TscOutcome::Failed(msg) => failures.get_or_insert_with(String::new).push_str(&msg),
        }
    }
    Ok(failures.map_or(TscOutcome::Passed, TscOutcome::Failed))
}

/// Recursively copy every file under `from` into `to`, leaving a file that
/// already holds the same bytes untouched (D87).
fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let dest = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &dest)?;
        } else {
            crate::outfile::copy_if_changed(&entry.path(), &dest)?;
        }
    }
    Ok(())
}


/// One export declared by a runtime `std/*.ts` module.
pub struct ExportedItem {
    pub name: String,
    /// A `type`/`interface`, which ships no runtime binding.
    pub is_type: bool,
    /// An `export const` or `export let`, a value rather than a function.
    pub is_const: bool,
}

/// Every export a runtime stdlib module advertises, skipping `@internal` ones.
///
/// This exists because five separate gates were each scanning `runtime/std/*.ts`
/// for exports with their own slightly different prefix lists, and they have to
/// agree: one decides whether a name is documented, one whether the resolver
/// seeds it, one whether it needs the inline `type` modifier. A name that is
/// surface to one and not another is exactly the drift these gates exist to
/// catch, so they read it from here.
///
/// An export whose preceding comment carries `@internal` is one stdlib module
/// reaching into another (`net.adopt` is the bind `std/http` shares). It is not
/// any module's advertised surface: it stays out of the reference, out of the
/// resolver seed, and importing it from Glyph is correctly `E0105`.
pub fn exported_items(ts: &str) -> Vec<ExportedItem> {
    const VALUE_KINDS: [&str; 4] = ["async function ", "function ", "const ", "let "];
    const TYPE_KINDS: [&str; 2] = ["type ", "interface "];
    let mut out = Vec::new();
    let mut internal = false;
    for line in ts.lines() {
        let trimmed = line.trim_start();
        if trimmed.contains("@internal") {
            internal = true;
            continue;
        }
        let Some(rest) = trimmed.strip_prefix("export ") else {
            // The marker attaches to the next export, not to code further down.
            if !trimmed.is_empty()
                && !trimmed.starts_with("//")
                && !trimmed.starts_with('*')
                && !trimmed.starts_with("/*")
            {
                internal = false;
            }
            continue;
        };
        let hit = TYPE_KINDS
            .iter()
            .find_map(|kw| rest.strip_prefix(kw).map(|a| (a, true)))
            .or_else(|| {
                VALUE_KINDS
                    .iter()
                    .find_map(|kw| rest.strip_prefix(kw).map(|a| (a, false)))
            });
        let Some((after, is_type)) = hit else { continue };
        let is_const = rest.starts_with("const ") || rest.starts_with("let ");
        let name: String = after
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        if name.is_empty() {
            continue;
        }
        if internal {
            internal = false;
            continue;
        }
        out.push(ExportedItem {
            name,
            is_type,
            is_const,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{find_project_node_modules, reachable_std_modules, tsconfig_json, RUNTIME_FILES};
    use glyph_resolver::StdlibStubs;
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::{Path, PathBuf};

    /// A uniquely named temp directory for the `node_modules`-climb tests.
    fn climb_tmp(prefix: &str) -> PathBuf {
        let dir = crate::test_support::scratch_path(&format!("glyph_climb_{prefix}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    /// A marked nested app finds the monorepo's hoisted `node_modules`. The
    /// climb used to stop at the first `package.json`, which since D41 is the
    /// app's own marker manifest, and every npm import in a nested app would
    /// have become an E0104.
    #[test]
    fn the_climb_passes_a_marker_manifest_to_reach_a_hoisted_node_modules() {
        let repo = climb_tmp("hoisted");
        std::fs::create_dir_all(repo.join(".git")).expect("git dir");
        std::fs::create_dir_all(repo.join("node_modules")).expect("node_modules");
        let app = repo.join("apps").join("app");
        std::fs::create_dir_all(app.join("src")).expect("app src");
        std::fs::write(
            app.join("package.json"),
            "{ \"name\": \"app\", \"private\": true, \"glyph\": {} }\n",
        )
        .expect("marker");

        // The temp dir is reached through a symlink on macOS, so compare
        // canonical paths rather than the spellings.
        let found = find_project_node_modules(&app.join("src")).expect("hoisted node_modules");
        assert_eq!(
            found.canonicalize().expect("canonicalize found"),
            repo.join("node_modules")
                .canonicalize()
                .expect("canonicalize expected")
        );
        let _ = std::fs::remove_dir_all(&repo);
    }

    /// The climb stops at the repository root, so a `node_modules` belonging to
    /// an unrelated ancestor (a stray one in `$HOME` is the common case) is not
    /// adopted.
    #[test]
    fn the_climb_stops_at_the_repository_root() {
        let outer = climb_tmp("stop_at_git");
        std::fs::create_dir_all(outer.join("node_modules")).expect("outer node_modules");
        let repo = outer.join("repo");
        std::fs::create_dir_all(repo.join(".git")).expect("git dir");
        std::fs::create_dir_all(repo.join("src")).expect("repo src");

        assert_eq!(find_project_node_modules(&repo.join("src")), None);
        let _ = std::fs::remove_dir_all(&outer);
    }

    /// With no project `node_modules`, the tsconfig is the plain form: `std/*`
    /// resolves to the bundled runtime and nothing else is wired into `paths`.
    /// This is byte-for-byte what every release before installed-package
    /// resolution emitted, so a dependency-free project is unaffected.
    #[test]
    fn tsconfig_without_node_modules_only_maps_std() {
        let ts = tsconfig_json(None, false, &[], None, "");
        assert!(ts.contains(r#""std/*": ["./.glyph-runtime/std/*"]"#));
        assert!(!ts.contains(r#""*""#), "no wildcard mapping without node_modules");
        assert!(ts.contains(r#""types": [],"#), "no @types/node: empty types array");
        assert!(!ts.contains("typeRoots"), "no typeRoots without @types/node");
    }

    /// With `@types/node` installed, the tsconfig loads it (`types: ["node"]`)
    /// with an explicit `typeRoots` pointing at the project's `@types`, since the
    /// out dir lives outside the project and default type-root resolution would
    /// miss it.
    #[test]
    fn tsconfig_with_types_node_loads_it() {
        let nm = Path::new("/proj/node_modules");
        let ts = tsconfig_json(Some(nm), true, &[], None, "");
        assert!(ts.contains(r#""types": ["node"],"#), "got: {ts}");
        assert!(ts.contains(r#""typeRoots": ["/proj/node_modules/@types"]"#), "got: {ts}");
    }

    /// With a project `node_modules`, a `"*"` entry points bare imports at the
    /// package's `@types` companion first and its package root second, so an
    /// installed package resolves without a hand-written stub whether its types
    /// ship in `@types/*` (tried first) or in the package itself (fallen through
    /// to). The `std/*` mapping stays, and it is more specific so `std/...` still
    /// resolves to the runtime rather than the wildcard.
    #[test]
    fn tsconfig_with_node_modules_wires_the_wildcard() {
        let nm = Path::new("/proj/node_modules");
        let ts = tsconfig_json(Some(nm), false, &[], None, "");
        assert!(ts.contains(r#""std/*": ["./.glyph-runtime/std/*"]"#));
        assert!(ts.contains(
            r#""*": ["/proj/node_modules/@types/*", "/proj/node_modules/*"]"#
        ));
    }

    /// A Windows-style path with backslashes must stay valid JSON, so each
    /// backslash is doubled in the emitted config.
    #[test]
    fn tsconfig_escapes_backslashes_in_the_path() {
        let nm = Path::new(r"C:\proj\node_modules");
        let ts = tsconfig_json(Some(nm), false, &[], None, "");
        assert!(ts.contains(r#""C:\\proj\\node_modules/*""#), "got: {ts}");
    }

    fn tmp_tree(prefix: &str) -> std::path::PathBuf {
        let dir = crate::test_support::scratch_path(&format!("glyph_nm_{prefix}"));
        std::fs::create_dir_all(&dir).expect("mkdir tmp tree");
        dir
    }

    /// The nearest `node_modules` at or below the project root is found.
    #[test]
    fn node_modules_found_within_the_project() {
        use super::find_project_node_modules;
        let root = tmp_tree("within");
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join("node_modules")).unwrap();
        let src = root.join("src");
        std::fs::create_dir_all(&src).unwrap();

        let found = find_project_node_modules(&src).expect("node_modules found");
        assert_eq!(found.file_name().unwrap(), "node_modules");
        assert_eq!(
            found.parent().unwrap().canonicalize().unwrap(),
            root.canonicalize().unwrap()
        );
    }

    /// The walk must stop at the project root (`.git`) and never climb into an
    /// unrelated ancestor's `node_modules` (the stray-`$HOME`-node_modules trap).
    #[test]
    fn node_modules_search_stops_at_the_project_root() {
        use super::find_project_node_modules;
        let home = tmp_tree("home");
        // An ancestor that DOES have node_modules — it must not be used.
        std::fs::create_dir_all(home.join("node_modules")).unwrap();
        // A git project nested inside it, with no node_modules of its own.
        let repo = home.join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        let src = repo.join("src");
        std::fs::create_dir_all(&src).unwrap();

        assert!(
            find_project_node_modules(&src).is_none(),
            "must stop at repo/.git, not climb to the ancestor node_modules"
        );
    }

    /// Top-level names a runtime `.ts` exports, parsed from `export <kind> NAME`
    /// declarations. Covers the direct forms the bundled stdlib uses (`function`,
    /// `async function`, `const`, `let`, `type`, `class`, `interface`); a type
    /// and a value sharing a name (e.g. `fs.ErrorKind`) collapse to one entry.
    fn exported_names(ts: &str) -> BTreeSet<String> {
        super::exported_items(ts).into_iter().map(|e| e.name).collect()
    }

    fn runtime_source(path: &str) -> Option<&'static str> {
        let rel = format!(".glyph-runtime/{path}.ts");
        RUNTIME_FILES
            .iter()
            .find(|(r, _)| *r == rel)
            .map(|(_, c)| *c)
    }

    /// Every name the resolver advertises for an `std/*` module must actually be
    /// exported by that module's bundled runtime `.ts`. This is the single guard
    /// that keeps `StdlibStubs` (what resolves) and the runtime (what exists)
    /// from drifting: a stub name with no implementation would be a "silent
    /// green" build that crashes at run time (gap G8).
    #[test]
    fn stdlib_stubs_match_the_bundled_runtime() {
        let stubs = StdlibStubs::new();
        let mut missing: Vec<String> = Vec::new();
        for (path, exports) in stubs.iter() {
            if !path.starts_with("std/") {
                continue;
            }
            let Some(src) = runtime_source(path) else {
                missing.push(format!("{path}: no bundled runtime .ts"));
                continue;
            };
            let actual = exported_names(src);
            for name in &exports.names {
                if !actual.contains(name.as_ref()) {
                    missing.push(format!("{path}: stub promises `{name}`, runtime does not export it"));
                }
            }
        }
        assert!(missing.is_empty(), "stdlib stub/runtime drift:\n{}", missing.join("\n"));
    }

    /// The other direction: every name a bundled `std/*` runtime exports must be
    /// in that module's stub, or `import std/json { parse_with }` is E0105 on a
    /// function that exists and works. That was true of `json.parse_with` and
    /// `fs.FsError` until this test was written. `std/schema` is deliberately
    /// unseeded: its `schema` export is the descriptor builder the emitter calls,
    /// not a module anyone imports by hand.
    #[test]
    fn the_bundled_runtime_exports_nothing_the_stubs_lack() {
        const UNSEEDED: [&str; 1] = ["std/schema"];
        let stubs = StdlibStubs::new();
        let seeded: BTreeMap<&str, BTreeSet<String>> = stubs
            .iter()
            .map(|(path, exports)| {
                (path, exports.names.iter().map(|n| n.to_string()).collect())
            })
            .collect();
        let mut unadvertised: Vec<String> = Vec::new();
        for (rel, src) in RUNTIME_FILES {
            let Some(stem) = rel
                .strip_prefix(".glyph-runtime/std/")
                .and_then(|f| f.strip_suffix(".ts"))
            else {
                continue;
            };
            let path = format!("std/{stem}");
            if UNSEEDED.contains(&path.as_str()) {
                continue;
            }
            let Some(names) = seeded.get(path.as_str()) else {
                unadvertised.push(format!("{path}: bundled runtime .ts with no stub entry"));
                continue;
            };
            for name in exported_names(src) {
                if !names.contains(&name) {
                    unadvertised.push(format!(
                        "{path}: runtime exports `{name}`, the stub does not advertise it"
                    ));
                }
            }
        }
        assert!(
            unadvertised.is_empty(),
            "runtime exports the stubs never learned about (a named import of one is E0105):\n{}\n\
             seed it in StdlibStubs::new, or add it to UNSEEDED if it is emitter-internal.",
            unadvertised.join("\n")
        );
    }

    /// `reachable_std_modules` closes over an emitted program's `std/*` imports:
    /// a program that imports only `std/array` also reaches `std/option`
    /// (`array.ts` imports it internally) and `std/result` (always, via the
    /// bootstrap every emitted module carries), but nothing else — least of
    /// all a Node-only module the program never touched (G115: an unfiltered
    /// bundle is exactly what breaks a browser deploy target).
    #[test]
    fn reachable_std_modules_closes_over_sibling_imports_but_stays_narrow() {
        let out = tmp_tree("reachable");
        std::fs::write(
            out.join("main.ts"),
            "import \"./.glyph-runtime/glyph-bootstrap\";\n\n\
             import * as array from \"./.glyph-runtime/std/array\";\n\n\
             export function main() {\n  array.map([1], (x) => x);\n}\n",
        )
        .expect("write fake emitted module");

        let src = tmp_tree("reachable_src");
        let reached = reachable_std_modules(&out, &src, &["main.ts".to_string()]);
        for want in ["array", "option", "result"] {
            assert!(reached.contains(want), "expected {want} reachable, got {reached:?}");
        }
        for unwanted in ["dns", "fs", "http", "net", "process", "sqlite", "tls", "schema", "json"] {
            assert!(
                !reached.contains(unwanted),
                "{unwanted} should not be reachable from an array-only import, got {reached:?}"
            );
        }
    }

    /// A program with no `std/*` import at all still reaches `result` (and
    /// nothing else): the bootstrap every emitted module carries imports it
    /// unconditionally for its `Result` wrapping.
    #[test]
    fn reachable_std_modules_with_no_program_imports_still_reaches_result() {
        let out = tmp_tree("reachable_empty");
        std::fs::write(
            out.join("main.ts"),
            "import \"./.glyph-runtime/glyph-bootstrap\";\n\nexport function main() {}\n",
        )
        .expect("write fake emitted module");

        let src = tmp_tree("reachable_empty_src");
        let reached = reachable_std_modules(&out, &src, &["main.ts".to_string()]);
        assert_eq!(
            reached,
            std::iter::once("result".to_string()).collect::<indexmap::IndexSet<_>>()
        );
    }

    /// A hand-written `<src>/extern/*.ts` shim is type-checked alongside the
    /// emitted program and can import the stdlib either way the tsconfig allows,
    /// so both spellings hold their module (and whatever it imports) against the
    /// prune. A path that merely ends in `std/` is not one of them.
    #[test]
    fn reachable_std_modules_counts_both_spellings_an_extern_shim_can_use() {
        let out = tmp_tree("reachable_extern_out");
        std::fs::write(
            out.join("main.ts"),
            "import \"./.glyph-runtime/glyph-bootstrap\";\n\nexport function main() {}\n",
        )
        .expect("write fake emitted module");

        let src = tmp_tree("reachable_extern_src");
        std::fs::create_dir_all(src.join("extern/nested")).expect("mkdir extern");
        std::fs::write(
            src.join("extern/clock.ts"),
            "import * as time from \"std/time\";\nexport const t = time.now();\n",
        )
        .expect("write bare-spelling shim");
        std::fs::write(
            src.join("extern/nested/measure.tsx"),
            "import * as math from \"../../.glyph-runtime/std/math\";\nexport const h = math.floor(1);\n",
        )
        .expect("write relative-spelling shim");
        std::fs::write(
            src.join("extern/decoy.ts"),
            "import * as x from \"./mystd/http\";\nexport const y = x;\n",
        )
        .expect("write decoy shim");

        let reached = reachable_std_modules(&out, &src, &["main.ts".to_string()]);
        // `time` and `math` came from the shims; `option` is `time.ts`'s own
        // import, so the closure ran over the extern hits as well.
        for want in ["time", "math", "option", "result"] {
            assert!(reached.contains(want), "expected {want} reachable, got {reached:?}");
        }
        for unwanted in ["http", "dns", "sqlite", "tls", "schema"] {
            assert!(
                !reached.contains(unwanted),
                "{unwanted} should not be reachable, got {reached:?}"
            );
        }
    }
}
