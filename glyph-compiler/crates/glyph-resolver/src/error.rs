//! Resolver-emitted diagnostics.
//!
//! Each error variant carries the span needed to render a structured
//! `Diagnostic` at the CLI / LSP boundary. Phase 1 week 7 will graduate these
//! to ariadne-rendered messages with `--explain` documentation; week 2 keeps
//! the variants as `thiserror` strings and exposes the span fields so
//! downstream rendering has what it needs.

use glyph_ast::Span;

pub use crate::reserved::ShadowOrigin;

/// E0113's message. Two shapes, because a module declared as the bare reserved
/// segment is not under anything: `module std` used to read "`std` declares a
/// module under `std/`", naming a path with no `std/` in it.
fn reserved_module_prefix_message(path: &str, prefix: &str) -> String {
    if path == prefix {
        return format!(
            "`{path}` declares a module named `{prefix}`, the segment reserved for the \
             modules the compiler carries (D15)"
        );
    }
    format!(
        "`{path}` declares a module under `{prefix}/`, a prefix reserved for the modules the \
         compiler carries (D15)"
    )
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ResolveError {
    #[error("name `{name}` declared more than once")]
    DuplicateName { name: String, second_span: Span },

    /// A second `let` of a name an earlier `let` in the same block already
    /// binds (G929). The emitter writes both as `let` in one block, which
    /// `tsc` refuses (TS2451) and JavaScript will not run. A `let` in an inner
    /// block shadows the outer one and stays legal; `_` discards and binds
    /// nothing.
    #[error("`{name}` is already bound by a `let` in this block")]
    DuplicateLet { name: String, span: Span },

    /// A `let` that binds the name of a parameter in its callable's top
    /// block, or of a match arm's pattern binding in the arm's block (G935).
    /// The emitter writes the two in one JavaScript scope, which `tsc`
    /// refuses (TS2300, TS2451). `kind` says which.
    #[error("`{name}` is already bound by this {kind}")]
    LetRebindsBinding { name: String, kind: &'static str, span: Span },

    #[error("relative imports are not allowed (D15)")]
    RelativeImport { span: Span },

    /// A `module` declaration whose first segment is `std` or `extern`. Both
    /// prefixes name the compiler's own modules (D15), so an import of that
    /// path resolves to the stdlib stub or to a staged `.ts` file and never to
    /// the declaring file. Without this the file compiles clean and is
    /// unreachable: `import std/io { println }` takes the stub's `println`,
    /// and `import std/io { shout }` reports the project's own function as a
    /// name `std/io` does not export (G238). `span` is the module path.
    #[error("{}", reserved_module_prefix_message(path, prefix))]
    ReservedModulePrefix {
        /// `std` or `extern`, the segment that is reserved.
        prefix: String,
        /// The whole declared path, as the `module` line spells it.
        path: String,
        span: Span,
    },

    /// A module whose only top-level declarations are imports (no `fn`,
    /// `type`, `const`, or `component`). D15 forbids barrel files; since
    /// Glyph imports never re-export, such a file does nothing and is the
    /// barrel-file anti-pattern. `span` points at the first import.
    #[error("a module with only imports and no declarations is not allowed (D15: no barrel files)")]
    BarrelFile { span: Span },

    /// A type parameter whose bound leads back to itself through bare
    /// sibling parameters (`<T: U, U: T>`, `<T: T>`), G263 and record 184.
    /// The bound promises nothing, and `tsc` refuses it (TS2313). `cycle` is
    /// the chain as written (`T: U, U: T`); `span` is the first parameter of
    /// the cycle. An F-bound such as `<T: Cmp<T>>` is not a cycle.
    #[error("circular bound: `{cycle}`")]
    CircularBound { cycle: String, span: Span },

    /// A name reference that resolved to nothing. `mut_target` is set when the
    /// name is the whole left-hand side of a `mut x = e` reassignment; because
    /// `mut` reassigns an *existing* binding (D: `mut` is not `let mut`), an
    /// unresolved mut target gets a targeted let-vs-mut hint instead of the
    /// generic "declare/import/typo" one.
    #[error("unresolved name `{name}`")]
    UnresolvedName {
        name: String,
        span: Span,
        mut_target: bool,
    },

    /// A local (non-`std`, non-`extern`) import that names no module under the
    /// build root. A local import path is resolved from the build root (D15),
    /// so a nested app built from an enclosing directory fails here; without
    /// this the type silently degrades and the user gets a downstream
    /// non-exhaustive-match or `tsc` error that never mentions imports.
    #[error(
        "unresolved import `{path}`: no module `{path}` under the project root `{root}`{}",
        match .site.as_ref() {
            Some(crate::ModuleSite::ThisProject(p)) => format!(
                ". There is a `{p}` under the root; a local import path is resolved from the project root, not from the importing file's directory (D15/D41)"
            ),
            Some(crate::ModuleSite::OtherProject { file, project }) => format!(
                ". There is a `{file}` in the project rooted at `{project}`, and a project's imports resolve within its own root only (D41); reach another project by package name through npm"
            ),
            None => String::new(),
        }
    )]
    UnresolvedModule {
        path: String,
        root: String,
        /// Where the build found a file that could answer to `path`, if it found
        /// one at all: in this project, or in another project of the same tree
        /// (D41). One value with three states, so "in another project" cannot be
        /// recorded without saying which file.
        site: Option<crate::ModuleSite>,
        span: Span,
    },

    /// An import of a `std/` path the stdlib does not carry (G256). The same
    /// code as a missing local module, because it is the same mistake: the
    /// path names nothing. It was skipped like an npm package and surfaced only
    /// as `tsc`'s TS2307 about `./.glyph-runtime/std/<name>`, after every Glyph
    /// stage had passed. `suggestion` is the nearest real module, or the list.
    #[error("unresolved import `{path}`: the standard library has no module `{path}`{suggestion}")]
    UnknownStdModule {
        path: String,
        suggestion: String,
        span: Span,
    },

    /// `suggestion` is pre-rendered by `export_suggestion` and carries the
    /// module's actual exports, or the nearest one when the name is close.
    ///
    /// It lives in the message rather than the help because the help is the same
    /// sentence for every instance of this error and the useful part is not.
    /// An outside agent hunting one function in `std/random` spent eight builds
    /// on `int`, `next`, `float`, `number`, `range`, `int_range`, `between` and
    /// `shuffle`; the module exports exactly `seeded`, and the resolver was
    /// holding that list the whole time, since checking against it is what
    /// produced each error (G116).
    #[error("`{name}` is not exported by `{module}`{suggestion}")]
    UnknownExportedName {
        name: String,
        module: String,
        suggestion: String,
        /// Every name the module does export, sorted. The same list
        /// `suggestion` was rendered from, kept as a list beside it: the
        /// sentence caps itself at eight names and a machine reading the
        /// diagnostic wants the set, not the prose (G220).
        exports: Vec<String>,
        span: Span,
    },

    /// Warning: an imported name that no reference in the module resolved to.
    /// The import does nothing and can be removed.
    #[error("unused import `{name}`")]
    UnusedImport { name: String, span: Span },

    /// Warning: a `let` binding whose name is never read. Names led by `_` are
    /// exempt (the conventional "intentionally unused" marker).
    #[error("unused variable `{name}`")]
    UnusedBinding { name: String, span: Span },

    /// Warning: a statement that cannot run because a `return`/`break`/
    /// `continue` earlier in the same block always leaves it first.
    #[error("unreachable code")]
    UnreachableCode { span: Span },

    /// Warning: a statement that is a bare name or a member read, is not its
    /// block's last, and is not a call (G807). It computes nothing and does
    /// nothing, and is most often a call missing its `()`. `text` is the read
    /// as written (`save`, `obj.field`); `function` says the name is a
    /// function this module declares.
    #[error("{}", discarded_read_message(text, *function))]
    DiscardedRead {
        text: String,
        function: bool,
        span: Span,
    },

    /// A declaration, parameter, or binding named with a TypeScript reserved
    /// word that Glyph's lexer does not itself reserve (e.g. `class`, `new`,
    /// `switch`, `eval`). Such a name would emit a TS binding identifier that
    /// `tsc` rejects, so Glyph forbids it at the source. `span` points at the
    /// name.
    #[error("`{name}` is a reserved word and cannot be used as a name")]
    ReservedWordName { name: String, span: Span },

    /// A top-level declaration (`fn`, `type`, `const`, `component`, or a
    /// tagged-union variant constructor) whose name is already bound in every
    /// emitted module: a JavaScript global the emitted TypeScript refers to
    /// (`Error`, `Number`, `Object`, `Array`, `Promise`, `Date`) or a Glyph
    /// prelude global (`number`, `par`, `print`, `assert`, the primitive type
    /// names). Unlike `ReservedWordName` these emit legal TypeScript, so
    /// nothing downstream catches them: the module keeps compiling and every
    /// later reference to the global picks up the declaration instead. `span`
    /// is the declaration, not the downstream use `tsc` would point at.
    #[error(
        "`{name}` cannot name a type, variant, or function: the emitted module references the {} `{name}`, and this declaration would shadow it",
        .origin.describe()
    )]
    ShadowedGlobalName {
        name: String,
        origin: ShadowOrigin,
        span: Span,
    },

    /// A declaration or binding whose name begins with `__` (G643, D95). The
    /// prefix belongs to the compiler: the emitted module binds about forty
    /// such names of its own (`__GlyphResult`, `__GlyphIssue`, `__glyph_ok`,
    /// `__issues`, `__parse`, ...), and the capture that lets a module declare
    /// `Issue` (G644) depends on no author being able to write one. Shares
    /// E0110 with `ShadowedGlobalName`: both are a name the emitted module
    /// already uses. Record fields are not bindings and are not covered.
    #[error("`{name}`: names beginning with `__` are the compiler's own, and the emitted module uses them")]
    CompilerReservedName { name: String, span: Span },

    /// `type Key = string | number` — D8's `A | B` is a *tagged union of named
    /// variants*, so bare primitive names on the right-hand side declare
    /// variant constructors called `string` and `number` rather than a
    /// TypeScript union. It used to build clean and shadow the prelude. `span`
    /// is the union body.
    #[error("`{names}` declares a tagged union whose variants are named after Glyph's primitive types, not a union of those types")]
    PrimitiveUnionType { names: String, span: Span },

    /// Warning: a module with no `pub` declaration, no `main` (which
    /// `Decl::is_public` already treats as exported, D33), and no `import`
    /// anywhere in the project naming it. Its declarations are unreachable
    /// from anywhere Glyph can see. This is a heuristic over what the Glyph
    /// compiler itself can see: a hand-embedding host TypeScript project
    /// importing the emitted `.ts` directly is invisible to it, which is
    /// exactly the shape that used to build clean and fail only later, in the
    /// host's `tsc` with TS2459 (G124). Warning rather than error for the same
    /// reason: a module mid-build-out legitimately passes through this state
    /// before its author adds `pub`.
    #[error("this module declares nothing `pub`, has no `main`, and nothing in the project imports it: everything in it is unreachable")]
    NoExportSurface { span: Span },

    /// An import of a path the project bans in `glyph.banned_imports`, or the
    /// same specifier quoted in an `extern_ts` body (D74). `under` is the key
    /// that bans it when that is not the path itself (`axios` for
    /// `axios/lib/core`). `span` is the import path, or the `extern_ts` string.
    #[error("{}", crate::import_policy::banned_import_message(path, under.as_deref(), reason.as_deref()))]
    BannedImport {
        path: String,
        under: Option<String>,
        use_instead: String,
        use_has_exports: bool,
        reason: Option<String>,
        span: Span,
    },
}

/// A diagnostic's severity. Mirrors the typechecker's `Severity`; the resolver
/// gained warnings with the lint tier (unused import/binding, unreachable code).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

/// E0271's message. A function this module declares is named as one, since
/// that is the case the lint exists for (G807); any other read says only that
/// nothing uses it.
fn discarded_read_message(text: &str, function: bool) -> String {
    if function {
        format!("`{text}` names a function and does nothing; call it with `{text}()`")
    } else {
        format!("`{text}` is read and nothing uses it")
    }
}

impl ResolveError {
    /// Span at which this error should be primarily highlighted.
    pub fn span(&self) -> Span {
        match self {
            ResolveError::DuplicateName { second_span, .. } => *second_span,
            ResolveError::DuplicateLet { span, .. } => *span,
            ResolveError::LetRebindsBinding { span, .. } => *span,
            ResolveError::RelativeImport { span } => *span,
            ResolveError::ReservedModulePrefix { span, .. } => *span,
            ResolveError::BarrelFile { span } => *span,
            ResolveError::UnresolvedName { span, .. } => *span,
            ResolveError::UnresolvedModule { span, .. } => *span,
            ResolveError::UnknownStdModule { span, .. } => *span,
            ResolveError::UnknownExportedName { span, .. } => *span,
            ResolveError::UnusedImport { span, .. } => *span,
            ResolveError::UnusedBinding { span, .. } => *span,
            ResolveError::UnreachableCode { span } => *span,
            ResolveError::DiscardedRead { span, .. } => *span,
            ResolveError::ReservedWordName { span, .. } => *span,
            ResolveError::ShadowedGlobalName { span, .. } => *span,
            ResolveError::CompilerReservedName { span, .. } => *span,
            ResolveError::PrimitiveUnionType { span, .. } => *span,
            ResolveError::NoExportSurface { span } => *span,
            ResolveError::CircularBound { span, .. } => *span,
            ResolveError::BannedImport { span, .. } => *span,
        }
    }

    /// Error unless this is one of the advisory lint variants.
    pub fn severity(&self) -> Severity {
        match self {
            ResolveError::UnusedImport { .. }
            | ResolveError::UnusedBinding { .. }
            | ResolveError::UnreachableCode { .. }
            | ResolveError::DiscardedRead { .. }
            | ResolveError::NoExportSurface { .. } => Severity::Warning,
            _ => Severity::Error,
        }
    }

    /// Stable diagnostic code (resolver range `E01xx`; see
    /// `docs/error-codes.md`).
    pub fn code(&self) -> &'static str {
        match self {
            ResolveError::DuplicateName { .. } => "E0100",
            ResolveError::DuplicateLet { .. } => "E0100",
            ResolveError::LetRebindsBinding { .. } => "E0100",
            ResolveError::RelativeImport { .. } => "E0101",
            ResolveError::BarrelFile { .. } => "E0102",
            ResolveError::UnresolvedName { .. } => "E0103",
            ResolveError::UnresolvedModule { .. } => "E0104",
            ResolveError::UnknownStdModule { .. } => "E0104",
            ResolveError::UnknownExportedName { .. } => "E0105",
            ResolveError::UnusedImport { .. } => "E0106",
            ResolveError::UnusedBinding { .. } => "E0107",
            ResolveError::UnreachableCode { .. } => "E0108",
            ResolveError::DiscardedRead { .. } => "E0271",
            ResolveError::ReservedWordName { .. } => "E0109",
            ResolveError::ShadowedGlobalName { .. } => "E0110",
            ResolveError::CompilerReservedName { .. } => "E0110",
            ResolveError::PrimitiveUnionType { .. } => "E0111",
            ResolveError::NoExportSurface { .. } => "E0112",
            ResolveError::ReservedModulePrefix { .. } => "E0113",
            ResolveError::CircularBound { .. } => "E0114",
            ResolveError::BannedImport { .. } => "E0115",
        }
    }

    /// What may legally stand where the offending name stands, when the
    /// resolver holds a finite list of it.
    ///
    /// One case today: the names a module exports, against an import of a name
    /// it does not. The list was in hand at the moment the error fired, since
    /// checking against it is what produced the error; the rendered
    /// `suggestion` caps itself at eight names for readability, and this does
    /// not (G220). `None` everywhere else, which is the resolver having no
    /// enumerable set rather than an empty one.
    pub fn alternatives(&self) -> Option<Vec<String>> {
        match self {
            ResolveError::UnknownExportedName { exports, .. } if !exports.is_empty() => {
                Some(exports.clone())
            }
            _ => None,
        }
    }

    /// What kind of thing `alternatives` holds here, when it holds anything.
    ///
    /// One case today, matching the one `alternatives` answers for: the names
    /// a module exports.
    pub fn alternatives_kind(&self) -> Option<AlternativesKind> {
        match self {
            ResolveError::UnknownExportedName { exports, .. } if !exports.is_empty() => {
                Some(AlternativesKind::Exports)
            }
            _ => None,
        }
    }

    /// A one-line, actionable fix.
    pub fn help(&self) -> Option<std::borrow::Cow<'static, str>> {
        if let ResolveError::BannedImport { use_instead, use_has_exports, .. } = self {
            return Some(crate::import_policy::banned_import_help(use_instead, *use_has_exports));
        }
        if let ResolveError::DiscardedRead { text, function, .. } = self {
            return Some(std::borrow::Cow::Owned(if *function {
                format!("Write `{text}()` to call it, or remove the line.")
            } else {
                format!(
                    "Call it (`{text}()`) if it is a function, use the value (`let v = {text}`), or remove the line."
                )
            }));
        }
        if let ResolveError::LetRebindsBinding { name, kind, .. } = self {
            let change = if *kind == "parameter" {
                format!(" To change its value, write `mut {name} = ...`.")
            } else {
                String::new()
            };
            return Some(std::borrow::Cow::Owned(format!(
                "A {kind} binds `{name}` in this block already, and a `let` binds a name once per block.{change} Give the `let` a new name to keep both values."
            )));
        }
        if let ResolveError::DuplicateLet { name, .. } = self {
            return Some(std::borrow::Cow::Owned(format!(
                "A `let` binds a name once per block. To change its value, write `mut {name} = ...`; to keep both values, give the second binding a new name."
            )));
        }
        self.static_help().map(std::borrow::Cow::Borrowed)
    }

    fn static_help(&self) -> Option<&'static str> {
        Some(match self {
            ResolveError::DuplicateName { .. } => {
                "Rename one of them. Every top-level name must be unique (greppability)."
            }
            ResolveError::DuplicateLet { .. } => unreachable!("answered above with the name"),
            ResolveError::LetRebindsBinding { .. } => unreachable!("answered above with the name"),
            // One copy, shared with the parser's E0101 (G223). Both stages
            // report the same rule, so improving the sentence in one place
            // cannot leave the other behind.
            ResolveError::RelativeImport { .. } => glyph_parser::RELATIVE_IMPORT_HELP,
            ResolveError::BarrelFile { .. } => {
                "Add a declaration, or remove this file. A module that only imports re-exports nothing (D15: no barrel files)."
            }
            ResolveError::UnresolvedName {
                name,
                mut_target,
                ..
            } => {
                if *mut_target {
                    // `mut x = e` reassigns an existing binding; the newcomer
                    // mistake (expecting `let mut`) is to reach for `mut` as the
                    // first binding. Point at the one-word fix: a preceding `let`.
                    "`mut` reassigns an existing binding; introduce it with `let` first (e.g. `let total = ...`), then `mut total = ...`."
                } else {
                    match name.as_str() {
                        // Common TypeScript-casing / TS-primitive mistakes get a
                        // targeted hint instead of the generic message.
                        "boolean" | "Boolean" => {
                            "Glyph's boolean type is `bool`, not `boolean`."
                        }
                        "String" => "Glyph's string type is `string` (lowercase).",
                        // G440: a member read on a prelude type that names
                        // a stdlib module too (`string.from`). Only reached
                        // there; as a type the name resolves.
                        "string" => {
                            "`string` is a type, and the string functions (`string.from`, `string.len`, ...) are the module `std/string`. Add `import std/string` at the top of the module."
                        }
                        "bigint" => {
                            "`bigint` is a type, and the bigint functions (`bigint.from_number`, `bigint.to_number`, ...) are the module `std/bigint`. Add `import std/bigint` at the top of the module."
                        }
                        // Record 210: `Number` covers parsing text and constants as well as
                        // the bigint conversion, so each tool is named for its own case.
                        "Number" => "Glyph's number type is `number` (lowercase), and there is no `Number` value. To parse text into a `number`, call `number.parse(s)`, which returns a `Result`. To turn a `bigint` into a `number`, `import std/bigint` and call `bigint.to_number(b)`.",
                        // G571: the conversion lives in `std/bigint` and returns a
                        // `Result`, because `BigInt(1.5)` throws.
                        "BigInt" => {
                            "Glyph has no `BigInt()`: it throws on a fraction. `import std/bigint` and call `bigint.from_number(n)`, which returns a `Result` that is `Err` for anything but a whole number. A `bigint` literal is written `123n`."
                        }
                        "Int" | "integer" | "Integer" => {
                            "Glyph's whole-number type is `int` (lowercase); it emits as TypeScript `number` and adds a runtime `Number.isInteger` boundary check. Use `number` for any real number."
                        }
                        "float" | "Float" | "double" | "Double" => {
                            "Glyph's real-number type is `number` (like TypeScript); there is no separate `float`/`double`. Use `int` for a whole number validated at the boundary."
                        }
                        "any" | "Any" => {
                            "Glyph has no `any`; use `unknown` and narrow it with a descriptor's `.parse` or a `match`."
                        }
                        "Promise" => {
                            "Glyph has no `Promise<T>`; an `async fn` returns `T` directly, and you `await` the call inside another `async fn`."
                        }
                        "null" | "undefined" => {
                            "Glyph has no `null`/`undefined`; model absence with `Option<T>` (`Some`/`None`)."
                        }
                        // A host global. Glyph resolves imported names, not
                        // ambient ones, so each of these is reached through the
                        // std module that wraps it (G254). Naming the module is
                        // the whole fix; the generic advice sends the reader to
                        // declare a `document` of their own.
                        "document" | "window" => {
                            "Browser globals are not in scope in Glyph. The page is reached through `import std/dom`: `dom.title()`, `dom.set_title(s)`, `dom.element_by_id(id)`, `dom.location()`."
                        }
                        "localStorage" | "sessionStorage" => {
                            "Browser globals are not in scope in Glyph. Persistent storage is `import std/storage`: `storage.get(key)` is an `Option`, `storage.set(key, value)` a `Result`."
                        }
                        "console" => {
                            "Host globals are not in scope in Glyph. Use `import std/console` (`console.log`, `console.warn`, `console.error`), or the prelude `print`."
                        }
                        "setTimeout" | "setInterval" | "clearTimeout" | "clearInterval" => {
                            "Timer globals are not in scope in Glyph. Use `import std/timers`: `timers.after(ms, f)`, `timers.every(ms, f)`, `timers.cancel(t)`, `await timers.sleep(ms)`."
                        }
                        "fetch" => {
                            "Host globals are not in scope in Glyph. HTTP requests go through `import std/fetch`, on any host: `await fetch.get(url)` is a `Result<Response, HttpError>` with a 30 000 ms deadline."
                        }
                        "globalThis" | "navigator" => {
                            "Host globals are not in scope in Glyph; host features come through `std/*` modules (docs/reference/stdlib.md lists them). A feature no module wraps is a stdlib gap worth filing."
                        }
                        _ => "Declare it, import it, or fix the spelling.",
                    }
                }
            }
            ResolveError::UnresolvedModule { .. } => {
                "A local import resolves from the project root: the nearest directory holding a `package.json` with a `\"glyph\"` key, else the directory passed to `glyph build`/`glyph run` (D41). \
                 Spell the import path as it reads from that root, or give the module's own project a `\"glyph\"` marker. \
                 If this is an npm package, add it to your `package.json` dependencies, or declare it in `<root>/.types/*.d.ts`."
            }
            ResolveError::UnknownStdModule { .. } => {
                "`std/` names only the modules the compiler carries; docs/reference/stdlib.md lists them. Check the spelling, or, if this is an npm package, import it by its package name without `std/`."
            }
            ResolveError::UnknownExportedName { .. } => {
                "Check the spelling, and that the module actually exports this name."
            }
            ResolveError::UnusedImport { .. } => {
                "Remove the import. Nothing in this module references it (greppability: no dead imports)."
            }
            ResolveError::UnusedBinding { .. } => {
                "Remove the binding, or prefix its name with `_` if it is intentionally unused."
            }
            ResolveError::UnreachableCode { .. } => {
                "Remove it, or move the earlier `return`/`break`/`continue` so this can run."
            }
            ResolveError::ReservedWordName { .. } => {
                "Rename it. Glyph permits this word as an identifier but TypeScript reserves it, so it cannot name a declaration, parameter, or binding (e.g. `class` -> `klass`, `new` -> `create`)."
            }
            ResolveError::ShadowedGlobalName { origin, .. } => match origin {
                ShadowOrigin::JsGlobal => {
                    "Rename it (e.g. `Error` -> `Failure`, `Number` -> `Num`). The name is legal TypeScript, so nothing downstream catches the rebinding."
                }
                ShadowOrigin::Prelude => {
                    "Rename it. This name is in scope in every Glyph module without an import, so a declaration using it silently replaces the prelude one."
                }
            },
            ResolveError::CompilerReservedName { .. } => {
                "Rename it without the leading `__`. The compiler writes names with that prefix into every emitted module, so one of yours could collide with them; a record field may still use it."
            }
            ResolveError::PrimitiveUnionType { .. } => {
                "Glyph has no primitive-union syntax: in `A | B` the members are variant *names* (D8 tagged unions), so this declares constructors called `string` and `number`. Give each case a named variant (`| Text(string) | Count(number)`), or use `extern_ts(\"string | number\")` for a raw TypeScript union."
            }
            ResolveError::NoExportSurface { .. } => {
                "Mark what this module exports with `pub`, add a `fn main`, or import it from another module in this project. A module nothing reaches never runs."
            }
            ResolveError::CircularBound { .. } => {
                "Bound one of these parameters by a type that is not another parameter of the list, or drop the bound. A chain of parameters bounding each other comes back to where it started, so it promises nothing about any of them, and `tsc` refuses it (TS2313)."
            }
            ResolveError::ReservedModulePrefix { .. } => {
                "Rename the module to a path of your own (`io`, `app/io`). `std/` names the stdlib modules the compiler carries and `extern/<name>` names a hand-written TypeScript file under `<src>/extern/`, so an import of either path reaches the compiler's module and never this file."
            }
            // Its help names the replacement, so it is built in `help`.
            ResolveError::BannedImport { .. } => return None,
            // Its help names the read, so it is built in `help`.
            ResolveError::DiscardedRead { .. } => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unresolved(name: &str) -> ResolveError {
        ResolveError::UnresolvedName {
            name: name.into(),
            span: Span::new(0, 0),
            mut_target: false,
        }
    }

    #[test]
    fn mut_target_gets_the_let_vs_mut_hint() {
        let err = ResolveError::UnresolvedName {
            name: "total".into(),
            span: Span::new(0, 0),
            mut_target: true,
        };
        let help = err.help().unwrap();
        assert!(help.contains("`let`"), "help: {help}");
        assert!(help.contains("reassigns"), "help: {help}");
        // The generic help must not leak in for the mut case.
        assert!(!help.contains("fix the spelling"), "help: {help}");
    }

    #[test]
    fn ts_type_casing_mistakes_get_targeted_hints() {
        assert!(unresolved("boolean").help().unwrap().contains("`bool`"));
        assert!(unresolved("Boolean").help().unwrap().contains("`bool`"));
        assert!(unresolved("String").help().unwrap().contains("`string`"));
        assert!(unresolved("Number").help().unwrap().contains("`number`"));
        assert!(unresolved("null").help().unwrap().contains("Option"));
        assert!(unresolved("undefined").help().unwrap().contains("Option"));
    }

    /// G571: `BigInt(n)` and `Number(b)` name the `std/bigint` conversion.
    #[test]
    fn the_js_number_bigint_conversions_point_at_std_bigint() {
        let help = unresolved("BigInt").help().unwrap();
        assert!(help.contains("bigint.from_number"), "{help}");
        assert!(!help.contains("fix the spelling"), "{help}");
        let help = unresolved("Number").help().unwrap();
        assert!(help.contains("bigint.to_number"), "{help}");
        // Record 210: the bigint sentence is stated for its own case only, and
        // text has its own conversion, so `Number(s)` is not sent to bigint.
        assert!(help.contains("To turn a `bigint` into a `number`"), "{help}");
        assert!(help.contains("number.parse(s)"), "{help}");
        assert!(!help.contains("into one,"), "{help}");
    }

    /// G254: a host global names the std module that wraps it, rather than
    /// the generic advice to declare a `document` of one's own.
    #[test]
    fn a_host_global_is_pointed_at_the_std_module_that_wraps_it() {
        for (name, module) in [
            ("document", "std/dom"),
            ("window", "std/dom"),
            ("localStorage", "std/storage"),
            ("sessionStorage", "std/storage"),
            ("console", "std/console"),
            ("setTimeout", "std/timers"),
            ("setInterval", "std/timers"),
            ("clearTimeout", "std/timers"),
            ("clearInterval", "std/timers"),
            ("fetch", "std/fetch"),
            ("globalThis", "std/*"),
            ("navigator", "std/*"),
        ] {
            let help = unresolved(name).help().unwrap();
            assert!(help.contains(module), "{name}: {help}");
            assert!(!help.contains("fix the spelling"), "{name}: {help}");
        }
    }

    #[test]
    fn an_ordinary_unknown_name_gets_the_generic_help() {
        assert!(unresolved("widget").help().unwrap().contains("fix the spelling"));
    }

    /// G177: a sibling module is imported by its bare name. The help used to
    /// offer `myapp/feature`, which reads as a package prefix no project has,
    /// and the author who followed it had to probe to find `import helper`.
    #[test]
    fn a_relative_import_is_told_the_three_true_spellings() {
        let help = ResolveError::RelativeImport {
            span: Span::new(0, 0),
        }
        .help()
        .unwrap();
        assert!(help.contains("`import std/io`"), "stdlib form: {help}");
        assert!(help.contains("`import helper`"), "sibling form: {help}");
        assert!(
            help.contains("`import queries/report`"),
            "subdirectory form: {help}"
        );
        assert!(help.contains("D15"), "the rule is named: {help}");
        assert!(!help.contains("myapp"), "no invented package prefix: {help}");
    }

    #[test]
    fn ts_primitive_and_generic_mistakes_get_targeted_hints() {
        // `int` is a real prelude type now (D31), so it resolves; a mis-cased
        // `Int`/`integer` points at it, and `float`/`double` point at `number`.
        assert!(unresolved("Int").help().unwrap().contains("`int`"));
        assert!(unresolved("integer").help().unwrap().contains("`int`"));
        assert!(unresolved("float").help().unwrap().contains("`number`"));
        assert!(unresolved("any").help().unwrap().contains("`unknown`"));
        assert!(unresolved("Promise").help().unwrap().contains("async fn"));
    }
}

/// The parenthetical that turns "that name is wrong" into "here is the right
/// one". Empty when the module exports nothing we can name.
///
/// A near-miss gets a single suggestion, because one obviously-intended name is
/// more useful than a list to read. Everything else gets the list, capped so a
/// wide module does not bury the message.
/// The tail of an E0105 for a name a `std/` module exported once and no
/// longer does: what to write instead. `None` for any other name.
pub fn removed_export(module: &str, name: &str) -> Option<&'static str> {
    match (module, name) {
        ("std/regex", "replace_all_literal") => Some(
            " (removed in 0.1.301: `replace_all` now inserts the replacement as written, so write `regex.replace_all`)",
        ),
        ("std/regex", "replace_all_literal_with") => Some(
            " (removed in 0.1.301: `replace_all_with` now inserts the replacement as written, so write `regex.replace_all_with`)",
        ),
        _ => None,
    }
}

pub fn export_suggestion<'a>(wanted: &str, mut exports: impl Iterator<Item = &'a str>) -> String {
    const MAX_LISTED: usize = 8;
    let mut names: Vec<&str> = Vec::new();
    for e in exports.by_ref() {
        names.push(e);
    }
    if names.is_empty() {
        return String::new();
    }
    names.sort_unstable();

    // A near miss: one edit for a typo, two for a transposition plus a slip.
    // Scaled down for short names so `int` does not "match" `abs`.
    let budget = match wanted.len() {
        0..=3 => 1,
        4..=7 => 2,
        _ => 3,
    };
    let best = names
        .iter()
        .map(|n| (edit_distance(wanted, n), *n))
        .filter(|(d, _)| *d <= budget)
        .min_by_key(|(d, n)| (*d, n.len()));
    if let Some((_, name)) = best {
        return format!(" (did you mean `{name}`?)");
    }

    if names.len() <= MAX_LISTED {
        format!(" (exports: {})", names.join(", "))
    } else {
        let rest = names.len() - MAX_LISTED;
        format!(
            " (exports: {}, and {rest} more)",
            names[..MAX_LISTED].join(", ")
        )
    }
}

/// The tail of an E0104 for a `std/` module that does not exist: the nearest
/// real module when the name is one or two edits off, every module otherwise.
/// The list is short enough to print whole, and an agent guessing module names
/// is the case it exists for.
pub fn std_module_suggestion(wanted: &str, modules: &[String]) -> String {
    if modules.is_empty() {
        return String::new();
    }
    let budget = match wanted.len() {
        0..=3 => 1,
        4..=7 => 2,
        _ => 3,
    };
    let best = modules
        .iter()
        .map(|m| (edit_distance(wanted, m), m))
        .filter(|(d, _)| *d <= budget)
        .min_by_key(|(d, m)| (*d, m.len()));
    if let Some((_, name)) = best {
        return format!(" (did you mean `std/{name}`?)");
    }
    format!(" (the std modules: {})", modules.join(", "))
}

/// Levenshtein distance, two rows rather than a full matrix.
pub(crate) fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.is_empty() {
        return b.len();
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0usize; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        cur[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            cur[j + 1] = (prev[j] + cost).min(prev[j + 1] + 1).min(cur[j] + 1);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

#[cfg(test)]
mod suggestion_tests {
    use super::export_suggestion;

    /// The case that produced the entry: an agent hunting one function in
    /// `std/random` spent eight builds on names that do not exist, while the
    /// module exports exactly `seeded` and the resolver held that list.
    #[test]
    fn a_module_with_few_exports_names_them_all() {
        let s = export_suggestion("int", ["Rng", "seeded"].into_iter());
        assert_eq!(s, " (exports: Rng, seeded)");
        // Every guess from the real session ends the search on the first build.
        for wanted in ["next", "float", "number", "range", "int_range", "between", "shuffle"] {
            let s = export_suggestion(wanted, ["Rng", "seeded"].into_iter());
            assert!(s.contains("seeded"), "`{wanted}` must be told the answer: {s}");
        }
    }

    /// A typo gets the one obviously-intended name rather than a list to read.
    #[test]
    fn a_near_miss_suggests_the_intended_name() {
        let s = export_suggestion("repeeat", ["repeat", "split", "trim"].into_iter());
        assert_eq!(s, " (did you mean `repeat`?)");
        let s = export_suggestion("fliter", ["filter", "find", "fold"].into_iter());
        assert_eq!(s, " (did you mean `filter`?)");
    }

    /// A short name must not "match" an unrelated short name: `int` against
    /// `abs` is three edits over three characters, which a flat budget would
    /// have accepted.
    #[test]
    fn a_short_name_does_not_match_an_unrelated_one() {
        let s = export_suggestion("int", ["abs", "max", "min"].into_iter());
        assert!(s.starts_with(" (exports:"), "expected a list, got {s}");
    }

    /// A wide module lists a capped set rather than burying the message.
    #[test]
    fn a_wide_module_caps_the_list_and_says_how_many_remain() {
        let names = ["a1", "b2", "c3", "d4", "e5", "f6", "g7", "h8", "i9", "j10"];
        let s = export_suggestion("zzzzzz", names.into_iter());
        assert!(s.contains("and 2 more"), "got {s}");
        assert!(s.contains("a1, b2"), "got {s}");
    }

    /// Nothing to suggest is silence, not an empty parenthetical.
    #[test]
    fn a_module_with_no_exports_suggests_nothing() {
        let s = export_suggestion("anything", std::iter::empty());
        assert_eq!(s, "");
    }
}

/// What a diagnostic's `alternatives` list holds.
///
/// `alternatives` carries four different kinds of name under one key: a
/// record's own fields, a module's exports, a tagged union's variant names, a
/// string-literal union's literal contents with their quotes stripped. A
/// consumer that wants to write one of them has to know which, and the only
/// way to know used to be to ask a second tool about the declared type and
/// read the shape of its answer, which fails for a union written inline
/// because no tool describes a type that is declared nowhere.
///
/// The compiler knows at the moment it builds the list, so the kind travels
/// with it from the construction site rather than being reconstructed
/// downstream. It lives in this crate because the resolver and the typechecker
/// both build such lists and this is the lower of the two.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlternativesKind {
    /// The variant names of a tagged union (D8). A variant with a payload is a
    /// constructor, so these are names and not values.
    Variants,
    /// The members of a string-literal union (D30), unquoted. Writing one means
    /// putting the quotes back.
    Literals,
    /// The fields a record declares (D7).
    Fields,
    /// The members TypeScript's library gives a built-in value: an
    /// `Array<T>`, a `string` or a `number` (G288). Kept apart from `Fields`
    /// because no declaration holds them, so there is nothing to add one to.
    Members,
    /// The names a module exports.
    Exports,
    /// The one rewrite of the offending expression that repairs it, written
    /// out (`option.from_optional(u.middle)`, D102), which `glyph fix` also
    /// writes.
    Rewrite,
}

impl AlternativesKind {
    /// The wire spelling, which is what every structured surface prints.
    pub fn as_str(self) -> &'static str {
        match self {
            AlternativesKind::Variants => "variants",
            AlternativesKind::Literals => "literals",
            AlternativesKind::Fields => "fields",
            AlternativesKind::Members => "members",
            AlternativesKind::Exports => "exports",
            AlternativesKind::Rewrite => "rewrite",
        }
    }
}
