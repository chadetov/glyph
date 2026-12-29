//! TypeScript reserved words that Glyph's lexer permits as identifiers.
//!
//! Glyph's keyword set (`glyph-lexer`'s `KEYWORDS`) is smaller than
//! TypeScript's reserved-word set, so a name like `class`, `new`, `switch`, or
//! `eval` lexes as an ordinary identifier and can be used as a declaration,
//! parameter, or binding name. The emitter copies such a name verbatim, so it
//! reaches `tsc` in a binding position where it is illegal (a plain reserved
//! word cannot name a `function`/`const`/parameter, and `eval`/`arguments`
//! cannot be bound in a strict-mode module). The result is a cascade of opaque
//! `tsc` errors mapped back to the Glyph source.
//!
//! Glyph is deliberately stricter than TypeScript, so the fix is to reject
//! these as identifier names at resolve time (a clean Glyph diagnostic) rather
//! than mangle them at emit time (which would break import-name matching across
//! modules). This list is the TypeScript reserved words that are *not* already
//! Glyph keywords — the ones that would otherwise slip through. Words already in
//! `KEYWORDS` (`let`, `const`, `interface`, `for`, `if`, `return`, `void`, ...)
//! never reach here because the lexer tokenizes them as keywords.
//!
//! Object keys, record field names, and member access are unaffected: those are
//! not binding positions and emit as-is (`{ default: v }`, `x.new` are valid
//! TS). Only names that become a TS *binding* identifier are checked.

/// True if `name` is a TypeScript reserved word that is not a Glyph keyword,
/// and so is illegal as an emitted TS binding identifier.
pub(crate) fn is_reserved_ts_word(name: &str) -> bool {
    matches!(
        name,
        // Reserved keywords (always, in any mode) that Glyph does not itself
        // reserve.
        "case"
            | "catch"
            | "class"
            | "debugger"
            | "default"
            | "delete"
            | "do"
            | "enum"
            | "export"
            | "extends"
            | "finally"
            | "function"
            | "instanceof"
            | "new"
            | "null"
            | "super"
            | "switch"
            | "this"
            | "throw"
            | "try"
            | "typeof"
            | "var"
            | "while"
            | "with"
            // Strict-mode reserved words (a TS module is always strict).
            | "implements"
            | "package"
            | "private"
            | "protected"
            | "public"
            | "static"
            | "yield"
            // Not keywords, but illegal as binding names in a strict-mode
            // module — the footgun that produces the opaque `tsc` "Invalid use
            // of 'eval'" / 'arguments' error.
            | "eval"
            | "arguments"
    )
}

// ---------------------------------------------------------------------------
// Global-shadow guard
// ---------------------------------------------------------------------------

/// Names that are legal TypeScript identifiers but are already bound in every
/// emitted module, so a Glyph top-level declaration carrying one silently
/// rebinds it.
///
/// This is a different claim from [`is_reserved_ts_word`]: those words `tsc`
/// itself rejects in a binding position (a loud, if badly-attributed, error).
/// These ones compile. `type Value = | Num(number) | Error(string)` emits
/// `export function Error(...)` at module top level, and every later
/// `new Error(...)` in the same module resolves to the variant constructor.
/// `type Key = string | number` emits `export const number`, which shadows the
/// prelude `number` namespace and breaks `number.to_string`. Both build clean
/// and mean the wrong thing, which is why the check lives here (verifiability)
/// instead of being left to `tsc`.
///
/// # Keeping this list true
///
/// Group 1 is derived from `glyph-emit`: every JavaScript global that appears
/// inside a string literal the emitter writes into its output. **Adding a new
/// global reference to the emitter requires adding it here**, the same
/// both-directions discipline as the lexer's `KEYWORDS` table. The
/// `emitter_globals_are_all_listed` test below greps `glyph-emit/src` and fails
/// when the two drift apart.
///
/// Group 2 is the ambient prelude: the globals declared in
/// `runtime/glyph-prelude.d.ts` (`par`, `print`, `assert`, `number`) plus
/// Glyph's primitive type names, which `crates/glyph-resolver/src/prelude.rs`
/// puts in scope in every module without an import.
///
/// Std namespace names (`io`, `math`, `path`, ...) are deliberately *not*
/// here: they are only in scope in a module that imports them, and that case is
/// already `E0100` (duplicate top-level name) at the same declaration span.
/// Rejecting `fn path` in a module that never imports `std/path` would make
/// E0110's "this declaration would shadow it" claim false.
pub(crate) fn shadowed_global(name: &str) -> Option<ShadowOrigin> {
    // `JS_GLOBALS` is deliberately not rejected any more. A domain type really
    // is called `Error` sometimes: a spreadsheet cell is
    // `Number | Text | Empty | Error`, and taking the name away made the app
    // carry `Cellerr`. The emitter captures the global it needs under a private
    // alias in any module that shadows one, so the author keeps the name and
    // the compiler keeps the global. The list stays here because the emitter
    // reads it to know what to capture, and a drift test keeps it in step.
    if PRELUDE_GLOBALS.contains(&name) {
        return Some(ShadowOrigin::Prelude);
    }
    None
}

/// JavaScript globals the emitted TypeScript refers to.
///
/// These are no longer forbidden as declaration names. A module that shadows
/// one captures the real global under a private alias and the emitter's own
/// references go through that, so the author keeps the name (G63). The list is
/// public because `glyph-emit` reads it to know what to capture, and the drift
/// test below greps the emitter to keep the two in step: a global the emitter
/// starts referencing without an entry here would shadow silently again.
///
/// `Array` is the exception and is *also* in `PRELUDE_GLOBALS`, which still
/// rejects it: it is a Glyph type name, not merely a global the compiler uses.
pub const JS_GLOBALS: &[&str] = &[
    // `Object.keys` / `Object.entries` / `Object.values` in record descriptors
    // and `for ... in` lowering.
    "Object",
    // `Array<T>` in emitted type positions and `Array.isArray` in descriptors.
    "Array",
    // `Promise<T>` as every `async fn`'s emitted return type.
    "Promise",
    // `Number.isInteger` in the `int` boundary check (D31).
    "Number",
    // `new Error(...)` in the lowering of `?`, `match` fallthrough, and the
    // descriptor `parse` throw paths.
    "Error",
    // `Record<string, unknown>` in emitted field access and in `redact`. A
    // TypeScript built-in utility type, not a Glyph prelude name: it belongs
    // here so E0110 says where it actually comes from.
    "Record",
    // `Math.trunc` over a bound of a `for` that counts `array.range(..)`.
    "Math",
    // `Date` is deliberately absent: the emitter never writes it (the only
    // occurrence in glyph-emit is a test fixture for `extern_ts("Date.now()")`),
    // so a module declaring `type Date` shadows nothing and rejecting it would
    // make E0110's claim false. `examples/corpus/calendar.glyph` is the real
    // program this would have broken. The drift test below adds it the day the
    // emitter starts referencing it.
];

/// Ambient prelude *types* the emitter writes on its own initiative, which a
/// module may still declare for itself (G644, D95).
///
/// The emitter writes `Issue[]` into every descriptor's `parse` return type and
/// into the record descriptor's `const __issues: Issue[] = []`. A module whose
/// top-level scope binds its own `Issue` would capture those references, which
/// is how G80 shipped. Rather than take the name away, the emitter spells the
/// prelude type `__GlyphIssue` in such a module (the `__` prefix is the
/// compiler's, G643), and `runtime/glyph-prelude.d.ts` declares that name with
/// `Issue` as a second name for it. Every other module's output is unchanged.
///
/// The drift test below keeps this list honest: an ambient prelude type the
/// emitter writes must be in `PRELUDE_GLOBALS` (rejected as a declaration
/// name) or here (captured), and a captured one must reach the output only
/// through the emitter's `self.p(..)` accessor.
pub const CAPTURED_PRELUDE: &[&str] = &["Issue"];

/// True when `name` belongs to the compiler (G643, D95): an identifier that
/// begins with `__`. The emitter writes about forty such names into every
/// module (`__GlyphResult`, `__GlyphIssue`, `__glyph_ok`, `__issues`,
/// `__parse`, ...), so a user binding with one of these collides with the
/// emitted code, and only `tsc` noticed, at the emitted line.
pub(crate) fn is_compiler_reserved_name(name: &str) -> bool {
    name.starts_with("__")
}

/// Prelude names in scope in every module with no import: the ambient globals
/// declared in `runtime/glyph-prelude.d.ts` plus Glyph's primitive type names.
pub(crate) const PRELUDE_GLOBALS: &[&str] = &[
    // Ambient values from runtime/glyph-prelude.d.ts.
    "par", "print", "assert", "number", // Primitive type names (see prelude.rs).
    "string", "int", "bigint", "bool", "void", "unknown", "never",
    // `Issue` used to be here (G80): the emitter writes it on its own
    // initiative, so a module-local `type Issue` broke every descriptor in its
    // module. It is a domain word (an issue tracker's core type), so since
    // G644 (D95) the emitter captures it instead, as G63 does for `Error`:
    // see `CAPTURED_PRELUDE`.
    // `Array` is the one JavaScript global that is also a Glyph prelude *type*.
    // The other four the emitter references (`Object`, `Error`, `Number`,
    // `Promise`) mean nothing in Glyph, so a module may take those names and the
    // emitter captures the global it needs under an alias. `Array` is different:
    // `Array<string>` is how every Glyph program spells an array, so a local
    // `type Array` does not merely shadow a global the compiler uses, it
    // redefines a language type for the rest of the module. Capturing cannot
    // help with that, because the name the *author* writes is the one that
    // changed meaning.
    "Array",
    // `Record` is emitted the same way but is not a prelude name: it is a
    // TypeScript built-in, and is left available for the same reason `Error` is.
    //
    // Deliberately absent, on the `Date` precedent: `Schema`, `Component`,
    // `Option`. The emitter only ever writes those because the *user* wrote
    // them in a type annotation, so a module declaring one shadows nothing.
    // `Result`, `Ok`, `Err`, `infer_output` and the `schema` factory are all
    // emitted under `__Glyph`-prefixed aliases, so they cannot be shadowed.
];

/// Where a shadowed name comes from. Drives the E0110 message, whose whole job
/// is to name the mechanism.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShadowOrigin {
    JsGlobal,
    Prelude,
}

impl ShadowOrigin {
    /// The phrase that goes into "the emitted module references the {} `X`".
    pub fn describe(self) -> &'static str {
        match self {
            ShadowOrigin::JsGlobal => "JavaScript global",
            ShadowOrigin::Prelude => "Glyph prelude global",
        }
    }
}

/// True if `name` is one of Glyph's primitive type names. Used to recognize the
/// `type Key = string | number` misparse, where D8's tagged-union syntax turns
/// bare primitives into variant constructors.
pub(crate) fn is_primitive_type_name(name: &str) -> bool {
    matches!(
        name,
        "string" | "number" | "int" | "bigint" | "bool" | "void" | "unknown" | "never"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_reserved_words() {
        for w in [
            "class", "new", "switch", "eval", "arguments", "default", "typeof", "this", "static",
            "yield", "enum", "function",
        ] {
            assert!(is_reserved_ts_word(w), "{w} should be reserved");
        }
    }

    #[test]
    fn allows_ordinary_and_glyph_keyword_names() {
        // Glyph keywords never reach here (the lexer eats them), and ordinary
        // identifiers are fine.
        for w in [
            "eval_result", "klass", "widget", "let", "const", "interface", "match", "value", "map",
            "filter", "News", "classy",
        ] {
            assert!(!is_reserved_ts_word(w), "{w} should be allowed");
        }
    }

    #[test]
    fn js_globals_the_emitter_references_are_available_as_names() {
        // G63. These were rejected; a module may take them now, and the emitter
        // captures the real global under an alias. `Array` is the exception and
        // is covered by the prelude test below: it is a Glyph type name.
        for w in ["Error", "Number", "Object", "Promise"] {
            assert_eq!(
                shadowed_global(w),
                None,
                "{w} should be available as a declaration name"
            );
        }
        assert_eq!(
            shadowed_global("Array"),
            Some(ShadowOrigin::Prelude),
            "Array stays reserved: it is how Glyph spells an array"
        );
    }

    #[test]
    fn flags_prelude_globals() {
        for w in [
            "number", "par", "assert", "print", "string", "int", "bigint", "bool", "void",
            "unknown", "never",
        ] {
            assert_eq!(
                shadowed_global(w),
                Some(ShadowOrigin::Prelude),
                "{w} should be flagged as a prelude global"
            );
        }
        // The other half of the rule: a prelude type the emitter never writes
        // on its own initiative stays legal, same as `Date` among the JS
        // globals. `Schema`/`Component` only reach the output because the user
        // wrote them in an annotation.
        assert_eq!(shadowed_global("Schema"), None);
        assert_eq!(shadowed_global("Component"), None);
        // G644: `Issue` is a domain word and is captured, not reserved.
        assert_eq!(shadowed_global("Issue"), None);
    }

    #[test]
    fn a_double_underscore_name_is_the_compilers() {
        for w in ["__GlyphResult", "__GlyphIssue", "__glyph_ok", "__issues", "__", "__x"] {
            assert!(is_compiler_reserved_name(w), "{w} should be the compiler's");
        }
        for w in ["_", "_x", "_unused", "a__b", "x__", "Issue"] {
            assert!(!is_compiler_reserved_name(w), "{w} should be the author's");
        }
    }

    #[test]
    fn allows_ordinary_names_and_unimported_std_namespaces() {
        // `path`/`io`/`math` name std modules but are only in scope when the
        // module imports them, which is already E0100.
        for w in [
            "Value", "make_error", "ErrorKind", "Numbers", "path", "io", "math", "json", "Result",
            "Ok",
        ] {
            assert_eq!(shadowed_global(w), None, "{w} should be allowed");
        }
    }

    /// Anti-drift: every JavaScript global the emitter writes into its output
    /// must be in `JS_GLOBALS`. `Number` was harmless until the `int` boundary
    /// check started emitting `Number.isInteger`, which is exactly how the
    /// shadow bug shipped. Scans string literals in `glyph-emit/src` for
    /// `new Global(` / `Global.member` over a curated set of standard globals.
    #[test]
    fn emitter_globals_are_all_listed() {
        const CANDIDATES: &[&str] = &[
            "Object",
            "Array",
            "Promise",
            "Number",
            "Error",
            "Record",
            "Date",
            "JSON",
            "Math",
            "String",
            "Boolean",
            "Symbol",
            "Map",
            "Set",
            "WeakMap",
            "WeakSet",
            "RegExp",
            "BigInt",
            "Proxy",
            "Reflect",
            "Intl",
            "ArrayBuffer",
            "TypeError",
            "RangeError",
            "SyntaxError",
            "Function",
        ];

        let emit_src = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../glyph-emit/src")
            .canonicalize()
            .expect("glyph-emit/src must exist next to glyph-resolver");

        // Ambient prelude *types*. Same drift risk, different list: these are
        // shadowable by a module-local `type X`, which is how a module-local
        // `Issue` silently broke every descriptor in its module.
        const PRELUDE_CANDIDATES: &[&str] = &[
            "Issue",
            "Schema",
            "Component",
            "Option",
            "Result",
            "infer_output",
        ];

        let mut seen: Vec<(String, String)> = Vec::new();
        let mut seen_prelude: Vec<(String, String)> = Vec::new();
        for entry in std::fs::read_dir(&emit_src).expect("read glyph-emit/src") {
            let path = entry.expect("dir entry").path();
            if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                continue;
            }
            let full = std::fs::read_to_string(&path).expect("read emit source");
            // Only the emitter's own output counts. Test modules quote plenty of
            // TypeScript the compiler never writes (`extern_ts("Date.now()")`).
            let src = match full.find("\n#[cfg(test)]") {
                Some(i) => full[..i].to_string(),
                None => full,
            };
            for literal in string_literals(&src) {
                for g in CANDIDATES {
                    if mentions_global(&literal, g) {
                        seen.push((
                            (*g).to_string(),
                            path.file_name().unwrap().to_string_lossy().into_owned(),
                        ));
                    }
                }
                for g in PRELUDE_CANDIDATES {
                    if mentions_global(&literal, g) {
                        seen_prelude.push((
                            (*g).to_string(),
                            path.file_name().unwrap().to_string_lossy().into_owned(),
                        ));
                    }
                }
            }
        }

        // Every global the emitter writes now goes through `self.g("X")`, which
        // returns the captured alias in a module that shadows `X` (G63). That
        // call is the precise signal: scanning for it finds exactly the set the
        // emitter depends on, where the old scan read literal `X.member` text
        // that routing removed.
        let mut routed: Vec<(String, String)> = Vec::new();
        let mut routed_prelude: Vec<(String, String)> = Vec::new();
        for entry in std::fs::read_dir(&emit_src).expect("read glyph-emit/src") {
            let path = entry.expect("dir entry").path();
            if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                continue;
            }
            let full = std::fs::read_to_string(&path).expect("read emit source");
            let src = match full.find("\n#[cfg(test)]") {
                Some(i) => full[..i].to_string(),
                None => full,
            };
            let mut rest = src.as_str();
            while let Some(i) = rest.find("self.g(\"") {
                rest = &rest[i + 8..];
                if let Some(j) = rest.find('"') {
                    routed.push((
                        rest[..j].to_string(),
                        path.file_name().unwrap().to_string_lossy().into_owned(),
                    ));
                }
            }
            // The prelude counterpart (G644): `self.p("Issue")` is `Issue`, or
            // `__GlyphIssue` in a module that binds its own `Issue`.
            let mut rest = src.as_str();
            while let Some(i) = rest.find("self.p(\"") {
                rest = &rest[i + 8..];
                if let Some(j) = rest.find('"') {
                    routed_prelude.push((
                        rest[..j].to_string(),
                        path.file_name().unwrap().to_string_lossy().into_owned(),
                    ));
                }
            }
        }
        let unlisted: Vec<_> = routed_prelude
            .iter()
            .filter(|(g, _)| !CAPTURED_PRELUDE.contains(&g.as_str()))
            .collect();
        assert!(
            unlisted.is_empty(),
            "glyph-emit routes a prelude type through `self.p(..)` that CAPTURED_PRELUDE does \
             not list, so no module would capture it: {unlisted:?}"
        );
        let unlisted: Vec<_> = routed
            .iter()
            .filter(|(g, _)| !JS_GLOBALS.contains(&g.as_str()))
            .collect();
        assert!(
            unlisted.is_empty(),
            "glyph-emit routes a global through `self.g(..)` that JS_GLOBALS does not list, \
             so no module would capture it and a declaration of that name would shadow it \
             again: {unlisted:?}"
        );

        // Guard the scanner itself: if it stops finding anything, it stops
        // guarding anything.
        for expected in ["Object", "Array", "Promise", "Number", "Error"] {
            assert!(
                routed.iter().any(|(g, _)| g == expected),
                "the drift scan found no `self.g(\"{expected}\")` in glyph-emit; \
                 the scanner is broken, not the emitter"
            );
        }
        for expected in CAPTURED_PRELUDE {
            assert!(
                routed_prelude.iter().any(|(g, _)| g == expected),
                "the drift scan found no `self.p(\"{expected}\")` in glyph-emit; \
                 the scanner is broken, not the emitter"
            );
        }
        // And the scanner that reads literals still sees a prelude type in
        // emitted text: `Schema<T>` in quoted prose must not count, and
        // `Issue[]` written literally would.
        assert!(mentions_global("const __issues: Issue[] = []", "Issue"));

        let missing: Vec<_> = seen
            .iter()
            .filter(|(g, _)| !JS_GLOBALS.contains(&g.as_str()))
            .collect();
        assert!(
            missing.is_empty(),
            "glyph-emit emits references to JavaScript globals that reserved.rs does not guard \
             against shadowing: {missing:?}. Add them to JS_GLOBALS (and to the reserved-word \
             table in docs/reference/reserved-words.md)."
        );

        // A captured prelude type written as literal text bypasses the
        // capture, which is G80 again: route it through `self.p(..)`.
        let bypassing: Vec<_> = seen_prelude
            .iter()
            .filter(|(g, _)| CAPTURED_PRELUDE.contains(&g.as_str()))
            .collect();
        assert!(
            bypassing.is_empty(),
            "glyph-emit writes a captured prelude type as literal text instead of through \
             `self.p(..)`, so a module that declares its own would capture the emitter's \
             reference: {bypassing:?}"
        );
        let missing: Vec<_> = seen_prelude
            .iter()
            .filter(|(g, _)| {
                !PRELUDE_GLOBALS.contains(&g.as_str()) && !CAPTURED_PRELUDE.contains(&g.as_str())
            })
            .collect();
        assert!(
            missing.is_empty(),
            "glyph-emit emits references to ambient prelude types that reserved.rs does not \
             guard against shadowing: {missing:?}. A module-local `type X` with one of these \
             names wins over the prelude and breaks the emitted module. Capture it (add it to \
             CAPTURED_PRELUDE and route it through `self.p(..)`) or reserve it in \
             PRELUDE_GLOBALS (and in the reserved-word table in \
             docs/reference/reserved-words.md)."
        );
    }

    /// The reserved-word reference page exists so a reader can grep one file
    /// instead of three source files. That only holds while it is complete:
    /// every lexer keyword, every TS reserved word, and every shadowed global
    /// must appear on it.
    #[test]
    fn the_reserved_word_reference_lists_every_name() {
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../..")
            .canonicalize()
            .expect("repo root");
        let doc = std::fs::read_to_string(repo.join("docs/reference/reserved-words.md"))
            .expect("docs/reference/reserved-words.md must exist");

        let token_rs =
            std::fs::read_to_string(repo.join("glyph-compiler/crates/glyph-lexer/src/token.rs"))
                .expect("read token.rs");
        let keywords: Vec<&str> = token_rs
            .lines()
            .filter_map(|l| {
                let l = l.trim();
                let rest = l.strip_prefix("(\"")?;
                let (word, tail) = rest.split_once('"')?;
                tail.starts_with(", Token::").then_some(word)
            })
            .collect();
        assert!(keywords.len() > 25, "keyword scrape found {keywords:?}");

        let ts_words: Vec<&str> = TS_RESERVED_FOR_DOCS.to_vec();

        for name in keywords
            .iter()
            .chain(ts_words.iter())
            .chain(JS_GLOBALS.iter())
            .chain(PRELUDE_GLOBALS.iter())
        {
            assert!(
                doc.contains(*name),
                "docs/reference/reserved-words.md does not list `{name}`"
            );
        }

        // And the reverse for the TS list, so a word dropped from the guard
        // does not linger in the docs as a rule Glyph no longer enforces.
        for w in &ts_words {
            assert!(is_reserved_ts_word(w), "`{w}` is documented but not guarded");
        }
    }

    /// The TS reserved words the doc page tabulates. Mirrors
    /// `is_reserved_ts_word`, which is a `matches!` and cannot be iterated.
    const TS_RESERVED_FOR_DOCS: &[&str] = &[
        "case",
        "catch",
        "class",
        "debugger",
        "default",
        "delete",
        "do",
        "enum",
        "export",
        "extends",
        "finally",
        "function",
        "instanceof",
        "new",
        "null",
        "super",
        "switch",
        "this",
        "throw",
        "try",
        "typeof",
        "var",
        "while",
        "with",
        "implements",
        "package",
        "private",
        "protected",
        "public",
        "static",
        "yield",
        "eval",
        "arguments",
    ];

    /// True when `literal` uses `global` the way emitted TypeScript would:
    /// `Object.keys`, `new Error(`, `Promise<T>`. A whole-word match followed
    /// by `.`, `(`, or `<`, so prose like "non-exhaustive match" and Rust
    /// identifiers embedded in format strings do not trip it.
    #[test]
    fn a_name_quoted_in_diagnostic_prose_is_not_an_emitted_reference() {
        assert!(!mentions_global("Take a `Schema<T>` and read with it", "Schema"));
        assert!(mentions_global("const s: Schema<T> = x", "Schema"));
        assert!(mentions_global("const __issues: Issue[] = []", "Issue"));
    }

    fn mentions_global(literal: &str, global: &str) -> bool {
        let bytes = literal.as_bytes();
        let mut from = 0;
        while let Some(rel) = literal[from..].find(global) {
            let start = from + rel;
            let end = start + global.len();
            // A name opening a Markdown code span (`` `Schema<T>` ``) is
            // diagnostic prose quoting Glyph source, as in an E0304 help, not
            // text the emitter writes into a module. Emitted TypeScript never
            // puts a type reference straight after a backtick.
            let before_ok = start == 0
                || !(bytes[start - 1].is_ascii_alphanumeric()
                    || bytes[start - 1] == b'_'
                    || bytes[start - 1] == b'`');
            // `[` matters as much as the rest: `Issue[]` is how the descriptor
            // return type is written, and not seeing it is exactly how the
            // `Issue` shadow bug shipped.
            let after_ok = matches!(
                bytes.get(end),
                Some(b'.') | Some(b'(') | Some(b'<') | Some(b'[')
            );
            if before_ok && after_ok {
                return true;
            }
            from = end;
        }
        false
    }

    /// Every double-quoted Rust string literal in `src`, with escapes left as
    /// written. Good enough for the drift scan: it only needs the emitted text.
    fn string_literals(src: &str) -> Vec<String> {
        let mut out = Vec::new();
        let bytes: Vec<char> = src.chars().collect();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == '"' {
                let mut j = i + 1;
                let mut buf = String::new();
                while j < bytes.len() && bytes[j] != '"' {
                    if bytes[j] == '\\' && j + 1 < bytes.len() {
                        buf.push(bytes[j + 1]);
                        j += 2;
                        continue;
                    }
                    if bytes[j] == '\n' {
                        break;
                    }
                    buf.push(bytes[j]);
                    j += 1;
                }
                out.push(buf);
                i = j + 1;
                continue;
            }
            i += 1;
        }
        out
    }

    /// The parser lets E0013 stand aside after a bare word from
    /// `TS_STATEMENT_WORDS` (record 117, B1) because such a word can never be
    /// bound, so the program still fails to resolve. That holds only while
    /// every word there is reserved here, or is the Glyph keyword `const`.
    #[test]
    fn every_ts_statement_word_the_parser_trusts_is_unbindable() {
        for w in glyph_parser::TS_STATEMENT_WORDS {
            assert!(
                *w == "const" || is_reserved_ts_word(w),
                "`{w}` can be bound, so a bare `{w}` before a statement on its line would compile"
            );
        }
    }

    /// And end to end: the line the parser lets through still fails, as an
    /// unresolved name.
    #[test]
    fn a_bare_ts_statement_word_before_a_statement_does_not_resolve() {
        for w in glyph_parser::TS_STATEMENT_WORDS {
            let src = format!("module m\n\nfn f(x: int) -> void {{\n  {w} x\n}}\n");
            let module = glyph_parser::parse(&src).unwrap_or_else(|e| panic!("{w}: {e:?}"));
            let symbols = crate::collect_module_symbols(&module).expect("collect");
            let (_, errors) = crate::resolve_module(&module, symbols, &crate::build_prelude());
            assert!(
                errors.iter().any(
                    |e| matches!(e, crate::ResolveError::UnresolvedName { name, .. } if name == w)
                ),
                "`{w} x` resolved: {errors:?}"
            );
        }
    }
}
