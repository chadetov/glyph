//! Glyph resolver — Phase 1 week 2.
//!
//! Two responsibilities:
//! - Build a `SymbolTable` of every top-level declaration and import in a
//!   `Module`.
//! - Walk every expression and pattern, mapping each identifier reference to
//!   either a local binding, a module-level symbol, an imported symbol, or a
//!   prelude built-in. Unresolved names produce structured `ResolveError`s.
//!
//! Salsa-backed per Q5 hybrid: the day-3+ slice wraps `collect_module_symbols`
//! and `resolve_module` as tracked queries (I4 — per-file inputs,
//! per-declaration intermediates). Until then both are pure functions of the
//! AST; the API is salsa-shaped already.
//!
//! Implements (Phase 1 week 2):
//! - D15 three import forms; no relative imports (barrel-file and re-export
//!   detection arrive in week 2 day 3+ once the module graph spans files)
//! - D19 `component` declarations resolved like `fn` declarations
//! - D20 `const` module-level, `let` function-level (parser enforces;
//!   resolver trusts the grammar)
//! - D4  `fn` declaration vs anonymous expression

#![forbid(unsafe_code)]

mod collect;
mod error;
mod import_policy;
mod lints;
mod module_graph;
mod stdlib_types;
mod prelude;
mod reserved;
mod resolve;
mod symbol;

pub use collect::{collect_module_symbols, collect_module_symbols_with, ModuleSymbols};
pub use error::{AlternativesKind, ResolveError, Severity, ShadowOrigin};
pub use import_policy::{
    drop_superseded_by_ban, read_glyph_config, verify_banned_imports, ConfigError, GlyphConfigRead,
    ImportBan, ImportPolicy, ProjectFacts, AUDIT_POLICY_FIELDS, GLYPH_KEYS, IMPORT_AUDIT_FIELDS,
};
pub use lints::{module_lints, no_export_surface_lint};
pub use reserved::{CAPTURED_PRELUDE, JS_GLOBALS};
pub use module_graph::{
    path_key, verify_imports, verify_local_imports, verify_module_declaration,
    verify_qualified_type_refs, CompositeGraph, ModuleExports, ModuleGraph, ModuleId,
    ModuleInterner, ModuleResolution, ModuleSite, StdlibStubs, RESERVED_MODULE_PREFIXES,
};
pub use stdlib_types::{
    is_stdlib_constant, is_stdlib_type_only, stdlib_constant_pairs, stdlib_type_only_pairs,
};
pub use prelude::{build_prelude, prelude_declaring_module, Prelude};
pub use resolve::{
    resolve_module, PatternPath, QualifiedTypeRef, ResolutionMap, ResolvedModule, ResolvedRef,
};
pub use symbol::{DeclKey, PreludeKind, Symbol, SymbolId, SymbolKind, SymbolTable};

#[cfg(test)]
mod smoke {
    #[test]
    fn library_exports_compile() {
        let _ = super::build_prelude();
    }
}
