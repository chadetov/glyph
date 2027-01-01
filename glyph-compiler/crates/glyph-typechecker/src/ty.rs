//! The Glyph type representation, `Ty`.
//!
//! Distinct from `glyph_ast::TypeExpr`: a `TypeExpr` is the syntactic shape the
//! user wrote (e.g. `Array<User>`); a `Ty` is the resolved, normalized type
//! the rest of the compiler reasons about (`App(Array, [User])` where `User`
//! itself is a `Named` pointing at a resolver-assigned symbol).
//!
//! Week 2 scope (this slice): the enum exists and every `Expr` node gets a
//! `Ty` (mostly `Unknown`). Week 3 will populate it from function signatures,
//! match arms, and tagged-union dispatch.
//!
//! Design notes:
//! - `Ty` is interned by reference identity via `Arc`. Cheap to clone, share
//!   across the salsa cache once that wraps in week 2 day-3+ (I4).
//! - No mapped types (Q1 → v1.1). No refinement types (Q15 nominal newtypes
//!   only). No conditional types. The v1 floor.
//! - The prelude types (`Result`, `Option`, `Array`, primitives) are
//!   `Ty::Named` with `SymbolId`s pre-assigned by `glyph-resolver::prelude`.

use std::sync::Arc;

use glyph_ast::Ident;

/// A resolved Glyph type. Built by the typechecker from `glyph_ast::TypeExpr`
/// plus resolution information.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ty {
    /// Placeholder type — emitted for any expression we don't yet know how to
    /// check. Acceptance for week 2 is "every Expr has a Ty"; `Unknown` is
    /// the legal v0 default everywhere we haven't propagated a real type.
    Unknown,

    /// A built-in primitive: `string`, `number`, `bigint`, `bool`, `void`.
    Prim(Primitive),

    /// `unknown` — TypeScript's `unknown`. A top type; only assignable via an
    /// `is` check or explicit cast. Distinct from `Unknown` (that's the
    /// compiler's "haven't figured it out yet" placeholder).
    UnknownTop,

    /// `never` — the bottom type (D47). No value has it, so it is assignable to
    /// everything and nothing but itself is assignable to it. A function
    /// declared to return it does not return: the `return` a caller would
    /// otherwise need after calling it is unreachable, and a `match` arm that
    /// ends in one needs no value.
    Never,

    /// A named type referenced by symbol id. The actual definition lives in
    /// the resolver's symbol table; the typechecker fetches it on demand.
    /// `path` is the original lexical path for diagnostics (e.g. `["http", "Response"]`
    /// or `["Result"]`).
    Named {
        symbol: SymbolRef,
        path: Vec<Ident>,
    },

    /// A type-parameter binding inside a generic declaration. `fn f<T>(...)`
    /// emits a `Param("T", DeclSlot::Fn(idx))` so monomorphization can
    /// substitute.
    Param { name: Ident, owner: ParamOwner },

    /// Generic application: `Result<User, FeedError>` is `App(Result, [User, FeedError])`.
    App { base: Arc<Ty>, args: Vec<Ty> },

    /// Structural record type: `{ name: string, age: number }`. Optional
    /// fields recorded.
    Record { fields: Vec<RecordField> },

    /// Function type: `fn(a: string, b: number) -> bool`.
    Fn {
        params: Vec<FnParam>,
        return_ty: Arc<Ty>,
        is_async: bool,
        /// The type parameters the function declares, in order, so a call
        /// through a value bound to it (`let f = id; f<number>(x)`) binds
        /// written type arguments and counts them (E0233) the way a call of
        /// the declaration does. Reading them off the resolved declaration
        /// only, as the call site once did, dropped them silently for any
        /// function reached through a binding.
        ///
        /// `None` is "not known", which is different from "none": a stdlib
        /// signature is modeled without its TypeScript type parameters, so
        /// claiming it takes 0 would refuse a call `tsc` accepts. Everything
        /// Glyph source spells (a `fn`, a `component`, a lambda, a written
        /// `fn(...)` type) knows its list, which is empty unless the
        /// declaration has `<...>`.
        type_params: Option<Vec<Ident>>,
    },

    /// Tagged union (D8): `Ok(T) | Err(E)`. Variants carry an optional payload.
    Union { variants: Vec<UnionVariant> },

    /// A string-literal union type (`"free" | "pro"`, D30), and the type of a
    /// written string literal, which is the one-literal union it spells
    /// (G237).
    ///
    /// The literal set drives three things: a `match` over the type is
    /// exhaustive without an `else` when every literal is covered;
    /// assignability compares two sets by subset, so `"read"` fits a `Mode`
    /// and `"nope"` does not; and the emitter re-states the set as a
    /// TypeScript assertion so `tsc` does not narrow a binding to the literal
    /// last written into it.
    ///
    /// A declaration in another module does *not* appear here: it keeps its
    /// name as a `Ty::Imported` and the set is read from the declaration
    /// through `imported_string_literal_union_values` (G233).
    StringLiteralUnion(Vec<String>),

    /// The join of string-literal candidates when at least one of them is a
    /// named string-literal union (G648, D92). `pair(m, "c")` with `m: Mode`
    /// binds `T` to `Mode | "c"`, as `tsc` infers it. The members are kept,
    /// `Mode` by name, so a diagnostic that later compares the binding says
    /// "found `Mode | "c"`" rather than a flattened `"a" | "b" | "c"` (the
    /// G75 rule).
    ///
    /// Only the call binder builds one; no source spelling lowers to it. Each
    /// member is a named string-literal union (a `Ty::Named` or a
    /// `Ty::Imported` whose declaration is one) or a single
    /// `Ty::StringLiteralUnion` holding the loose literals. A join is never a
    /// member of another, it holds at least two members, and no member covers
    /// another. Its literal set is the union of its members' sets, and every
    /// relation reads it through that set.
    LiteralJoin(Vec<Ty>),

    /// A type whose declaration lives in another module (`import catalog { Sheet }`,
    /// `catalog.Sheet`, or `c.Sheet` through an alias). Identified by the
    /// *source* module's path and the type's own name, never by a `SymbolRef`:
    /// a foreign module's symbol ids index an unrelated symbol in the
    /// consumer's table, so carrying one would be a live mis-resolution bug.
    ///
    /// The same declaration produces the same `Ty::Imported` under all three
    /// import spellings, which is what keeps a guarantee from depending on how
    /// a type was brought into scope. The declaration itself is resolved lazily
    /// (`DeclTyResolver::imported_type_decl`) at the one place that needs it,
    /// so nothing here expands and a self-referential type terminates.
    Imported { module: ModuleKey, name: Ident },

    /// A pending `T` (D51): the value of a call to a callee the checker knows
    /// is async (an `async fn` declaration, an async lambda, a value of type
    /// `async fn(...) -> T`, or a stdlib function modeled async) that is not
    /// the direct operand of `await`. It is the `Promise<T>` the emitted
    /// TypeScript holds, and `await` unwraps it to the `T`.
    ///
    /// Before this the call typed as its result, so `let n: number = load()`
    /// passed the checker and only `tsc` refused it, and `match try_save(2)`
    /// was checked against a `Result` the program never held (G384). A
    /// pending value may stand only where something waits for it; every other
    /// position is E0238. It is never assignable to anything, including the
    /// `T` it resolves to, so no relation below accepts one by accident.
    Pending(Arc<Ty>),
}

/// The key a module is known by inside one project: its path segments joined
/// with `/` (`["db", "catalog"]` → `"db/catalog"`). Built by
/// `lower::module_key`, and the single spelling every cross-module query is
/// looked up by, so a `Ty::Imported`'s `module` and a `DeclTyResolver` argument
/// cannot disagree.
///
/// Deliberately not an `Ident`: `"db/catalog"` is not an identifier, and while
/// the two shared a type nothing stopped a symbol name being passed where a
/// registry key was wanted.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ModuleKey(Arc<str>);

impl ModuleKey {
    /// The slash-joined path, the form every `DeclTyResolver` method takes.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for ModuleKey {
    fn from(s: &str) -> Self {
        ModuleKey(Arc::from(s))
    }
}

impl From<String> for ModuleKey {
    fn from(s: String) -> Self {
        ModuleKey(Arc::from(s.as_str()))
    }
}

impl std::fmt::Display for ModuleKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// The type parameters a generic declaration lists, in order, and the bound
/// each one writes (G264): absent for a parameter written with no bound,
/// `None` for one whose bound the checker does not read (an `extern_ts` or
/// `typeof` bound, or a cycle of parameters bounding one another).
///
/// The order is what pairs a written type argument with its parameter; the
/// bounds are what the argument is checked against. A call site, a type
/// application and a component element all read the declaration's bounds
/// through this one shape, local or imported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclBounds {
    pub generics: Vec<Ident>,
    pub bounds: indexmap::IndexMap<Ident, Option<Ty>>,
}

/// The lowered form of a `type` declaration as seen from *another* module: its
/// name, its generic parameter names, and its body lowered on the source side
/// (so any type the body names is resolved against the declaring module).
/// A sibling type named inside the body is itself a `Ty::Imported`.
///
/// Produced by `glyph_db::exported_type` and handed across through
/// `DeclTyResolver::imported_type_decl`; the export/import split in the naming
/// is source side versus consumer side of the same declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedTypeDecl {
    pub name: Ident,
    pub generics: Vec<Ident>,
    pub body: Ty,
    /// Whether the declaration carries `@open` (D27), so its record
    /// validator admits keys beyond the declared fields. A consumer reads it
    /// where that matters to the relation: an `@open` record where a
    /// `Record<string, V>` map is declared holds values no validator checked.
    pub open: bool,
    /// Whether the declaration carries a `where` refinement (D39). Its `body`
    /// is the base type the refinement narrows, so without this a refined
    /// `pub type Slug = string where ...` reads as `pub type Id = string`
    /// across a file edge. A `Record`'s key compares a refined type as its
    /// own key domain (G373), and that has to hold through every import
    /// spelling.
    pub refined: bool,
}

/// The lowered form of an `interface` declaration as seen from *another*
/// module (G541): its name, its generic parameter names, and its member set
/// lowered on the source side, each member rendered as a `RecordField` the
/// way a local interface's is (`Lowerer::interface_members`). A sibling type a
/// member names is itself a `Ty::Imported`, and a member naming one of the
/// interface's own parameters carries the `ParamOwner::ImportedTypeDecl`
/// owner, so an application substitutes its arguments across the module edge
/// exactly as it does inside the declaring module (G461).
///
/// The interface keeps its identity by name: a value's type stays the
/// `Ty::Imported` the consumer wrote, and this member set is read only where a
/// pairing or a member read asks for it (D34 is structural everywhere).
///
/// Produced by `ExportLowerer::lower_exported_interface` and handed across
/// through `DeclTyResolver::imported_interface`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedInterfaceDecl {
    pub name: Ident,
    pub generics: Vec<Ident>,
    pub members: Vec<RecordField>,
}

/// Which declaration a union's variant set came from: the module it is
/// declared in, the name it is declared under, and whether there is a
/// declaration at all.
///
/// The answer `required_variants` gives, and the type end of a match-coverage
/// edge. A display name alone cannot be that end: the dogfood corpus holds
/// eleven unrelated declarations named `Command`, so an edge keyed by
/// `"Command"` names all eleven. The name diagnostics print is still here, as
/// `display`, and it is the same string it always was.
///
/// Three cases rather than one pair, because the four producers behind them
/// differ in a way a consumer has to see. A local union's module comes from
/// the file being checked; an imported union's comes from the type itself, and
/// collapsing the two would answer a consumer's own module for a declaration
/// in someone else's. A builtin has no project declaration anywhere, so there
/// is nothing to address.
///
/// No `DeclKey` and no `ModuleId` appear here. A `ModuleId` is issued by the
/// project-level interner in `glyph-db`; one minted anywhere else is an
/// in-range id for some *other* module, so it names the wrong module rather
/// than answering nothing. This crate hands out strings and the key is minted
/// at that boundary.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum UnionRef {
    /// A union declared in the file being checked, under the module key that
    /// file is known by. The key is empty for a file that declares no `module`
    /// line, which is the honest answer for it: the declaration has a name and
    /// no address.
    Local { module: String, name: String },
    /// A union declared in another project module, under that module's key
    /// (the slash-joined spelling every cross-module query is looked up by).
    Imported { module: String, name: String },
    /// A prelude or stdlib union: `Result`, `Option`, `fs.ErrorKind`. Keyed by
    /// the stdlib module that declares it (G231), which is the module the
    /// emitter already writes the import from and the resolver already
    /// registers the export under.
    Builtin {
        /// The stdlib module that declares it: `std/result`, `std/option`,
        /// `std/fs`.
        module: String,
        /// The name inside that module: `Result`, `Option`, `ErrorKind`. With
        /// `module` this is the identity, `std/fs::ErrorKind`.
        declared: String,
        /// The spelling a program writes and a diagnostic prints: `Result` for
        /// a name the prelude re-exports, `fs.ErrorKind` through a namespace
        /// import. Not the identity; the bare name is ambiguous, since a
        /// project may declare its own `Result` (G213).
        name: String,
    },
}

impl UnionRef {
    /// The name a diagnostic prints. E0200's `type_name` and E0220's `union`
    /// render this and nothing else, so it is exactly the string the variant-set
    /// resolution used to return on its own.
    pub fn display(&self) -> &str {
        match self {
            UnionRef::Local { name, .. }
            | UnionRef::Imported { name, .. }
            | UnionRef::Builtin { name, .. } => name,
        }
    }

    /// The union the compiler carries, as a reference to it.
    pub fn builtin(union: &BuiltinUnion) -> Self {
        UnionRef::Builtin {
            module: union.module.to_string(),
            declared: union.name.to_string(),
            name: union.display.to_string(),
        }
    }
}

/// A tagged union the compiler carries rather than a project declares, as a
/// declaration: the stdlib module that declares it, its generic parameters,
/// and its variants with the payload each one takes.
///
/// One table behind three answers that were written out separately before
/// G231: the variant list exhaustiveness counts against, the identity a
/// diagnostic reports (`std/result::Result`), and the shape `glyph_symbol`
/// describes. A second copy of any of them is a place where what the compiler
/// checks and what it tells an agent can disagree.
#[derive(Debug, Clone, PartialEq)]
pub struct BuiltinUnion {
    /// The stdlib module that declares it. `import std/result { Result }`
    /// resolves to this module today, and the emitter writes its import for a
    /// program that never wrote one.
    pub module: &'static str,
    /// The name inside that module.
    pub name: &'static str,
    /// The spelling a program writes: the bare name for one the prelude
    /// re-exports, `ns.Name` for one reached through a namespace import.
    pub display: &'static str,
    /// The generic parameters the declaration takes, in order.
    pub generics: &'static [&'static str],
    /// The variants, in declaration order, so every answer built from this is
    /// reproducible.
    pub variants: Vec<BuiltinVariant>,
}

/// One variant of a [`BuiltinUnion`], with the payload it carries.
#[derive(Debug, Clone, PartialEq)]
pub struct BuiltinVariant {
    pub name: &'static str,
    /// The payload as the compiler types it, or `None` for a variant that
    /// carries nothing. A `Ty` rather than a rendered string, so what an
    /// answer prints is the compiler's own rendering.
    pub payload: Option<Ty>,
}

/// An open generic parameter of a builtin declaration, for the payload of a
/// variant that carries one.
fn builtin_param(module: &'static str, union: &'static str, name: &'static str) -> Ty {
    Ty::Param {
        name: Ident::from(name),
        owner: ParamOwner::std_type(module, union),
    }
}

/// `std/result::Result`, `std/option::Option` and `std/fs::ErrorKind`: every
/// tagged union the compiler carries a variant table for.
///
/// `Nullable` is not here. D45 makes it a null-tolerant spelling of `T`, not a
/// tagged union, so it has no variants to count and no `match` is ever filed
/// over it.
pub fn builtin_unions() -> Vec<BuiltinUnion> {
    vec![
        BuiltinUnion {
            module: "std/result",
            name: "Result",
            display: "Result",
            generics: &["T", "E"],
            variants: vec![
                BuiltinVariant {
                    name: "Ok",
                    payload: Some(builtin_param("std/result", "Result", "T")),
                },
                BuiltinVariant {
                    name: "Err",
                    payload: Some(builtin_param("std/result", "Result", "E")),
                },
            ],
        },
        BuiltinUnion {
            module: "std/option",
            name: "Option",
            display: "Option",
            generics: &["T"],
            variants: vec![
                BuiltinVariant {
                    name: "Some",
                    payload: Some(builtin_param("std/option", "Option", "T")),
                },
                BuiltinVariant {
                    name: "None",
                    payload: None,
                },
            ],
        },
        BuiltinUnion {
            module: "std/fs",
            name: "ErrorKind",
            display: "fs.ErrorKind",
            generics: &[],
            variants: vec![
                BuiltinVariant {
                    name: "NotFound",
                    payload: None,
                },
                BuiltinVariant {
                    name: "IsADirectory",
                    payload: None,
                },
                BuiltinVariant {
                    name: "NotADirectory",
                    payload: None,
                },
                BuiltinVariant {
                    name: "PermissionDenied",
                    payload: None,
                },
                BuiltinVariant {
                    name: "AlreadyExists",
                    payload: None,
                },
                // The raw errno, which is what makes `Other({ code })` bind
                // `code` as a `string`. Kept identical to the payload the
                // checker binds in `stdlib_variant_payload`.
                BuiltinVariant {
                    name: "Other",
                    payload: Some(Ty::Record {
                        fields: vec![RecordField {
                            name: Ident::from("code"),
                            ty: Ty::Prim(Primitive::String),
                            optional: false,
                        }],
                    }),
                },
            ],
        },
        // Why `path.within` refused a name (G949). A type of its own rather
        // than new `fs.ErrorKind` variants: programs match that one
        // exhaustively, and a variant added there would break them. `Other`
        // carries the raw errno of a failure while resolving, as fs's does.
        BuiltinUnion {
            module: "std/path",
            name: "PathErrorKind",
            display: "path.PathErrorKind",
            generics: &[],
            variants: vec![
                BuiltinVariant {
                    name: "Absolute",
                    payload: None,
                },
                BuiltinVariant {
                    name: "Escapes",
                    payload: None,
                },
                BuiltinVariant {
                    name: "LinkOutside",
                    payload: None,
                },
                BuiltinVariant {
                    name: "Other",
                    payload: Some(Ty::Record {
                        fields: vec![RecordField {
                            name: Ident::from("code"),
                            ty: Ty::Prim(Primitive::String),
                            optional: false,
                        }],
                    }),
                },
            ],
        },
    ]
}

/// The builtin union declared as `module::name`, or `None` when the compiler
/// carries no union under that identity.
pub fn builtin_union(module: &str, name: &str) -> Option<BuiltinUnion> {
    builtin_unions()
        .into_iter()
        .find(|u| u.module == module && u.name == name)
}

/// The builtin union that declares `variant` in `module`, for a name like
/// `std/result::Ok` that addresses a constructor rather than the type.
pub fn builtin_union_of_variant(module: &str, variant: &str) -> Option<BuiltinUnion> {
    builtin_unions()
        .into_iter()
        .find(|u| u.module == module && u.variants.iter().any(|v| v.name == variant))
}

/// Every string-literal union (D30) the standard library exports, as
/// `(module, name, literals)`, with the literals in the order the runtime
/// declares them.
///
/// The standard library is hand-written TypeScript, so no project module
/// declares these and `imported_type_decl` has nothing to answer for them.
/// Without this table a `match` over `http.RedirectPolicy` was E0232 (the
/// declaration is out of sight), and the only way to compile it was an
/// `else`, which switches the check off for a union of three values (G294).
///
/// `stdlib_string_literal_unions_match_the_runtime` in
/// `glyph-cli/tests/bootstrap.rs` reads `runtime/std/*.ts` and fails when the
/// two disagree, so a literal added to the runtime cannot silently make a
/// checked match lie about being exhaustive.
pub const BUILTIN_STRING_LITERAL_UNIONS: &[(&str, &str, &[&str])] = &[
    (
        "std/fetch",
        "HttpErrorKind",
        &["timeout", "network", "status", "argument", "body_limit"],
    ),
    ("std/fetch", "RedirectPolicy", &["follow", "manual", "error"]),
    ("std/log", "Level", &["debug", "info", "warn", "error"]),
    (
        "std/net",
        "ServerErrorKind",
        &["in_use", "denied", "unavailable", "other"],
    ),
];

/// The client types `std/http` names as second names (D46) for `std/fetch`'s
/// declarations (D96). The client moved to `std/fetch` so a page can bundle it,
/// and `std/http` kept every name it had, so `http.Response` and
/// `fetch.Response` are one type: a value passes between the two modules with
/// no conversion, and `match e.kind` is held to the same union under either.
pub const FETCH_CLIENT_TYPES: &[&str] =
    &["Fetch", "HttpError", "HttpErrorKind", "RedirectPolicy", "Response"];

/// The client functions `std/http` keeps, each a call to `std/fetch`'s (D96).
/// Their signatures are `std/fetch`'s rows.
pub const FETCH_CLIENT_FUNCTIONS: &[&str] = &[
    "del", "fetch_of", "get", "head", "patch", "post", "put", "send", "to_text",
];

/// The module that declares the stdlib type `name` reached through `module`.
/// Every name answers its own module except `std/http`'s client types, which
/// answer `std/fetch` (D96). Takes either spelling of a module, the short one a
/// stdlib `Ty::Named` path carries (`"http"`) and the keyed one a
/// `Ty::Imported` carries (`"std/http"`), and answers in the same spelling, so
/// the one identity is reached however a site spelled the import.
pub fn stdlib_declaring_module<'a>(module: &'a str, name: &str) -> &'a str {
    if FETCH_CLIENT_TYPES.contains(&name) {
        match module {
            "http" => return "fetch",
            "std/http" => return "std/fetch",
            _ => {}
        }
    }
    module
}

/// The stdlib module whose signature row answers for `field` exported by
/// `module_key`: `std/fetch` for a client function `std/http` keeps (D96),
/// and the module itself for everything else.
pub fn stdlib_function_module<'a>(module_key: &'a str, field: &str) -> &'a str {
    if module_key == "std/http" && FETCH_CLIENT_FUNCTIONS.contains(&field) {
        return "std/fetch";
    }
    module_key
}

/// The declaration of a standard-library string-literal union, in the shape a
/// project module's declaration is read in, so every consumer of an imported
/// D30 union treats the two alike. `None` for anything the table does not list.
pub fn builtin_string_literal_union_decl(module: &str, name: &str) -> Option<ImportedTypeDecl> {
    let module = stdlib_declaring_module(module, name);
    let (_, decl_name, values) = BUILTIN_STRING_LITERAL_UNIONS
        .iter()
        .find(|(m, n, _)| *m == module && *n == name)?;
    Some(ImportedTypeDecl {
        name: Ident::from(*decl_name),
        generics: Vec::new(),
        body: Ty::StringLiteralUnion(values.iter().map(|v| v.to_string()).collect()),
        open: false,
        refined: false,
    })
}

/// Stable handle for a named type or value. Mirrors `glyph_resolver::SymbolId`
/// but kept here as an opaque newtype so the typechecker doesn't depend on the
/// resolver's storage choices. The two are converted at the boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SymbolRef(pub u32);

impl From<glyph_resolver::SymbolId> for SymbolRef {
    fn from(id: glyph_resolver::SymbolId) -> Self {
        SymbolRef(id.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Primitive {
    String,
    Number,
    /// `int` (D31, record 254): a `number` the program declares whole. It is
    /// a type of its own so it keeps its name and its key domain, and it is
    /// assignable to and from `number` in every value position; the two
    /// differ only as a `Record` key (D30). Its integer-ness is checked at
    /// the boundary by its descriptor, not proved here.
    Int,
    /// `bigint` (D38): an exact integer of any size, and its own type. It is
    /// not a `number` and a `number` is not one, in either direction, as in
    /// TypeScript; `int` (D31) is a `number`, so it is not a `bigint` either.
    BigInt,
    Bool,
    Void,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordField {
    pub name: Ident,
    pub ty: Ty,
    pub optional: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FnParam {
    pub name: Option<Ident>,
    /// D25: this parameter takes ownership of its argument (a move). Drives
    /// the single-consumption analysis: passing an `owned`-bound handle into
    /// an `owned` parameter is the consume.
    pub owned: bool,
    pub ty: Ty,
    /// May be omitted at the call site.
    ///
    /// Always `false` for a Glyph `fn`: the language has no optional parameter.
    /// It exists for the standard library, where several functions take a
    /// trailing argument that TypeScript declares optional (`array.slice`,
    /// `string.index_of`, `json.stringify`, …). Before this, modeling them at
    /// all reported a false arity error on every call that omitted the last
    /// argument, so they were left unmodeled, and a value out of one of them
    /// was `Unknown`: a `match` over `string.index_of` skipped D9 exhaustiveness
    /// and threw at run time on a build that reported no errors (G39).
    pub optional: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnionVariant {
    pub name: Ident,
    pub payload: Option<Ty>,
}

/// Which declaration introduced a `Ty::Param`. The same parameter name can
/// appear in many declarations (`fn wrap<T>` and `fn f<T>` each have a `T`),
/// and two parameters are the same parameter only when both the owner and the
/// name agree.
///
/// The owner is filled when a signature or annotation is lowered (G314, step
/// 1), from the resolver's binding of the name: the `fn`, `component`, `type`
/// or `interface` whose `<...>` list declares it. A declaration of this
/// module is named by its `SymbolRef`. A declaration another module or the
/// stdlib owns is named by `(module, name)`, as `Ty::Imported` names a type,
/// because a `SymbolRef` indexes one module's table and would name an
/// unrelated declaration in a consumer's.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ParamOwner {
    /// Generic parameter on a `fn` or `component` declaration of this module.
    Callable(SymbolRef),
    /// Generic parameter on a `type` or `interface` declaration of this
    /// module.
    TypeDecl(SymbolRef),
    /// Generic parameter on a function of another module: a project sibling
    /// (`"lib"`, `"wrap"`) or a stdlib row (`"std/set"`, `"create"`).
    ImportedCallable { module: ModuleKey, name: Ident },
    /// Generic parameter on a type of another module, a stdlib type's member
    /// table (`"std/set"`, `"Set"`) and the builtin unions included.
    ImportedTypeDecl { module: ModuleKey, name: Ident },
    /// No owner is known. Only a type built by hand in a test, or a parameter
    /// whose binding the resolver did not attribute to a declaration, carries
    /// it; such a parameter keeps the treatment every parameter had before
    /// owners were filled.
    Unresolved,
}

impl ParamOwner {
    /// The owner of a type parameter of the stdlib function `module.name`.
    pub fn std_callable(module: &str, name: &str) -> Self {
        ParamOwner::ImportedCallable {
            module: ModuleKey::from(module),
            name: Ident::from(name),
        }
    }

    /// The owner of a type parameter of the stdlib type `module.name`.
    pub fn std_type(module: &str, name: &str) -> Self {
        Self::imported_type(module, name)
    }

    /// The owner of a type parameter of the type `name` that the module
    /// `module` declares, as a consumer names it: a sibling's or a stdlib
    /// type, keyed the way `Ty::Imported` is.
    pub fn imported_type(module: &str, name: &str) -> Self {
        ParamOwner::ImportedTypeDecl {
            module: ModuleKey::from(module),
            name: Ident::from(name),
        }
    }

    /// Whether this owner is a function of any module, so a parameter it owns
    /// is bound by a call and, left unbound there, is undecided at the call
    /// site.
    pub fn is_callable(&self) -> bool {
        matches!(
            self,
            ParamOwner::Callable(_) | ParamOwner::ImportedCallable { .. }
        )
    }
}

impl Ty {
    /// Return a fresh `Ty::Unknown`. The compiler-wide default whenever no
    /// type information is available.
    pub fn unknown() -> Ty {
        Ty::Unknown
    }

    /// Returns true if this type is `Unknown` — the compiler placeholder, not
    /// the user-visible `unknown` keyword.
    pub fn is_unknown(&self) -> bool {
        matches!(self, Ty::Unknown)
    }
}

impl Primitive {
    /// Whether this is `number` or `int`: the two are one type to `tsc`, and
    /// to every rule here that is not about an `int`'s identity (D31).
    pub fn is_numeric(self) -> bool {
        matches!(self, Primitive::Number | Primitive::Int)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Primitive::String => "string",
            Primitive::Number => "number",
            Primitive::Int => "int",
            Primitive::BigInt => "bigint",
            Primitive::Bool => "bool",
            Primitive::Void => "void",
        }
    }
}

/// The path the checker gives the prelude `Issue` in every module (G644, D95):
/// `schema.Issue`, the address `std/schema` exports it under. A module may
/// declare its own `Issue`, and two `Ty::Named` are compared by path, so the
/// bare spelling would make the author's type and the prelude's one type in
/// that module. The qualified one is the same in every module, so a value
/// crossing a module edge keeps its identity.
pub fn prelude_issue_path() -> Vec<Ident> {
    vec![Ident::from("schema"), Ident::from("Issue")]
}

/// Whether a `Ty::Named` is the prelude `Issue`. Stdlib types the checker
/// models also have two-segment paths, but carry `u32::MAX` as their symbol.
pub(crate) fn is_prelude_issue(symbol: SymbolRef, path: &[Ident]) -> bool {
    symbol.0 != u32::MAX
        && path.len() == 2
        && path[0].as_ref() == "schema"
        && path[1].as_ref() == "Issue"
}

thread_local! {
    /// Whether the module whose types are being rendered binds a name `Issue`
    /// of its own. Set only through [`IssueSpelling`].
    static ISSUE_QUALIFIED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// How the prelude `Issue` is printed while this guard lives (G644, D95).
///
/// The type's identity is the same in every module, but its name is not: in a
/// module that declares or imports an `Issue` of its own, a bare `Issue` in a
/// diagnostic or a hover would name the author's type, so the prelude one
/// prints as `schema.Issue`, which is also how the source there writes it.
/// Everywhere else it prints `Issue`, as it always has.
///
/// This is display context, like rustc's trimmed-path printing, and the one
/// thing it may change is the text of a rendered type: no relation reads it.
/// The checker installs it for the module it checks, and the language server
/// for the module it answers a hover or a query about. A guard restores the
/// previous setting when it drops, so a nested module keeps its own.
pub struct IssueSpelling {
    prev: bool,
}

impl IssueSpelling {
    /// Print the prelude `Issue` qualified when `qualified` holds.
    pub fn enter(qualified: bool) -> Self {
        let prev = ISSUE_QUALIFIED.with(|c| c.replace(qualified));
        IssueSpelling { prev }
    }

    /// The spelling `resolved`'s module needs.
    pub fn for_module(resolved: &glyph_resolver::ResolvedModule) -> Self {
        Self::for_symbols(&resolved.symbols)
    }

    /// The spelling the module whose top-level `symbols` these are needs.
    pub fn for_symbols(symbols: &glyph_resolver::ModuleSymbols) -> Self {
        Self::enter(binds_own_issue(symbols))
    }
}

impl Drop for IssueSpelling {
    fn drop(&mut self) {
        let prev = self.prev;
        ISSUE_QUALIFIED.with(|c| c.set(prev));
    }
}

/// Whether a module's top-level scope binds `Issue` to something other than
/// the prelude type: a declaration of its own, or an import of another
/// module's. `import std/schema { Issue }` names the prelude type itself, so
/// a bare `Issue` there still means it.
pub fn binds_own_issue(symbols: &glyph_resolver::ModuleSymbols) -> bool {
    let Some(id) = symbols.lookup("Issue") else {
        return false;
    };
    let Some(sym) = symbols.table.get(id) else {
        return false;
    };
    match &sym.kind {
        glyph_resolver::SymbolKind::ImportNamed { path, original } => {
            let key: Vec<&str> = path.segments.iter().map(|s| s.as_ref()).collect();
            !(key == ["std", "schema"] && original.as_ref() == "Issue")
        }
        _ => true,
    }
}

/// The prelude `Issue` as the current [`IssueSpelling`] prints it.
pub(crate) fn prelude_issue_display() -> &'static str {
    if ISSUE_QUALIFIED.with(|c| c.get()) {
        "schema.Issue"
    } else {
        "Issue"
    }
}

/// A short, human-readable rendering of a type for diagnostics
/// (`TypeMismatch`, `OwnedRequiresResourceType`). Primitives and named types
/// render precisely; composite types fall back to a category word, and
/// anything else renders as `?`. The shared renderer for the whole crate.
pub(crate) fn ty_display(ty: &Ty) -> String {
    display_in(ty, &[])
}

/// `ty_display`, except that a structural record, at any depth, is written
/// by its fields: `Option<{ a: int }>`, never `Option<record>` (G832, D4). A
/// refusal prints both of its sides this way, so the reader sees the shape
/// the relation compared.
pub(crate) fn ty_display_fields(ty: &Ty) -> String {
    display_with(ty, &[], true)
}

/// `ty_display` inside the signature of a generic function, whose own type
/// parameters (`named`) print by name: `fn<T>(T) -> T`. Every other type
/// parameter prints as `?`, as it does everywhere.
fn display_in(ty: &Ty, named: &[Ident]) -> String {
    display_with(ty, named, false)
}

/// The shared renderer: `fields` writes a structural record by its fields.
fn display_with(ty: &Ty, named: &[Ident], fields: bool) -> String {
    let ty_display = |t: &Ty| display_with(t, named, fields);
    let display_in = |t: &Ty, named: &[Ident]| display_with(t, named, fields);
    match ty {
        Ty::Record { fields: fs } if fields => {
            if fs.is_empty() {
                return "{}".to_string();
            }
            let rendered = fs
                .iter()
                .map(|f| format!("{}{}: {}", f.name, if f.optional { "?" } else { "" }, ty_display(&f.ty)))
                .collect::<Vec<_>>()
                .join(", ");
            format!("{{ {rendered} }}")
        }
        Ty::Param { name, .. } if named.contains(name) => name.to_string(),
        Ty::Prim(p) => p.as_str().to_string(),
        Ty::UnknownTop => "unknown".to_string(),
        Ty::Never => "never".to_string(),
        Ty::Named { symbol, path } if is_prelude_issue(*symbol, path) => {
            prelude_issue_display().to_string()
        }
        Ty::Named { path, .. } if !path.is_empty() => {
            path.iter().map(|s| s.as_ref()).collect::<Vec<_>>().join(".")
        }
        Ty::Record { .. } => "record".to_string(),
        // The signature, as the type is written (G434): "expected
        // `function`, found `function`" named neither side, and a refusal
        // between two function types is about which parameter or which
        // return differs. The `async` half is spelled too (D40). Parameter
        // names are left out, since they take no part in the comparison.
        Ty::Fn {
            params,
            return_ty,
            is_async,
            type_params,
        } => {
            let own = type_params.as_deref().unwrap_or(&[]);
            let mut inner: Vec<Ident> = named.to_vec();
            inner.extend(own.iter().cloned());
            let generics = if own.is_empty() {
                String::new()
            } else {
                format!("<{}>", own.iter().map(|n| n.as_ref()).collect::<Vec<_>>().join(", "))
            };
            let params = params
                .iter()
                .map(|p| display_in(&p.ty, &inner))
                .collect::<Vec<_>>()
                .join(", ");
            let prefix = if *is_async { "async " } else { "" };
            format!("{prefix}fn{generics}({params}) -> {}", display_in(return_ty, &inner))
        }
        Ty::Union { .. } => "union".to_string(),
        // The literal set, not a category word. A union spelled inline has no
        // name to print, and a written literal is the set holding just
        // itself, which is what puts `found `"nope"`` on the diagnostic in
        // place of `found `string``. A union declared in another module is a
        // `Ty::Imported` and prints its name (G233); nothing reaches here
        // that has a name to print.
        Ty::StringLiteralUnion(values) => values
            .iter()
            .map(|v| format!("{v:?}"))
            .collect::<Vec<_>>()
            .join(" | "),
        // A join names its named members (G648): `Mode | "c"`, never the
        // flattened `"a" | "b" | "c"`, so a diagnostic names the type the
        // program wrote.
        Ty::LiteralJoin(members) => members.iter().map(ty_display).collect::<Vec<_>>().join(" | "),
        // The bare name, not `catalog.Sheet`: it is identical under all three
        // import spellings and identical to what the same declaration renders
        // as when it lives in the consuming file, so a type's diagnostics do
        // not change when it moves files.
        Ty::Imported { name, .. } => name.to_string(),
        // With the arguments: `Option<int>` and `Option<string>` are two
        // types, and G216 made the pairing between an application and a
        // primitive a diagnostic, where "expected `number`, found `Nullable`"
        // would name the container and drop the thing the reader has to check.
        // An application with no arguments renders as its base alone.
        Ty::App { args, .. } if crate::react_model::hook_result_items(ty).is_some() => {
            format!("[{}]", args.iter().map(ty_display).collect::<Vec<_>>().join(", "))
        }
        Ty::App { base, args } if !args.is_empty() => {
            let rendered = args.iter().map(ty_display).collect::<Vec<_>>().join(", ");
            format!("{}<{}>", ty_display(base.as_ref()), rendered)
        }
        Ty::App { base, .. } => ty_display(base.as_ref()),
        // Spelled with the type it resolves to, since the reader's question
        // is what `await` would hand back. E0238 is the diagnostic that names
        // a pending value; this rendering is for any other message that
        // quotes one.
        Ty::Pending(inner) => format!("pending {}", ty_display(inner.as_ref())),
        _ => "?".to_string(),
    }
}

/// The type an `E0210` names: `ty_display`, except that a structural record
/// prints its fields. A variant's record payload and an inline `{ a: string }`
/// annotation have no name, and "type `record` has no field `totl`" named
/// nothing a reader could check the typo against; the field list is the thing
/// they are looking for.
pub(crate) fn field_owner_display(ty: &Ty) -> String {
    let Ty::Record { fields } = ty else {
        return ty_display(ty);
    };
    if fields.is_empty() {
        return "{}".to_string();
    }
    let rendered = fields
        .iter()
        .map(|f| {
            let q = if f.optional { "?" } else { "" };
            format!("{}{q}: {}", f.name, ty_display(&f.ty))
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!("{{ {rendered} }}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_constructor() {
        let t = Ty::unknown();
        assert!(t.is_unknown());
    }

    #[test]
    fn primitive_names_match_spec() {
        assert_eq!(Primitive::String.as_str(), "string");
        assert_eq!(Primitive::Number.as_str(), "number");
        assert_eq!(Primitive::BigInt.as_str(), "bigint");
        assert_eq!(Primitive::Bool.as_str(), "bool");
        assert_eq!(Primitive::Void.as_str(), "void");
    }

    #[test]
    fn app_holds_args() {
        let result_app = Ty::App {
            base: Arc::new(Ty::Named {
                symbol: SymbolRef(0),
                path: vec!["Result".into()],
            }),
            args: vec![Ty::Prim(Primitive::String), Ty::Unknown],
        };
        match result_app {
            Ty::App { args, .. } => assert_eq!(args.len(), 2),
            _ => panic!(),
        }
    }
}
