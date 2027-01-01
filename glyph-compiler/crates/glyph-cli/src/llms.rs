//! `glyph llms`: the agent guide, and the same knowledge as data.
//!
//! `glyph llms` prints the core guide, and `--topic`, `--list-topics` and
//! `--full` print the full reference, `AGENTS.md`, or one topic of it; the cut
//! and the rendering are `glyph_lsp::guide`, because the MCP server serves the
//! same topics as resources. Both documents are prose written by hand. Every
//! line of them is a claim about the compiler that nothing compares against the
//! compiler, and the claims drifted: the document said the MCP server exposed
//! five tools while the server served seven, for two releases (G222).
//!
//! `glyph llms --json` is the other direction. Every section of it is read out
//! of a table the compiler already keeps and nothing in it is written by hand:
//!
//! - `diagnostics` is the code catalogue in `explain.rs`, with the `--explain`
//!   prose and the counter-example the corpus pairs with the code, compiled at
//!   the moment the answer is built.
//! - `prelude` is `glyph_resolver::build_prelude`, the table the resolver
//!   itself looks names up in.
//! - `stdlib` is the `StdlibStubs` export list crossed with the checker's own
//!   signature tables, rendered by the checker's own `display_ty`.
//! - `decisions` is the D-decision index, parsed out of `docs/language/spec.md`.
//! - `tools` is `tool_specs()`, the same object the MCP server serves, plus the
//!   `glyph query` verb that asks each tool from the command line.
//!
//! Where a fact is not modeled, the answer says so in a `*_absent` field beside
//! an explicit `null`, which is the rule the structured diagnostic follows: an
//! agent reads absence one way everywhere, and a stdlib function the checker
//! has no signature for is never described by a sentence somebody wrote.

use std::collections::BTreeMap;

use serde::Serialize;

use glyph_resolver::{build_prelude, is_stdlib_type_only, PreludeKind, StdlibStubs, SymbolKind};
use glyph_typechecker::{display_ty, Ty};

use crate::explain::{self, CodeEntry, CODES};

/// The spec, embedded so `glyph llms --json` answers with no repo checkout, the
/// way the bootstrap itself is embedded.
const SPEC: &str = include_str!("../../../../docs/language/spec.md");

// ============================================================================
// The document
// ============================================================================

/// Everything `glyph llms --json` answers, in one object.
#[derive(Debug, Serialize)]
pub struct Knowledge {
    /// The compiler that answered. Every section below is that compiler's own
    /// table, so the version is what says which compiler they are tables of.
    pub version: &'static str,
    pub diagnostics: Diagnostics,
    pub keywords: Keywords,
    pub prelude: Prelude,
    pub stdlib: Stdlib,
    pub decisions: Decisions,
    pub tools: Tools,
}

/// Build the whole document. The counter-examples are compiled while this runs,
/// which is most of its cost and the reason it is not free: a recorded
/// diagnostic is a claim about a compiler that has moved, and this is the
/// compiler in your hand answering about a program in your hand.
pub fn knowledge() -> Knowledge {
    Knowledge {
        version: env!("CARGO_PKG_VERSION"),
        diagnostics: diagnostics(),
        keywords: keywords(),
        prelude: prelude(),
        stdlib: stdlib(),
        decisions: decisions(),
        tools: tools(),
    }
}

// ============================================================================
// keywords
// ============================================================================

/// The reserved words, from the lexer's own table (G286). `AGENTS.md` prints
/// the same list under "Reserved words", written from this answer by
/// `scripts/check_llms_sync.py`, so the bootstrap cannot name a set the lexer
/// does not reserve.
#[derive(Debug, Serialize)]
pub struct Keywords {
    pub source: &'static str,
    pub count: usize,
    /// What a reserved word may and may not be, in one sentence.
    pub rule: &'static str,
    pub words: Vec<&'static str>,
}

fn keywords() -> Keywords {
    let words: Vec<&'static str> = glyph_lexer::keywords().collect();
    Keywords {
        source: "the lexer's `KEYWORDS` table",
        count: words.len(),
        rule: "A reserved word cannot name a binding, parameter, function, type, generic, loop variable or pattern binding, and cannot be an imported item. It can be a record field name or an object-literal key, and after `.` it is a name like any other: a field is read as `e.type`, and a module's export as `pkg.type` in a value or a type, which is also how to reach an export whose name is a reserved word (`import pkg`, then `pkg.type`).",
        words,
    }
}

// ============================================================================
// diagnostics
// ============================================================================

#[derive(Debug, Serialize)]
pub struct Diagnostics {
    /// Where these came from, so an answer read on its own says what produced
    /// it rather than leaving the reader to guess it was typed.
    pub source: &'static str,
    pub count: usize,
    pub codes: Vec<CodeDoc>,
}

/// One diagnostic code, everything the compiler holds about it.
#[derive(Debug, Serialize)]
pub struct CodeDoc {
    pub code: &'static str,
    /// The phase that raises it: `parser`, `resolver`, `typechecker`, `emitter`.
    pub phase: &'static str,
    /// The catalogue sentence. `docs/error-codes.md` and `AGENTS.md` are
    /// written from this string, so the three cannot disagree.
    pub meaning: &'static str,
    /// The one-line repair, from the same table.
    pub fix: &'static str,
    /// The first line of the `--explain` prose, without the code.
    pub title: String,
    /// The whole `--explain` text, the bytes the terminal prints.
    pub explanation: String,
    /// The help line, read off the diagnostic the counter-example draws.
    pub help: Option<String>,
    pub help_absent: Option<String>,
    pub note: Option<String>,
    pub note_absent: Option<String>,
    /// The catalogue section for this code.
    pub docs: String,
    /// A wrong program from `tests/negative/` that draws the code, with the
    /// diagnostic this compiler draws from it, compiled when this was built.
    pub counter_example: Option<explain::CounterExample>,
    pub counter_example_absent: Option<String>,
}

fn diagnostics() -> Diagnostics {
    let codes: Vec<CodeDoc> = CODES.iter().map(code_doc).collect();
    Diagnostics {
        source: "the code catalogue in `glyph-cli`, with each counter-example compiled here",
        count: codes.len(),
        codes,
    }
}

fn code_doc(entry: &'static CodeEntry) -> CodeDoc {
    // Every code in the table is documented: the catalogue test fails the build
    // otherwise, so the fallbacks below describe a state the suite forbids
    // rather than one a reader will meet.
    let answer = explain::explain_json(entry.code);
    match answer {
        Some(a) => CodeDoc {
            code: entry.code,
            phase: entry.phase,
            meaning: entry.meaning,
            fix: entry.fix,
            title: a.title,
            explanation: a.explanation,
            help: a.help,
            help_absent: a.help_absent,
            note: a.note,
            note_absent: a.note_absent,
            docs: a.docs,
            counter_example: a.counter_example,
            counter_example_absent: a.counter_example_absent,
        },
        None => CodeDoc {
            code: entry.code,
            phase: entry.phase,
            meaning: entry.meaning,
            fix: entry.fix,
            title: String::new(),
            explanation: String::new(),
            help: None,
            help_absent: Some(format!("`glyph --explain {}` has no text", entry.code)),
            note: None,
            note_absent: Some(format!("`glyph --explain {}` has no text", entry.code)),
            docs: String::new(),
            counter_example: None,
            counter_example_absent: Some(format!(
                "`glyph --explain {}` has no text, so there is nothing to read a counter-example from",
                entry.code
            )),
        },
    }
}

// ============================================================================
// prelude
// ============================================================================

#[derive(Debug, Serialize)]
pub struct Prelude {
    pub source: &'static str,
    pub count: usize,
    pub names: Vec<PreludeName>,
}

/// One name the resolver puts in scope in every module with no import.
#[derive(Debug, Serialize)]
pub struct PreludeName {
    pub name: String,
    /// `type`, `value`, `namespace` or `type-operator`. What the name can be
    /// written as, which is the question an agent holding it has.
    pub role: &'static str,
    /// The resolver's own kind for it, the discriminant `PreludeKind` carries.
    pub kind: &'static str,
    /// The signature, where the checker models one. It models none for a
    /// prelude name: a prelude type is a shape the lowerer builds at each use
    /// site and a prelude constructor is typed against the type it constructs,
    /// so neither has a signature to print.
    pub signature: Option<String>,
    pub signature_absent: Option<&'static str>,
}

const PRELUDE_SIGNATURE_ABSENT: &str =
    "the prelude is a name table the resolver looks names up in, not a module with signatures: a \
     prelude type is lowered at each use site and a constructor is typed against the type it \
     constructs, so there is no one signature to read";

fn prelude() -> Prelude {
    let built = build_prelude();
    // `by_name` is a hash map, so the declaration order the table was interned
    // in is recovered from the symbol ids rather than from iteration order: two
    // runs must answer the same list in the same order.
    let mut ids: Vec<_> = built.by_name.values().copied().collect();
    ids.sort_by_key(|id| id.0);
    let names: Vec<PreludeName> = ids
        .into_iter()
        .filter_map(|id| {
            let sym = built.table.get(id)?;
            let SymbolKind::Prelude { kind } = sym.kind else {
                return None;
            };
            let (role, wire) = prelude_role(kind);
            Some(PreludeName {
                name: sym.name.to_string(),
                role,
                kind: wire,
                signature: None,
                signature_absent: Some(PRELUDE_SIGNATURE_ABSENT),
            })
        })
        .collect();
    Prelude {
        source: "`glyph_resolver::build_prelude`, the table the resolver resolves against",
        count: names.len(),
        names,
    }
}

/// `(role, wire name)` for a prelude kind.
///
/// A match rather than a derived `Debug` string: a name added to the prelude
/// fails this build until somebody says which of the four roles it has, which
/// is the question the answer exists to settle.
fn prelude_role(kind: PreludeKind) -> (&'static str, &'static str) {
    match kind {
        PreludeKind::String => ("type", "string"),
        PreludeKind::Number => ("type", "number"),
        PreludeKind::Int => ("type", "int"),
        PreludeKind::BigInt => ("type", "bigint"),
        PreludeKind::Bool => ("type", "bool"),
        PreludeKind::Void => ("type", "void"),
        PreludeKind::UnknownTop => ("type", "unknown"),
        PreludeKind::Never => ("type", "never"),
        PreludeKind::Result => ("type", "Result"),
        PreludeKind::Option => ("type", "Option"),
        PreludeKind::Nullable => ("type", "Nullable"),
        PreludeKind::Array => ("type", "Array"),
        PreludeKind::Record => ("type", "Record"),
        PreludeKind::Schema => ("type", "Schema"),
        PreludeKind::Component => ("type", "Component"),
        PreludeKind::Issue => ("type", "Issue"),
        PreludeKind::InferOutput => ("type-operator", "infer_output"),
        PreludeKind::Ok => ("value", "Ok"),
        PreludeKind::Err => ("value", "Err"),
        PreludeKind::Some => ("value", "Some"),
        PreludeKind::None => ("value", "None"),
        PreludeKind::Par => ("namespace", "par"),
        PreludeKind::Print => ("value", "print"),
        PreludeKind::Assert => ("value", "assert"),
        PreludeKind::Todo => ("value", "todo"),
    }
}

// ============================================================================
// stdlib
// ============================================================================

#[derive(Debug, Serialize)]
pub struct Stdlib {
    pub source: &'static str,
    pub modules: Vec<StdlibModule>,
    /// The three counts are disjoint and sum to the export total, so a reader
    /// sees the shape of the gap without counting the list.
    ///
    /// `modeled` is a signature with a type in every position. A signature the
    /// checker renders with a `?` somewhere is `partially_modeled`: the `?` is
    /// `Ty::Unknown`, so the table models the arity and the return and compares
    /// nothing at that position, and counting it as modeled published a
    /// complete-looking signature an agent cannot read a parameter type out of.
    pub modeled: usize,
    pub partially_modeled: usize,
    pub unmodeled: usize,
}

#[derive(Debug, Serialize)]
pub struct StdlibModule {
    /// The import path: `std/array`.
    pub path: String,
    pub exports: Vec<StdlibExport>,
}

#[derive(Debug, Serialize)]
pub struct StdlibExport {
    pub name: String,
    /// `type` for a name the module exports only as a type (`fs.FsError`),
    /// `value` otherwise. From the emitter's own type-only table, which is what
    /// decides whether an import of the name carries `type`.
    pub kind: &'static str,
    /// The signature, rendered by the checker's own `display_ty` from the type
    /// its own tables hold. `None` for a function with a parameter the caller
    /// may leave out: a Glyph function type cannot spell one, so no single
    /// type is the function's, and `call_forms` lists one per arity instead
    /// (G308).
    pub signature: Option<String>,
    pub signature_absent: Option<String>,
    /// Set when the signature, or a call form, carries a `?`: which positions
    /// the table leaves `unknown`, so a reader is never handed a `?` with
    /// nothing said about it. `None` for a complete signature and for an
    /// export with none at all.
    pub signature_partial: Option<String>,
    /// For a function whose trailing parameters may be left out, one complete
    /// function type per legal number of arguments, shortest first:
    /// `string.pad_end` is `["fn(string, number) -> string", "fn(string,
    /// number, string) -> string"]`. Absent for every other export.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub call_forms: Option<Vec<String>>,
    /// The bound each bounded type parameter of the signature carries, by
    /// name: `{"N": "number"}` for `math.max`, whose signature is `fn(N, N)
    /// -> N`. A call binds `N` from its arguments, so two `int`s give an
    /// `int`, and holds it to the bound. Only the stdlib table writes a
    /// bound on a row (record 434). Absent for every other export.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub type_param_bounds: Option<BTreeMap<String, String>>,
    /// For a type whose members the checker models (`set.Set`, `sqlite.Db`,
    /// `fs.FsError`), the member table it checks a member access against, each
    /// rendered by `display_ty`. `None` for every other export. The table is
    /// what `check_stdlib_signatures.py` holds against the runtime's own type,
    /// so a member on one side only fails CI (G423).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub members: Option<StdlibMembers>,
}

#[derive(Debug, Serialize)]
pub struct StdlibMembers {
    /// The type's own parameters, in declaration order (`["T"]` for
    /// `set.Set<T>`), over which each member is written. A single capital
    /// letter in a member's signature that is not one of these is the
    /// member's own parameter, bound at each call, as in an export's
    /// signature: `random.Rng`'s `pick` is `fn(Array<T>) -> Option<T>`.
    pub type_params: Vec<String>,
    pub members: Vec<StdlibMember>,
}

#[derive(Debug, Serialize)]
pub struct StdlibMember {
    pub name: String,
    /// The member's type. A `?` in it is a position the table holds no type
    /// for, as in an export's signature. For a method with a parameter the
    /// caller may leave out it is the longest call form.
    pub signature: String,
    /// For a method whose trailing parameters may be left out, one function
    /// type per legal number of arguments, shortest first, as an export's
    /// `call_forms`: `random.Rng`'s `bool` is `["fn() -> bool", "fn(number)
    /// -> bool"]`. Absent for every other member.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub call_forms: Option<Vec<String>>,
}

/// The three coverage counts and the export total, for the test that pins
/// them. Reading them out of `stdlib()` rather than recounting keeps the pin
/// on the same numbers the published document carries.
pub fn stdlib_coverage() -> (usize, usize, usize, usize) {
    let s = stdlib();
    let total = s.modules.iter().map(|m| m.exports.len()).sum();
    (s.modeled, s.partially_modeled, s.unmodeled, total)
}

/// One export with no complete signature, as `(module path, export name)`.
pub type StdlibHole = (String, String);

/// The exports that carry no complete signature, split in two: those whose
/// signature renders a `?`, and those with no signature at all.
///
/// The split matters because the second list is not all holes. A stdlib
/// module exports types and constants as well as functions, and neither of
/// those has a signature to be missing; a caller that wants to know whether a
/// module is fully modeled compares the second list against the names it knows
/// are not functions.
pub fn stdlib_signature_holes() -> (Vec<StdlibHole>, Vec<StdlibHole>) {
    let mut partial = Vec::new();
    let mut absent = Vec::new();
    for m in stdlib().modules {
        for e in m.exports {
            match (&e.signature, &e.signature_partial, &e.call_forms) {
                (_, Some(_), _) => partial.push((m.path.clone(), e.name)),
                (None, None, None) => absent.push((m.path.clone(), e.name)),
                _ => {}
            }
        }
    }
    (partial, absent)
}

fn stdlib() -> Stdlib {
    let built = build_prelude();
    let stubs = StdlibStubs::new();
    let mut by_path: BTreeMap<String, Vec<StdlibExport>> = BTreeMap::new();
    let (mut modeled, mut partially_modeled, mut unmodeled) = (0usize, 0usize, 0usize);
    for (path, exports) in stubs.iter() {
        // `names` is a `BTreeSet`, so this is the module's export list in one
        // order on every machine.
        let names: Vec<String> = exports.names.iter().map(|n| n.to_string()).collect();
        let mut out = Vec::with_capacity(names.len());
        for name in names {
            let ty = glyph_typechecker::stdlib_signature(&built, path, &name);
            let (signature, absent, partial, call_forms) = match ty {
                Some(ty) => {
                    // A row with a parameter the caller may leave out is
                    // published as its call forms, never as one signature:
                    // `display_ty` has no spelling for the flag, and a single
                    // type would say every parameter is required (G308).
                    let forms = call_forms_of(&ty);
                    let (rendered, absent) = match &forms {
                        Some((forms, omittable)) => (
                            forms.last().cloned().unwrap_or_default(),
                            Some(format!(
                                "{omittable} may be left out, and a Glyph function type cannot \
                                 spell an optional parameter"
                            )),
                        ),
                        None => (glyph_typechecker::stdlib::stdlib_signature_text(path, &name, &ty), None),
                    };
                    // `?` is `display_ty`'s rendering of `Ty::Unknown`, which is
                    // what the table holds for a position it does not model.
                    // The longest call form holds every position. A `?` right
                    // before a `:` marks an optional record field (`{
                    // indent?: number }`) and is not a hole.
                    let holes = rendered.match_indices('?').filter(|(i, _)| !rendered[i + 1..].starts_with(':')).count();
                    let what = match forms.is_some() {
                        true => "the longest of these call forms",
                        false => "this signature",
                    };
                    let partial = (holes > 0).then(|| {
                        format!(
                            "{what} carries {holes} `?`, which is the checker's \
                             rendering of `unknown`: the table holds no type for that \
                             many positions of `{path}::{name}`, so an argument at one \
                             of them is compared by nothing here and `tsc` on a full \
                             `glyph build` is what reads it. A position is left this \
                             way either because the function accepts anything there \
                             (`string.from`) or because writing the type the \
                             TypeScript declares would reject a call `tsc` accepts"
                        )
                    });
                    match holes {
                        0 => modeled += 1,
                        _ => partially_modeled += 1,
                    }
                    match forms {
                        Some((forms, _)) => (None, absent, partial, Some(forms)),
                        None => (Some(rendered), None, partial, None),
                    }
                }
                None => {
                    unmodeled += 1;
                    let why = match glyph_typechecker::stdlib::stdlib_signature_withheld(path, &name) {
                        Some(why) => why.to_string(),
                        None => format!(
                            "the checker models no signature for `{path}::{name}`: the runtime \
                             ships TypeScript no Glyph pass reads, so a use of it is typed \
                             `unknown` here and checked by `tsc` alone"
                        ),
                    };
                    (None, Some(why), None, None)
                }
            };
            let kind = match is_stdlib_type_only(path, &name) {
                true => "type",
                false => "value",
            };
            let members = (kind == "type")
                .then(|| glyph_typechecker::stdlib::stdlib_type_member_table(&built, path, &name))
                .flatten()
                .map(|(params, fields)| StdlibMembers {
                    type_params: params.iter().map(|p| p.to_string()).collect(),
                    members: fields
                        .into_iter()
                        .map(|f| StdlibMember {
                            name: f.name.to_string(),
                            signature: display_ty(&f.ty),
                            call_forms: call_forms_of(&f.ty).map(|(forms, _)| forms),
                        })
                        .collect(),
                });
            let type_param_bounds = glyph_typechecker::stdlib::stdlib_bounds(path, &name).map(|b| {
                b.bounds
                    .into_iter()
                    .filter_map(|(p, bound)| Some((p.to_string(), display_ty(&bound?))))
                    .collect()
            });
            out.push(StdlibExport {
                kind,
                name,
                signature,
                signature_absent: absent,
                signature_partial: partial,
                call_forms,
                type_param_bounds,
                members,
            });
        }
        by_path.insert(path.to_string(), out);
    }
    Stdlib {
        source: "the resolver's export list for each `std/` module, with each signature read out \
                 of the checker's own tables and rendered by `display_ty`. The three counts are \
                 disjoint and sum to the export total: `modeled` is a signature with a type in \
                 every position, `partially_modeled` is one the checker renders with a `?` \
                 somewhere, and `unmodeled` is an export the tables hold no type for at all. A \
                 `?` is `unknown`, a position the table holds no type for, so an argument there \
                 is checked by `tsc` alone; `signature_partial` says how many such positions a \
                 signature has, so one with a `?` is never counted as complete. A modeled \
                 parameter is enforced: `fs.read_text(42)` is an error from `glyph check` \
                 itself, with or without `--no-tsc`. A function with a parameter the caller \
                 may leave out has `signature` null, with `signature_absent` naming the \
                 parameter, and `call_forms` listing one complete function type per number of \
                 arguments it takes, shortest first; it is counted by its call forms",
        modules: by_path
            .into_iter()
            .map(|(path, exports)| StdlibModule { path, exports })
            .collect(),
        modeled,
        partially_modeled,
        unmodeled,
    }
}

/// The call forms of a function type with a parameter the caller may leave
/// out, rendered by `display_ty`, shortest first, with the phrase that names
/// the parameters that may be left out (`parameter 3`, `parameters 2 and 3`).
/// `None` for a type with no such parameter.
fn call_forms_of(ty: &Ty) -> Option<(Vec<String>, String)> {
    let Ty::Fn { params, return_ty, is_async, type_params } = ty else {
        return None;
    };
    let required = params.iter().take_while(|p| !p.optional).count();
    if required == params.len() {
        return None;
    }
    let forms = (required..=params.len())
        .map(|n| {
            let mut kept = params[..n].to_vec();
            for p in &mut kept {
                p.optional = false;
            }
            display_ty(&Ty::Fn {
                params: kept,
                return_ty: return_ty.clone(),
                is_async: *is_async,
                type_params: type_params.clone(),
            })
        })
        .collect();
    let positions: Vec<String> = (required + 1..=params.len()).map(|i| i.to_string()).collect();
    let omittable = match positions.as_slice() {
        [one] => format!("parameter {one}"),
        [init @ .., last] => format!("parameters {} and {last}", init.join(", ")),
        [] => unreachable!("a type with an optional parameter has one"),
    };
    Some((forms, omittable))
}

// ============================================================================
// decisions
// ============================================================================

#[derive(Debug, Serialize)]
pub struct Decisions {
    pub source: &'static str,
    pub count: usize,
    /// Numbers the spec uses for two different decisions. The index reports
    /// both rather than picking one, because a reader joining on a number has
    /// to know the key is not unique in the document it came from. Empty since
    /// 0.1.124, which is what found the one collision the spec had.
    pub duplicate_numbers: Vec<u32>,
    pub decisions: Vec<Decision>,
}

#[derive(Debug, Serialize)]
pub struct Decision {
    /// The number, so `D30` sorts and joins as a number rather than a string.
    pub number: u32,
    pub id: String,
    /// The bolded first sentence: what the decision decided.
    pub title: String,
    /// The section of the spec it sits under.
    pub section: String,
    /// The spec's own text for it, whole, including the title sentence.
    pub body: String,
}

/// Parse the D-decision index out of the spec.
///
/// The spec writes one decision per top-level list item, opening
/// `- **D30. <title>**`, under a `## <section>` heading, and continuation lines
/// are indented. That shape is the index: parsing it is what keeps this from
/// being a second list of decisions that falls behind the first.
fn decisions() -> Decisions {
    let mut out: Vec<Decision> = Vec::new();
    let mut section = String::new();
    let mut current: Option<(u32, String, String, String)> = None;
    for line in SPEC.lines() {
        if let Some(rest) = line.strip_prefix("## ") {
            section = rest.trim().to_string();
        }
        let head = line
            .strip_prefix("- **D")
            .and_then(|rest| rest.split_once('.').map(|(n, t)| (n.to_string(), t)))
            .and_then(|(n, t)| n.parse::<u32>().ok().map(|n| (n, t)));
        match head {
            Some((number, rest)) => {
                if let Some(done) = current.take() {
                    out.push(finish(done));
                }
                // The title runs to the closing `**` of the bold opener.
                let title = rest
                    .trim_start()
                    .split_once("**")
                    .map(|(t, _)| t)
                    .unwrap_or(rest)
                    .trim()
                    .trim_end_matches('.')
                    .to_string();
                current = Some((number, title, section.clone(), line.to_string()));
            }
            None => {
                if let Some((_, _, _, body)) = current.as_mut() {
                    // A new top-level list item that is not a decision ends the
                    // one being read; an indented line continues it.
                    if line.starts_with("- ") || line.starts_with("## ") || line.starts_with("# ") {
                        let done = current.take().expect("current is Some in this arm");
                        out.push(finish(done));
                    } else {
                        body.push('\n');
                        body.push_str(line);
                    }
                }
            }
        }
    }
    if let Some(done) = current.take() {
        out.push(finish(done));
    }
    // A stable sort, so two decisions the spec gives one number keep the order
    // the spec wrote them in.
    out.sort_by_key(|d| d.number);
    let mut duplicate_numbers: Vec<u32> = out
        .windows(2)
        .filter(|w| w[0].number == w[1].number)
        .map(|w| w[0].number)
        .collect();
    duplicate_numbers.dedup();
    Decisions {
        source: "`docs/language/spec.md`, parsed from its own decision list",
        count: out.len(),
        duplicate_numbers,
        decisions: out,
    }
}

fn finish((number, title, section, body): (u32, String, String, String)) -> Decision {
    Decision {
        number,
        id: format!("D{number}"),
        title,
        section,
        body: body.trim_end().to_string(),
    }
}

// ============================================================================
// tools
// ============================================================================

#[derive(Debug, Serialize)]
pub struct Tools {
    pub source: &'static str,
    pub count: usize,
    /// The server's own `instructions` string, the one an MCP client reads
    /// before it calls anything.
    pub instructions: String,
    /// The closed relation vocabulary, in the long form. Four argument schemas
    /// used to carry a copy of it each.
    pub relations: String,
    /// How a relative path in a tool argument is resolved, which differs
    /// between the server and `glyph query` (G863).
    pub paths: String,
    /// Which tools `glyph mcp` lists by default, how `glyph_query` reaches
    /// the rest, and the flag that lists all of them.
    pub listing: Listing,
    pub tools: Vec<Tool>,
}

#[derive(Debug, Serialize)]
pub struct Listing {
    /// How the default listing works, and what changed for a client that
    /// called the other tools directly.
    pub manual: String,
    /// The tools the default `tools/list` names, `glyph_query` last.
    pub core: Vec<String>,
    /// The tools `glyph_query` reaches.
    pub reached: Vec<String>,
    /// The `glyph mcp` flag that lists every tool by name.
    pub all_tools_flag: &'static str,
    /// `glyph_query` as the default `tools/list` names it.
    pub query: serde_json::Value,
}

#[derive(Debug, Serialize)]
pub struct Tool {
    pub name: String,
    /// The one-paragraph contract `tools/list` carries.
    pub description: String,
    /// The full field-by-field text: `answer` for the tool itself, and
    /// `arguments` for any argument whose own text moved here too. It used to
    /// be the description, which every session paid for whether it called the
    /// tool or not; it lives here now and the description points at it.
    pub manual: Option<serde_json::Value>,
    pub manual_absent: Option<String>,
    /// The JSON schema for the tool's arguments, the same object the server
    /// serves.
    pub input_schema: serde_json::Value,
    /// The `glyph query` verb that asks this tool from the command line, for an
    /// agent with no MCP client.
    pub cli_verb: Option<String>,
    pub cli_verb_absent: Option<String>,
}

fn tools() -> Tools {
    use clap::Subcommand;

    // The verbs clap itself knows, rather than a second list of them here.
    let command = crate::query::QueryCommand::augment_subcommands(clap::Command::new("query"));
    let verbs: Vec<String> = command
        .get_subcommands()
        .map(|c| c.get_name().to_string())
        .collect();

    let specs = glyph_lsp::tool_specs();
    let manual = glyph_lsp::tool_manual();
    // `tool_specs()` answers the bare array the server puts under `tools`.
    let listed = specs.as_array().cloned().unwrap_or_default();
    let relations = manual
        .get("relations")
        .and_then(|r| r.as_str())
        .unwrap_or_default()
        .to_string();
    let paths = manual
        .get("paths")
        .and_then(|r| r.as_str())
        .unwrap_or_default()
        .to_string();
    let manual = manual.get("tools").cloned().unwrap_or(serde_json::Value::Null);
    let tools: Vec<Tool> = listed
        .iter()
        .map(|t| {
            let name = t
                .get("name")
                .and_then(|n| n.as_str())
                .unwrap_or_default()
                .to_string();
            let verb = name.strip_prefix("glyph_").unwrap_or("").to_string();
            let (cli_verb, cli_verb_absent) = match verbs.contains(&verb) {
                true => (Some(format!("glyph query {verb}")), None),
                false => (
                    None,
                    Some(format!(
                        "`glyph query` has no `{verb}` verb, so this tool is reachable over MCP only"
                    )),
                ),
            };
            let (manual, manual_absent) = match manual.get(name.as_str()) {
                Some(entry) => (Some(entry.clone()), None),
                None => (None, Some(format!("no manual entry is written for `{name}`"))),
            };
            Tool {
                description: t
                    .get("description")
                    .and_then(|d| d.as_str())
                    .unwrap_or_default()
                    .to_string(),
                input_schema: t.get("inputSchema").cloned().unwrap_or(serde_json::Value::Null),
                name,
                manual,
                manual_absent,
                cli_verb,
                cli_verb_absent,
            }
        })
        .collect();
    let listing = Listing {
        manual: glyph_lsp::tool_manual()
            .get("listing")
            .and_then(|l| l.as_str())
            .unwrap_or_default()
            .to_string(),
        core: glyph_lsp::CORE_TOOLS
            .iter()
            .chain(std::iter::once(&glyph_lsp::QUERY_TOOL))
            .map(|t| t.to_string())
            .collect(),
        reached: glyph_lsp::query_tools().into_iter().map(str::to_string).collect(),
        all_tools_flag: glyph_lsp::ALL_TOOLS_FLAG,
        query: glyph_lsp::query_tool_spec(),
    };
    Tools {
        source: "`tool_specs()` in `glyph-lsp`, the object the MCP server serves",
        count: tools.len(),
        instructions: glyph_lsp::instructions().to_string(),
        relations,
        paths,
        listing,
        tools,
    }
}

// ============================================================================
// The commands
// ============================================================================

/// `glyph llms` — print the core guide.
pub fn run_core() -> i32 {
    print!("{}", glyph_lsp::guide::core());
    0
}

/// `glyph llms --full` — print the whole reference, `AGENTS.md`.
pub fn run_full() -> i32 {
    print!("{}", crate::LLMS_BOOTSTRAP);
    0
}

/// `glyph llms --list-topics` — the topics of the full reference.
pub fn run_list_topics() -> i32 {
    print!("{}", glyph_lsp::guide::listing());
    0
}

/// `glyph llms --topic NAME` — print one topic of the full reference.
pub fn run_topic(name: &str) -> i32 {
    match glyph_lsp::guide::topic(name) {
        Some(t) => {
            print!("{}", t.text);
            0
        }
        None => {
            let names: Vec<String> = glyph_lsp::guide::topics().into_iter().map(|t| t.name).collect();
            eprintln!(
                "glyph llms --topic {name}: not a topic of the reference. The topics are: {}. \
                 `glyph llms --list-topics` lists them with their sizes.",
                names.join(", ")
            );
            2
        }
    }
}

/// `glyph llms --json` — print the whole knowledge document.
pub fn run_json() -> i32 {
    match serde_json::to_string_pretty(&knowledge()) {
        Ok(s) => {
            println!("{s}");
            0
        }
        Err(e) => {
            eprintln!("glyph llms: could not serialize the answer: {e}");
            2
        }
    }
}

/// `glyph llms --negative [CODE]` — the wrong programs the corpus pairs with a
/// code, compiled here, and the `catches/` case when there is one.
pub fn run_negative(code: Option<&str>) -> i32 {
    match code {
        None => {
            let listing = explain::negative_index();
            match serde_json::to_string_pretty(&listing) {
                Ok(s) => {
                    println!("{s}");
                    0
                }
                Err(e) => {
                    eprintln!("glyph llms: could not serialize the answer: {e}");
                    2
                }
            }
        }
        Some(code) => match explain::negative_for_code(code) {
            Some(answer) => match serde_json::to_string_pretty(&answer) {
                Ok(s) => {
                    println!("{s}");
                    0
                }
                Err(e) => {
                    eprintln!("glyph llms: could not serialize the answer: {e}");
                    2
                }
            },
            None => {
                eprintln!(
                    "glyph llms --negative {code}: not a diagnostic code this compiler documents. \
                     `glyph llms --negative` with no code lists the codes that have a case."
                );
                2
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// G286. The keyword list is the lexer's table, every entry of it, and
    /// each listed word really is refused as a `let` name.
    #[test]
    fn the_keyword_section_is_the_lexers_table() {
        let k = keywords();
        let table: Vec<&str> = glyph_lexer::keywords().collect();
        assert_eq!(k.words, table);
        assert_eq!(k.count, table.len());
        for word in ["where", "match", "loop", "if", "type"] {
            assert!(k.words.contains(&word), "missing `{word}`");
        }
        for word in &k.words {
            let src = format!("module x\nfn f() -> number {{\n  let {word} = 1\n  return 0\n}}\n");
            assert!(
                matches!(
                    glyph_parser::parse(&src),
                    Err(glyph_parser::ParseError::ReservedWordAsName { .. })
                ),
                "`{word}` is listed as reserved and must be refused as a name"
            );
        }
    }

    /// The prelude section answers for every name the resolver put in scope,
    /// in the order the table interned them, and says why each has no
    /// signature rather than leaving a bare null.
    #[test]
    fn the_prelude_section_is_the_resolvers_own_table() {
        let p = prelude();
        let built = build_prelude();
        assert_eq!(p.count, built.by_name.len());
        assert_eq!(p.names.first().map(|n| n.name.as_str()), Some("string"));
        for name in &p.names {
            assert!(name.signature.is_none());
            assert!(name.signature_absent.is_some(), "{}", name.name);
        }
        let by_name: Vec<&str> = p.names.iter().map(|n| n.name.as_str()).collect();
        for expected in ["Result", "Option", "Nullable", "infer_output", "par"] {
            assert!(by_name.contains(&expected), "prelude lost `{expected}`");
        }
    }

    /// Every stdlib module the resolver seeds is in the answer, with every name
    /// it exports, and a name the checker does not model says so.
    #[test]
    fn the_stdlib_section_is_the_resolver_seed_crossed_with_the_checkers_tables() {
        let s = stdlib();
        let stubs = StdlibStubs::new();
        assert_eq!(s.modules.len(), stubs.iter().count());
        let array = s
            .modules
            .iter()
            .find(|m| m.path == "std/array")
            .expect("std/array is seeded");
        let range = array
            .exports
            .iter()
            .find(|e| e.name == "range")
            .expect("std/array exports range");
        assert_eq!(
            range.signature.as_deref(),
            Some("fn(number) -> Array<int>"),
            "the signature is the checker's own, rendered by display_ty"
        );
        // Every export is either modeled or says why not, and never both.
        for module in &s.modules {
            for export in &module.exports {
                assert_eq!(
                    export.signature.is_none(),
                    export.signature_absent.is_some(),
                    "{}::{}",
                    module.path,
                    export.name
                );
                // Call forms stand in for a signature, never beside one.
                if export.call_forms.is_some() {
                    assert!(export.signature.is_none(), "{}::{}", module.path, export.name);
                }
            }
        }
        assert!(s.modeled > 0 && s.partially_modeled > 0 && s.unmodeled > 0);
        assert_eq!(
            s.modeled + s.partially_modeled + s.unmodeled,
            s.modules.iter().map(|m| m.exports.len()).sum::<usize>()
        );
    }

    /// G308 (decision record 208, R15; D93): a row with a parameter the caller
    /// may leave out publishes no signature, says why, and lists its call
    /// forms instead. A Glyph function type cannot spell an optional
    /// parameter, so `display_ty` rendered `string.pad_end` as `fn(string,
    /// number, string) -> string`, which says the third argument is required
    /// while `string.pad_end(s, 4)` is legal.
    ///
    /// The list is read off the checker's own table, every export of every
    /// seeded module, and pinned here, so a row that gains an optional
    /// parameter fails this test until it is named, and its entry has to be
    /// published the same way.
    #[test]
    fn every_row_with_an_optional_parameter_publishes_its_call_forms() {
        let built = build_prelude();
        let stubs = StdlibStubs::new();
        let mut found: Vec<(String, String)> = Vec::new();
        for (path, exports) in stubs.iter() {
            for name in exports.names.iter() {
                let ty = glyph_typechecker::stdlib_signature(&built, path, name.as_ref());
                if let Some(Ty::Fn { params, .. }) = ty {
                    if params.iter().any(|p| p.optional) {
                        found.push((path.to_string(), name.to_string()));
                    }
                }
            }
        }
        found.sort();
        let pinned: Vec<(String, String)> = [
            ("std/array", "slice"),
            ("std/bytes", "slice"),
            ("std/collections", "deque"),
            ("std/fs", "append_bytes"),
            ("std/fs", "append_text"),
            ("std/fs", "write_bytes"),
            ("std/fs", "write_text"),
            ("std/json", "stringify"),
            ("std/set", "create"),
            ("std/string", "index_of"),
            ("std/string", "pad_end"),
            ("std/string", "pad_start"),
            ("std/string", "slice"),
            ("std/test", "property"),
            ("std/websocket", "close"),
            ("std/websocket", "listen"),
        ]
        .iter()
        .map(|(m, n)| (m.to_string(), n.to_string()))
        .collect();
        assert_eq!(found, pinned, "the rows with an optional parameter changed");

        let s = stdlib();
        let export = |m: &str, n: &str| {
            s.modules
                .iter()
                .find(|x| x.path == m)
                .and_then(|x| x.exports.iter().find(|e| e.name == n))
                .unwrap_or_else(|| panic!("{m}::{n} is published"))
        };
        for (m, n) in &pinned {
            let e = export(m, n);
            assert!(e.signature.is_none(), "{m}::{n} still publishes one signature");
            assert!(
                e.signature_absent.as_deref().is_some_and(|w| w.contains("may be left out")),
                "{m}::{n} does not say which parameter may be left out"
            );
            assert!(
                e.call_forms.as_ref().is_some_and(|f| f.len() >= 2),
                "{m}::{n} has no call forms"
            );
        }
        // Nothing else publishes call forms.
        for module in &s.modules {
            for e in &module.exports {
                let named = pinned.contains(&(module.path.clone(), e.name.clone()));
                assert_eq!(e.call_forms.is_some(), named, "{}::{}", module.path, e.name);
            }
        }

        let pad_end = export("std/string", "pad_end");
        assert_eq!(
            pad_end.call_forms.as_deref(),
            Some(
                &[
                    "fn(string, number) -> string".to_string(),
                    "fn(string, number, string) -> string".to_string(),
                ][..]
            )
        );
        assert_eq!(
            pad_end.signature_absent.as_deref(),
            Some("parameter 3 may be left out, and a Glyph function type cannot spell an optional parameter")
        );
        assert!(pad_end.signature_partial.is_none());
        // `json.stringify` keeps its `?` for the value in each form, and says
        // so. The options' `indent?:` is an optional field, not a hole.
        let stringify = export("std/json", "stringify");
        assert_eq!(
            stringify.call_forms.as_deref(),
            Some(&["fn(?) -> string".to_string(), "fn(?, { indent?: number }) -> string".to_string()][..])
        );
        assert!(stringify.signature_partial.is_some());
    }

    /// The three counts are the tables, counted, and a `?` is never published
    /// as a complete signature.
    ///
    /// The review that found this had `modeled: 100` over 76 signatures
    /// carrying a `?` where a parameter type belongs, each with
    /// `signature_absent: null`, so the document read as though the checker
    /// knew what to pass to `fs.read_text`. The counts are recomputed from the
    /// export list here rather than trusted, and each of the three states is
    /// asserted to say the one thing it means.
    #[test]
    fn the_stdlib_counts_are_the_tables_counted() {
        let s = stdlib();
        let (mut complete, mut partial, mut absent) = (0usize, 0usize, 0usize);
        for module in &s.modules {
            for e in &module.exports {
                if let Some(forms) = &e.call_forms {
                    assert!(e.signature.is_none());
                    assert!(e.signature_absent.is_some());
                    let longest = forms.last().expect("a call form");
                    let holes = longest.match_indices('?').filter(|(i, _)| !longest[i + 1..].starts_with(':')).count();
                    match &e.signature_partial {
                        None => {
                            assert_eq!(holes, 0, "{}::{}: {longest}", module.path, e.name);
                            complete += 1;
                        }
                        Some(why) => {
                            assert!(holes > 0, "{}::{}: {longest}", module.path, e.name);
                            assert!(why.contains(&holes.to_string()), "{why}");
                            partial += 1;
                        }
                    }
                    continue;
                }
                match (&e.signature, &e.signature_partial) {
                    (Some(sig), None) => {
                        assert!(
                            !sig.contains('?'),
                            "{}::{} is counted complete and renders a `?`: {sig}",
                            module.path,
                            e.name
                        );
                        assert!(e.signature_absent.is_none());
                        complete += 1;
                    }
                    (Some(sig), Some(why)) => {
                        assert!(
                            sig.contains('?'),
                            "{}::{} is counted partial and renders no `?`: {sig}",
                            module.path,
                            e.name
                        );
                        assert!(
                            why.contains(&sig.matches('?').count().to_string()),
                            "the reason does not say how many positions are left: {why}"
                        );
                        assert!(e.signature_absent.is_none());
                        partial += 1;
                    }
                    (None, None) => {
                        assert!(
                            e.signature_absent.is_some(),
                            "{}::{} has no signature and says nothing about it",
                            module.path,
                            e.name
                        );
                        absent += 1;
                    }
                    (None, Some(why)) => panic!(
                        "{}::{} has no signature and a partiality reason: {why}",
                        module.path, e.name
                    ),
                }
            }
        }
        assert_eq!(
            (complete, partial, absent),
            (s.modeled, s.partially_modeled, s.unmodeled),
            "the counts in the document disagree with the export list it publishes"
        );
    }

    /// The decision index is the spec's own list, parsed rather than retyped.
    #[test]
    fn the_decision_index_is_parsed_from_the_spec() {
        let d = decisions();
        assert!(d.count >= 45, "parsed only {} decisions", d.count);
        let numbers: Vec<u32> = d.decisions.iter().map(|x| x.number).collect();
        let mut sorted = numbers.clone();
        sorted.sort_unstable();
        assert_eq!(numbers, sorted, "the index is not sorted by number");
        // A D number is an identity other documents cite by. The spec carried
        // two decisions numbered D43 for four releases and this index is what
        // found it; the collision was resolved in 0.1.124 by moving `never` to
        // D47, and the assertion is now that nothing has taken its place.
        assert!(
            d.duplicate_numbers.is_empty(),
            "two decisions share a number: {:?}",
            d.duplicate_numbers
        );
        assert_eq!(
            d.count,
            numbers.len(),
            "every parsed decision is in the list"
        );
        let d30 = d
            .decisions
            .iter()
            .find(|x| x.number == 30)
            .expect("D30 is in the spec");
        assert!(!d30.title.is_empty());
        assert!(d30.title.len() < 200, "the title ran past the bold opener");
        assert!(d30.body.starts_with("- **D30."));
        assert!(!d30.section.is_empty());
    }

    /// Every tool the server serves is in the answer, with the `glyph query`
    /// verb that asks it.
    #[test]
    fn every_tool_carries_its_cli_verb_and_its_manual() {
        let t = tools();
        assert_eq!(t.count, 18, "the tool set changed; say so in AGENTS.md too");
        assert!(!t.instructions.is_empty());
        for tool in &t.tools {
            assert!(
                tool.cli_verb.is_some(),
                "{} has no `glyph query` verb: {:?}",
                tool.name,
                tool.cli_verb_absent
            );
            assert!(
                tool.manual.is_some(),
                "{} has no manual entry: {:?}",
                tool.name,
                tool.manual_absent
            );
            assert!(!tool.description.is_empty(), "{}", tool.name);
            assert!(!tool.input_schema.is_null(), "{}", tool.name);
        }
    }
}
